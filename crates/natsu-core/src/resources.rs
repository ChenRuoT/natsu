//! System pressure and the processes Natsu owns, extracted from
//! src-tauri/src/resources.rs and resourcePressure.ts.
use crate::process::{self, Agent};
use std::collections::{HashMap, HashSet};
#[cfg(not(windows))]
use std::process::Command;
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn mach_host_self() -> u32;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryUsage {
    pub physical_percent: Option<u32>,
    pub commit_percent: Option<u32>,
    /// On macOS use the kernel's pressure signal, not an inferred RAM ratio.
    pub kernel_pressure: Option<u32>,
}

impl MemoryUsage {
    /// The same 1 / 2 / 4 levels macOS reports: normal, warning, critical.
    pub fn pressure(self) -> Option<u32> {
        let load = self.physical_percent.max(self.commit_percent);
        self.kernel_pressure.or_else(|| {
            load.map(|percent| match percent {
                0..=89 => 1,
                90..=94 => 2,
                _ => 4,
            })
        })
    }
}

#[cfg(any(windows, target_os = "linux", test))]
fn percent(used: u64, limit: u64) -> Option<u32> {
    (limit > 0).then(|| ((used as u128 * 100 / limit as u128).min(100)) as u32)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Usage {
    pub cpu_percent: Option<f64>,
    pub memory: MemoryUsage,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Sample {
    pub usage: Usage,
    /// The share of the last interval the UI thread spent late.
    pub stall_share: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Cpu,
    Memory,
    Stalls,
}
impl Reason {
    pub fn label(self) -> &'static str {
        match self {
            Reason::Cpu => "High CPU usage",
            Reason::Memory => "Low available memory",
            Reason::Stalls => "Slow response",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pressure {
    pub active: bool,
    high: u32,
    low: u32,
    last_notice: Option<Instant>,
    pub reasons: Vec<Reason>,
}
impl Pressure {
    /// Three high samples to enter, six healthy samples to recover, 60s cooldown.
    pub fn sample(&mut self, sample: Sample, now: Instant) {
        let cpu = sample.usage.cpu_percent.unwrap_or(0.);
        let memory = sample.usage.memory.pressure().unwrap_or(0);
        let reasons: Vec<_> = [
            (cpu >= 85.).then_some(Reason::Cpu),
            (memory >= 2).then_some(Reason::Memory),
            (sample.stall_share >= 0.1).then_some(Reason::Stalls),
        ]
        .into_iter()
        .flatten()
        .collect();
        let healthy = cpu < 65. && memory < 2 && sample.stall_share < 0.03;
        self.high = if reasons.is_empty() { 0 } else { self.high + 1 };
        self.low = if healthy { self.low + 1 } else { 0 };
        let cooled = self
            .last_notice
            .is_none_or(|at| now.duration_since(at) >= Duration::from_secs(60));
        if !self.active && self.high >= 3 && cooled {
            self.active = true;
            self.last_notice = Some(now);
            self.reasons = reasons;
        } else if self.active && self.low >= 6 {
            self.active = false;
            self.high = 0;
            self.reasons.clear();
        } else if self.active && !reasons.is_empty() {
            self.reasons = reasons;
        }
    }
    /// A hidden window's timers stall by design; start counting afresh.
    pub fn pause(&mut self) {
        self.high = 0;
        self.low = 0;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OwnedProcess {
    pub pid: u32,
    pub identity: String,
    pub session: i64,
    pub command: String,
    pub cpu_percent: f64,
    pub memory_bytes: u64,
    /// The provider process itself, rather than a tool it started.
    pub agent: bool,
}

#[derive(Clone)]
struct Process {
    pid: u32,
    parent: u32,
    command: String,
    cpu: f64,
    memory: u64,
}

/// Kernel process birth time prevents PID reuse from authorizing a stop.
#[cfg(target_os = "macos")]
pub fn identity(pid: u32) -> Option<String> {
    unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = std::mem::size_of_val(&info) as i32;
        if libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTBSDINFO,
            0,
            &mut info as *mut _ as *mut _,
            size,
        ) != size
        {
            return None;
        }
        Some(format!(
            "{}:{}:{}",
            pid, info.pbi_start_tvsec, info.pbi_start_tvusec
        ))
    }
}
#[cfg(windows)]
pub fn identity(pid: u32) -> Option<String> {
    win::identity(pid)
}
#[cfg(not(any(target_os = "macos", windows)))]
pub fn identity(_pid: u32) -> Option<String> {
    None
}

/// System CPU since the previous call, and the kernel's memory pressure level.
pub fn usage() -> Usage {
    #[cfg(target_os = "macos")]
    unsafe {
        use std::sync::{Mutex, OnceLock};
        static CPU: Mutex<Option<[u32; 4]>> = Mutex::new(None);
        static HOST: OnceLock<u32> = OnceLock::new();
        let host = *HOST.get_or_init(|| mach_host_self());
        let mut ticks = [0u32; 4];
        let mut count = 4;
        let mut cpu_percent = None;
        if libc::host_statistics(
            host,
            libc::HOST_CPU_LOAD_INFO,
            ticks.as_mut_ptr() as *mut i32,
            &mut count,
        ) == 0
        {
            let mut previous = CPU.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(before) = *previous {
                let delta: Vec<u64> = ticks
                    .iter()
                    .zip(before)
                    .map(|(now, old)| now.wrapping_sub(old) as u64)
                    .collect();
                let total: u64 = delta.iter().sum();
                if total > 0 {
                    cpu_percent = Some(100.0 * (total - delta[2]) as f64 / total as f64);
                }
            }
            *previous = Some(ticks);
        }
        Usage {
            cpu_percent,
            memory: memory_usage(),
        }
    }
    #[cfg(windows)]
    {
        win::usage()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    Usage {
        cpu_percent: None,
        memory: memory_usage(),
    }
}

/// A read for the Swarm meter must not reset the CPU sampler's baseline.
pub fn memory_usage() -> MemoryUsage {
    #[cfg(windows)]
    {
        win::memory_usage()
    }
    #[cfg(target_os = "macos")]
    unsafe {
        let mut pressure: u32 = 0;
        let mut length = std::mem::size_of_val(&pressure);
        let ok = libc::sysctlbyname(
            c"kern.memorystatus_vm_pressure_level".as_ptr(),
            &mut pressure as *mut _ as *mut _,
            &mut length,
            std::ptr::null_mut(),
            0,
        ) == 0;
        MemoryUsage {
            kernel_pressure: ok.then_some(pressure),
            ..Default::default()
        }
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/meminfo")
            .map(|text| linux_memory_usage(&text))
            .unwrap_or_default()
    }
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    MemoryUsage::default()
}

#[cfg(any(target_os = "linux", test))]
fn linux_memory_usage(text: &str) -> MemoryUsage {
    let read = |name: &str| -> Option<u64> {
        text.lines()
            .find_map(|line| line.strip_prefix(name))?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    };
    let physical_percent = read("MemTotal:")
        .zip(read("MemAvailable:"))
        .and_then(|(total, available)| percent(total.saturating_sub(available), total));
    MemoryUsage {
        physical_percent,
        ..Default::default()
    }
}

/// Executable names of the live descendants of `root`, nearest first, so the
/// last one is the deepest. A terminal's foreground program is the process its
/// shell is waiting on. Windows only: Unix asks the pty for its foreground
/// process group instead.
#[cfg(windows)]
pub fn descendant_names(root: u32) -> Vec<String> {
    let all = win::tree();
    let mut seen = HashSet::from([root]);
    let mut frontier = vec![root];
    let mut names = Vec::new();
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for parent in frontier {
            for (pid, ppid, name) in &all {
                // A PID can outlive its parent and be reused; the process
                // list has no creation times, so the walk is bounded by
                // `seen` and only trusted for display.
                if *ppid == parent && seen.insert(*pid) {
                    names.push(name.clone());
                    next.push(*pid);
                }
            }
        }
        frontier = next;
    }
    names
}

#[cfg(windows)]
fn process_snapshot() -> Result<HashMap<u32, Process>, String> {
    win::snapshot()
}

#[cfg(not(windows))]
fn process_snapshot() -> Result<HashMap<u32, Process>, String> {
    let output = Command::new("/bin/ps")
        .env("LC_ALL", "C")
        .args(["-axww", "-o", "pid=,ppid=,%cpu=,rss=,command="])
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err("Could not read process usage".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(parse_process)
        .map(|process| (process.pid, process))
        .collect())
}

#[cfg(any(not(windows), test))]
fn parse_process(line: &str) -> Option<Process> {
    let mut fields = line.split_whitespace();
    Some(Process {
        pid: fields.next()?.parse().ok()?,
        parent: fields.next()?.parse().ok()?,
        cpu: fields.next()?.parse().ok()?,
        memory: fields.next()?.parse::<u64>().ok()?.saturating_mul(1024),
        command: fields.collect::<Vec<_>>().join(" "),
    })
}

fn owner<'a>(pid: u32, processes: &HashMap<u32, Process>, roots: &'a [Agent]) -> Option<&'a Agent> {
    let mut seen = HashSet::new();
    let mut current = pid;
    while current > 1 && seen.insert(current) {
        if let Some(root) = roots
            .iter()
            .find(|root| root.pid == current && root.identity.is_some())
        {
            return Some(root);
        }
        current = processes.get(&current)?.parent;
    }
    None
}

fn verified(roots: Vec<Agent>) -> Vec<Agent> {
    roots
        .into_iter()
        .filter(|root| root.identity.is_some() && identity(root.pid) == root.identity)
        .collect()
}

fn verified_roots() -> Vec<Agent> {
    verified(process::agents())
}

#[derive(Default)]
pub struct RunningWork {
    pub active: Vec<OwnedProcess>,
    /// Idle clients are informational only; they must not target a new turn.
    pub parked: Vec<OwnedProcess>,
}

pub fn running_work() -> Result<RunningWork, String> {
    let (active, parked) = process::provider_inventory();
    let (active, parked) = (verified(active), verified(parked));
    if active.is_empty() && parked.is_empty() {
        return Ok(RunningWork::default());
    }
    let processes = process_snapshot()?;
    let parked = parked
        .iter()
        .filter_map(|agent| {
            let process = processes.get(&agent.pid)?;
            Some(OwnedProcess {
                pid: agent.pid,
                identity: agent.identity.clone()?,
                session: agent.session,
                command: process.command.clone(),
                cpu_percent: process.cpu,
                memory_bytes: process.memory,
                agent: true,
            })
        })
        .collect();
    Ok(RunningWork {
        active: owned(&processes, &active, identity),
        parked,
    })
}

/// Every live provider process and its descendants, busiest first. Blocking.
pub fn processes() -> Result<Vec<OwnedProcess>, String> {
    Ok(running_work()?.active)
}

fn owned(
    processes: &HashMap<u32, Process>,
    roots: &[Agent],
    identity: impl Fn(u32) -> Option<String>,
) -> Vec<OwnedProcess> {
    let mut owned: Vec<OwnedProcess> = processes
        .values()
        .filter_map(|process| {
            let root = owner(process.pid, processes, roots)?;
            Some(OwnedProcess {
                pid: process.pid,
                identity: identity(process.pid)?,
                session: root.session,
                command: process.command.clone(),
                cpu_percent: process.cpu,
                memory_bytes: process.memory,
                agent: process.pid == root.pid,
            })
        })
        .collect();
    owned.sort_by(|a, b| {
        b.cpu_percent
            .total_cmp(&a.cpu_percent)
            .then(b.memory_bytes.cmp(&a.memory_bytes))
    });
    owned
}

fn validate_tool<'a>(
    pid: u32,
    stamp: &str,
    processes: &HashMap<u32, Process>,
    roots: &'a [Agent],
) -> Result<&'a Agent, String> {
    let root = owner(pid, processes, roots).ok_or("This process is no longer owned by Natsu")?;
    if identity(root.pid) != root.identity {
        return Err("The owning agent has exited or changed".into());
    }
    if root.pid == pid {
        return Err("Use Stop agent for the agent process".into());
    }
    if identity(pid).as_deref() != Some(stamp) {
        return Err("This process has exited or changed; refresh the list".into());
    }
    if !live_descendant(pid, root.pid, root.identity.as_deref().unwrap_or_default()) {
        return Err("This process is no longer owned by Natsu".into());
    }
    Ok(root)
}

// A ps snapshot is for display, not authority to signal a PID. Walk current
// kernel parent links as well, so a reused descendant PID cannot be targeted.
#[cfg(target_os = "macos")]
fn live_descendant(pid: u32, ancestor: u32, stamp: &str) -> bool {
    let mut current = pid;
    let mut seen = HashSet::new();
    while current > 1 && seen.insert(current) {
        if current == ancestor {
            return identity(ancestor).as_deref() == Some(stamp);
        }
        unsafe {
            let mut info: libc::proc_bsdinfo = std::mem::zeroed();
            let size = std::mem::size_of_val(&info) as i32;
            if libc::proc_pidinfo(
                current as i32,
                libc::PROC_PIDTBSDINFO,
                0,
                &mut info as *mut _ as *mut _,
                size,
            ) != size
            {
                return false;
            }
            current = info.pbi_ppid;
        }
    }
    false
}
#[cfg(windows)]
fn live_descendant(pid: u32, ancestor: u32, stamp: &str) -> bool {
    // Parent links from a snapshot taken now, not the one the list was built
    // from: a reused PID must not inherit another process's place in the tree.
    let Ok(now) = win::snapshot() else {
        return false;
    };
    let mut current = pid;
    let mut seen = HashSet::new();
    while current > 1 && seen.insert(current) {
        if current == ancestor {
            return identity(ancestor).as_deref() == Some(stamp);
        }
        match now.get(&current) {
            Some(process) => current = process.parent,
            None => return false,
        }
    }
    false
}
#[cfg(not(any(target_os = "macos", windows)))]
fn live_descendant(_pid: u32, _ancestor: u32, _stamp: &str) -> bool {
    false
}

/// Called only by the user's Stop action for a build or tool, never by
/// pressure detection. The agent keeps running. Blocking.
pub fn stop_tool(pid: u32, stamp: &str) -> Result<(), String> {
    stop_tool_in(pid, stamp, &verified_roots())
}

fn stop_tool_in(pid: u32, stamp: &str, roots: &[Agent]) -> Result<(), String> {
    let processes = process_snapshot()?;
    let root = validate_tool(pid, stamp, &processes, roots)?;
    let mut subtree = HashSet::from([pid]);
    loop {
        let before = subtree.len();
        for process in processes.values() {
            if subtree.contains(&process.parent)
                && owner(process.pid, &processes, roots).is_some_and(|entry| entry.pid == root.pid)
                && process.pid != root.pid
            {
                subtree.insert(process.pid);
            }
        }
        if before == subtree.len() {
            break;
        }
    }
    let targets: Vec<_> = subtree
        .into_iter()
        .filter_map(|candidate| {
            let birth = identity(candidate)?;
            if !live_descendant(candidate, pid, stamp)
                || identity(candidate).as_ref() != Some(&birth)
            {
                return None;
            }
            Some((candidate, birth))
        })
        .collect();
    #[cfg(unix)]
    for (pid, stamp) in &targets {
        if identity(*pid).as_ref() == Some(stamp) {
            unsafe {
                libc::kill(*pid as i32, libc::SIGTERM);
            }
        }
    }
    // Escalation belongs to this explicit stop request; recheck birth times.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(2));
        #[cfg(not(any(unix, windows)))]
        let _ = targets;
        #[cfg(unix)]
        for (pid, stamp) in targets {
            if identity(pid).as_ref() == Some(&stamp) {
                unsafe {
                    libc::kill(pid as i32, libc::SIGKILL);
                }
            }
        }
        // Windows has no polite signal for a console tool; end it, the same
        // birth-time check guarding against a reused PID.
        #[cfg(windows)]
        for (pid, stamp) in targets {
            if identity(pid).as_ref() == Some(&stamp) {
                win::terminate(pid);
            }
        }
    });
    Ok(())
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        ProcessStatus::{
            GetPerformanceInfo, GetProcessMemoryInfo, PERFORMANCE_INFORMATION,
            PROCESS_MEMORY_COUNTERS,
        },
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::{
            GetProcessTimes, GetSystemTimes, OpenProcess, TerminateProcess,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
        },
    };

    fn open(pid: u32, access: u32) -> Option<OwnedHandle> {
        let raw = unsafe { OpenProcess(access, 0, pid) };
        (!raw.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(raw) })
    }

    fn ticks(time: FILETIME) -> u64 {
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
    }

    /// The process's creation time (100 ns ticks) and its CPU time so far.
    fn times(handle: &OwnedHandle) -> Option<(u64, u64)> {
        let mut creation: FILETIME = unsafe { std::mem::zeroed() };
        let mut exit = creation;
        let mut kernel = creation;
        let mut user = creation;
        let ok = unsafe {
            GetProcessTimes(
                handle.as_raw_handle(),
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        };
        (ok != 0).then(|| (ticks(creation), ticks(kernel) + ticks(user)))
    }

    /// Creation time keeps a reused PID from authorizing a stop.
    pub(super) fn identity(pid: u32) -> Option<String> {
        let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let (created, _) = times(&handle)?;
        Some(format!("{pid}:{created}"))
    }

    pub(super) fn terminate(pid: u32) {
        if let Some(handle) = open(pid, PROCESS_TERMINATE) {
            unsafe { TerminateProcess(handle.as_raw_handle(), 1) };
        }
    }

    /// System CPU since the previous call, and the memory load as the same
    /// 1 / 2 / 4 levels macOS reports: normal, warning, critical.
    pub(super) fn usage() -> Usage {
        static PREVIOUS: Mutex<Option<(u64, u64, u64)>> = Mutex::new(None);
        let mut idle: FILETIME = unsafe { std::mem::zeroed() };
        let mut kernel = idle;
        let mut user = idle;
        let mut cpu_percent = None;
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0 {
            // Kernel time includes idle time.
            let now = (ticks(idle), ticks(kernel), ticks(user));
            let mut previous = PREVIOUS.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(before) = *previous {
                let idle = now.0.wrapping_sub(before.0);
                let total = now.1.wrapping_sub(before.1) + now.2.wrapping_sub(before.2);
                if total > 0 {
                    cpu_percent = Some(100.0 * total.saturating_sub(idle) as f64 / total as f64);
                }
            }
            *previous = Some(now);
        }
        Usage {
            cpu_percent,
            memory: memory_usage(),
        }
    }

    pub(super) fn memory_usage() -> MemoryUsage {
        let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        let physical_percent = (unsafe { GlobalMemoryStatusEx(&mut status) } != 0)
            .then_some(status.dwMemoryLoad.min(100));

        // MEMORYSTATUSEX's page-file fields can be process-limited. The
        // performance counters give system-wide commit and limit in pages.
        let mut perf: PERFORMANCE_INFORMATION = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32;
        let commit_percent = if unsafe { GetPerformanceInfo(&mut perf, size) } != 0 {
            percent(perf.CommitTotal as u64, perf.CommitLimit as u64)
        } else {
            None
        };
        MemoryUsage {
            physical_percent,
            commit_percent,
            kernel_pressure: None,
        }
    }

    /// Every process as (pid, parent, executable name), from the process
    /// list alone: cheap enough to poll every second.
    pub(super) fn tree() -> Vec<(u32, u32, String)> {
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
            found.push((
                entry.th32ProcessID,
                entry.th32ParentProcessID,
                String::from_utf16_lossy(&entry.szExeFile[..end]),
            ));
            more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
        }
        found
    }

    /// Every process, with its parent, working set and CPU since the last
    /// snapshot. The command is the executable's name: the full command line
    /// lives in another process's memory.
    pub(super) fn snapshot() -> Result<HashMap<u32, Process>, String> {
        static PREVIOUS: Mutex<Option<(Instant, HashMap<u32, u64>)>> = Mutex::new(None);
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if raw as isize == -1 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let now = Instant::now();
        let mut previous = PREVIOUS.lock().unwrap_or_else(|error| error.into_inner());
        let elapsed = previous
            .as_ref()
            .map(|(at, _)| now.duration_since(*at).as_secs_f64());
        let mut cpu_times = HashMap::new();
        let mut processes = HashMap::new();
        let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
        while more != 0 {
            let pid = entry.th32ProcessID;
            let name_end = entry
                .szExeFile
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(entry.szExeFile.len());
            let command = String::from_utf16_lossy(&entry.szExeFile[..name_end]);
            let (mut cpu, mut memory) = (0.0, 0);
            let handle = if pid != 0 {
                open(pid, PROCESS_QUERY_LIMITED_INFORMATION)
            } else {
                None
            };
            if let Some(handle) = handle {
                if let Some((_, used)) = times(&handle) {
                    cpu_times.insert(pid, used);
                    // 100 ns ticks of CPU time over wall time, as a share of
                    // one core, the way `ps` reports it.
                    let then = previous.as_ref().and_then(|(_, before)| before.get(&pid));
                    if let (Some(elapsed), Some(then)) = (elapsed, then) {
                        if elapsed > 0.0 {
                            cpu = used.saturating_sub(*then) as f64 / 1e7 / elapsed * 100.0;
                        }
                    }
                }
                let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
                counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                let got = unsafe {
                    GetProcessMemoryInfo(handle.as_raw_handle(), &mut counters, counters.cb)
                };
                if got != 0 {
                    memory = counters.WorkingSetSize as u64;
                }
            }
            processes.insert(
                pid,
                Process {
                    pid,
                    parent: entry.th32ParentProcessID,
                    command,
                    cpu,
                    memory,
                },
            );
            more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
        }
        *previous = Some((now, cpu_times));
        Ok(processes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn high() -> Sample {
        Sample {
            usage: Usage {
                cpu_percent: Some(95.),
                memory: MemoryUsage {
                    physical_percent: Some(60),
                    ..Default::default()
                },
            },
            stall_share: 0.,
        }
    }

    #[test]
    fn memory_pressure_uses_either_limit_and_handles_missing_and_overflowing_counters() {
        assert_eq!(percent(u64::MAX, u64::MAX), Some(100));
        assert_eq!(percent(21, 20), Some(100));
        assert_eq!(percent(15, 0), None);
        for (ram, commit, level) in [
            (Some(89), Some(89), Some(1)),
            (Some(60), Some(90), Some(2)),
            (Some(94), Some(10), Some(2)),
            (Some(95), None, Some(4)),
            (None, Some(96), Some(4)),
            (None, None, None),
        ] {
            assert_eq!(
                MemoryUsage {
                    physical_percent: ram,
                    commit_percent: commit,
                    kernel_pressure: None
                }
                .pressure(),
                level
            );
        }
        let linux = linux_memory_usage("MemTotal: 1000 kB\nMemFree: 1 kB\nMemAvailable: 350 kB\n");
        assert_eq!(linux.physical_percent, Some(65));
        assert_eq!(linux_memory_usage("MemTotal: 5 kB").pressure(), None);
    }

    #[test]
    fn pressure_needs_three_high_samples_six_healthy_and_a_cooldown() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut pressure = Pressure::default();
        pressure.sample(high(), at(0));
        pressure.sample(high(), at(3));
        assert!(!pressure.active);
        pressure.sample(high(), at(6));
        assert!(pressure.active);
        assert_eq!(pressure.reasons, [Reason::Cpu]);
        // In between, neither high nor healthy: the notice stays.
        let middling = Sample {
            usage: Usage {
                cpu_percent: Some(70.),
                memory: MemoryUsage::default(),
            },
            stall_share: 0.,
        };
        pressure.sample(middling, at(9));
        assert!(pressure.active);
        for s in 0..6 {
            pressure.sample(Sample::default(), at(12 + s * 3));
        }
        assert!(!pressure.active);
        assert!(pressure.reasons.is_empty());
        // Within the 60s cooldown, saturation does not raise it again.
        for s in 0..3 {
            pressure.sample(high(), at(30 + s * 3));
        }
        assert!(!pressure.active);
        pressure.sample(high(), at(66));
        assert!(pressure.active);
    }

    #[test]
    fn ancestry_never_includes_unrelated_or_ancestor_processes() {
        let rows = [
            "10 1 0.0 100 agent",
            "11 10 120.0 2048 cargo build",
            "12 11 100.0 4096 rustc module.rs",
            "20 1 10.0 100 unrelated",
        ];
        let processes = rows
            .iter()
            .filter_map(|row| parse_process(row))
            .map(|row| (row.pid, row))
            .collect();
        let roots = [Agent {
            session: 7,
            pid: 10,
            identity: Some("10:1:1".into()),
        }];
        assert_eq!(owner(12, &processes, &roots).unwrap().session, 7);
        assert!(owner(20, &processes, &roots).is_none());
        assert!(owner(1, &processes, &roots).is_none());
        assert!(validate_tool(10, "10:1:1", &processes, &roots).is_err());
        assert!(validate_tool(12, "stale", &processes, &roots).is_err());
        let listed = owned(&processes, &roots, |pid| Some(pid.to_string()));
        assert_eq!(
            listed.iter().map(|p| (p.pid, p.agent)).collect::<Vec<_>>(),
            [(11, false), (12, false), (10, true)]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn stopping_a_tool_preserves_its_agent_and_sibling() {
        struct Child(std::process::Child);
        impl Drop for Child {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let root_pid = std::process::id();
        let root = Agent {
            session: 1,
            pid: root_pid,
            identity: identity(root_pid),
        };
        let mut tool = Child(Command::new("/bin/sleep").arg("30").spawn().unwrap());
        let mut sibling = Child(Command::new("/bin/sleep").arg("30").spawn().unwrap());
        let pid = tool.0.id();
        let stamp = identity(pid).unwrap();
        assert!(stop_tool_in(pid, "stale identity", std::slice::from_ref(&root)).is_err());
        assert!(tool.0.try_wait().unwrap().is_none());
        stop_tool_in(pid, &stamp, std::slice::from_ref(&root)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while tool.0.try_wait().unwrap().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(tool.0.try_wait().unwrap().is_some());
        assert!(sibling.0.try_wait().unwrap().is_none());
        assert_eq!(identity(root_pid), root.identity);
    }

    #[cfg(unix)]
    #[test]
    fn owned_children_are_listed_under_their_session() {
        let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let registration = process::owned_by(42, || process::register(child.id()));
        let agents = process::agents();
        let mine = agents.iter().find(|a| a.pid == child.id()).unwrap();
        assert_eq!(mine.session, 42);
        drop(registration);
        assert!(process::agents().iter().all(|a| a.pid != child.id()));
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn parked_provider_is_visible_but_not_a_stop_target_and_can_resume_for_another_session() {
        let mut child = std::process::Command::new("more.com")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let registration = process::owned_by(42, || process::register(pid));
        process::mark_idle(pid, true);
        let parked = running_work().unwrap();
        assert!(parked.active.iter().all(|row| row.pid != pid));
        let idle = parked.parked.iter().find(|row| row.pid == pid).unwrap();
        assert_eq!(idle.session, 42);
        assert!(validate_tool(
            pid,
            &idle.identity,
            &process_snapshot().unwrap(),
            &verified_roots()
        )
        .is_err());
        process::owned_by(84, || process::mark_idle(pid, false));
        let resumed = running_work().unwrap();
        assert!(resumed.parked.iter().all(|row| row.pid != pid));
        assert!(resumed
            .active
            .iter()
            .any(|row| row.pid == pid && row.session == 84));
        drop(registration);
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn usage_reports_memory_pressure_and_cpu_after_two_samples() {
        let first = usage();
        assert!(first.memory.physical_percent.is_some_and(|p| p <= 100));
        assert!(first.memory.commit_percent.is_some_and(|p| p <= 100));
        assert!(
            matches!(first.memory.pressure(), Some(1 | 2 | 4)),
            "{first:?}"
        );
        std::thread::sleep(Duration::from_millis(100));
        let second = usage();
        let cpu = second.cpu_percent.expect("a second sample has a CPU share");
        assert!((0.0..=100.0).contains(&cpu), "{cpu}");
    }

    #[test]
    fn a_process_is_identified_by_its_creation_time_and_found_in_the_snapshot() {
        let pid = std::process::id();
        let identity = identity(pid).expect("our own identity");
        assert!(identity.starts_with(&format!("{pid}:")), "{identity}");
        let snapshot = process_snapshot().expect("a process snapshot");
        let me = snapshot.get(&pid).expect("this process is listed");
        assert!(me.memory > 0);
        assert!(snapshot.contains_key(&me.parent) || me.parent == 0);
        assert!(
            me.command.to_ascii_lowercase().ends_with(".exe"),
            "{}",
            me.command
        );
    }
}

#[cfg(all(test, windows))]
mod descendant_tests {
    use super::*;

    #[test]
    fn a_running_child_is_listed_under_its_parent() {
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "more.com >nul"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        // more waits for EOF, so both generations exit cleanly at the end.
        let mut names = Vec::new();
        for _ in 0..50 {
            names = descendant_names(std::process::id());
            if names
                .iter()
                .any(|name| name.eq_ignore_ascii_case("more.com"))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        assert!(
            names
                .iter()
                .any(|name| name.eq_ignore_ascii_case("cmd.exe")),
            "{names:?}"
        );
        assert!(
            names
                .iter()
                .any(|name| name.eq_ignore_ascii_case("more.com")),
            "{names:?}"
        );
    }
}
