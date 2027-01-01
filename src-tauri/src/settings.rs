use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Map, Value};
use tauri::{AppHandle, Manager, WebviewWindow};

const FILE_NAME: &str = "settings.json";
const LEGACY_DIR: &str = "rclone-glasswing-gui";
const BWLIMIT: &str = "bwlimit";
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

fn valid_rate(rate: &str) -> bool {
    let Some(amount) = rate.strip_suffix(['K', 'M', 'G']) else {
        return false;
    };
    amount.starts_with(|first: char| first.is_ascii_digit())
        && amount.ends_with(|last: char| last.is_ascii_digit())
        && amount
            .chars()
            .all(|character| character.is_ascii_digit() || character == '.')
        && amount.parse::<f64>().is_ok_and(|amount| amount > 0.0)
}

fn valid_time(time: &str) -> bool {
    let Some((hours, minutes)) = time.split_once(':') else {
        return false;
    };
    let part = |text: &str, limit: u32| {
        text.len() == 2
            && text.chars().all(|character| character.is_ascii_digit())
            && text.parse::<u32>().is_ok_and(|value| value < limit)
    };
    part(hours, 24) && part(minutes, 60)
}

fn valid_bwlimit(value: &str) -> bool {
    valid_rate(value)
        || value.split(' ').all(|slot| {
            slot.split_once(',')
                .is_some_and(|(time, rate)| valid_time(time) && (rate == "off" || valid_rate(rate)))
        })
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

pub(crate) fn load(app: &AppHandle, key: &str) -> Option<Value> {
    let _guard = LOCK.lock().unwrap();
    let current = file_path(app).ok().and_then(read_file);
    let legacy = app
        .path()
        .config_dir()
        .ok()
        .and_then(|dir| read_file(dir.join(LEGACY_DIR).join(FILE_NAME)));
    pick(key, current, legacy)
}

pub(crate) fn store(app: &AppHandle, key: &str, value: Value) -> Result<(), String> {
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

pub(crate) fn load_bwlimit(app: &AppHandle) -> String {
    load(app, BWLIMIT)
        .as_ref()
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| valid_bwlimit(value))
        .unwrap_or_default()
        .to_string()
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

pub fn bwlimit_args(app: &AppHandle) -> Vec<String> {
    let limit = load_bwlimit(app);
    if limit.is_empty() {
        Vec::new()
    } else {
        vec!["--bwlimit".to_string(), limit]
    }
}

#[tauri::command]
pub fn get_bwlimit(app: AppHandle) -> String {
    load_bwlimit(&app)
}

#[tauri::command]
pub fn set_bwlimit(app: AppHandle, value: String) -> Result<String, String> {
    let value = value.trim().to_string();
    if !value.is_empty() && !valid_bwlimit(&value) {
        return Err("That isn't a valid speed limit.".to_string());
    }
    store(&app, BWLIMIT, Value::String(value.clone()))?;
    crate::workers::follow_limit(&app);
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_limits_are_accepted() {
        for value in [
            "1M",
            "2.5M",
            "500K",
            "1G",
            "08:00,5M 18:00,off",
            "22:30,0.5M 06:00,off",
        ] {
            assert!(valid_bwlimit(value), "{value}");
        }
        for value in [
            "",
            "0M",
            "M",
            "5",
            "-1M",
            "1.M",
            ".5M",
            "1.2.3M",
            "1M --config x",
            "24:00,1M",
            "8:00,1M",
            "08:60,1M",
            "08:00",
            "08:00,1M  18:00,off",
            "off",
        ] {
            assert!(!valid_bwlimit(value), "{value}");
        }
    }

    #[test]
    fn own_settings_beat_the_old_app() {
        let settings = |value: &str| Some(Map::from_iter([(BWLIMIT.to_string(), value.into())]));
        assert_eq!(pick(BWLIMIT, None, None), None);
        assert_eq!(pick(BWLIMIT, None, settings("5M")), Some("5M".into()));
        assert_eq!(
            pick(BWLIMIT, Some(Map::new()), settings("5M")),
            Some("5M".into())
        );
        assert_eq!(pick(BWLIMIT, settings(""), settings("5M")), Some("".into()));
        assert_eq!(
            pick(BWLIMIT, settings("1M"), settings("5M")),
            Some("1M".into())
        );
    }
}
