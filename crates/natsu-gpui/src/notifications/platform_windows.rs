//! Windows toasts through WinRT. An unpackaged process has no identity, so the
//! toasts carry an explicit AppUserModelID registered under HKCU (falling back
//! to the PowerShell host's ID, as the Tauri app does in `tauri dev`).
use natsu_core::i18n::tr;
use std::{
    collections::VecDeque,
    sync::{
        Mutex, Once,
        atomic::{AtomicUsize, Ordering},
        mpsc::Receiver,
    },
};

use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{
        NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotifier,
    },
    core::{HSTRING, IInspectable, h},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::{
        Shell::ShellExecuteW,
        WindowsAndMessaging::{
            EnumWindows, FLASHW_STOP, FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx,
            GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongW, GetWindowThreadProcessId,
            IsWindowVisible, SW_SHOWNORMAL, WS_EX_TOOLWINDOW,
        },
    },
};

use super::{Notification, Permission, Target, spawned};

use crate::taskbar::identity;
/// Windows PowerShell's AppUserModelID; always registered, so toasts show
/// (with the wrong branding) when our own ID cannot be used.
const POWERSHELL_APP_ID: &str =
    "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";
/// Toast group, so dismissal can address a tag in Action Center.
const GROUP: &str = "natsu";
/// Shown toasts keep their Activated handler alive; older ones age out.
const KEPT_TOASTS: usize = 64;

static CLICKS: Mutex<VecDeque<Target>> = Mutex::new(VecDeque::new());
static TOASTS: Mutex<VecDeque<Shown>> = Mutex::new(VecDeque::new());
static BADGE: AtomicUsize = AtomicUsize::new(0);
static REGISTER: Once = Once::new();

struct Shown {
    tag: String,
    app_id: &'static str,
    notifier: ToastNotifier,
    toast: ToastNotification,
}

/// Give the AppUserModelID a display name so Windows shows toasts for an app
/// without a Start Menu shortcut (what GPUI's own Windows platform does).
fn register_app_id() {
    let app = identity();
    let reg = std::env::var_os("SystemRoot")
        .map(|root| {
            std::path::PathBuf::from(root)
                .join("System32")
                .join("reg.exe")
        })
        .unwrap_or_else(|| "reg.exe".into());
    let mut command = std::process::Command::new(reg);
    command
        .args([
            "add",
            &format!(r"HKCU\Software\Classes\AppUserModelId\{}", app.id),
        ])
        .args(["/v", "DisplayName", "/t", "REG_SZ", "/d", app.name, "/f"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    natsu_core::process::configure_child(&mut command);
    let _ = command.status();
}

enum Setting {
    Enabled,
    Blocked,
    /// The ID is unknown to Windows or WinRT failed; only showing can tell.
    Unknown,
}

fn notifier(app_id: &str) -> Option<(ToastNotifier, Setting)> {
    // Permission probes also run in GPUI tests. Never write HKCU there.
    if !cfg!(test) {
        REGISTER.call_once(register_app_id);
    }
    let notifier =
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id)).ok()?;
    let setting = match notifier.Setting() {
        Ok(NotificationSetting::Enabled) => Setting::Enabled,
        // DisabledForApplication / ForUser / ByGroupPolicy / ByManifest.
        Ok(_) => Setting::Blocked,
        Err(_) => Setting::Unknown,
    };
    Some((notifier, setting))
}

pub fn initialize() -> bool {
    true
}

/// Windows has no prompt; only the Settings toggle (or policy) blocks toasts.
pub fn permission() -> Receiver<Permission> {
    spawned(|| match notifier(identity().id) {
        Some((_, Setting::Blocked)) => Permission::Denied,
        _ => Permission::Granted,
    })
}

pub fn request_permission() -> Receiver<Permission> {
    permission()
}

pub fn show(notification: Notification) -> Receiver<Result<(), String>> {
    spawned(move || {
        let mut errors = Vec::new();
        for app_id in [identity().id, POWERSHELL_APP_ID] {
            let Some((notifier, setting)) = notifier(app_id) else {
                continue;
            };
            if matches!(setting, Setting::Blocked) {
                // Respect the user's switch; never route around it.
                return Err(tr("Notifications are turned off in Windows Settings").into());
            }
            match present(&notification, app_id, notifier) {
                Ok(()) => return Ok(()),
                Err(error) => errors.push(error.message()),
            }
        }
        if errors.is_empty() {
            errors.push("CreateToastNotifierWithId failed".into());
        }
        Err(errors.join("; "))
    })
}

fn present(
    notification: &Notification,
    app_id: &'static str,
    notifier: ToastNotifier,
) -> windows::core::Result<()> {
    let toast = ToastNotification::CreateToastNotification(&document(notification)?)?;
    toast.SetTag(&HSTRING::from(notification.tag.as_str()))?;
    toast.SetGroup(&HSTRING::from(GROUP))?;
    let target = Target::from_tag(&notification.tag);
    // The body and the Show button both open the target.
    toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
        move |_, _| {
            if let Some(target) = target
                && let Ok(mut queue) = CLICKS.lock()
            {
                queue.push_back(target);
            }
            Ok(())
        },
    ))?;
    notifier.Show(&toast)?;
    if let Ok(mut shown) = TOASTS.lock() {
        shown.retain(|entry| entry.tag != notification.tag);
        if shown.len() >= KEPT_TOASTS {
            shown.pop_front();
        }
        shown.push_back(Shown {
            tag: notification.tag.clone(),
            app_id,
            notifier,
            toast,
        });
    }
    Ok(())
}

fn document(notification: &Notification) -> windows::core::Result<XmlDocument> {
    let document = XmlDocument::new()?;
    let tag = HSTRING::from(notification.tag.as_str());
    let toast = document.CreateElement(h!("toast"))?;
    toast.SetAttribute(h!("launch"), &tag)?;
    document.AppendChild(&toast)?;

    let visual = document.CreateElement(h!("visual"))?;
    toast.AppendChild(&visual)?;
    let binding = document.CreateElement(h!("binding"))?;
    binding.SetAttribute(h!("template"), h!("ToastGeneric"))?;
    visual.AppendChild(&binding)?;
    // Windows heads the toast with the app's display name.
    for text in [&notification.subtitle, &notification.body] {
        let element = document.CreateElement(h!("text"))?;
        element.SetInnerText(&HSTRING::from(text.as_str()))?;
        binding.AppendChild(&element)?;
    }

    let actions = document.CreateElement(h!("actions"))?;
    toast.AppendChild(&actions)?;
    let show = document.CreateElement(h!("action"))?;
    show.SetAttribute(h!("content"), &HSTRING::from(tr("Show")))?;
    show.SetAttribute(h!("arguments"), &tag)?;
    show.SetAttribute(h!("activationType"), h!("foreground"))?;
    actions.AppendChild(&show)?;

    let audio = document.CreateElement(h!("audio"))?;
    if notification.sound {
        audio.SetAttribute(h!("src"), h!("ms-winsoundevent:Notification.Default"))?;
    } else {
        audio.SetAttribute(h!("silent"), h!("true"))?;
    }
    toast.AppendChild(&audio)?;
    Ok(document)
}

pub fn drain_clicks() -> Vec<Target> {
    CLICKS
        .lock()
        .map(|mut queue| queue.drain(..).collect())
        .unwrap_or_default()
}

/// Windows has no numeric badge for a desktop app; flash the taskbar button
/// when another session starts waiting, and stop once none are.
pub fn set_dock_badge(count: usize) {
    let previous = BADGE.swap(count, Ordering::Relaxed);
    let flags = if count > previous {
        FLASHW_TRAY | FLASHW_TIMERNOFG
    } else if count == 0 && previous > 0 {
        FLASHW_STOP
    } else {
        return;
    };
    for hwnd in app_windows() {
        let info = FLASHWINFO {
            cbSize: size_of::<FLASHWINFO>() as u32,
            hwnd,
            dwFlags: flags,
            uCount: 0,
            dwTimeout: 0,
        };
        // SAFETY: `info` is a fully initialized FLASHWINFO for a live window.
        unsafe { FlashWindowEx(&info) };
    }
}

/// This process's visible, unowned, non-tool top-level windows.
fn app_windows() -> Vec<HWND> {
    unsafe extern "system" fn collect(hwnd: HWND, windows: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `windows` is the Vec passed to EnumWindows below, which
        // outlives the synchronous enumeration.
        let windows = unsafe { &mut *(windows as *mut Vec<HWND>) };
        let mut process = 0;
        // SAFETY: `hwnd` comes from EnumWindows and `process` is a valid out pointer.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut process);
            if process == std::process::id()
                && IsWindowVisible(hwnd) != 0
                && GetWindow(hwnd, GW_OWNER).is_null()
                && (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW) == 0
            {
                windows.push(hwnd);
            }
        }
        1
    }
    let mut windows: Vec<HWND> = Vec::new();
    // SAFETY: the callback only runs during this call and only touches `windows`.
    unsafe { EnumWindows(Some(collect), &mut windows as *mut Vec<HWND> as LPARAM) };
    windows
}

pub fn dismiss(tag: &str) {
    let tag = tag.to_owned();
    std::thread::spawn(move || {
        let shown = TOASTS.lock().ok().and_then(|mut shown| {
            let index = shown.iter().position(|entry| entry.tag == tag)?;
            shown.remove(index)
        });
        let app_id = match &shown {
            Some(entry) => {
                // Hide removes a banner on screen; History clears Action Center.
                let _ = entry.notifier.Hide(&entry.toast);
                entry.app_id
            }
            None => identity().id,
        };
        if let Ok(history) = ToastNotificationManager::History() {
            let _ = history.RemoveGroupedTagWithId(
                &HSTRING::from(tag.as_str()),
                &HSTRING::from(GROUP),
                &HSTRING::from(app_id),
            );
        }
    });
}

/// Opens Settings > System > Notifications, where the per-app toggle lives.
///
/// ShellExecuteW can pump window messages, which re-enters GPUI while the
/// click handler still holds the app and crashes it, so it runs on its own
/// thread (as GPUI's own `open_url` does).
pub fn open_settings() -> Result<(), String> {
    std::thread::Builder::new()
        .name("natsu-open-settings".into())
        .spawn(|| {
            // SAFETY: both strings are static, null-terminated UTF-16 literals.
            let result = unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    windows_sys::w!("open"),
                    windows_sys::w!("ms-settings:notifications"),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                )
            } as isize;
            // ShellExecuteW reports success with a value greater than 32.
            if result <= 32 {
                log::warn!("opening notification settings failed: ShellExecuteW returned {result}");
            }
        })
        .map(drop)
        .map_err(|e| e.to_string())
}
