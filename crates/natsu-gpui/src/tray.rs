//! Tray icon: the way back to windows that Close to tray hid.
//!
//! Windows only, following `src-tauri/src/tray.rs`. A hidden window shows the
//! notification-area icon from its own thread and message loop, so the menu
//! works while GPUI is busy. A double-click shows Natsu; the right-click menu
//! has Show Natsu, Quick Composer and Quit. macOS keeps its status item in
//! `monos/status.rs`, and Linux has no tray yet.
// Only Windows constructs a tray, and tests never do.
#![cfg_attr(any(not(windows), test), allow(dead_code))]

/// Menu texts. The caller passes them translated and calls
/// [`Tray::set_labels`] again when the interface language changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TrayLabels {
    pub show: String,
    pub quick_composer: String,
    pub quit: String,
    /// What Natsu waits for before it quits, with the item that keeps it
    /// running, while it does.
    pub waiting: Option<(String, String)>,
}

impl TrayLabels {
    /// The labels in the current interface language.
    pub(crate) fn current(waiting: Option<String>) -> Self {
        use natsu_core::i18n::tr;
        Self {
            show: tr("Show Natsu").into(),
            quick_composer: tr("Quick Composer").into(),
            quit: if waiting.is_some() {
                tr("Quit Now").into()
            } else {
                tr("Quit Natsu").into()
            },
            waiting: waiting.map(|status| (status, tr("Keep Natsu Running").into())),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrayEvent {
    Show,
    QuickComposer,
    KeepRunning,
    Quit,
}

/// A menu item's text as a NUL-terminated UTF-16 string. `&` would underline
/// the next letter as a mnemonic, so it is doubled to show as itself.
fn menu_text(label: &str) -> Vec<u16> {
    label
        .replace('&', "&&")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect()
}

/// The screen point packed into a version 4 tray callback's `wParam`, as
/// signed 16-bit coordinates (screens left of or above the primary one are
/// negative).
fn anchor(wparam: usize) -> (i32, i32) {
    let x = (wparam & 0xffff) as u16 as i16;
    let y = ((wparam >> 16) & 0xffff) as u16 as i16;
    (i32::from(x), i32::from(y))
}

#[cfg(windows)]
#[cfg_attr(test, allow(unused_imports))]
pub(crate) use windows::{Tray, new};

#[cfg(windows)]
mod windows {
    use super::{TrayEvent, TrayLabels, anchor, menu_text};
    use std::{
        cell::RefCell,
        sync::{Arc, Mutex, mpsc},
        thread::JoinHandle,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION,
                NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
                DestroyMenu, DestroyWindow, DispatchMessageW, GetMessageW, GetSystemMetrics, HICON,
                IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, LoadIconW, LoadImageW, MF_GRAYED,
                MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
                RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON, SetForegroundWindow,
                SetMenuDefaultItem, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
                TranslateMessage, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK,
                WM_NULL, WNDCLASSEXW, WS_EX_TOOLWINDOW,
            },
        },
    };

    /// The message the shell sends for clicks on the icon.
    const CALLBACK: u32 = WM_APP + 1;
    const ICON_ID: u32 = 1;
    /// Enter or Space on the icon while it has keyboard focus (`NINF_KEY`).
    const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
    const SHOW: usize = 1;
    const QUICK_COMPOSER: usize = 2;
    const QUIT: usize = 3;
    const KEEP_RUNNING: usize = 4;
    /// GPUI and the installer load the app icon from resource ID 1 (build.rs).
    const APP_ICON: u16 = 1;

    /// What the window procedure needs. It lives on the tray thread, which
    /// owns the window, so every callback reaches it there.
    struct State {
        events: async_channel::Sender<TrayEvent>,
        labels: Arc<Mutex<TrayLabels>>,
        icon: HICON,
        /// `LoadIconW`'s stock icon is shared and must not be destroyed.
        owns_icon: bool,
        /// Explorer broadcasts this after it restarts; the icon must be added
        /// again.
        taskbar_created: u32,
    }

    thread_local! {
        static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    }

    pub(crate) struct Tray {
        window: usize,
        labels: Arc<Mutex<TrayLabels>>,
        thread: Option<JoinHandle<()>>,
    }

    pub(crate) fn new(
        labels: TrayLabels,
    ) -> Result<(Tray, async_channel::Receiver<TrayEvent>), String> {
        let labels = Arc::new(Mutex::new(labels));
        let (events, receiver) = async_channel::unbounded();
        let (ready, started) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("natsu-tray".into())
            .spawn({
                let labels = labels.clone();
                move || run(labels, events, ready)
            })
            .map_err(|error| format!("Could not start the tray thread: {error}"))?;
        match started.recv() {
            Ok(Ok(window)) => Ok((
                Tray {
                    window,
                    labels,
                    thread: Some(thread),
                },
                receiver,
            )),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = thread.join();
                Err("The tray thread stopped before it added the icon.".into())
            }
        }
    }

    impl Tray {
        /// The next menu that opens uses these texts.
        pub(crate) fn set_labels(&self, labels: TrayLabels) {
            *self.labels.lock().unwrap_or_else(|e| e.into_inner()) = labels;
        }
    }

    impl Drop for Tray {
        /// Closing the window removes the icon (`WM_DESTROY`) and ends the
        /// thread's message loop, which then releases the icon handle.
        fn drop(&mut self) {
            // The window belongs to the tray thread; posting is thread-safe.
            let posted = unsafe { PostMessageW(self.window as HWND, WM_CLOSE, 0, 0) } != 0;
            if let (Some(thread), true) = (self.thread.take(), posted) {
                let _ = thread.join();
            }
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn run(
        labels: Arc<Mutex<TrayLabels>>,
        events: async_channel::Sender<TrayEvent>,
        ready: mpsc::Sender<Result<usize, String>>,
    ) {
        let class = wide("NatsuTrayWindow");
        // Every call below is made on this thread, which owns the window.
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let window_class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            if RegisterClassExW(&window_class) == 0 {
                let error = GetLastError();
                if error != ERROR_CLASS_ALREADY_EXISTS {
                    let _ = ready.send(Err(format!(
                        "Could not register the tray window class (error {error})."
                    )));
                    return;
                }
            }
            let (icon, owns_icon) = load_icon(instance);
            let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
            STATE.with(|state| {
                *state.borrow_mut() = Some(State {
                    events,
                    labels,
                    icon,
                    owns_icon,
                    taskbar_created,
                })
            });
            // A hidden top-level window rather than a message-only one: only
            // top-level windows receive the TaskbarCreated broadcast, and the
            // popup menu needs a window that can take the foreground.
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if window.is_null() {
                let error = GetLastError();
                release();
                let _ = ready.send(Err(format!(
                    "Could not create the tray window (error {error})."
                )));
                return;
            }
            if !add_icon(window, icon) {
                DestroyWindow(window);
                release();
                let _ = ready.send(Err("Windows did not accept the tray icon.".into()));
                return;
            }
            let _ = ready.send(Ok(window as usize));
            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            release();
        }
    }

    /// Drops the thread's state and destroys the icon handle it owns.
    fn release() {
        let state = STATE.with(|state| state.borrow_mut().take());
        if let Some(state) = state.filter(|state| state.owns_icon) {
            // The icon was loaded for this tray and nothing else uses it.
            unsafe { DestroyIcon(state.icon) };
        }
    }

    /// The app icon at the small-icon size, or the stock application icon
    /// when the executable has none (test binaries).
    fn load_icon(instance: *mut std::ffi::c_void) -> (HICON, bool) {
        // Reads resource ID 1 of this executable; no handle is retained.
        unsafe {
            let icon = LoadImageW(
                instance,
                APP_ICON as usize as *const u16,
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_DEFAULTCOLOR,
            );
            if !icon.is_null() {
                return (icon, true);
            }
            (LoadIconW(std::ptr::null_mut(), IDI_APPLICATION), false)
        }
    }

    fn icon_data(window: HWND) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: ICON_ID,
            ..Default::default()
        }
    }

    fn add_icon(window: HWND, icon: HICON) -> bool {
        let mut data = icon_data(window);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = CALLBACK;
        data.hIcon = icon;
        for (slot, unit) in data.szTip.iter_mut().zip("Natsu".encode_utf16()) {
            *slot = unit;
        }
        // `data` outlives both calls; the shell copies what it needs.
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &data) == 0 {
                return false;
            }
            // Version 4 reports the click position and keyboard selection.
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
        true
    }

    fn send(event: TrayEvent) {
        STATE.with(|state| {
            if let Some(state) = state.borrow().as_ref() {
                let _ = state.events.try_send(event);
            }
        });
    }

    fn show_menu(window: HWND, wparam: WPARAM) {
        // Copied out so no borrow is held while the menu runs its own loop.
        let Some(labels) = STATE.with(|state| {
            state.borrow().as_ref().map(|state| {
                state
                    .labels
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
            })
        }) else {
            return;
        };
        let (x, y) = anchor(wparam);
        let show = menu_text(&labels.show);
        let quick_composer = menu_text(&labels.quick_composer);
        let quit = menu_text(&labels.quit);
        let waiting = labels
            .waiting
            .as_ref()
            .map(|(status, keep)| (menu_text(status), menu_text(keep)));
        // The menu is created, shown and destroyed here on the tray thread.
        let command = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            AppendMenuW(menu, MF_STRING, SHOW, show.as_ptr());
            AppendMenuW(menu, MF_STRING, QUICK_COMPOSER, quick_composer.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            if let Some((status, keep)) = &waiting {
                AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, status.as_ptr());
                AppendMenuW(menu, MF_STRING, KEEP_RUNNING, keep.as_ptr());
            }
            AppendMenuW(menu, MF_STRING, QUIT, quit.as_ptr());
            SetMenuDefaultItem(menu, SHOW as u32, 0);
            // Without the foreground the menu would not close when the user
            // clicks elsewhere, and the WM_NULL afterwards lets a second
            // right-click open it again (Q135788).
            SetForegroundWindow(window);
            let command = TrackPopupMenuEx(
                menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                x,
                y,
                window,
                std::ptr::null(),
            );
            PostMessageW(window, WM_NULL, 0, 0);
            DestroyMenu(menu);
            command as usize
        };
        match command {
            SHOW => send(TrayEvent::Show),
            QUICK_COMPOSER => send(TrayEvent::QuickComposer),
            KEEP_RUNNING => send(TrayEvent::KeepRunning),
            QUIT => send(TrayEvent::Quit),
            _ => {}
        }
    }

    unsafe extern "system" fn window_proc(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            CALLBACK => {
                // Version 4 puts the event in the low word of lParam.
                match (lparam as usize & 0xffff) as u32 {
                    WM_LBUTTONDBLCLK | NIN_KEYSELECT => send(TrayEvent::Show),
                    WM_CONTEXTMENU => show_menu(window, wparam),
                    _ => {}
                }
                0
            }
            WM_DESTROY => {
                // The window is being destroyed on its own thread.
                unsafe {
                    Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
                    PostQuitMessage(0);
                }
                0
            }
            _ => {
                let restarted = STATE.with(|state| {
                    state
                        .borrow()
                        .as_ref()
                        .filter(|state| state.taskbar_created != 0)
                        .filter(|state| message == state.taskbar_created)
                        .map(|state| state.icon)
                });
                if let Some(icon) = restarted {
                    add_icon(window, icon);
                    return 0;
                }
                // Default handling for the tray thread's own window.
                unsafe { DefWindowProcW(window, message, wparam, lparam) }
            }
        }
    }
}

#[cfg(not(windows))]
pub(crate) struct Tray;

/// Only Windows has this tray; macOS uses its status item.
#[cfg(not(windows))]
pub(crate) fn new(
    _labels: TrayLabels,
) -> Result<(Tray, async_channel::Receiver<TrayEvent>), String> {
    Err(if cfg!(target_os = "macos") {
        "The tray icon is Windows-only; macOS uses the status item in monos/status.rs.".into()
    } else {
        "The tray icon is not available on Linux yet.".into()
    })
}

#[cfg(not(windows))]
impl Tray {
    pub(crate) fn set_labels(&self, _labels: TrayLabels) {}
}

#[cfg(test)]
mod tests {
    use super::{anchor, menu_text};

    #[test]
    fn menu_text_escapes_mnemonics_and_ends_with_nul() {
        assert_eq!(
            String::from_utf16(&menu_text("Save & Quit")).unwrap(),
            "Save && Quit\0"
        );
        assert_eq!(menu_text("显示"), vec![0x663e, 0x793a, 0]);
    }

    #[test]
    fn anchor_reads_signed_coordinates() {
        assert_eq!(anchor(0x0020_0010), (16, 32));
        // A monitor left of the primary one: x = -10.
        assert_eq!(anchor(0x0005_fff6), (-10, 5));
    }
}
