use serde::Serialize;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::process::{Child, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tauri::ipc::Response;
use tauri::{AppHandle, State};

use crate::browse::{clean_path, friendly_error};
use crate::remotes::{clean_error, configured_remote};
use crate::{rclone_command, settings, spawn_error};

const MB: u64 = 1024 * 1024;
const MAX_INDEX: u64 = 64 * MB;
const MAX_ENTRIES: usize = 5000;
const WINDOW: u64 = 256 * 1024;
const ZIP_TAIL: u64 = 65_557;
const STREAM_TIMEOUT: Duration = Duration::from_secs(30);
const CANCELLED: &str = "Preview closed.";
const STREAM_FLAGS: [&str; 10] = [
    "--addr",
    "127.0.0.1:0",
    "--vfs-cache-mode",
    "off",
    "--vfs-read-chunk-size",
    "512k",
    "--vfs-read-chunk-size-limit",
    "2M",
    "--buffer-size",
    "512k",
];

#[derive(Default)]
struct Slot {
    id: u64,
    child: Option<Child>,
}

impl Slot {
    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[derive(Clone, Default)]
pub struct PreviewState(Arc<Mutex<Slot>>);

impl PreviewState {
    fn begin(&self, id: u64) -> Result<(), String> {
        let mut slot = self.0.lock().unwrap();
        if id < slot.id {
            return Err(CANCELLED.to_string());
        }
        slot.id = id;
        slot.stop();
        Ok(())
    }

    fn hold(&self, id: u64, mut child: Child) -> Result<(), String> {
        let mut slot = self.0.lock().unwrap();
        if slot.id != id {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CANCELLED.to_string());
        }
        slot.stop();
        slot.child = Some(child);
        Ok(())
    }

    fn release(&self, id: u64) -> Result<Child, String> {
        let mut slot = self.0.lock().unwrap();
        if slot.id != id {
            return Err(CANCELLED.to_string());
        }
        slot.child.take().ok_or_else(|| CANCELLED.to_string())
    }

    pub fn stop(&self) {
        self.0.lock().unwrap().stop();
    }
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveItem {
    name: String,
    size: Option<u64>,
    packed: Option<u64>,
    is_dir: bool,
}

#[derive(Debug, Serialize)]
pub struct ArchiveListing {
    entries: Vec<ArchiveItem>,
    total: u64,
}

fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map(|(_, extension)| extension.to_lowercase())
        .unwrap_or_default()
}

fn size_limit(extension: &str) -> Option<u64> {
    match extension {
        "txt" => Some(2 * MB),
        "pdf" | "jpg" | "jpeg" | "png" => Some(40 * MB),
        _ => None,
    }
}

fn read_error(stderr: &str) -> String {
    let message = friendly_error(&clean_error(stderr, ""));
    if message.is_empty() {
        "rclone couldn't read this file.".to_string()
    } else {
        message
    }
}

struct Source {
    state: PreviewState,
    id: u64,
    target: String,
    flags: Vec<String>,
}

impl Source {
    fn read(&self, offset: u64, count: u64) -> Result<Vec<u8>, String> {
        let mut child = rclone_command()
            .arg("cat")
            .args(["--offset", &offset.to_string()])
            .args(["--count", &count.to_string()])
            .args(&self.flags)
            .arg("--")
            .arg(&self.target)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(spawn_error)?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        self.state.hold(self.id, child)?;
        let errors = thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(mut stderr) = stderr {
                let _ = stderr.read_to_end(&mut text);
            }
            String::from_utf8_lossy(&text).into_owned()
        });
        let mut data = Vec::new();
        if let Some(stdout) = stdout {
            stdout
                .take(count)
                .read_to_end(&mut data)
                .map_err(|error| error.to_string())?;
        }
        let status = self.state.release(self.id)?.wait();
        let errors = errors.join().unwrap_or_default();
        match status {
            Ok(status) if status.success() => Ok(data),
            _ => Err(read_error(&errors)),
        }
    }
}

struct RemoteFile<F> {
    fetch: F,
    size: u64,
    position: u64,
    fetched: u64,
    windows: Vec<(u64, Vec<u8>)>,
    failure: Option<String>,
}

impl<F: Fn(u64, u64) -> Result<Vec<u8>, String>> RemoteFile<F> {
    fn new(size: u64, fetch: F) -> Self {
        Self {
            fetch,
            size,
            position: 0,
            fetched: 0,
            windows: Vec::new(),
            failure: None,
        }
    }

    fn find(&self, offset: u64) -> Option<&[u8]> {
        self.windows.iter().find_map(|(start, data)| {
            let inside = usize::try_from(offset.checked_sub(*start)?).ok()?;
            data.get(inside..).filter(|rest| !rest.is_empty())
        })
    }

    fn load(&mut self, offset: u64, count: u64) -> Result<(), String> {
        let start = offset.saturating_sub(WINDOW);
        let end = offset
            .saturating_add(count.max(WINDOW))
            .min(self.size)
            .max(start);
        self.fetched += end - start;
        if self.fetched > 2 * MAX_INDEX {
            return Err("The file list in this archive is too large to preview.".to_string());
        }
        let data = (self.fetch)(start, end - start)?;
        if start + data.len() as u64 <= offset {
            return Err("This archive is cut off or changed, refresh and try again.".to_string());
        }
        self.windows.push((start, data));
        Ok(())
    }

    fn read_at(&mut self, offset: u64, count: u64) -> Result<Vec<u8>, String> {
        let end = offset
            .checked_add(count)
            .filter(|end| *end <= self.size && count <= MAX_INDEX)
            .ok_or("This archive is damaged.")?;
        let mut result = Vec::with_capacity(count as usize);
        while offset + (result.len() as u64) < end {
            let position = offset + result.len() as u64;
            let missing = (end - position) as usize;
            if self.find(position).is_none() {
                self.load(position, end - position)?;
            }
            let rest = self.find(position).ok_or("This archive is damaged.")?;
            result.extend_from_slice(&rest[..rest.len().min(missing)]);
        }
        Ok(result)
    }
}

impl<F: Fn(u64, u64) -> Result<Vec<u8>, String>> Read for RemoteFile<F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() || self.position >= self.size {
            return Ok(0);
        }
        if self.find(self.position).is_none() {
            if let Err(message) = self.load(self.position, buffer.len() as u64) {
                self.failure = Some(message.clone());
                return Err(io::Error::other(message));
            }
        }
        let rest = self.find(self.position).unwrap_or_default();
        let count = rest.len().min(buffer.len());
        buffer[..count].copy_from_slice(&rest[..count]);
        self.position += count as u64;
        Ok(count)
    }
}

impl<F> Seek for RemoteFile<F> {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let position = match target {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(offset) => self.size.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        self.position = position.ok_or_else(|| io::Error::other("invalid position"))?;
        Ok(self.position)
    }
}

fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn u64_at(data: &[u8], offset: usize) -> Option<u64> {
    let bytes = data.get(offset..offset.checked_add(8)?)?;
    Some(u64::from_le_bytes(bytes.try_into().ok()?))
}

fn find_signature(data: &[u8], signature: &[u8; 4], before: usize) -> Option<usize> {
    data.get(..before)?
        .windows(4)
        .rposition(|window| window == signature)
}

fn zip_sizes(record: &[u8], extra: &[u8]) -> Option<(u64, u64)> {
    let packed = u32_at(record, 20)?;
    let size = u32_at(record, 24)?;
    let (mut real_size, mut real_packed) = (u64::from(size), u64::from(packed));
    let mut offset = 0;
    while let (Some(kind), Some(length)) = (u16_at(extra, offset), u16_at(extra, offset + 2)) {
        let start = offset + 4;
        if kind == 1 {
            let mut field = start;
            if size == u32::MAX {
                real_size = u64_at(extra, field)?;
                field += 8;
            }
            if packed == u32::MAX {
                real_packed = u64_at(extra, field)?;
            }
            break;
        }
        offset = start + usize::from(length);
    }
    Some((real_size, real_packed))
}

fn parse_zip_directory(data: &[u8], total: u64) -> Vec<ArchiveItem> {
    let mut entries = Vec::new();
    let mut offset = 0;
    while entries.len() < MAX_ENTRIES && (entries.len() as u64) < total {
        let Some(record) = data
            .get(offset..)
            .filter(|record| record.starts_with(b"PK\x01\x02"))
        else {
            break;
        };
        let lengths = (u16_at(record, 28), u16_at(record, 30), u16_at(record, 32));
        let (Some(name), Some(extra), Some(comment)) = lengths else {
            break;
        };
        let name_end = 46 + usize::from(name);
        let extra_end = name_end + usize::from(extra);
        let (Some(name), Some(extra)) = (record.get(46..name_end), record.get(name_end..extra_end))
        else {
            break;
        };
        let Some((size, packed)) = zip_sizes(record, extra) else {
            break;
        };
        let name = match std::str::from_utf8(name) {
            Ok(name) => name.to_string(),
            Err(_) => name.iter().map(|byte| char::from(*byte)).collect(),
        }
        .replace('\\', "/");
        let is_dir = name.ends_with('/');
        entries.push(ArchiveItem {
            name,
            size: (!is_dir).then_some(size),
            packed: (!is_dir).then_some(packed),
            is_dir,
        });
        offset += extra_end + usize::from(comment);
    }
    entries
}

fn list_zip<F: Fn(u64, u64) -> Result<Vec<u8>, String>>(
    file: &mut RemoteFile<F>,
) -> Result<ArchiveListing, String> {
    const BROKEN: &str = "This isn't a valid zip file.";
    let tail_start = file.size.saturating_sub(ZIP_TAIL);
    let tail = file.read_at(tail_start, file.size - tail_start)?;
    let end = tail
        .len()
        .checked_sub(18)
        .and_then(|before| find_signature(&tail, b"PK\x05\x06", before))
        .ok_or(BROKEN)?;
    let mut total = u64::from(u16_at(&tail, end + 10).ok_or(BROKEN)?);
    let mut size = u64::from(u32_at(&tail, end + 12).ok_or(BROKEN)?);
    let mut offset = u64::from(u32_at(&tail, end + 16).ok_or(BROKEN)?);
    if total == 0xffff || size == 0xffff_ffff || offset == 0xffff_ffff {
        if let Some(locator) = find_signature(&tail, b"PK\x06\x07", end) {
            let position = u64_at(&tail, locator + 8).ok_or(BROKEN)?;
            let record = file.read_at(position, 56)?;
            if !record.starts_with(b"PK\x06\x06") {
                return Err(BROKEN.to_string());
            }
            total = u64_at(&record, 32).ok_or(BROKEN)?;
            size = u64_at(&record, 40).ok_or(BROKEN)?;
            offset = u64_at(&record, 48).ok_or(BROKEN)?;
        }
    }
    if size > MAX_INDEX {
        return Err("The file list in this archive is too large to preview.".to_string());
    }
    let entries = parse_zip_directory(&file.read_at(offset, size)?, total);
    if entries.is_empty() && total > 0 {
        return Err(BROKEN.to_string());
    }
    Ok(ArchiveListing { entries, total })
}

fn list_7z<F: Fn(u64, u64) -> Result<Vec<u8>, String>>(
    file: &mut RemoteFile<F>,
) -> Result<ArchiveListing, String> {
    const BROKEN: &str = "This isn't a valid 7z file.";
    if file.size < 32 {
        return Err(BROKEN.to_string());
    }
    let start = file.read_at(0, 32)?;
    let (Some(checksum), Some(offset), Some(size)) =
        (u32_at(&start, 8), u64_at(&start, 12), u64_at(&start, 20))
    else {
        return Err(BROKEN.to_string());
    };
    if !start.starts_with(b"7z\xbc\xaf\x27\x1c") || checksum == 0 {
        return Err(BROKEN.to_string());
    }
    if size == 0 {
        return Ok(ArchiveListing {
            entries: Vec::new(),
            total: 0,
        });
    }
    if size > MAX_INDEX {
        return Err("The file list in this archive is too large to preview.".to_string());
    }
    if offset
        .checked_add(size)
        .and_then(|end| end.checked_add(32))
        .is_none_or(|end| end > file.size)
    {
        return Err("This archive is cut off or changed, refresh and try again.".to_string());
    }
    let password = sevenz_rust2::Password::empty();
    let archive = match sevenz_rust2::Archive::read(file, &password) {
        Ok(archive) => archive,
        Err(error) => {
            return Err(file.failure.take().unwrap_or_else(|| match error {
                sevenz_rust2::Error::PasswordRequired
                | sevenz_rust2::Error::MaybeBadPassword(_)
                | sevenz_rust2::Error::UnsupportedCompressionMethod(_) => {
                    "The file list in this archive is locked with a password.".to_string()
                }
                _ => BROKEN.to_string(),
            }));
        }
    };
    let entries = archive
        .files
        .iter()
        .filter(|entry| !entry.is_anti_item)
        .take(MAX_ENTRIES)
        .map(|entry| ArchiveItem {
            name: entry.name.replace('\\', "/"),
            size: (!entry.is_directory).then_some(entry.size),
            packed: Some(entry.compressed_size).filter(|size| *size > 0),
            is_dir: entry.is_directory,
        })
        .collect();
    Ok(ArchiveListing {
        entries,
        total: archive.files.len() as u64,
    })
}

fn remote_size(target: &str) -> Result<u64, String> {
    let output = rclone_command()
        .args(["lsjson", "--stat", "--no-mimetype", "--no-modtime", "--"])
        .arg(target)
        .output()
        .map_err(spawn_error)?;
    if !output.status.success() {
        return Err(read_error(&String::from_utf8_lossy(&output.stderr)));
    }
    serde_json::from_slice::<serde_json::Value>(&output.stdout)
        .ok()
        .and_then(|item| item.get("Size")?.as_u64())
        .ok_or_else(|| "This remote doesn't say how big the file is.".to_string())
}

fn url_encode(text: &str) -> String {
    text.bytes().fold(String::new(), |mut encoded, byte| {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
        encoded
    })
}

fn served_port(line: &str) -> Option<u16> {
    let (_, rest) = line.split_once("http://127.0.0.1:")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn start_stream(source: &Source, path: &str) -> Result<String, String> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|error| error.to_string())?;
    let secret: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut child = rclone_command()
        .args(["serve", "http"])
        .args(STREAM_FLAGS)
        .args(&source.flags)
        .arg("--")
        .arg(&source.target)
        .env("RCLONE_BASEURL", format!("/{secret}"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(spawn_error)?;
    let stderr = child.stderr.take();
    source.state.hold(source.id, child)?;

    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut last = String::new();
        if let Some(stderr) = stderr {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Some(port) = served_port(&line) {
                    let _ = sender.send(Ok(port));
                }
                last = line;
            }
        }
        let _ = sender.send(Err(read_error(&last)));
    });
    let port = match receiver.recv_timeout(STREAM_TIMEOUT) {
        Ok(Ok(port)) => port,
        failed => {
            if let Ok(mut child) = source.state.release(source.id) {
                let _ = child.kill();
                let _ = child.wait();
            }
            return Err(match failed {
                Ok(Err(message)) => message,
                _ => "This remote took too long to answer.".to_string(),
            });
        }
    };
    let name = path.rsplit('/').next().unwrap_or(path);
    Ok(format!(
        "http://127.0.0.1:{port}/{secret}/{}",
        url_encode(name)
    ))
}

async fn open_source(
    app: &AppHandle,
    state: &PreviewState,
    id: u64,
    remote: &str,
    path: &str,
) -> Result<Source, String> {
    state.begin(id)?;
    let remote = configured_remote(remote).await?;
    Ok(Source {
        state: state.clone(),
        id,
        target: format!("{remote}:{path}"),
        flags: settings::bwlimit_args(app),
    })
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn preview_file(
    app: AppHandle,
    state: State<'_, PreviewState>,
    id: u64,
    remote: String,
    path: String,
    size: Option<u64>,
) -> Result<Response, String> {
    let path = clean_path(&path);
    let limit =
        size_limit(&extension(&path)).ok_or("This kind of file can't be previewed.".to_string())?;
    let too_big = format!(
        "This file is too big to preview, the limit is {} MB.",
        limit / MB
    );
    let source = open_source(&app, &state, id, &remote, &path).await?;
    if size.is_some_and(|size| size > limit) {
        return Err(too_big);
    }
    let data = blocking(move || source.read(0, limit + 1)).await?;
    if data.len() as u64 > limit {
        return Err(too_big);
    }
    Ok(Response::new(data))
}

#[tauri::command]
pub async fn preview_archive(
    app: AppHandle,
    state: State<'_, PreviewState>,
    id: u64,
    remote: String,
    path: String,
    size: Option<u64>,
) -> Result<ArchiveListing, String> {
    let path = clean_path(&path);
    let source = open_source(&app, &state, id, &remote, &path).await?;
    blocking(move || {
        let size = match size {
            Some(size) => size,
            None => remote_size(&source.target)?,
        };
        let mut file = RemoteFile::new(size, |offset, count| source.read(offset, count));
        match extension(&path).as_str() {
            "zip" => list_zip(&mut file),
            "7z" => list_7z(&mut file),
            _ => Err("This kind of file can't be previewed.".to_string()),
        }
    })
    .await
}

#[tauri::command]
pub async fn preview_stream(
    app: AppHandle,
    state: State<'_, PreviewState>,
    id: u64,
    remote: String,
    path: String,
) -> Result<String, String> {
    let path = clean_path(&path);
    if !["mp3", "mp4"].contains(&extension(&path).as_str()) {
        return Err("This kind of file can't be previewed.".to_string());
    }
    let source = open_source(&app, &state, id, &remote, &path).await?;
    blocking(move || start_stream(&source, &path)).await
}

#[tauri::command]
pub async fn close_preview(state: State<'_, PreviewState>, id: u64) -> Result<(), String> {
    let _ = state.begin(id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(data: Vec<u8>) -> RemoteFile<impl Fn(u64, u64) -> Result<Vec<u8>, String>> {
        RemoteFile::new(data.len() as u64, move |offset, count| {
            let end = (offset + count).min(data.len() as u64) as usize;
            Ok(data[offset as usize..end].to_vec())
        })
    }

    fn zip(names: &[(&str, u32, u32)]) -> Vec<u8> {
        let mut data = vec![0; 600_000];
        let start = data.len() as u32;
        for (name, size, packed) in names {
            let mut record = vec![0; 46];
            record[..4].copy_from_slice(b"PK\x01\x02");
            record[20..24].copy_from_slice(&packed.to_le_bytes());
            record[24..28].copy_from_slice(&size.to_le_bytes());
            record[28..30].copy_from_slice(&(name.len() as u16).to_le_bytes());
            data.extend(record);
            data.extend(name.as_bytes());
        }
        let size = data.len() as u32 - start;
        let mut end = vec![0; 22];
        end[..4].copy_from_slice(b"PK\x05\x06");
        end[10..12].copy_from_slice(&(names.len() as u16).to_le_bytes());
        end[12..16].copy_from_slice(&size.to_le_bytes());
        end[16..20].copy_from_slice(&start.to_le_bytes());
        data.extend(end);
        data
    }

    #[test]
    fn zip_index_is_listed() {
        let data = zip(&[("photos/", 0, 0), ("photos/ü.jpg", 900, 300)]);
        let listing = list_zip(&mut remote(data)).unwrap();
        assert_eq!(listing.total, 2);
        assert!(listing.entries[0].is_dir && listing.entries[0].size.is_none());
        assert_eq!(
            listing.entries[1],
            ArchiveItem {
                name: "photos/ü.jpg".to_string(),
                size: Some(900),
                packed: Some(300),
                is_dir: false,
            }
        );
        assert!(list_zip(&mut remote(zip(&[]))).unwrap().entries.is_empty());
    }

    #[test]
    fn large_zip_sizes_come_from_the_extra_field() {
        let mut record = vec![0xff; 46];
        record[20..28].fill(0xff);
        let mut extra = vec![9, 0, 2, 0, 0, 0, 1, 0, 16, 0];
        extra.extend(5_000_000_000u64.to_le_bytes());
        extra.extend(4_000_000_000u64.to_le_bytes());
        assert_eq!(
            zip_sizes(&record, &extra),
            Some((5_000_000_000, 4_000_000_000))
        );
        assert_eq!(zip_sizes(&record, &extra[..12]), None);
    }

    #[test]
    fn damaged_archives_give_an_error() {
        let data = zip(&[("a.txt", 1, 1)]);
        for length in [0, 3, 21, 22, 40, data.len() - 1, data.len() - 30] {
            assert!(list_zip(&mut remote(data[..length].to_vec())).is_err());
            assert!(list_7z(&mut remote(data[..length].to_vec())).is_err());
        }
        let mut wrong = data.clone();
        let offset = wrong.len() - 6;
        wrong[offset..offset + 4].fill(0xfe);
        assert!(list_zip(&mut remote(wrong)).is_err());
        let mut fake = b"7z\xbc\xaf\x27\x1c\x00\x04".to_vec();
        fake.extend([0xff; 60]);
        assert!(list_7z(&mut remote(fake)).is_err());
    }

    #[test]
    fn stream_addresses_are_safe() {
        assert_eq!(
            url_encode("clip [1] #a%é.mp4"),
            "clip%20%5B1%5D%20%23a%25%C3%A9.mp4"
        );
        assert_eq!(
            served_port("NOTICE: x: HTTP Server started on [http://127.0.0.1:50123/ab/]"),
            Some(50123)
        );
        assert_eq!(served_port("ERROR : nope"), None);
    }

    #[test]
    fn only_known_files_can_be_read() {
        assert_eq!(size_limit(&extension("a/b.TXT")), Some(2 * MB));
        assert_eq!(size_limit(&extension("a.txt/b")), None);
        assert_eq!(size_limit(&extension("movie.mp4")), None);
    }

    #[test]
    fn an_older_preview_cannot_take_over() {
        let state = PreviewState::default();
        assert!(state.begin(5).is_ok());
        assert!(state.begin(4).is_err());
        assert!(state.release(4).is_err());
        assert!(state.begin(6).is_ok());
    }
}
