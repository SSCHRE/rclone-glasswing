use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Map, Value};
use tauri::{AppHandle, Manager, WebviewWindow};

const FILE_NAME: &str = "settings.json";
const LEGACY_DIR: &str = "rclone-glasswing-gui";
const CUSTOM_TITLEBAR: &str = "customTitlebar";

static LOCK: Mutex<()> = Mutex::new(());

fn file_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join(FILE_NAME))
        .map_err(|error| error.to_string())
}

fn read_file(path: PathBuf) -> Option<Map<String, Value>> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn pick(
    key: &str,
    current: Option<Map<String, Value>>,
    legacy: Option<Map<String, Value>>,
) -> Option<Value> {
    current
        .and_then(|mut settings| settings.remove(key))
        .or_else(|| legacy.and_then(|mut settings| settings.remove(key)))
}

fn load(app: &AppHandle, key: &str) -> Option<Value> {
    let _guard = LOCK.lock().unwrap();
    let current = file_path(app).ok().and_then(read_file);
    let legacy = app
        .path()
        .config_dir()
        .ok()
        .and_then(|dir| read_file(dir.join(LEGACY_DIR).join(FILE_NAME)));
    pick(key, current, legacy)
}

fn store(app: &AppHandle, key: &str, value: Value) -> Result<(), String> {
    let _guard = LOCK.lock().unwrap();
    let path = file_path(app)?;
    let mut settings = read_file(path.clone()).unwrap_or_default();
    settings.insert(key.to_string(), value);
    let failed = |error: std::io::Error| format!("Couldn't save the setting: {error}");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(failed)?;
    }
    let text = serde_json::to_string_pretty(&settings).map_err(|error| error.to_string())?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, text).map_err(failed)?;
    std::fs::rename(&temp, &path).map_err(failed)
}

pub fn custom_titlebar(app: &AppHandle) -> bool {
    load(app, CUSTOM_TITLEBAR)
        .and_then(|value| value.as_bool())
        .unwrap_or(true)
}

#[tauri::command]
pub fn get_custom_titlebar(app: AppHandle) -> bool {
    custom_titlebar(&app)
}

#[tauri::command]
pub fn set_custom_titlebar(window: WebviewWindow, enabled: bool) -> Result<(), String> {
    store(window.app_handle(), CUSTOM_TITLEBAR, Value::Bool(enabled))?;
    window
        .set_decorations(!enabled)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_settings_beat_the_old_app() {
        let settings = |value: bool| {
            Some(Map::from_iter([(
                CUSTOM_TITLEBAR.to_string(),
                value.into(),
            )]))
        };
        assert_eq!(pick(CUSTOM_TITLEBAR, None, None), None);
        for current in [None, Some(Map::new())] {
            assert_eq!(
                pick(CUSTOM_TITLEBAR, current, settings(false)),
                Some(false.into())
            );
        }
        assert_eq!(
            pick(CUSTOM_TITLEBAR, settings(true), settings(false)),
            Some(true.into())
        );
    }
}
