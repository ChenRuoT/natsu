//! Child policy extracted from src-tauri/src/background_work.rs.
use std::process::Command;

/// Apply scheduling hints before exec so descendants inherit them.
/// Best effort: a refused hint must not prevent a provider from launching.
pub fn configure_child(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Only system calls here: the post-fork child must not allocate or lock.
        unsafe {
            command.pre_exec(|| {
                // A GUI executor's worker may block signals. exec preserves
                // that mask; Tokio-based provider children then never receive
                // SIGCHLD and their command sessions never finish. Give the
                // provider the ordinary process mask before it starts.
                let mut signals = std::mem::zeroed();
                libc::sigemptyset(&mut signals);
                if libc::sigprocmask(libc::SIG_SETMASK, &signals, std::ptr::null_mut()) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let priority = libc::getpriority(libc::PRIO_PROCESS, 0).max(10);
                libc::setpriority(libc::PRIO_PROCESS, 0, priority);
                #[cfg(target_os = "macos")]
                setiopolicy_np(0, 0, 3); // DISK, PROCESS, THROTTLE
                Ok(())
            });
        }
    }
    // A GUI-subsystem parent gives every console child (git, gh) its own
    // visible console window unless asked not to.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let _ = command;
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn setiopolicy_np(kind: i32, scope: i32, policy: i32) -> i32;
}

/// New native provider processes use a separate group for cancellation.
pub fn isolate(command: &mut Command) {
    configure_child(command);
    command.env("NATSU_HARNESS_PARENT", std::process::id().to_string());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW | 0x0000_0200);
    }
}

/// Start a command that went through [`isolate`]. On Windows the child joins
/// the app's kill-on-close job before it runs, so a crashed or killed app
/// takes every agent, MCP server and shell it started down with it. Elsewhere
/// this is `Command::spawn`, retried while the binary is still being written
/// (`ETXTBSY`).
///
/// Nothing starts in a worktree that is being removed: the working directory
/// is reserved (`worktree_management::reserve_spawn`) until the caller
/// passes the child to [`register`], which a removal checks for. Call
/// [`register`] right after on the same thread; the next spawn on the thread
/// ends a reservation nobody registered.
pub fn spawn(command: &mut Command) -> std::io::Result<std::process::Child> {
    PENDING.take();
    let reservation = command
        .get_current_dir()
        .map(crate::worktree_management::reserve_spawn)
        .transpose()
        .map_err(std::io::Error::other)?;
    let child = spawn_now(command)?;
    PENDING.set(reservation);
    Ok(child)
}

/// [`spawn`] for a probe that runs in a folder of its own choosing (the
/// home folder), never in a worktree: it takes no reservation, so a worktree
/// removal below that folder neither blocks it nor is blocked by it.
pub fn spawn_outside_worktrees(command: &mut Command) -> std::io::Result<std::process::Child> {
    PENDING.take();
    spawn_now(command)
}

fn spawn_now(command: &mut Command) -> std::io::Result<std::process::Child> {
    #[cfg(windows)]
    {
        job::spawn(command)
    }
    #[cfg(not(windows))]
    {
        const ATTEMPTS: u32 = 5;
        for attempt in 1..ATTEMPTS {
            match command.spawn() {
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => {
                    std::thread::sleep(std::time::Duration::from_millis(25 * attempt as u64));
                }
                settled => return settled,
            }
        }
        command.spawn()
    }
}

thread_local! {
    /// The reservation of the child [`spawn`] started last on this thread,
    /// until [`register`] takes it.
    static PENDING: std::cell::RefCell<Option<crate::worktree_management::Reservation>> =
        const { std::cell::RefCell::new(None) };
}

/// Put a process some other library started (a terminal's ConPTY shell) in
/// the same kill-on-close job. Best effort: a shell that is gone, or that the
/// OS will not hand over, is simply left alone.
pub fn enroll(pid: u32) {
    #[cfg(windows)]
    job::enroll(pid);
    #[cfg(not(windows))]
    let _ = pid;
}

#[cfg(windows)]
pub(crate) use job::spawn_scoped;

#[cfg(windows)]
mod job {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use std::sync::OnceLock;
    use windows_sys::Win32::System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
        },
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
        Threading::{
            OpenThread, ResumeThread, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED,
            THREAD_SUSPEND_RESUME,
        },
    };

    /// The app owns the only handle, so the OS closes it when the process
    /// ends, however it ends, and `KILL_ON_JOB_CLOSE` then kills every
    /// process enrolled. The app itself stays outside the job: relaunching
    /// and the programs the user opens from it must survive it.
    static JOB: OnceLock<Result<OwnedHandle, i32>> = OnceLock::new();

    fn handle() -> io::Result<&'static OwnedHandle> {
        JOB.get_or_init(|| create().map_err(|error| error.raw_os_error().unwrap_or(1)))
            .as_ref()
            .map_err(|code| io::Error::from_raw_os_error(*code))
    }

    fn create() -> io::Result<OwnedHandle> {
        unsafe {
            let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = OwnedHandle::from_raw_handle(raw);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                std::mem::size_of_val(&limits) as u32,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }
    }

    pub(super) fn spawn(command: &mut Command) -> io::Result<Child> {
        // Without a job (the OS refused one) the child still has to start;
        // it just is not cleaned up if the app dies.
        let Ok(job) = handle() else {
            return command.spawn();
        };
        spawn_in(command, job)
    }

    /// A single cancellable Git invocation must not share the lifetime of
    /// unrelated provider processes in the application-wide job.
    pub(crate) fn spawn_scoped(command: &mut Command) -> io::Result<(Child, OwnedHandle)> {
        let job = create()?;
        let child = spawn_in(command, &job)?;
        Ok((child, job))
    }

    fn spawn_in(command: &mut Command, job: &OwnedHandle) -> io::Result<Child> {
        // Enroll it while suspended: a child that spawns helpers before it is
        // enrolled would leave them outside the job.
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED);
        let mut child = command.spawn()?;
        // Refused when the app already runs in a job that forbids nesting.
        let _ = unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) };
        if let Err(error) = resume(child.id()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok(child)
    }

    pub(super) fn enroll(pid: u32) {
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
        };
        let Ok(job) = handle() else { return };
        unsafe {
            let raw = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if raw.is_null() {
                return;
            }
            let process = OwnedHandle::from_raw_handle(raw);
            let _ = AssignProcessToJobObject(job.as_raw_handle(), process.as_raw_handle());
        }
    }

    /// Stable Rust does not expose a child's primary thread, and a suspended
    /// process has run no code, so find its only thread in a snapshot.
    fn resume(pid: u32) -> io::Result<()> {
        unsafe {
            let raw = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if raw as isize == -1 {
                return Err(io::Error::last_os_error());
            }
            let snapshot = OwnedHandle::from_raw_handle(raw);
            let mut entry: THREADENTRY32 = std::mem::zeroed();
            entry.dwSize = std::mem::size_of_val(&entry) as u32;
            let mut found = Thread32First(snapshot.as_raw_handle(), &mut entry);
            while found != 0 {
                if entry.th32OwnerProcessID == pid {
                    let raw = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                    if raw.is_null() {
                        return Err(io::Error::last_os_error());
                    }
                    let thread = OwnedHandle::from_raw_handle(raw);
                    if ResumeThread(thread.as_raw_handle()) == u32::MAX {
                        return Err(io::Error::last_os_error());
                    }
                    return Ok(());
                }
                found = Thread32Next(snapshot.as_raw_handle(), &mut entry);
            }
            Err(io::Error::other("The new process has no primary thread"))
        }
    }

    /// Whether the process belongs to the app's job. Tests only.
    #[cfg(test)]
    pub(super) fn contains(process: &Child) -> bool {
        use windows_sys::Win32::System::JobObjects::IsProcessInJob;
        let Ok(job) = handle() else { return false };
        let mut inside = 0;
        let ok =
            unsafe { IsProcessInJob(process.as_raw_handle(), job.as_raw_handle(), &mut inside) };
        ok != 0 && inside != 0
    }
}

/// Called only by the provider worker. Always reap the immediate child.
pub fn terminate(child: &mut std::process::Child) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        let mut kill = Command::new("taskkill");
        kill.args(["/PID", &child.id().to_string(), "/T", "/F"]);
        use std::os::windows::process::CommandExt;
        kill.creation_flags(CREATE_NO_WINDOW);
        let _ = kill.status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// How long a provider whose stdin was closed may take to exit by itself.
#[cfg(any(unix, windows))]
const EXIT_GRACE: std::time::Duration = std::time::Duration::from_millis(1500);
/// How long the group leader may take to shut down after SIGTERM.
#[cfg(unix)]
const TERM_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Stop a provider child without cutting off a credential write, on a
/// background thread. Close its stdin before calling this.
///
/// Claude Code rotates its OAuth refresh token on every refresh and saves the
/// new one through a `security -i` child. Killing the whole group in that
/// window loses the new token and leaves Keychain holding a spent one, which
/// signs the account out. Close stdin first, then send SIGTERM to the leader
/// only (Claude shuts down cleanly on it), and SIGKILL the group last.
pub fn retire(mut child: std::process::Child) {
    drop(child.stdin.take());
    #[cfg(unix)]
    {
        let pid = child.id();
        // std never reaps a dropped Child; `retire_pid` waits for it below.
        drop(child);
        std::thread::spawn(move || retire_pid(pid, || {}));
    }
    // Give it the same chance to finish a credential write before the tree is
    // killed. A child that exits on its own is reaped without a kill.
    #[cfg(not(unix))]
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + EXIT_GRACE;
        while std::time::Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        terminate(&mut child);
    });
}

/// Blocking form of [`retire`] for a child whose `Child` value cannot be
/// moved. `after` runs once the process is gone (to join pipe readers).
#[cfg(unix)]
pub(crate) fn retire_pid(pid: u32, after: impl FnOnce()) {
    let pid = pid as libc::pid_t;
    let exited = |within: std::time::Duration| {
        let deadline = std::time::Instant::now() + within;
        loop {
            let mut status = 0;
            match unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) } {
                0 if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(20))
                }
                0 => return false,
                // Reaped now, or already reaped / not our child.
                _ => return true,
            }
        }
    };
    if !exited(EXIT_GRACE) {
        unsafe { libc::kill(pid, libc::SIGTERM) };
        if !exited(TERM_GRACE) {
            unsafe { libc::kill(-pid, libc::SIGKILL) };
            let mut status = 0;
            unsafe { libc::waitpid(pid, &mut status, 0) };
        }
    }
    // The leader has finished its own writes. Clear any helpers it left behind.
    unsafe { libc::kill(-pid, libc::SIGKILL) };
    after();
}

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
/// A provider child that belongs to a session, for the running-work list.
#[derive(Clone, Debug)]
pub struct Agent {
    pub session: i64,
    pub pid: u32,
    /// Birth stamp at spawn; a reused PID no longer matches it.
    pub identity: Option<String>,
}
struct RegisteredChild {
    agent: Option<Agent>,
    idle: bool,
    #[cfg(windows)]
    close_input: Option<Box<dyn FnOnce() + Send>>,
}

fn active() -> &'static Mutex<HashMap<u32, RegisteredChild>> {
    static ACTIVE: OnceLock<Mutex<HashMap<u32, RegisteredChild>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(HashMap::new()))
}
thread_local! {
    static OWNER: Cell<Option<i64>> = const { Cell::new(None) };
}
/// Children spawned by `run` on this thread are attributed to `session`.
pub fn owned_by<T>(session: i64, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<i64>);
    impl Drop for Restore {
        fn drop(&mut self) {
            OWNER.set(self.0);
        }
    }
    let _restore = Restore(OWNER.replace(Some(session)));
    run()
}
/// Includes parked processes and children still retiring after Stop.
pub fn session_child_present(id: i64) -> bool {
    active()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .any(|child| {
            child
                .agent
                .as_ref()
                .is_some_and(|agent| agent.session == id)
        })
}

/// Cheap enough for the resource sampler. Parked CLI processes have no active turn.
pub fn has_running_agents() -> bool {
    active()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .any(|child| !child.idle && child.agent.is_some())
}

/// A single registry snapshot prevents a CLI changing turns from appearing
/// both as running and parked. Only the first set is eligible for Stop.
pub(crate) fn provider_inventory() -> (Vec<Agent>, Vec<Agent>) {
    let mut running = Vec::new();
    let mut parked = Vec::new();
    for child in active().lock().unwrap_or_else(|e| e.into_inner()).values() {
        if let Some(agent) = child.agent.clone() {
            if child.idle {
                parked.push(agent)
            } else {
                running.push(agent)
            }
        }
    }
    (running, parked)
}

/// Live provider children that belong to a running session.
pub fn agents() -> Vec<Agent> {
    provider_inventory().0
}
pub(crate) fn owner() -> Option<i64> {
    OWNER.get()
}
pub(crate) fn mark_idle(pid: u32, idle: bool) {
    let mut processes = active().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(slot) = processes.get_mut(&pid) {
        slot.idle = idle;
        if !idle {
            slot.agent = OWNER.get().map(|session| Agent {
                session,
                pid,
                identity: crate::resources::identity(pid),
            });
        }
    }
}
pub(crate) struct Registration(u32);
pub(crate) fn register(pid: u32) -> Registration {
    let agent = OWNER.get().map(|session| Agent {
        session,
        pid,
        identity: crate::resources::identity(pid),
    });
    active().lock().unwrap_or_else(|e| e.into_inner()).insert(
        pid,
        RegisteredChild {
            agent,
            idle: false,
            #[cfg(windows)]
            close_input: None,
        },
    );
    // Registered: a removal now sees the child, so the start may end.
    PENDING.take();
    Registration(pid)
}
#[cfg(windows)]
impl Registration {
    /// A Windows pipe has no SIGTERM. Ask the writer to drain queued messages
    /// and drop stdin on quit without keeping a retired provider alive.
    pub(crate) fn close_on_shutdown<T: Send + 'static>(&self, sender: &async_channel::Sender<T>) {
        let weak = sender.downgrade();
        if let Some(child) = active()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&self.0)
        {
            child.close_input = Some(Box::new(move || {
                if let Some(sender) = weak.upgrade() {
                    sender.close();
                }
            }));
        }
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        active()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}
/// Explicit native-app quit hook. Run off the UI thread and wait briefly for the
/// workers to reap their children, rather than leaving isolated provider groups.
///
/// Unix leaders get SIGTERM and Windows providers get stdin EOF first so a
/// CLI can finish saving a rotated OAuth token before forced termination.
pub fn shutdown_all() {
    shutdown_matching(|_| true);
}

fn shutdown_matching(include: impl Fn(u32) -> bool) {
    let registered = || -> Vec<u32> {
        active()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .copied()
            .filter(|pid| include(*pid))
            .collect()
    };
    #[cfg(unix)]
    for pid in registered() {
        unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    }
    #[cfg(windows)]
    {
        let callbacks: Vec<_> = active()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter_mut()
            .filter(|(pid, _)| include(**pid))
            .filter_map(|(_, child)| child.close_input.take())
            .collect();
        for close in callbacks {
            close();
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !registered().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let pids = registered();
    for pid in pids {
        #[cfg(unix)]
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
        #[cfg(windows)]
        {
            let mut c = Command::new("taskkill");
            c.args(["/PID", &pid.to_string(), "/T", "/F"]);
            use std::os::windows::process::CommandExt;
            c.creation_flags(CREATE_NO_WINDOW);
            let _ = c.status();
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while !registered().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[cfg(test)]
mod reservation_tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn shutdown_lets_a_windows_child_write_on_stdin_eof() {
        use std::process::Stdio;
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new("cmd.exe");
        cmd.current_dir(dir.path())
            .args(["/D", "/Q", "/C", "set /p answer= & echo saved>done.txt"])
            .stdin(Stdio::piped());
        isolate(&mut cmd);
        let mut child = spawn(&mut cmd).unwrap();
        let pid = child.id();
        let registration = register(pid);
        let (writes, requests) = async_channel::unbounded::<()>();
        registration.close_on_shutdown(&writes);
        mark_idle(pid, true);
        let waiter = std::thread::spawn(move || {
            let _registration = registration;
            requests.recv_blocking().unwrap_err();
            drop(child.stdin.take());
            child.wait().unwrap()
        });
        shutdown_matching(|id| id == pid);
        assert!(waiter.join().unwrap().success());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("done.txt"))
                .unwrap()
                .trim(),
            "saved"
        );
    }

    /// A worktree removal cannot slip in between a spawn and the child's
    /// registration, and a probe that runs outside worktrees reserves nothing.
    #[test]
    fn a_spawn_holds_its_folder_until_the_child_is_registered() {
        let temp = tempfile::tempdir().unwrap();
        let tree = temp.path().join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        let mut command = if cfg!(windows) {
            let mut command = Command::new("cmd.exe");
            command.args(["/D", "/C", "exit 0"]);
            command
        } else {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "exit 0"]);
            command
        };
        command.current_dir(&tree);
        isolate(&mut command);

        let mut child = spawn(&mut command).unwrap();
        assert_eq!(
            crate::worktree_management::reserve_removal(&tree).unwrap_err(),
            crate::worktree_management::BUSY
        );
        let registration = register(child.id());
        drop(crate::worktree_management::reserve_removal(&tree).unwrap());
        drop(registration);
        let _ = child.wait();

        let removal = crate::worktree_management::reserve_removal(&tree).unwrap();
        assert!(spawn(&mut command).is_err());
        let mut probe = spawn_outside_worktrees(&mut command).unwrap();
        let _ = probe.wait();
        drop(removal);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    fn spawn(script: &str) -> std::process::Child {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]).stdin(Stdio::piped());
        isolate(&mut command);
        command.spawn().unwrap()
    }
    #[test]
    // `retire_pid` reaps the child with waitpid.
    #[allow(clippy::zombie_processes)]
    fn retire_lets_a_child_finish_on_stdin_eof_before_any_signal() {
        let dir = std::env::temp_dir().join(format!("natsu-retire-{}", std::process::id()));
        let _ = std::fs::remove_file(&dir);
        // Exits 0 on EOF after a short write; a signal would skip the write.
        let mut child = spawn(&format!(
            "trap '' TERM; cat >/dev/null; sleep 0.2; echo saved > '{}'",
            dir.display()
        ));
        let pid = child.id();
        drop(child.stdin.take());
        let started = Instant::now();
        retire_pid(pid, || {});
        assert!(started.elapsed() < EXIT_GRACE);
        assert_eq!(std::fs::read_to_string(&dir).unwrap().trim(), "saved");
        let _ = std::fs::remove_file(&dir);
    }
    #[test]
    // `retire_pid` reaps the child with waitpid.
    #[allow(clippy::zombie_processes)]
    fn retire_escalates_when_a_child_ignores_stdin_and_sigterm() {
        let mut child = spawn("trap '' TERM; while :; do sleep 0.05; done");
        let pid = child.id();
        drop(child.stdin.take());
        let started = Instant::now();
        retire_pid(pid, || {});
        assert!(started.elapsed() >= EXIT_GRACE + TERM_GRACE - Duration::from_millis(100));
        // The group is sent SIGKILL as `retire_pid` returns; its other members
        // (the loop's `sleep`) can take a moment to exit and be reaped, longer
        // on a loaded CI runner.
        let deadline = Instant::now() + Duration::from_secs(2);
        while unsafe { libc::kill(-(pid as i32), 0) } == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(unsafe { libc::kill(-(pid as i32), 0) }, -1);
    }
    #[test]
    fn provider_child_does_not_inherit_executor_signal_mask() {
        const CHILD: &str = "NATSU_SIGNAL_REGRESSION_CHILD";
        unsafe {
            let mut mask = std::mem::zeroed();
            libc::pthread_sigmask(libc::SIG_SETMASK, std::ptr::null(), &mut mask);
            if std::env::var_os(CHILD).is_some() {
                assert_eq!(libc::sigismember(&mask, libc::SIGCHLD), 0);
                return;
            }
            let mut blocked = std::mem::zeroed();
            libc::sigemptyset(&mut blocked);
            libc::sigaddset(&mut blocked, libc::SIGCHLD);
            assert_eq!(
                libc::pthread_sigmask(libc::SIG_BLOCK, &blocked, std::ptr::null_mut()),
                0
            );
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "process::tests::provider_child_does_not_inherit_executor_signal_mask",
                    "--nocapture",
                ])
                .env(CHILD, "1");
            isolate(&mut command);
            let result = command.output();
            libc::pthread_sigmask(libc::SIG_SETMASK, &mask, std::ptr::null_mut());
            let output = result.unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn background_children_keep_piped_output_and_exit_status() {
        let mut command = Command::new("cmd.exe");
        command.args(["/D", "/C", "(echo stdout)&(echo stderr 1>&2)&exit /b 7"]);
        configure_child(&mut command);

        let output = command.output().expect("background command should run");
        assert_eq!(output.status.code(), Some(7));
        assert!(String::from_utf8_lossy(&output.stdout).contains("stdout"));
        assert!(String::from_utf8_lossy(&output.stderr).contains("stderr"));
    }

    #[test]
    fn spawned_children_join_the_kill_on_close_job_and_still_run() {
        let mut command = Command::new("cmd.exe");
        command
            .args(["/D", "/C", "echo ready& ping -n 30 127.0.0.1 >nul"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        isolate(&mut command);
        let mut child = spawn(&mut command).expect("the child starts");
        assert!(job::contains(&child), "the child is not in the job");
        // It was resumed, not left suspended: its output arrives.
        let mut line = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(child.stdout.take().unwrap()),
            &mut line,
        )
        .unwrap();
        assert!(line.contains("ready"), "{line:?}");
        terminate(&mut child);
    }
}
