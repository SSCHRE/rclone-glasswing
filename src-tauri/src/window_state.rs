use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{
    AppHandle, LogicalSize, Manager, Monitor, PhysicalPosition, PhysicalSize, WebviewWindow,
    WindowEvent,
};

const FILE_NAME: &str = "window-state.json";
const DEFAULT_WIDTH: f64 = 1500.0;
const DEFAULT_HEIGHT: f64 = 960.0;
const MIN_WIDTH: f64 = 1060.0;
const MIN_HEIGHT: f64 = 720.0;
const SCREEN_SHARE: f64 = 0.9;
const MIN_VISIBLE: i32 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
}

#[derive(Default)]
pub struct WindowState(Mutex<Option<WindowBounds>>);

fn state_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_data_dir()
        .ok()
        .map(|dir| dir.join(FILE_NAME))
}

fn load(app: &AppHandle) -> Option<WindowBounds> {
    let text = fs::read_to_string(state_path(app)?).ok()?;
    serde_json::from_str(&text).ok()
}

fn save(app: &AppHandle, bounds: &WindowBounds) {
    let Some(path) = state_path(app) else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(bounds) {
        let temp = path.with_extension("json.tmp");
        if fs::write(&temp, text).is_ok() {
            let _ = fs::rename(&temp, &path);
        }
    }
}

fn overlaps(bounds: &WindowBounds, monitor: &Monitor) -> bool {
    let area = monitor.work_area();
    let left = bounds.x.max(area.position.x);
    let top = bounds.y.max(area.position.y);
    let right = (bounds.x + bounds.width as i32).min(area.position.x + area.size.width as i32);
    let bottom = (bounds.y + bounds.height as i32).min(area.position.y + area.size.height as i32);
    right - left >= MIN_VISIBLE && bottom - top >= MIN_VISIBLE
}

pub fn default_size(work_width: f64, work_height: f64) -> (f64, f64) {
    let width = DEFAULT_WIDTH.min(work_width * SCREEN_SHARE).max(MIN_WIDTH);
    let height = DEFAULT_HEIGHT
        .min(work_height * SCREEN_SHARE)
        .max(MIN_HEIGHT);
    (width, height)
}

fn apply_default(window: &WebviewWindow) {
    let Ok(Some(monitor)) = window.primary_monitor() else {
        return;
    };
    let area = monitor.work_area();
    let scale = monitor.scale_factor();
    let (width, height) = default_size(
        area.size.width as f64 / scale,
        area.size.height as f64 / scale,
    );
    let _ = window.set_size(LogicalSize::new(width, height));
    let _ = window.center();
}

fn apply_saved(window: &WebviewWindow, bounds: &WindowBounds) -> bool {
    let monitors = window.available_monitors().unwrap_or_default();
    if !monitors.iter().any(|monitor| overlaps(bounds, monitor)) {
        return false;
    }
    let _ = window.set_size(PhysicalSize::new(bounds.width, bounds.height));
    let _ = window.set_position(PhysicalPosition::new(bounds.x, bounds.y));
    if bounds.maximized {
        let _ = window.maximize();
    }
    true
}

fn current_bounds(window: &WebviewWindow) -> Option<WindowBounds> {
    if window.is_minimized().unwrap_or(false) || window.is_maximized().unwrap_or(false) {
        return None;
    }
    let position = window.outer_position().unwrap_or_default();
    let size = window.inner_size().ok()?;
    if size.width == 0 || size.height == 0 {
        return None;
    }
    Some(WindowBounds {
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
        maximized: false,
    })
}

fn remember(window: &WebviewWindow) {
    if let Some(bounds) = current_bounds(window) {
        *window.state::<WindowState>().0.lock().unwrap() = Some(bounds);
    }
}

pub fn persist(window: &WebviewWindow) {
    remember(window);
    let stored = *window.state::<WindowState>().0.lock().unwrap();
    if let Some(mut bounds) = stored {
        bounds.maximized = window.is_maximized().unwrap_or(false);
        save(window.app_handle(), &bounds);
    }
}

pub fn restore(window: &WebviewWindow, show: bool) {
    let app = window.app_handle();
    let saved = load(app);
    let restored = saved.is_some_and(|bounds| apply_saved(window, &bounds));
    if !restored {
        apply_default(window);
    }
    if let Some(mut bounds) = saved.filter(|_| restored) {
        bounds.maximized = false;
        *window.state::<WindowState>().0.lock().unwrap() = Some(bounds);
    } else {
        remember(window);
    }
    if show {
        let _ = window.show();
        let _ = window.set_focus();
    }

    let tracked = window.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::Resized(_) | WindowEvent::Moved(_) => remember(&tracked),
        WindowEvent::CloseRequested { .. } => persist(&tracked),
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_size_fits_small_screens() {
        assert_eq!(default_size(2560.0, 1400.0), (1500.0, 960.0));
        assert_eq!(default_size(1536.0, 816.0), (1382.4, 734.4));
        assert_eq!(default_size(1100.0, 700.0), (1060.0, 720.0));
    }

    #[test]
    fn bounds_round_trip() {
        let bounds = WindowBounds {
            x: -1200,
            y: 40,
            width: 1600,
            height: 1000,
            maximized: true,
        };
        let text = serde_json::to_string(&bounds).unwrap();
        assert_eq!(serde_json::from_str::<WindowBounds>(&text).unwrap(), bounds);
        let legacy: WindowBounds =
            serde_json::from_str(r#"{"x":1,"y":2,"width":1300,"height":900}"#).unwrap();
        assert!(!legacy.maximized);
    }
}
