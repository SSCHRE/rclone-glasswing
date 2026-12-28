mod approvals;
mod browse;
mod explorer_menu;
mod history;
mod migrations;
mod notify;
mod open_copy;
mod preview;
mod remotes;
mod saved_jobs;
mod scans;
mod schedules;
mod settings;
mod updates;
mod vaults;
mod webhooks;
mod window_state;

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

const SUPPORTED_OPERATIONS: [&str; 4] = ["sync", "copy", "move", "bisync"];

struct ActiveJob {
    id: u64,
    child: Arc<Mutex<Child>>,
    killed: Arc<AtomicBool>,
    saved_job: Option<(String, String)>,
    operation: String,
    source: String,
    destination: String,
    scheduled: bool,
}

#[derive(Default)]
struct AppState {
    active_job: Mutex<Option<ActiveJob>>,
}

impl AppState {
    fn stop_active_job(&self) -> bool {
        let Some(job) = self.active_job.lock().unwrap().take() else {
            return false;
        };
        job.killed.store(true, Ordering::SeqCst);
        let _ = job.child.lock().unwrap().kill();
        true
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JobRequest {
    operation: String,
    source: String,
    destination: String,
    #[serde(default)]
    dry_run: bool,
    #[serde(default)]
    delete_excluded: bool,
    #[serde(default)]
    resync: bool,
    #[serde(default)]
    extra_flags: Vec<String>,
    #[serde(default)]
    extra_args: String,
}

impl JobRequest {
    fn check(&self) -> Result<(), String> {
        if !SUPPORTED_OPERATIONS.contains(&self.operation.as_str()) {
            return Err(format!("Unsupported operation: {}", self.operation));
        }
        if self.source.trim().is_empty() || self.destination.trim().is_empty() {
            return Err("Source and destination are required.".to_string());
        }
        Ok(())
    }

    fn args(&self, limit: Vec<String>) -> Vec<String> {
        let mut args = vec![
            self.operation.clone(),
            self.source.clone(),
            self.destination.clone(),
            "--stats".into(),
            "1s".into(),
            "--stats-one-line".into(),
            "--stats-one-line-date".into(),
            "--verbose".into(),
        ];
        if self.dry_run {
            args.push("--dry-run".into());
        }
        if self.delete_excluded && self.operation == "sync" {
            args.push("--delete-excluded".into());
        }
        if self.resync && self.operation == "bisync" {
            args.push("--resync".into());
        }
        args.extend(limit);
        args.extend(self.extra_flags.iter().cloned());
        args
    }
}

#[derive(Clone, Serialize)]
struct JobStarted {
    id: u64,
    operation: String,
    source: String,
    destination: String,
    scheduled: bool,
    name: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct MigrationCopyProgress {
    id: String,
    kind: &'static str,
    run_bytes: u64,
    speed: Option<String>,
}

pub(crate) fn split_args(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut args = Vec::new();
    let mut current: Option<String> = None;
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        if character.is_whitespace() {
            if let Some(arg) = current.take() {
                args.push(arg);
            }
            index += 1;
            continue;
        }
        let piece = current.get_or_insert_with(String::new);
        if character == '"' || character == '\'' {
            if let Some(offset) = chars[index + 1..]
                .iter()
                .position(|next| *next == character)
            {
                piece.extend(&chars[index + 1..index + 1 + offset]);
                index += offset + 2;
                continue;
            }
        }
        let end = chars[index..]
            .iter()
            .position(|next| next.is_whitespace())
            .map_or(chars.len(), |offset| index + offset);
        piece.extend(&chars[index..end]);
        index = end;
    }
    if let Some(arg) = current {
        args.push(arg);
    }
    args
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

pub(crate) fn job_active(app: &AppHandle) -> bool {
    app.state::<AppState>().active_job.lock().unwrap().is_some()
}

pub(crate) fn active_saved_job(app: &AppHandle) -> Option<String> {
    app.state::<AppState>()
        .active_job
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|job| job.saved_job.as_ref().map(|(id, _)| id.clone()))
}

pub(crate) fn running_job_label(app: &AppHandle) -> Option<String> {
    let state = app.state::<AppState>();
    let active = state.active_job.lock().unwrap();
    let job = active.as_ref()?;
    Some(match &job.saved_job {
        Some((_, name)) if !name.trim().is_empty() => format!("\u{201c}{name}\u{201d}"),
        _ => "A job".to_string(),
    })
}

pub(crate) fn start_saved_job(app: &AppHandle, job: &saved_jobs::SavedJob) -> Result<(), String> {
    let request = JobRequest {
        operation: job.operation.clone(),
        source: job.source.clone(),
        destination: job.destination.clone(),
        dry_run: job.dry_run,
        delete_excluded: job.delete_excluded,
        resync: false,
        extra_flags: split_args(&job.extra_args),
        extra_args: job.extra_args.clone(),
    };
    launch(app, request, true).map(|_| ())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActiveJobInfo {
    id: u64,
    operation: String,
    source: String,
    destination: String,
    scheduled: bool,
    name: Option<String>,
}

#[tauri::command]
fn get_active_job(state: State<'_, AppState>) -> Option<ActiveJobInfo> {
    state
        .active_job
        .lock()
        .unwrap()
        .as_ref()
        .map(|job| ActiveJobInfo {
            id: job.id,
            operation: job.operation.clone(),
            source: job.source.clone(),
            destination: job.destination.clone(),
            scheduled: job.scheduled,
            name: job.saved_job.as_ref().map(|(_, name)| name.clone()),
        })
}

const MAX_PENDING_OUTPUT: usize = 4 * 1024 * 1024;

#[derive(Clone, Serialize)]
struct JobOutput {
    id: u64,
    #[serde(rename = "type")]
    kind: &'static str,
    text: String,
    skipped: u64,
}

#[derive(Default)]
struct PendingOutput {
    text: String,
    skipped: u64,
    tracker: history::RunTracker,
    needs_resync: bool,
}

impl PendingOutput {
    fn push(&mut self, line: &str) {
        self.tracker.read_line(line);
        if line.contains("--resync") && line.to_ascii_lowercase().contains("must run") {
            self.needs_resync = true;
        }
        self.text.push_str(line);
        if self.text.len() > MAX_PENDING_OUTPUT {
            let keep_from = self.text.len() - MAX_PENDING_OUTPUT / 2;
            let cut = self.text[keep_from..]
                .find('\n')
                .map(|offset| keep_from + offset + 1)
                .unwrap_or(self.text.len());
            self.skipped += self.text[..cut].matches('\n').count() as u64;
            self.text.drain(..cut);
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct JobFinished {
    id: u64,
    code: i32,
    success: bool,
    message: String,
    cancelled: bool,
    needs_resync: bool,
}

#[derive(Serialize)]
struct StartResult {
    id: u64,
}

#[derive(Serialize)]
struct StopResult {
    stopped: bool,
}

#[cfg(unix)]
fn rclone_program() -> std::ffi::OsString {
    use std::path::PathBuf;
    use std::sync::OnceLock;
    static PROGRAM: OnceLock<std::ffi::OsString> = OnceLock::new();
    PROGRAM
        .get_or_init(|| {
            let on_path = std::env::var_os("PATH").is_some_and(|path| {
                std::env::split_paths(&path).any(|dir| dir.join("rclone").is_file())
            });
            if on_path {
                return "rclone".into();
            }
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let mut candidates: Vec<PathBuf> = Vec::new();
            if let Some(home) = home {
                candidates.push(home.join(".local/bin/rclone"));
                candidates.push(home.join("bin/rclone"));
            }
            for dir in [
                "/usr/local/bin",
                "/usr/bin",
                "/snap/bin",
                "/opt/homebrew/bin",
                "/home/linuxbrew/.linuxbrew/bin",
            ] {
                candidates.push(PathBuf::from(dir).join("rclone"));
            }
            candidates
                .into_iter()
                .find(|candidate| candidate.is_file())
                .map(PathBuf::into_os_string)
                .unwrap_or_else(|| "rclone".into())
        })
        .clone()
}

#[cfg(not(unix))]
fn rclone_program() -> std::ffi::OsString {
    "rclone".into()
}

pub(crate) fn rclone_command() -> Command {
    let mut command = Command::new(rclone_program());
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

pub(crate) fn spawn_error(error: std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        "rclone was not found on PATH.".to_string()
    } else {
        format!("Failed to start rclone: {error}")
    }
}

async fn run_rclone(args: &[&str], fallback_error: &str) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let fallback_error = fallback_error.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let output = rclone_command().args(&args).output().map_err(spawn_error)?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(if stderr.is_empty() {
                fallback_error
            } else {
                stderr
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    })
    .await
    .map_err(|error| error.to_string())?
}

fn main_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("main")
}

#[tauri::command]
fn get_app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
async fn get_rclone_version() -> Result<String, String> {
    let stdout = run_rclone(&["version"], "Failed to run rclone version").await?;
    let first_line = stdout.lines().next().unwrap_or("").trim();
    Ok(if first_line.is_empty() {
        "rclone (unknown version)".to_string()
    } else {
        first_line.to_string()
    })
}

#[tauri::command]
async fn list_remotes() -> Result<Vec<String>, String> {
    let stdout = run_rclone(&["listremotes"], "Failed to list remotes").await?;
    Ok(stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| line.strip_suffix(':').unwrap_or(line).to_string())
        .collect())
}

#[tauri::command]
async fn pick_folder(app: AppHandle) -> Option<String> {
    let mut dialog = app.dialog().file();
    if let Some(window) = main_window(&app) {
        dialog = dialog.set_parent(&window);
    }
    dialog
        .blocking_pick_folder()
        .and_then(|path| path.into_path().ok())
        .map(|path| path.to_string_lossy().into_owned())
}

#[tauri::command]
async fn pick_files(app: AppHandle) -> Vec<String> {
    let mut dialog = app.dialog().file();
    if let Some(window) = main_window(&app) {
        dialog = dialog.set_parent(&window);
    }
    dialog
        .blocking_pick_files()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|path| path.into_path().ok())
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

fn collect_output<R: Read + Send + 'static>(
    pending: Arc<Mutex<PendingOutput>>,
    stream: R,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            match reader.read_until(b'\n', &mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(_) => pending
                    .lock()
                    .unwrap()
                    .push(&String::from_utf8_lossy(&buffer)),
            }
        }
    })
}

fn flush_output(app: &AppHandle, id: u64, pending: &Mutex<PendingOutput>) {
    let (text, skipped) = {
        let mut pending = pending.lock().unwrap();
        (
            std::mem::take(&mut pending.text),
            std::mem::take(&mut pending.skipped),
        )
    };
    if !text.is_empty() || skipped > 0 {
        let _ = app.emit(
            "job-output",
            JobOutput {
                id,
                kind: "output",
                text,
                skipped,
            },
        );
    }
}

#[tauri::command]
fn start_job(app: AppHandle, job: JobRequest) -> Result<StartResult, String> {
    launch(&app, job, false).map(|id| StartResult { id })
}

fn launch(app: &AppHandle, job: JobRequest, scheduled: bool) -> Result<u64, String> {
    let app = app.clone();
    let state = app.state::<AppState>();
    let mut active_job = state.active_job.lock().unwrap();
    if active_job.is_some() {
        return Err("A job is already running.".to_string());
    }

    job.check()?;
    let args = job.args(settings::bwlimit_args(&app));

    let mut child = rclone_command()
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(spawn_error)?;

    let id = now_millis();

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let child = Arc::new(Mutex::new(child));
    let killed = Arc::new(AtomicBool::new(false));

    let saved_job = saved_jobs::mark_run_started(
        &app,
        &saved_jobs::signature(
            &job.operation,
            &job.source,
            &job.destination,
            job.dry_run,
            job.delete_excluded && job.operation == "sync",
            &job.extra_args,
        ),
    );

    *active_job = Some(ActiveJob {
        id,
        child: Arc::clone(&child),
        killed: Arc::clone(&killed),
        saved_job: saved_job.clone(),
        operation: job.operation.clone(),
        source: job.source.clone(),
        destination: job.destination.clone(),
        scheduled,
    });
    drop(active_job);

    let migration_id = saved_job
        .as_ref()
        .filter(|_| !job.dry_run)
        .and_then(|(job_id, _)| migrations::copying_for_job(&app, job_id));

    let run_info = history::RunRecord {
        id: String::new(),
        job_id: saved_job.as_ref().map(|(job_id, _)| job_id.clone()),
        name: saved_job.as_ref().map(|(_, name)| name.clone()),
        operation: job.operation.clone(),
        source: job.source.trim().to_string(),
        destination: job.destination.trim().to_string(),
        dry_run: job.dry_run,
        delete_excluded: job.delete_excluded && job.operation == "sync",
        extra_args: job.extra_args.trim().to_string(),
        scheduled,
        started_at: id,
        finished_at: id,
        status: String::new(),
        message: String::new(),
        transferred: None,
        total: None,
        speed: None,
        files: None,
        errors: 0,
        log: String::new(),
    };

    let _ = app.emit(
        "job-started",
        JobStarted {
            id,
            operation: job.operation,
            source: job.source,
            destination: job.destination,
            scheduled,
            name: saved_job.as_ref().map(|(_, name)| name.clone()),
        },
    );

    let pending = Arc::new(Mutex::new(PendingOutput::default()));
    let mut readers = Vec::new();
    if let Some(stdout) = stdout {
        readers.push(collect_output(Arc::clone(&pending), stdout));
    }
    if let Some(stderr) = stderr {
        readers.push(collect_output(Arc::clone(&pending), stderr));
    }

    thread::spawn(move || {
        let mut progress_at = 0;
        let status = loop {
            flush_output(&app, id, &pending);
            if let Some(migration_id) = &migration_id {
                let now = now_millis();
                if now - progress_at >= 1000 {
                    progress_at = now;
                    let (transferred, speed) = {
                        let pending = pending.lock().unwrap();
                        (
                            pending.tracker.transferred.clone(),
                            pending.tracker.speed.clone(),
                        )
                    };
                    if let Some(run_bytes) = transferred.as_deref().and_then(migrations::parse_size)
                    {
                        let _ = app.emit(
                            "migration-progress",
                            MigrationCopyProgress {
                                id: migration_id.clone(),
                                kind: "copy",
                                run_bytes,
                                speed,
                            },
                        );
                    }
                }
            }
            match child.lock().unwrap().try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {}
                Err(error) => break Err(error),
            }
            thread::sleep(Duration::from_millis(100));
        };

        for reader in readers {
            let _ = reader.join();
        }
        flush_output(&app, id, &pending);

        let cancelled = killed.load(Ordering::SeqCst);
        let finished = match status {
            Ok(status) => {
                let code = status.code().unwrap_or(-1);
                let success = status.success() && !cancelled;
                let needs_resync = !success && !cancelled && pending.lock().unwrap().needs_resync;
                let message = if cancelled {
                    "Job cancelled."
                } else if success {
                    "Job completed successfully."
                } else if needs_resync {
                    "Bisync needs a resync first. Resync is now ticked, run the job again."
                } else {
                    "Job failed."
                };
                JobFinished {
                    id,
                    code,
                    success,
                    message: message.to_string(),
                    cancelled,
                    needs_resync,
                }
            }
            Err(error) => JobFinished {
                id,
                code: -1,
                success: false,
                message: error.to_string(),
                cancelled: false,
                needs_resync: false,
            },
        };
        notify::job_finished(
            &app,
            run_info.name.as_deref(),
            &run_info.operation,
            &finished,
        );
        if let Some((saved_job_id, _)) = &saved_job {
            saved_jobs::mark_run_finished(&app, saved_job_id, finished.success, finished.cancelled);
        }
        record_run(&app, &run_info, &finished, id, &pending);
        let _ = app.emit("job-finished", finished);

        let state = app.state::<AppState>();
        let mut active_job = state.active_job.lock().unwrap();
        if active_job.as_ref().is_some_and(|job| job.id == id) {
            *active_job = None;
        }
        drop(active_job);
        schedules::job_finished(&app);
    });

    Ok(id)
}

fn record_run(
    app: &AppHandle,
    run_info: &history::RunRecord,
    finished: &JobFinished,
    started_at: u64,
    pending: &Mutex<PendingOutput>,
) {
    let finished_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(started_at);
    let status = if finished.cancelled {
        "cancelled"
    } else if finished.success {
        "success"
    } else {
        "failed"
    };
    let pending = pending.lock().unwrap();
    let tracker = &pending.tracker;
    let mut run = run_info.clone();
    run.finished_at = finished_at;
    run.status = status.to_string();
    run.message = match (&tracker.last_error, status) {
        (Some(error), "failed") => error.clone(),
        _ => finished.message.clone(),
    };
    run.transferred = tracker.transferred.clone();
    run.total = tracker.total.clone();
    run.speed = tracker.speed.clone();
    run.files = tracker.files();
    run.errors = tracker.errors;
    run.log = tracker.log();
    drop(pending);
    if !finished.cancelled {
        webhooks::job_finished(app, &run, finished.success);
    }
    migrations::job_finished(app, &run, finished.success, finished.cancelled);
    history::record(app, run);
}

#[tauri::command]
fn stop_job(state: State<'_, AppState>) -> StopResult {
    StopResult {
        stopped: state.stop_active_job(),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
#[cfg(target_os = "linux")]
fn prepare_linux_webview() {
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none()
        && std::path::Path::new("/proc/driver/nvidia").exists()
    {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
}

pub fn run() {
    #[cfg(target_os = "linux")]
    prepare_linux_webview();
    let builder = tauri::Builder::default();
    #[cfg(not(debug_assertions))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
        schedules::show_window(app);
        explorer_menu::queue(app, explorer_menu::upload_paths(args));
    }));
    builder
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![schedules::HIDDEN_ARG]),
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .manage(AppState::default())
        .manage(window_state::WindowState::default())
        .manage(browse::TransferState::default())
        .manage(preview::PreviewState::default())
        .manage(scans::ScanState::default())
        .manage(open_copy::OpenState::default())
        .manage(updates::UpdateState::default())
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                let version = app.package_info().version.to_string();
                let _ = window.set_title(&format!("Glasswing v{version}"));
                if !settings::custom_titlebar(app.handle()) {
                    let _ = window.set_decorations(true);
                }
                let hidden = schedules::started_hidden();
                if hidden {
                    schedules::mark_hidden();
                }
                window_state::restore(&window, !hidden);
                let handle = app.handle().clone();
                window.on_window_event(move |event| schedules::on_window_event(&handle, event));
            }
            notify::open_on_click(app.handle());
            explorer_menu::start(app.handle());
            schedules::start(app.handle());
            updates::clean_up(app.handle());
            open_copy::clean_up();
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_version,
            get_rclone_version,
            list_remotes,
            pick_folder,
            pick_files,
            browse::list_dir,
            browse::start_transfer,
            browse::local_items,
            browse::cancel_transfer,
            browse::show_in_folder,
            browse::delete_entries,
            browse::rename_entry,
            browse::create_folder,
            scans::cancel_scan,
            scans::search_remote,
            scans::folder_size,
            scans::remote_usage,
            scans::scan_space,
            scans::space_level,
            scans::release_space,
            scans::compare_folders,
            open_copy::open_copy,
            preview::preview_file,
            preview::preview_archive,
            preview::preview_stream,
            preview::close_preview,
            start_job,
            stop_job,
            get_active_job,
            schedules::set_job_schedule,
            schedules::preview_job_schedule,
            schedules::get_schedule_settings,
            schedules::set_schedule_settings,
            migrations::list_migrations,
            migrations::scan_migration,
            migrations::cancel_migration_task,
            migrations::create_migration,
            migrations::run_migration_now,
            migrations::verify_migration,
            migrations::mark_migration_seen,
            migrations::cleanup_migration,
            migrations::remove_migration,
            remotes::get_config_path,
            remotes::list_remote_entries,
            remotes::get_config_providers,
            remotes::get_remote_redacted,
            remotes::delete_remote,
            remotes::create_remote,
            vaults::inspect_vault_target,
            vaults::create_vault,
            remotes::authorize_provider,
            remotes::reconnect_remote,
            remotes::open_rclone_config,
            saved_jobs::list_saved_jobs,
            saved_jobs::save_job,
            saved_jobs::update_saved_job,
            saved_jobs::rename_saved_job,
            saved_jobs::delete_saved_job,
            settings::get_custom_titlebar,
            settings::set_custom_titlebar,
            explorer_menu::get_explorer_menu,
            explorer_menu::set_explorer_menu,
            explorer_menu::dismiss_explorer_offer,
            explorer_menu::take_explorer_uploads,
            settings::get_bwlimit,
            webhooks::get_webhooks,
            webhooks::set_webhooks,
            webhooks::test_webhook,
            settings::set_bwlimit,
            approvals::preview_job_command,
            approvals::approve_job_command,
            scans::path_usage,
            history::list_runs,
            history::get_run_log,
            history::delete_run,
            history::clear_runs,
            updates::check_app_update,
            updates::download_app_update,
            updates::install_app_update,
            updates::open_release_page,
            updates::check_rclone_update,
            updates::update_rclone,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Glasswing")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                app.state::<AppState>().stop_active_job();
                browse::cancel_active(&app.state::<browse::TransferState>());
                app.state::<preview::PreviewState>().stop();
                app.state::<scans::ScanState>().cancel_all();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_split_like_the_form_does() {
        assert_eq!(
            split_args(r#"--max-duration 6h --exclude "My Files/**" "a b"c --x='a b'"#),
            vec![
                "--max-duration",
                "6h",
                "--exclude",
                "My Files/**",
                "a bc",
                "--x='a",
                "b'"
            ]
        );
        assert_eq!(split_args("  "), Vec::<String>::new());
        assert_eq!(split_args(r#"--a "open"#), vec!["--a", "\"open"]);
    }

    #[test]
    fn pending_output_stays_bounded_and_counts_dropped_lines() {
        let mut pending = PendingOutput::default();
        let line = format!("{}\n", "x".repeat(99));
        let total = 200_000;
        for _ in 0..total {
            pending.push(&line);
        }
        assert!(pending.text.len() <= MAX_PENDING_OUTPUT);
        assert!(pending.text.starts_with('x'));
        let kept = pending.text.matches('\n').count() as u64;
        assert_eq!(kept + pending.skipped, total);
    }
}
