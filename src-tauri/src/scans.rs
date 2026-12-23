use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};

use crate::browse::{clean_path, friendly_error};
use crate::remotes::{clean_error, configured_remote};
use crate::{rclone_command, spawn_error};

const REPORT_EVERY: Duration = Duration::from_millis(200);
const MAX_MATCHES: usize = 1000;
const MAX_STDERR: usize = 16 * 1024;
const FILES_KEPT: usize = 50;
const FILES_TRIM_AT: usize = 200;
const MAX_LEVEL_FOLDERS: usize = 1000;
const MAX_REPORTED_FOLDERS: usize = 5000;

#[derive(Default)]
struct Slot {
    child: Option<Child>,
    cancelled: bool,
}

#[derive(Clone, Default)]
pub struct ScanState {
    running: Arc<Mutex<HashMap<String, Slot>>>,
    space: Arc<Mutex<Option<SpaceScan>>>,
}

struct SpaceScan {
    id: String,
    tree: Arc<Mutex<Folder>>,
}

impl ScanState {
    pub fn begin(&self, id: &str) -> Result<Ticket, String> {
        let mut running = self.running.lock().unwrap();
        if running.contains_key(id) {
            return Err("This is already running.".to_string());
        }
        running.insert(id.to_string(), Slot::default());
        Ok(Ticket {
            state: self.clone(),
            id: id.to_string(),
        })
    }

    fn cancel(&self, id: &str) {
        if let Some(slot) = self.running.lock().unwrap().get_mut(id) {
            slot.cancelled = true;
            if let Some(child) = slot.child.as_mut() {
                let _ = child.kill();
            }
        }
    }

    pub fn cancel_all(&self) {
        for slot in self.running.lock().unwrap().values_mut() {
            slot.cancelled = true;
            if let Some(child) = slot.child.as_mut() {
                let _ = child.kill();
            }
        }
    }
}

pub struct Ticket {
    state: ScanState,
    id: String,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.state.running.lock().unwrap().remove(&self.id);
    }
}

pub struct Finished {
    pub success: bool,
    pub cancelled: bool,
    stopped: bool,
    pub stderr: String,
}

impl Finished {
    pub fn message(&self, fallback: &str) -> String {
        let message = friendly_error(&clean_error(&self.stderr, ""));
        if message.is_empty() {
            fallback.to_string()
        } else {
            message
        }
    }
}

impl Ticket {
    pub fn run(
        &self,
        args: &[&str],
        mut on_line: impl FnMut(&str) -> bool,
    ) -> Result<Finished, String> {
        let mut child = rclone_command()
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(spawn_error)?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let errors = thread::spawn(move || stderr.map(read_tail).unwrap_or_default());
        {
            let mut running = self.state.running.lock().unwrap();
            let slot = running.entry(self.id.clone()).or_default();
            if slot.cancelled {
                let _ = child.kill();
            }
            slot.child = Some(child);
        }

        let mut stopped = false;
        if let Some(stdout) = stdout {
            let mut reader = BufReader::new(stdout);
            let mut line = Vec::new();
            while reader
                .read_until(b'\n', &mut line)
                .is_ok_and(|read| read > 0)
            {
                let text = String::from_utf8_lossy(&line);
                if !on_line(text.trim_end_matches(['\r', '\n'])) {
                    stopped = true;
                    break;
                }
                line.clear();
            }
        }

        let (child, cancelled) = {
            let mut running = self.state.running.lock().unwrap();
            let slot = running.entry(self.id.clone()).or_default();
            if stopped {
                if let Some(child) = slot.child.as_mut() {
                    let _ = child.kill();
                }
            }
            (slot.child.take(), slot.cancelled)
        };
        let success = child
            .and_then(|mut child| child.wait().ok())
            .is_some_and(|status| status.success());
        Ok(Finished {
            success,
            cancelled,
            stopped,
            stderr: errors.join().unwrap_or_default(),
        })
    }
}

fn read_tail(mut source: impl Read) -> String {
    let mut kept: Vec<u8> = Vec::new();
    let mut buffer = [0u8; 4096];
    while let Ok(read) = source.read(&mut buffer) {
        if read == 0 {
            break;
        }
        kept.extend_from_slice(&buffer[..read]);
        if kept.len() > MAX_STDERR * 2 {
            kept.drain(..kept.len() - MAX_STDERR);
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

pub async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
}

async fn target(remote: &str, path: &str) -> Result<String, String> {
    let remote = configured_remote(remote).await?;
    Ok(format!("{remote}:{}", clean_path(path)))
}

#[tauri::command]
pub fn cancel_scan(state: State<'_, ScanState>, id: String) {
    state.cancel(&id);
}

fn parse_entry(line: &str) -> Option<Value> {
    let line = line.trim().trim_end_matches(',');
    if !line.starts_with('{') {
        return None;
    }
    serde_json::from_str(line).ok()
}

fn wildcard_match(pattern: &[char], text: &[char]) -> bool {
    let (mut at, mut position) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while position < text.len() {
        if at < pattern.len() && pattern[at] == '*' {
            star = Some((at, position));
            at += 1;
        } else if at < pattern.len() && (pattern[at] == '?' || pattern[at] == text[position]) {
            at += 1;
            position += 1;
        } else if let Some((star_at, matched)) = star {
            at = star_at + 1;
            position = matched + 1;
            star = Some((star_at, matched + 1));
        } else {
            return false;
        }
    }
    pattern[at..].iter().all(|character| *character == '*')
}

struct Matcher(Vec<String>);

impl Matcher {
    fn new(query: &str) -> Option<Self> {
        let terms: Vec<String> = query
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        (!terms.is_empty()).then_some(Self(terms))
    }

    fn matches(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.0.iter().all(|term| {
            if term.contains(['*', '?']) {
                let pattern: Vec<char> = term.chars().collect();
                let text: Vec<char> = name.chars().collect();
                wildcard_match(&pattern, &text)
            } else {
                name.contains(term.as_str())
            }
        })
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Match {
    rel: String,
    name: String,
    size: Option<i64>,
    mod_time: String,
    is_dir: bool,
}

#[derive(Clone, Serialize)]
struct SearchBatch {
    id: String,
    items: Vec<Match>,
    scanned: u64,
}

#[derive(Serialize)]
pub struct SearchSummary {
    scanned: u64,
    limited: bool,
    cancelled: bool,
    warning: String,
}

#[tauri::command]
pub async fn search_remote(
    app: AppHandle,
    state: State<'_, ScanState>,
    id: String,
    remote: String,
    path: String,
    query: String,
) -> Result<SearchSummary, String> {
    let matcher = Matcher::new(&query).ok_or("Type something to search for.".to_string())?;
    let ticket = state.begin(&id)?;
    let target = target(&remote, &path).await?;
    blocking(move || {
        let mut batch: Vec<Match> = Vec::new();
        let mut scanned = 0;
        let mut found = 0;
        let mut reported = Instant::now();
        let report = |items: Vec<Match>, scanned| {
            let id = id.clone();
            let _ = app.emit("search-results", SearchBatch { id, items, scanned });
        };
        let finished = ticket.run(&["lsjson", "-R", "--no-mimetype", &target], |line| {
            if let Some(entry) = parse_entry(line) {
                scanned += 1;
                let text = |key: &str| entry.get(key).and_then(Value::as_str).unwrap_or("");
                let name = text("Name");
                if !name.is_empty() && matcher.matches(name) {
                    let is_dir = entry.get("IsDir").and_then(Value::as_bool).unwrap_or(false);
                    found += 1;
                    batch.push(Match {
                        rel: text("Path").to_string(),
                        name: name.to_string(),
                        size: entry
                            .get("Size")
                            .and_then(Value::as_i64)
                            .filter(|size| *size >= 0 && !is_dir),
                        mod_time: text("ModTime").to_string(),
                        is_dir,
                    });
                }
            }
            if reported.elapsed() >= REPORT_EVERY {
                reported = Instant::now();
                report(std::mem::take(&mut batch), scanned);
            }
            found < MAX_MATCHES
        })?;
        report(batch, scanned);
        let failed = !finished.success && !finished.cancelled && !finished.stopped;
        let warning = if failed {
            finished.message("Some folders couldn't be read.")
        } else {
            String::new()
        };
        if failed && scanned == 0 {
            return Err(warning);
        }
        Ok(SearchSummary {
            scanned,
            limited: finished.stopped,
            cancelled: finished.cancelled,
            warning,
        })
    })
    .await
}

#[derive(Serialize)]
pub struct FolderSize {
    bytes: u64,
    count: u64,
}

#[tauri::command]
pub async fn folder_size(
    state: State<'_, ScanState>,
    id: String,
    remote: String,
    path: String,
) -> Result<Option<FolderSize>, String> {
    let ticket = state.begin(&id)?;
    let target = target(&remote, &path).await?;
    blocking(move || {
        let mut output = String::new();
        let finished = ticket.run(&["size", "--json", &target], |line| {
            output.push_str(line);
            true
        })?;
        if finished.cancelled {
            return Ok(None);
        }
        if !finished.success {
            return Err(finished.message("rclone couldn't measure this folder."));
        }
        let value: Value = serde_json::from_str(&output).map_err(|error| error.to_string())?;
        let number = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
        Ok(Some(FolderSize {
            bytes: number("bytes"),
            count: number("count"),
        }))
    })
    .await
}

#[derive(Serialize, Default)]
pub struct RemoteUsage {
    supported: bool,
    total: Option<u64>,
    used: Option<u64>,
    free: Option<u64>,
}

fn is_local_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || path.starts_with("\\\\")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/'))
}

fn existing_folder(path: &str) -> Option<String> {
    let mut current = Some(std::path::Path::new(path));
    while let Some(candidate) = current {
        if candidate.is_dir() {
            return Some(candidate.to_string_lossy().into_owned());
        }
        current = candidate.parent();
    }
    None
}

#[tauri::command]
pub async fn path_usage(
    state: State<'_, ScanState>,
    id: String,
    path: String,
) -> Result<Option<RemoteUsage>, String> {
    let path = path.trim().to_string();
    let target = if is_local_path(&path) {
        match existing_folder(&path) {
            Some(folder) => folder,
            None => return Ok(None),
        }
    } else {
        match path.split_once(':') {
            Some((remote, _)) if !remote.is_empty() => match target(remote, "").await {
                Ok(target) => target,
                Err(_) => return Ok(None),
            },
            _ => return Ok(None),
        }
    };
    about(state.begin(&id)?, target).await.map(Some)
}

#[tauri::command]
pub async fn remote_usage(
    state: State<'_, ScanState>,
    id: String,
    remote: String,
) -> Result<RemoteUsage, String> {
    let ticket = state.begin(&id)?;
    let target = target(&remote, "").await?;
    about(ticket, target).await
}

async fn about(ticket: Ticket, target: String) -> Result<RemoteUsage, String> {
    blocking(move || {
        let mut output = String::new();
        let args = [
            "about",
            "--json",
            "--contimeout",
            "15s",
            "--timeout",
            "30s",
            "--low-level-retries",
            "1",
            &target,
        ];
        let finished = ticket.run(&args, |line| {
            output.push_str(line);
            true
        })?;
        if !finished.success {
            if finished.stderr.contains("doesn't support about") {
                return Ok(RemoteUsage::default());
            }
            return Err(finished.message("rclone couldn't check the free space."));
        }
        let value: Value = serde_json::from_str(&output).map_err(|error| error.to_string())?;
        let number = |key: &str| value.get(key).and_then(Value::as_u64);
        Ok(RemoteUsage {
            supported: true,
            total: number("total"),
            used: number("used"),
            free: number("free"),
        })
    })
    .await
}

#[derive(Default)]
struct Folder {
    bytes: u64,
    count: u64,
    file_bytes: u64,
    file_count: u64,
    files: Vec<(String, u64)>,
    folders: HashMap<String, Folder>,
}

#[derive(Debug, Serialize, PartialEq)]
struct SizedItem {
    name: String,
    bytes: u64,
    count: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceLevel {
    bytes: u64,
    folders: Vec<SizedItem>,
    files: Vec<SizedItem>,
    other_count: u64,
    other_bytes: u64,
}

impl Folder {
    fn add(&mut self, path: &str, size: u64) {
        let mut parts = path.split('/').filter(|part| !part.is_empty());
        let Some(name) = parts.next_back() else {
            return;
        };
        let mut folder = self;
        folder.bytes += size;
        folder.count += 1;
        for part in parts {
            folder = folder.folders.entry(part.to_string()).or_default();
            folder.bytes += size;
            folder.count += 1;
        }
        folder.file_bytes += size;
        folder.file_count += 1;
        folder.files.push((name.to_string(), size));
        if folder.files.len() > FILES_TRIM_AT {
            folder.trim();
        }
    }

    fn trim(&mut self) {
        self.files.sort_by_key(|file| Reverse(file.1));
        self.files.truncate(FILES_KEPT);
    }

    fn level(&mut self, path: &str) -> Option<SpaceLevel> {
        let mut folder = self;
        for part in path.split('/').filter(|part| !part.is_empty()) {
            folder = folder.folders.get_mut(part)?;
        }
        folder.trim();
        let mut folders: Vec<SizedItem> = folder
            .folders
            .iter()
            .map(|(name, child)| SizedItem {
                name: name.clone(),
                bytes: child.bytes,
                count: child.count,
            })
            .collect();
        folders.sort_by(|left, right| {
            right
                .bytes
                .cmp(&left.bytes)
                .then_with(|| left.name.cmp(&right.name))
        });
        folders.truncate(MAX_LEVEL_FOLDERS);
        let files: Vec<SizedItem> = folder
            .files
            .iter()
            .map(|(name, bytes)| SizedItem {
                name: name.clone(),
                bytes: *bytes,
                count: 1,
            })
            .collect();
        let shown: u64 = files.iter().map(|file| file.bytes).sum();
        Some(SpaceLevel {
            bytes: folder.bytes,
            other_count: folder.file_count - files.len() as u64,
            other_bytes: folder.file_bytes - shown,
            folders,
            files,
        })
    }

    fn sizes(&self) -> Vec<SizedItem> {
        let mut sizes = Vec::new();
        let mut queue = VecDeque::from([(String::new(), self)]);
        while let Some((path, folder)) = queue.pop_front() {
            if sizes.len() >= MAX_REPORTED_FOLDERS {
                break;
            }
            for (name, child) in &folder.folders {
                let path = if path.is_empty() {
                    name.clone()
                } else {
                    format!("{path}/{name}")
                };
                queue.push_back((path, child));
            }
            sizes.push(SizedItem {
                name: path,
                bytes: folder.bytes,
                count: folder.count,
            });
        }
        sizes
    }
}

#[derive(Clone, Serialize)]
struct SpaceProgress {
    id: String,
    files: u64,
    bytes: u64,
}

#[derive(Serialize)]
pub struct SpaceSummary {
    files: u64,
    bytes: u64,
    cancelled: bool,
    warning: String,
    folders: Vec<SizedItem>,
}

#[tauri::command]
pub async fn scan_space(
    app: AppHandle,
    state: State<'_, ScanState>,
    id: String,
    remote: String,
    path: String,
) -> Result<SpaceSummary, String> {
    let ticket = state.begin(&id)?;
    let tree = Arc::new(Mutex::new(Folder::default()));
    *state.space.lock().unwrap() = Some(SpaceScan {
        id: id.clone(),
        tree: tree.clone(),
    });
    let target = target(&remote, &path).await?;
    blocking(move || {
        let mut reported = Instant::now();
        let args = [
            "lsjson",
            "-R",
            "--files-only",
            "--fast-list",
            "--no-mimetype",
            "--no-modtime",
            &target,
        ];
        let finished = ticket.run(&args, |line| {
            if let Some(entry) = parse_entry(line) {
                let path = entry.get("Path").and_then(Value::as_str).unwrap_or("");
                let size = entry.get("Size").and_then(Value::as_u64).unwrap_or(0);
                let mut tree = tree.lock().unwrap();
                tree.add(path, size);
                if reported.elapsed() >= REPORT_EVERY * 2 {
                    reported = Instant::now();
                    let _ = app.emit(
                        "space-progress",
                        SpaceProgress {
                            id: id.clone(),
                            files: tree.count,
                            bytes: tree.bytes,
                        },
                    );
                }
            }
            true
        })?;
        let tree = tree.lock().unwrap();
        let failed = !finished.success && !finished.cancelled;
        let warning = if failed {
            finished.message("Some folders couldn't be read.")
        } else {
            String::new()
        };
        if failed && tree.count == 0 {
            return Err(warning);
        }
        Ok(SpaceSummary {
            files: tree.count,
            bytes: tree.bytes,
            cancelled: finished.cancelled,
            warning,
            folders: if finished.success {
                tree.sizes()
            } else {
                Vec::new()
            },
        })
    })
    .await
}

#[tauri::command]
pub fn space_level(state: State<'_, ScanState>, id: String, path: String) -> Option<SpaceLevel> {
    let space = state.space.lock().unwrap();
    let scan = space.as_ref().filter(|scan| scan.id == id)?;
    let level = scan.tree.lock().unwrap().level(&path);
    level
}

#[tauri::command]
pub fn release_space(state: State<'_, ScanState>, id: String) {
    state.cancel(&id);
    let mut space = state.space.lock().unwrap();
    if space.as_ref().is_some_and(|scan| scan.id == id) {
        *space = None;
    }
}

#[derive(Deserialize)]
pub struct Place {
    remote: String,
    path: String,
}

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq)]
struct CompareCounts {
    same: u64,
    different: u64,
    left: u64,
    right: u64,
    error: u64,
}

#[derive(Clone, Serialize)]
struct CompareBatch {
    id: String,
    items: Vec<(&'static str, String)>,
    counts: CompareCounts,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareSummary {
    cancelled: bool,
    counts: CompareCounts,
    size_only: bool,
    warning: String,
}

fn parse_compared(line: &str) -> Option<(&'static str, &str)> {
    let mark = line.get(..2)?;
    let path = line.get(2..).filter(|path| !path.is_empty())?;
    let kind = match mark {
        "= " => "same",
        "* " => "different",
        "+ " => "left",
        "- " => "right",
        "! " => "error",
        _ => return None,
    };
    Some((kind, path))
}

impl CompareCounts {
    fn add(&mut self, kind: &str) {
        match kind {
            "same" => self.same += 1,
            "different" => self.different += 1,
            "left" => self.left += 1,
            "right" => self.right += 1,
            _ => self.error += 1,
        }
    }

    fn total(&self) -> u64 {
        self.same + self.different + self.left + self.right + self.error
    }
}

fn compared_by_size(stderr: &str) -> bool {
    stderr.lines().any(|line| {
        let line = line.to_lowercase();
        line.contains("hash")
            && [
                "can't compare",
                "cant compare",
                "no common",
                "not supported",
                "unsupported",
                "using size",
                "size only",
                "size instead",
                "could not be checked",
            ]
            .iter()
            .any(|note| line.contains(note))
    })
}

#[tauri::command]
pub async fn compare_folders(
    app: AppHandle,
    state: State<'_, ScanState>,
    id: String,
    left: Place,
    right: Place,
    method: String,
    one_way: bool,
) -> Result<CompareSummary, String> {
    let ticket = state.begin(&id)?;
    let left = target(&left.remote, &left.path).await?;
    let right = target(&right.remote, &right.path).await?;
    let mut args = vec!["check", "--combined", "-", "--checkers", "8"];
    match method.as_str() {
        "checksum" => {}
        "size" => args.push("--size-only"),
        "download" => args.push("--download"),
        _ => return Err("Unknown compare method.".to_string()),
    }
    if one_way {
        args.push("--one-way");
    }
    let mut args: Vec<String> = args.into_iter().map(str::to_string).collect();
    if method == "download" {
        args.extend(crate::settings::bwlimit_args(&app));
    }
    args.extend([left, right]);
    blocking(move || {
        let mut counts = CompareCounts::default();
        let mut items = Vec::new();
        let mut reported = Instant::now();
        let report = |items, counts| {
            let id = id.clone();
            let _ = app.emit("compare-progress", CompareBatch { id, items, counts });
        };
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let finished = ticket.run(&args, |line| {
            if let Some((kind, path)) = parse_compared(line) {
                counts.add(kind);
                items.push((kind, path.to_string()));
            }
            if reported.elapsed() >= REPORT_EVERY {
                reported = Instant::now();
                report(std::mem::take(&mut items), counts);
            }
            true
        })?;
        report(items, counts);
        let differs = counts.different + counts.left + counts.right > 0;
        let failed = !finished.success && !finished.cancelled && (!differs || counts.error > 0);
        let warning = if failed {
            finished.message("rclone couldn't compare everything.")
        } else {
            String::new()
        };
        if failed && counts.total() == 0 {
            return Err(warning);
        }
        Ok(CompareSummary {
            cancelled: finished.cancelled,
            counts,
            size_only: compared_by_size(&finished.stderr),
            warning,
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_terms_match_names() {
        let matches = |query: &str, name: &str| Matcher::new(query).unwrap().matches(name);
        assert!(Matcher::new("   ").is_none());
        assert!(matches("holiday", "My Holiday.jpg"));
        assert!(matches("jpg 2024", "2024-trip.JPG"));
        assert!(!matches("jpg 2025", "2024-trip.JPG"));
        assert!(matches("*.pdf", "invoice.PDF"));
        assert!(!matches("*.pdf", "invoice.pdf.txt"));
        assert!(matches("img_????.*", "IMG_4101.jpg"));
        assert!(!matches("img_????.*", "IMG_410.jpg"));
        assert!(matches("*a*b*c", "xxaxxbxxbxc"));
        assert!(matches("*", ""));
        assert!(matches("é*", "Été.txt"));
    }

    #[test]
    fn listing_lines_are_parsed() {
        assert!(parse_entry("[").is_none());
        assert!(parse_entry("]").is_none());
        let entry = parse_entry(r#"{"Path":"a/b.txt","Name":"b.txt","Size":3},"#).unwrap();
        assert_eq!(entry["Path"], "a/b.txt");
    }

    #[test]
    fn tree_adds_up_sizes() {
        let mut tree = Folder::default();
        tree.add("a/b/one.bin", 10);
        tree.add("a/two.bin", 5);
        tree.add("three.bin", 1);
        let root = tree.level("").unwrap();
        assert_eq!((root.bytes, tree.count), (16, 3));
        assert_eq!(
            root.folders,
            [SizedItem {
                name: "a".to_string(),
                bytes: 15,
                count: 2
            }]
        );
        assert_eq!(tree.level("a/b").unwrap().bytes, 10);
        assert!(tree.level("a/nope").is_none());
        let sizes: Vec<_> = tree
            .sizes()
            .into_iter()
            .map(|item| (item.name, item.bytes))
            .collect();
        assert_eq!(
            sizes,
            [
                (String::new(), 16),
                ("a".to_string(), 15),
                ("a/b".to_string(), 10)
            ]
        );
    }

    #[test]
    fn tree_keeps_only_the_biggest_files() {
        let mut tree = Folder::default();
        for index in 0..1000u64 {
            tree.add(&format!("{index}.bin"), index);
        }
        let level = tree.level("").unwrap();
        assert_eq!(level.files.len(), FILES_KEPT);
        assert_eq!(level.files[0].bytes, 999);
        assert_eq!(level.other_count, 950);
        assert_eq!(
            level.files.iter().map(|file| file.bytes).sum::<u64>() + level.other_bytes,
            level.bytes
        );
    }

    #[test]
    fn compare_lines_are_parsed() {
        assert_eq!(parse_compared("= a b.txt"), Some(("same", "a b.txt")));
        assert_eq!(parse_compared("- sub/é.txt"), Some(("right", "sub/é.txt")));
        assert_eq!(parse_compared("é"), None);
        assert_eq!(parse_compared("= "), None);
        assert_eq!(parse_compared("? x"), None);
    }

    #[test]
    fn cancelling_early_still_counts() {
        let state = ScanState::default();
        let ticket = state.begin("a").unwrap();
        assert!(state.begin("a").is_err());
        state.cancel("a");
        assert!(state.running.lock().unwrap()["a"].cancelled);
        drop(ticket);
        assert!(state.begin("a").is_ok());
    }
}
