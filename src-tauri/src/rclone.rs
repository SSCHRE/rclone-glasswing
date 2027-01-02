use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::updates::{self, BusyGuard};
use crate::user_path;

const LATEST_API: &str = "https://api.github.com/repos/rclone/rclone/releases/latest";
const RELEASES_PAGE: &str = "https://github.com/rclone/rclone/releases";
const INSTALL_PAGE: &str = "https://rclone.org/install/";
const FILE_NAME: &str = if cfg!(windows) {
    "rclone.exe"
} else {
    "rclone"
};
const NO_DOWNLOAD: &str = "There's no rclone download for this kind of computer.";
const DAMAGED: &str = "The rclone download is damaged. Try again.";

static OWN_COPY: OnceLock<PathBuf> = OnceLock::new();
static FOUND: Mutex<Option<OsString>> = Mutex::new(None);
static INSTALLING: AtomicBool = AtomicBool::new(false);
static CANCELLED: AtomicBool = AtomicBool::new(false);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    version: String,
    path_error: Option<String>,
}

fn archive_path(own: &Path) -> PathBuf {
    own.with_file_name("download.zip")
}

fn staged_path(own: &Path) -> PathBuf {
    own.with_file_name(format!("new-{FILE_NAME}"))
}

fn remove_leftovers(own: &Path) {
    let _ = fs::remove_file(archive_path(own));
    let _ = fs::remove_file(staged_path(own));
}

pub fn init(app: &AppHandle) {
    if let Ok(dir) = app.path().app_local_data_dir() {
        let own = dir.join("rclone").join(FILE_NAME);
        remove_leftovers(&own);
        let _ = OWN_COPY.set(own);
    }
}

fn usual_places() -> Vec<PathBuf> {
    if cfg!(windows) {
        return Vec::new();
    }
    let home = env::var_os("HOME").map(PathBuf::from);
    home.iter()
        .flat_map(|home| [home.join(".local/bin"), home.join("bin")])
        .chain(
            [
                "/usr/local/bin",
                "/usr/bin",
                "/snap/bin",
                "/opt/homebrew/bin",
                "/home/linuxbrew/.linuxbrew/bin",
            ]
            .map(PathBuf::from),
        )
        .map(|dir| dir.join(FILE_NAME))
        .collect()
}

fn pick(searched: &[PathBuf], others: Vec<PathBuf>) -> Option<OsString> {
    if searched.iter().any(|dir| dir.join(FILE_NAME).is_file()) {
        return Some("rclone".into());
    }
    others
        .into_iter()
        .find(|path| path.is_file())
        .map(PathBuf::into_os_string)
}

fn locate() -> Option<OsString> {
    let mut searched: Vec<PathBuf> = env::var_os("PATH")
        .map(|path| env::split_paths(&path).collect())
        .unwrap_or_default();
    if cfg!(windows) {
        searched.retain(|dir| !dir.as_os_str().is_empty());
        let exe = env::current_exe().ok();
        searched.extend(exe.as_deref().and_then(Path::parent).map(Path::to_path_buf));
    }
    let mut others = usual_places();
    others.extend(OWN_COPY.get().cloned());
    pick(&searched, others)
}

pub fn program() -> OsString {
    let mut found = FOUND.lock().unwrap();
    if found.is_none() {
        *found = locate();
    }
    found.clone().unwrap_or_else(|| "rclone".into())
}

fn forget() {
    *FOUND.lock().unwrap() = None;
}

fn is_missing() -> bool {
    forget();
    crate::rclone_command()
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_err_and(|error| error.kind() == ErrorKind::NotFound)
}

fn asset_suffix(os: &str, arch: &str) -> Option<String> {
    let os = match os {
        "windows" | "linux" => os,
        "macos" => "osx",
        _ => return None,
    };
    let arch = match arch {
        "x86_64" => "amd64",
        "x86" => "386",
        "aarch64" => "arm64",
        "arm" => "arm-v7",
        _ => return None,
    };
    Some(format!("-{os}-{arch}.zip"))
}

fn unpack(archive: &Path, dest: &Path) -> Result<(), String> {
    let file = fs::File::open(archive).map_err(updates::write_error)?;
    let mut zip = zip::ZipArchive::new(file).map_err(|_| DAMAGED)?;
    let name = zip
        .file_names()
        .filter_map(Result::ok)
        .find(|name| name.rsplit('/').next() == Some(FILE_NAME))
        .map(|name| name.into_owned())
        .ok_or(DAMAGED)?;
    let mut entry = zip.by_name(&name).map_err(|_| DAMAGED)?;
    let mut file = fs::File::create(dest).map_err(updates::write_error)?;
    io::copy(&mut entry, &mut file).map_err(|error| match error.raw_os_error() {
        Some(_) => updates::write_error(error),
        None => DAMAGED.to_string(),
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o755))
            .map_err(updates::write_error)?;
    }
    file.sync_all().map_err(updates::write_error)
}

fn try_out(program: &Path) -> Result<(), String> {
    let output = crate::quiet_command(program)
        .arg("version")
        .output()
        .map_err(|error| {
            format!("rclone was downloaded but can't be started, your antivirus may be blocking it: {error}")
        })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(crate::remotes::clean_error(
            &String::from_utf8_lossy(&output.stderr),
            "rclone was downloaded but doesn't work on this computer.",
        ))
    }
}

fn stop_if_cancelled() -> Result<(), String> {
    if CANCELLED.load(Ordering::SeqCst) {
        Err("The install was cancelled.".to_string())
    } else {
        Ok(())
    }
}

fn download(app: &AppHandle, target: &Path) -> Result<(), String> {
    let suffix = asset_suffix(env::consts::OS, env::consts::ARCH).ok_or(NO_DOWNLOAD)?;
    let release = updates::fetch_release(LATEST_API)?;
    let (asset, sha256) = release
        .asset_ending_with(&suffix, RELEASES_PAGE)
        .ok_or(NO_DOWNLOAD)?;
    let (archive, staged) = (archive_path(target), staged_path(target));
    if let Some(dir) = target.parent() {
        fs::create_dir_all(dir).map_err(updates::write_error)?;
    }
    let result = updates::download_to(asset, &sha256, &archive, |progress| {
        stop_if_cancelled()?;
        let _ = app.emit("rclone-install-progress", progress);
        Ok(())
    })
    .and_then(|()| unpack(&archive, &staged))
    .and_then(|()| try_out(&staged))
    .and_then(|()| stop_if_cancelled())
    .and_then(|()| fs::rename(&staged, target).map_err(updates::write_error));
    remove_leftovers(target);
    forget();
    result
}

fn install(app: &AppHandle, add_to_path: bool) -> Result<Option<String>, String> {
    let _guard = BusyGuard::claim(&INSTALLING)
        .map_err(|_| "rclone is already being installed. Try again in a moment.")?;
    CANCELLED.store(false, Ordering::SeqCst);
    let target = OWN_COPY
        .get()
        .ok_or("Couldn't find a folder to put rclone in.")?;
    if is_missing() {
        download(app, target)?;
    }
    if add_to_path && target.is_file() {
        return Ok(user_path::add(target).err());
    }
    Ok(None)
}

#[tauri::command]
pub async fn is_rclone_missing() -> bool {
    tauri::async_runtime::spawn_blocking(is_missing)
        .await
        .unwrap_or(false)
}

#[tauri::command]
pub async fn install_rclone(app: AppHandle, add_to_path: bool) -> Result<Installed, String> {
    let path_error = updates::blocking(move || install(&app, add_to_path)).await?;
    let version = crate::get_rclone_version().await?;
    Ok(Installed {
        version,
        path_error,
    })
}

#[tauri::command]
pub fn cancel_rclone_install() {
    CANCELLED.store(true, Ordering::SeqCst);
}

#[tauri::command]
pub fn open_rclone_page() -> Result<(), String> {
    updates::open_in_browser(INSTALL_PAGE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn folder(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("glasswing-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn every_platform_gets_its_own_download() {
        let suffix = |os, arch| asset_suffix(os, arch).unwrap_or_default();
        assert_eq!(suffix("windows", "x86_64"), "-windows-amd64.zip");
        assert_eq!(suffix("windows", "aarch64"), "-windows-arm64.zip");
        assert_eq!(suffix("linux", "arm"), "-linux-arm-v7.zip");
        assert_eq!(suffix("macos", "aarch64"), "-osx-arm64.zip");
        assert_eq!(asset_suffix("linux", "riscv64"), None);
        assert_eq!(asset_suffix("haiku", "x86_64"), None);
    }

    #[test]
    fn an_installed_rclone_beats_our_own_copy() {
        let dir = folder("pick");
        let (installed, own) = (dir.join("installed"), dir.join("own"));
        fs::create_dir_all(&installed).unwrap();
        fs::create_dir_all(&own).unwrap();
        let own = own.join(FILE_NAME);
        let searched = [installed.clone()];
        assert_eq!(pick(&searched, vec![own.clone()]), None);
        fs::write(&own, "").unwrap();
        assert_eq!(
            pick(&searched, vec![own.clone()]),
            Some(own.clone().into_os_string())
        );
        fs::write(installed.join(FILE_NAME), "").unwrap();
        assert_eq!(pick(&searched, vec![own]), Some("rclone".into()));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_the_program_is_unpacked() {
        let dir = folder("unpack");
        let (archive, dest) = (dir.join("download.zip"), dir.join("program"));
        let mut writer = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, text) in [
            ("rclone-v1/README.txt".to_string(), "readme"),
            ("rclone-v1/rclone.1".to_string(), "manual"),
            (format!("rclone-v1/{FILE_NAME}"), "program"),
        ] {
            writer.start_file(name, options).unwrap();
            writer.write_all(text.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
        unpack(&archive, &dest).unwrap();
        assert_eq!(fs::read_to_string(&dest).unwrap(), "program");
        fs::write(&archive, "not a zip").unwrap();
        assert_eq!(unpack(&archive, &dest), Err(DAMAGED.to_string()));
        fs::remove_dir_all(&dir).unwrap();
    }
}
