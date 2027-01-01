use std::path::Path;

pub const REMOVE_ARG: &str = "--remove-from-path=";

pub fn remove_requested() -> bool {
    let Some(folder) = std::env::args().find_map(|arg| {
        arg.strip_prefix(REMOVE_ARG)
            .filter(|folder| !folder.is_empty())
            .map(str::to_string)
    }) else {
        return false;
    };
    if let Err(error) = system::remove(Path::new(&folder)) {
        eprintln!("couldn't remove {folder} from PATH: {error}");
    }
    true
}

pub fn add(program: &Path) -> Result<(), String> {
    system::add(program).map_err(|error| error.to_string())
}

#[cfg(windows)]
mod system {
    use std::ffi::OsString;
    use std::io::{self, ErrorKind};
    use std::path::Path;
    use std::ptr;

    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
    };
    use winreg::enums::{HKEY_CURRENT_USER, REG_EXPAND_SZ, REG_SZ};
    use winreg::types::{FromRegValue, ToRegValue};
    use winreg::{RegKey, RegValue};

    fn is_folder(entry: &str, folder: &str) -> bool {
        let tidy = |text: &str| {
            text.trim()
                .trim_matches('"')
                .trim_end_matches('\\')
                .to_lowercase()
        };
        tidy(entry) == tidy(folder)
    }

    pub fn with_folder(path: &str, folder: &str) -> Option<String> {
        if path.split(';').any(|entry| is_folder(entry, folder)) {
            return None;
        }
        let path = path.trim_end_matches(';');
        if path.is_empty() {
            Some(folder.to_string())
        } else {
            Some(format!("{path};{folder}"))
        }
    }

    pub fn without_folder(path: &str, folder: &str) -> Option<String> {
        let entries: Vec<&str> = path.split(';').collect();
        let kept: Vec<&str> = entries
            .iter()
            .copied()
            .filter(|entry| !is_folder(entry, folder))
            .collect();
        (kept.len() < entries.len()).then(|| kept.join(";"))
    }

    pub fn change(
        environment: &RegKey,
        edit: impl FnOnce(&str) -> Option<String>,
    ) -> io::Result<bool> {
        let unreadable = || io::Error::new(ErrorKind::InvalidData, "your PATH can't be read");
        let (path, vtype) = match environment.get_raw_value("Path") {
            Ok(value) if matches!(value.vtype, REG_SZ | REG_EXPAND_SZ) => {
                let path = OsString::from_reg_value(&value)?
                    .into_string()
                    .map_err(|_| unreadable())?;
                (path, value.vtype)
            }
            Ok(_) => return Err(unreadable()),
            Err(error) if error.kind() == ErrorKind::NotFound => (String::new(), REG_EXPAND_SZ),
            Err(error) => return Err(error),
        };
        let Some(changed) = edit(&path) else {
            return Ok(false);
        };
        let bytes = changed.to_reg_value().bytes;
        environment.set_raw_value("Path", &RegValue { bytes, vtype })?;
        Ok(true)
    }

    fn tell_other_programs() {
        let name: Vec<u16> = "Environment\0".encode_utf16().collect();
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                name.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                1000,
                ptr::null_mut(),
            );
        }
    }

    fn change_for_user(edit: impl FnOnce(&str) -> Option<String>) -> io::Result<()> {
        let (environment, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey("Environment")?;
        if change(&environment, edit)? {
            tell_other_programs();
        }
        Ok(())
    }

    pub fn add(program: &Path) -> io::Result<()> {
        let folder = program
            .parent()
            .and_then(Path::to_str)
            .ok_or_else(|| io::Error::other("the rclone folder has an unusual name"))?;
        change_for_user(|path| with_folder(path, folder))
    }

    pub fn remove(folder: &Path) -> io::Result<()> {
        change_for_user(|path| without_folder(path, &folder.to_string_lossy()))
    }
}

#[cfg(unix)]
mod system {
    use std::fs;
    use std::io;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    pub fn link(program: &Path, dir: &Path) -> io::Result<()> {
        let link = dir.join("rclone");
        if fs::read_link(&link).is_ok_and(|target| target == program) {
            return Ok(());
        }
        fs::create_dir_all(dir)?;
        if link.is_symlink() && !link.exists() {
            fs::remove_file(&link)?;
        }
        symlink(program, &link)
    }

    fn bin() -> io::Result<PathBuf> {
        std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join(".local/bin"))
            .ok_or_else(|| io::Error::other("couldn't find your home folder"))
    }

    pub fn add(program: &Path) -> io::Result<()> {
        link(program, &bin()?)
    }

    pub fn remove(folder: &Path) -> io::Result<()> {
        let link = bin()?.join("rclone");
        if fs::read_link(&link).is_ok_and(|target| target.starts_with(folder)) {
            fs::remove_file(link)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_folder_is_added_to_the_path_once() {
        let folder = "C:\\Users\\Zoë\\rclone";
        let add = |path| system::with_folder(path, folder);
        assert_eq!(add(""), Some(folder.to_string()));
        assert_eq!(add("C:\\a;%B%\\c;"), Some(format!("C:\\a;%B%\\c;{folder}")));
        assert_eq!(add("C:\\a;c:\\users\\zoË\\RCLONE\\;C:\\b"), None);
        assert_eq!(add("\"C:\\Users\\Zoë\\rclone\""), None);
    }

    #[cfg(windows)]
    #[test]
    fn only_our_folder_is_taken_off_the_path() {
        let remove = |path| system::without_folder(path, "C:\\x\\rclone");
        assert_eq!(
            remove("C:\\a;;C:\\x\\rclone;%B%\\c;"),
            Some("C:\\a;;%B%\\c;".to_string())
        );
        assert_eq!(remove("C:\\x\\rclone"), Some(String::new()));
        assert_eq!(remove("C:\\x\\rclone-old;C:\\x"), None);
    }

    #[cfg(windows)]
    #[test]
    fn the_rest_of_the_path_is_left_alone() {
        use winreg::enums::{HKEY_CURRENT_USER, REG_EXPAND_SZ, REG_SZ};
        use winreg::types::ToRegValue;
        use winreg::{RegKey, RegValue};

        let user = RegKey::predef(HKEY_CURRENT_USER);
        let name = format!("Software\\GlasswingPathTest-{}", std::process::id());
        let (key, _) = user.create_subkey(&name).unwrap();
        let folder = "C:\\x\\rclone";
        let read = || {
            let value = key.get_raw_value("Path").unwrap();
            (key.get_value::<String, _>("Path").unwrap(), value.vtype)
        };
        let add = || system::change(&key, |path| system::with_folder(path, folder));

        let created = (add().unwrap(), read());
        let again = add().unwrap();
        let long = format!("%USERPROFILE%\\bin;{}", "C:\\some folder\\é;".repeat(400));
        let mut kept = Vec::new();
        for vtype in [REG_SZ, REG_EXPAND_SZ] {
            let value = RegValue {
                bytes: long.to_reg_value().bytes,
                vtype: vtype.clone(),
            };
            key.set_raw_value("Path", &value).unwrap();
            add().unwrap();
            let added = read();
            system::change(&key, |path| system::without_folder(path, folder)).unwrap();
            kept.push((vtype, added, read()));
        }
        key.set_value("Path", &7u32).unwrap();
        let odd = (add().is_err(), key.get_value::<u32, _>("Path").unwrap());
        user.delete_subkey_all(&name).unwrap();

        assert_eq!(created, (true, (folder.to_string(), REG_EXPAND_SZ)));
        assert!(!again);
        let trimmed = long.trim_end_matches(';').to_string();
        for (vtype, added, removed) in kept {
            assert_eq!(added, (format!("{trimmed};{folder}"), vtype.clone()));
            assert_eq!(removed, (trimmed.clone(), vtype));
        }
        assert_eq!(odd, (true, 7));
    }

    #[cfg(unix)]
    #[test]
    fn only_a_dead_link_is_replaced() {
        use std::fs;

        let dir = std::env::temp_dir().join(format!("glasswing-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (program, bin) = (dir.join("program"), dir.join("bin"));
        let link = bin.join("rclone");
        fs::write(&program, "ours").unwrap();
        system::link(&program, &bin).unwrap();
        system::link(&program, &bin).unwrap();
        assert_eq!(fs::read_link(&link).unwrap(), program);
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(dir.join("gone"), &link).unwrap();
        system::link(&program, &bin).unwrap();
        assert_eq!(fs::read_to_string(&link).unwrap(), "ours");
        fs::remove_file(&link).unwrap();
        fs::write(&link, "theirs").unwrap();
        assert!(system::link(&program, &bin).is_err());
        assert_eq!(fs::read_to_string(&link).unwrap(), "theirs");
        fs::remove_dir_all(&dir).unwrap();
    }
}
