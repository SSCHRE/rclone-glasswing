use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, UserAttentionType};

use crate::history::RunRecord;
use crate::saved_jobs::{self, JobSettings};
use crate::schedules::{self, ScheduleInput};
use crate::{rclone_command, spawn_error};

const FILE_NAME: &str = "migrations.json";
const REPORTS_DIR: &str = "migrations";
const GIB: u64 = 1024 * 1024 * 1024;
const DRIVE_DAILY_UPLOAD_BYTES: u64 = 750 * GIB;
const MAX_SAMPLES: usize = 50;
const MAX_NAME: usize = 80;
const ABOUT_TIMEOUT: Duration = Duration::from_secs(60);
const WRAPPER_TYPES: [&str; 5] = ["crypt", "alias", "chunker", "compress", "hasher"];
const PAUSED_WINDOW: [&str; 2] = ["max transfer duration reached", "max-duration"];
const PAUSED_LIMIT: [&str; 6] = [
    "stop-on-upload-limit",
    "upload limit",
    "uploadlimitexceeded",
    "userratelimitexceeded",
    "dailylimitexceeded",
    "quota exceeded",
];

static LOCK: Mutex<()> = Mutex::new(());
static TASK: Mutex<Option<Task>> = Mutex::new(None);

struct Task {
    id: Option<String>,
    kind: &'static str,
    child: Option<Arc<Mutex<Child>>>,
    cancelled: bool,
    total: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Scan {
    files: Option<u64>,
    bytes: Option<u64>,
    free: Option<u64>,
    scanned_at: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Samples {
    missing: Vec<String>,
    differ: Vec<String>,
    errors: Vec<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Verify {
    matched: u64,
    missing: u64,
    differ: u64,
    errors: u64,
    samples: Samples,
    #[serde(skip_serializing_if = "Option::is_none")]
    method: Option<String>,
    checked_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl Verify {
    fn clean(&self) -> bool {
        self.missing == 0 && self.differ == 0 && self.errors == 0
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Cleanup {
    deleted: u64,
    deleted_at: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Migration {
    id: String,
    name: String,
    source: String,
    destination: String,
    mode: String,
    job_id: String,
    window_hours: Option<u32>,
    start_time: Option<String>,
    dest_type: String,
    status: String,
    scan: Option<Scan>,
    created_at: u64,
    runs: u64,
    copied_bytes: u64,
    last_run_at: Option<u64>,
    last_outcome: Option<String>,
    last_error: Option<String>,
    verify: Option<Verify>,
    completed_at: Option<u64>,
    completion_shown_at: Option<u64>,
    cleanup: Option<Cleanup>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Described {
    #[serde(flatten)]
    migration: Migration,
    job_missing: bool,
    next_run_at: Option<u64>,
    running: bool,
    queued: bool,
    task: Option<&'static str>,
}

#[derive(Serialize)]
pub struct Tip {
    level: &'static str,
    text: &'static str,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    cancelled: bool,
    source: String,
    destination: String,
    files: u64,
    bytes: u64,
    free: Option<u64>,
    source_type: String,
    dest_type: String,
    same_remote: bool,
    bytes_per_second: Option<u64>,
    daily_cap_bytes: Option<u64>,
    tips: Vec<Tip>,
}

#[derive(Deserialize)]
pub struct Route {
    source: String,
    destination: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScanInput {
    files: Option<f64>,
    bytes: Option<f64>,
    free: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateInput {
    source: String,
    destination: String,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    nightly: bool,
    #[serde(default)]
    start_time: String,
    #[serde(default)]
    window_hours: Option<f64>,
    #[serde(default)]
    scan: ScanInput,
}

#[derive(Serialize)]
pub struct VerifySummary {
    matched: u64,
    missing: u64,
    differ: u64,
    errors: u64,
}

#[derive(Serialize)]
pub struct CleanupResult {
    deleted: u64,
}

#[derive(Clone, Serialize)]
struct TaskProgress {
    id: String,
    kind: &'static str,
    done: u64,
    total: u64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

fn new_id() -> String {
    let mut bytes = [0u8; 8];
    let _ = getrandom::fill(&mut bytes);
    let random: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("migration-{:x}-{random}", now_ms())
}

pub fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim();
    let text = text.strip_suffix("/s").unwrap_or(text);
    let split = text
        .find(|character: char| !(character.is_ascii_digit() || character == '.'))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let value: f64 = number.parse().ok()?;
    let unit = unit.trim().to_ascii_lowercase();
    let (power, rest) = match unit.chars().next() {
        None => (0, ""),
        Some('b') => (0, &unit[1..]),
        Some(prefix) => ("kmgtp".find(prefix)? as i32 + 1, &unit[1..]),
    };
    let allowed: &[&str] = if power == 0 {
        &[""]
    } else {
        &["", "b", "i", "ib"]
    };
    if !allowed.contains(&rest) || !value.is_finite() {
        return None;
    }
    Some((value * 1024f64.powi(power)).round() as u64)
}

fn classify(success: bool, cancelled: bool, output: &str) -> &'static str {
    if cancelled {
        return "stopped";
    }
    if success {
        return "complete";
    }
    let output = output.to_ascii_lowercase();
    if PAUSED_WINDOW.iter().any(|marker| output.contains(marker)) {
        "paused-window"
    } else if PAUSED_LIMIT.iter().any(|marker| output.contains(marker)) {
        "paused-limit"
    } else {
        "failed"
    }
}

fn migration_flags(dest_type: &str, window_hours: Option<u32>) -> Vec<String> {
    let mut flags = Vec::new();
    if dest_type == "drive" {
        flags.push("--drive-stop-on-upload-limit".to_string());
    }
    if let Some(hours) = window_hours {
        flags.extend([
            "--max-duration".to_string(),
            format!("{hours}h"),
            "--cutoff-mode".to_string(),
            "soft".to_string(),
        ]);
    }
    flags
}

fn tips_for(
    source_type: &str,
    dest_type: &str,
    same_remote: bool,
    bytes: u64,
    free: Option<u64>,
) -> Vec<Tip> {
    let mut tips = Vec::new();
    if free.is_some_and(|free| bytes > free) {
        tips.push(Tip {
            level: "bad",
            text: "This won't fit: the destination doesn't have enough free space.",
        });
    }
    tips.push(if same_remote {
        Tip {
            level: "good",
            text: "Both sides are on the same remote, so rclone copies on the server and your internet isn't used.",
        }
    } else {
        Tip {
            level: "info",
            text: "Everything goes through this PC: it downloads from the source and uploads to the destination, so your upload speed is the limit.",
        }
    });
    if dest_type == "drive" {
        tips.push(Tip {
            level: "warn",
            text: "Google Drive accepts about 750 GB of uploads per day. When it hits that, the migration pauses and carries on at the next run.",
        });
    }
    if source_type == "drive" {
        tips.push(Tip {
            level: "info",
            text:
                "Google Docs, Sheets and Slides get exported as Word, Excel and PowerPoint files.",
        });
    }
    if dest_type == "onedrive" {
        tips.push(Tip {
            level: "info",
            text: "OneDrive doesn't allow some characters in names. rclone swaps them for look-alikes so nothing gets skipped.",
        });
    }
    tips
}

fn parse_check_report(text: &str) -> Verify {
    let mut report = Verify::default();
    for line in text.lines() {
        let mut chars = line.chars();
        let (Some(marker), Some(' ')) = (chars.next(), chars.next()) else {
            continue;
        };
        let name = chars.as_str();
        if name.is_empty() {
            continue;
        }
        let (count, samples) = match marker {
            '=' => {
                report.matched += 1;
                continue;
            }
            '-' => (&mut report.missing, &mut report.samples.missing),
            '*' => (&mut report.differ, &mut report.samples.differ),
            '!' => (&mut report.errors, &mut report.samples.errors),
            _ => continue,
        };
        *count += 1;
        if samples.len() < MAX_SAMPLES {
            samples.push(name.to_string());
        }
    }
    report
}

fn remote_name(path: &str) -> &str {
    path.split_once(':')
        .map(|(remote, _)| remote)
        .unwrap_or(path)
}

fn is_inside(outer: &str, inner: &str) -> bool {
    if outer.ends_with(':') {
        inner.starts_with(outer)
    } else {
        inner.starts_with(&format!("{outer}/"))
    }
}

fn normalize_path(
    path: &str,
    remotes: &HashMap<String, (String, String)>,
) -> Result<String, String> {
    let path = path.trim();
    let Some((remote, folder)) = path.split_once(':') else {
        return Err("Pick a remote for both sides.".to_string());
    };
    if remote.is_empty() {
        return Err("Pick a remote for both sides.".to_string());
    }
    if !remotes.is_empty() && !remotes.contains_key(remote) {
        return Err(format!(
            "\u{201c}{remote}\u{201d} isn't a configured remote."
        ));
    }
    let folder: Vec<&str> = folder
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    Ok(format!("{remote}:{}", folder.join("/")))
}

fn check_distinct(source: &str, destination: &str) -> Result<(), String> {
    if source == destination {
        return Err("Pick two different places.".to_string());
    }
    if is_inside(source, destination) || is_inside(destination, source) {
        return Err("One folder is inside the other. Pick two separate places.".to_string());
    }
    Ok(())
}

fn rclone_output(args: &[&str]) -> Option<std::process::Output> {
    rclone_command().args(args).output().ok()
}

fn config_remotes() -> HashMap<String, (String, String)> {
    let Some(output) = rclone_output(&["config", "dump"]).filter(|output| output.status.success())
    else {
        return HashMap::new();
    };
    let Ok(Value::Object(dump)) = serde_json::from_slice::<Value>(&output.stdout) else {
        return HashMap::new();
    };
    dump.into_iter()
        .map(|(name, settings)| {
            let field = |key: &str| {
                settings
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            (name, (field("type"), field("remote")))
        })
        .collect()
}

fn effective_type(remotes: &HashMap<String, (String, String)>, name: &str, depth: u32) -> String {
    let Some((kind, wrapped)) = remotes.get(name) else {
        return String::new();
    };
    if depth < 5 && WRAPPER_TYPES.contains(&kind.as_str()) && wrapped.contains(':') {
        let inner = effective_type(remotes, remote_name(wrapped), depth + 1);
        if !inner.is_empty() {
            return inner;
        }
    }
    kind.clone()
}

fn typical_speed(app: &AppHandle) -> Option<u64> {
    let runs = crate::history::list_runs(app.clone()).ok()?;
    let mut speeds: Vec<u64> = runs
        .iter()
        .filter(|run| {
            run.get("status").and_then(Value::as_str) == Some("success")
                && run.get("dryRun").and_then(Value::as_bool) != Some(true)
        })
        .filter_map(|run| {
            run.get("speed")
                .and_then(Value::as_str)
                .and_then(parse_size)
        })
        .filter(|speed| *speed > 64 * 1024)
        .take(15)
        .collect();
    speeds.sort_unstable();
    speeds.get(speeds.len() / 2).copied()
}

fn error_text(stderr: &str) -> String {
    let line = stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let bytes = line.as_bytes();
    let dated = bytes.len() > 20
        && bytes[4] == b'/'
        && bytes[7] == b'/'
        && bytes[10] == b' '
        && bytes[13] == b':'
        && bytes[16] == b':';
    if !dated {
        return line.to_string();
    }
    line.split_once(" : ")
        .map(|(_, rest)| rest.trim().to_string())
        .unwrap_or_else(|| line.to_string())
}

fn begin_task(id: Option<String>, kind: &'static str) -> Result<(), String> {
    let mut task = TASK.lock().unwrap();
    if task.is_some() {
        return Err("Another migration check is still running.".to_string());
    }
    *task = Some(Task {
        id,
        kind,
        child: None,
        cancelled: false,
        total: 0,
    });
    Ok(())
}

fn end_task() {
    *TASK.lock().unwrap() = None;
}

fn task_cancelled() -> bool {
    TASK.lock()
        .unwrap()
        .as_ref()
        .is_some_and(|task| task.cancelled)
}

fn set_task(kind: &'static str, total: u64) {
    if let Some(task) = TASK.lock().unwrap().as_mut() {
        task.kind = kind;
        task.total = total;
    }
}

fn task_for(id: &str) -> Option<&'static str> {
    TASK.lock()
        .unwrap()
        .as_ref()
        .filter(|task| task.id.as_deref() == Some(id))
        .map(|task| task.kind)
}

struct Finished {
    success: bool,
    stdout: String,
    stderr: String,
}

fn run_tracked(args: &[String], mut on_line: impl FnMut(&str)) -> Result<Finished, String> {
    let mut child = rclone_command()
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(spawn_error)?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let child = Arc::new(Mutex::new(child));
    let cancelled = {
        let mut task = TASK.lock().unwrap();
        if let Some(task) = task.as_mut() {
            task.child = Some(Arc::clone(&child));
            task.cancelled
        } else {
            false
        }
    };
    if cancelled {
        let _ = child.lock().unwrap().kill();
    }
    let reader = thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut stdout) = stdout {
            let _ = stdout.read_to_string(&mut text);
        }
        text
    });
    let mut errors = String::new();
    if let Some(stderr) = stderr {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            on_line(&line);
            errors.push_str(&line);
            errors.push('\n');
            if errors.len() > 64 * 1024 {
                errors.drain(..errors.len() - 32 * 1024);
            }
        }
    }
    let stdout = reader.join().unwrap_or_default();
    let status = loop {
        match child.lock().unwrap().try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(_) => break None,
        }
        thread::sleep(Duration::from_millis(50));
    };
    if let Some(task) = TASK.lock().unwrap().as_mut() {
        task.child = None;
    }
    Ok(Finished {
        success: status.is_some_and(|status| status.success()),
        stdout,
        stderr: errors,
    })
}

fn run_with_timeout(args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = rclone_command()
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Ok(Some(status)) = child.try_wait() {
            break Some(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(100));
    };
    let text = reader.join().unwrap_or_default();
    status.filter(|status| status.success()).map(|_| text)
}

fn json_log_reader<'a>(
    app: &'a AppHandle,
    id: &'a str,
    errors: &'a mut Vec<String>,
    mut on_message: impl FnMut(&str) + 'a,
) -> impl FnMut(&str) + 'a {
    move |line: &str| {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let message = entry.get("msg").and_then(Value::as_str).unwrap_or_default();
        if entry.get("level").and_then(Value::as_str) == Some("error") && !message.is_empty() {
            errors.push(message.trim().to_string());
        }
        on_message(message);
        let Some(stats) = entry.get("stats") else {
            return;
        };
        let (kind, total) = {
            let task = TASK.lock().unwrap();
            task.as_ref()
                .map(|task| (task.kind, task.total))
                .unwrap_or(("verify", 0))
        };
        let number = |key: &str| stats.get(key).and_then(Value::as_u64).unwrap_or(0);
        let (done, total) = if kind == "delete" {
            (number("deletes"), total)
        } else {
            (number("checks"), number("totalChecks"))
        };
        let _ = app.emit(
            "migration-progress",
            TaskProgress {
                id: id.to_string(),
                kind,
                done,
                total,
            },
        );
    }
}

fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_data_dir().map_err(|error| error.to_string())
}

fn report_paths(app: &AppHandle, id: &str) -> Result<(PathBuf, PathBuf), String> {
    let dir = data_dir(app)?.join(REPORTS_DIR);
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    Ok((
        dir.join(format!("{id}-matched.txt")),
        dir.join(format!("{id}-combined.txt")),
    ))
}

fn read_all(app: &AppHandle) -> Vec<Migration> {
    let Ok(dir) = data_dir(app) else {
        return Vec::new();
    };
    std::fs::read_to_string(dir.join(FILE_NAME))
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<Value>>(&text).ok())
        .map(|items| {
            items
                .into_iter()
                .filter_map(|item| serde_json::from_value::<Migration>(item).ok())
                .filter(|migration| !migration.id.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn write_all(app: &AppHandle, migrations: &[Migration]) -> Result<(), String> {
    let dir = data_dir(app)?;
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let path = dir.join(FILE_NAME);
    let text = serde_json::to_string_pretty(migrations).map_err(|error| error.to_string())?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, text).map_err(|error| format!("Couldn't save the migration: {error}"))?;
    std::fs::rename(&temp, &path).map_err(|error| format!("Couldn't save the migration: {error}"))
}

fn list(app: &AppHandle) -> Vec<Migration> {
    let _guard = LOCK.lock().unwrap();
    read_all(app)
}

fn get(app: &AppHandle, id: &str) -> Option<Migration> {
    list(app).into_iter().find(|migration| migration.id == id)
}

fn update(app: &AppHandle, id: &str, change: impl FnOnce(&mut Migration)) -> Option<Migration> {
    let _guard = LOCK.lock().unwrap();
    let mut migrations = read_all(app);
    let migration = migrations.iter_mut().find(|migration| migration.id == id)?;
    change(migration);
    let updated = migration.clone();
    write_all(app, &migrations).ok()?;
    Some(updated)
}

fn set_status(app: &AppHandle, id: &str, status: &str) {
    update(app, id, |migration| migration.status = status.to_string());
}

fn changed(app: &AppHandle) {
    let _ = app.emit("migrations-changed", ());
}

fn find_by_job(app: &AppHandle, job_id: &str) -> Option<Migration> {
    list(app)
        .into_iter()
        .find(|migration| migration.job_id == job_id)
}

pub fn copying_for_job(app: &AppHandle, job_id: &str) -> Option<String> {
    find_by_job(app, job_id)
        .filter(|migration| migration.status == "copying")
        .map(|migration| migration.id)
}

pub fn owns_job(app: &AppHandle, job_id: &str) -> bool {
    copying_for_job(app, job_id).is_some()
}

fn clock_time() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

fn schedule_for(migration: &Migration) -> ScheduleInput {
    ScheduleInput::daily(migration.start_time.clone().unwrap_or_else(clock_time))
}

fn label(migration: &Migration) -> String {
    format!("\u{201c}{}\u{201d}", migration.name)
}

fn format_count(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

pub fn job_finished(app: &AppHandle, run: &RunRecord, success: bool, cancelled: bool) {
    if run.dry_run {
        return;
    }
    let Some(job_id) = run.job_id.as_deref() else {
        return;
    };
    let Some(migration) =
        find_by_job(app, job_id).filter(|migration| migration.status == "copying")
    else {
        return;
    };
    let outcome = classify(success, cancelled, &format!("{}\n{}", run.log, run.message));
    let copied = run.transferred.as_deref().and_then(parse_size).unwrap_or(0);
    let message = run.message.clone();
    update(app, &migration.id, |current| {
        current.runs += 1;
        current.copied_bytes += copied;
        current.last_run_at = Some(now_ms());
        current.last_outcome = Some(outcome.to_string());
        current.last_error = (outcome == "failed").then(|| {
            if message.trim().is_empty() {
                "rclone exited with an error.".to_string()
            } else {
                message.clone()
            }
        });
    });
    if outcome == "complete" {
        let _ = schedules::set(app, job_id, ScheduleInput::off());
        set_status(app, &migration.id, "copied");
        changed(app);
        let app = app.clone();
        let job_id = job_id.to_string();
        thread::spawn(move || {
            for _ in 0..100 {
                if crate::active_saved_job(&app).as_deref() != Some(job_id.as_str()) {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            let _ = verify(&app, &migration.id);
        });
        return;
    }
    changed(app);
    if outcome == "failed" {
        schedules::notify_in_background(
            app,
            &format!("{} hit a problem", label(&migration)),
            "It tries again at the next run.",
        );
    }
}

fn run_check(app: &AppHandle, migration: &Migration) -> Result<Option<Verify>, String> {
    let (matched, combined) = report_paths(app, &migration.id)?;
    let _ = std::fs::remove_file(&matched);
    let _ = std::fs::remove_file(&combined);
    let args: Vec<String> = vec![
        "check".into(),
        migration.source.clone(),
        migration.destination.clone(),
        "--one-way".into(),
        "--combined".into(),
        combined.to_string_lossy().into_owned(),
        "--match".into(),
        matched.to_string_lossy().into_owned(),
        "--use-json-log".into(),
        "--stats".into(),
        "1s".into(),
        "--stats-log-level".into(),
        "NOTICE".into(),
    ];
    let mut errors = Vec::new();
    let mut by_size = false;
    let result = {
        let reader = json_log_reader(app, &migration.id, &mut errors, |message| {
            if message.to_ascii_lowercase().contains("no common hash") {
                by_size = true;
            }
        });
        run_tracked(&args, reader)?
    };
    if task_cancelled() {
        return Ok(None);
    }
    let mut report = parse_check_report(&std::fs::read_to_string(&combined).unwrap_or_default());
    if !result.success && report.matched + report.missing + report.differ + report.errors == 0 {
        let error = errors
            .last()
            .cloned()
            .filter(|error| !error.is_empty())
            .unwrap_or_else(|| error_text(&result.stderr));
        return Err(if error.is_empty() {
            "rclone check failed.".to_string()
        } else {
            error
        });
    }
    report.method = Some(if by_size { "size" } else { "hash" }.to_string());
    report.checked_at = now_ms();
    Ok(Some(report))
}

fn flash(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if window.is_visible().unwrap_or(false) && !window.is_focused().unwrap_or(false) {
            let _ = window.request_user_attention(Some(UserAttentionType::Informational));
        }
    }
}

fn verify(app: &AppHandle, id: &str) -> Result<Option<VerifySummary>, String> {
    let migration = get(app, id).ok_or_else(|| "Migration not found.".to_string())?;
    if crate::active_saved_job(app).as_deref() == Some(migration.job_id.as_str()) {
        return Err("Wait for the copy to finish first.".to_string());
    }
    begin_task(Some(id.to_string()), "verify")?;
    let before = if migration.status == "verifying" {
        "copied".to_string()
    } else {
        migration.status.clone()
    };
    set_status(app, id, "verifying");
    changed(app);
    let result = run_check(app, &migration);
    let outcome = match result {
        Ok(None) => {
            set_status(app, id, &before);
            Ok(None)
        }
        Ok(Some(report)) => {
            let clean = report.clean();
            let status = match (clean, migration.mode.as_str()) {
                (true, "move") => "verified",
                (true, _) => "done",
                _ => "needs-attention",
            };
            let summary = VerifySummary {
                matched: report.matched,
                missing: report.missing,
                differ: report.differ,
                errors: report.errors,
            };
            let matched = report.matched;
            update(app, id, |current| {
                current.status = status.to_string();
                current.verify = Some(report);
                if clean {
                    current.completed_at = Some(now_ms());
                    current.completion_shown_at = None;
                }
            });
            if clean {
                schedules::notify_in_background(
                    app,
                    &format!("{} finished", label(&migration)),
                    &format!(
                        "All {} files arrived safely. Open it to see what's next.",
                        format_count(matched)
                    ),
                );
                flash(app);
            } else {
                schedules::notify_in_background(
                    app,
                    &format!("{} needs a look", label(&migration)),
                    "Some files are missing or different. Open the migration to see which.",
                );
            }
            Ok(Some(summary))
        }
        Err(error) => {
            let message = error.clone();
            update(app, id, |current| {
                current.status = "needs-attention".to_string();
                current.verify = Some(Verify {
                    error: Some(message),
                    checked_at: now_ms(),
                    ..Verify::default()
                });
            });
            Err(error)
        }
    };
    end_task();
    changed(app);
    outcome
}

fn delete_originals(
    app: &AppHandle,
    migration: &Migration,
    matched: &std::path::Path,
) -> Result<(), String> {
    let args: Vec<String> = vec![
        "delete".into(),
        migration.source.clone(),
        "--files-from-raw".into(),
        matched.to_string_lossy().into_owned(),
        "--use-json-log".into(),
        "--stats".into(),
        "1s".into(),
        "--stats-log-level".into(),
        "NOTICE".into(),
    ];
    let mut errors = Vec::new();
    let result = {
        let reader = json_log_reader(app, &migration.id, &mut errors, |_| {});
        run_tracked(&args, reader)?
    };
    if task_cancelled() {
        return Ok(());
    }
    if !result.success {
        let error = errors
            .last()
            .cloned()
            .unwrap_or_else(|| error_text(&result.stderr));
        return Err(if error.is_empty() {
            "Couldn't delete the originals.".to_string()
        } else {
            error
        });
    }
    let _ = rclone_output(&["rmdirs", &migration.source, "--leave-root"]);
    Ok(())
}

fn cleanup(app: &AppHandle, id: &str) -> Result<Option<CleanupResult>, String> {
    let migration =
        get(app, id).filter(|migration| migration.mode == "move" && migration.status == "verified");
    let Some(migration) = migration else {
        return Err("Only a verified move can delete its originals.".to_string());
    };
    begin_task(Some(id.to_string()), "cleanup")?;
    set_status(app, id, "cleaning");
    changed(app);
    let outcome = (|| {
        let Some(report) = run_check(app, &migration)? else {
            set_status(app, id, "verified");
            return Ok(None);
        };
        if !report.clean() {
            update(app, id, |current| {
                current.status = "needs-attention".to_string();
                current.verify = Some(report);
            });
            return Err("Something changed since the last check, so nothing was deleted. Have a look at the report.".to_string());
        }
        let matched = report.matched;
        set_task("delete", matched);
        let (matched_file, _) = report_paths(app, id)?;
        if let Err(error) = delete_originals(app, &migration, &matched_file) {
            set_status(app, id, "verified");
            return Err(error);
        }
        if task_cancelled() {
            set_status(app, id, "verified");
            return Ok(None);
        }
        update(app, id, |current| {
            current.status = "done".to_string();
            current.cleanup = Some(Cleanup {
                deleted: matched,
                deleted_at: now_ms(),
            });
        });
        Ok(Some(CleanupResult { deleted: matched }))
    })();
    if outcome.is_err() && get(app, id).is_some_and(|current| current.status == "cleaning") {
        set_status(app, id, "verified");
    }
    end_task();
    changed(app);
    outcome
}

fn describe(app: &AppHandle) -> Vec<Described> {
    let jobs = saved_jobs::list(app).unwrap_or_default();
    let active = crate::active_saved_job(app);
    let mut migrations = list(app);
    for migration in migrations.iter_mut() {
        if task_for(&migration.id).is_some() {
            continue;
        }
        let stale = match migration.status.as_str() {
            "cleaning" => Some("verified"),
            "verifying" => Some("copied"),
            _ => None,
        };
        if let Some(status) = stale {
            migration.status = status.to_string();
            set_status(app, &migration.id, status);
        }
    }
    migrations
        .into_iter()
        .map(|migration| {
            let job = jobs.iter().find(|job| job.id == migration.job_id);
            Described {
                job_missing: job.is_none(),
                next_run_at: job.and_then(schedules::next_run_of),
                running: active.as_deref() == Some(migration.job_id.as_str()),
                queued: schedules::is_queued(&migration.job_id),
                task: task_for(&migration.id),
                migration,
            }
        })
        .collect()
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn list_migrations(app: AppHandle) -> Result<Vec<Described>, String> {
    blocking(move || describe(&app)).await
}

#[tauri::command]
pub async fn scan_migration(app: AppHandle, route: Route) -> Result<ScanResult, String> {
    blocking(move || scan(&app, route)).await?
}

fn scan(app: &AppHandle, route: Route) -> Result<ScanResult, String> {
    let remotes = config_remotes();
    let source = normalize_path(&route.source, &remotes)?;
    let destination = normalize_path(&route.destination, &remotes)?;
    check_distinct(&source, &destination)?;
    begin_task(None, "scan")?;
    let about_target = format!("{}:", remote_name(&destination));
    let about =
        thread::spawn(move || run_with_timeout(&["about", &about_target, "--json"], ABOUT_TIMEOUT));
    let size = run_tracked(
        &["size".to_string(), source.clone(), "--json".to_string()],
        |_| {},
    );
    let cancelled = task_cancelled();
    end_task();
    let size = size?;
    let free = about
        .join()
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|about| about.get("free").and_then(Value::as_u64));
    if cancelled {
        return Ok(ScanResult {
            cancelled: true,
            ..ScanResult::default()
        });
    }
    if !size.success {
        let error = error_text(&size.stderr);
        return Err(if error.is_empty() {
            "Couldn't count the files on the source.".to_string()
        } else {
            error
        });
    }
    let counted: Value = serde_json::from_str(size.stdout.trim()).unwrap_or(Value::Null);
    let source_type = effective_type(&remotes, remote_name(&source), 0);
    let dest_type = effective_type(&remotes, remote_name(&destination), 0);
    let same_remote = remote_name(&source) == remote_name(&destination);
    let bytes = counted.get("bytes").and_then(Value::as_u64).unwrap_or(0);
    Ok(ScanResult {
        cancelled: false,
        files: counted.get("count").and_then(Value::as_u64).unwrap_or(0),
        bytes,
        free,
        tips: tips_for(&source_type, &dest_type, same_remote, bytes, free),
        daily_cap_bytes: (dest_type == "drive").then_some(DRIVE_DAILY_UPLOAD_BYTES),
        bytes_per_second: typical_speed(app),
        source,
        destination,
        source_type,
        dest_type,
        same_remote,
    })
}

#[tauri::command]
pub fn cancel_migration_task() {
    let child = {
        let mut task = TASK.lock().unwrap();
        let Some(task) = task.as_mut() else {
            return;
        };
        task.cancelled = true;
        task.child.clone()
    };
    if let Some(child) = child {
        let _ = child.lock().unwrap().kill();
    }
}

fn window_for(input: &CreateInput) -> Result<(Option<u32>, Option<String>), String> {
    if !input.nightly {
        return Ok((None, None));
    }
    let valid = input.start_time.len() == 5
        && input
            .start_time
            .split_once(':')
            .and_then(|(hours, minutes)| {
                Some((hours.parse::<u32>().ok()?, minutes.parse::<u32>().ok()?))
            })
            .is_some_and(|(hours, minutes)| hours < 24 && minutes < 60);
    if !valid {
        return Err("Pick a valid start time.".to_string());
    }
    let hours = input.window_hours.unwrap_or(6.0).round().clamp(1.0, 23.0) as u32;
    Ok((Some(hours), Some(input.start_time.clone())))
}

fn sanitize_scan(input: &ScanInput) -> Scan {
    let number = |value: Option<f64>| {
        value
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|value| value as u64)
    };
    Scan {
        files: number(input.files),
        bytes: number(input.bytes),
        free: number(input.free),
        scanned_at: now_ms(),
    }
}

#[tauri::command]
pub async fn create_migration(app: AppHandle, input: CreateInput) -> Result<Migration, String> {
    blocking(move || create(&app, input)).await?
}

fn create(app: &AppHandle, input: CreateInput) -> Result<Migration, String> {
    let remotes = config_remotes();
    let source = normalize_path(&input.source, &remotes)?;
    let destination = normalize_path(&input.destination, &remotes)?;
    check_distinct(&source, &destination)?;
    let (window_hours, start_time) = window_for(&input)?;
    if list(app).iter().any(|migration| {
        migration.source == source
            && migration.destination == destination
            && migration.status != "done"
    }) {
        return Err("There's already a migration between these folders.".to_string());
    }
    let dest_type = effective_type(&remotes, remote_name(&destination), 0);
    let job = JobSettings {
        operation: "copy".to_string(),
        source: source.clone(),
        destination: destination.clone(),
        extra_args: migration_flags(&dest_type, window_hours).join(" "),
        ..JobSettings::default()
    };
    let name: String = input.name.trim().chars().take(MAX_NAME).collect();
    let name = if name.is_empty() {
        format!(
            "Migrate {} \u{2192} {}",
            remote_name(&source),
            remote_name(&destination)
        )
    } else {
        name
    };
    let signature =
        saved_jobs::signature("copy", &source, &destination, false, false, &job.extra_args);
    let saved = saved_jobs::save(app, job, Some(name.clone()))?
        .into_iter()
        .find(|saved| saved.signature == signature)
        .ok_or_else(|| "Couldn't save the migration job.".to_string())?;
    let migration = Migration {
        id: new_id(),
        name,
        source,
        destination,
        mode: if input.mode == "move" { "move" } else { "copy" }.to_string(),
        job_id: saved.id.clone(),
        window_hours,
        start_time: start_time.clone(),
        dest_type,
        status: "copying".to_string(),
        scan: Some(sanitize_scan(&input.scan)),
        created_at: now_ms(),
        ..Migration::default()
    };
    {
        let _guard = LOCK.lock().unwrap();
        let mut migrations = read_all(app);
        migrations.insert(0, migration.clone());
        write_all(app, &migrations)?;
    }
    schedules::set(app, &saved.id, schedule_for(&migration))?;
    if start_time.is_none() {
        schedules::enqueue(app, &saved.id);
    }
    changed(app);
    Ok(migration)
}

#[tauri::command]
pub async fn run_migration_now(app: AppHandle, id: String) -> Result<(), String> {
    blocking(move || {
        let migration = get(&app, &id).ok_or_else(|| "Migration not found.".to_string())?;
        if !["copying", "copied", "needs-attention"].contains(&migration.status.as_str()) {
            return Err("This migration has nothing left to copy.".to_string());
        }
        set_status(&app, &id, "copying");
        schedules::set(&app, &migration.job_id, schedule_for(&migration))?;
        schedules::enqueue(&app, &migration.job_id);
        changed(&app);
        Ok(())
    })
    .await?
}

#[tauri::command]
pub async fn verify_migration(app: AppHandle, id: String) -> Result<Option<VerifySummary>, String> {
    blocking(move || verify(&app, &id)).await?
}

#[tauri::command]
pub fn mark_migration_seen(app: AppHandle, id: String) {
    update(&app, &id, |migration| {
        migration.completion_shown_at = Some(now_ms())
    });
}

#[tauri::command]
pub async fn cleanup_migration(
    app: AppHandle,
    id: String,
) -> Result<Option<CleanupResult>, String> {
    blocking(move || cleanup(&app, &id)).await?
}

#[tauri::command]
pub async fn remove_migration(app: AppHandle, id: String) -> Result<(), String> {
    blocking(move || {
        let Some(migration) = get(&app, &id) else {
            return Ok(());
        };
        if crate::active_saved_job(&app).as_deref() == Some(migration.job_id.as_str()) {
            return Err("Stop the running copy first.".to_string());
        }
        if task_for(&id).is_some() {
            return Err("Wait for the check to finish, or cancel it first.".to_string());
        }
        saved_jobs::remove(&app, &migration.job_id)?;
        {
            let _guard = LOCK.lock().unwrap();
            let migrations: Vec<Migration> = read_all(&app)
                .into_iter()
                .filter(|current| current.id != id)
                .collect();
            write_all(&app, &migrations)?;
        }
        if let Ok((matched, combined)) = report_paths(&app, &id) {
            let _ = std::fs::remove_file(matched);
            let _ = std::fs::remove_file(combined);
        }
        changed(&app);
        Ok(())
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_read_like_rclone_prints_them() {
        assert_eq!(parse_size("0 B"), Some(0));
        assert_eq!(parse_size("512 KiB"), Some(512 * 1024));
        assert_eq!(parse_size("1.5 GiB"), Some(3 * GIB / 2));
        assert_eq!(parse_size("6.400 MiB/s"), Some(6_710_886));
        assert_eq!(parse_size("2k"), Some(2048));
        assert_eq!(parse_size("fast"), None);
        assert_eq!(parse_size("3 XB"), None);
    }

    #[test]
    fn runs_are_classified_by_what_stopped_them() {
        assert_eq!(classify(true, false, ""), "complete");
        assert_eq!(classify(false, true, ""), "stopped");
        assert_eq!(
            classify(false, false, "ERROR : Max transfer duration reached"),
            "paused-window"
        );
        assert_eq!(
            classify(false, false, "googleapi: Error 403: userRateLimitExceeded"),
            "paused-limit"
        );
        assert_eq!(classify(false, false, "permission denied"), "failed");
    }

    #[test]
    fn check_reports_are_counted() {
        let report =
            parse_check_report("= a.txt\n= b.txt\n- c.txt\n* d.txt\n! e.txt\n+ extra.txt\nnoise\n");
        assert_eq!(
            (report.matched, report.missing, report.differ, report.errors),
            (2, 1, 1, 1)
        );
        assert_eq!(report.samples.missing, vec!["c.txt"]);
        assert!(!report.clean());
    }

    #[test]
    fn paths_must_be_separate_remotes_or_folders() {
        let remotes = HashMap::from([
            ("drive".to_string(), ("drive".to_string(), String::new())),
            ("box".to_string(), ("box".to_string(), String::new())),
        ]);
        assert_eq!(
            normalize_path(" drive:\\Photos//2024/ ", &remotes).unwrap(),
            "drive:Photos/2024"
        );
        assert!(normalize_path("nope:x", &remotes).is_err());
        assert!(normalize_path("C/x", &remotes).is_err());
        assert!(check_distinct("drive:", "drive:Backup").is_err());
        assert!(check_distinct("drive:A", "drive:A/B").is_err());
        assert!(check_distinct("drive:A", "drive:AB").is_ok());
        assert!(check_distinct("drive:", "box:").is_ok());
    }

    #[test]
    fn wrapped_remotes_report_what_they_wrap() {
        let remotes = HashMap::from([
            (
                "vault".to_string(),
                ("crypt".to_string(), "gdrive:secret".to_string()),
            ),
            ("gdrive".to_string(), ("drive".to_string(), String::new())),
        ]);
        assert_eq!(effective_type(&remotes, "vault", 0), "drive");
        assert_eq!(effective_type(&remotes, "missing", 0), "");
    }

    #[test]
    fn flags_follow_the_plan() {
        assert_eq!(
            migration_flags("drive", None),
            vec!["--drive-stop-on-upload-limit"]
        );
        assert_eq!(
            migration_flags("s3", Some(6)),
            vec!["--max-duration", "6h", "--cutoff-mode", "soft"]
        );
        assert_eq!(format_count(1234567), "1,234,567");
    }
}
