use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{browse, window_state, AppState};

const LATEST_API: &str = "https://api.github.com/repos/SSCHRE/rclone-glasswing/releases/latest";
const RELEASES_PAGE: &str = "https://github.com/SSCHRE/rclone-glasswing/releases";
const PORTABLE_UPDATE_NAME: &str = "Glasswing.update.exe";
const OFFLINE: &str = "Couldn't reach GitHub. Check your internet connection and try again.";
const RATE_LIMITED: &str = "GitHub is rate limiting requests right now. Try again in a bit.";
const NOT_WRITABLE: &str =
    "This folder isn't writable, so the portable version can't replace itself.";
const MISSING_DOWNLOAD: &str = "The downloaded update is missing, download it again.";
const NO_UPDATE_FILE: &str = "This release doesn't have an update file for your install yet.";

#[derive(Clone, Copy, Debug, PartialEq)]
enum InstallKind {
    Dev,
    Portable,
    Nsis,
    Msi,
    AppImage,
    Deb,
    Rpm,
    Unsupported,
}

impl InstallKind {
    fn asset_suffix(self) -> Option<&'static str> {
        match self {
            Self::Portable => Some("-windows-portable.exe"),
            Self::Nsis => Some("-windows-setup.exe"),
            Self::Msi => Some("-windows.msi"),
            Self::AppImage => Some("-linux-x86_64.appimage"),
            Self::Deb => Some("-linux-amd64.deb"),
            Self::Rpm => Some("-linux-x86_64.rpm"),
            Self::Dev | Self::Unsupported => None,
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Deb | Self::Rpm => "Linux will ask for your password to install it.",
            Self::Msi => "Windows will ask for permission to install it.",
            _ => "Glasswing will close for a moment and start again.",
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Asset {
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
    browser_download_url: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Release {
    tag_name: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

impl Release {
    fn version(&self) -> &str {
        self.tag_name.trim_start_matches(['v', 'V'])
    }

    fn verified_asset(&self, kind: InstallKind) -> Option<(&Asset, String)> {
        self.asset_ending_with(kind.asset_suffix()?, RELEASES_PAGE)
    }

    pub fn asset_ending_with(&self, suffix: &str, page: &str) -> Option<(&Asset, String)> {
        let asset = self
            .assets
            .iter()
            .find(|asset| asset.name.to_lowercase().ends_with(suffix))?;
        let digest = parse_digest(asset.digest.as_deref())?;
        is_release_download(&asset.browser_download_url, page).then_some((asset, digest))
    }
}

#[derive(Clone)]
struct Downloaded {
    version: String,
    kind: InstallKind,
    path: PathBuf,
    sha256: String,
}

#[derive(Default)]
pub struct UpdateState {
    downloaded: Mutex<Option<Downloaded>>,
    busy: AtomicBool,
}

pub struct BusyGuard<'a>(&'a AtomicBool);

impl<'a> BusyGuard<'a> {
    pub fn claim(flag: &'a AtomicBool) -> Result<Self, String> {
        if flag.swap(true, Ordering::SeqCst) {
            Err("An update is already in progress.".to_string())
        } else {
            Ok(Self(flag))
        }
    }
}

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    current: String,
    latest: String,
    available: bool,
    published_at: Option<String>,
    can_install: bool,
    note: String,
    downloaded: bool,
}

#[derive(Clone, Serialize)]
pub struct UpdateProgress {
    transferred: u64,
    total: u64,
    speed: f64,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct RcloneUpdate {
    current: String,
    latest: String,
    available: bool,
}

fn version_parts(value: &str) -> Vec<u64> {
    value
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()
        .unwrap_or("")
        .split('.')
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

fn is_newer(candidate: &str, current: &str) -> bool {
    let (mut left, mut right) = (version_parts(candidate), version_parts(current));
    let length = left.len().max(right.len());
    left.resize(length, 0);
    right.resize(length, 0);
    left > right
}

fn is_version(value: &str) -> bool {
    value.starts_with(|c: char| c.is_ascii_digit())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

fn parse_digest(digest: Option<&str>) -> Option<String> {
    let text = digest?.trim().to_lowercase();
    let hex = text.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit())).then(|| hex.to_string())
}

fn is_release_download(url: &str, page: &str) -> bool {
    url.strip_prefix(page)
        .is_some_and(|rest| rest.starts_with("/download/") && !rest.contains(".."))
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn file_digest(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = std::io::Read::read(&mut file, &mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(to_hex(&hasher.finalize()))
}

fn has_command(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

fn owned_by(program: &str, flag: &str, exe: &Path) -> bool {
    Command::new(program)
        .arg(flag)
        .arg(exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn install_kind() -> InstallKind {
    if cfg!(debug_assertions) {
        return InstallKind::Dev;
    }
    let Ok(exe) = std::env::current_exe() else {
        return InstallKind::Unsupported;
    };
    if cfg!(windows) {
        if exe.with_file_name("uninstall.exe").is_file() {
            return InstallKind::Nsis;
        }
        let in_program_files = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
            .iter()
            .filter_map(std::env::var_os)
            .any(|dir| !dir.is_empty() && exe.starts_with(dir));
        return if in_program_files {
            InstallKind::Msi
        } else {
            InstallKind::Portable
        };
    }
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return InstallKind::Unsupported;
    }
    if std::env::var_os("APPIMAGE").is_some() {
        InstallKind::AppImage
    } else if owned_by("dpkg", "-S", &exe) {
        InstallKind::Deb
    } else if owned_by("rpm", "-qf", &exe) {
        InstallKind::Rpm
    } else {
        InstallKind::Unsupported
    }
}

fn exe_dir_writable() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let probe = exe.with_file_name(format!(".glasswing-write-test-{}", std::process::id()));
    let writable = fs::write(&probe, b"").is_ok();
    let _ = fs::remove_file(&probe);
    writable
}

fn install_problem(kind: InstallKind, release: &Release) -> Option<&'static str> {
    match kind {
        InstallKind::Dev => Some("Updates can't be installed when running from source."),
        InstallKind::Unsupported => {
            Some("This copy can't update itself, download the new version from the releases page.")
        }
        InstallKind::Deb | InstallKind::Rpm if !has_command("pkexec") => {
            Some("pkexec isn't installed, so download the new version from the releases page.")
        }
        InstallKind::Rpm if !has_command("dnf") && !has_command("zypper") => {
            Some("Couldn't find dnf or zypper, so download the new version from the releases page.")
        }
        InstallKind::Portable if !exe_dir_writable() => Some(NOT_WRITABLE),
        _ if release.verified_asset(kind).is_none() => Some(NO_UPDATE_FILE),
        _ => None,
    }
}

fn agent(body_timeout: Duration) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .user_agent("Glasswing")
        .https_only(true)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(body_timeout))
        .timeout_per_read(Some(Duration::from_secs(30)))
        .build()
        .into()
}

fn check_status(status: u16) -> Result<(), String> {
    match status {
        200 => Ok(()),
        403 | 429 => Err(RATE_LIMITED.to_string()),
        404 => Err("There's no release on GitHub yet.".to_string()),
        _ => Err(format!("GitHub answered with an error (HTTP {status}).")),
    }
}

pub fn fetch_release(api: &str) -> Result<Release, String> {
    let mut response = agent(Duration::from_secs(30))
        .get(api)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|_| OFFLINE)?;
    check_status(response.status().as_u16())?;
    let text = response.body_mut().read_to_string().map_err(|_| OFFLINE)?;
    serde_json::from_str::<Release>(&text)
        .ok()
        .filter(|release| is_version(release.version()))
        .ok_or_else(|| "Couldn't read the release info from GitHub.".to_string())
}

fn update_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_cache_dir()
        .map(|dir| dir.join("update"))
        .map_err(|error| error.to_string())
}

pub fn write_error(error: std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        "Couldn't write the download to disk, access was denied.".to_string()
    } else if matches!(error.raw_os_error(), Some(28 | 112)) {
        "There isn't enough free disk space for the download.".to_string()
    } else {
        format!("Couldn't write the download to disk: {error}")
    }
}

pub fn download_to(
    asset: &Asset,
    sha256: &str,
    dest: &Path,
    mut progress: impl FnMut(UpdateProgress) -> Result<(), String>,
) -> Result<(), String> {
    let response = agent(Duration::from_secs(30 * 60))
        .get(&asset.browser_download_url)
        .header("Accept", "application/octet-stream")
        .call()
        .map_err(|_| OFFLINE)?;
    check_status(response.status().as_u16())?;
    let mut reader = response.into_body().into_reader();
    let mut file = fs::File::create(dest).map_err(write_error)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut transferred = 0u64;
    let started = Instant::now();
    let mut reported = started;
    let status = |transferred: u64| UpdateProgress {
        transferred,
        total: asset.size,
        speed: transferred as f64 / started.elapsed().as_secs_f64().max(0.001),
    };
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|_| "The download was interrupted. Try again.")?;
        if read == 0 {
            break;
        }
        transferred += read as u64;
        if asset.size > 0 && transferred > asset.size {
            return Err("The download is bigger than it should be, so it was thrown away.".into());
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read]).map_err(write_error)?;
        if reported.elapsed() >= Duration::from_millis(100) {
            reported = Instant::now();
            progress(status(transferred))?;
        }
    }
    progress(status(transferred))?;
    file.sync_all().map_err(write_error)?;
    if to_hex(&hasher.finalize()) != sha256 {
        return Err("The download didn't match its checksum, so it was thrown away.".into());
    }
    Ok(())
}

fn ensure_idle(app: &AppHandle, what: &str) -> Result<(), String> {
    let running = if app.state::<AppState>().active_job.lock().unwrap().is_some() {
        "job"
    } else if app.state::<browse::TransferState>().is_active() {
        "transfer"
    } else if crate::workers::any_running(app) {
        return Err(format!(
            "Unmount your drives and stop your shares before updating {what}."
        ));
    } else {
        return Ok(());
    };
    Err(format!(
        "A {running} is still running. Wait for it to finish before updating {what}."
    ))
}

fn spawn_detached(command: &mut Command) -> Result<(), String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Couldn't start the update: {error}"))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn swap_file(target: &Path, update: &Path, backup: &Path) -> Result<(), String> {
    let _ = fs::remove_file(backup);
    fs::rename(target, backup).map_err(|_| NOT_WRITABLE)?;
    if let Err(error) = fs::rename(update, target) {
        let _ = fs::rename(backup, target);
        return Err(write_error(error));
    }
    Ok(())
}

fn install_portable(update: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let backup = with_suffix(&exe, ".old");
    swap_file(&exe, update, &backup)?;
    let started = spawn_detached(&mut Command::new(&exe));
    if started.is_err() {
        let _ = fs::remove_file(&exe);
        let _ = fs::rename(&backup, &exe);
    }
    started
}

fn install_appimage(update: &Path) -> Result<(), String> {
    let target = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .ok_or("Couldn't find the running AppImage.")?;
    let staging = with_suffix(&target, ".new");
    let placed = fs::copy(update, &staging)
        .and_then(|_| fs::metadata(&target))
        .and_then(|meta| fs::set_permissions(&staging, meta.permissions()))
        .and_then(|_| fs::rename(&staging, &target));
    if let Err(error) = placed {
        let _ = fs::remove_file(&staging);
        return Err(write_error(error));
    }
    spawn_detached(&mut Command::new(&target))
}

fn install_package(args: &[&str], update: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let output = Command::new("pkexec")
        .args(args)
        .arg(update)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("Couldn't start the update: {error}"))?;
    if !output.status.success() {
        if matches!(output.status.code(), Some(126 | 127)) {
            return Err("The update was cancelled.".to_string());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr.lines().rev().find(|line| !line.trim().is_empty());
        return Err(reason.unwrap_or("The update failed.").trim().to_string());
    }
    spawn_detached(&mut Command::new(exe))
}

fn run_install(done: &Downloaded) -> Result<(), String> {
    match done.kind {
        InstallKind::Portable => install_portable(&done.path),
        InstallKind::Nsis => spawn_detached(Command::new(&done.path).args(["/P", "/R", "/UPDATE"])),
        InstallKind::Msi => {
            spawn_detached(Command::new("msiexec").arg("/i").arg(&done.path).args([
                "/passive",
                "/promptrestart",
                "AUTOLAUNCHAPP=True",
            ]))
        }
        InstallKind::AppImage => install_appimage(&done.path),
        InstallKind::Deb => install_package(&["apt-get", "install", "-y"], &done.path),
        InstallKind::Rpm if has_command("dnf") => {
            install_package(&["dnf", "install", "-y"], &done.path)
        }
        InstallKind::Rpm => install_package(
            &[
                "zypper",
                "--non-interactive",
                "install",
                "--allow-unsigned-rpm",
            ],
            &done.path,
        ),
        InstallKind::Dev | InstallKind::Unsupported => {
            Err("Updates can't be installed here.".to_string())
        }
    }
}

pub async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|error| error.to_string())?
}

pub fn clean_up(app: &AppHandle) {
    let dir = update_dir(app);
    thread::spawn(move || {
        if let Ok(dir) = dir {
            let _ = fs::remove_dir_all(dir);
        }
        if install_kind() != InstallKind::Portable {
            return;
        }
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let _ = fs::remove_file(exe.with_file_name(PORTABLE_UPDATE_NAME));
        let backup = with_suffix(&exe, ".old");
        for _ in 0..20 {
            if !backup.exists() || fs::remove_file(&backup).is_ok() {
                return;
            }
            thread::sleep(Duration::from_millis(500));
        }
    });
}

#[tauri::command]
pub async fn check_app_update(app: AppHandle) -> Result<UpdateInfo, String> {
    blocking(move || {
        let release = fetch_release(LATEST_API)?;
        let current = app.package_info().version.to_string();
        let latest = release.version().to_string();
        let available = is_newer(&latest, &current);
        let kind = install_kind();
        let problem = if available {
            install_problem(kind, &release)
        } else {
            None
        };
        let state = app.state::<UpdateState>();
        let downloaded = state
            .downloaded
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|done| done.version == latest);
        Ok(UpdateInfo {
            available,
            can_install: available && problem.is_none(),
            note: problem.unwrap_or(kind.hint()).to_string(),
            published_at: release.published_at,
            downloaded,
            current,
            latest,
        })
    })
    .await
}

#[tauri::command]
pub async fn download_app_update(app: AppHandle) -> Result<String, String> {
    blocking(move || download_update(&app)).await
}

fn download_update(app: &AppHandle) -> Result<String, String> {
    let state = app.state::<UpdateState>();
    let _guard = BusyGuard::claim(&state.busy)?;
    let release = fetch_release(LATEST_API)?;
    let version = release.version().to_string();
    if !is_newer(&version, &app.package_info().version.to_string()) {
        return Err("You're already on the latest version.".to_string());
    }
    let previous = state.downloaded.lock().unwrap().take();
    if let Some(done) = previous.filter(|done| done.version == version && done.path.is_file()) {
        *state.downloaded.lock().unwrap() = Some(done);
        return Ok(version);
    }
    let kind = install_kind();
    if let Some(problem) = install_problem(kind, &release) {
        return Err(problem.to_string());
    }
    let (asset, sha256) = release.verified_asset(kind).ok_or(NO_UPDATE_FILE)?;
    let path = if kind == InstallKind::Portable {
        std::env::current_exe()
            .map_err(|error| error.to_string())?
            .with_file_name(PORTABLE_UPDATE_NAME)
    } else {
        let dir = update_dir(app)?;
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(write_error)?;
        dir.join(Path::new(&asset.name).file_name().ok_or(NO_UPDATE_FILE)?)
    };
    let result = download_to(asset, &sha256, &path, |progress| {
        let _ = app.emit("app-update-progress", progress);
        Ok(())
    });
    if let Err(message) = result {
        let _ = fs::remove_file(&path);
        return Err(message);
    }
    *state.downloaded.lock().unwrap() = Some(Downloaded {
        version: version.clone(),
        kind,
        path,
        sha256,
    });
    Ok(version)
}

#[tauri::command]
pub async fn install_app_update(app: AppHandle) -> Result<(), String> {
    blocking(move || install_update(&app)).await
}

fn install_update(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<UpdateState>();
    let _guard = BusyGuard::claim(&state.busy)?;
    ensure_idle(app, "Glasswing")?;
    let done = state.downloaded.lock().unwrap().clone();
    let done = done.ok_or(MISSING_DOWNLOAD)?;
    if file_digest(&done.path).ok().as_ref() != Some(&done.sha256) {
        *state.downloaded.lock().unwrap() = None;
        let _ = fs::remove_file(&done.path);
        return Err(MISSING_DOWNLOAD.to_string());
    }
    if let Some(window) = app.get_webview_window("main") {
        window_state::persist(&window);
    }
    run_install(&done)?;
    app.exit(0);
    Ok(())
}

#[tauri::command]
pub fn open_release_page(version: String) -> Result<(), String> {
    let url = if is_version(&version) {
        format!("{RELEASES_PAGE}/tag/v{version}")
    } else {
        format!("{RELEASES_PAGE}/latest")
    };
    open_in_browser(&url)
}

pub fn open_in_browser(url: &str) -> Result<(), String> {
    let (program, args): (&str, &[&str]) = if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else if cfg!(target_os = "macos") {
        ("open", &[])
    } else {
        ("xdg-open", &[])
    };
    let mut child = Command::new(program)
        .args(args)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("Couldn't open your browser: {error}"))?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn parse_rclone_check(output: &str) -> Option<RcloneUpdate> {
    let field = |label: &str| {
        output
            .lines()
            .find_map(|line| line.trim().strip_prefix(label))
            .and_then(|rest| rest.split_whitespace().next())
            .map(|value| value.trim_start_matches('v').to_string())
    };
    let current = field("yours:")?;
    let latest = field("latest:")?;
    Some(RcloneUpdate {
        available: is_newer(&latest, &current),
        current,
        latest,
    })
}

fn rclone_update_error(error: String) -> String {
    let lower = error.to_lowercase();
    let mentions = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if mentions(&["unknown command", "package manager", "installed via"]) {
        "This rclone came from a package manager, so update it there.".to_string()
    } else if mentions(&["access is denied", "permission denied", "not permitted"]) {
        "Glasswing can't write to the folder rclone is in. Run \"rclone selfupdate\" in a terminal with admin rights.".to_string()
    } else {
        crate::remotes::clean_error(&error, "Couldn't update rclone.")
    }
}

#[tauri::command]
pub async fn check_rclone_update() -> Result<RcloneUpdate, String> {
    let output = crate::run_rclone(
        &["selfupdate", "--check"],
        "Couldn't check for rclone updates.",
    )
    .await
    .map_err(rclone_update_error)?;
    parse_rclone_check(&output).ok_or_else(|| "Couldn't read the rclone update info.".to_string())
}

#[tauri::command]
pub async fn update_rclone(
    app: AppHandle,
    state: State<'_, UpdateState>,
) -> Result<String, String> {
    let _guard = BusyGuard::claim(&state.busy)?;
    ensure_idle(&app, "rclone")?;
    crate::run_rclone(&["selfupdate", "--stable"], "Couldn't update rclone.")
        .await
        .map_err(rclone_update_error)?;
    crate::get_rclone_version().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(names: &[&str]) -> Release {
        Release {
            tag_name: "v0.3.0".to_string(),
            published_at: None,
            assets: names
                .iter()
                .map(|name| Asset {
                    name: name.to_string(),
                    size: 1,
                    digest: Some(format!("sha256:{}", "a".repeat(64))),
                    browser_download_url: format!("{RELEASES_PAGE}/download/v0.3.0/{name}"),
                })
                .collect(),
        }
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("v0.2.1", "0.2"));
        assert!(!is_newer("0.2.0", "0.2"));
        assert!(!is_newer("0.1.5", "0.2.0"));
    }

    #[test]
    fn each_install_gets_its_own_file() {
        let expected = [
            (InstallKind::Deb, "Glasswing-0.3.0-Linux-amd64.deb"),
            (
                InstallKind::AppImage,
                "Glasswing-0.3.0-Linux-x86_64.AppImage",
            ),
            (InstallKind::Rpm, "Glasswing-0.3.0-Linux-x86_64.rpm"),
            (
                InstallKind::Portable,
                "Glasswing-0.3.0-Windows-Portable.exe",
            ),
            (InstallKind::Nsis, "Glasswing-0.3.0-Windows-Setup.exe"),
            (InstallKind::Msi, "Glasswing-0.3.0-Windows.msi"),
        ];
        let release = release(&expected.map(|(_, name)| name));
        for (kind, name) in expected {
            assert_eq!(release.verified_asset(kind).unwrap().0.name, name);
        }
        assert!(release.verified_asset(InstallKind::Dev).is_none());
    }

    #[test]
    fn unverifiable_files_are_refused() {
        let mut release = release(&["Glasswing-0.3.0-Windows-Setup.exe"]);
        assert_eq!(install_problem(InstallKind::Nsis, &release), None);
        assert!(install_problem(InstallKind::Msi, &release).is_some());
        release.assets[0].digest = None;
        assert!(install_problem(InstallKind::Nsis, &release).is_some());
        assert!(parse_digest(Some("sha256:abc")).is_none());
        assert!(!is_release_download(
            "https://github.com/other/app/releases/download/v1/x.exe",
            RELEASES_PAGE
        ));
    }

    #[test]
    fn failed_swap_puts_the_old_file_back() {
        let dir = std::env::temp_dir().join(format!("glasswing-swap-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (target, update, backup) = (dir.join("app"), dir.join("new"), dir.join("app.old"));
        fs::write(&target, "old").unwrap();
        assert!(swap_file(&target, &update, &backup).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "old");
        fs::write(&update, "new").unwrap();
        swap_file(&target, &update, &backup).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        assert_eq!(fs::read_to_string(&backup).unwrap(), "old");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_rclone_update_info() {
        let output = "yours:  1.75.2\nlatest: 1.76.1   (released 2026-12-09)\nbeta:   1.77.0\n";
        let update = parse_rclone_check(output).unwrap();
        assert_eq!((&*update.current, &*update.latest), ("1.75.2", "1.76.1"));
        assert!(update.available);
        assert_eq!(parse_rclone_check("nothing"), None);
    }
}
