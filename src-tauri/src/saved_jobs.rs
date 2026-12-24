use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

const FILE_NAME: &str = "saved-jobs.json";
const LEGACY_DIR: &str = "rclone-glasswing-gui";
const LEGACY_FILE: &str = "job-history.json";
const MAX_SAVED_JOBS: usize = 50;
const OPERATIONS: [&str; 4] = ["copy", "sync", "move", "bisync"];

static LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedJob {
    pub id: String,
    #[serde(default)]
    pub signature: String,
    #[serde(default)]
    pub name: String,
    pub operation: String,
    pub source: String,
    pub destination: String,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub delete_excluded: bool,
    #[serde(default)]
    pub extra_args: String,
    #[serde(default = "default_true")]
    pub saved: bool,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub last_run_at: Option<u64>,
    #[serde(default)]
    pub last_run_success: Option<bool>,
    #[serde(default)]
    pub run_count: u64,
    #[serde(default)]
    pub schedule: Option<Value>,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobSettings {
    pub operation: String,
    pub source: String,
    pub destination: String,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub delete_excluded: bool,
    #[serde(default)]
    pub extra_args: String,
}

impl JobSettings {
    fn normalized(&self) -> Result<JobSettings, String> {
        let source = self.source.trim();
        let destination = self.destination.trim();
        if source.is_empty() || destination.is_empty() {
            return Err("Source and destination are required.".to_string());
        }
        if !OPERATIONS.contains(&self.operation.as_str()) {
            return Err(format!("Unsupported operation: {}", self.operation));
        }
        Ok(JobSettings {
            operation: self.operation.clone(),
            source: source.to_string(),
            destination: destination.to_string(),
            dry_run: self.dry_run,
            delete_excluded: self.delete_excluded && self.operation == "sync",
            extra_args: self.extra_args.trim().to_string(),
        })
    }
}

pub fn signature(
    operation: &str,
    source: &str,
    destination: &str,
    dry_run: bool,
    delete_excluded: bool,
    extra_args: &str,
) -> String {
    [
        operation,
        source.trim(),
        destination.trim(),
        if dry_run { "true" } else { "false" },
        if delete_excluded { "true" } else { "false" },
        extra_args.trim(),
    ]
    .join("\0")
}

fn settings_signature(job: &JobSettings) -> String {
    signature(
        &job.operation,
        &job.source,
        &job.destination,
        job.dry_run,
        job.delete_excluded,
        &job.extra_args,
    )
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

fn new_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("job-{nanos:x}")
}

fn default_name(job: &JobSettings) -> String {
    fn short(value: &str) -> String {
        if value.chars().count() <= 28 {
            value.to_string()
        } else {
            format!("{}…", value.chars().take(27).collect::<String>())
        }
    }
    let mut operation = job.operation.clone();
    if let Some(first) = operation.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    format!(
        "{operation}: {} → {}",
        short(&job.source),
        short(&job.destination)
    )
}

fn file_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join(FILE_NAME))
        .map_err(|error| error.to_string())
}

fn legacy_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .config_dir()
        .ok()
        .map(|dir| dir.join(LEGACY_DIR).join(LEGACY_FILE))
}

fn parse(text: &str) -> Vec<SavedJob> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    items
        .into_iter()
        .filter_map(|item| serde_json::from_value::<SavedJob>(item).ok())
        .filter(|job| job.saved && OPERATIONS.contains(&job.operation.as_str()))
        .map(|mut job| {
            if job.signature.is_empty() {
                job.signature = signature(
                    &job.operation,
                    &job.source,
                    &job.destination,
                    job.dry_run,
                    job.delete_excluded,
                    &job.extra_args,
                );
            }
            job
        })
        .collect()
}

fn sort(jobs: &mut [SavedJob]) {
    jobs.sort_by_key(|job| std::cmp::Reverse(job.last_run_at.unwrap_or(job.created_at)));
}

fn read(app: &AppHandle) -> Result<Vec<SavedJob>, String> {
    let path = file_path(app)?;
    let mut jobs = match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let imported = legacy_path(app)
                .and_then(|legacy| std::fs::read_to_string(legacy).ok())
                .map(|text| parse(&text))
                .unwrap_or_default();
            write(app, imported.clone())?;
            imported
        }
        Err(error) => return Err(format!("Couldn't read saved jobs: {error}")),
    };
    sort(&mut jobs);
    Ok(jobs)
}

fn write(app: &AppHandle, mut jobs: Vec<SavedJob>) -> Result<Vec<SavedJob>, String> {
    sort(&mut jobs);
    jobs.truncate(MAX_SAVED_JOBS);
    let path = file_path(app)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_string_pretty(&jobs).map_err(|error| error.to_string())?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, text).map_err(|error| format!("Couldn't save jobs: {error}"))?;
    std::fs::rename(&temp, &path).map_err(|error| format!("Couldn't save jobs: {error}"))?;
    Ok(jobs)
}

fn notify(app: &AppHandle) {
    let _ = app.emit("saved-jobs-changed", ());
}

pub fn mark_run_started(app: &AppHandle, signature: &str) -> Option<(String, String)> {
    let _guard = LOCK.lock().unwrap();
    let mut jobs = read(app).ok()?;
    let job = jobs.iter_mut().find(|job| job.signature == signature)?;
    job.last_run_at = Some(now_ms());
    job.run_count += 1;
    job.last_run_success = None;
    let found = (job.id.clone(), job.name.clone());
    write(app, jobs).ok()?;
    notify(app);
    Some(found)
}

pub fn mark_run_finished(app: &AppHandle, id: &str, success: bool, cancelled: bool) {
    let _guard = LOCK.lock().unwrap();
    let Ok(mut jobs) = read(app) else { return };
    let Some(job) = jobs.iter_mut().find(|job| job.id == id) else {
        return;
    };
    job.last_run_success = if cancelled { None } else { Some(success) };
    if write(app, jobs).is_ok() {
        notify(app);
    }
}

pub fn list(app: &AppHandle) -> Result<Vec<SavedJob>, String> {
    let _guard = LOCK.lock().unwrap();
    read(app)
}

pub fn update(
    app: &AppHandle,
    change: impl FnOnce(&mut Vec<SavedJob>) -> Result<bool, String>,
) -> Result<Vec<SavedJob>, String> {
    let _guard = LOCK.lock().unwrap();
    let mut jobs = read(app)?;
    if !change(&mut jobs)? {
        return Ok(jobs);
    }
    let jobs = write(app, jobs)?;
    notify(app);
    Ok(jobs)
}

pub fn remove(app: &AppHandle, id: &str) -> Result<Vec<SavedJob>, String> {
    let jobs = update(app, |jobs| {
        let before = jobs.len();
        jobs.retain(|saved| saved.id != id);
        Ok(jobs.len() != before)
    })?;
    crate::schedules::dequeue(id);
    crate::schedules::refresh(app);
    Ok(jobs)
}

#[tauri::command]
pub fn list_saved_jobs(app: AppHandle) -> Result<Vec<SavedJob>, String> {
    list(&app)
}

#[tauri::command]
pub fn save_job(
    app: AppHandle,
    job: JobSettings,
    name: Option<String>,
) -> Result<Vec<SavedJob>, String> {
    save(&app, job, name)
}

pub fn save(
    app: &AppHandle,
    job: JobSettings,
    name: Option<String>,
) -> Result<Vec<SavedJob>, String> {
    let job = job.normalized()?;
    let _guard = LOCK.lock().unwrap();
    let mut jobs = read(app)?;
    let signature = settings_signature(&job);
    let existing = jobs
        .iter()
        .position(|saved| saved.signature == signature)
        .map(|index| jobs.remove(index));

    let name = name
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            existing
                .as_ref()
                .map(|saved| saved.name.clone())
                .filter(|name| !name.is_empty())
        })
        .unwrap_or_else(|| default_name(&job));

    let now = now_ms();
    jobs.push(SavedJob {
        id: existing
            .as_ref()
            .map(|saved| saved.id.clone())
            .unwrap_or_else(new_id),
        signature,
        name,
        operation: job.operation,
        source: job.source,
        destination: job.destination,
        dry_run: job.dry_run,
        delete_excluded: job.delete_excluded,
        extra_args: job.extra_args,
        saved: true,
        created_at: existing
            .as_ref()
            .map(|saved| saved.created_at)
            .filter(|at| *at > 0)
            .unwrap_or(now),
        last_run_at: existing
            .as_ref()
            .and_then(|saved| saved.last_run_at)
            .map(|_| now),
        last_run_success: existing.as_ref().and_then(|saved| saved.last_run_success),
        run_count: existing.as_ref().map(|saved| saved.run_count).unwrap_or(0),
        schedule: existing.and_then(|saved| saved.schedule),
    });
    write(app, jobs)
}

#[tauri::command]
pub fn update_saved_job(
    app: AppHandle,
    id: String,
    job: JobSettings,
) -> Result<Vec<SavedJob>, String> {
    let job = job.normalized()?;
    let _guard = LOCK.lock().unwrap();
    let mut jobs = read(&app)?;
    let signature = settings_signature(&job);
    if jobs
        .iter()
        .any(|saved| saved.signature == signature && saved.id != id)
    {
        return Err("Another saved job already uses these settings.".to_string());
    }
    let saved = jobs
        .iter_mut()
        .find(|saved| saved.id == id)
        .ok_or_else(|| "That saved job doesn't exist anymore.".to_string())?;
    saved.signature = signature;
    saved.operation = job.operation;
    saved.source = job.source;
    saved.destination = job.destination;
    saved.dry_run = job.dry_run;
    saved.delete_excluded = job.delete_excluded;
    saved.extra_args = job.extra_args;
    write(&app, jobs)
}

#[tauri::command]
pub fn rename_saved_job(app: AppHandle, id: String, name: String) -> Result<Vec<SavedJob>, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the job a name.".to_string());
    }
    let _guard = LOCK.lock().unwrap();
    let mut jobs = read(&app)?;
    let saved = jobs
        .iter_mut()
        .find(|saved| saved.id == id)
        .ok_or_else(|| "That saved job doesn't exist anymore.".to_string())?;
    saved.name = name.to_string();
    write(&app, jobs)
}

#[tauri::command]
pub fn delete_saved_job(app: AppHandle, id: String) -> Result<Vec<SavedJob>, String> {
    remove(&app, &id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_matches_old_app_format() {
        assert_eq!(
            signature("sync", " a: ", "b:", true, false, " --x "),
            "sync\0a:\0b:\0true\0false\0--x"
        );
    }

    #[test]
    fn parse_skips_bad_entries_and_fills_signature() {
        let text = r#"[
            {"id":"1","operation":"copy","source":"a","destination":"b","saved":true,"createdAt":5},
            {"id":"2","operation":"purge","source":"a","destination":"b"},
            {"broken":true},
            {"id":"3","operation":"sync","source":"a","destination":"b","saved":false}
        ]"#;
        let jobs = parse(text);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].signature, "copy\0a\0b\0false\0false\0");
    }

    #[test]
    fn default_name_is_capitalized_and_truncated() {
        let job = JobSettings {
            operation: "copy".into(),
            source: "x".repeat(40),
            destination: "gdrive:".into(),
            dry_run: false,
            delete_excluded: false,
            extra_args: String::new(),
        };
        let name = default_name(&job);
        assert!(name.starts_with("Copy: "));
        assert!(name.contains('…'));
        assert!(name.ends_with("→ gdrive:"));
    }
}
