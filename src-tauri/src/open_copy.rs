use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter, State};

use crate::browse::clean_path;
use crate::remotes::configured_remote;

const FOLDER: &str = "glasswing-opened";
const STAMP: &str = ".glasswing.json";
const MAX_AGE: Duration = Duration::from_secs(2 * 24 * 60 * 60);
const WATCH_FOR: Duration = Duration::from_secs(60 * 60);
const WATCH_EVERY: Duration = Duration::from_millis(1500);
const MAX_NAME: usize = 120;

const BLOCKED: [&str; 50] = [
    "exe",
    "msi",
    "msix",
    "appx",
    "bat",
    "cmd",
    "com",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "ws",
    "scr",
    "lnk",
    "reg",
    "hta",
    "cpl",
    "pif",
    "msc",
    "msp",
    "mst",
    "url",
    "inf",
    "scf",
    "chm",
    "xll",
    "diagcab",
    "settingcontent-ms",
    "library-ms",
    "search-ms",
    "application",
    "appref-ms",
    "jar",
    "py",
    "pyw",
    "app",
    "command",
    "pkg",
    "sh",
    "terminal",
    "workflow",
    "run",
    "appimage",
    "desktop",
    "deb",
    "rpm",
];

type FileMark = (u64, Option<SystemTime>);

struct Watched {
    remote: String,
    path: String,
    name: String,
    same_name: bool,
    until: Instant,
    mark: FileMark,
    pending: Option<FileMark>,
}

#[derive(Clone, Default)]
pub struct OpenState(Arc<Mutex<HashMap<PathBuf, Watched>>>);

#[derive(Serialize, Deserialize, PartialEq)]
struct Stamp {
    source: String,
    size: Option<u64>,
    modified: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenResult {
    status: &'static str,
    local_dir: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CopyChanged {
    remote: String,
    path: String,
    name: String,
    local_path: String,
    can_upload: bool,
}

pub struct Copy {
    pub dir: PathBuf,
    pub file: PathBuf,
    pub name: String,
}

fn root() -> PathBuf {
    std::env::temp_dir().join(FOLDER)
}

fn extension(name: &str) -> String {
    let name = name.trim_end_matches(['.', ' ']);
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => extension.to_lowercase(),
        _ => String::new(),
    }
}

fn is_blocked(name: &str) -> bool {
    BLOCKED.contains(&extension(name).as_str())
}

fn safe_name(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|character| {
            if character.is_control() || "<>:\"/\\|?*".contains(character) {
                '_'
            } else {
                character
            }
        })
        .collect();
    let mut name = replaced.trim_end_matches(['.', ' ']).to_string();
    let stem = name.split('.').next().unwrap_or("").trim().to_lowercase();
    let reserved = matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.ends_with(|last: char| last.is_ascii_digit()));
    if name.is_empty() || name == STAMP || reserved {
        name.insert(0, '_');
    }
    if name.chars().count() > MAX_NAME {
        let extension = extension(&name);
        let keep = MAX_NAME
            .saturating_sub(extension.chars().count() + 1)
            .max(1);
        let stem: String = name.chars().take(keep).collect();
        name = if extension.is_empty() {
            stem
        } else {
            format!("{stem}.{extension}")
        };
    }
    name
}

pub fn copy_of(remote: &str, path: &str) -> Copy {
    let source = format!("{remote}:{path}");
    let hash = Sha256::digest(source.as_bytes());
    let folder: String = hash[..8].iter().map(|byte| format!("{byte:02x}")).collect();
    let name = safe_name(path.rsplit('/').next().unwrap_or(path));
    let dir = root().join(folder);
    Copy {
        file: dir.join(&name),
        dir,
        name,
    }
}

fn read_stamp(dir: &Path) -> Option<Stamp> {
    let text = fs::read_to_string(dir.join(STAMP)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_stamp(dir: &Path, source: &str, size: Option<u64>, modified: &str) {
    let stamp = Stamp {
        source: source.to_string(),
        size,
        modified: modified.to_string(),
    };
    if let Ok(text) = serde_json::to_string(&stamp) {
        let _ = fs::write(dir.join(STAMP), text);
    }
}

fn mark_of(file: &Path) -> Option<FileMark> {
    let metadata = fs::metadata(file).ok().filter(fs::Metadata::is_file)?;
    Some((metadata.len(), metadata.modified().ok()))
}

#[cfg(windows)]
fn open_with_default_app(file: &Path) -> Result<(), String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            window: *mut c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }

    const SHOW_NORMAL: i32 = 1;
    const NO_ASSOCIATION: isize = 31;
    let file: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let code = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            null(),
            null(),
            SHOW_NORMAL,
        )
    };
    match code {
        NO_ASSOCIATION => Err("No app on this computer is set up to open this file.".to_string()),
        code if code > 32 => Ok(()),
        code => Err(format!("Windows couldn't open this file (error {code}).")),
    }
}

#[cfg(not(windows))]
fn open_with_default_app(file: &Path) -> Result<(), String> {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = std::process::Command::new(program)
        .arg(file)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| format!("Couldn't open this file: {error}"))?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

impl OpenState {
    fn watch(&self, app: AppHandle, file: PathBuf, watched: Watched) {
        let mut files = self.0.lock().unwrap();
        let idle = files.is_empty();
        files.insert(file, watched);
        drop(files);
        if idle {
            let state = self.clone();
            thread::spawn(move || loop {
                thread::sleep(WATCH_EVERY);
                let mut files = state.0.lock().unwrap();
                files.retain(|_, watched| Instant::now() < watched.until);
                if files.is_empty() {
                    return;
                }
                for (file, watched) in files.iter_mut() {
                    if watched.check(mark_of(file)) {
                        let changed = CopyChanged {
                            remote: watched.remote.clone(),
                            path: watched.path.clone(),
                            name: watched.name.clone(),
                            local_path: file.to_string_lossy().into_owned(),
                            can_upload: watched.same_name,
                        };
                        let _ = app.emit("opened-copy-changed", changed);
                    }
                }
            });
        }
    }
}

impl Watched {
    fn check(&mut self, mark: Option<FileMark>) -> bool {
        let Some(mark) = mark.filter(|mark| *mark != self.mark) else {
            self.pending = None;
            return false;
        };
        if self.pending != Some(mark) {
            self.pending = Some(mark);
            return false;
        }
        self.mark = mark;
        self.pending = None;
        true
    }
}

#[tauri::command]
pub async fn open_copy(
    app: AppHandle,
    state: State<'_, OpenState>,
    remote: String,
    path: String,
    size: Option<u64>,
    mod_time: String,
) -> Result<OpenResult, String> {
    let remote = configured_remote(&remote).await?;
    let path = clean_path(&path);
    let copy = copy_of(&remote, &path);
    let wanted = Stamp {
        source: format!("{remote}:{path}"),
        size,
        modified: mod_time,
    };
    let result = |status| OpenResult {
        status,
        local_dir: copy.dir.to_string_lossy().into_owned(),
    };
    let mark = mark_of(&copy.file);
    let (Some(mark), true) = (mark, read_stamp(&copy.dir).as_ref() == Some(&wanted)) else {
        return Ok(result("missing"));
    };
    if is_blocked(&copy.name) {
        return Ok(result("blocked"));
    }
    open_with_default_app(&copy.file)?;
    write_stamp(&copy.dir, &wanted.source, wanted.size, &wanted.modified);
    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
    state.watch(
        app,
        copy.file.clone(),
        Watched {
            remote,
            path: path.clone(),
            same_name: name == copy.name,
            name,
            until: Instant::now() + WATCH_FOR,
            mark,
            pending: None,
        },
    );
    Ok(result("opened"))
}

fn last_used(dir: &Path) -> Option<SystemTime> {
    let mut latest = fs::metadata(dir).ok()?.modified().ok()?;
    for entry in fs::read_dir(dir).ok()?.flatten() {
        if let Ok(modified) = entry.metadata().and_then(|metadata| metadata.modified()) {
            latest = latest.max(modified);
        }
    }
    Some(latest)
}

pub fn clean_up() {
    thread::spawn(|| {
        let Ok(entries) = fs::read_dir(root()) else {
            return;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            let ours = entry.file_type().is_ok_and(|kind| kind.is_dir())
                && read_stamp(&dir).is_some()
                && entry.file_name().to_string_lossy().len() == 16;
            let old = last_used(&dir)
                .and_then(|used| used.elapsed().ok())
                .is_some_and(|age| age > MAX_AGE);
            if ours && old {
                let _ = fs::remove_dir_all(&dir);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_never_opened() {
        for name in [
            "setup.exe",
            "Setup.EXE",
            "a.pdf.lnk",
            "x.ps1",
            "x.exe.",
            "x.exe ",
            "run.SH",
        ] {
            assert!(is_blocked(name), "{name}");
        }
        for name in ["a.pdf", "exe", ".exe", "notes.txt", "photo.exe.jpg"] {
            assert!(!is_blocked(name), "{name}");
        }
    }

    #[test]
    fn local_names_are_safe() {
        assert_eq!(safe_name("plain.docx"), "plain.docx");
        assert_eq!(safe_name("a:b?.txt"), "a_b_.txt");
        assert_eq!(safe_name("con.txt"), "_con.txt");
        assert_eq!(safe_name("LPT1"), "_LPT1");
        assert_eq!(safe_name("..."), "_");
        assert_eq!(safe_name("report.txt. "), "report.txt");
        assert_eq!(safe_name(STAMP), format!("_{STAMP}"));
        let long = safe_name(&format!("{}.docx", "é".repeat(400)));
        assert!(long.chars().count() <= MAX_NAME && long.ends_with(".docx"));
        assert!(is_blocked(&safe_name("evil.exe ")));
    }

    #[test]
    fn copies_stay_in_their_own_folder() {
        let first = copy_of("r", "a/report.txt");
        let second = copy_of("r", "b/report.txt");
        assert_ne!(first.dir, second.dir);
        assert_eq!(first.file.parent(), Some(first.dir.as_path()));
        assert_eq!(first.dir.parent(), Some(root().as_path()));
        let odd = copy_of("r", "..");
        assert_eq!(odd.file.parent(), Some(odd.dir.as_path()));
    }

    #[test]
    fn a_change_is_reported_once_it_settles() {
        let mut watched = Watched {
            remote: String::new(),
            path: String::new(),
            name: String::new(),
            same_name: true,
            until: Instant::now(),
            mark: (1, None),
            pending: None,
        };
        assert!(!watched.check(Some((1, None))));
        assert!(!watched.check(Some((2, None))));
        assert!(!watched.check(Some((3, None))));
        assert!(watched.check(Some((3, None))));
        assert!(!watched.check(Some((3, None))));
        assert!(!watched.check(None));
    }
}
