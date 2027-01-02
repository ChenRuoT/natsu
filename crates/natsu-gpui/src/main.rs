#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod a11y;
mod accounts;
mod activity;
mod agent_install;
mod app_log;
mod app_menu;
mod arcade;
mod assets;
mod automations;
#[cfg(feature = "bench-harness")]
mod bench_harness;
mod changes;
mod command_run;
mod composer_completion;
mod composer_motion;
mod composer_runner;
mod context_meter;
mod conversation;
#[cfg(debug_assertions)]
mod dev_reload;
mod dictation;
mod diff_view;
mod editor_analysis;
mod editor_scrollbar;
mod editor_syntax;
mod explorer;
mod file_editor;
mod file_icons;
mod fixtures;
mod fonts;
mod frame_log;
mod fs_watch;
mod git_cache;
mod git_graph;
mod git_picker;
mod git_status;
mod gpu_trim;
#[cfg(target_os = "macos")]
mod hang_watchdog;
mod heatmap;
mod history;
mod image_lightbox;
mod image_memory;
mod inbox;
mod ink_field;
mod input;
mod keyboard_focus;
mod markdown;
mod markdown_model;
mod memory_log;
#[cfg(all(test, target_os = "macos"))]
mod metal_tests;
mod mobile;
mod modal;
mod model_warmup;
mod monos;
mod notes;
mod notifications;
mod onboarding;
mod pane_layout;
mod pane_motion;
mod particle_text;
mod pdf_preview;
mod phase_tile;
mod pickers;
mod popover;
mod project_background;
mod project_search;
mod project_settings;
mod project_tabs;
mod project_theme;
mod pulse;
mod questions;
mod quick_composer;
mod quick_open;
mod reflow_motion;
mod resource_pressure;
mod response_actions;
mod reveal;
mod review;
mod right_panel;
mod runtime;
mod search;
mod send_morph;
mod session_mark;
mod session_review;
mod settings;
mod shell;
mod sound;
mod status_indicator;
mod swarm;
mod syntax;
mod system_transparency;
mod tab_label;
mod tab_motion;
mod tab_tile;
#[cfg(windows)]
mod taskbar;
mod terminal;
#[cfg(test)]
mod test_keys;
mod theme;
#[cfg(target_os = "macos")]
mod traffic_lights;
mod transcript;
mod tray;
mod usage_footer;
mod visuals;
#[cfg(test)]
mod wheel_glide_tests;
mod window_state;
mod window_title;
mod workspace;
mod worktree_switcher;

use gpui::{App, KeyBinding, TitlebarOptions, WindowOptions, actions, point, prelude::*, px, size};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::instance::{Acquired, HandOffError, Launch};
use natsu_core::{store::Store, transcript::Transcript};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};
/// libmalloc keeps freed large spans dirty, so startup decodes and image churn
/// stayed in the footprint. mimalloc 2 returns them; 3 retains churn too.
#[cfg(any(target_os = "macos", windows))]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

actions!(application, [Quit]);
fn quit(cx: &mut App) {
    if notifications::updater::defer_quit(cx) {
        return;
    }
    let shutdown = cx
        .background_executor()
        .spawn(async { natsu_core::process::shutdown_all() });
    cx.spawn(async move |cx| {
        shutdown.await;
        cx.update(|cx| {
            remove_tray(cx);
            cx.quit()
        });
    })
    .detach();
}

/// Quit, then relaunch the same app once this process has exited.
fn restart(cx: &mut App) {
    let shutdown = cx
        .background_executor()
        .spawn(async { natsu_core::process::shutdown_all() });
    cx.spawn(async move |cx| {
        shutdown.await;
        cx.update(|cx| {
            remove_tray(cx);
            cx.restart()
        });
    })
    .detach();
}

/// Close to tray's notification-area icon (Windows) and the task that reads
/// its menu. Present while the preference is on; see `Shell::sync_tray`.
#[cfg(all(windows, not(test)))]
pub(crate) struct TrayIcon {
    pub tray: tray::Tray,
    pub _events: gpui::Task<()>,
}
#[cfg(all(windows, not(test)))]
impl gpui::Global for TrayIcon {}

/// Removes the tray icon before the process exits; left alone, it stays in
/// the notification area until the pointer passes over it.
fn remove_tray(cx: &mut App) {
    #[cfg(all(windows, not(test)))]
    if cx.has_global::<TrayIcon>() {
        drop(cx.remove_global::<TrayIcon>());
    }
    #[cfg(not(all(windows, not(test))))]
    let _ = cx;
}

fn data_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("NATSU_NATIVE_DATA_DIR") {
        return path.into();
    }
    #[cfg(target_os = "macos")]
    let base = PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
        .join("Library/Application Support");
    #[cfg(windows)]
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default());
    #[cfg(not(any(target_os = "macos", windows)))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
        });
    base.join("Natsu Development")
}
// The packaged app runs this binary directly: a launcher that execs it changes the
// process's pid version, and macOS then refuses its menu bar item. The bundle
// records its data mode in Info.plist instead of passing a flag.
fn bundle_uses_natsu_data() -> Option<bool> {
    let exe = std::env::current_exe().ok()?;
    let plist = std::fs::read_to_string(exe.parent()?.parent()?.join("Info.plist")).ok()?;
    plist_data_mode(&plist)
}
fn plist_data_mode(plist: &str) -> Option<bool> {
    let rest = plist.split("<key>NatsuDataMode</key>").nth(1)?;
    let mode = rest
        .trim_start()
        .strip_prefix("<string>")?
        .split('<')
        .next()?;
    match mode {
        "natsu-data" => Some(true),
        "dev-data" => Some(false),
        _ => None,
    }
}
/// Claims `database` for this process. A later launch hands its folder to
/// the app that has the database and exits here.
fn claim_database(
    database: &Path,
    cwd: Option<String>,
    fixtures: bool,
) -> Option<natsu_core::instance::Instance> {
    match natsu_core::instance::acquire(database) {
        Ok(Acquired::First(instance)) => Some(instance),
        Ok(Acquired::Running(running)) => {
            if fixtures {
                eprintln!("Natsu is already running with this database; no fixtures were added.");
            }
            match running.hand_off(&Launch { cwd }) {
                Ok(()) => std::process::exit(0),
                Err(HandOffError::NoAnswer(error)) => {
                    eprintln!(
                        "Natsu is already running with {} but did not respond: {error}",
                        database.display()
                    );
                    init_early_locale(database);
                    alert::inform(
                        tr("Natsu is already running"),
                        tr(
                            "It did not respond. Close it from the taskbar or Task Manager, then open it again.",
                        ),
                    );
                    std::process::exit(1);
                }
                Err(HandOffError::Refused(error)) => {
                    eprintln!(
                        "Natsu is already running with {} and refused this launch: {error}",
                        database.display()
                    );
                    init_early_locale(database);
                    alert::inform(
                        tr("Natsu is already running"),
                        &tr_fmt(
                            "It could not take this launch: {error}",
                            &[("error", &error)],
                        ),
                    );
                    std::process::exit(1);
                }
            }
        }
        // Starting matters more than the lock.
        Err(error) => {
            eprintln!("Cannot check for another Natsu: {error}");
            None
        }
    }
}

/// Waits while the desktop app runs on the same database: both writing it
/// conflict over SQLite locks, run Automations twice and compete for the
/// Mobile port. The user quits Natsu and tries again, or quits this app.
fn guard_desktop_database(database: &Path) {
    let mut localized = false;
    while let Some(desktop) = natsu_core::instance::desktop_conflict(database) {
        eprintln!(
            "The previous version of Natsu{} is running and uses {}; quit it before starting this one.",
            desktop
                .pid
                .map(|pid| format!(" (pid {pid})"))
                .unwrap_or_default(),
            database.display()
        );
        if !localized {
            init_early_locale(database);
            localized = true;
        }
        let message = tr_fmt(
            "Natsu is open and uses the same database:\n{path}\n\nRunning both would conflict over the database, run Automations twice and compete for the Mobile connection port (UDP 38416). Quit Natsu, then try again.",
            &[("path", &database.display())],
        );
        if !alert::retry(tr("Quit Natsu first"), &message) {
            std::process::exit(1);
        }
    }
}

fn saved_language_preference(saved: Option<&str>) -> Option<String> {
    saved
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|state| {
            state["preferences"]["language"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
}

/// The interface language for messages shown before the store is open: the
/// same choice the store would give (the desktop app's saved language, read
/// from its webview storage), without opening the database another app is
/// using.
fn init_early_locale(database: &Path) {
    let preferences = database
        .parent()
        .map(natsu_core::desktop_preferences::DesktopPreferences::load)
        .unwrap_or_default();
    natsu_core::i18n::init_locale(preferences.get("natsu.language"));
}

/// Blocking messages shown before the window exists.
mod alert {
    /// Offers Try Again and Quit; true for Try Again.
    pub fn retry(title: &str, message: &str) -> bool {
        show(title, message, true)
    }

    pub fn inform(title: &str, message: &str) {
        show(title, message, false);
    }

    #[cfg(windows)]
    fn show(title: &str, message: &str, retry: bool) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            IDRETRY, MB_ICONWARNING, MB_OK, MB_RETRYCANCEL, MB_SETFOREGROUND, MB_TOPMOST,
            MessageBoxW,
        };
        let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (title, message) = (wide(title), wide(message));
        let buttons = if retry { MB_RETRYCANCEL } else { MB_OK };
        let style = MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST | buttons;
        let answer = unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                message.as_ptr(),
                title.as_ptr(),
                style,
            )
        };
        answer == IDRETRY
    }

    #[cfg(target_os = "macos")]
    fn show(title: &str, message: &str, retry: bool) -> bool {
        use natsu_core::i18n::tr;
        let quote = |text: &str| format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""));
        let (again, quit, ok) = (tr("Try Again"), tr("Quit"), tr("OK"));
        let (buttons, default) = if retry {
            (format!("{{{}, {}}}", quote(quit), quote(again)), again)
        } else {
            (format!("{{{}}}", quote(ok)), ok)
        };
        let script = format!(
            "display alert {} message {} as warning buttons {buttons} default button {}",
            quote(title),
            quote(message),
            quote(default)
        );
        std::process::Command::new("/usr/bin/osascript")
            .args(["-e", &script])
            .output()
            .is_ok_and(|output| {
                retry
                    && String::from_utf8_lossy(&output.stdout)
                        .contains(&format!("button returned:{again}"))
            })
    }

    /// zenity where it is installed; the message is already on standard
    /// error otherwise, and the app quits.
    #[cfg(not(any(windows, target_os = "macos")))]
    fn show(title: &str, message: &str, retry: bool) -> bool {
        use natsu_core::i18n::tr;
        let mut command = std::process::Command::new("zenity");
        if retry {
            command.args([
                "--question",
                "--ok-label",
                tr("Try Again"),
                "--cancel-label",
                tr("Quit"),
            ]);
        } else {
            command.arg("--warning");
        }
        command
            .args(["--no-markup", "--title", title, "--text", message])
            .status()
            .is_ok_and(|status| retry && status.success())
    }
}

fn workspace_window_options(
    bounds: gpui::WindowBounds,
    min_size: gpui::Size<gpui::Pixels>,
    preferences: &settings::Preferences,
    cx: &App,
) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(min_size),
        window_decorations: preferences.wayland_decorations(cx.compositor_name()),
        // Linux desktops match this to the .desktop file's
        // StartupWMClass to show the app icon.
        app_id: Some(notifications::shell_app_id().into()),
        window_background: theme::window_backdrop(true),
        // GPUI owns the custom chrome. AppKit must not reinterpret
        // its controls as native titlebar double-click/drag gestures.
        app_owns_titlebar_drag: cfg!(target_os = "macos"),
        titlebar: Some(TitlebarOptions {
            title: Some(natsu_core::app_update::APP_NAME.into()),
            // Windows also drops its caption: the app's drag areas
            // hit-test as the caption and the frame still resizes.
            appears_transparent: cfg!(any(target_os = "macos", target_os = "windows")),
            traffic_light_position: if cfg!(target_os = "macos") {
                // Original macOS chrome: 12 pt left inset, with
                // 14 pt native buttons centered in the 40 pt bar.
                Some(point(px(12.), px((theme::TITLE_BAR_HEIGHT - 14.) / 2.)))
            } else {
                None
            },
        }),
        ..Default::default()
    }
}

fn main() {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--render-pdf-page")) {
        if let Some(index) = std::env::args().nth(2).and_then(|s| s.parse().ok()) {
            let _ = pdf_preview::worker(index);
        }
        return;
    }
    if let Some(code) = natsu_core::remote::ssh_askpass::maybe_run() {
        std::process::exit(code);
    }
    let cli_args: Vec<_> = std::env::args().skip(1).collect();
    if cli_args.first().is_some_and(|arg| arg == "--check-voice") {
        std::process::exit(if conversation::voice::check() { 0 } else { 1 });
    }
    if cli_args
        .first()
        .is_some_and(|arg| arg == "--version" || arg == "-V")
    {
        println!(
            "{} {}",
            natsu_core::app_update::APP_NAME,
            notifications::updater::version()
        );
        return;
    }
    #[cfg(feature = "bench-harness")]
    if cli_args.first().is_some_and(|a| a == "bench") {
        if let Err(error) = bench_harness::run(&cli_args[1..]) {
            eprintln!("natsu-gpui bench failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    if cli_args
        .first()
        .is_some_and(|a| a == "workspace-mcp" || a == "workspace")
    {
        let result = if cli_args[0] == "workspace-mcp" {
            natsu_core::workspace_bridge::mcp_stdio()
        } else {
            natsu_core::workspace_bridge::client(&cli_args[1..]).map(|v| println!("{v}"))
        };
        if let Err(error) = result {
            eprintln!("{error}");
            std::process::exit(1)
        }
        return;
    }
    if cli_args.first().is_some_and(|a| a == "visual-mcp") {
        if let Err(error) = natsu_core::visual_bridge::mcp_stdio() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    if cli_args.first().is_some_and(|a| a == "app-mcp") {
        if let Err(error) = natsu_core::mono::bridge::mcp_stdio() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    if cli_args.first().is_some_and(|a| a == "visual") {
        match natsu_core::visual_bridge::client(&cli_args[1..]) {
            Ok(value) => {
                println!("{value}");
                if value.get("ok") == Some(&serde_json::Value::Bool(false)) {
                    std::process::exit(1);
                }
            }
            Err(error) => {
                println!("{}", serde_json::json!({"ok":false,"error":error}));
                std::process::exit(1);
            }
        }
        return;
    }
    // A swarm lead's control client (`natsu swarm ACTION`, `natsu swarm mcp`
    // for a Codex lead); it talks to the running app over loopback.
    if cli_args.first().is_some_and(|a| a == "swarm") {
        std::process::exit(natsu_core::control::client::run_swarm(&cli_args[1..]));
    }
    if cli_args.first().is_some_and(|a| a == "app") {
        match natsu_core::mono::bridge::client(&cli_args[1..]) {
            Ok(value) => {
                println!("{value}");
                if value.get("ok") == Some(&serde_json::Value::Bool(false)) {
                    std::process::exit(1);
                }
            }
            Err(error) => {
                println!("{}", serde_json::json!({"ok":false,"error":error}));
                std::process::exit(1);
            }
        }
        return;
    }
    let mut args = std::env::args().skip(1);
    let mut fixture = false;
    let mut chat_fixture = false;
    let mut visual_fixture = false;
    // Development stays separate; release builds use the installed app's data.
    let mut use_natsu = bundle_uses_natsu_data().unwrap_or(!cfg!(debug_assertions));
    let mut natsu_db = natsu_core::store::natsu_database();
    let mut check_data = false;
    let mut explicit_cwd = false;
    let mut cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--fixture" => fixture = true,
            "--chat-fixture" => chat_fixture = true,
            "--visual-fixture" => visual_fixture = true,
            "--dev-data" => use_natsu = false,
            "--natsu-data" => use_natsu = true,
            "--natsu-db" => {
                use_natsu = true;
                natsu_db = PathBuf::from(args.next().expect("--natsu-db needs a path"));
            }
            "--check-data" => check_data = true,
            "--cwd" => {
                explicit_cwd = true;
                cwd = PathBuf::from(args.next().expect("--cwd needs a path"));
            }
            "--help" | "-h" => {
                println!(
                    "natsu-gpui [--cwd PATH] [--dev-data | --natsu-data | --natsu-db PATH]\nDevelopment builds use a separate database; release builds use the installed Natsu database.\n--dev-data opens an isolated development database using Natsu's existing schema.\n--natsu-data opens the existing desktop natsu.db directly.\n--natsu-db PATH opens a specific desktop database.\n--fixture, --chat-fixture and --visual-fixture add local samples to isolated development data only.\nvisual docs prints the native visual SDK reference.\nvisual check/show --input FILE validates or publishes native session visuals.\nvisual-mcp runs the session visual tool server over standard input/output.\n--check-data validates and lists the selected store read-only, then exits."
                );
                return;
            }
            _ => {
                eprintln!("Unknown option: {arg}");
                std::process::exit(2);
            }
        }
    }
    if use_natsu && (fixture || chat_fixture || visual_fixture) {
        eprintln!("Fixtures require --dev-data; they cannot be written into your Natsu database.");
        std::process::exit(2);
    }
    // Absolute even when it does not exist, so a running app given it opens
    // the same folder; without Windows' `\\?\` prefix, like folders chosen
    // in the app.
    let cwd = std::path::absolute(&cwd).unwrap_or(cwd);
    let cwd =
        natsu_core::instance::strip_verbatim(&cwd.canonicalize().unwrap_or(cwd).to_string_lossy());
    let database = if use_natsu {
        natsu_db
    } else {
        data_dir().join("natsu.db")
    };
    if !use_natsu
        && database
            .canonicalize()
            .ok()
            .zip(natsu_core::store::natsu_database().canonicalize().ok())
            .is_some_and(|(development, desktop)| development == desktop)
    {
        eprintln!(
            "The isolated development directory points at the desktop database. Choose a separate NATSU_NATIVE_DATA_DIR."
        );
        std::process::exit(2);
    }
    // One app per database, before it is opened; the read-only check takes
    // no lock. A launch for a database that is already open hands over its
    // folder and exits.
    let instance = if check_data {
        None
    } else {
        let instance = claim_database(
            &database,
            explicit_cwd.then(|| cwd.clone()),
            fixture || chat_fixture || visual_fixture,
        );
        guard_desktop_database(&database);
        instance
    };
    let mut db = if check_data {
        Store::read_natsu(&database)
    } else {
        #[cfg(windows)]
        if let Some(data) = database.parent() {
            let default = natsu_core::accounts::Profile::default()
                .home(natsu_core::provider::Kind::Codex)
                .ok();
            natsu_core::mono::windows_auth::repair(data, default.as_deref());
        }
        Store::open_natsu(&database)
    }
    .unwrap_or_else(|error| {
        eprintln!("Cannot open {}: {error}", database.display());
        std::process::exit(1);
    });
    if check_data {
        match db.sessions() {
            Ok(sessions) => eprintln!(
                "Database: {}\n{} saved sessions; existing Natsu schema; no import or migration.",
                database.display(),
                sessions.len()
            ),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return;
    }
    let saved = db.ui_state().unwrap_or_else(|e| {
        eprintln!("Cannot read workspace settings: {e}");
        None
    });
    // The interface language follows the desktop app's choice, then the system,
    // then the native app's saved preference so first-screen components match.
    natsu_core::i18n::init_locale(
        db.desktop_preferences()
            .and_then(|preferences| preferences.get("natsu.language")),
    );
    if let Some(language) = saved_language_preference(saved.as_deref()) {
        natsu_core::i18n::apply_preference(&language);
    }
    natsu_core::checkpoint::init(
        database
            .parent()
            .unwrap_or(std::path::Path::new("."))
            .join("checkpoints"),
    );
    let existing_project = if use_natsu {
        saved
            .as_deref()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
            .and_then(|state| {
                state["project"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            })
            .or_else(|| {
                db.sessions()
                    .ok()
                    .and_then(|sessions| sessions.into_iter().find(|s| !s.archived).map(|s| s.cwd))
            })
    } else {
        None
    };
    // Opened from the Dock or Finder, macOS starts the app in `/`. Resume the
    // saved project instead of deriving a project from an internal chat path.
    let cwd = if let Some(project) = existing_project.filter(|_| !explicit_cwd) {
        project
    } else if explicit_cwd || std::path::Path::new(&cwd).parent().is_some() {
        cwd
    } else {
        db.sessions()
            .ok()
            .and_then(|sessions| sessions.into_iter().map(|s| s.cwd).find(|c| c != &cwd))
            .unwrap_or_else(|| std::env::var("HOME").unwrap_or(cwd))
    };
    if fixture {
        let s = db.create("codex", &cwd).expect("create fixture");
        db.title(s.id, "Scroll lab · 10,000 messages").unwrap();
        let mut t = Transcript::default();
        let started = Instant::now();
        for i in 0..10_000 {
            t.begin(if i % 2 == 0 { "user" } else { "assistant" });
            t.append(&format!("Message {i:05} · Native transcript stress fixture.\nUnicode stays intact: 🙂 漢字 café. Scroll up while another session streams.\nThis message is local fixture data; sending resumes a new real provider conversation."));
        }
        db.write_rows(s.id, 0, &t.rows).unwrap();
        eprintln!("Seeded {} rows in {:?}", t.rows.len(), started.elapsed());
    }
    if chat_fixture {
        let s = db.create("codex", &cwd).expect("create chat fixture");
        db.title(s.id, "Native chat · Markdown and tools").unwrap();
        db.write_rows(s.id, 0, &fixtures::chat().rows).unwrap();
    }
    if visual_fixture {
        let s = db.create("codex", &cwd).expect("create visual fixture");
        db.title(s.id, "Native visuals · Controls, charts and 3D")
            .unwrap();
        db.write_rows(s.id, 0, &fixtures::visuals().rows).unwrap();
        let s = db
            .create("claude", &cwd)
            .expect("create visual story fixture");
        db.title(s.id, "Native visuals · Charts inside an answer")
            .unwrap();
        db.write_rows(s.id, 0, &fixtures::visual_story().rows)
            .unwrap();
    }
    // Before the first session below: only a database nobody has used yet
    // gets the first-launch setup. Like the desktop app's BootGate, setup
    // creates nothing (no session, no project) until it finishes or is
    // skipped; a window closed mid-setup then shows it again next launch.
    let first_launch = natsu_core::onboarding::needed(&db);
    let mut snapshot = db.startup_snapshot().expect("read native sessions");
    if snapshot.sessions.is_empty() && !first_launch {
        let initial = db.new_chat("codex", &cwd).expect("create initial session");
        snapshot.worktrees.insert(initial.id, None);
        snapshot.sessions.push(initial);
    }
    // Gather compact sidebar state before entering the platform event loop.
    // The shell loads the saved model and branch labels after the window opens.
    let metadata = snapshot
        .sessions
        .iter()
        .map(|s| (s.id, s.cwd.clone()))
        .collect::<Vec<_>>();
    let workspace = workspace::Workspace::restore(saved.as_deref(), &metadata, &cwd);
    let mut projects = workspace.projects;
    if !projects.contains(&workspace.project) {
        projects.push(workspace.project);
    }
    let (sessions, sidebar_metadata) = snapshot.into_sidebar_metadata(&db, &projects);
    let db = Arc::new(Mutex::new(db));
    app_log::init();
    let platform = gpui_platform::current_platform(false);
    let title_raster = particle_text::GlyphRaster(platform.text_system());
    gpui::Application::with_platform(platform)
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            #[cfg(debug_assertions)]
            dev_reload::install(cx);
            // One AppUserModelID for the process, the same one toasts use,
            // so the taskbar groups the window with its notifications.
            #[cfg(windows)]
            taskbar::initialize(cx, use_natsu, &database);
            cx.set_global(title_raster);
            image_memory::init(cx);
            memory_log::start(cx);
            system_transparency::start(cx);
            frame_log::start(cx);
            gpu_trim::start(cx);
            #[cfg(target_os = "macos")]
            hang_watchdog::start(database.with_file_name("gpui-hangs"), cx);
            input::bind(cx);
            image_lightbox::bind(cx);
            composer_completion::bind(cx);
            file_editor::bind(cx);
            popover::bind(cx);
            cx.set_prompt_builder(modal::prompt_builder);
            explorer::bind(cx);
            history::bind(cx);
            diff_view::bind(cx);
            fonts::init(cx);
            terminal::bind(cx);
            let modifier = if cfg!(target_os = "macos") {
                "cmd"
            } else {
                "ctrl"
            };
            cx.bind_keys([KeyBinding::new(&format!("{modifier}-q"), Quit, None)]);
            shell::bind_keys(cx);
            app_menu::bind(cx);
            usage_footer::bind(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    quit(cx)
                }
            })
            .detach();
            let bounds = workspace.window.bounds(cx);
            cx.open_window(
                workspace_window_options(
                    bounds,
                    size(px(820.), px(520.)),
                    &workspace.preferences,
                    cx,
                ),
                |window, cx| {
                    #[cfg(windows)]
                    taskbar::configure(window);
                    // Install the menu one frame later, after the first frame presents.
                    window.on_next_frame(|window, _| {
                        window.on_next_frame(|_, cx| app_menu::ready(cx));
                    });
                    // Off the launch path: it lists every conversation folder.
                    let cleanup = db.clone();
                    window.on_next_frame(move |_, cx| {
                        cx.background_executor()
                            .spawn(async move {
                                let result = cleanup
                                    .lock()
                                    .map_err(|error| error.to_string())
                                    .and_then(|store| store.sweep_thread_dirs());
                                if let Err(error) = result {
                                    eprintln!(
                                        "Cannot clean up deleted conversations' files: {error}"
                                    );
                                }
                            })
                            .detach();
                    });
                    let shell = cx.new(|cx| {
                        shell::Shell::new_with_metadata(
                            db,
                            sessions,
                            cwd,
                            saved,
                            sidebar_metadata,
                            cx,
                        )
                    });
                    shell.update(cx, |shell, cx| shell.focus_active(window, cx));
                    if first_launch {
                        shell.update(cx, |shell, cx| shell.start_onboarding(window, cx));
                    }
                    #[cfg(target_os = "macos")]
                    {
                        traffic_lights::pin(window, theme::TITLE_BAR_HEIGHT);
                        // AppKit rebuilds the buttons on some titlebar changes.
                        shell.update(cx, |_, cx| {
                            cx.observe_window_activation(window, |_, window, _| {
                                traffic_lights::pin(window, theme::TITLE_BAR_HEIGHT)
                            })
                            .detach();
                        });
                    }
                    window.activate_window();
                    shell
                },
            )
            .expect("open GPUI window");
            // Later launches for this database: bring the window back and
            // open the folder they were given.
            if let Some(instance) = instance {
                let launches = instance.launches();
                // Quitting never drops spawned tasks; release the database
                // (and remove its record) here instead.
                let mut instance = Some(instance);
                cx.on_app_quit(move |_| {
                    drop(instance.take());
                    async {}
                })
                .detach();
                cx.spawn(async move |cx| {
                    while let Ok(launch) = launches.recv().await {
                        cx.update(|cx| {
                            let shell = cx
                                .windows()
                                .into_iter()
                                .find_map(|window| window.downcast::<shell::Shell>());
                            if let Some(shell) = shell {
                                let _ = shell.update(cx, |shell, window, cx| {
                                    shell.open_launch(launch.cwd, window, cx)
                                });
                            }
                        });
                    }
                })
                .detach();
            }
            cx.activate(true);
        });
}

#[cfg(test)]
mod native_tests {
    use super::*;
    use crate::{input, transcript::TranscriptView};
    use gpui::{Bounds, Context, Entity, Render, StyleRefinement, Window, WindowBounds, div};
    use gpui::{EntityInputHandler, ListOffset, TestAppContext, point};
    use natsu_core::transcript::Row;
    struct Surface {
        transcript: Entity<TranscriptView>,
        input: Entity<input::Input>,
    }
    impl Render for Surface {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_col()
                .size_full()
                .child(
                    div().flex_1().min_h_0().child(
                        self.transcript
                            .clone()
                            .cached(StyleRefinement::default().size_full()),
                    ),
                )
                .child(
                    self.input
                        .clone()
                        .cached(StyleRefinement::default().w_full().h(px(76.))),
                )
        }
    }
    #[test]
    fn bundle_plist_selects_the_data_mode() {
        let plist = |mode: &str| {
            format!("<dict>\n<key>NatsuDataMode</key><string>{mode}</string>\n</dict>")
        };
        assert_eq!(plist_data_mode(&plist("natsu-data")), Some(true));
        assert_eq!(plist_data_mode(&plist("dev-data")), Some(false));
        assert_eq!(plist_data_mode(&plist("other")), None);
        assert_eq!(plist_data_mode("<dict></dict>"), None);
    }
    #[gpui::test]
    fn long_history_virtualizes_and_typing_does_not_rebuild_it(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(900.), px(700.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        let transcript = cx.new(|_| TranscriptView::new());
                        let mut history = Transcript::default();
                        for _ in 0..10_000 {
                            history.begin("assistant");
                            history.append("A bounded block of text.\nA second line.");
                        }
                        transcript.update(cx, |v, cx| v.patch(0, history.rows, cx));
                        Surface {
                            transcript,
                            input: cx.new(input::Input::new),
                        }
                    })
                },
            )
            .unwrap()
        });
        cx.refresh().unwrap();
        cx.run_until_parked();
        let root = window.root(cx).unwrap();
        let transcript = root.read_with(cx, |v, _| v.transcript.clone());
        let (passes, rendered) = transcript.read_with(cx, |t, _| (t.render_passes, t.rendered));
        assert!(
            rendered > 0 && rendered < 100,
            "expected viewport-sized work, rendered {rendered} rows"
        );
        window
            .update(cx, |v, w, cx| {
                v.input.update(cx, |i, cx| {
                    i.replace_text_in_range(None, "Typing 🙂 stays local", w, cx)
                })
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(
            transcript.read_with(cx, |t, _| t.render_passes),
            passes,
            "typing must not rerender the transcript entity"
        );
        window
            .update(cx, |v, _, cx| {
                v.transcript.update(cx, |t, cx| {
                    t.list.pause_following_tail();
                    t.list.scroll_to(ListOffset {
                        item_ix: 5000,
                        offset_in_item: px(7.),
                    });
                    let anchor = t.list.logical_scroll_top();
                    t.patch(
                        9999,
                        vec![Row {
                            role: "assistant".into(),
                            text: "Changed streaming tail".into(),
                            first: true,
                            sent_at: None,
                            delivered: false,
                        }],
                        cx,
                    );
                    assert_eq!(t.list.logical_scroll_top().item_ix, anchor.item_ix);
                    assert_eq!(
                        t.list.logical_scroll_top().offset_in_item,
                        anchor.offset_in_item
                    );
                });
            })
            .unwrap();
    }
}
