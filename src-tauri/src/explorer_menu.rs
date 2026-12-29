use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter};

use crate::settings;

const UPLOAD_ARG: &str = "--upload=";
const ENABLED: &str = "explorerUpload";
const ASKED: &str = "explorerUploadAsked";
const GATHER: Duration = Duration::from_millis(400);

static UPLOADS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static ROUND: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExplorerMenu {
    supported: bool,
    enabled: bool,
    offer: bool,
}

#[cfg(windows)]
mod registry {
    use std::io;
    use std::path::Path;

    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    pub const SUPPORTED: bool = true;

    const CLASSES: &str = "Software\\Classes";
    const KEYS: [&str; 2] = [
        "*\\shell\\GlasswingUpload",
        "Directory\\shell\\GlasswingUpload",
    ];
    const LABEL: &str = "Upload with Glasswing";

    fn classes() -> io::Result<RegKey> {
        RegKey::predef(HKEY_CURRENT_USER)
            .create_subkey(CLASSES)
            .map(|(key, _)| key)
    }

    fn own_program() -> io::Result<String> {
        std::env::current_exe().map(|exe| exe.to_string_lossy().into_owned())
    }

    pub(super) fn command_for(program: &str) -> String {
        format!("\"{program}\" \"{}%1\"", super::UPLOAD_ARG)
    }

    fn read_command(classes: &RegKey, key: &str) -> Option<String> {
        classes
            .open_subkey(format!("{key}\\command"))
            .and_then(|command| command.get_value(""))
            .ok()
    }

    fn program_in(command: &str) -> Option<&str> {
        command.strip_prefix('"')?.split('"').next()
    }

    pub(super) fn points_to(classes: &RegKey, program: &str) -> bool {
        let wanted = command_for(program);
        KEYS.iter().all(|key| {
            read_command(classes, key).is_some_and(|command| command.eq_ignore_ascii_case(&wanted))
        })
    }

    pub(super) fn broken(classes: &RegKey) -> bool {
        KEYS.iter().any(|key| {
            !read_command(classes, key)
                .is_some_and(|command| program_in(&command).is_some_and(|p| Path::new(p).is_file()))
        })
    }

    pub(super) fn add(classes: &RegKey, program: &str) -> io::Result<()> {
        for key in KEYS {
            let (entry, _) = classes.create_subkey(key)?;
            entry.set_value("", &LABEL)?;
            entry.set_value("Icon", &program)?;
            entry.set_value("MultiSelectModel", &"Player")?;
            let (command, _) = entry.create_subkey("command")?;
            command.set_value("", &command_for(program))?;
        }
        Ok(())
    }

    pub(super) fn remove(classes: &RegKey) -> io::Result<()> {
        for key in KEYS {
            match classes.delete_subkey_all(key) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        Ok(())
    }

    pub fn is_on() -> bool {
        classes()
            .is_ok_and(|classes| own_program().is_ok_and(|program| points_to(&classes, &program)))
    }

    pub fn is_broken() -> bool {
        classes().is_ok_and(|classes| broken(&classes))
    }

    pub fn turn_on() -> io::Result<()> {
        add(&classes()?, &own_program()?)
    }

    pub fn turn_off() -> io::Result<()> {
        remove(&classes()?)
    }
}

#[cfg(not(windows))]
mod registry {
    use std::io;

    pub const SUPPORTED: bool = false;

    fn unsupported() -> io::Result<()> {
        Err(io::Error::other("this only works on Windows"))
    }

    pub fn is_on() -> bool {
        false
    }

    pub fn is_broken() -> bool {
        false
    }

    pub fn turn_on() -> io::Result<()> {
        unsupported()
    }

    pub fn turn_off() -> io::Result<()> {
        unsupported()
    }
}

pub fn upload_paths(args: impl IntoIterator<Item = String>) -> Vec<String> {
    args.into_iter()
        .filter_map(|arg| arg.strip_prefix(UPLOAD_ARG).map(str::to_string))
        .filter(|path| !path.is_empty())
        .collect()
}

fn gather(waiting: &mut Vec<String>, paths: Vec<String>) {
    for path in paths {
        if !waiting.contains(&path) {
            waiting.push(path);
        }
    }
}

pub fn queue(app: &AppHandle, paths: Vec<String>) {
    if paths.is_empty() {
        return;
    }
    gather(&mut UPLOADS.lock().unwrap(), paths);
    let round = ROUND.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    thread::spawn(move || {
        thread::sleep(GATHER);
        if ROUND.load(Ordering::SeqCst) == round {
            let _ = app.emit("explorer-uploads", ());
        }
    });
}

fn wanted(app: &AppHandle) -> bool {
    settings::load(app, ENABLED)
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

pub fn start(app: &AppHandle) {
    let args = std::env::args_os().map(|arg| arg.to_string_lossy().into_owned());
    queue(app, upload_paths(args));
    if cfg!(debug_assertions) {
        return;
    }
    let app = app.clone();
    thread::spawn(move || {
        if wanted(&app) && registry::is_broken() {
            let _ = registry::turn_on();
        }
    });
}

#[tauri::command]
pub fn take_explorer_uploads() -> Vec<String> {
    std::mem::take(&mut *UPLOADS.lock().unwrap())
}

#[tauri::command]
pub fn get_explorer_menu(app: AppHandle) -> ExplorerMenu {
    let enabled = registry::is_on();
    ExplorerMenu {
        supported: registry::SUPPORTED,
        enabled,
        offer: registry::SUPPORTED
            && !cfg!(debug_assertions)
            && !enabled
            && settings::load(&app, ASKED).is_none(),
    }
}

#[tauri::command]
pub fn set_explorer_menu(app: AppHandle, enabled: bool) -> Result<ExplorerMenu, String> {
    let changed = if enabled {
        registry::turn_on()
    } else {
        registry::turn_off()
    };
    changed.map_err(|error| format!("Couldn't change the Explorer menu: {error}"))?;
    settings::store(&app, ENABLED, Value::Bool(enabled))?;
    settings::store(&app, ASKED, Value::Bool(true))?;
    Ok(get_explorer_menu(app))
}

#[tauri::command]
pub fn dismiss_explorer_offer(app: AppHandle) -> Result<(), String> {
    settings::store(&app, ASKED, Value::Bool(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn only_upload_arguments_are_taken() {
        let args = strings(&[
            "glasswing.exe",
            "--hidden",
            "--upload=C:\\My Files\\a=b.txt",
            "--upload=",
            "C:\\other.txt",
            "--upload=D:\\Photos",
        ]);
        assert_eq!(
            upload_paths(args),
            strings(&["C:\\My Files\\a=b.txt", "D:\\Photos"])
        );
    }

    #[test]
    fn the_same_file_is_queued_once() {
        let mut waiting = strings(&["a"]);
        gather(&mut waiting, strings(&["b", "a", "b"]));
        assert_eq!(waiting, strings(&["a", "b"]));
    }

    #[cfg(windows)]
    #[test]
    fn the_menu_entry_is_added_checked_and_removed() {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let user = RegKey::predef(HKEY_CURRENT_USER);
        let path = format!("Software\\GlasswingTest-{}", std::process::id());
        let (classes, _) = user.create_subkey(&path).unwrap();
        let here = std::env::current_exe().unwrap();
        let here = here.to_string_lossy();
        let gone = "C:\\Näme with space\\gone.exe";

        let start = (
            registry::points_to(&classes, &here),
            registry::broken(&classes),
        );
        registry::add(&classes, gone).unwrap();
        let moved = (
            registry::points_to(&classes, gone),
            registry::points_to(&classes, &here),
            registry::broken(&classes),
        );
        registry::add(&classes, &here).unwrap();
        let added = (
            registry::points_to(&classes, &here),
            registry::broken(&classes),
        );
        let label: String = classes
            .open_subkey("*\\shell\\GlasswingUpload")
            .and_then(|entry| entry.get_value(""))
            .unwrap();
        registry::remove(&classes).unwrap();
        let removed = classes.open_subkey("*\\shell\\GlasswingUpload").is_err()
            && classes
                .open_subkey("Directory\\shell\\GlasswingUpload")
                .is_err();
        let again = registry::remove(&classes);
        user.delete_subkey_all(&path).unwrap();

        assert_eq!(start, (false, true));
        assert_eq!(moved, (true, false, true));
        assert_eq!(added, (true, false));
        assert_eq!(label, "Upload with Glasswing");
        assert!(removed && again.is_ok());
        assert_eq!(
            registry::command_for("C:\\a b\\g.exe"),
            "\"C:\\a b\\g.exe\" \"--upload=%1\""
        );
    }
}
