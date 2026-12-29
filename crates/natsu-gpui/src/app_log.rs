//! Keeps GPUI's own warnings. GPUI reports failed draws, stalled frames and
//! display link restarts through the `log` crate, and without a logger those
//! reports were dropped, so a window that stopped repainting left no trace.
//! Warnings from every crate, plus the platform window's info lines (device
//! creation, GPU choice, scale factor), go to `gpui.log` in [`log_dir`].
//!
//! Development builds (`native-dev`, debug assertions on) write `gpui-dev.log`
//! and `*-dev.log` diagnostics instead, so a dev build running next to the
//! installed app never appends to or rotates the release log.
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// A failing draw logs every frame; keep one line per message per period.
const REPEAT: Duration = Duration::from_secs(1);

struct FileLog {
    path: PathBuf,
    state: Mutex<State>,
}

struct State {
    file: Option<File>,
    recent: HashMap<String, (Instant, u32)>,
}

/// Where the app keeps its logs (ADR-2: the desktop app's identity):
/// - macOS: `~/Library/Logs/Natsu`
/// - Windows: `%LOCALAPPDATA%\com.chenruot.natsu\logs`, next to the Tauri
///   app's logs, which use other file names (`gpui.log` here)
/// - Linux: `$XDG_STATE_HOME/natsu/logs`, else `~/.local/state/natsu/logs`
pub(crate) fn log_dir() -> Option<PathBuf> {
    let env = |key: &str| std::env::var_os(key).filter(|value| !value.is_empty());
    #[cfg(target_os = "macos")]
    let directory = PathBuf::from(env("HOME")?).join("Library/Logs/Natsu");
    #[cfg(windows)]
    let directory = PathBuf::from(env("LOCALAPPDATA")?)
        .join(natsu_core::app_update::APP_ID)
        .join("logs");
    #[cfg(not(any(target_os = "macos", windows)))]
    let directory = env("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env("HOME").map(|home| PathBuf::from(home).join(".local/state")))?
        .join("natsu/logs");
    Some(directory)
}

/// `stem.log`, or `stem-dev.log` from a development build.
pub(crate) fn file_name(stem: &str) -> String {
    if cfg!(debug_assertions) {
        format!("{stem}-dev.log")
    } else {
        format!("{stem}.log")
    }
}

/// The file a diagnostics switch such as `NATSU_FRAME_LOG` names. An empty
/// value, `1` or `true` means `<log dir>/<stem>.log`; anything else is a path,
/// as before. Unset means the readout stays off.
pub(crate) fn diagnostics_path(variable: &str, stem: &str) -> Option<PathBuf> {
    let value = std::env::var_os(variable)?;
    resolve_diagnostics_path(&value, stem, log_dir())
}

fn resolve_diagnostics_path(value: &OsStr, stem: &str, dir: Option<PathBuf>) -> Option<PathBuf> {
    let default =
        value.is_empty() || value.eq_ignore_ascii_case("1") || value.eq_ignore_ascii_case("true");
    if !default {
        return Some(PathBuf::from(value));
    }
    let dir = dir?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(file_name(stem)))
}

pub(crate) fn init() {
    let Some(directory) = log_dir() else {
        return;
    };
    if std::fs::create_dir_all(&directory).is_err() {
        return;
    }
    let path = directory.join(file_name("gpui"));
    rotate(&path);
    #[cfg(windows)]
    install_panic_log(path.clone());
    let logger = FileLog {
        state: Mutex::new(State {
            file: open(&path),
            recent: HashMap::new(),
        }),
        path,
    };
    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
}

/// Windows GUI builds normally have no stderr. Record only the compiled
/// source location; panic payloads and backtraces may contain user data.
#[cfg(windows)]
fn install_panic_log(path: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|at| (at.file(), at.line(), at.column()));
        record_panic(&path, location);
        previous(info);
    }));
}

#[cfg(windows)]
fn record_panic(path: &PathBuf, location: Option<(&str, u32, u32)>) {
    // Logging itself may have panicked while holding FileLog's mutex.
    // Use an independent append handle and leave rotation to the logger.
    let Some(mut file) = open(path) else { return };
    if !file.metadata().is_ok_and(|meta| meta.len() < MAX_BYTES) {
        return;
    }
    let (source, line, column) = location.unwrap_or(("unknown", 0, 0));
    let name = source.rsplit(['/', '\\']).next().unwrap_or("unknown");
    let _ = writeln!(
        file,
        "{} ERROR panic version={} source={name}:{line}:{column}",
        chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ"),
        env!("CARGO_PKG_VERSION"),
    );
}

fn open(path: &PathBuf) -> Option<File> {
    OpenOptions::new().create(true).append(true).open(path).ok()
}

fn rotate(path: &PathBuf) {
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() > MAX_BYTES) {
        let rotated = path.with_extension("log.1");
        // Windows' rename does not replace an existing file.
        #[cfg(windows)]
        let _ = std::fs::remove_file(&rotated);
        let _ = std::fs::rename(path, rotated);
    }
}

pub(crate) const TURN_STOP_TARGET: &str = "natsu_gpui::turn_stop";

/// Sanitized single-line event emitted when a turn is stopped.
/// Never include user prompt text, command arguments, titles, paths, or secrets.
pub(crate) fn format_turn_stop_log(
    session_id: i64,
    turn: u64,
    provider: &str,
    reason: natsu_core::agent::StopReason,
    background_tasks: usize,
) -> String {
    format!(
        "turn_stop session_id={session_id} turn={turn} provider={provider} reason={} background_tasks={background_tasks}",
        reason.id(),
    )
}

fn wanted(metadata: &log::Metadata) -> bool {
    metadata.level() <= log::Level::Warn
        || (metadata.level() <= log::Level::Info
            && (platform_info(metadata.target()) || metadata.target() == TURN_STOP_TARGET))
}

/// The platform crates' info lines: window, display and GPU device events.
/// DirectWrite's per-glyph misses are left out.
fn platform_info(target: &str) -> bool {
    target.starts_with("gpui_macos")
        || target.starts_with("gpui_linux")
        || (target.starts_with("gpui_windows") && !target.starts_with("gpui_windows::direct_write"))
}

impl log::Log for FileLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        wanted(metadata)
    }

    fn log(&self, record: &log::Record) {
        if !wanted(record.metadata()) {
            return;
        }
        let message = record.args().to_string();
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let now = Instant::now();
        let repeats = match state.recent.get_mut(&message) {
            Some((last, suppressed)) if now.duration_since(*last) < REPEAT => {
                *suppressed += 1;
                return;
            }
            Some((last, suppressed)) => {
                *last = now;
                std::mem::take(suppressed)
            }
            None => {
                if state.recent.len() > 256 {
                    state
                        .recent
                        .retain(|_, (last, _)| now.duration_since(*last) < REPEAT);
                }
                state.recent.insert(message.clone(), (now, 0));
                0
            }
        };
        if state
            .file
            .as_ref()
            .and_then(|file| file.metadata().ok())
            .is_some_and(|meta| meta.len() > MAX_BYTES)
        {
            state.file = None;
            rotate(&self.path);
            state.file = open(&self.path);
        }
        let Some(file) = state.file.as_mut() else {
            return;
        };
        let repeated = if repeats > 0 {
            format!(" (+{repeats} repeats)")
        } else {
            String::new()
        };
        let _ = writeln!(
            file,
            "{} {:<5} {}: {message}{repeated}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
            record.level(),
            record.target(),
        );
    }

    fn flush(&self) {
        if let Ok(mut state) = self.state.lock()
            && let Some(file) = state.file.as_mut()
        {
            let _ = file.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_value_writes_to_the_log_dir() {
        let dir = std::env::temp_dir().join(format!("natsu-app-log-{}", std::process::id()));
        for value in ["", "1", "TRUE"] {
            let path = resolve_diagnostics_path(OsStr::new(value), "frames", Some(dir.clone()));
            assert_eq!(path, Some(dir.join(file_name("frames"))));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn any_other_value_is_the_file_itself() {
        let path = resolve_diagnostics_path(OsStr::new("frames.txt"), "frames", None);
        assert_eq!(path, Some(PathBuf::from("frames.txt")));
        assert_eq!(
            resolve_diagnostics_path(OsStr::new("1"), "frames", None),
            None
        );
    }

    #[test]
    fn turn_stop_log_is_sanitized_and_accepted_at_info_level() {
        let line = format_turn_stop_log(
            42,
            7,
            "claude",
            natsu_core::agent::StopReason::HabitTimeout,
            2,
        );
        assert_eq!(
            line,
            "turn_stop session_id=42 turn=7 provider=claude reason=habit-timeout background_tasks=2"
        );
        let metadata = log::Metadata::builder()
            .level(log::Level::Info)
            .target(TURN_STOP_TARGET)
            .build();
        assert!(wanted(&metadata));
    }

    #[cfg(windows)]
    #[test]
    fn panic_marker_is_bounded_and_does_not_include_the_build_directory() {
        let path =
            std::env::temp_dir().join(format!("natsu-panic-{}.log", natsu_core::mono::new_id()));
        record_panic(&path, Some((r"C:\Users\private\src/ui.rs", 22, 7)));
        record_panic(&path, None);
        let log = std::fs::read_to_string(&path).unwrap();
        assert_eq!(log.lines().count(), 2);
        assert!(log.contains("source=ui.rs:22:7") && log.contains("source=unknown:0:0"));
        assert!(!log.contains("private"));
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(MAX_BYTES)
            .unwrap();
        record_panic(&path, None);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), MAX_BYTES);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn platform_info_lines_skip_glyph_misses() {
        assert!(platform_info("gpui_windows::directx_devices"));
        assert!(platform_info("gpui_macos::window"));
        assert!(platform_info("gpui_linux::platform"));
        assert!(!platform_info("gpui_windows::direct_write"));
        assert!(!platform_info("natsu_gpui::shell"));
    }
}
