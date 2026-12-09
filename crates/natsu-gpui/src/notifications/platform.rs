//! OS bridge. Call initialization and Dock updates on the UI thread. All other
//! results are channels so authorization/dispatch never block the UI thread.

// Only the stubs below need it; macOS, Windows and Linux have implementations.
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
use natsu_core::i18n::tr;
use std::sync::mpsc::{self, Receiver};

use super::delivery::{Permission, Target};

#[cfg_attr(
    not(any(target_os = "macos", windows, target_os = "linux")),
    allow(dead_code)
)]
pub struct Notification {
    pub tag: String,
    pub subtitle: String,
    pub body: String,
    pub sound: bool,
}

#[cfg(target_os = "macos")]
#[path = "platform_macos.rs"]
mod implementation;

#[cfg(windows)]
#[path = "platform_windows.rs"]
mod implementation;

#[cfg(target_os = "linux")]
#[path = "platform_linux.rs"]
mod implementation;

#[cfg(any(target_os = "macos", windows, target_os = "linux"))]
pub use implementation::*;

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub fn initialize() -> bool {
    false
}
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub fn permission() -> Receiver<Permission> {
    resolved(Permission::Unsupported)
}
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub fn request_permission() -> Receiver<Permission> {
    permission()
}
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub fn show(_: Notification) -> Receiver<Result<(), String>> {
    resolved(Err(tr(
        "Native notifications are unavailable on this platform",
    )
    .into()))
}
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub fn drain_clicks() -> Vec<Target> {
    Vec::new()
}
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub fn set_dock_badge(_: usize) {}
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub fn dismiss(_: &str) {}
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub fn open_settings() -> Result<(), String> {
    Err(tr("Notification settings are unavailable on this platform").into())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn resolved<T>(value: T) -> Receiver<T> {
    let (sender, receiver) = mpsc::channel();
    let _ = sender.send(value);
    receiver
}

/// Runs blocking OS work (WinRT, D-Bus) off the UI thread.
#[cfg(any(windows, target_os = "linux"))]
fn spawned<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(work());
    });
    receiver
}
