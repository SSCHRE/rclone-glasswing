use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use tauri::{AppHandle, Emitter, State};

use crate::open_copy::{copy_of, write_stamp};
use crate::remotes::{clean_error, configured_remote};
use crate::scans::{blocking, ScanState};
use crate::{rclone_command, settings, spawn_error};

const TRANSFER_FLAGS: [&str; 7] = [
    "--use-json-log",
    "--stats",
    "500ms",
    "--stats-log-level",
    "NOTICE",
    "--retries",
    "1",
];

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BrowseEntry {
    name: String,
    size: Option<i64>,
    mod_time: String,
    is_dir: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    remote: String,
    path: String,
    entries: Vec<BrowseEntry>,
}

#[derive(Serialize)]
pub struct DeleteResult {
    deleted: Vec<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadItem {
    name: String,
    is_dir: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferRequest {
    kind: String,
    remote: String,
    path: String,
    #[serde(default)]
    items: Vec<DownloadItem>,
    #[serde(default)]
    local_dir: Option<String>,
    #[serde(default)]
    local_paths: Vec<String>,
    #[serde(default)]
    destination: Option<Destination>,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    overwrite: bool,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    mod_time: String,
}

#[derive(Deserialize)]
pub struct Destination {
    remote: String,
    path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalItem {
    name: String,
    is_dir: bool,
    size: Option<u64>,
}

#[derive(Serialize)]
pub struct TransferStarted {
    id: u64,
    count: usize,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferProgress {
    id: u64,
    kind: String,
    index: usize,
    count: usize,
    name: String,
    bytes: u64,
    total: u64,
    speed: f64,
    eta: Option<f64>,
    current: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferFinished {
    id: u64,
    kind: String,
    status: &'static str,
    errors: Vec<String>,
    count: usize,
    completed: usize,
    failed: usize,
    remote: String,
    path: String,
    local_dir: Option<String>,
}

#[derive(Default)]
struct Step {
    name: String,
    command: &'static str,
    flags: Vec<String>,
    source: String,
    destination: String,
    partial_dir: Option<PathBuf>,
    remote_folder: Option<String>,
    _list: Option<ListFile>,
    opened: Option<OpenedCopy>,
}

struct ListFile(PathBuf);

impl Drop for ListFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct OpenedCopy {
    dir: PathBuf,
    size: Option<u64>,
    modified: String,
}

impl Step {
    fn clean_up(&self) {
        if let Some(dir) = &self.partial_dir {
            let name = Path::new(&self.destination)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            remove_partials(dir, &name);
        }
        if let Some(folder) = &self.remote_folder {
            remove_remote_partial(folder, &self.name);
        }
    }
}

struct ActiveTransfer {
    id: u64,
    kind: String,
    child: Arc<Mutex<Option<Child>>>,
    cancelled: Arc<AtomicBool>,
}

impl ActiveTransfer {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(child) = self.child.lock().unwrap().as_mut() {
            let _ = child.kill();
        }
    }
}

#[derive(Default)]
pub struct TransferState {
    active: Arc<Mutex<Vec<ActiveTransfer>>>,
    next_id: AtomicU64,
    editing: AtomicBool,
}

impl TransferState {
    pub fn is_active(&self) -> bool {
        !self.active.lock().unwrap().is_empty() || self.editing.load(Ordering::SeqCst)
    }

    fn start_editing(&self) -> Result<EditGuard<'_>, String> {
        let active = self.active.lock().unwrap();
        if !active.is_empty() {
            return Err("Wait for the upload or download to finish first.".to_string());
        }
        if self.editing.swap(true, Ordering::SeqCst) {
            return Err("Another change is still running.".to_string());
        }
        Ok(EditGuard(&self.editing))
    }
}

struct EditGuard<'a>(&'a AtomicBool);

impl Drop for EditGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[derive(Debug, Default, PartialEq)]
struct StatsUpdate {
    bytes: u64,
    total: u64,
    speed: f64,
    eta: Option<f64>,
    current: String,
}

enum LogLine {
    Stats(StatsUpdate),
    Error(String),
    Other,
}

pub fn clean_path(path: &str) -> String {
    path.replace('\\', "/")
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

fn join(path: &str, name: &str) -> String {
    if path.is_empty() {
        name.to_string()
    } else {
        format!("{path}/{name}")
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\'])
}

fn valid_item(path: &str) -> bool {
    path.split('/').all(valid_name)
}

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn parse_listing(stdout: &str) -> Result<Vec<BrowseEntry>, String> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let raw: Vec<Value> = serde_json::from_str(trimmed).map_err(|error| error.to_string())?;
    let mut entries: Vec<BrowseEntry> = raw
        .iter()
        .filter_map(|item| {
            let name = item.get("Name").and_then(Value::as_str)?.to_string();
            if !valid_name(&name) {
                return None;
            }
            let is_dir = item.get("IsDir").and_then(Value::as_bool).unwrap_or(false);
            let size = item
                .get("Size")
                .and_then(Value::as_i64)
                .filter(|size| *size >= 0 && !is_dir);
            let mod_time = item
                .get("ModTime")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Some(BrowseEntry {
                name,
                size,
                mod_time,
                is_dir,
            })
        })
        .collect();
    entries.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(entries)
}

fn parse_log_line(line: &str) -> LogLine {
    let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
        return LogLine::Other;
    };
    if let Some(stats) = value.get("stats") {
        let number = |key: &str| stats.get(key).and_then(Value::as_f64);
        let transferring = stats.get("transferring").and_then(Value::as_array);
        let file_speed: f64 = transferring
            .map(|files| {
                files
                    .iter()
                    .filter_map(|file| file.get("speed").and_then(Value::as_f64))
                    .sum()
            })
            .unwrap_or(0.0);
        let speed = number("speed")
            .filter(|speed| *speed > 0.0)
            .unwrap_or(file_speed);
        let current = transferring
            .and_then(|files| files.first())
            .and_then(|file| file.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        return LogLine::Stats(StatsUpdate {
            bytes: number("bytes").unwrap_or(0.0).max(0.0) as u64,
            total: number("totalBytes").unwrap_or(0.0).max(0.0) as u64,
            speed,
            eta: number("eta"),
            current,
        });
    }
    if value.get("level").and_then(Value::as_str) == Some("error") {
        if let Some(message) = value.get("msg").and_then(Value::as_str) {
            return LogLine::Error(message.trim().to_string());
        }
    }
    LogLine::Other
}

fn remove_partials(dir: &Path, name: &str) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if file_name.starts_with(&format!("{name}.")) && file_name.ends_with(".partial") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub(crate) fn friendly_error(line: &str) -> String {
    let mut text = line.trim();
    let bytes = text.as_bytes();
    if bytes.len() > 20
        && bytes[..19].iter().all(u8::is_ascii)
        && bytes[4] == b'/'
        && bytes[7] == b'/'
        && bytes[13] == b':'
    {
        text = text[19..].trim_start();
    }
    for level in ["NOTICE:", "ERROR :", "ERROR:", "CRITICAL:"] {
        if let Some(rest) = text.strip_prefix(level) {
            text = rest.trim_start();
        }
    }
    for marker in ["last error was: ", "errors and: "] {
        if let Some(position) = text.rfind(marker) {
            text = &text[position + marker.len()..];
        }
    }
    for prefix in ["error in ListJSON: ", "error listing: "] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest;
        }
    }
    let mut characters = text.trim().chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

fn escape_glob(name: &str) -> String {
    let mut escaped = String::with_capacity(name.len());
    for character in name.chars() {
        if "\\*?[]{}".contains(character) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

fn remove_remote_partial(folder: &str, name: &str) {
    let pattern = format!("/{}.*.partial", escape_glob(name));
    let _ = rclone_command()
        .args(["delete", folder, "--max-depth", "1", "--include", &pattern])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[tauri::command]
pub async fn list_dir(
    scans: State<'_, ScanState>,
    id: String,
    remote: String,
    path: String,
) -> Result<Listing, String> {
    let ticket = scans.begin(&id)?;
    let remote = configured_remote(&remote).await?;
    let path = clean_path(&path);
    let target = format!("{remote}:{path}");
    let entries = blocking(move || {
        let mut output = String::new();
        let args = ["lsjson", "--max-depth", "1", "--no-mimetype", &target];
        let finished = ticket.run(&args, |line| {
            output.push_str(line);
            true
        })?;
        if finished.cancelled {
            return Err("Stopped loading this folder.".to_string());
        }
        if !finished.success {
            return Err(finished.message(&format!("Couldn't open {target}.")));
        }
        parse_listing(&output)
    })
    .await?;
    Ok(Listing {
        remote,
        path,
        entries,
    })
}

#[tauri::command]
pub async fn create_folder(remote: String, path: String, name: String) -> Result<(), String> {
    let remote = configured_remote(&remote).await?;
    if !valid_name(&name) {
        return Err("A name can't be empty or contain / or \\.".to_string());
    }
    let target = format!("{remote}:{}", join(&clean_path(&path), &name));
    run_edit(
        vec!["mkdir".to_string(), target],
        "rclone couldn't make this folder.",
    )
    .await
}

async fn run_edit(args: Vec<String>, fallback: &str) -> Result<(), String> {
    let output = tauri::async_runtime::spawn_blocking(move || {
        rclone_command().args(&args).output().map_err(spawn_error)
    })
    .await
    .map_err(|error| error.to_string())??;
    if output.status.success() {
        return Ok(());
    }
    let message = friendly_error(&clean_error(&String::from_utf8_lossy(&output.stderr), ""));
    Err(if message.is_empty() {
        fallback.to_string()
    } else {
        message
    })
}

#[tauri::command]
pub async fn delete_entries(
    state: State<'_, TransferState>,
    remote: String,
    path: String,
    items: Vec<DownloadItem>,
) -> Result<DeleteResult, String> {
    let remote = configured_remote(&remote).await?;
    let path = clean_path(&path);
    if items.is_empty() || items.iter().any(|item| !valid_item(&item.name)) {
        return Err("That name can't be deleted from here.".to_string());
    }
    let _guard = state.start_editing()?;
    let mut result = DeleteResult {
        deleted: Vec::new(),
        error: None,
    };
    for item in items {
        let command = if item.is_dir { "purge" } else { "deletefile" };
        let target = format!("{remote}:{}", join(&path, &item.name));
        match run_edit(
            vec![command.to_string(), target],
            "rclone couldn't delete it.",
        )
        .await
        {
            Ok(()) => result.deleted.push(item.name),
            Err(message) => {
                result.error = Some(if message.contains("not found") {
                    format!("\"{}\" isn't there anymore.", item.name)
                } else {
                    format!("{}: {message}", item.name)
                });
                break;
            }
        }
    }
    Ok(result)
}

fn check_rename(entries: &[BrowseEntry], name: &str, new_name: &str) -> Result<bool, String> {
    if !valid_name(name) || !valid_name(new_name) {
        return Err("A name can't be empty or contain / or \\.".to_string());
    }
    let Some(entry) = entries.iter().find(|entry| entry.name == name) else {
        return Err(format!("\"{name}\" isn't there anymore."));
    };
    let wanted = new_name.to_lowercase();
    if let Some(taken) = entries
        .iter()
        .find(|entry| entry.name != name && entry.name.to_lowercase() == wanted)
    {
        return Err(format!("\"{}\" already exists in this folder.", taken.name));
    }
    Ok(entry.is_dir)
}

async fn move_entry(is_dir: bool, source: &str, destination: &str) -> Result<(), String> {
    let command: &[&str] = if is_dir {
        &["move", "--create-empty-src-dirs", "--delete-empty-src-dirs"]
    } else {
        &["moveto"]
    };
    let args = command
        .iter()
        .chain(&[source, destination])
        .map(|arg| arg.to_string())
        .collect();
    run_edit(args, "rclone couldn't rename it.").await
}

#[tauri::command]
pub async fn rename_entry(
    state: State<'_, TransferState>,
    scans: State<'_, ScanState>,
    remote: String,
    path: String,
    name: String,
    new_name: String,
) -> Result<(), String> {
    let _guard = state.start_editing()?;
    let listing = list_dir(scans, "rename".to_string(), remote, path).await?;
    let is_dir = check_rename(&listing.entries, &name, &new_name)?;
    let target = |name: &str| format!("{}:{}", listing.remote, join(&listing.path, name));
    let (source, destination) = (target(&name), target(&new_name));
    if !is_dir || name.to_lowercase() != new_name.to_lowercase() {
        return move_entry(is_dir, &source, &destination).await;
    }
    let between = target(&format!("{new_name}.glasswing-{}", std::process::id()));
    move_entry(true, &source, &between).await?;
    if let Err(message) = move_entry(true, &between, &destination).await {
        let _ = move_entry(true, &between, &source).await;
        return Err(message);
    }
    Ok(())
}

fn download_steps(
    remote: &str,
    path: &str,
    items: &[DownloadItem],
    local_dir: &str,
) -> Result<Vec<Step>, String> {
    let dir = PathBuf::from(local_dir);
    if !dir.is_dir() {
        return Err("Pick a folder to download to.".to_string());
    }
    let names = separate_names(items);
    items
        .iter()
        .zip(names)
        .map(|(item, name)| {
            if !valid_item(&item.name) {
                return Err(format!("\"{}\" isn't a valid name.", item.name));
            }
            Ok(Step {
                command: if item.is_dir { "copy" } else { "copyto" },
                source: format!("{remote}:{}", join(path, &item.name)),
                destination: dir.join(&name).to_string_lossy().into_owned(),
                partial_dir: (!item.is_dir).then(|| dir.clone()),
                name,
                ..Step::default()
            })
        })
        .collect()
}

fn separate_names(items: &[DownloadItem]) -> Vec<String> {
    let mut used = HashSet::new();
    items
        .iter()
        .map(|item| {
            let name = base_name(&item.name);
            let (stem, extension) = match name.rsplit_once('.') {
                Some((stem, _)) if !item.is_dir && !stem.is_empty() => name.split_at(stem.len()),
                _ => (name, ""),
            };
            let mut unique = name.to_string();
            let mut number = 2;
            while !used.insert(unique.to_lowercase()) {
                unique = format!("{stem} ({number}){extension}");
                number += 1;
            }
            unique
        })
        .collect()
}

fn across_steps(
    moving: bool,
    (remote, path): (&str, &str),
    items: &[DownloadItem],
    (to_remote, to_path): (&str, &str),
) -> Result<Vec<Step>, String> {
    let mut names = HashSet::new();
    items
        .iter()
        .map(|item| {
            if !valid_item(&item.name) {
                return Err(format!("\"{}\" isn't a valid name.", item.name));
            }
            let name = base_name(&item.name).to_string();
            if !names.insert(name.to_lowercase()) {
                return Err(format!(
                    "More than one of these is called \"{name}\", so one would replace the other."
                ));
            }
            let from = join(path, &item.name);
            if remote == to_remote {
                if parent(&from) == to_path {
                    return Err(format!("\"{name}\" is already in that folder."));
                }
                if item.is_dir && (to_path == from || to_path.starts_with(&format!("{from}/"))) {
                    return Err(format!("\"{name}\" can't go inside itself."));
                }
            }
            let flags: &[&str] = match (moving, item.is_dir) {
                (true, true) => &["--create-empty-src-dirs", "--delete-empty-src-dirs"],
                (false, true) => &["--create-empty-src-dirs"],
                _ => &[],
            };
            Ok(Step {
                command: match (moving, item.is_dir) {
                    (true, true) => "move",
                    (true, false) => "moveto",
                    (false, true) => "copy",
                    (false, false) => "copyto",
                },
                flags: flags.iter().map(|flag| flag.to_string()).collect(),
                source: format!("{remote}:{from}"),
                destination: format!("{to_remote}:{}", join(to_path, &name)),
                remote_folder: (!item.is_dir).then(|| format!("{to_remote}:{to_path}")),
                name,
                ..Step::default()
            })
        })
        .collect()
}

fn files_step(
    source: String,
    destination: String,
    files: &[String],
    overwrite: bool,
    id: u64,
) -> Result<Step, String> {
    if files.iter().any(|file| file.contains(['\n', '\r'])) {
        return Err("One of these files has a line break in its name.".to_string());
    }
    let list =
        std::env::temp_dir().join(format!("glasswing-files-{}-{id}.txt", std::process::id()));
    fs::write(&list, files.join("\n") + "\n").map_err(|error| error.to_string())?;
    let mut flags = vec![
        "--files-from-raw".to_string(),
        list.to_string_lossy().into_owned(),
    ];
    if overwrite {
        flags.push("--ignore-times".to_string());
    }
    let count = files.len();
    Ok(Step {
        name: format!("{count} file{}", if count == 1 { "" } else { "s" }),
        command: "copy",
        flags,
        source,
        destination,
        _list: Some(ListFile(list)),
        ..Step::default()
    })
}

fn open_step(
    remote: &str,
    path: &str,
    items: &[DownloadItem],
    size: Option<u64>,
    modified: &str,
) -> Result<Vec<Step>, String> {
    let [item] = items else {
        return Err("Open one file at a time.".to_string());
    };
    if item.is_dir || !valid_item(&item.name) {
        return Err("Only files can be opened.".to_string());
    }
    let full = join(path, &item.name);
    let copy = copy_of(remote, &full);
    fs::create_dir_all(&copy.dir).map_err(|error| error.to_string())?;
    Ok(vec![Step {
        name: base_name(&item.name).to_string(),
        command: "copyto",
        source: format!("{remote}:{full}"),
        destination: copy.file.to_string_lossy().into_owned(),
        partial_dir: Some(copy.dir.clone()),
        opened: Some(OpenedCopy {
            dir: copy.dir,
            size,
            modified: modified.to_string(),
        }),
        ..Step::default()
    }])
}

fn upload_steps(remote: &str, path: &str, local_paths: &[String]) -> Result<Vec<Step>, String> {
    local_paths
        .iter()
        .map(|local| {
            let local_path = Path::new(local);
            if !local_path.is_absolute() {
                return Err(format!("\"{local}\" isn't a full path."));
            }
            let metadata = fs::metadata(local_path)
                .map_err(|_| format!("\"{local}\" doesn't exist anymore."))?;
            let name = local_path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| valid_name(name))
                .ok_or_else(|| format!("\"{local}\" can't be uploaded."))?;
            Ok(Step {
                command: if metadata.is_dir() { "copy" } else { "copyto" },
                source: local.clone(),
                destination: format!("{remote}:{}", join(path, &name)),
                name,
                remote_folder: (!metadata.is_dir()).then(|| format!("{remote}:{path}")),
                ..Step::default()
            })
        })
        .collect()
}

#[tauri::command]
pub fn local_items(paths: Vec<String>) -> Vec<LocalItem> {
    paths
        .iter()
        .map(|path| {
            let local_path = Path::new(path);
            let metadata = fs::metadata(local_path).ok();
            let is_dir = metadata.as_ref().is_some_and(fs::Metadata::is_dir);
            LocalItem {
                name: local_path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.clone()),
                is_dir,
                size: metadata.filter(|_| !is_dir).map(|metadata| metadata.len()),
            }
        })
        .collect()
}

#[tauri::command]
pub async fn start_transfer(
    app: AppHandle,
    state: State<'_, TransferState>,
    request: TransferRequest,
) -> Result<TransferStarted, String> {
    let remote = configured_remote(&request.remote).await?;
    let path = clean_path(&request.path);
    let destination = match &request.destination {
        Some(place) => Some((
            configured_remote(&place.remote).await?,
            clean_path(&place.path),
        )),
        None => None,
    };
    let id = state.next_id.fetch_add(1, Ordering::SeqCst) + 1;
    let steps = match request.kind.as_str() {
        "copy" if !request.files.is_empty() => {
            let (to_remote, to_path) = destination.ok_or("Pick a folder first.".to_string())?;
            vec![files_step(
                format!("{remote}:{path}"),
                format!("{to_remote}:{to_path}"),
                &request.files,
                request.overwrite,
                id,
            )?]
        }
        "copy" | "move" => {
            let (to_remote, to_path) = destination.ok_or("Pick a folder first.".to_string())?;
            across_steps(
                request.kind == "move",
                (&remote, &path),
                &request.items,
                (&to_remote, &to_path),
            )?
        }
        "open" => open_step(
            &remote,
            &path,
            &request.items,
            request.size,
            &request.mod_time,
        )?,
        "download" => download_steps(
            &remote,
            &path,
            &request.items,
            request.local_dir.as_deref().unwrap_or(""),
        )?,
        "upload" => upload_steps(&remote, &path, &request.local_paths)?,
        _ => return Err("Unknown transfer type.".to_string()),
    };
    if steps.is_empty() {
        return Err("Nothing to transfer.".to_string());
    }
    let mut active = state.active.lock().unwrap();
    if active.iter().any(|active| active.kind == request.kind) {
        return Err(format!("Another {} is still running.", request.kind));
    }
    let is_move = |kind: &str| kind == "move";
    if !active.is_empty() && (is_move(&request.kind) || active.iter().any(|it| is_move(&it.kind))) {
        return Err("Wait for the other transfer to finish first.".to_string());
    }
    if state.editing.load(Ordering::SeqCst) {
        return Err("Wait for the delete or rename to finish first.".to_string());
    }
    let child = Arc::new(Mutex::new(None));
    let cancelled = Arc::new(AtomicBool::new(false));
    active.push(ActiveTransfer {
        id,
        kind: request.kind.clone(),
        child: child.clone(),
        cancelled: cancelled.clone(),
    });
    drop(active);

    let count = steps.len();
    let finished = TransferFinished {
        id,
        kind: request.kind.clone(),
        status: "success",
        errors: Vec::new(),
        count,
        completed: 0,
        failed: 0,
        remote,
        path,
        local_dir: request.local_dir.clone(),
    };
    let slot = state.active.clone();
    thread::spawn(move || run_transfer(app, slot, steps, child, cancelled, finished));
    Ok(TransferStarted { id, count })
}

fn run_transfer(
    app: AppHandle,
    slot: Arc<Mutex<Vec<ActiveTransfer>>>,
    steps: Vec<Step>,
    child_slot: Arc<Mutex<Option<Child>>>,
    cancelled: Arc<AtomicBool>,
    mut finished: TransferFinished,
) {
    let count = steps.len();
    for (index, step) in steps.iter().enumerate() {
        if cancelled.load(Ordering::SeqCst) {
            break;
        }
        let progress = |update: StatsUpdate| TransferProgress {
            id: finished.id,
            kind: finished.kind.clone(),
            index,
            count,
            name: step.name.clone(),
            bytes: update.bytes,
            total: update.total,
            speed: update.speed,
            eta: update.eta,
            current: update.current,
        };
        let _ = app.emit("transfer-progress", progress(StatsUpdate::default()));

        let mut command = rclone_command();
        command
            .arg(step.command)
            .arg(&step.source)
            .arg(&step.destination)
            .args(TRANSFER_FLAGS)
            .args(settings::bwlimit_args(&app))
            .args(&step.flags)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                finished.errors.push(spawn_error(error));
                finished.failed = count - index;
                break;
            }
        };
        let stderr = child.stderr.take();
        *child_slot.lock().unwrap() = Some(child);
        if cancelled.load(Ordering::SeqCst) {
            if let Some(child) = child_slot.lock().unwrap().as_mut() {
                let _ = child.kill();
            }
        }

        let mut last_error = String::new();
        if let Some(stderr) = stderr {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                match parse_log_line(&line) {
                    LogLine::Stats(update) => {
                        let _ = app.emit("transfer-progress", progress(update));
                    }
                    LogLine::Error(message) => last_error = friendly_error(&message),
                    LogLine::Other => {}
                }
            }
        }
        let status = child_slot
            .lock()
            .unwrap()
            .take()
            .and_then(|mut child| child.wait().ok());

        if cancelled.load(Ordering::SeqCst) {
            step.clean_up();
            break;
        }
        if status.is_some_and(|status| status.success()) {
            finished.completed += 1;
            if let Some(copy) = &step.opened {
                write_stamp(&copy.dir, &step.source, copy.size, &copy.modified);
            }
        } else {
            finished.failed += 1;
            finished.errors.push(if last_error.is_empty() {
                format!("Couldn't transfer {}.", step.name)
            } else {
                format!("{}: {last_error}", step.name)
            });
        }
    }

    finished.status = if cancelled.load(Ordering::SeqCst) {
        "cancelled"
    } else if finished.failed > 0 {
        "failed"
    } else {
        "success"
    };
    slot.lock()
        .unwrap()
        .retain(|active| active.id != finished.id);
    let _ = app.emit("transfer-finished", finished);
}

#[tauri::command]
pub fn cancel_transfer(state: State<'_, TransferState>, kind: String) -> bool {
    let active = state.active.lock().unwrap();
    let found = active.iter().find(|active| active.kind == kind);
    if let Some(transfer) = found {
        transfer.cancel();
    }
    found.is_some()
}

pub fn cancel_active(state: &TransferState) {
    for transfer in state.active.lock().unwrap().iter() {
        transfer.cancel();
    }
}

#[tauri::command]
pub fn show_in_folder(path: String) -> Result<(), String> {
    let dir = PathBuf::from(&path);
    if !dir.is_dir() {
        return Err("That folder doesn't exist anymore.".to_string());
    }
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let program = "xdg-open";
    let mut child = std::process::Command::new(program)
        .arg(&dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| format!("Couldn't open the folder: {error}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_never_overwrites() {
        let entry = |name: &str, is_dir| BrowseEntry {
            name: name.to_string(),
            size: None,
            mod_time: String::new(),
            is_dir,
        };
        let entries = [entry("Photos", true), entry("a.txt", false)];
        assert_eq!(check_rename(&entries, "a.txt", "b.txt"), Ok(false));
        assert_eq!(check_rename(&entries, "Photos", "photos"), Ok(true));
        assert!(check_rename(&entries, "a.txt", "PHOTOS").is_err());
        assert!(check_rename(&entries, "gone.txt", "b.txt").is_err());
        assert!(check_rename(&entries, "a.txt", "x/b.txt").is_err());
        assert!(check_rename(&entries, "a.txt", "..").is_err());
    }

    #[test]
    fn clean_path_normalizes_separators() {
        assert_eq!(clean_path(""), "");
        assert_eq!(clean_path("/"), "");
        assert_eq!(clean_path("\\Photos\\2024\\"), "Photos/2024");
        assert_eq!(clean_path("a//b/./c"), "a/b/c");
        assert_eq!(clean_path("My Folder/ spaced "), "My Folder/ spaced ");
    }

    #[test]
    fn listing_puts_folders_first() {
        let stdout = r#"[
            {"Path":"b.txt","Name":"b.txt","Size":5,"ModTime":"2026-01-02T03:04:05Z","IsDir":false},
            {"Path":"Zeta","Name":"Zeta","Size":-1,"ModTime":"2026-01-01T00:00:00Z","IsDir":true},
            {"Path":"a.txt","Name":"A.txt","Size":-1,"ModTime":"","IsDir":false},
            {"Path":"alpha","Name":"alpha","Size":0,"ModTime":"","IsDir":true}
        ]"#;
        let names: Vec<_> = parse_listing(stdout)
            .unwrap()
            .into_iter()
            .map(|entry| (entry.name, entry.size, entry.is_dir))
            .collect();
        assert_eq!(
            names,
            vec![
                ("alpha".to_string(), None, true),
                ("Zeta".to_string(), None, true),
                ("A.txt".to_string(), None, false),
                ("b.txt".to_string(), Some(5), false),
            ]
        );
        assert!(parse_listing("").unwrap().is_empty());
    }

    #[test]
    fn log_lines_give_stats_and_errors() {
        let stats = r#"{"level":"notice","msg":"x","stats":{"bytes":1044480,"totalBytes":2097152,"speed":0,"eta":null,"transferring":[{"name":"IMG_4101.jpg","speed":5470237.5}]}}"#;
        match parse_log_line(stats) {
            LogLine::Stats(update) => assert_eq!(
                update,
                StatsUpdate {
                    bytes: 1044480,
                    total: 2097152,
                    speed: 5470237.5,
                    eta: None,
                    current: "IMG_4101.jpg".to_string(),
                }
            ),
            _ => panic!("expected stats"),
        }
        let error = r#"{"level":"error","msg":"Attempt 1/1 failed with 1 errors and: directory not found"}"#;
        assert!(
            matches!(parse_log_line(error), LogLine::Error(message) if message.ends_with("directory not found"))
        );
        assert!(matches!(parse_log_line("not json"), LogLine::Other));
    }

    #[test]
    fn errors_are_shortened() {
        assert_eq!(
            friendly_error("2026/12/15 03:28:23 NOTICE: Failed to lsjson with 2 errors: last error was: error in ListJSON: directory not found"),
            "Directory not found"
        );
        assert_eq!(
            friendly_error(
                "Attempt 1/1 failed with 1 errors and: couldn't connect SSH: dial tcp: i/o timeout"
            ),
            "Couldn't connect SSH: dial tcp: i/o timeout"
        );
        assert_eq!(friendly_error("permission denied"), "Permission denied");
        assert_eq!(friendly_error(""), "");
    }

    #[test]
    fn local_items_know_their_size() {
        let dir = std::env::temp_dir().join(format!("glasswing-items-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        fs::write(&file, "hello").unwrap();
        let items = local_items(vec![
            file.to_string_lossy().into_owned(),
            dir.to_string_lossy().into_owned(),
            dir.join("gone.txt").to_string_lossy().into_owned(),
        ]);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            (items[0].name.as_str(), items[0].is_dir, items[0].size),
            ("a.txt", false, Some(5))
        );
        assert!(items[1].is_dir && items[1].size.is_none());
        assert!(!items[2].is_dir && items[2].size.is_none());
    }

    #[test]
    fn glob_names_are_escaped() {
        assert_eq!(escape_glob("plain.mov"), "plain.mov");
        assert_eq!(escape_glob("a*b?[c]{d}\\e"), "a\\*b\\?\\[c\\]\\{d\\}\\\\e");
    }

    fn item(name: &str, is_dir: bool) -> DownloadItem {
        DownloadItem {
            name: name.to_string(),
            is_dir,
        }
    }

    #[test]
    fn downloads_with_the_same_name_stay_apart() {
        let items = [
            item("a/photo.jpg", false),
            item("b/Photo.jpg", false),
            item("b/photo (2).jpg", false),
            item("v1.0", true),
            item("x/v1.0", true),
            item(".env", false),
            item("y/.env", false),
        ];
        assert_eq!(
            separate_names(&items),
            [
                "photo.jpg",
                "Photo (2).jpg",
                "photo (2) (2).jpg",
                "v1.0",
                "v1.0 (2)",
                ".env",
                ".env (2)",
            ]
        );
    }

    #[test]
    fn moves_never_land_on_themselves() {
        let steps = |items: &[DownloadItem], remote: &str, path: &str| {
            across_steps(true, ("r", "a"), items, (remote, path))
        };
        let moved = steps(&[item("b", true), item("c.txt", false)], "r", "z").unwrap();
        assert_eq!(
            (moved[0].command, moved[0].destination.as_str()),
            ("move", "r:z/b")
        );
        assert_eq!(
            (moved[1].command, moved[1].source.as_str()),
            ("moveto", "r:a/c.txt")
        );
        assert!(steps(&[item("b", true)], "r", "a").is_err());
        assert!(steps(&[item("b", true)], "r", "a/b").is_err());
        assert!(steps(&[item("b", true)], "r", "a/b/c").is_err());
        assert!(steps(&[item("b", true)], "r", "a/bc").is_ok());
        assert!(steps(&[item("b", true)], "other", "a/b").is_ok());
        assert!(steps(&[item("x/b", false)], "r", "a").is_ok());
        assert!(steps(&[item("x/b", false), item("y/B", false)], "r", "z").is_err());
        assert!(steps(&[item("../b", false)], "r", "z").is_err());
    }

    #[test]
    fn steps_reject_unsafe_names() {
        let dir = std::env::temp_dir();
        let items = vec![DownloadItem {
            name: "../evil".to_string(),
            is_dir: false,
        }];
        assert!(download_steps("r", "", &items, &dir.to_string_lossy()).is_err());
        let items = vec![DownloadItem {
            name: "photo.jpg".to_string(),
            is_dir: false,
        }];
        let steps = download_steps("r", "a/b", &items, &dir.to_string_lossy()).unwrap();
        assert_eq!(steps[0].source, "r:a/b/photo.jpg");
        assert!(steps[0].destination.ends_with("photo.jpg"));
    }
}
