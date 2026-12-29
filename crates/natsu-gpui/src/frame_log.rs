//! A frame readout for profiling: launched with `NATSU_FRAME_LOG=<file>`,
//! the app appends one line per second it drew anything, so you can see how
//! many frames streaming or scrolling costs and which views keep asking for
//! them. `NATSU_FRAME_LOG=1` writes `frames.log` in the app's log directory
//! (see `app_log::log_dir`).
//! `open --env NATSU_FRAME_LOG=/tmp/natsu-frames.log "Natsu Native.app"`
//! `$env:NATSU_FRAME_LOG=1; natsu-gpui.exe` (Windows)
//!
//! - `fps`: draws per second, split into `layout` (content changed),
//!   `paint` (only animation steps) and `refresh` (whole-window redraws).
//! - `draw`: average and slowest time inside GPUI's draw, in milliseconds.
//! - `main`: main-thread CPU over the second, the number to keep low.
//! - `views`: entity views rendered vs. cached ones reused.
//! - `by`: the views whose own `notify` caused frames, with frame counts.
//! - after `|`: counts the app adds with `gpui::frame_stats::count`.
use gpui::App;
use std::{
    io::Write,
    path::PathBuf,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

const PERIOD: Duration = Duration::from_secs(1);
const ORIGINS: usize = 6;

static ACTIVE_PATH: LazyLock<Mutex<Option<PathBuf>>> = LazyLock::new(|| Mutex::new(None));

/// Returns the active frame log file path if frame logging is running.
pub(crate) fn active_path() -> Option<PathBuf> {
    ACTIVE_PATH.lock().ok().and_then(|guard| guard.clone())
}

pub(crate) fn start(cx: &mut App) {
    let Some(path) = crate::app_log::diagnostics_path("NATSU_FRAME_LOG", "frames") else {
        return;
    };
    spawn_with_path(path, cx);
}

/// Enables frame logging on demand for the current session, writing to the app log directory.
pub(crate) fn enable_now(cx: &mut App) -> Option<PathBuf> {
    if let Some(existing) = active_path() {
        return Some(existing);
    }
    let dir = crate::app_log::log_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(crate::app_log::file_name("frames"));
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
    gpui::frame_stats::enable();
    cx.spawn(async move |cx| {
        // The task runs on the main thread, so this is the thread to measure.
        let mut cpu = MainThreadCpu::new();
        let mut last = Instant::now();
        loop {
            cx.background_executor().timer(PERIOD).await;
            let stats = gpui::frame_stats::take();
            let now = Instant::now();
            let main = cpu.percent_since_last(now.duration_since(last));
            last = now;
            if stats.frames == 0 {
                continue;
            }
            let line = format_line(&stats, main);
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let _ = writeln!(file, "{line}");
            }
        }
    })
    .detach();
}

fn format_line(stats: &gpui::frame_stats::FrameStats, main: Option<f64>) -> String {
    let ms = |d: Duration| d.as_secs_f64() * 1000.;
    let average = ms(stats.draw_time) / f64::from(stats.frames.max(1));
    let by = stats
        .origins
        .iter()
        .take(ORIGINS)
        .map(|(name, frames)| format!("{name}={frames}"))
        .collect::<Vec<_>>()
        .join(" ");
    let counters = stats
        .counters
        .iter()
        .map(|(name, count)| format!(" {name}={count}"))
        .collect::<String>();
    let main = main.map_or_else(|| "?".into(), |main| format!("{main:.1}%"));
    format!(
        "{} fps={} layout={} paint={} refresh={} draw={average:.2}/{:.2}ms busy={:.1}% \
         main={main} views={}/{} by: {by}{}",
        chrono::Local::now().format("%H:%M:%S"),
        stats.frames,
        stats.layout_frames,
        stats.paint_frames,
        stats.refresh_frames,
        ms(stats.max_draw),
        100. * stats.draw_time.as_secs_f64() / PERIOD.as_secs_f64(),
        stats.views_rendered,
        stats.views_reused,
        if counters.is_empty() {
            String::new()
        } else {
            format!(" |{counters}")
        },
    )
}

/// CPU time of the main thread: read through Mach on macOS; elsewhere the
/// calling thread's own clock, which is the main thread because `start`'s
/// task, the only caller, runs there.
struct MainThreadCpu {
    #[cfg(target_os = "macos")]
    thread: libc::mach_port_t,
    last: Option<Duration>,
}

impl MainThreadCpu {
    fn new() -> Self {
        let mut cpu = Self {
            // SAFETY: names the calling thread's Mach port without taking a
            // new right, so there is nothing to deallocate.
            #[cfg(target_os = "macos")]
            thread: unsafe { libc::pthread_mach_thread_np(libc::pthread_self()) },
            last: None,
        };
        cpu.last = cpu.used();
        cpu
    }

    fn percent_since_last(&mut self, wall: Duration) -> Option<f64> {
        let used = self.used()?;
        let previous = self.last.replace(used)?;
        let busy = used.saturating_sub(previous);
        Some(100. * busy.as_secs_f64() / wall.as_secs_f64().max(f64::EPSILON))
    }

    #[cfg(target_os = "macos")]
    fn used(&self) -> Option<Duration> {
        let mut info = std::mem::MaybeUninit::<libc::thread_basic_info>::zeroed();
        let mut count = libc::THREAD_BASIC_INFO_COUNT;
        // SAFETY: the buffer is a thread_basic_info and `count` its size in
        // integers, which is what THREAD_BASIC_INFO fills.
        let status = unsafe {
            libc::thread_info(
                self.thread,
                libc::THREAD_BASIC_INFO as u32,
                info.as_mut_ptr().cast(),
                &mut count,
            )
        };
        if status != libc::KERN_SUCCESS {
            return None;
        }
        // SAFETY: a successful call initialized the struct.
        let info = unsafe { info.assume_init() };
        let time = |t: libc::time_value_t| {
            Duration::from_secs(t.seconds as u64) + Duration::from_micros(t.microseconds as u64)
        };
        Some(time(info.user_time) + time(info.system_time))
    }

    #[cfg(windows)]
    fn used(&self) -> Option<Duration> {
        use windows_sys::Win32::{
            Foundation::FILETIME,
            System::Threading::{GetCurrentThread, GetThreadTimes},
        };
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut creation, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: GetCurrentThread is a pseudo handle for the calling thread
        // that needs no closing, and each pointer is a live FILETIME.
        let ok = unsafe {
            GetThreadTimes(
                GetCurrentThread(),
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        };
        if ok == 0 {
            return None;
        }
        // FILETIME counts 100-nanosecond intervals.
        let time = |t: FILETIME| {
            Duration::from_nanos(
                ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) * 100,
            )
        };
        Some(time(kernel) + time(user))
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    fn used(&self) -> Option<Duration> {
        // SAFETY: timespec is plain integers, so all-zero is a valid value.
        let mut now: libc::timespec = unsafe { std::mem::zeroed() };
        // SAFETY: `now` is a live timespec for the call to fill.
        if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now) } != 0 {
            return None;
        }
        Some(Duration::new(now.tv_sec as u64, now.tv_nsec as u32))
    }
}
