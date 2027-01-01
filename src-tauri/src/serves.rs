use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::browse::clean_path;
use crate::remotes::configured_remote;
use crate::scans::blocking;
use crate::updates::open_in_browser;
use crate::workers::{cache_mode, probe, Pool, Worker};
use crate::{now_millis, rclone_command, schedules, settings};

const CHANGED: &str = "shares-changed";
const CONNECT_TIMEOUT: Duration = Duration::from_millis(300);
const MAX_LOGIN: usize = 256;
const ANY_ROUTE: (Ipv4Addr, u16) = (Ipv4Addr::new(192, 0, 2, 1), 9);

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Protocol {
    id: &'static str,
    label: &'static str,
    #[serde(skip)]
    scheme: &'static str,
    port: u16,
    in_browser: bool,
    needs_login: bool,
}

const PROTOCOLS: [Protocol; 4] = [
    Protocol {
        id: "webdav",
        label: "WebDAV",
        scheme: "http",
        port: 8080,
        in_browser: true,
        needs_login: false,
    },
    Protocol {
        id: "http",
        label: "HTTP",
        scheme: "http",
        port: 8080,
        in_browser: true,
        needs_login: false,
    },
    Protocol {
        id: "ftp",
        label: "FTP",
        scheme: "ftp",
        port: 2121,
        in_browser: false,
        needs_login: false,
    },
    Protocol {
        id: "sftp",
        label: "SFTP",
        scheme: "sftp",
        port: 2022,
        in_browser: false,
        needs_login: true,
    },
];

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Share {
    pub remote: String,
    folder: String,
    label: &'static str,
    port: u16,
    network: bool,
    url: String,
    #[serde(skip)]
    local_url: String,
    in_browser: bool,
    user: String,
    read_only: bool,
    started_at: u64,
}

#[derive(Serialize)]
pub struct Shares {
    protocols: &'static [Protocol],
    shares: Vec<Share>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareRequest {
    remote: String,
    #[serde(default)]
    folder: String,
    protocol: String,
    port: u16,
    #[serde(default)]
    network: bool,
    #[serde(default)]
    user: String,
    #[serde(default)]
    password: String,
    read_only: bool,
    cache_mode: String,
}

#[derive(Serialize)]
pub struct Stopped {
    pending: u64,
    shares: Shares,
}

#[derive(Clone, Serialize)]
struct Lost {
    remote: String,
    label: &'static str,
    port: u16,
    message: String,
}

fn find_protocol(id: &str) -> Result<&'static Protocol, String> {
    PROTOCOLS
        .iter()
        .find(|protocol| protocol.id == id)
        .ok_or_else(|| format!("Unknown share type \"{id}\"."))
}

fn check_login(protocol: &Protocol, [user, password]: [&str; 2]) -> Result<(), String> {
    if [user, password]
        .iter()
        .any(|text| text.len() > MAX_LOGIN || text.chars().any(char::is_control))
    {
        return Err("That username or password can't be used.".to_string());
    }
    match (user.is_empty(), password.is_empty()) {
        (true, true) if protocol.needs_login => {
            Err(format!("{} needs a username and password.", protocol.label))
        }
        (true, false) => Err("Add a username to go with the password.".to_string()),
        (false, true) => Err("Add a password to go with the username.".to_string()),
        _ => Ok(()),
    }
}

fn address_for(network: bool) -> Ipv4Addr {
    if network {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    }
}

fn is_listening(port: u16) -> bool {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).is_ok()
}

fn check_port(network: bool, port: u16) -> Result<(), String> {
    if port == 0 {
        return Err("The port has to be a number between 1 and 65535.".to_string());
    }
    if is_listening(port) {
        return Err(format!("Port {port} is already in use. Pick another one."));
    }
    match TcpListener::bind((address_for(network), port)) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => Err(format!(
            "This computer doesn't allow port {port}. Pick another one."
        )),
        Err(_) => Err(format!("Port {port} is already in use. Pick another one.")),
    }
}

fn network_address() -> Option<String> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect(ANY_ROUTE).ok()?;
    Some(socket.local_addr().ok()?.ip().to_string())
}

fn link(protocol: &Protocol, host: &str, port: u16) -> String {
    let end = if protocol.scheme == "http" { "/" } else { "" };
    format!("{}://{host}:{port}{end}", protocol.scheme)
}

fn share_command(
    request: &ShareRequest,
    protocol: &Protocol,
    cache_mode: &str,
    cache_dir: &Path,
    user: &str,
) -> Command {
    let mut command = rclone_command();
    command
        .args(["serve", protocol.id])
        .arg(format!(
            "--addr={}:{}",
            address_for(request.network),
            request.port
        ))
        .arg(format!("--vfs-cache-mode={cache_mode}"))
        .arg("--cache-dir")
        .arg(cache_dir);
    if request.read_only {
        command.arg("--read-only");
    }
    if user.is_empty() {
        command.env_remove("RCLONE_USER").env_remove("RCLONE_PASS");
    } else {
        command
            .env("RCLONE_USER", user)
            .env("RCLONE_PASS", &request.password);
    }
    command
}

fn status(app: &AppHandle) -> Shares {
    Shares {
        protocols: &PROTOCOLS,
        shares: app.state::<Pool<Share>>().list(),
    }
}

fn changed(app: &AppHandle, lost: Option<Lost>) {
    let _ = app.emit(CHANGED, lost);
    schedules::refresh_tray(app);
}

fn ended(app: &AppHandle, share: &Share, worker: &Worker) {
    app.state::<Pool<Share>>().remove(worker);
    let lost = worker.is_lost().then(|| {
        let lost = Lost {
            remote: share.remote.clone(),
            label: share.label,
            port: share.port,
            message: worker.problem(),
        };
        schedules::notify_in_background(
            app,
            &format!("Stopped sharing {}", lost.remote),
            &lost.message,
        );
        lost
    });
    if worker.was_ready() {
        changed(app, lost);
    }
}

fn start(app: &AppHandle, remote: String, request: &ShareRequest) -> Result<Shares, String> {
    let protocol = find_protocol(&request.protocol)?;
    let cache_mode = cache_mode(&request.cache_mode)?;
    let folder = clean_path(&request.folder);
    if folder.split('/').any(|part| part == "..") {
        return Err("The folder can't contain \"..\".".to_string());
    }
    let user = request.user.trim();
    check_login(protocol, [user, &request.password])?;
    let port = request.port;
    check_port(request.network, port)?;
    let target = format!("{remote}:{folder}");
    probe(&target)?;

    let cache_dir = app
        .path()
        .app_cache_dir()
        .map_err(|error| error.to_string())?
        .join("shares")
        .join(port.to_string());
    let mut command = share_command(request, protocol, cache_mode, &cache_dir, user);
    command
        .args(settings::bwlimit_args(app))
        .args(["--", &target]);

    let local = Ipv4Addr::LOCALHOST.to_string();
    let host = request
        .network
        .then(network_address)
        .flatten()
        .unwrap_or_else(|| local.clone());
    let share = Share {
        remote,
        folder,
        label: protocol.label,
        port,
        network: request.network,
        url: link(protocol, &host, port),
        local_url: link(protocol, &local, port),
        in_browser: protocol.in_browser,
        user: user.to_string(),
        read_only: request.read_only,
        started_at: now_millis(),
    };
    let handle = app.clone();
    let watched = share.clone();
    let running = app.state::<Pool<Share>>().start(
        share,
        command,
        |other| {
            (other.port == port).then(|| format!("Port {port} is already used by another share."))
        },
        move |worker| ended(&handle, &watched, worker),
    )?;
    running.worker.wait_until(|| is_listening(port))?;
    changed(app, None);
    Ok(status(app))
}

#[tauri::command]
pub fn get_shares(app: AppHandle) -> Shares {
    status(&app)
}

#[tauri::command]
pub async fn start_share(app: AppHandle, request: ShareRequest) -> Result<Shares, String> {
    let remote = configured_remote(&request.remote).await?;
    blocking(move || start(&app, remote, &request)).await
}

#[tauri::command]
pub async fn stop_share(app: AppHandle, port: u16, force: bool) -> Result<Stopped, String> {
    blocking(move || {
        let share = app.state::<Pool<Share>>().find(|item| item.port == port);
        let mut pending = 0;
        if let Some(share) = share {
            if !force {
                pending = share.worker.pending_uploads();
            }
            if pending == 0 {
                share.worker.stop();
            }
        }
        Ok(Stopped {
            pending,
            shares: status(&app),
        })
    })
    .await
}

#[tauri::command]
pub fn open_share(app: AppHandle, port: u16) -> Result<(), String> {
    let share = app
        .state::<Pool<Share>>()
        .find(|item| item.port == port && item.in_browser)
        .ok_or("This share isn't running anymore.")?;
    open_in_browser(&share.info.local_url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logins_are_complete_and_clean() {
        let webdav = find_protocol("webdav").unwrap();
        let sftp = find_protocol("sftp").unwrap();
        assert!(check_login(webdav, ["", ""]).is_ok());
        assert!(check_login(sftp, ["", ""]).is_err());
        for protocol in [webdav, sftp] {
            assert!(check_login(protocol, ["me", "p w\"x"]).is_ok());
            assert!(check_login(protocol, ["me", ""]).is_err());
            assert!(check_login(protocol, ["", "secret"]).is_err());
            assert!(check_login(protocol, ["me", "a\nb"]).is_err());
            assert!(check_login(protocol, ["me", &"x".repeat(257)]).is_err());
        }
        assert!(find_protocol("dlna").is_err());
    }

    #[test]
    fn links_match_the_share_type() {
        let link_for = |id| link(find_protocol(id).unwrap(), "10.0.0.5", 9000);
        assert_eq!(link_for("webdav"), "http://10.0.0.5:9000/");
        assert_eq!(link_for("sftp"), "sftp://10.0.0.5:9000");
    }

    #[test]
    fn taken_ports_are_refused() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(check_port(false, port).is_err());
        drop(listener);
        assert!(check_port(false, port).is_ok());
        assert!(check_port(false, 0).is_err());
    }

    #[test]
    fn passwords_stay_out_of_the_command_line() {
        let request = ShareRequest {
            remote: "photos".to_string(),
            folder: String::new(),
            protocol: "webdav".to_string(),
            port: 8080,
            network: false,
            user: "me".to_string(),
            password: "hunter2".to_string(),
            read_only: true,
            cache_mode: "off".to_string(),
        };
        let protocol = find_protocol("webdav").unwrap();
        let command = share_command(&request, protocol, "off", Path::new("cache"), "me");
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "serve",
                "webdav",
                "--addr=127.0.0.1:8080",
                "--vfs-cache-mode=off",
                "--cache-dir",
                "cache",
                "--read-only"
            ]
        );
        assert!(command
            .get_envs()
            .any(|(name, value)| name == "RCLONE_PASS" && value == Some("hunter2".as_ref())));
    }
}
