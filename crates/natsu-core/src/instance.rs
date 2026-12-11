//! One native app per database, and a guard against the desktop app on the
//! same database.
//!
//! The first launch for a database holds a lock (a named mutex on Windows, an
//! `flock` elsewhere) and listens on loopback TCP. Next to the database it
//! records its pid, the port and a bearer token in
//! `<database>.gpui-instance.json`. A later launch for the same database reads
//! that file, hands its arguments over and exits; the running app focuses its
//! window and opens the folder. No named pipes or Unix sockets: the control
//! host in `src-tauri/src/control.rs` uses the same loopback-and-token shape.
//!
//! The record outlives a crash. A later launch only trusts it while its pid
//! is alive, so a stale record from the previous run is never contacted; the
//! app removes its own record when it quits.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

/// What a later launch asks the running app to do.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launch {
    /// An absolute folder given with `--cwd`. `None` only brings the window
    /// back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Request {
    token: String,
    #[serde(flatten)]
    launch: Launch,
}

/// The running app's record next to the database.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Endpoint {
    pid: u32,
    port: u16,
    token: String,
}

const REQUEST_LIMIT: u64 = 64 * 1024;
/// How long a client may take to send its request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
/// Connections served at once. A launch is one short line, so more than this
/// is never a real user; further connections are closed at once.
const CONNECTION_LIMIT: usize = 8;
const TOKEN_ERROR: &str = "Invalid launch token";
const ENDPOINT_SUFFIX: &str = ".gpui-instance.json";
#[cfg(unix)]
const LOCK_SUFFIX: &str = ".gpui-instance.lock";

fn encode_request(token: &str, launch: &Launch) -> String {
    serde_json::to_string(&Request {
        token: token.into(),
        launch: launch.clone(),
    })
    .unwrap_or_default()
}

fn decode_request(line: &str, token: &str) -> Result<Launch, String> {
    let request: Request =
        serde_json::from_str(line.trim_end()).map_err(|_| "Invalid launch request")?;
    if !same_secret(&request.token, token) {
        return Err(TOKEN_ERROR.into());
    }
    if let Some(cwd) = &request.launch.cwd {
        if cwd.is_empty() || cwd.contains('\0') || !Path::new(cwd).is_absolute() {
            return Err("The folder must be an absolute path".into());
        }
    }
    Ok(request.launch)
}

/// Compares every byte, so the time taken says nothing about the token.
fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |diff, (x, y)| diff | (x ^ y))
            == 0
}

fn new_token() -> String {
    hex(&rand::random::<[u8; 32]>())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `\\?\C:\x` becomes `C:\x` and `\\?\UNC\server\share` becomes
/// `\\server\share`. `canonicalize` adds the prefix on Windows; folders
/// chosen in the app have none, so paths compare and display alike.
pub fn strip_verbatim(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    match path.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_string(),
        _ => path.to_string(),
    }
}

/// The text every spelling of one database path shares. Windows paths
/// compare without case and with either separator.
fn key_text(path: &str, fold_case: bool) -> String {
    let path = strip_verbatim(path);
    if fold_case {
        path.replace('\\', "/").to_lowercase()
    } else {
        path
    }
}

fn key_of(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes())[..16])
}

/// The database path with symlinks and `..` resolved. A database that does
/// not exist yet resolves through its folder.
fn resolve(database: &Path) -> PathBuf {
    let absolute = if database.is_absolute() {
        database.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(database)
    };
    if let Ok(path) = absolute.canonicalize() {
        return path;
    }
    match (absolute.parent(), absolute.file_name()) {
        (Some(parent), Some(name)) => parent
            .canonicalize()
            .map(|parent| parent.join(name))
            .unwrap_or(absolute),
        _ => absolute,
    }
}

/// The lock's name for a database: launches with the development data,
/// `--natsu-db PATH` and the desktop database never block each other.
pub fn lock_key(database: &Path) -> String {
    key_of(&key_text(
        &resolve(database).to_string_lossy(),
        cfg!(windows),
    ))
}

/// Whether two paths name the same database file.
pub fn same_database(a: &Path, b: &Path) -> bool {
    lock_key(a) == lock_key(b)
}

/// `<database><suffix>`, next to the resolved database.
fn sidecar(database: &Path, suffix: &str) -> PathBuf {
    let resolved = PathBuf::from(strip_verbatim(&resolve(database).to_string_lossy()));
    let mut name = resolved
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_else(|| "natsu.db".into());
    name.push(suffix);
    resolved.with_file_name(name)
}

/// The result of claiming a database.
pub enum Acquired {
    /// This process is the app for the database.
    First(Instance),
    /// Another app has the database; hand the launch to it.
    Running(Running),
}

/// Held for the life of the app. Launches handed over by later processes
/// arrive on [`Instance::launches`].
pub struct Instance {
    _lock: Lock,
    endpoint: PathBuf,
    launches: async_channel::Receiver<Launch>,
}

impl Instance {
    pub fn launches(&self) -> async_channel::Receiver<Launch> {
        self.launches.clone()
    }
}

impl Drop for Instance {
    /// Runs before the lock is released, so the next app's record is never
    /// the one removed; the pid check also leaves another app's record alone.
    fn drop(&mut self) {
        if read_endpoint(&self.endpoint).is_ok_and(|endpoint| endpoint.pid == std::process::id()) {
            let _ = std::fs::remove_file(&self.endpoint);
        }
    }
}

/// The app that already has the database.
pub struct Running {
    endpoint: PathBuf,
}

/// Claims `database` for this process, or finds the app that has it.
/// Blocking only briefly; call it before the database is opened.
pub fn acquire(database: &Path) -> Result<Acquired, String> {
    let key = lock_key(database);
    let endpoint = sidecar(database, ENDPOINT_SUFFIX);
    if let Some(parent) = endpoint.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    #[cfg(unix)]
    let lock = Lock::try_new(&sidecar(database, LOCK_SUFFIX))?;
    #[cfg(windows)]
    let lock = Lock::try_new(&key)?;
    #[cfg(unix)]
    let _ = key;
    let Some(lock) = lock else {
        return Ok(Acquired::Running(Running { endpoint }));
    };
    let listener =
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|error| error.to_string())?;
    let port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    let token = new_token();
    write_endpoint(
        &endpoint,
        &Endpoint {
            pid: std::process::id(),
            port,
            token: token.clone(),
        },
    )?;
    // Launches wait here until the window is open; a few are plenty.
    let (sender, launches) = async_channel::bounded(16);
    std::thread::Builder::new()
        .name("natsu-instance".into())
        .spawn(move || serve(listener, &token, &sender))
        .map_err(|error| error.to_string())?;
    Ok(Acquired::First(Instance {
        _lock: lock,
        endpoint,
        launches,
    }))
}

fn write_endpoint(path: &Path, endpoint: &Endpoint) -> Result<(), String> {
    let text = serde_json::to_string(endpoint).map_err(|error| error.to_string())?;
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    // The token lets anyone holding it bring the window forward; keep it
    // private. Windows' per-user application data folders already are.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(&temporary)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&temporary, path))
        .map_err(|error| {
            let _ = std::fs::remove_file(&temporary);
            error.to_string()
        })
}

fn read_endpoint(path: &Path) -> Result<Endpoint, String> {
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    serde_json::from_str(&text).map_err(|error| error.to_string())
}

/// Each connection gets its own thread, so a client that is slow to send
/// (or never does) delays no other launch.
fn serve(listener: TcpListener, token: &str, launches: &async_channel::Sender<Launch>) {
    let token: Arc<str> = token.into();
    let active = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming().flatten() {
        if active.fetch_add(1, Ordering::AcqRel) >= CONNECTION_LIMIT {
            active.fetch_sub(1, Ordering::AcqRel);
            continue;
        }
        let (token, launches, done) = (token.clone(), launches.clone(), active.clone());
        let spawned = std::thread::Builder::new()
            .name("natsu-instance-client".into())
            .spawn(move || {
                answer(stream, &token, &launches);
                done.fetch_sub(1, Ordering::AcqRel);
            });
        if spawned.is_err() {
            active.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

fn answer(mut stream: TcpStream, token: &str, launches: &async_channel::Sender<Launch>) {
    let reply = match read_request(&stream, token, Instant::now() + REQUEST_TIMEOUT) {
        Ok(launch) => match launches.try_send(launch) {
            Ok(()) => serde_json::json!({"ok": true}),
            Err(_) => serde_json::json!({"ok": false, "error": "The app is busy"}),
        },
        Err(error) => serde_json::json!({"ok": false, "error": error}),
    };
    let _ = stream.set_write_timeout(Some(REQUEST_TIMEOUT));
    let _ = writeln!(stream, "{reply}");
}

/// One request line, which must arrive whole before `deadline`: a timeout
/// on each read alone would let a client trickle bytes forever.
fn read_request(stream: &TcpStream, token: &str, deadline: Instant) -> Result<Launch, String> {
    let mut line = Vec::new();
    let mut reader = stream;
    let mut buffer = [0u8; 4096];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("Launch request timed out".into());
        }
        let _ = stream.set_read_timeout(Some(left));
        let read = reader
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        line.extend_from_slice(&buffer[..read]);
        if line.len() as u64 > REQUEST_LIMIT {
            return Err("Launch request is too large".into());
        }
        if let Some(end) = line.iter().position(|&byte| byte == b'\n') {
            line.truncate(end);
            break;
        }
    }
    decode_request(&String::from_utf8_lossy(&line), token)
}

/// Why a launch could not be handed over.
#[derive(Debug, PartialEq, Eq)]
pub enum HandOffError {
    /// The running app could not be reached in time.
    NoAnswer(String),
    /// The running app answered and refused the launch.
    Refused(String),
}

impl std::fmt::Display for HandOffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoAnswer(error) | Self::Refused(error) => f.write_str(error),
        }
    }
}

impl Running {
    /// Gives `launch` to the running app. Waits up to five seconds for an
    /// app that is still starting to record its endpoint; a refusal is
    /// final.
    pub fn hand_off(&self, launch: &Launch) -> Result<(), HandOffError> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let attempt = read_endpoint(&self.endpoint)
                .map_err(HandOffError::NoAnswer)
                .and_then(|endpoint| {
                    // A record left by an app that has quit or crashed; the
                    // app holding the lock will replace it.
                    if !process_alive(endpoint.pid) {
                        return Err(HandOffError::NoAnswer(
                            "The running app has not recorded its address".into(),
                        ));
                    }
                    send(&endpoint, launch)
                });
            match attempt {
                Ok(()) => return Ok(()),
                Err(error @ HandOffError::Refused(_)) => return Err(error),
                Err(error) if Instant::now() >= deadline => return Err(error),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

/// Whether `pid` is a live process. A process this user may not inspect
/// (an elevated app) counts as alive.
#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, STILL_ACTIVE},
        System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
    }
    let mut code = 0;
    let alive =
        unsafe { GetExitCodeProcess(handle, &mut code) } == 0 || code == STILL_ACTIVE as u32;
    unsafe { CloseHandle(handle) };
    alive
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

fn send(endpoint: &Endpoint, launch: &Launch) -> Result<(), HandOffError> {
    let no_answer = |error: std::io::Error| HandOffError::NoAnswer(error.to_string());
    // Windows lets only the foreground process raise a window. This launch
    // was started by the user, so it passes that right to the running app.
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(endpoint.pid);
    }
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, endpoint.port));
    let mut stream =
        TcpStream::connect_timeout(&address, Duration::from_secs(1)).map_err(no_answer)?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    writeln!(stream, "{}", encode_request(&endpoint.token, launch)).map_err(no_answer)?;
    let mut reply = String::new();
    BufReader::new(&stream)
        .take(4096)
        .read_line(&mut reply)
        .map_err(no_answer)?;
    let reply: serde_json::Value = serde_json::from_str(&reply)
        .map_err(|_| HandOffError::NoAnswer("The running app did not reply".into()))?;
    if reply["ok"] == serde_json::Value::Bool(true) {
        return Ok(());
    }
    let error = reply["error"]
        .as_str()
        .unwrap_or("The running app refused the launch")
        .to_string();
    // The record belongs to an earlier app whose port is now another's:
    // wait for the running app's own record.
    if error == TOKEN_ERROR {
        Err(HandOffError::NoAnswer(error))
    } else {
        Err(HandOffError::Refused(error))
    }
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A named mutex in this session. It exists while any process holds a
/// handle, and Windows closes the handle when the process ends, so a crash
/// never leaves the database claimed.
#[cfg(windows)]
struct Lock(windows_sys::Win32::Foundation::HANDLE);

// SAFETY: the handle is only closed, once, on drop.
#[cfg(windows)]
unsafe impl Send for Lock {}
#[cfg(windows)]
unsafe impl Sync for Lock {}

#[cfg(windows)]
impl Lock {
    fn try_new(key: &str) -> Result<Option<Self>, String> {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS},
            System::Threading::CreateMutexW,
        };
        let name = wide(&format!("Local\\natsu-gpui-{key}"));
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            let error = std::io::Error::last_os_error();
            // The mutex exists, created by an app running as administrator
            // whose default security shuts this process out.
            if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
                return Ok(None);
            }
            return Err(error.to_string());
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(handle) };
            return Ok(None);
        }
        Ok(Some(Lock(handle)))
    }
}

#[cfg(windows)]
impl Drop for Lock {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// An exclusive `flock`, released by the kernel when the process ends.
#[cfg(unix)]
struct Lock(#[allow(dead_code)] std::fs::File);

#[cfg(unix)]
impl Lock {
    fn try_new(path: &Path) -> Result<Option<Self>, String> {
        use std::os::unix::{fs::OpenOptionsExt, io::AsRawFd};
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)
            .map_err(|error| error.to_string())?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(Lock(file)));
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EWOULDBLOCK) {
            Ok(None)
        } else {
            Err(error.to_string())
        }
    }
}

/// Natsu's desktop (Tauri) app, found running on the desktop database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopApp {
    /// Its process, when the process list shows it.
    pub pid: Option<u32>,
}

/// Whether the desktop app runs while `database` is the desktop database.
/// Both apps writing it conflict over SQLite locks, run Automations twice
/// and compete for the Mobile port (UDP 38416). Other databases are never
/// shared with the desktop app. Blocking: lists processes.
pub fn desktop_conflict(database: &Path) -> Option<DesktopApp> {
    if !same_database(database, &crate::store::natsu_database()) {
        return None;
    }
    let pid = desktop_processes().into_iter().next();
    (pid.is_some() || desktop_mutex_exists()).then_some(DesktopApp { pid })
}

/// The desktop app's executable: `Natsu.exe` installed, `natsu.exe` from
/// Cargo, `Natsu` in the macOS bundle and `natsu` on Linux. The native
/// app's `natsu-gpui` never matches, even after the ADR-2 takeover installs
/// it in the desktop app's place (`%LOCALAPPDATA%\Natsu`, `Natsu.app`,
/// `/usr/lib/natsu`).
fn is_desktop_executable(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let stem = match name.len().checked_sub(4).and_then(|end| name.get(end..)) {
        Some(extension) if extension.eq_ignore_ascii_case(".exe") => &name[..name.len() - 4],
        _ => name,
    };
    stem.eq_ignore_ascii_case("natsu")
}

/// The desktop app's bundle identifier (`src-tauri/tauri.conf.json`).
#[cfg(windows)]
const DESKTOP_IDENTIFIER: &str = "com.chenruot.natsu";

/// tauri-plugin-single-instance names its mutex `{identifier}-sim`.
#[cfg(windows)]
fn desktop_mutex_exists() -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED},
        System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE},
    };
    let name = wide(&format!("{}-sim", DESKTOP_IDENTIFIER));
    let handle = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) };
    if handle.is_null() {
        // An elevated desktop app's mutex exists but refuses this process.
        return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
    }
    unsafe { CloseHandle(handle) };
    true
}

#[cfg(unix)]
fn desktop_mutex_exists() -> bool {
    false
}

/// Desktop app processes in this Windows session.
#[cfg(windows)]
fn desktop_processes() -> Vec<u32> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        RemoteDesktop::ProcessIdToSessionId,
    };
    let session = |pid: u32| {
        let mut session = 0;
        (unsafe { ProcessIdToSessionId(pid, &mut session) } != 0).then_some(session)
    };
    let own = std::process::id();
    let own_session = session(own);
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw as isize == -1 {
        return Vec::new();
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut found = Vec::new();
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while more != 0 {
        let end = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        let pid = entry.th32ProcessID;
        // Another user's desktop app has its own application data.
        if pid != own
            && is_desktop_executable(&String::from_utf16_lossy(&entry.szExeFile[..end]))
            && session(pid) == own_session
        {
            found.push(pid);
        }
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    found
}

/// Desktop app processes of this user.
#[cfg(unix)]
fn desktop_processes() -> Vec<u32> {
    let Ok(output) = std::process::Command::new("/bin/ps")
        .env("LC_ALL", "C")
        .args(["-A", "-o", "pid=,uid=,comm="])
        .output()
    else {
        return Vec::new();
    };
    parse_ps(
        &String::from_utf8_lossy(&output.stdout),
        unsafe { libc::getuid() },
        std::process::id(),
    )
}

/// Desktop app pids in `ps -o pid=,uid=,comm=` output owned by `uid`.
#[cfg(any(unix, test))]
fn parse_ps(text: &str, uid: u32, own: u32) -> Vec<u32> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid: u32 = fields.next()?.parse().ok()?;
            let owner: u32 = fields.next()?.parse().ok()?;
            let command = fields.collect::<Vec<_>>().join(" ");
            (pid != own && owner == uid && is_desktop_executable(&command)).then_some(pid)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_spellings_share_a_key_and_databases_do_not() {
        let windows = |path: &str| key_of(&key_text(path, true));
        assert_eq!(
            windows(r"\\?\C:\Users\Me\AppData\Roaming\com.chenruot.natsu\natsu.db"),
            windows("c:/users/me/appdata/roaming/com.chenruot.natsu/natsu.db"),
        );
        assert_eq!(
            windows(r"\\?\UNC\server\share\natsu.db"),
            windows(r"\\server\share\natsu.db"),
        );
        assert_ne!(
            windows(r"C:\Users\Me\AppData\Local\Natsu Development\natsu.db"),
            windows(r"C:\Users\Me\AppData\Roaming\com.chenruot.natsu\natsu.db"),
        );
        // POSIX paths keep their case.
        assert_ne!(
            key_of(&key_text("/home/me/Natsu.db", false)),
            key_of(&key_text("/home/me/natsu.db", false)),
        );
        assert_eq!(key_of("x").len(), 32);
    }

    #[test]
    fn keys_resolve_relative_and_missing_databases() {
        let folder = tempfile::tempdir().unwrap();
        let database = folder.path().join("natsu.db");
        let spelled = folder.path().join("sub").join("..").join("natsu.db");
        std::fs::create_dir(folder.path().join("sub")).unwrap();
        // Before and after the file exists.
        assert_eq!(lock_key(&database), lock_key(&spelled));
        std::fs::write(&database, b"").unwrap();
        assert_eq!(lock_key(&database), lock_key(&spelled));
        assert!(same_database(&database, &spelled));
        assert!(!same_database(&database, &folder.path().join("other.db")));
        let endpoint = sidecar(&spelled, ENDPOINT_SUFFIX);
        assert_eq!(
            endpoint.file_name().unwrap().to_string_lossy(),
            "natsu.db.gpui-instance.json"
        );
        assert!(!endpoint.to_string_lossy().starts_with(r"\\?\"));
    }

    #[test]
    fn verbatim_prefixes_are_removed_only_from_drive_and_unc_paths() {
        assert_eq!(strip_verbatim(r"\\?\E:\natsu"), r"E:\natsu");
        assert_eq!(strip_verbatim(r"\\?\UNC\host\share\x"), r"\\host\share\x");
        assert_eq!(strip_verbatim(r"\\?\Volume{1234}\x"), r"\\?\Volume{1234}\x");
        assert_eq!(strip_verbatim("/work/natsu"), "/work/natsu");
    }

    #[test]
    fn launches_round_trip_and_need_the_token() {
        let folder = std::env::temp_dir().to_string_lossy().into_owned();
        let launch = Launch {
            cwd: Some(folder.clone()),
        };
        let line = encode_request("secret", &launch);
        assert_eq!(decode_request(&line, "secret"), Ok(launch));
        assert!(decode_request(&line, "secreT").is_err());
        assert!(decode_request(&line, "secret2").is_err());
        // Bringing the window back carries no folder.
        let line = encode_request("secret", &Launch::default());
        assert_eq!(line, r#"{"token":"secret"}"#);
        assert_eq!(decode_request(&line, "secret"), Ok(Launch::default()));
        // A relative or empty folder would open relative to the running app.
        for cwd in ["relative/folder", ""] {
            let line = encode_request(
                "secret",
                &Launch {
                    cwd: Some(cwd.into()),
                },
            );
            assert!(decode_request(&line, "secret").is_err());
        }
        assert!(decode_request("not json", "secret").is_err());
        assert!(decode_request(r#"{"cwd":"/x"}"#, "secret").is_err());
    }

    #[test]
    fn endpoints_are_written_whole_and_read_back() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("natsu.db.gpui-instance.json");
        let endpoint = Endpoint {
            pid: 42,
            port: 50123,
            token: new_token(),
        };
        assert_eq!(endpoint.token.len(), 64);
        write_endpoint(&path, &endpoint).unwrap();
        // Replacing a stale record from a crashed app.
        write_endpoint(&path, &endpoint).unwrap();
        assert_eq!(read_endpoint(&path).unwrap(), endpoint);
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_second_claim_hands_its_launch_to_the_first() {
        let folder = tempfile::tempdir().unwrap();
        let database = folder.path().join("natsu.db");
        let Acquired::First(first) = acquire(&database).unwrap() else {
            panic!("the first claim must own the database");
        };
        let Acquired::Running(running) =
            acquire(&folder.path().join(".").join("natsu.db")).unwrap()
        else {
            panic!("a second claim must find the running app");
        };
        // A different database is not blocked.
        let other = folder.path().join("other.db");
        assert!(matches!(acquire(&other).unwrap(), Acquired::First(_)));
        let cwd = folder.path().to_string_lossy().into_owned();
        running
            .hand_off(&Launch {
                cwd: Some(cwd.clone()),
            })
            .unwrap();
        assert_eq!(
            first.launches().try_recv().unwrap(),
            Launch { cwd: Some(cwd) }
        );
        drop(first);
        assert!(matches!(acquire(&database).unwrap(), Acquired::First(_)));
    }

    #[test]
    fn refusals_are_final_and_slow_clients_block_nobody() {
        let folder = tempfile::tempdir().unwrap();
        let database = folder.path().join("natsu.db");
        let Acquired::First(first) = acquire(&database).unwrap() else {
            panic!("the first claim must own the database");
        };
        let endpoint = read_endpoint(&sidecar(&database, ENDPOINT_SUFFIX)).unwrap();
        // Connected and silent: the next launch must not wait behind it.
        let _silent = TcpStream::connect((Ipv4Addr::LOCALHOST, endpoint.port)).unwrap();
        let Acquired::Running(running) = acquire(&database).unwrap() else {
            panic!("a second claim must find the running app");
        };
        let started = Instant::now();
        running.hand_off(&Launch::default()).unwrap();
        assert_eq!(first.launches().try_recv().unwrap(), Launch::default());
        // A relative folder is refused at once rather than retried.
        let refused = running.hand_off(&Launch {
            cwd: Some("relative".into()),
        });
        assert!(
            matches!(refused, Err(HandOffError::Refused(_))),
            "{refused:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_request_must_arrive_before_its_deadline() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        // Bytes keep coming, but the line never ends.
        client.write_all(b"{\"token\":").unwrap();
        let started = Instant::now();
        let deadline = started + Duration::from_millis(300);
        assert!(read_request(&server, "secret", deadline).is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
        // A whole line is read up to its newline.
        let (server, _) = {
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            writeln!(client, "{}", encode_request("secret", &Launch::default())).unwrap();
            let accepted = listener.accept().unwrap();
            drop(client);
            accepted
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        assert_eq!(
            read_request(&server, "secret", deadline),
            Ok(Launch::default())
        );
    }

    #[test]
    fn records_of_quit_apps_are_ignored_and_only_their_own_is_removed() {
        assert!(process_alive(std::process::id()));
        assert!(!process_alive(0));
        let folder = tempfile::tempdir().unwrap();
        let database = folder.path().join("natsu.db");
        let path = sidecar(&database, ENDPOINT_SUFFIX);
        let Acquired::First(first) = acquire(&database).unwrap() else {
            panic!("the first claim must own the database");
        };
        assert!(path.exists());
        drop(first);
        assert!(!path.exists(), "an app removes its record when it quits");
        // Another app's record stays.
        let Acquired::First(first) = acquire(&database).unwrap() else {
            panic!("the database is free again");
        };
        let other = Endpoint {
            pid: std::process::id() + 1,
            port: 1,
            token: new_token(),
        };
        write_endpoint(&path, &other).unwrap();
        drop(first);
        assert_eq!(read_endpoint(&path).unwrap(), other);
    }

    #[test]
    fn only_the_desktop_executable_counts_as_the_desktop_app() {
        for name in [
            "Natsu.exe",
            "natsu.exe",
            r"C:\Program Files\Natsu\Natsu.exe",
            "/Applications/Natsu.app/Contents/MacOS/Natsu",
            "natsu",
        ] {
            assert!(is_desktop_executable(name), "{name}");
        }
        for name in [
            "natsu-gpui.exe",
            "natsu-gpui",
            "/Applications/Natsu Native.app/Contents/MacOS/natsu-gpui",
            "/Applications/Natsu.app/Contents/MacOS/natsu-gpui",
            r"C:\Users\Me\AppData\Local\Natsu\natsu-gpui.exe",
            "/usr/lib/natsu/natsu-gpui",
            "natsu.exe.old",
            "exe",
            "",
        ] {
            assert!(!is_desktop_executable(name), "{name}");
        }
    }

    #[test]
    fn ps_output_keeps_this_users_desktop_apps() {
        let text = "  10  501 /Applications/Natsu.app/Contents/MacOS/Natsu\n\
                    11  502 /Applications/Natsu.app/Contents/MacOS/Natsu\n\
                    12  501 /Applications/Natsu.app/Contents/MacOS/natsu-gpui\n\
                    13  501 natsu\n\
                    garbage\n";
        assert_eq!(parse_ps(text, 501, 13), vec![10]);
        assert_eq!(parse_ps(text, 501, 1), vec![10, 13]);
    }
}
