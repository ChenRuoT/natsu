//! Linux WebKitGTK native WebView backend loaded dynamically at runtime via `dlopen`.
//!
//! Dynamic loading avoids requiring `libwebkit2gtk-4.1-dev` / `libgtk-3-dev` at
//! build time while supporting both WebKitGTK 4.1 and 4.0 at runtime when present.
use crate::browser::picker::{
    PICKER_ACTIVATE_JS, PICKER_DEACTIVATE_JS, PickerBridgeMessage, parse_picker_message,
};
use crate::browser::state::is_allowed_navigation_url;
use crate::browser::webview::{WebViewConfig, WebViewEvent};
use gpui::{Bounds, Pixels, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_ulong, c_void};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

type GPointer = *mut c_void;
type GCallback = *const c_void;
type GClosureNotify = *const c_void;

struct WebKitApi {
    gtk_init_check: unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char) -> c_int,
    gtk_events_pending: unsafe extern "C" fn() -> c_int,
    gtk_main_iteration_do: unsafe extern "C" fn(c_int) -> c_int,
    gtk_window_new: unsafe extern "C" fn(c_int) -> GPointer,
    gtk_window_set_decorated: unsafe extern "C" fn(GPointer, c_int),
    gtk_window_move: unsafe extern "C" fn(GPointer, c_int, c_int),
    gtk_window_resize: unsafe extern "C" fn(GPointer, c_int, c_int),
    gtk_container_add: unsafe extern "C" fn(GPointer, GPointer),
    gtk_widget_show_all: unsafe extern "C" fn(GPointer),
    gtk_widget_hide: unsafe extern "C" fn(GPointer),
    gtk_widget_destroy: unsafe extern "C" fn(GPointer),
    gtk_widget_realize: unsafe extern "C" fn(GPointer),
    gtk_widget_get_window: unsafe extern "C" fn(GPointer) -> GPointer,
    gdk_x11_window_get_xid: Option<unsafe extern "C" fn(GPointer) -> c_ulong>,
    webkit_website_data_manager_new_ephemeral: unsafe extern "C" fn() -> GPointer,
    webkit_web_context_new_with_website_data_manager: unsafe extern "C" fn(GPointer) -> GPointer,
    webkit_web_context_new: unsafe extern "C" fn() -> GPointer,
    webkit_user_content_manager_new: unsafe extern "C" fn() -> GPointer,
    webkit_user_content_manager_register_script_message_handler:
        unsafe extern "C" fn(GPointer, *const c_char) -> c_int,
    webkit_web_view_new_with_context: unsafe extern "C" fn(GPointer) -> GPointer,
    webkit_web_view_get_user_content_manager: unsafe extern "C" fn(GPointer) -> GPointer,
    webkit_web_view_load_uri: unsafe extern "C" fn(GPointer, *const c_char),
    webkit_web_view_go_back: unsafe extern "C" fn(GPointer),
    webkit_web_view_go_forward: unsafe extern "C" fn(GPointer),
    webkit_web_view_reload: unsafe extern "C" fn(GPointer),
    webkit_web_view_can_go_back: unsafe extern "C" fn(GPointer) -> c_int,
    webkit_web_view_can_go_forward: unsafe extern "C" fn(GPointer) -> c_int,
    webkit_web_view_get_uri: unsafe extern "C" fn(GPointer) -> *const c_char,
    webkit_web_view_get_title: unsafe extern "C" fn(GPointer) -> *const c_char,
    webkit_web_view_evaluate_javascript: Option<
        unsafe extern "C" fn(
            GPointer,
            *const c_char,
            isize,
            *const c_char,
            *const c_char,
            GPointer,
            GPointer,
            GPointer,
        ),
    >,
    webkit_web_view_run_javascript:
        Option<unsafe extern "C" fn(GPointer, *const c_char, GPointer, GPointer, GPointer)>,
    webkit_javascript_result_get_js_value: Option<unsafe extern "C" fn(GPointer) -> GPointer>,
    jsc_value_to_string: Option<unsafe extern "C" fn(GPointer) -> *mut c_char>,
    g_free: unsafe extern "C" fn(GPointer),
    g_signal_connect_data: unsafe extern "C" fn(
        GPointer,
        *const c_char,
        GCallback,
        GPointer,
        GClosureNotify,
        c_uint,
    ) -> c_ulong,
}

unsafe impl Send for WebKitApi {}
unsafe impl Sync for WebKitApi {}

static WEBKIT_API: OnceLock<Result<WebKitApi, String>> = OnceLock::new();

unsafe fn load_sym<T: Copy>(handle: *mut c_void, name: &[u8]) -> Option<T> {
    let ptr = unsafe { libc::dlsym(handle, name.as_ptr().cast()) };
    if ptr.is_null() {
        None
    } else {
        Some(unsafe { std::mem::transmute_copy(&ptr) })
    }
}

fn webkit_api() -> Result<&'static WebKitApi, &'static str> {
    WEBKIT_API
        .get_or_init(|| unsafe {
            let gtk_name = CString::new("libgtk-3.so.0").unwrap();
            let gtk = libc::dlopen(gtk_name.as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL);
            if gtk.is_null() {
                return Err("WebKitGTK unavailable: install libgtk-3 and libwebkit2gtk-4.1 to render live pages.".into());
            }
            let webkit_candidates = ["libwebkit2gtk-4.1.so.0", "libwebkit2gtk-4.0.so.37"];
            let mut webkit = std::ptr::null_mut();
            for candidate in webkit_candidates {
                let cname = CString::new(candidate).unwrap();
                webkit = libc::dlopen(cname.as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL);
                if !webkit.is_null() {
                    break;
                }
            }
            if webkit.is_null() {
                return Err("WebKitGTK unavailable: install libwebkit2gtk-4.1 to render live pages.".into());
            }

            macro_rules! req {
                ($lib:expr, $sym:literal) => {
                    load_sym($lib, concat!($sym, "\0").as_bytes())
                        .ok_or_else(|| format!("Missing WebKitGTK symbol {}", $sym))?
                };
            }

            let api = WebKitApi {
                gtk_init_check: req!(gtk, "gtk_init_check"),
                gtk_events_pending: req!(gtk, "gtk_events_pending"),
                gtk_main_iteration_do: req!(gtk, "gtk_main_iteration_do"),
                gtk_window_new: req!(gtk, "gtk_window_new"),
                gtk_window_set_decorated: req!(gtk, "gtk_window_set_decorated"),
                gtk_window_move: req!(gtk, "gtk_window_move"),
                gtk_window_resize: req!(gtk, "gtk_window_resize"),
                gtk_container_add: req!(gtk, "gtk_container_add"),
                gtk_widget_show_all: req!(gtk, "gtk_widget_show_all"),
                gtk_widget_hide: req!(gtk, "gtk_widget_hide"),
                gtk_widget_destroy: req!(gtk, "gtk_widget_destroy"),
                gtk_widget_realize: req!(gtk, "gtk_widget_realize"),
                gtk_widget_get_window: req!(gtk, "gtk_widget_get_window"),
                gdk_x11_window_get_xid: load_sym(gtk, b"gdk_x11_window_get_xid\0"),
                webkit_website_data_manager_new_ephemeral: req!(
                    webkit,
                    "webkit_website_data_manager_new_ephemeral"
                ),
                webkit_web_context_new_with_website_data_manager: req!(
                    webkit,
                    "webkit_web_context_new_with_website_data_manager"
                ),
                webkit_web_context_new: req!(webkit, "webkit_web_context_new"),
                webkit_user_content_manager_new: req!(webkit, "webkit_user_content_manager_new"),
                webkit_user_content_manager_register_script_message_handler: req!(
                    webkit,
                    "webkit_user_content_manager_register_script_message_handler"
                ),
                webkit_web_view_new_with_context: req!(webkit, "webkit_web_view_new_with_context"),
                webkit_web_view_get_user_content_manager: req!(
                    webkit,
                    "webkit_web_view_get_user_content_manager"
                ),
                webkit_web_view_load_uri: req!(webkit, "webkit_web_view_load_uri"),
                webkit_web_view_go_back: req!(webkit, "webkit_web_view_go_back"),
                webkit_web_view_go_forward: req!(webkit, "webkit_web_view_go_forward"),
                webkit_web_view_reload: req!(webkit, "webkit_web_view_reload"),
                webkit_web_view_can_go_back: req!(webkit, "webkit_web_view_can_go_back"),
                webkit_web_view_can_go_forward: req!(webkit, "webkit_web_view_can_go_forward"),
                webkit_web_view_get_uri: req!(webkit, "webkit_web_view_get_uri"),
                webkit_web_view_get_title: req!(webkit, "webkit_web_view_get_title"),
                webkit_web_view_evaluate_javascript: load_sym(
                    webkit,
                    b"webkit_web_view_evaluate_javascript\0",
                ),
                webkit_web_view_run_javascript: load_sym(
                    webkit,
                    b"webkit_web_view_run_javascript\0",
                ),
                webkit_javascript_result_get_js_value: load_sym(
                    webkit,
                    b"webkit_javascript_result_get_js_value\0",
                ),
                jsc_value_to_string: load_sym(webkit, b"jsc_value_to_string\0"),
                g_free: req!(gtk, "g_free"),
                g_signal_connect_data: req!(gtk, "g_signal_connect_data"),
            };

            let mut argc: c_int = 0;
            let mut argv: *mut *mut c_char = std::ptr::null_mut();
            if (api.gtk_init_check)(&mut argc, &mut argv) == 0 {
                return Err("GTK display unavailable for embedded WebKitGTK browser.".into());
            }
            Ok(api)
        })
        .as_ref()
        .map_err(String::as_str)
}

unsafe extern "C" fn on_picker_message(
    _manager: GPointer,
    js_result: GPointer,
    user_data: GPointer,
) {
    if js_result.is_null() || user_data.is_null() {
        return;
    }
    let Ok(api) = webkit_api() else {
        return;
    };
    let (Some(get_val), Some(to_str)) = (
        api.webkit_javascript_result_get_js_value,
        api.jsc_value_to_string,
    ) else {
        return;
    };
    let val = unsafe { get_val(js_result) };
    if val.is_null() {
        return;
    }
    let raw = unsafe { to_str(val) };
    if raw.is_null() {
        return;
    }
    let text = unsafe { CStr::from_ptr(raw) }
        .to_string_lossy()
        .into_owned();
    unsafe { (api.g_free)(raw.cast()) };
    if let Some(msg) = parse_picker_message(&text) {
        let queue = unsafe { &*(user_data as *const Mutex<Vec<WebViewEvent>>) };
        if let Ok(mut events) = queue.lock() {
            match msg {
                PickerBridgeMessage::Picked(el) => events.push(WebViewEvent::Picked(el)),
                PickerBridgeMessage::Exited => events.push(WebViewEvent::PickerExited),
            }
        }
    }
}

struct HostedGtk {
    gtk_window: GPointer,
    web_view: GPointer,
    events_ptr: *const Mutex<Vec<WebViewEvent>>,
    last_uri: String,
    _profile_dir: Option<PathBuf>,
}

impl Drop for HostedGtk {
    fn drop(&mut self) {
        if let Ok(api) = webkit_api() {
            unsafe {
                (api.gtk_widget_destroy)(self.gtk_window);
            }
        }
        if !self.events_ptr.is_null() {
            unsafe {
                let _ = Arc::from_raw(self.events_ptr);
            }
        }
    }
}

pub(crate) struct LinuxWebView {
    config: WebViewConfig,
    hosted: Option<HostedGtk>,
    events: Arc<Mutex<Vec<WebViewEvent>>>,
    pending_url: Option<String>,
    picker_active: bool,
    unavailable_reason: Option<String>,
}

impl LinuxWebView {
    pub(crate) fn new(config: WebViewConfig) -> Self {
        let unavailable_reason = webkit_api().err().map(str::to_owned);
        Self {
            config,
            hosted: None,
            events: Arc::new(Mutex::new(Vec::new())),
            pending_url: None,
            picker_active: false,
            unavailable_reason,
        }
    }

    fn ensure_hosted(&mut self, window: &Window) {
        if self.hosted.is_some() || self.unavailable_reason.is_some() {
            return;
        }
        let Ok(api) = webkit_api() else {
            return;
        };
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let _parent_xid = match handle.as_raw() {
            RawWindowHandle::Xcb(h) => Some(h.window.get() as c_ulong),
            RawWindowHandle::Xlib(h) => Some(h.window),
            _ => None,
        };

        unsafe {
            let context = if self.config.ephemeral {
                let manager = (api.webkit_website_data_manager_new_ephemeral)();
                (api.webkit_web_context_new_with_website_data_manager)(manager)
            } else {
                (api.webkit_web_context_new)()
            };
            let web_view = (api.webkit_web_view_new_with_context)(context);
            let ucm = (api.webkit_web_view_get_user_content_manager)(web_view);
            let handler_name = CString::new("natsuPicker").unwrap();
            let signal_name = CString::new("script-message-received::natsuPicker").unwrap();
            let events_ptr = Arc::into_raw(self.events.clone());
            if !ucm.is_null() {
                (api.webkit_user_content_manager_register_script_message_handler)(
                    ucm,
                    handler_name.as_ptr(),
                );
                (api.g_signal_connect_data)(
                    ucm,
                    signal_name.as_ptr(),
                    on_picker_message as GCallback,
                    events_ptr as GPointer,
                    std::ptr::null(),
                    0,
                );
            } else {
                let _ = (api.webkit_user_content_manager_new)();
            }

            // GTK_WINDOW_POPUP (1) avoids window manager decorations for embedded positioning.
            let gtk_window = (api.gtk_window_new)(1);
            (api.gtk_window_set_decorated)(gtk_window, 0);
            (api.gtk_container_add)(gtk_window, web_view);
            (api.gtk_widget_realize)(gtk_window);
            if let Some(get_xid) = api.gdk_x11_window_get_xid {
                let gdk_win = (api.gtk_widget_get_window)(gtk_window);
                if !gdk_win.is_null() {
                    let _child_xid = get_xid(gdk_win);
                }
            }

            let profile_dir = (!self.config.ephemeral).then(|| {
                std::env::temp_dir()
                    .join("natsu-browser-profiles")
                    .join(&self.config.worktree_key)
            });

            self.hosted = Some(HostedGtk {
                gtk_window,
                web_view,
                events_ptr,
                last_uri: String::new(),
                _profile_dir: profile_dir,
            });
        }

        if let Some(url) = self.pending_url.clone() {
            self.navigate(&url);
        }
        if self.picker_active {
            self.eval_js(PICKER_ACTIVATE_JS);
        }
    }

    fn pump_gtk(&mut self) {
        let Ok(api) = webkit_api() else {
            return;
        };
        unsafe {
            while (api.gtk_events_pending)() != 0 {
                (api.gtk_main_iteration_do)(0);
            }
        }
        if let Some(hosted) = &mut self.hosted {
            unsafe {
                let uri_ptr = (api.webkit_web_view_get_uri)(hosted.web_view);
                if !uri_ptr.is_null() {
                    let uri = CStr::from_ptr(uri_ptr).to_string_lossy().into_owned();
                    if !uri.is_empty() && uri != hosted.last_uri {
                        hosted.last_uri = uri.clone();
                        let title_ptr = (api.webkit_web_view_get_title)(hosted.web_view);
                        let title = (!title_ptr.is_null())
                            .then(|| CStr::from_ptr(title_ptr).to_string_lossy().into_owned());
                        let can_go_back = (api.webkit_web_view_can_go_back)(hosted.web_view) != 0;
                        let can_go_forward =
                            (api.webkit_web_view_can_go_forward)(hosted.web_view) != 0;
                        if let Ok(mut events) = self.events.lock() {
                            events.push(WebViewEvent::Loading(false));
                            events.push(WebViewEvent::Navigated {
                                url: uri,
                                title,
                                can_go_back,
                                can_go_forward,
                            });
                        }
                    }
                }
            }
        }
    }

    fn eval_js(&self, script: &str) {
        let (Ok(api), Some(hosted)) = (webkit_api(), &self.hosted) else {
            return;
        };
        let Ok(cscript) = CString::new(script) else {
            return;
        };
        unsafe {
            if let Some(eval) = api.webkit_web_view_evaluate_javascript {
                eval(
                    hosted.web_view,
                    cscript.as_ptr(),
                    script.len() as isize,
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
            } else if let Some(run) = api.webkit_web_view_run_javascript {
                run(
                    hosted.web_view,
                    cscript.as_ptr(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
            }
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
        self.ensure_hosted(window);
        let (Ok(api), Some(hosted)) = (webkit_api(), &self.hosted) else {
            return;
        };
        let zoom = window.content_zoom();
        let x = f32::from(bounds.origin.x * zoom).round() as c_int;
        let y = f32::from(bounds.origin.y * zoom).round() as c_int;
        let w = f32::from(bounds.size.width * zoom).round().max(1.) as c_int;
        let h = f32::from(bounds.size.height * zoom).round().max(1.) as c_int;
        unsafe {
            (api.gtk_window_move)(hosted.gtk_window, x, y);
            (api.gtk_window_resize)(hosted.gtk_window, w, h);
            (api.gtk_widget_show_all)(hosted.gtk_window);
        }
        self.pump_gtk();
    }

    pub(crate) fn navigate(&mut self, url: &str) {
        if !is_allowed_navigation_url(url) {
            return;
        }
        self.pending_url = Some(url.to_owned());
        let (Ok(api), Some(hosted)) = (webkit_api(), &self.hosted) else {
            return;
        };
        if let Ok(curi) = CString::new(url) {
            unsafe { (api.webkit_web_view_load_uri)(hosted.web_view, curi.as_ptr()) };
        }
    }

    pub(crate) fn go_back(&mut self) {
        if let (Ok(api), Some(hosted)) = (webkit_api(), &self.hosted) {
            unsafe { (api.webkit_web_view_go_back)(hosted.web_view) };
        }
    }

    pub(crate) fn go_forward(&mut self) {
        if let (Ok(api), Some(hosted)) = (webkit_api(), &self.hosted) {
            unsafe { (api.webkit_web_view_go_forward)(hosted.web_view) };
        }
    }

    pub(crate) fn reload(&mut self) {
        if let (Ok(api), Some(hosted)) = (webkit_api(), &self.hosted) {
            unsafe { (api.webkit_web_view_reload)(hosted.web_view) };
        }
    }

    pub(crate) fn set_picker_active(&mut self, active: bool) {
        self.picker_active = active;
        if active {
            self.eval_js(PICKER_ACTIVATE_JS);
        } else {
            self.eval_js(PICKER_DEACTIVATE_JS);
        }
    }

    pub(crate) fn hide(&mut self) {
        if let (Ok(api), Some(hosted)) = (webkit_api(), &self.hosted) {
            unsafe { (api.gtk_widget_hide)(hosted.gtk_window) };
        }
    }

    pub(crate) fn take_events(&mut self) -> Vec<WebViewEvent> {
        self.pump_gtk();
        self.events
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    pub(crate) fn availability_note(&self) -> Option<&str> {
        self.unavailable_reason.as_deref()
    }
}
