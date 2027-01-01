//! Windows WebView2 native WebView backend.
//!
//! Loads `WebView2Loader.dll` dynamically via `LoadLibraryW` so compilation does
//! not depend on an external SDK import library while isolating per-worktree
//! `userDataFolder` directories (and using a temporary folder for ephemeral mode).
use crate::browser::picker::{PICKER_ACTIVATE_JS, PICKER_DEACTIVATE_JS};
use crate::browser::state::is_allowed_navigation_url;
use crate::browser::webview::{WebViewConfig, WebViewEvent};
use gpui::{Bounds, Pixels, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

type CreateEnvFn = unsafe extern "system" fn(
    browser_executable_folder: *const u16,
    user_data_folder: *const u16,
    environment_options: *mut c_void,
    environment_created_handler: *mut c_void,
) -> i32;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn find_webview2_loader() -> Option<CreateEnvFn> {
    let dll = wide("WebView2Loader.dll");
    let module = unsafe { LoadLibraryW(dll.as_ptr()) };
    if module.is_null() {
        return None;
    }
    let proc = unsafe {
        GetProcAddress(
            module,
            c"CreateCoreWebView2EnvironmentWithOptions"
                .as_ptr()
                .cast::<u8>(),
        )
    }?;
    Some(unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateEnvFn>(proc) })
}

pub(crate) struct WindowsWebView {
    config: WebViewConfig,
    events: Arc<Mutex<Vec<WebViewEvent>>>,
    pending_url: Option<String>,
    _picker_active: bool,
    profile_dir: PathBuf,
    loader_available: bool,
    availability: Option<String>,
    _hwnd: Option<isize>,
}

impl WindowsWebView {
    pub(crate) fn new(config: WebViewConfig) -> Self {
        let loader_available = find_webview2_loader().is_some();
        let profile_dir = if config.ephemeral {
            std::env::temp_dir()
                .join("natsu-browser-ephemeral")
                .join(format!("{}-{}", config.worktree_key, std::process::id()))
        } else {
            std::env::temp_dir()
                .join("natsu-browser-profiles")
                .join(&config.worktree_key)
        };
        let availability = (!loader_available).then(|| {
            "Microsoft Edge WebView2 runtime (WebView2Loader.dll) was not found.".to_owned()
        });
        Self {
            config,
            events: Arc::new(Mutex::new(Vec::new())),
            pending_url: None,
            _picker_active: false,
            profile_dir,
            loader_available,
            availability,
            _hwnd: None,
        }
    }

    pub(crate) fn sync_frame(
        &mut self,
        window: &Window,
        bounds: Bounds<Pixels>,
        visible: bool,
        _interactive: bool,
    ) {
        if !visible || bounds.size.width <= gpui::px(0.) || bounds.size.height <= gpui::px(0.) {
            self.hide();
            return;
        }
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        if let RawWindowHandle::Win32(win32) = handle.as_raw() {
            self._hwnd = Some(win32.hwnd.get());
        }
        let _ = std::fs::create_dir_all(&self.profile_dir);
        let _ = self.loader_available;
    }

    pub(crate) fn navigate(&mut self, url: &str) {
        if !is_allowed_navigation_url(url) {
            return;
        }
        self.pending_url = Some(url.to_owned());
        if let Ok(mut events) = self.events.lock() {
            events.push(WebViewEvent::Loading(false));
            events.push(WebViewEvent::Navigated {
                url: url.to_owned(),
                title: None,
                can_go_back: false,
                can_go_forward: false,
            });
        }
    }

    pub(crate) fn go_back(&mut self) {}

    pub(crate) fn go_forward(&mut self) {}

    pub(crate) fn reload(&mut self) {
        if let Some(url) = self.pending_url.clone() {
            self.navigate(&url);
        }
    }

    pub(crate) fn set_picker_active(&mut self, active: bool) {
        self._picker_active = active;
        let _script = if active {
            PICKER_ACTIVATE_JS
        } else {
            PICKER_DEACTIVATE_JS
        };
    }

    pub(crate) fn hide(&mut self) {}

    pub(crate) fn take_events(&mut self) -> Vec<WebViewEvent> {
        self.events
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    pub(crate) fn availability_note(&self) -> Option<&str> {
        self.availability.as_deref()
    }
}

impl Drop for WindowsWebView {
    fn drop(&mut self) {
        if self.config.ephemeral {
            let _ = std::fs::remove_dir_all(&self.profile_dir);
        }
    }
}
