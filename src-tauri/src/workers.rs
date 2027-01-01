use std::io::{BufRead, BufReader, Read};
use std::net::{Ipv4Addr, TcpListener};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::browse::friendly_error;
use crate::mounts::Mount;
use crate::serves::Share;
use crate::{rclone_command, settings, spawn_error};

const MAX_LOG: usize = 4096;
const POLL: Duration = Duration::from_millis(100);
const START_TIMEOUT: Duration = Duration::from_secs(30);
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const CALL_TIMEOUT: Duration = Duration::from_secs(3);
const QUIT_TIMEOUT: Duration = Duration::from_secs(8);
const KILL_TIMEOUT: Duration = Duration::from_secs(2);
const PROBE_FLAGS: [&str; 11] = [
    "--max-depth",
    "1",
    "--dirs-only",
    "--contimeout",
    "10s",
    "--timeout",
    "15s",
    "--retries",
    "1",
    "--low-level-retries",
    "1",
];
const CACHE_MODES: [&str; 4] = ["off", "minimal", "writes", "full"];

#[cfg(windows)]
mod leash {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::ptr::null;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    pub struct Leash(HANDLE);

    unsafe impl Send for Leash {}
    unsafe impl Sync for Leash {}

    impl Leash {
        pub fn on(child: &Child) -> Option<Self> {
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            unsafe {
                let job = CreateJobObjectW(null(), null());
                if job.is_null() {
                    return None;
                }
                let leash = Self(job);
                let limited = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                );
                let joined = AssignProcessToJobObject(job, child.as_raw_handle());
                (limited != 0 && joined != 0).then_some(leash)
            }
        }
    }

    impl Drop for Leash {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

pub struct Worker {
    child: Mutex<Child>,
    control: String,
    log: Mutex<String>,
    ready: AtomicBool,
    stopping: AtomicBool,
    ended: AtomicBool,
    #[cfg(windows)]
    leash: Mutex<Option<leash::Leash>>,
}

fn random_secret() -> Result<String, String> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|error| error.to_string())?;
    Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn free_port() -> Result<u16, String> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .map_err(|error| error.to_string())
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(CALL_TIMEOUT))
            .build()
            .into()
    })
}

fn without_setup(line: &str) -> &str {
    line.find("Failed to create file system for \"")
        .and_then(|start| line[start..].split_once("\": "))
        .map_or(line, |(_, reason)| reason)
}

fn last_problem(log: &str) -> Option<String> {
    log.lines()
        .rev()
        .filter(|line| line.contains("ERROR") || line.contains("CRITICAL"))
        .find(|line| !line.contains("symlinks not supported"))
        .map(|line| friendly_error(without_setup(line)))
        .filter(|message| !message.is_empty())
}

fn count_uploads(stats: &Value) -> u64 {
    ["uploadsInProgress", "uploadsQueued"]
        .iter()
        .filter_map(|key| stats["diskCache"][key].as_u64())
        .sum()
}

impl Worker {
    fn start(
        mut command: Command,
        on_exit: impl FnOnce(&Self) + Send + 'static,
    ) -> Result<Arc<Self>, String> {
        let port = free_port()?;
        let secret = random_secret()?;
        let mut child = command
            .env("RCLONE_RC", "true")
            .env("RCLONE_RC_ADDR", format!("127.0.0.1:{port}"))
            .env("RCLONE_RC_USER", "glasswing")
            .env("RCLONE_RC_PASS", &secret)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(spawn_error)?;
        #[cfg(windows)]
        let leash = Mutex::new(leash::Leash::on(&child));
        let stderr = child.stderr.take();
        let worker = Arc::new(Self {
            child: Mutex::new(child),
            control: format!("http://glasswing:{secret}@127.0.0.1:{port}"),
            log: Mutex::default(),
            ready: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            #[cfg(windows)]
            leash,
        });
        let watched = Arc::clone(&worker);
        thread::spawn(move || {
            if let Some(stderr) = stderr {
                watched.read_log(stderr);
            }
            watched.wait_for_child();
            watched.ended.store(true, Ordering::SeqCst);
            on_exit(&watched);
        });
        Ok(worker)
    }

    fn read_log(&self, stderr: impl Read) {
        let mut reader = BufReader::new(stderr);
        let mut line = Vec::new();
        while reader
            .read_until(b'\n', &mut line)
            .is_ok_and(|count| count > 0)
        {
            let mut log = self.log.lock().unwrap();
            log.push_str(&String::from_utf8_lossy(&line));
            if log.len() > MAX_LOG {
                let excess = log.len() - MAX_LOG;
                let cut = log[..]
                    .char_indices()
                    .map(|(index, _)| index)
                    .find(|index| *index >= excess)
                    .unwrap_or(log.len());
                log.drain(..cut);
            }
            line.clear();
        }
    }

    fn wait_for_child(&self) {
        while matches!(self.child.lock().unwrap().try_wait(), Ok(None)) {
            thread::sleep(POLL);
        }
    }

    fn has_ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    pub fn was_ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }

    pub fn is_lost(&self) -> bool {
        self.has_ended() && self.was_ready() && !self.stopping.load(Ordering::SeqCst)
    }

    pub fn problem(&self) -> String {
        last_problem(&self.log.lock().unwrap())
            .unwrap_or_else(|| "rclone stopped without saying why.".to_string())
    }

    pub fn wait_until(&self, is_up: impl Fn() -> bool) -> Result<(), String> {
        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            if self.has_ended() {
                return Err(self.problem());
            }
            if is_up() {
                self.log.lock().unwrap().clear();
                self.ready.store(true, Ordering::SeqCst);
                return Ok(());
            }
            if Instant::now() >= deadline {
                self.stop();
                return Err("This took too long to start.".to_string());
            }
            thread::sleep(POLL);
        }
    }

    fn call(&self, command: &str, body: &Value) -> Option<Value> {
        let text = agent()
            .post(format!("{}/{command}", self.control))
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .ok()?
            .body_mut()
            .read_to_string()
            .ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn pending_uploads(&self) -> u64 {
        self.call("vfs/stats", &json!({}))
            .as_ref()
            .map_or(0, count_uploads)
    }

    fn wait_for_end(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while !self.has_ended() {
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(POLL);
        }
        true
    }

    fn kill(&self) {
        let _ = self.child.lock().unwrap().kill();
        #[cfg(windows)]
        self.leash.lock().unwrap().take();
    }

    pub fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        let asked = self.was_ready() && self.call("core/quit", &json!({})).is_some();
        if asked && self.wait_for_end(QUIT_TIMEOUT) {
            return;
        }
        self.kill();
        self.wait_for_end(KILL_TIMEOUT);
    }
}

pub struct Running<T> {
    pub info: T,
    pub worker: Arc<Worker>,
}

pub struct Pool<T>(Mutex<Vec<Arc<Running<T>>>>);

impl<T> Default for Pool<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<T: Clone> Pool<T> {
    pub fn start(
        &self,
        info: T,
        command: Command,
        conflict: impl Fn(&T) -> Option<String>,
        on_exit: impl FnOnce(&Worker) + Send + 'static,
    ) -> Result<Arc<Running<T>>, String> {
        let mut items = self.0.lock().unwrap();
        if let Some(problem) = items.iter().find_map(|item| conflict(&item.info)) {
            return Err(problem);
        }
        let worker = Worker::start(command, on_exit)?;
        let running = Arc::new(Running { info, worker });
        items.push(Arc::clone(&running));
        Ok(running)
    }

    pub fn remove(&self, worker: &Worker) {
        self.0
            .lock()
            .unwrap()
            .retain(|item| !std::ptr::eq(Arc::as_ptr(&item.worker), worker));
    }

    pub fn list(&self) -> Vec<T> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|item| item.worker.was_ready())
            .map(|item| item.info.clone())
            .collect()
    }

    pub fn find(&self, wanted: impl Fn(&T) -> bool) -> Option<Arc<Running<T>>> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .find(|item| wanted(&item.info))
            .cloned()
    }

    fn workers(&self) -> Vec<Arc<Worker>> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .map(|item| Arc::clone(&item.worker))
            .collect()
    }
}

pub fn cache_mode(name: &str) -> Result<&'static str, String> {
    CACHE_MODES
        .into_iter()
        .find(|mode| *mode == name)
        .ok_or_else(|| format!("Unknown file cache \"{name}\"."))
}

pub enum Unreached {
    NotStarted(String),
    TimedOut,
    Failed {
        problem: String,
        missing_folder: bool,
    },
}

pub fn reach(target: &str) -> Result<(), Unreached> {
    let mut child = rclone_command()
        .arg("lsf")
        .args(PROBE_FLAGS)
        .args(["--", target])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| Unreached::NotStarted(spawn_error(error)))?;
    let stderr = child.stderr.take();
    let reader = thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(mut stderr) = stderr {
            let _ = stderr.read_to_end(&mut text);
        }
        String::from_utf8_lossy(&text).into_owned()
    });
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| Unreached::NotStarted(error.to_string()))?
        {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Unreached::TimedOut);
        }
        thread::sleep(POLL);
    };
    if status.success() {
        return Ok(());
    }
    let log = reader.join().unwrap_or_default();
    Err(Unreached::Failed {
        problem: last_problem(&log).unwrap_or_else(|| "rclone gave no reason.".to_string()),
        missing_folder: log.contains("directory not found"),
    })
}

pub fn probe(target: &str) -> Result<(), String> {
    let name = target.trim_end_matches(':');
    reach(target).map_err(|unreached| match unreached {
        Unreached::NotStarted(problem) => problem,
        Unreached::TimedOut => {
            format!("{name} took too long to answer. Check your connection and try again.")
        }
        Unreached::Failed {
            missing_folder: true,
            ..
        } => format!("The folder {target} doesn't exist."),
        Unreached::Failed { problem, .. } => format!("Couldn't open {name}: {problem}"),
    })
}

fn all_workers(app: &AppHandle) -> Vec<Arc<Worker>> {
    let mut workers = app.state::<Pool<Mount>>().workers();
    workers.extend(app.state::<Pool<Share>>().workers());
    workers
}

pub fn any_running(app: &AppHandle) -> bool {
    !all_workers(app).is_empty()
}

fn plural(count: usize, name: &str) -> String {
    format!("{count} {name}{}", if count == 1 { "" } else { "s" })
}

fn describe(mounts: usize, shares: usize) -> Option<String> {
    let parts: Vec<String> = [(mounts, "mounted drive"), (shares, "share")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, name)| plural(count, name))
        .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

pub fn summary(app: &AppHandle) -> Option<String> {
    describe(
        app.state::<Pool<Mount>>().list().len(),
        app.state::<Pool<Share>>().list().len(),
    )
}

pub fn use_of(app: &AppHandle, remote: &str) -> Option<&'static str> {
    if app
        .state::<Pool<Mount>>()
        .find(|mount| mount.remote == remote)
        .is_some()
    {
        Some("mounted as a drive")
    } else if app
        .state::<Pool<Share>>()
        .find(|share| share.remote == remote)
        .is_some()
    {
        Some("being shared")
    } else {
        None
    }
}

pub fn pending_uploads(app: &AppHandle) -> u64 {
    all_workers(app)
        .iter()
        .map(|worker| worker.pending_uploads())
        .sum()
}

pub fn follow_limit(app: &AppHandle) {
    let limit = settings::load_bwlimit(app);
    if limit.contains(',') {
        return;
    }
    let rate = if limit.is_empty() { "off" } else { &limit };
    let body = json!({ "rate": rate });
    for worker in all_workers(app) {
        let body = body.clone();
        thread::spawn(move || worker.call("core/bwlimit", &body));
    }
}

pub fn stop_all(app: &AppHandle) {
    let mounts = app.state::<Pool<Mount>>().list();
    let stopping: Vec<_> = all_workers(app)
        .into_iter()
        .map(|worker| thread::spawn(move || worker.stop()))
        .collect();
    for worker in stopping {
        let _ = worker.join();
    }
    crate::mounts::clean_up(&mounts);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_real_problem_is_picked_from_the_log() {
        let log = "2026/12/29 01:52:01 NOTICE: Serving remote control on http://127.0.0.1:1/\n\
            2026/12/29 01:52:11 CRITICAL: Fatal error: failed to mount FUSE fs: no disk\n\
            2026/12/29 01:52:12 ERROR : symlinks not supported without the --links flag: /\n\
            2026/12/29 01:52:13 NOTICE: bye\n";
        assert_eq!(
            last_problem(log).as_deref(),
            Some("Fatal error: failed to mount FUSE fs: no disk")
        );
        assert_eq!(last_problem("2026/12/29 01:52:13 NOTICE: bye"), None);
        assert_eq!(
            last_problem("2026/12/29 01:52:11 CRITICAL: Failed to create file system for \"nas:\": couldn't connect SSH: dial tcp: i/o timeout").as_deref(),
            Some("Couldn't connect SSH: dial tcp: i/o timeout")
        );
    }

    #[test]
    fn waiting_uploads_are_counted() {
        let stats = json!({ "diskCache": { "uploadsInProgress": 1, "uploadsQueued": 4 } });
        assert_eq!(count_uploads(&stats), 5);
        assert_eq!(count_uploads(&json!({ "metadataCache": {} })), 0);
    }

    #[test]
    fn running_things_are_summed_up() {
        assert_eq!(describe(0, 0), None);
        assert_eq!(describe(1, 0).as_deref(), Some("1 mounted drive"));
        assert_eq!(describe(2, 1).as_deref(), Some("2 mounted drives, 1 share"));
    }

    #[test]
    fn only_known_cache_modes_are_used() {
        assert_eq!(cache_mode("writes"), Ok("writes"));
        assert!(cache_mode("full --rc-no-auth").is_err());
    }
}
