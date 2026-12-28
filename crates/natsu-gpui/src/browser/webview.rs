//! Cross-platform native WebView surface for the embedded browser pane.
//!
//! Strictly separate from `crate::monos::html`: permits localhost and user-entered
//! HTTP/HTTPS URLs, supports per-worktree storage isolation (including ephemeral
//! mode), and injects the Element Picker script only on explicit user demand.
use crate::browser::state::PickedElement;
use gpui::{Bounds, Pixels, Window};

#[derive(Clone, Debug)]
pub(crate) struct WebViewConfig {
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub worktree_key: String,
    pub ephemeral: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum WebViewEvent {
    Navigated {
        url: String,
        title: Option<String>,
        can_go_back: bool,
        can_go_forward: bool,
    },
    Loading(bool),
    #[cfg_attr(windows, allow(dead_code))]
    Picked(Box<PickedElement>),
    #[cfg_attr(windows, allow(dead_code))]
    PickerExited,
}

pub(crate) struct NativeWebView {
    #[cfg(target_os = "macos")]
    inner: crate::browser::webview_macos::MacWebView,
    #[cfg(windows)]
    inner: crate::browser::webview_windows::WindowsWebView,
    #[cfg(target_os = "linux")]
    inner: crate::browser::webview_linux::LinuxWebView,
}

impl NativeWebView {
    pub(crate) fn new(config: WebViewConfig) -> Self {
        Self {
            #[cfg(target_os = "macos")]
            inner: crate::browser::webview_macos::MacWebView::new(config),
            #[cfg(windows)]
            inner: crate::browser::webview_windows::WindowsWebView::new(config),
            #[cfg(target_os = "linux")]
            inner: crate::browser::webview_linux::LinuxWebView::new(config),
        }
    }

    pub(crate) fn sync_frame(
        &mut self,
        window: &Window,
        bounds: Bounds<Pixels>,
        visible: bool,
        interactive: bool,
    ) {
        self.inner.sync_frame(window, bounds, visible, interactive);
    }

    pub(crate) fn navigate(&mut self, url: &str) {
        self.inner.navigate(url);
    }

    pub(crate) fn go_back(&mut self) {
        self.inner.go_back();
    }

    pub(crate) fn go_forward(&mut self) {
        self.inner.go_forward();
    }

    pub(crate) fn reload(&mut self) {
        self.inner.reload();
    }

    pub(crate) fn set_picker_active(&mut self, active: bool) {
        self.inner.set_picker_active(active);
    }

    pub(crate) fn hide(&mut self) {
        self.inner.hide();
    }

    pub(crate) fn take_events(&mut self) -> Vec<WebViewEvent> {
        self.inner.take_events()
    }

    pub(crate) fn availability_note(&self) -> Option<&str> {
        self.inner.availability_note()
    }
}
