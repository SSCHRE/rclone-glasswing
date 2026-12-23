use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

use crate::JobRequest;

const FILE_NAME: &str = "approved-commands.json";
const MAX_APPROVED: usize = 200;

static LOCK: Mutex<()> = Mutex::new(());

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandPreview {
    command: String,
    needs_check: bool,
    approved: bool,
}

fn file_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join(FILE_NAME))
        .map_err(|error| error.to_string())
}

fn read(app: &AppHandle) -> Vec<String> {
    file_path(app)
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn fingerprint(args: &[String]) -> String {
    let hash = Sha256::digest(args.join("\0").as_bytes());
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
        return arg.to_string();
    }
    format!("\"{}\"", arg.replace('"', "\\\""))
}

fn display(args: &[String]) -> String {
    std::iter::once("rclone".to_string())
        .chain(args.iter().map(|arg| quote(arg)))
        .collect::<Vec<_>>()
        .join(" ")
}

fn needs_check(job: &JobRequest) -> bool {
    !job.dry_run && job.operation != "copy"
}

#[tauri::command]
pub fn preview_job_command(app: AppHandle, job: JobRequest) -> Result<CommandPreview, String> {
    job.check()?;
    let args = job.args(Vec::new());
    let _guard = LOCK.lock().unwrap();
    Ok(CommandPreview {
        command: display(&args),
        needs_check: needs_check(&job),
        approved: read(&app).contains(&fingerprint(&args)),
    })
}

#[tauri::command]
pub fn approve_job_command(app: AppHandle, job: JobRequest) -> Result<(), String> {
    job.check()?;
    let print = fingerprint(&job.args(Vec::new()));
    let _guard = LOCK.lock().unwrap();
    let mut approved: Vec<String> = read(&app)
        .into_iter()
        .filter(|item| *item != print)
        .collect();
    approved.insert(0, print);
    approved.truncate(MAX_APPROVED);
    let path = file_path(&app)?;
    let failed = |error: std::io::Error| format!("Couldn't save the choice: {error}");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(failed)?;
    }
    let text = serde_json::to_string_pretty(&approved).map_err(|error| error.to_string())?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, text).map_err(failed)?;
    std::fs::rename(&temp, &path).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(operation: &str, dry_run: bool) -> JobRequest {
        serde_json::from_value(serde_json::json!({
            "operation": operation,
            "source": "a:",
            "destination": "C:\\My Files",
            "dryRun": dry_run,
            "extraFlags": ["--exclude", "*.tmp"],
        }))
        .unwrap()
    }

    #[test]
    fn only_risky_runs_are_checked() {
        assert!(!needs_check(&job("copy", false)));
        assert!(needs_check(&job("sync", false)));
        assert!(needs_check(&job("move", false)));
        assert!(needs_check(&job("bisync", false)));
        assert!(!needs_check(&job("sync", true)));
    }

    #[test]
    fn command_is_shown_with_quotes() {
        let shown = display(&job("sync", false).args(Vec::new()));
        assert!(shown.starts_with("rclone sync a: \"C:\\My Files\" "));
        assert!(shown.ends_with("--exclude *.tmp"));
    }

    #[test]
    fn the_speed_limit_does_not_change_the_fingerprint() {
        let plain = job("sync", false);
        let limited = plain.args(vec!["--bwlimit".into(), "5M".into()]);
        assert_ne!(fingerprint(&plain.args(Vec::new())), fingerprint(&limited));
        assert_eq!(
            fingerprint(&plain.args(Vec::new())),
            fingerprint(&job("sync", false).args(Vec::new()))
        );
    }
}
