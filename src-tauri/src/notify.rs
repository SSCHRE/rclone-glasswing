use tauri::{AppHandle, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::{schedules, JobFinished};

fn is_in_front(app: &AppHandle) -> bool {
    app.get_webview_window("main").is_some_and(|window| {
        window.is_focused().unwrap_or(false)
            && window.is_visible().unwrap_or(false)
            && !window.is_minimized().unwrap_or(false)
    })
}

fn label(name: Option<&str>, operation: &str) -> String {
    match name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!("\u{201c}{name}\u{201d}"),
        None => {
            let mut chars = operation.chars();
            let first = chars
                .next()
                .map(|c| c.to_uppercase().collect::<String>())
                .unwrap_or_default();
            format!("{first}{} job", chars.as_str())
        }
    }
}

pub fn open_on_click(app: &AppHandle) {
    let handle = app.clone();
    let _ = app
        .notification()
        .on_action(move |_| schedules::show_window(&handle));
}

pub fn job_finished(app: &AppHandle, name: Option<&str>, operation: &str, finished: &JobFinished) {
    if finished.cancelled || is_in_front(app) {
        return;
    }
    let label = label(name, operation);
    let title = if finished.success {
        format!("{label} finished")
    } else {
        format!("{label} failed")
    };
    let _ = app
        .notification()
        .builder()
        .title(title)
        .body(&finished.message)
        .show();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_are_named_in_the_notification() {
        assert_eq!(label(Some("Photos"), "sync"), "\u{201c}Photos\u{201d}");
        assert_eq!(label(Some("  "), "sync"), "Sync job");
        assert_eq!(label(None, "bisync"), "Bisync job");
    }
}
