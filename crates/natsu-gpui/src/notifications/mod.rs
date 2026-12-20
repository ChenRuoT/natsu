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

pub(crate) const DEV_APP_ID: &str = "com.chenruot.natsu.dev";

/// Windows groups windows and toasts by the active data mode. Other
/// platforms retain the packaged app identity (e.g. Linux StartupWMClass).
pub(crate) fn shell_app_id() -> &'static str {
    #[cfg(windows)]
    {
        crate::taskbar::identity().id
    }
    #[cfg(not(windows))]
    if cfg!(debug_assertions) {
        DEV_APP_ID
    } else {
        natsu_core::app_update::APP_ID
    }
}
