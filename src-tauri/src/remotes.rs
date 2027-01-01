use std::process::{Command, Stdio};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tauri::AppHandle;

use crate::rclone_command;

static PROVIDERS: Mutex<Option<Value>> = Mutex::new(None);

pub(crate) struct RcloneOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

pub(crate) async fn run(args: Vec<String>) -> Result<RcloneOutput, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let output = rclone_command()
            .args(&args)
            .output()
            .map_err(crate::spawn_error)?;
        Ok(RcloneOutput {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

pub(crate) fn args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| part.to_string()).collect()
}

pub(crate) fn clean_error(stderr: &str, fallback: &str) -> String {
    stderr
        .lines()
        .rev()
        .map(|line| {
            let line = line.trim();
            match line.split_once(" : ") {
                Some((prefix, rest)) if prefix.starts_with(|c: char| c.is_ascii_digit()) => {
                    rest.trim()
                }
                _ => line,
            }
        })
        .find(|line| !line.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| fallback.to_string())
}

pub(crate) fn is_valid_remote_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[derive(Serialize)]
pub struct RemoteEntry {
    pub name: String,
    #[serde(rename = "type")]
    kind: String,
}

pub(crate) async fn read_config() -> Result<Map<String, Value>, String> {
    let result = run(args(&["config", "dump"])).await?;
    if !result.success {
        return Err(clean_error(
            &result.stderr,
            "Couldn't read the rclone config.",
        ));
    }
    match result.stdout.trim() {
        "" => Ok(Map::new()),
        text => serde_json::from_str(text).map_err(|error| error.to_string()),
    }
}

pub(crate) async fn read_remote_entries() -> Result<Vec<RemoteEntry>, String> {
    let mut entries: Vec<RemoteEntry> = read_config()
        .await?
        .into_iter()
        .map(|(name, settings)| {
            let kind = settings
                .get("type")
                .and_then(Value::as_str)
                .filter(|kind| !kind.is_empty())
                .unwrap_or("unknown")
                .to_string();
            RemoteEntry { name, kind }
        })
        .collect();
    entries.sort_by_key(|entry| entry.name.to_lowercase());
    Ok(entries)
}

pub(crate) async fn configured_remote(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Remote name is required.".to_string());
    }
    let entries = read_remote_entries().await?;
    entries
        .into_iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.name)
        .ok_or_else(|| format!("Remote \"{name}\" was not found in your rclone config."))
}

async fn providers() -> Result<Value, String> {
    if let Some(cached) = PROVIDERS.lock().unwrap().clone() {
        return Ok(cached);
    }
    let result = run(args(&["config", "providers"])).await?;
    if !result.success {
        return Err(clean_error(
            &result.stderr,
            "Couldn't load the rclone providers.",
        ));
    }
    let parsed: Value = serde_json::from_str(&result.stdout).map_err(|error| error.to_string())?;
    *PROVIDERS.lock().unwrap() = Some(parsed.clone());
    Ok(parsed)
}

async fn known_provider(name: &str) -> Result<Value, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Pick a provider.".to_string());
    }
    providers()
        .await?
        .as_array()
        .and_then(|list| {
            list.iter()
                .find(|provider| provider.get("Name").and_then(Value::as_str) == Some(name))
                .cloned()
        })
        .ok_or_else(|| format!("Unknown provider type \"{name}\"."))
}

fn provider_has_option(provider: &Value, key: &str) -> bool {
    provider
        .get("Options")
        .and_then(Value::as_array)
        .is_some_and(|options| {
            options
                .iter()
                .any(|option| option.get("Name").and_then(Value::as_str) == Some(key))
        })
}

fn option_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) if text.is_empty() => None,
        Value::String(text) => Some(text.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        other => Some(other.to_string()),
    }
}

#[tauri::command]
pub async fn get_config_path() -> Result<String, String> {
    let result = run(args(&["config", "file"])).await?;
    if !result.success {
        return Err(clean_error(
            &result.stderr,
            "Couldn't find the rclone config file.",
        ));
    }
    Ok(result
        .stdout
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_string())
}

#[tauri::command]
pub async fn list_remote_entries() -> Result<Vec<RemoteEntry>, String> {
    read_remote_entries().await
}

#[tauri::command]
pub async fn get_config_providers() -> Result<Value, String> {
    providers().await
}

#[tauri::command]
pub async fn get_remote_redacted(name: String) -> Result<String, String> {
    let remote = configured_remote(&name).await?;
    let result = run(vec![
        "config".into(),
        "redacted".into(),
        "--".into(),
        remote.clone(),
    ])
    .await?;
    if !result.success {
        return Err(clean_error(
            &result.stderr,
            &format!("Couldn't load \"{remote}\"."),
        ));
    }
    Ok(result.stdout.trim().to_string())
}

#[tauri::command]
pub async fn delete_remote(app: AppHandle, name: String) -> Result<Vec<RemoteEntry>, String> {
    let remote = configured_remote(&name).await?;
    if let Some(used) = crate::workers::use_of(&app, &remote) {
        return Err(format!(
            "{remote} is still {used}. Stop that first, then delete it."
        ));
    }
    let result = run(vec![
        "config".into(),
        "delete".into(),
        "--".into(),
        remote.clone(),
    ])
    .await?;
    if !result.success {
        return Err(clean_error(
            &result.stderr,
            &format!("Couldn't delete \"{remote}\"."),
        ));
    }
    read_remote_entries().await
}

#[derive(Deserialize)]
pub struct CreateRemoteRequest {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    options: Map<String, Value>,
}

#[tauri::command]
pub async fn create_remote(request: CreateRemoteRequest) -> Result<Vec<RemoteEntry>, String> {
    let name = request.name.trim().to_string();
    if !is_valid_remote_name(&name) {
        return Err(
            "Remote names start with a letter or number and only use letters, numbers, _ or -."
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

    let provider = known_provider(&request.kind).await?;
    let provider_name = provider
        .get("Name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut command = vec![
        "config".to_string(),
        "create".to_string(),
        name.clone(),
        provider_name.to_string(),
    ];
    for (key, value) in &request.options {
        let Some(text) = option_text(value) else {
            continue;
        };
        if !provider_has_option(&provider, key) {
            return Err(format!(
                "\"{key}\" isn't a setting for {provider_name} remotes."
            ));
        }
        command.push(format!("{key}={text}"));
    }
    command.push("--obscure".to_string());
    command.push("--non-interactive".to_string());

    let result = run(command).await?;
    if !result.success {
        let detail = if result.stderr.trim().is_empty() {
            &result.stdout
        } else {
            &result.stderr
        };
        return Err(clean_error(detail, &format!("Couldn't create \"{name}\".")));
    }
    read_remote_entries().await
}

#[tauri::command]
pub async fn authorize_provider(provider: String) -> Result<String, String> {
    let provider = known_provider(&provider).await?;
    let name = provider
        .get("Name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let result = run(vec!["authorize".into(), "--".into(), name.to_string()]).await?;
    if !result.success {
        return Err(clean_error(
            &result.stderr,
            "Authorization failed or was cancelled.",
        ));
    }
    let stdout = result.stdout.trim();
    let token = stdout
        .split_once("--->")
        .map(|(_, rest)| rest.split("<---").next().unwrap_or(rest))
        .unwrap_or(stdout)
        .trim();
    if token.is_empty() {
        return Err("rclone didn't return a token.".to_string());
    }
    Ok(token.to_string())
}

#[tauri::command]
pub async fn reconnect_remote(name: String) -> Result<(), String> {
    let remote = configured_remote(&name).await?;
    let result = run(vec![
        "config".into(),
        "reconnect".into(),
        "--auto-confirm".into(),
        "--".into(),
        format!("{remote}:"),
    ])
    .await?;
    if !result.success {
        return Err(clean_error(
            &result.stderr,
            &format!("Couldn't reconnect \"{remote}\"."),
        ));
    }
    Ok(())
}

#[tauri::command]
pub fn open_rclone_config() -> Result<(), String> {
    let mut command = terminal_command()?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|error| format!("Couldn't open a terminal: {error}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(windows)]
fn terminal_command() -> Result<Command, String> {
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new("cmd.exe");
    command
        .args([
            "/c",
            "start",
            "rclone config",
            "cmd",
            "/k",
            "rclone",
            "config",
        ])
        .creation_flags(CREATE_NO_WINDOW);
    let program = PathBuf::from(crate::rclone::program());
    if let Some(dir) = program.parent().filter(|dir| dir.is_absolute()) {
        let mut path = dir.as_os_str().to_os_string();
        path.push(";");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        command.env("PATH", path);
    }
    Ok(command)
}

#[cfg(target_os = "macos")]
fn terminal_command() -> Result<Command, String> {
    let program = crate::rclone::program();
    let script = format!(
        "tell application \"Terminal\" to do script \"'{}' config\"",
        program.to_string_lossy()
    );
    let mut command = Command::new("osascript");
    command.args([
        "-e",
        &script,
        "-e",
        "tell application \"Terminal\" to activate",
    ]);
    Ok(command)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn terminal_command() -> Result<Command, String> {
    const TERMINALS: [(&str, &[&str]); 7] = [
        ("x-terminal-emulator", &["-e"]),
        ("gnome-terminal", &["--"]),
        ("konsole", &["-e"]),
        ("xfce4-terminal", &["-x"]),
        ("kitty", &[]),
        ("alacritty", &["-e"]),
        ("xterm", &["-e"]),
    ];
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = TERMINALS
        .iter()
        .find(|(name, _)| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()));
    let Some((terminal, prefix)) = found else {
        return Err(
            "Couldn't find a terminal app. Run \"rclone config\" in a terminal instead."
                .to_string(),
        );
    };
    let mut command = Command::new(terminal);
    command
        .args(*prefix)
        .args([
            "sh",
            "-c",
            "\"$0\" config; printf '\\nPress Enter to close.'; read _",
        ])
        .arg(crate::rclone::program());
    Ok(command)
}
