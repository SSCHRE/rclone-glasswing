use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::remotes::configured_remote;
use crate::scans::blocking;
use crate::updates::open_in_browser;
use crate::workers::{cache_mode, probe, Pool, Worker};
use crate::{now_millis, rclone_command, schedules, settings};

const CHANGED: &str = "drives-changed";
const WINFSP_PAGE: &str = "https://winfsp.dev/rel/";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Mount {
    pub remote: String,
    place: String,
    cache_mode: &'static str,
    read_only: bool,
    started_at: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Drives {
    supported: bool,
    problem: Option<&'static str>,
    needs_winfsp: bool,
    letters: Vec<String>,
    root: Option<String>,
    mounts: Vec<Mount>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MountRequest {
    remote: String,
    #[serde(default)]
    place: String,
    cache_mode: String,
    #[serde(default)]
    read_only: bool,
}

#[derive(Serialize)]
pub struct Unmounted {
    pending: u64,
    drives: Drives,
}

#[derive(Clone, Serialize)]
struct Lost {
    remote: String,
    place: String,
    message: String,
}

#[cfg(windows)]
mod platform {
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    pub const SUPPORTED: bool = true;
    pub const NEEDS_WINFSP: bool = true;

    const WINFSP_KEYS: [&str; 2] = ["SOFTWARE\\WOW6432Node\\WinFsp", "SOFTWARE\\WinFsp"];
    const MAPPED_DRIVES: &str = "Network";

    pub fn problem() -> Option<&'static str> {
        let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
        let installed = WINFSP_KEYS
            .iter()
            .any(|key| machine.open_subkey(key).is_ok());
        (!installed).then_some(
            "Windows needs WinFsp to mount drives. It's free: install it, then try again.",
        )
    }

    pub fn root() -> Option<String> {
        None
    }

    fn is_letter(place: &str) -> bool {
        matches!(place.as_bytes(), [b'D'..=b'Z', b':'])
    }

    fn in_use(drives: u32, letter: u8) -> bool {
        drives & (1 << (letter - b'A')) != 0
    }

    pub(super) fn free_letters(drives: u32, mapped: &[String]) -> Vec<String> {
        (b'D'..=b'Z')
            .rev()
            .filter(|letter| !in_use(drives, *letter))
            .map(|letter| format!("{}:", char::from(letter)))
            .filter(|place| {
                !mapped
                    .iter()
                    .any(|name| place.trim_end_matches(':').eq_ignore_ascii_case(name))
            })
            .collect()
    }

    pub fn letters() -> Vec<String> {
        let mapped: Vec<String> = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(MAPPED_DRIVES)
            .map(|key| key.enum_keys().flatten().collect())
            .unwrap_or_default();
        free_letters(unsafe { GetLogicalDrives() }, &mapped)
    }

    pub fn place_for(_remote: &str, wanted: &str) -> Result<String, String> {
        let place = wanted.trim().to_ascii_uppercase();
        if is_letter(&place) {
            Ok(place)
        } else {
            Err("Pick a drive letter.".to_string())
        }
    }

    pub fn prepare(place: &str) -> Result<(), String> {
        if in_use(unsafe { GetLogicalDrives() }, place.as_bytes()[0]) {
            return Err(format!("{place} is already in use. Pick another letter."));
        }
        Ok(())
    }

    pub fn is_mounted(place: &str) -> bool {
        in_use(unsafe { GetLogicalDrives() }, place.as_bytes()[0])
            && Path::new(&format!("{place}\\")).exists()
    }

    pub fn clean_up(_place: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn flags(remote: &str) -> Vec<String> {
        vec![format!("--volname={remote}")]
    }

    pub fn describe_problem(message: String) -> String {
        if message.contains("mountpoint path already exists") {
            "That drive letter is already in use. Pick another one.".to_string()
        } else {
            message
        }
    }
}

#[cfg(any(target_os = "linux", test))]
mod folders {
    pub fn unescape(field: &str) -> String {
        let bytes = field.as_bytes();
        let mut result = Vec::with_capacity(bytes.len());
        let mut index = 0;
        while index < bytes.len() {
            let code = (bytes[index] == b'\\')
                .then(|| field.get(index + 1..index + 4))
                .flatten()
                .and_then(|digits| u8::from_str_radix(digits, 8).ok());
            match code {
                Some(byte) => {
                    result.push(byte);
                    index += 4;
                }
                None => {
                    result.push(bytes[index]);
                    index += 1;
                }
            }
        }
        String::from_utf8_lossy(&result).into_owned()
    }

    pub fn is_listed(table: &str, place: &str) -> bool {
        table
            .lines()
            .filter_map(|line| line.split(' ').nth(4))
            .any(|field| unescape(field) == place)
    }

    pub fn full_path(wanted: &str, home: &str) -> Option<String> {
        let wanted = wanted.trim();
        let path = match wanted.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{home}{rest}"),
            _ => wanted.to_string(),
        };
        let parts: Vec<&str> = path
            .strip_prefix('/')?
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect();
        (!parts.is_empty() && !parts.contains(&"..")).then(|| format!("/{}", parts.join("/")))
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::fs;
    use std::io::ErrorKind;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use super::folders::{full_path, is_listed};

    pub const SUPPORTED: bool = true;
    pub const NEEDS_WINFSP: bool = false;

    const UNMOUNTERS: [&str; 2] = ["fusermount3", "fusermount"];

    fn home() -> String {
        std::env::var("HOME").unwrap_or_default()
    }

    pub fn problem() -> Option<&'static str> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let found = std::env::split_paths(&path)
            .any(|dir| UNMOUNTERS.iter().any(|name| dir.join(name).is_file()));
        (!found || !Path::new("/dev/fuse").exists()).then_some(
            "Mounting needs FUSE. Install fuse3 (on Ubuntu: sudo apt install fuse3), then try again.",
        )
    }

    pub fn root() -> Option<String> {
        Some(format!("{}/rclone", home().trim_end_matches('/')))
    }

    pub fn letters() -> Vec<String> {
        Vec::new()
    }

    pub fn place_for(remote: &str, wanted: &str) -> Result<String, String> {
        let standard = format!("~/rclone/{remote}");
        let wanted = if wanted.trim().is_empty() {
            &standard
        } else {
            wanted
        };
        full_path(wanted, &home())
            .ok_or_else(|| "Pick a folder for the drive, like ~/rclone/photos.".to_string())
    }

    pub fn prepare(place: &str) -> Result<(), String> {
        if is_mounted(place) {
            return Err(format!(
                "Something is already mounted on {place}. Pick another folder."
            ));
        }
        match fs::read_dir(place) {
            Ok(mut entries) => match entries.next() {
                None => Ok(()),
                Some(_) => Err(format!("{place} isn't empty. Pick an empty or new folder.")),
            },
            Err(error) if error.kind() == ErrorKind::NotFound => fs::create_dir_all(place)
                .map_err(|error| format!("Couldn't create {place}: {error}")),
            Err(error) => Err(format!("Can't use {place}: {error}")),
        }
    }

    pub fn is_mounted(place: &str) -> bool {
        fs::read_to_string("/proc/self/mountinfo").is_ok_and(|table| is_listed(&table, place))
    }

    pub fn clean_up(place: &str) -> Result<(), String> {
        for program in UNMOUNTERS {
            if !is_mounted(place) {
                return Ok(());
            }
            let _ = Command::new(program)
                .args(["-u", "-z", "--", place])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        if is_mounted(place) {
            return Err(format!(
                "Something is still using {place}. Close it and try again."
            ));
        }
        Ok(())
    }

    pub fn flags(_remote: &str) -> Vec<String> {
        Vec::new()
    }

    pub fn describe_problem(message: String) -> String {
        message
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    const UNSUPPORTED: &str = "Mounting isn't supported on this system yet.";

    pub const SUPPORTED: bool = false;
    pub const NEEDS_WINFSP: bool = false;

    pub fn problem() -> Option<&'static str> {
        Some(UNSUPPORTED)
    }

    pub fn root() -> Option<String> {
        None
    }

    pub fn letters() -> Vec<String> {
        Vec::new()
    }

    pub fn place_for(_remote: &str, _wanted: &str) -> Result<String, String> {
        Err(UNSUPPORTED.to_string())
    }

    pub fn prepare(_place: &str) -> Result<(), String> {
        Err(UNSUPPORTED.to_string())
    }

    pub fn is_mounted(_place: &str) -> bool {
        false
    }

    pub fn clean_up(_place: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn flags(_remote: &str) -> Vec<String> {
        Vec::new()
    }

    pub fn describe_problem(message: String) -> String {
        message
    }
}

fn status(app: &AppHandle) -> Drives {
    let problem = platform::problem();
    Drives {
        supported: platform::SUPPORTED,
        problem,
        needs_winfsp: platform::NEEDS_WINFSP && problem.is_some(),
        letters: platform::letters(),
        root: platform::root(),
        mounts: app.state::<Pool<Mount>>().list(),
    }
}

fn changed(app: &AppHandle, lost: Option<Lost>) {
    let _ = app.emit(CHANGED, lost);
    schedules::refresh_tray(app);
}

fn ended(app: &AppHandle, mount: &Mount, worker: &Worker) {
    app.state::<Pool<Mount>>().remove(worker);
    let lost = worker.is_lost().then(|| {
        let _ = platform::clean_up(&mount.place);
        let lost = Lost {
            remote: mount.remote.clone(),
            place: mount.place.clone(),
            message: worker.problem(),
        };
        schedules::notify_in_background(
            app,
            &format!("{} was disconnected", lost.place),
            &format!("{}: {}", lost.remote, lost.message),
        );
        lost
    });
    if worker.was_ready() {
        changed(app, lost);
    }
}

fn start(app: &AppHandle, remote: String, request: &MountRequest) -> Result<Drives, String> {
    if let Some(problem) = platform::problem() {
        return Err(problem.to_string());
    }
    let cache_mode = cache_mode(&request.cache_mode)?;
    let place = platform::place_for(&remote, &request.place)?;
    let target = format!("{remote}:");
    probe(&target)?;
    platform::prepare(&place)?;

    let mut command = rclone_command();
    command
        .arg("mount")
        .args(platform::flags(&remote))
        .arg(format!("--vfs-cache-mode={cache_mode}"))
        .args(settings::bwlimit_args(app));
    if request.read_only {
        command.arg("--read-only");
    }
    command.args(["--", &target, &place]);

    let mount = Mount {
        remote,
        place: place.clone(),
        cache_mode,
        read_only: request.read_only,
        started_at: now_millis(),
    };
    let handle = app.clone();
    let watched = mount.clone();
    let wanted = mount.clone();
    let running = app.state::<Pool<Mount>>().start(
        mount,
        command,
        |other| {
            if other.remote == wanted.remote {
                Some(format!("{} is already mounted.", other.remote))
            } else if other.place == wanted.place {
                Some(format!(
                    "{} is already used by {}.",
                    other.place, other.remote
                ))
            } else {
                None
            }
        },
        move |worker| ended(&handle, &watched, worker),
    )?;
    if let Err(message) = running.worker.wait_until(|| platform::is_mounted(&place)) {
        let _ = platform::clean_up(&place);
        return Err(platform::describe_problem(message));
    }
    changed(app, None);
    Ok(status(app))
}

pub fn clean_up(mounts: &[Mount]) {
    for mount in mounts {
        let _ = platform::clean_up(&mount.place);
    }
}

#[tauri::command]
pub async fn get_drives(app: AppHandle) -> Result<Drives, String> {
    blocking(move || Ok(status(&app))).await
}

#[tauri::command]
pub async fn mount_remote(app: AppHandle, request: MountRequest) -> Result<Drives, String> {
    let remote = configured_remote(&request.remote).await?;
    blocking(move || start(&app, remote, &request)).await
}

#[tauri::command]
pub async fn unmount_remote(
    app: AppHandle,
    remote: String,
    force: bool,
) -> Result<Unmounted, String> {
    blocking(move || {
        let mount = app
            .state::<Pool<Mount>>()
            .find(|item| item.remote == remote);
        let mut pending = 0;
        if let Some(mount) = mount {
            if !force {
                pending = mount.worker.pending_uploads();
            }
            if pending == 0 {
                mount.worker.stop();
                platform::clean_up(&mount.info.place)?;
            }
        }
        Ok(Unmounted {
            pending,
            drives: status(&app),
        })
    })
    .await
}

#[tauri::command]
pub fn open_winfsp_page() -> Result<(), String> {
    open_in_browser(WINFSP_PAGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn letters_in_use_are_left_out() {
        let c_and_z = (1 << 2) | (1 << 25);
        let letters = platform::free_letters(c_and_z, &["y".to_string()]);
        assert_eq!(letters.first().map(String::as_str), Some("X:"));
        assert_eq!(letters.last().map(String::as_str), Some("D:"));
        assert_eq!(letters.len(), 21);
    }

    #[cfg(windows)]
    #[test]
    fn only_drive_letters_are_accepted() {
        assert_eq!(platform::place_for("r", "x:").as_deref(), Ok("X:"));
        for place in ["", "C:", "X", "X:\\", "1:", "--rc", "\u{e9}:"] {
            assert!(platform::place_for("r", place).is_err(), "{place}");
        }
    }

    #[test]
    fn mounted_folders_are_found() {
        let table = "36 35 98:0 / /home/me/rclone/my\\040photos rw,nosuid shared:1 - fuse.rclone photos: rw\n\
            37 35 0:5 / /proc rw - proc proc rw";
        assert!(folders::is_listed(table, "/home/me/rclone/my photos"));
        assert!(folders::is_listed(table, "/proc"));
        assert!(!folders::is_listed(table, "/home/me/rclone"));
        assert_eq!(folders::unescape("a\\134b\\0é\\"), "a\\b\\0é\\");
    }

    #[test]
    fn mount_folders_are_full_paths() {
        let path = |wanted| folders::full_path(wanted, "/home/me");
        assert_eq!(path("~/rclone/a/").as_deref(), Some("/home/me/rclone/a"));
        assert_eq!(path(" /mnt//b/. ").as_deref(), Some("/mnt/b"));
        for wanted in ["", "/", "photos", "~other/x", "/home/../etc"] {
            assert_eq!(path(wanted), None, "{wanted}");
        }
    }
}
