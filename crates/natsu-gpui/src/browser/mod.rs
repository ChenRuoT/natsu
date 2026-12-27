//! Per-worktree embedded browser pane and DOM Element Picker for the GPUI right panel.
//!
//! Kept strictly separate from `crate::monos::html`, whose static artifact
//! WebView remains sandboxed with network navigation disabled.
mod pane;
mod picker;
mod state;
mod webview;
#[cfg(target_os = "linux")]
mod webview_linux;
#[cfg(target_os = "macos")]
mod webview_macos;
#[cfg(windows)]
mod webview_windows;

pub(crate) use pane::{BrowserEvent, BrowserPane};
pub(crate) use state::{
    PickedElement, WorktreeBrowserState, attach_elements_to_prompt, is_localhost_url,
};

/// Dispatched by the terminal or chat transcript when clicking a localhost URL
/// so it opens directly inside the active worktree's Browser tab.
#[derive(Clone, Debug, PartialEq, Eq, gpui::Action)]
#[action(namespace = browser, no_json)]
pub(crate) struct OpenBrowserUrl(pub String);
