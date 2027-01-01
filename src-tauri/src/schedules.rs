use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use chrono::{Datelike, Days, Local, LocalResult, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent, Wry};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_notification::NotificationExt;

use crate::saved_jobs::{self, SavedJob};
use crate::{settings, workers};

const HOUR_MS: u64 = 60 * 60 * 1000;
const MAX_INTERVAL_HOURS: u32 = 168;
const TICK: Duration = Duration::from_secs(15);
const FIRST_CHECK: Duration = Duration::from_secs(4);
const GRACE_MS: u64 = 5 * 60 * 1000;
const TRAY_ID: &str = "glasswing";
const RUN_IN_BACKGROUND: &str = "runInBackground";
const TRAY_HINT_SHOWN: &str = "trayHintShown";
const DRIVES_HINT_SHOWN: &str = "drivesHintShown";
const SCHEDULER_STARTED: &str = "schedulerStarted";
const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
pub const HIDDEN_ARG: &str = "--hidden";

struct Queued {
    id: String,
    missed: bool,
}

static QUEUE: Mutex<VecDeque<Queued>> = Mutex::new(VecDeque::new());
static REVEALED: Mutex<bool> = Mutex::new(true);
static QUITTING: Mutex<bool> = Mutex::new(false);
static ASKING: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub enabled: bool,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_hours: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub days: Vec<u32>,
    #[serde(default = "default_true")]
    pub catch_up: bool,
    #[serde(default)]
    pub anchor_at: u64,
    #[serde(default)]
    pub next_run_at: Option<u64>,
    #[serde(default)]
    pub description: String,
}

fn default_true() -> bool {
    true
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScheduleInput {
    enabled: bool,
    #[serde(rename = "type")]
    kind: String,
    every_hours: Option<f64>,
    time: Option<String>,
    days: Vec<i64>,
    catch_up: Option<bool>,
}

impl ScheduleInput {
    pub fn daily(time: String) -> Self {
        Self {
            enabled: true,
            kind: "daily".to_string(),
            time: Some(time),
            catch_up: Some(true),
            ..Self::default()
        }
    }

    pub fn off() -> Self {
        Self::default()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulePreview {
    next_run_at: Option<u64>,
    description: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleSettings {
    run_in_background: bool,
    open_at_login: bool,
    can_open_at_login: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScheduleSettingsChange {
    run_in_background: Option<bool>,
    open_at_login: Option<bool>,
}

fn now_ms() -> u64 {
    Local::now().timestamp_millis().max(0) as u64
}

fn parse_time(time: &str) -> Option<(u32, u32)> {
    let (hours, minutes) = time.split_once(':')?;
    if hours.len() != 2 || minutes.len() != 2 {
        return None;
    }
    let hours: u32 = hours.parse().ok()?;
    let minutes: u32 = minutes.parse().ok()?;
    (hours < 24 && minutes < 60).then_some((hours, minutes))
}

pub fn normalize(input: ScheduleInput) -> Result<Option<Schedule>, String> {
    if !input.enabled {
        return Ok(None);
    }
    let mut schedule = Schedule {
        enabled: true,
        kind: input.kind.clone(),
        every_hours: None,
        time: None,
        days: Vec::new(),
        catch_up: input.catch_up != Some(false),
        anchor_at: 0,
        next_run_at: None,
        description: String::new(),
    };
    match input.kind.as_str() {
        "interval" => {
            let hours = input.every_hours.unwrap_or(0.0);
            if hours.fract() != 0.0 || hours < 1.0 || hours > f64::from(MAX_INTERVAL_HOURS) {
                return Err(format!(
                    "Pick a whole number of hours between 1 and {MAX_INTERVAL_HOURS}."
                ));
            }
            schedule.every_hours = Some(hours as u32);
        }
        "daily" | "weekly" => {
            let time = input.time.unwrap_or_default();
            if parse_time(&time).is_none() {
                return Err("Pick a valid time of day.".to_string());
            }
            schedule.time = Some(time);
            if input.kind == "weekly" {
                let mut days: Vec<u32> = input
                    .days
                    .iter()
                    .filter(|day| (0..7).contains(*day))
                    .map(|day| *day as u32)
                    .collect();
                days.sort_unstable();
                days.dedup();
                if days.is_empty() {
                    return Err("Pick at least one day.".to_string());
                }
                schedule.days = days;
            }
        }
        other => return Err(format!("Unknown schedule type \"{other}\".")),
    }
    schedule.description = describe(&schedule);
    Ok(Some(schedule))
}

pub fn next_run(schedule: &Schedule, from: u64, anchor: Option<u64>) -> Option<u64> {
    if !schedule.enabled {
        return None;
    }
    if schedule.kind == "interval" {
        let step = u64::from(schedule.every_hours?.max(1)) * HOUR_MS;
        let anchor = anchor.filter(|anchor| *anchor > 0).unwrap_or(from);
        if anchor > from {
            return Some(anchor);
        }
        return Some(anchor + ((from - anchor) / step + 1) * step);
    }
    let (hours, minutes) = parse_time(schedule.time.as_deref()?)?;
    let start = Local
        .timestamp_millis_opt(from as i64)
        .single()?
        .date_naive();
    (0..=7).find_map(|offset| {
        let date = start.checked_add_days(Days::new(offset))?;
        let weekday = date.weekday().num_days_from_sunday();
        if schedule.kind == "weekly" && !schedule.days.contains(&weekday) {
            return None;
        }
        let naive = date.and_hms_opt(hours, minutes, 0)?;
        let at = match Local.from_local_datetime(&naive) {
            LocalResult::Single(at) | LocalResult::Ambiguous(at, _) => at,
            LocalResult::None => return None,
        };
        let at = at.timestamp_millis().max(0) as u64;
        (at > from).then_some(at)
    })
}

pub fn describe(schedule: &Schedule) -> String {
    if !schedule.enabled {
        return String::new();
    }
    let time = schedule.time.as_deref().unwrap_or("");
    match schedule.kind.as_str() {
        "interval" => match schedule.every_hours.unwrap_or(1) {
            1 => "Every hour".to_string(),
            hours => format!("Every {hours} hours"),
        },
        "daily" => format!("Daily at {time}"),
        _ => {
            let names: Vec<&str> = [1, 2, 3, 4, 5, 6, 0]
                .into_iter()
                .filter(|day| schedule.days.contains(day))
                .map(|day| DAY_NAMES[day as usize])
                .collect();
            format!("{} at {time}", names.join(", "))
        }
    }
}

fn read(job: &SavedJob) -> Option<Schedule> {
    job.schedule
        .clone()
        .and_then(|value| serde_json::from_value::<Schedule>(value).ok())
        .filter(|schedule| schedule.enabled)
}

fn write(job: &mut SavedJob, schedule: Option<&Schedule>) {
    job.schedule = schedule.and_then(|schedule| serde_json::to_value(schedule).ok());
}

fn scheduled_jobs(app: &AppHandle) -> Vec<(SavedJob, Schedule)> {
    saved_jobs::list(app)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|job| read(&job).map(|schedule| (job, schedule)))
        .collect()
}

pub fn set(app: &AppHandle, id: &str, input: ScheduleInput) -> Result<Vec<SavedJob>, String> {
    let schedule = normalize(input)?.map(|mut schedule| {
        let now = now_ms();
        schedule.anchor_at = now;
        schedule.next_run_at = next_run(&schedule, now, Some(now));
        schedule
    });
    let jobs = saved_jobs::update(app, |jobs| {
        let job = jobs
            .iter_mut()
            .find(|job| job.id == id)
            .ok_or_else(|| "That saved job doesn't exist anymore.".to_string())?;
        write(job, schedule.as_ref());
        Ok(true)
    })?;
    if schedule.is_none() {
        QUEUE.lock().unwrap().retain(|queued| queued.id != id);
    }
    refresh(app);
    Ok(jobs)
}

pub fn enqueue(app: &AppHandle, id: &str) {
    {
        let mut queue = QUEUE.lock().unwrap();
        if !queue.iter().any(|queued| queued.id == id) {
            queue.push_back(Queued {
                id: id.to_string(),
                missed: false,
            });
        }
    }
    run_queued(app);
}

pub fn dequeue(id: &str) {
    QUEUE.lock().unwrap().retain(|queued| queued.id != id);
}

pub fn is_queued(id: &str) -> bool {
    QUEUE.lock().unwrap().iter().any(|queued| queued.id == id)
}

pub fn next_run_of(job: &SavedJob) -> Option<u64> {
    read(job).and_then(|schedule| schedule.next_run_at)
}

fn first_start(app: &AppHandle) {
    if settings::load(app, SCHEDULER_STARTED).is_some() {
        return;
    }
    let now = now_ms();
    let _ = saved_jobs::update(app, |jobs| {
        let mut changed = false;
        for job in jobs.iter_mut() {
            if let Some(mut schedule) = read(job) {
                schedule.next_run_at = next_run(&schedule, now, Some(schedule.anchor_at));
                write(job, Some(&schedule));
                changed = true;
            }
        }
        Ok(changed)
    });
    let _ = settings::store(app, SCHEDULER_STARTED, Value::Bool(true));
}

fn check(app: &AppHandle) {
    let now = now_ms();
    let mut due = Vec::new();
    let changed = saved_jobs::update(app, |jobs| {
        let mut changed = false;
        for job in jobs.iter_mut() {
            let Some(mut schedule) = read(job) else {
                continue;
            };
            if schedule.next_run_at.is_some_and(|at| at > now) {
                continue;
            }
            if let Some(at) = schedule.next_run_at {
                let missed = now - at > GRACE_MS;
                if !missed || schedule.catch_up {
                    due.push(Queued {
                        id: job.id.clone(),
                        missed,
                    });
                }
            }
            schedule.next_run_at = next_run(&schedule, now, Some(schedule.anchor_at));
            write(job, Some(&schedule));
            changed = true;
        }
        Ok(changed)
    });
    {
        let mut queue = QUEUE.lock().unwrap();
        for item in due {
            if !queue.iter().any(|queued| queued.id == item.id) {
                queue.push_back(item);
            }
        }
    }
    if changed.is_ok() {
        refresh(app);
    }
    run_queued(app);
}

fn run_queued(app: &AppHandle) {
    loop {
        if crate::active_saved_job(app).is_some() || crate::job_active(app) {
            return;
        }
        let Some(item) = QUEUE.lock().unwrap().pop_front() else {
            return;
        };
        let job = saved_jobs::list(app)
            .unwrap_or_default()
            .into_iter()
            .find(|job| job.id == item.id);
        let Some(job) =
            job.filter(|job| read(job).is_some() || crate::migrations::owns_job(app, &job.id))
        else {
            continue;
        };
        match crate::start_saved_job(app, &job) {
            Ok(()) => {
                notify_in_background(
                    app,
                    &format!("Running \u{201c}{}\u{201d}", job.name),
                    if item.missed {
                        "Catching up on a scheduled run that was missed."
                    } else {
                        "Scheduled job started."
                    },
                );
                return;
            }
            Err(error) => {
                if crate::job_active(app) {
                    QUEUE.lock().unwrap().push_front(item);
                    return;
                }
                notify_in_background(
                    app,
                    &format!("Couldn't start \u{201c}{}\u{201d}", job.name),
                    &error,
                );
            }
        }
    }
}

pub fn job_finished(app: &AppHandle) {
    let app = app.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(1));
        run_queued(&app);
        refresh(&app);
    });
}

pub fn start(app: &AppHandle) {
    let app = app.clone();
    thread::spawn(move || {
        first_start(&app);
        refresh(&app);
        thread::sleep(FIRST_CHECK);
        loop {
            check(&app);
            thread::sleep(TICK);
        }
    });
}

fn in_front(app: &AppHandle) -> bool {
    app.get_webview_window("main").is_some_and(|window| {
        window.is_visible().unwrap_or(false)
            && window.is_focused().unwrap_or(false)
            && !window.is_minimized().unwrap_or(false)
    })
}

pub fn notify_in_background(app: &AppHandle, title: &str, body: &str) {
    if in_front(app) {
        return;
    }
    let _ = app.notification().builder().title(title).body(body).show();
}

fn run_in_background(app: &AppHandle) -> bool {
    settings::load(app, RUN_IN_BACKGROUND)
        .and_then(|value| value.as_bool())
        .unwrap_or(true)
}

fn keep_running(app: &AppHandle) -> bool {
    run_in_background(app) && (workers::any_running(app) || !scheduled_jobs(app).is_empty())
}

fn can_open_at_login() -> bool {
    cfg!(not(debug_assertions))
}

fn open_at_login(app: &AppHandle) -> bool {
    use tauri_plugin_autostart::ManagerExt;
    can_open_at_login() && app.autolaunch().is_enabled().unwrap_or(false)
}

fn set_open_at_login(app: &AppHandle, enabled: bool) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt;
    let launcher = app.autolaunch();
    let result = if enabled {
        launcher.enable()
    } else {
        launcher.disable()
    };
    result.map_err(|error| format!("Couldn't change the startup setting: {error}"))
}

fn format_run_time(at: u64) -> String {
    Local
        .timestamp_millis_opt(at as i64)
        .single()
        .map(|time| time.format("%a %H:%M").to_string())
        .unwrap_or_default()
}

fn next_label(app: &AppHandle) -> String {
    scheduled_jobs(app)
        .into_iter()
        .filter_map(|(job, schedule)| schedule.next_run_at.map(|at| (job, at)))
        .min_by_key(|(_, at)| *at)
        .map(|(job, at)| format!("Next: {} ({})", job.name, format_run_time(at)))
        .unwrap_or_else(|| "No scheduled jobs".to_string())
}

pub fn refresh(app: &AppHandle) {
    let _ = app.emit("schedules-changed", ());
    refresh_tray(app);
}

pub fn refresh_tray(app: &AppHandle) {
    let app_for_tray = app.clone();
    let _ = app.run_on_main_thread(move || update_tray(&app_for_tray));
}

fn update_tray(app: &AppHandle) {
    let revealed = *REVEALED.lock().unwrap();
    if !keep_running(app) && revealed {
        let _ = app.remove_tray_by_id(TRAY_ID);
        return;
    }
    let label = next_label(app);
    let Ok(menu) = tray_menu(app, &label) else {
        return;
    };
    let active = workers::summary(app)
        .map(|summary| format!("\n{summary}"))
        .unwrap_or_default();
    let tooltip: String = format!("Glasswing{active}\n{label}")
        .chars()
        .take(127)
        .collect();
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_menu(Some(menu));
        let _ = tray.set_tooltip(Some(&tooltip));
        return;
    }
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip(&tooltip)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "tray-open" => show_window(app),
            "tray-quit" => quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    let _ = builder.build(app);
}

fn tray_menu(app: &AppHandle, label: &str) -> tauri::Result<Menu<Wry>> {
    let open = MenuItemBuilder::with_id("tray-open", "Open Glasswing").build(app)?;
    let next = MenuItemBuilder::with_id("tray-next", label)
        .enabled(false)
        .build(app)?;
    let quit = MenuItemBuilder::with_id("tray-quit", "Quit Glasswing").build(app)?;
    let mut menu = MenuBuilder::new(app).item(&open).item(&next);
    if let Some(summary) = workers::summary(app) {
        let active = MenuItemBuilder::with_id("tray-active", summary)
            .enabled(false)
            .build(app)?;
        menu = menu.item(&active);
    }
    menu.separator().item(&quit).build()
}

pub fn show_window(app: &AppHandle) {
    *REVEALED.lock().unwrap() = true;
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
    update_tray(app);
}

fn hide_window(app: &AppHandle) {
    *REVEALED.lock().unwrap() = false;
    if let Some(window) = app.get_webview_window("main") {
        crate::window_state::persist(&window);
        let _ = window.hide();
    }
    update_tray(app);
    let (hint, what) = if workers::any_running(app) {
        (DRIVES_HINT_SHOWN, "Your mounted drives and shares stay on")
    } else {
        (TRAY_HINT_SHOWN, "Your scheduled jobs keep running")
    };
    if settings::load(app, hint).is_none() {
        let _ = app
            .notification()
            .builder()
            .title("Glasswing is still running")
            .body(format!(
                "{what} in the background. Right-click the tray icon to quit."
            ))
            .show();
        let _ = settings::store(app, hint, Value::Bool(true));
    }
}

pub fn started_hidden() -> bool {
    std::env::args_os().any(|arg| arg == HIDDEN_ARG)
}

pub fn mark_hidden() {
    *REVEALED.lock().unwrap() = false;
}

pub fn on_window_event(app: &AppHandle, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event {
        if *QUITTING.lock().unwrap() {
            return;
        }
        if keep_running(app) {
            api.prevent_close();
            hide_window(app);
        } else if workers::any_running(app) {
            api.prevent_close();
            quit(app);
        }
    }
}

#[derive(Debug, PartialEq)]
struct QuitWarning {
    title: String,
    message: &'static str,
    quit: &'static str,
}

fn quit_warning(job: Option<String>, uploads: u64) -> Option<QuitWarning> {
    if let Some(name) = job {
        return Some(QuitWarning {
            title: format!("{name} is still running"),
            message: "Quitting Glasswing stops the job. Files that were already transferred stay where they are.",
            quit: "Stop job and quit",
        });
    }
    (uploads > 0).then(|| QuitWarning {
        title: if uploads == 1 {
            "1 file is still uploading".to_string()
        } else {
            format!("{uploads} files are still uploading")
        },
        message: "Quitting Glasswing unmounts your drives and stops your shares. Uploads that aren't finished stay on this computer and continue the next time you start the same drive or share.",
        quit: "Quit anyway",
    })
}

fn quit(app: &AppHandle) {
    if ASKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    thread::spawn(move || {
        let uploads = workers::pending_uploads(&app);
        let Some(warning) = quit_warning(crate::running_job_label(&app), uploads) else {
            exit(&app);
            return;
        };
        app.clone()
            .dialog()
            .message(warning.message)
            .title(warning.title)
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(
                warning.quit.to_string(),
                "Keep running".to_string(),
            ))
            .show(move |confirmed| {
                if confirmed {
                    thread::spawn(move || exit(&app));
                } else {
                    ASKING.store(false, Ordering::SeqCst);
                }
            });
    });
}

fn exit(app: &AppHandle) {
    *QUITTING.lock().unwrap() = true;
    if workers::any_running(app) {
        if let Some(window) = app.get_webview_window("main") {
            crate::window_state::persist(&window);
            let _ = window.hide();
        }
        workers::stop_all(app);
    }
    app.exit(0);
}

#[tauri::command]
pub fn set_job_schedule(
    app: AppHandle,
    id: String,
    schedule: ScheduleInput,
) -> Result<Vec<SavedJob>, String> {
    set(&app, &id, schedule)
}

#[tauri::command]
pub fn preview_job_schedule(schedule: ScheduleInput) -> Result<SchedulePreview, String> {
    let Some(schedule) = normalize(schedule)? else {
        return Ok(SchedulePreview {
            next_run_at: None,
            description: String::new(),
        });
    };
    let now = now_ms();
    Ok(SchedulePreview {
        next_run_at: next_run(&schedule, now, Some(now)),
        description: schedule.description,
    })
}

#[tauri::command]
pub fn get_schedule_settings(app: AppHandle) -> ScheduleSettings {
    ScheduleSettings {
        run_in_background: run_in_background(&app),
        open_at_login: open_at_login(&app),
        can_open_at_login: can_open_at_login(),
    }
}

#[tauri::command]
pub fn set_schedule_settings(
    app: AppHandle,
    changes: ScheduleSettingsChange,
) -> Result<ScheduleSettings, String> {
    if let Some(enabled) = changes.run_in_background {
        settings::store(&app, RUN_IN_BACKGROUND, Value::Bool(enabled))?;
    }
    if let Some(enabled) = changes.open_at_login {
        if can_open_at_login() && enabled != open_at_login(&app) {
            set_open_at_login(&app, enabled)?;
        }
    }
    refresh(&app);
    Ok(get_schedule_settings(app))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(kind: &str) -> ScheduleInput {
        ScheduleInput {
            enabled: true,
            kind: kind.to_string(),
            every_hours: Some(6.0),
            time: Some("02:30".to_string()),
            days: vec![5, 1, 1, 9],
            catch_up: None,
        }
    }

    fn local(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> u64 {
        Local
            .with_ymd_and_hms(year, month, day, hour, minute, 0)
            .earliest()
            .unwrap()
            .timestamp_millis() as u64
    }

    #[test]
    fn quitting_asks_when_something_would_stop() {
        assert_eq!(quit_warning(None, 0), None);
        let title = |job: Option<&str>, uploads| {
            quit_warning(job.map(str::to_string), uploads).map(|warning| warning.title)
        };
        assert_eq!(
            title(Some("A job"), 3).as_deref(),
            Some("A job is still running")
        );
        assert_eq!(title(None, 1).as_deref(), Some("1 file is still uploading"));
        assert_eq!(
            title(None, 3).as_deref(),
            Some("3 files are still uploading")
        );
    }

    #[test]
    fn bad_schedules_are_refused() {
        assert!(normalize(ScheduleInput::off()).unwrap().is_none());
        let mut hours = input("interval");
        hours.every_hours = Some(1.5);
        assert!(normalize(hours).is_err());
        let mut time = input("daily");
        time.time = Some("24:00".to_string());
        assert!(normalize(time).is_err());
        let mut days = input("weekly");
        days.days = vec![8];
        assert!(normalize(days).is_err());
        assert!(normalize(input("monthly")).is_err());
    }

    #[test]
    fn schedules_describe_themselves() {
        let weekly = normalize(input("weekly")).unwrap().unwrap();
        assert_eq!(weekly.days, vec![1, 5]);
        assert_eq!(weekly.description, "Mon, Fri at 02:30");
        assert!(weekly.catch_up);
        assert_eq!(
            normalize(input("interval")).unwrap().unwrap().description,
            "Every 6 hours"
        );
        assert_eq!(
            normalize(input("daily")).unwrap().unwrap().description,
            "Daily at 02:30"
        );
    }

    #[test]
    fn intervals_step_from_their_anchor() {
        let schedule = normalize(input("interval")).unwrap().unwrap();
        let anchor = 1_000_000;
        assert_eq!(
            next_run(&schedule, anchor, Some(anchor)),
            Some(anchor + 6 * HOUR_MS)
        );
        assert_eq!(
            next_run(&schedule, anchor + 13 * HOUR_MS, Some(anchor)),
            Some(anchor + 18 * HOUR_MS)
        );
        assert_eq!(next_run(&schedule, 5, Some(anchor)), Some(anchor));
    }

    #[test]
    fn daily_and_weekly_runs_land_on_the_right_day() {
        let daily = normalize(input("daily")).unwrap().unwrap();
        assert_eq!(
            next_run(&daily, local(2026, 3, 4, 1, 0), None),
            Some(local(2026, 3, 4, 2, 30))
        );
        assert_eq!(
            next_run(&daily, local(2026, 3, 4, 2, 30), None),
            Some(local(2026, 3, 5, 2, 30))
        );
        let weekly = normalize(input("weekly")).unwrap().unwrap();
        assert_eq!(
            next_run(&weekly, local(2026, 3, 3, 12, 0), None),
            Some(local(2026, 3, 6, 2, 30))
        );
        assert_eq!(
            next_run(&weekly, local(2026, 3, 6, 3, 0), None),
            Some(local(2026, 3, 9, 2, 30))
        );
    }
}
