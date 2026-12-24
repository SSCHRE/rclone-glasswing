use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

const FILE_NAME: &str = "run-history.json";
const LEGACY_DIR: &str = "rclone-glasswing-gui";
const MAX_RUNS: usize = 300;
const MAX_LOG_CHARS: usize = 16_000;

static CACHE: Mutex<Option<Vec<RunRecord>>> = Mutex::new(None);

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub job_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    pub operation: String,
    pub source: String,
    pub destination: String,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub delete_excluded: bool,
    #[serde(default)]
    pub extra_args: String,
    #[serde(default)]
    pub scheduled: bool,
    pub started_at: u64,
    pub finished_at: u64,
    pub status: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub transferred: Option<String>,
    #[serde(default)]
    pub total: Option<String>,
    #[serde(default)]
    pub speed: Option<String>,
    #[serde(default)]
    pub files: Option<u64>,
    #[serde(default)]
    pub errors: u64,
    #[serde(default)]
    pub log: String,
}

#[derive(Default)]
pub struct RunTracker {
    pub transferred: Option<String>,
    pub speed: Option<String>,
    pub total: Option<String>,
    pub files: Option<u64>,
    pub errors: u64,
    pub last_error: Option<String>,
    file_lines: u64,
    tail: String,
}

const FILE_MARKERS: [&str; 5] = [
    ": Copied (",
    ": Moved (",
    ": Skipped copy as --dry-run",
    ": Skipped move as --dry-run",
    ": Skipped update modification time as --dry-run",
];

struct Stats<'a> {
    transferred: &'a str,
    speed: &'a str,
    total: &'a str,
    files: Option<u64>,
}

fn parse_stats(line: &str) -> Option<Stats<'_>> {
    let eta = line.rfind(", ETA")?;
    let head = &line[..eta];
    let body = &head[head.rfind(" - ")? + 3..];
    let mut parts = body.rsplitn(3, ',');
    let speed = parts.next()?.trim();
    let percent = parts.next()?.trim();
    let amounts = parts.next()?.trim();
    if percent != "-" && !percent.ends_with('%') {
        return None;
    }
    let (transferred, total) = amounts.split_once(" / ")?;
    let files = line[eta..].find("xfr#").and_then(|start| {
        let digits: String = line[eta + start + 4..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        digits.parse().ok()
    });
    Some(Stats {
        transferred: transferred.trim(),
        speed,
        total: total.trim(),
        files,
    })
}

impl RunTracker {
    pub fn read_line(&mut self, line: &str) {
        self.tail.push_str(line);
        if self.tail.len() > MAX_LOG_CHARS * 2 {
            self.tail = keep_last_lines(&self.tail, MAX_LOG_CHARS);
        }
        if let Some(index) = line.find("ERROR :") {
            self.errors += 1;
            self.last_error = Some(line[index + 7..].trim().to_string());
        } else if FILE_MARKERS.iter().any(|marker| line.contains(marker)) {
            self.file_lines += 1;
        } else if let Some(stats) = parse_stats(line) {
            self.transferred = Some(stats.transferred.to_string());
            self.speed =
                Some(stats.speed.to_string()).filter(|speed| !speed.is_empty() && speed != "-");
            self.total = Some(stats.total.to_string());
            if stats.files.is_some() {
                self.files = stats.files;
            }
        }
    }

    pub fn files(&self) -> Option<u64> {
        let counted = self.files.unwrap_or(0).max(self.file_lines);
        (counted > 0).then_some(counted)
    }

    pub fn log(&self) -> String {
        keep_last_lines(&self.tail, MAX_LOG_CHARS)
    }
}

fn keep_last_lines(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let start = text[start..]
        .find('\n')
        .map(|offset| start + offset + 1)
        .unwrap_or(start);
    text[start..].to_string()
}

fn file_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join(FILE_NAME))
        .map_err(|error| error.to_string())
}

fn parse(text: &str) -> Vec<RunRecord> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    items
        .into_iter()
        .filter_map(|item| serde_json::from_value::<RunRecord>(item).ok())
        .filter(|run| !run.id.is_empty())
        .collect()
}

fn load(app: &AppHandle) -> Result<Vec<RunRecord>, String> {
    let path = file_path(app)?;
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(parse(&text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let imported = app
                .path()
                .config_dir()
                .ok()
                .and_then(|dir| std::fs::read_to_string(dir.join(LEGACY_DIR).join(FILE_NAME)).ok())
                .map(|text| parse(&text))
                .unwrap_or_default();
            save(app, &imported)?;
            Ok(imported)
        }
        Err(error) => Err(format!("Couldn't read run history: {error}")),
    }
}

fn save(app: &AppHandle, runs: &[RunRecord]) -> Result<(), String> {
    let path = file_path(app)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_string(runs).map_err(|error| error.to_string())?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, text).map_err(|error| format!("Couldn't save run history: {error}"))?;
    std::fs::rename(&temp, &path).map_err(|error| format!("Couldn't save run history: {error}"))
}

fn with_runs<T>(
    app: &AppHandle,
    change: impl FnOnce(&mut Vec<RunRecord>) -> (bool, T),
) -> Result<T, String> {
    let mut cache = CACHE.lock().unwrap();
    if cache.is_none() {
        *cache = Some(load(app)?);
    }
    let runs = cache.as_mut().unwrap();
    let (changed, result) = change(runs);
    if changed {
        save(app, runs)?;
        let _ = app.emit("history-changed", ());
    }
    Ok(result)
}

fn summary(run: &RunRecord) -> Value {
    let mut value = serde_json::to_value(run).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut value {
        map.remove("log");
        map.insert("hasLog".into(), Value::Bool(!run.log.trim().is_empty()));
    }
    value
}

pub fn record(app: &AppHandle, mut run: RunRecord) {
    run.id = format!("run-{:x}-{:x}", run.started_at, run.finished_at);
    if run.status == "success" {
        run.log.clear();
    }
    let _ = with_runs(app, |runs| {
        runs.insert(0, run);
        runs.truncate(MAX_RUNS);
        (true, ())
    });
}

#[tauri::command]
pub fn list_runs(app: AppHandle) -> Result<Vec<Value>, String> {
    with_runs(&app, |runs| (false, runs.iter().map(summary).collect()))
}

#[tauri::command]
pub fn get_run_log(app: AppHandle, id: String) -> Result<String, String> {
    with_runs(&app, |runs| {
        (
            false,
            runs.iter()
                .find(|run| run.id == id)
                .map(|run| run.log.clone())
                .unwrap_or_default(),
        )
    })
}

#[tauri::command]
pub fn delete_run(app: AppHandle, id: String) -> Result<(), String> {
    with_runs(&app, |runs| {
        let before = runs.len();
        runs.retain(|run| run.id != id);
        (runs.len() != before, ())
    })
}

#[tauri::command]
pub fn clear_runs(app: AppHandle) -> Result<(), String> {
    with_runs(&app, |runs| {
        let changed = !runs.is_empty();
        runs.clear();
        (changed, ())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_reads_stats_files_and_errors() {
        let mut tracker = RunTracker::default();
        tracker.read_line("2026/12/15 01:49:44 INFO  : a.txt: Copied (new)\n");
        tracker.read_line("2026/12/15 01:49:44 ERROR : b.txt: Failed to copy: denied\n");
        tracker.read_line("2026/12/15 01:49:45 NOTICE: 2026/12/15 01:49:45 -    3.900 MiB / 5.722 MiB, 68%, 1.300 MiB/s, ETA 1s (xfr#2/3)\n");
        assert_eq!(tracker.transferred.as_deref(), Some("3.900 MiB"));
        assert_eq!(tracker.total.as_deref(), Some("5.722 MiB"));
        assert_eq!(tracker.files, Some(2));
        assert_eq!(tracker.errors, 1);
        assert_eq!(
            tracker.last_error.as_deref(),
            Some("b.txt: Failed to copy: denied")
        );
        tracker.read_line("2026/12/15 01:49:46 NOTICE: 2026/12/15 01:49:46 -    5.722 MiB / 5.722 MiB, 100%, 0 B/s, ETA -\n");
        assert_eq!(tracker.transferred.as_deref(), Some("5.722 MiB"));
        assert_eq!(tracker.files, Some(2));
    }

    #[test]
    fn tracker_counts_file_lines_without_xfr_stats() {
        let mut tracker = RunTracker::default();
        tracker.read_line("2026/12/15 01:49:44 INFO  : a.txt: Copied (new)\n");
        tracker.read_line("2026/12/15 01:49:44 INFO  : b.txt: Copied (replaced existing)\n");
        tracker.read_line(
            "2026/12/15 01:49:44 NOTICE: c.txt: Skipped copy as --dry-run is set (size 1)\n",
        );
        tracker.read_line("2026/12/15 01:49:44 NOTICE: d: Skipped set directory modification time as --dry-run is set\n");
        assert_eq!(tracker.files(), Some(3));
    }

    #[test]
    fn tracker_prefers_the_higher_file_count() {
        let mut tracker = RunTracker::default();
        for index in 0..42 {
            tracker.read_line(&format!(
                "2026/12/15 01:49:44 INFO  : f{index}.jpg: Copied (new)\n"
            ));
        }
        tracker.read_line("2026/12/15 01:49:45 INFO  : 2026/12/15 01:49:45 -    80 MiB / 92 MiB, 87%, 6 MiB/s, ETA 2s (xfr#37/42)\n");
        assert_eq!(tracker.files(), Some(42));
    }

    #[test]
    fn tracker_log_keeps_the_tail() {
        let mut tracker = RunTracker::default();
        for index in 0..5_000 {
            tracker.read_line(&format!("line {index} ü\n"));
        }
        let log = tracker.log();
        assert!(log.len() <= MAX_LOG_CHARS);
        assert!(log.starts_with("line "));
        assert!(log.ends_with("line 4999 ü\n"));
    }

    #[test]
    fn parse_reads_old_app_runs() {
        let text = r#"[{"id":"a","jobId":null,"name":null,"operation":"sync","source":"F:\\x","destination":"d:x","dryRun":false,"deleteExcluded":false,"extraArgs":"","scheduled":false,"startedAt":1,"finishedAt":2,"status":"success","message":"ok","transferred":"1 GiB","total":"1 GiB","speed":"0 B/s","files":null,"errors":0,"log":""},{"broken":true}]"#;
        let runs = parse(text);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, "success");
    }
}
