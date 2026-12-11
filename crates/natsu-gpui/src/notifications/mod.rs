//! Notification surfaces and delivery shared by the workspace and Settings.
pub(crate) mod app_update;
pub(crate) mod approvals;
pub(crate) mod delivery;
pub(crate) mod errors;
pub(crate) mod file_error;
pub(crate) mod github_activity;
pub(crate) mod harness_updates;
pub(crate) mod layout_notice;
pub(crate) mod linked_activity;
pub(crate) mod platform;
pub(crate) mod reminders;
pub(crate) mod surface;
pub(crate) mod updater;

/// The app's identity to the desktop shell: the Windows AppUserModelID (taskbar
/// grouping and toasts) and the Linux app ID (`StartupWMClass`). Release builds
/// take over the desktop app's (ADR-2); development builds keep their own, so
/// they never group with, or share notification settings with, the installed app.
pub(crate) const SHELL_APP_ID: &str = if cfg!(debug_assertions) {
    "com.chenruot.natsu.dev"
} else {
    natsu_core::app_update::APP_ID
};
/// The name shown for [`SHELL_APP_ID`] in Windows' taskbar and notification
/// settings. macOS takes it from the bundle and Linux from the desktop entry.
#[cfg(windows)]
pub(crate) const SHELL_APP_NAME: &str = if cfg!(debug_assertions) {
    "Natsu Development"
} else {
    natsu_core::app_update::APP_NAME
};
