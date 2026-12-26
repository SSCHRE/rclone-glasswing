use std::io::Write;
use std::path::Path;
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::browse::{clean_path, friendly_error};
use crate::remotes::{
    args, clean_error, configured_remote, is_valid_remote_name, read_remote_entries, run,
    RemoteEntry,
};
use crate::{rclone_command, spawn_error};

const MIN_PASSWORD: usize = 8;

#[derive(Deserialize)]
pub struct VaultTarget {
    #[serde(default)]
    remote: Option<String>,
    #[serde(default)]
    folder: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultInspection {
    state: &'static str,
    count: usize,
    looks_like_vault: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultRequest {
    target: VaultTarget,
    name: String,
    password: String,
    #[serde(default)]
    password2: String,
    hide_names: bool,
}

async fn resolve(target: &VaultTarget) -> Result<String, String> {
    let Some(remote) = &target.remote else {
        let folder = target.folder.trim();
        if !Path::new(folder).is_absolute() {
            return Err("Pick a folder on this computer for the vault.".to_string());
        }
        return Ok(folder.to_string());
    };
    let remote = configured_remote(remote).await?;
    let folder = clean_path(&target.folder);
    if folder.split('/').any(|part| part == "..") {
        return Err("The folder can't contain \"..\".".to_string());
    }
    Ok(format!("{remote}:{folder}"))
}

fn is_encrypted_name(name: &str) -> bool {
    let bytes = name.len() * 5 / 8;
    bytes > 0
        && bytes % 16 == 0
        && (bytes * 8).div_ceil(5) == name.len()
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'v'))
}

fn describe_error(stderr: &str, fallback: &str) -> String {
    let message = friendly_error(&clean_error(stderr, ""));
    if message.is_empty() {
        fallback.to_string()
    } else {
        message
    }
}

async fn list_names(target: &str) -> Result<Option<Vec<String>>, String> {
    let result = run(args(&[
        "lsjson",
        "--max-depth",
        "1",
        "--no-mimetype",
        "--no-modtime",
        "--",
        target,
    ]))
    .await?;
    if !result.success {
        if result.stderr.contains("directory not found") {
            return Ok(None);
        }
        return Err(describe_error(
            &result.stderr,
            &format!("Couldn't look inside {target}."),
        ));
    }
    let entries: Vec<Value> = match result.stdout.trim() {
        "" => Vec::new(),
        text => serde_json::from_str(text).map_err(|error| error.to_string())?,
    };
    Ok(Some(
        entries
            .iter()
            .filter_map(|entry| entry.get("Name").and_then(Value::as_str))
            .map(str::to_string)
            .collect(),
    ))
}

fn inspection(names: Option<&[String]>) -> VaultInspection {
    let count = names.map_or(0, <[String]>::len);
    VaultInspection {
        state: match names {
            None => "missing",
            Some([]) => "empty",
            Some(_) => "files",
        },
        count,
        looks_like_vault: count > 0
            && names.is_some_and(|names| names.iter().all(|name| is_encrypted_name(name))),
    }
}

fn unlocks(encrypted: usize, visible: &[String]) -> bool {
    let readable = visible
        .iter()
        .filter(|name| !is_encrypted_name(name))
        .count();
    readable * 2 > encrypted
}

async fn obscure(secret: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut child = rclone_command()
            .args(["obscure", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(spawn_error)?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(secret.as_bytes());
        }
        let output = child
            .wait_with_output()
            .map_err(|error| error.to_string())?;
        let obscured = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !output.status.success() || obscured.is_empty() {
            return Err("Couldn't prepare the password for rclone.".to_string());
        }
        Ok(obscured)
    })
    .await
    .map_err(|error| error.to_string())?
}

async fn check_vault(name: &str, before: &VaultInspection) -> Result<(), String> {
    let root = format!("{name}:");
    if before.state != "files" {
        let made = run(args(&["mkdir", "--", &root])).await?;
        if !made.success {
            return Err(describe_error(
                &made.stderr,
                "Couldn't create the vault folder.",
            ));
        }
        return Ok(());
    }
    let visible = list_names(&root).await?.unwrap_or_default();
    if before.looks_like_vault && !unlocks(before.count, &visible) {
        return Err("Those passwords don't unlock this vault. Both passwords and the file name setting have to match what you used before.".to_string());
    }
    Ok(())
}

#[tauri::command]
pub async fn inspect_vault_target(target: VaultTarget) -> Result<VaultInspection, String> {
    let target = resolve(&target).await?;
    Ok(inspection(list_names(&target).await?.as_deref()))
}

#[tauri::command]
pub async fn create_vault(request: VaultRequest) -> Result<Vec<RemoteEntry>, String> {
    let name = request.name.trim().to_string();
    if !is_valid_remote_name(&name) {
        return Err(
            "Vault names start with a letter or number and only use letters, numbers, _ or -."
                .to_string(),
        );
    }
    if read_remote_entries()
        .await?
        .iter()
        .any(|entry| entry.name == name)
    {
        return Err(format!("There's already a remote called \"{name}\"."));
    }
    if request.password.is_empty() {
        return Err("Enter a password.".to_string());
    }

    let target = resolve(&request.target).await?;
    let before = inspection(list_names(&target).await?.as_deref());
    if !before.looks_like_vault && request.password.chars().count() < MIN_PASSWORD {
        return Err(format!(
            "The password needs at least {MIN_PASSWORD} characters."
        ));
    }

    let (encryption, hide_folders) = if request.hide_names {
        ("standard", true)
    } else {
        ("off", false)
    };
    let mut command = args(&["config", "create", &name, "crypt"]);
    command.push(format!("remote={target}"));
    command.push(format!("filename_encryption={encryption}"));
    command.push(format!("directory_name_encryption={hide_folders}"));
    command.push(format!("password={}", obscure(request.password).await?));
    if !request.password2.is_empty() {
        command.push(format!("password2={}", obscure(request.password2).await?));
    }
    command.push("--no-obscure".to_string());
    command.push("--non-interactive".to_string());

    let created = run(command).await?;
    if !created.success {
        return Err(describe_error(
            &created.stderr,
            "Couldn't create the vault.",
        ));
    }
    if let Err(message) = check_vault(&name, &before).await {
        let undone = run(args(&["config", "delete", "--", &name])).await;
        return Err(if undone.is_ok_and(|result| result.success) {
            message
        } else {
            format!(
                "{message} \"{name}\" is still in your remotes, delete it before you try again."
            )
        });
    }
    read_remote_entries().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn only_real_encrypted_names_count() {
        assert!(is_encrypted_name("p0e52nreeaj0a5ea7s64m4j72s"));
        assert!(is_encrypted_name(&"a".repeat(52)));
        assert!(is_encrypted_name(&"a".repeat(77)));
        for name in [
            "",
            "notes.txt",
            "Photos",
            "d41d8cd98f00b204e9800998ecf8427e",
        ] {
            assert!(!is_encrypted_name(name), "{name}");
        }
        assert!(!is_encrypted_name(&"a".repeat(40)));
        assert!(!is_encrypted_name(&"a".repeat(64)));
        assert!(!is_encrypted_name(&"z".repeat(26)));
    }

    #[test]
    fn folders_are_recognised() {
        let vault = names(&["p0e52nreeaj0a5ea7s64m4j72s"]);
        let mixed = names(&["p0e52nreeaj0a5ea7s64m4j72s", "notes.txt"]);
        assert_eq!(inspection(None).state, "missing");
        assert_eq!(inspection(Some(&[])).state, "empty");
        assert!(!inspection(Some(&[])).looks_like_vault);
        assert!(inspection(Some(&vault)).looks_like_vault);
        assert!(!inspection(Some(&mixed)).looks_like_vault);
    }

    #[test]
    fn wrong_passwords_dont_unlock() {
        assert!(unlocks(2, &names(&["notes.txt", "Photos"])));
        assert!(!unlocks(2, &[]));
        assert!(!unlocks(3, &names(&["\u{1}x"])));
        assert!(!unlocks(1, &names(&["p0e52nreeaj0a5ea7s64m4j72s"])));
    }
}
