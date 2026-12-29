//! A memory readout for profiling: launched with `NATSU_MEMORY_LOG=<file>`,
//! the app appends its footprint and GPU usage to that file every 10 seconds.
//! `NATSU_MEMORY_LOG=1` writes `memory.log` in the app's log directory (see
//! `app_log::log_dir`).
//! `open --env NATSU_MEMORY_LOG=/tmp/natsu-memory.log "Natsu Native.app"`
//! `$env:NATSU_MEMORY_LOG=1; natsu-gpui.exe` (Windows)
//!
//! What each platform reports:
//! - macOS: the footprint Activity Monitor shows, plus the Metal renderer's
//!   own accounting (instance buffers, effect textures, atlases, trims).
//! - Windows: `private` (commit charge) and `ws`/`peak_ws` (working set,
//!   shared pages included); Task Manager's Memory column is the private
//!   working set, which psapi does not report. `gpu_local`/`gpu_shared` are this process's
//!   dedicated and shared video memory as DXGI accounts it, summed over
//!   adapters. The DirectX renderer keeps no atlas statistics of its own.
//! - Linux: resident and anonymous resident memory from `/proc/self/status`.
use gpui::App;
use std::{
    io::Write,
    path::PathBuf,
    sync::{LazyLock, Mutex},
    time::Duration,
};

const PERIOD: Duration = Duration::from_secs(10);

static ACTIVE_PATH: LazyLock<Mutex<Option<PathBuf>>> = LazyLock::new(|| Mutex::new(None));

/// Returns the active memory log file path if memory logging is running.
pub(crate) fn active_path() -> Option<PathBuf> {
    ACTIVE_PATH.lock().ok().and_then(|guard| guard.clone())
}

/// Captures a single on-demand memory readout line for Settings → Diagnostics.
pub(crate) fn snapshot_line() -> String {
    format!("{} {}", chrono::Local::now().format("%H:%M:%S"), sample())
}

pub(crate) fn start(cx: &mut App) {
    let Some(path) = crate::app_log::diagnostics_path("NATSU_MEMORY_LOG", "memory") else {
        return;
    };
    spawn_with_path(path, cx);
}

/// Enables periodic memory logging on demand for the current session.
pub(crate) fn enable_now(cx: &mut App) -> Option<PathBuf> {
    if let Some(existing) = active_path() {
        return Some(existing);
    }
    let dir = crate::app_log::log_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(crate::app_log::file_name("memory"));
    spawn_with_path(path.clone(), cx);
    Some(path)
}

fn spawn_with_path(path: PathBuf, cx: &mut App) {
    if let Ok(mut guard) = ACTIVE_PATH.lock() {
        if guard.is_some() {
            return;
        }
        *guard = Some(path.clone());
    }
    let executor = cx.background_executor().clone();
    cx.background_executor()
        .spawn(async move {
            loop {
                let line = snapshot_line();
                if let Ok(mut file) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                {
                    let _ = writeln!(file, "{line}");
                }
                executor.timer(PERIOD).await;
            }
        })
        .detach();
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / (1024. * 1024.)
}

#[cfg(target_os = "macos")]
fn sample() -> String {
    let gpu = gpui_apple::metal_renderer::gpu_memory();
    format!(
        "footprint={:.1}MB gpu={:.1}MB instance_buffer={:.1}MB effect_textures={:.1}MB \
         windows={} drawables={:.1}MP atlas_mono={:.1}MB atlas_poly={:.1}MB atlas_textures={} \
         glyphs={:.1}MB svgs={:.1}MB images={:.1}MB trims={}",
        mb(footprint()),
        mb(gpu.allocated),
        mb(gpu.instance_buffer),
        mb(gpu.scratch),
        gpu.renderers,
        gpu.drawable_pixels as f64 / 1e6,
        mb(gpu.atlas.monochrome),
        mb(gpu.atlas.polychrome),
        gpu.atlas.textures,
        mb(gpu.atlas.glyph_tiles),
        mb(gpu.atlas.svg_tiles),
        mb(gpu.atlas.image_tiles),
        gpu.trims,
    )
}

/// What Activity Monitor shows as Memory.
#[cfg(target_os = "macos")]
fn footprint() -> u64 {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    // SAFETY: the buffer is a rusage_info_v2, the flavor this call fills.
    let status = unsafe {
        libc::proc_pid_rusage(
            std::process::id() as i32,
            libc::RUSAGE_INFO_V2,
            info.as_mut_ptr().cast(),
        )
    };
    if status == 0 {
        // SAFETY: a successful call initialized the whole struct.
        unsafe { info.assume_init() }.ri_phys_footprint
    } else {
        0
    }
}

#[cfg(windows)]
fn sample() -> String {
    let (private, working_set, peak_working_set) = process_memory();
    let gpu = video_memory();
    format!(
        "private={:.1}MB ws={:.1}MB peak_ws={:.1}MB gpu_local={:.1}MB gpu_shared={:.1}MB",
        mb(private),
        mb(working_set),
        mb(peak_working_set),
        mb(gpu.0),
        mb(gpu.1),
    )
}

/// Commit charge, working set and peak working set, in bytes.
#[cfg(windows)]
fn process_memory() -> (u64, u64, u64) {
    use windows_sys::Win32::System::{
        ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
        },
        Threading::GetCurrentProcess,
    };
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // SAFETY: GetCurrentProcess is a pseudo handle that needs no closing, and
    // `cb` tells the call the buffer is the larger _EX struct.
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
    };
    if ok == 0 {
        return (0, 0, 0);
    }
    (
        counters.PrivateUsage as u64,
        counters.WorkingSetSize as u64,
        counters.PeakWorkingSetSize as u64,
    )
}

/// This process's dedicated (local) and shared (non-local) video memory,
/// summed over the hardware adapters. DXGI reports per-process usage on any
/// adapter, so this needs no handle on the renderer's device.
#[cfg(windows)]
fn video_memory() -> (u64, u64) {
    use windows::{
        Win32::Graphics::Dxgi::{
            CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_MEMORY_SEGMENT_GROUP,
            DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,
            DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3, IDXGIFactory1,
        },
        core::Interface,
    };
    // SAFETY: plain COM calls on interfaces this function owns; every out
    // pointer is a live local.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return (0, 0);
        };
        let usage = |adapter: &IDXGIAdapter3, group: DXGI_MEMORY_SEGMENT_GROUP| {
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            adapter
                .QueryVideoMemoryInfo(0, group, &mut info)
                .map_or(0, |()| info.CurrentUsage)
        };
        let (mut local, mut shared) = (0, 0);
        let mut index = 0;
        while let Ok(adapter) = factory.EnumAdapters1(index) {
            index += 1;
            let software = adapter
                .GetDesc1()
                .is_ok_and(|desc| desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0);
            let Ok(adapter) = adapter.cast::<IDXGIAdapter3>() else {
                continue;
            };
            if software {
                continue;
            }
            local += usage(&adapter, DXGI_MEMORY_SEGMENT_GROUP_LOCAL);
            shared += usage(&adapter, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL);
        }
        (local, shared)
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn sample() -> String {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = |key: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .and_then(|rest| {
                rest.trim()
                    .trim_end_matches("kB")
                    .trim()
                    .parse::<u64>()
                    .ok()
            })
            .unwrap_or(0)
            * 1024
    };
    format!(
        "rss={:.1}MB rss_anon={:.1}MB peak_rss={:.1}MB",
        mb(kb("VmRSS:")),
        mb(kb("RssAnon:")),
        mb(kb("VmHWM:")),
    )
}
