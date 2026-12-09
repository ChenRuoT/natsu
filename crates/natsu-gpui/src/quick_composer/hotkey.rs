//! macOS application hotkeys via HIToolbox; no accessibility permission needed.
//! Windows registers a system-wide hotkey with `RegisterHotKey` on its own
//! thread. Linux has no global shortcut yet and says so.
#![cfg_attr(test, allow(dead_code))]
#[cfg(target_os = "macos")]
use std::ffi::c_void;
#[cfg(target_os = "macos")]
#[repr(C)]
struct EventType {
    class: u32,
    kind: u32,
}
#[cfg(target_os = "macos")]
#[repr(C)]
struct HotKeyId {
    signature: u32,
    id: u32,
}
#[cfg(target_os = "macos")]
type Handler = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;
#[cfg(target_os = "macos")]
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: Handler,
        count: u32,
        types: *const EventType,
        data: *mut c_void,
        reference: *mut *mut c_void,
    ) -> i32;
    fn RemoveEventHandler(reference: *mut c_void) -> i32;
    fn RegisterEventHotKey(
        code: u32,
        modifiers: u32,
        id: HotKeyId,
        target: *mut c_void,
        options: u32,
        reference: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(reference: *mut c_void) -> i32;
}
#[cfg(target_os = "macos")]
pub(super) struct Registration {
    hotkey: *mut c_void,
    handler: *mut c_void,
    sender: Box<async_channel::Sender<()>>,
}
#[cfg(target_os = "macos")]
unsafe extern "C" fn pressed(_next: *mut c_void, _event: *mut c_void, data: *mut c_void) -> i32 {
    // The box remains alive until its event handler is removed on the UI thread.
    let sender = unsafe { &*data.cast::<async_channel::Sender<()>>() };
    let _ = sender.try_send(());
    0
}
#[cfg(target_os = "macos")]
impl Registration {
    pub fn new(shortcut: &str) -> Result<(Self, async_channel::Receiver<()>), String> {
        let (code, mods) = parse(shortcut)?;
        let (tx, rx) = async_channel::bounded(1);
        let mut sender = Box::new(tx);
        let mut handler = std::ptr::null_mut();
        let mut hotkey = std::ptr::null_mut();
        // HIToolbox callbacks and registration are confined to GPUI's main thread.
        unsafe {
            let target = GetApplicationEventTarget();
            let event = EventType {
                class: u32::from_be_bytes(*b"keyb"),
                kind: 5,
            };
            let error = InstallEventHandler(
                target,
                pressed,
                1,
                &event,
                (&mut *sender as *mut async_channel::Sender<()>).cast(),
                &mut handler,
            );
            if error != 0 {
                return Err(natsu_core::i18n::tr_fmt(
                    "Could not register Quick composer ({error}).",
                    &[("error", &error)],
                ));
            }
            let error = RegisterEventHotKey(
                code,
                mods,
                HotKeyId {
                    signature: u32::from_be_bytes(*b"Mono"),
                    id: 1,
                },
                target,
                1,
                &mut hotkey,
            );
            if error != 0 {
                RemoveEventHandler(handler);
                return Err(natsu_core::i18n::tr(
                    "This shortcut is already in use. Choose another in Keybindings.",
                )
                .into());
            }
        }
        Ok((
            Self {
                hotkey,
                handler,
                sender,
            },
            rx,
        ))
    }
}
#[cfg(target_os = "macos")]
impl Drop for Registration {
    fn drop(&mut self) {
        unsafe {
            UnregisterEventHotKey(self.hotkey);
            RemoveEventHandler(self.handler);
        }
        let _ = &self.sender;
    }
}
#[cfg(target_os = "macos")]
fn parse(shortcut: &str) -> Result<(u32, u32), String> {
    let mut modifiers = 0;
    let mut key = None;
    for part in shortcut.split('-') {
        match part {
            "cmd" => modifiers |= 256,
            "shift" => modifiers |= 512,
            "alt" => modifiers |= 2048,
            "ctrl" => modifiers |= 4096,
            v => key = Some(v),
        }
    }
    let key = key.ok_or(natsu_core::i18n::tr("Choose a key for Quick composer."))?;
    let code = match key {
        "a" => 0,
        "s" => 1,
        "d" => 2,
        "f" => 3,
        "h" => 4,
        "g" => 5,
        "z" => 6,
        "x" => 7,
        "c" => 8,
        "v" => 9,
        "b" => 11,
        "q" => 12,
        "w" => 13,
        "e" => 14,
        "r" => 15,
        "y" => 16,
        "t" => 17,
        "1" => 18,
        "2" => 19,
        "3" => 20,
        "4" => 21,
        "6" => 22,
        "5" => 23,
        "equal" => 24,
        "9" => 25,
        "7" => 26,
        "minus" => 27,
        "8" => 28,
        "0" => 29,
        "o" => 31,
        "u" => 32,
        "i" => 34,
        "p" => 35,
        "l" => 37,
        "j" => 38,
        "k" => 40,
        "n" => 45,
        "m" => 46,
        "tab" => 48,
        "space" => 49,
        "backspace" => 51,
        "escape" => 53,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        _ => {
            return Err(
                natsu_core::i18n::tr("This Quick composer shortcut is not supported.").into(),
            );
        }
    };
    if modifiers == 0 {
        return Err(natsu_core::i18n::tr("Quick composer needs a modifier key.").into());
    }
    Ok((code, modifiers))
}

/// Windows: `RegisterHotKey` on a message-only window owned by a dedicated
/// thread, whose message loop forwards `WM_HOTKEY`.
#[cfg(windows)]
pub(super) struct Registration {
    window: usize,
    thread: Option<std::thread::JoinHandle<()>>,
}
#[cfg(windows)]
impl Registration {
    pub fn new(shortcut: &str) -> Result<(Self, async_channel::Receiver<()>), String> {
        let (key, modifiers) = windows::parse(shortcut)?;
        let (tx, rx) = async_channel::bounded(1);
        let (ready, started) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("natsu-hotkey".into())
            .spawn(move || windows::run(key, modifiers, tx, ready))
            .map_err(|error| windows::failed(&error))?;
        match started.recv() {
            Ok(Ok(window)) => Ok((
                Self {
                    window,
                    thread: Some(thread),
                },
                rx,
            )),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(error) => {
                let _ = thread.join();
                Err(windows::failed(&error))
            }
        }
    }
}
#[cfg(windows)]
impl Drop for Registration {
    /// Closing the window unregisters the hotkey and ends the thread.
    fn drop(&mut self) {
        let posted = windows::close(self.window);
        if let (Some(thread), true) = (self.thread.take(), posted) {
            let _ = thread.join();
        }
    }
}
#[cfg(windows)]
mod windows {
    use windows_sys::Win32::{
        Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{
                MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
                UnregisterHotKey,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
                HWND_MESSAGE, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, WM_CLOSE,
                WM_DESTROY, WM_HOTKEY, WNDCLASSEXW,
            },
        },
    };
    const HOTKEY_ID: i32 = 1;
    pub(super) fn failed(error: &dyn std::fmt::Display) -> String {
        natsu_core::i18n::tr_fmt(
            "Could not register Quick composer ({error}).",
            &[("error", error)],
        )
    }
    /// Asks the hotkey thread to close its window; false if it is gone.
    pub(super) fn close(window: usize) -> bool {
        // Posting to another thread's window is thread-safe.
        unsafe { PostMessageW(window as HWND, WM_CLOSE, 0, 0) != 0 }
    }
    pub(super) fn run(
        key: u32,
        modifiers: u32,
        pressed: async_channel::Sender<()>,
        ready: std::sync::mpsc::Sender<Result<usize, String>>,
    ) {
        let class: Vec<u16> = "NatsuHotkeyWindow"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // The window, its hotkey and the message loop all stay on this thread.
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
                    let _ = ready.send(Err(failed(&error)));
                    return;
                }
            }
            let window = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if window.is_null() {
                let _ = ready.send(Err(failed(&GetLastError())));
                return;
            }
            // MOD_NOREPEAT: holding the keys down opens the composer once.
            if RegisterHotKey(window, HOTKEY_ID, modifiers | MOD_NOREPEAT, key) == 0 {
                DestroyWindow(window);
                let _ = ready.send(Err(natsu_core::i18n::tr(
                    "This shortcut is already in use. Choose another in Keybindings.",
                )
                .into()));
                return;
            }
            let _ = ready.send(Ok(window as usize));
            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                if message.message == WM_HOTKEY {
                    let _ = pressed.try_send(());
                } else {
                    DispatchMessageW(&message);
                }
            }
        }
    }
    unsafe extern "system" fn window_proc(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // Runs on the hotkey thread, which owns the window and the hotkey.
        unsafe {
            if message == WM_DESTROY {
                UnregisterHotKey(window, HOTKEY_ID);
                PostQuitMessage(0);
                return 0;
            }
            DefWindowProcW(window, message, wparam, lparam)
        }
    }
    /// The macOS key names mapped to virtual-key codes and `MOD_*` flags.
    /// `cmd` is the Windows key, as GPUI and the Tauri app read it.
    pub(super) fn parse(shortcut: &str) -> Result<(u32, u32), String> {
        let mut modifiers = 0;
        let mut key = None;
        for part in shortcut.split('-') {
            match part {
                "cmd" | "super" | "win" => modifiers |= MOD_WIN,
                "shift" => modifiers |= MOD_SHIFT,
                "alt" => modifiers |= MOD_ALT,
                "ctrl" => modifiers |= MOD_CONTROL,
                v => key = Some(v),
            }
        }
        let key = key.ok_or(natsu_core::i18n::tr("Choose a key for Quick composer."))?;
        let code = match key.as_bytes() {
            [c @ b'a'..=b'z'] => u32::from(c.to_ascii_uppercase()),
            [c @ b'0'..=b'9'] => u32::from(*c),
            _ => match key {
                "equal" => 0xBB,
                "minus" => 0xBD,
                "tab" => 0x09,
                "space" => 0x20,
                "backspace" => 0x08,
                "escape" => 0x1B,
                "left" => 0x25,
                "up" => 0x26,
                "right" => 0x27,
                "down" => 0x28,
                _ => {
                    return Err(natsu_core::i18n::tr(
                        "This Quick composer shortcut is not supported.",
                    )
                    .into());
                }
            },
        };
        if modifiers == 0 {
            return Err(natsu_core::i18n::tr("Quick composer needs a modifier key.").into());
        }
        Ok((code, modifiers))
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn parse_maps_keys_and_modifiers() {
            assert_eq!(parse("cmd-shift-space"), Ok((0x20, MOD_WIN | MOD_SHIFT)));
            assert_eq!(
                parse("ctrl-alt-k"),
                Ok((u32::from(b'K'), MOD_CONTROL | MOD_ALT))
            );
            assert_eq!(parse("ctrl-7"), Ok((u32::from(b'7'), MOD_CONTROL)));
            assert_eq!(parse("alt-minus"), Ok((0xBD, MOD_ALT)));
            assert!(parse("k").is_err());
            assert!(parse("ctrl-f13").is_err());
            assert!(parse("ctrl-shift").is_err());
        }
    }
}
/// Linux has no global shortcut yet (X11 grabs or the XDG GlobalShortcuts
/// portal would be needed), so registration always fails and says so.
#[cfg(not(any(target_os = "macos", windows)))]
pub(super) enum Registration {}
#[cfg(not(any(target_os = "macos", windows)))]
impl Registration {
    pub fn new(_shortcut: &str) -> Result<(Self, async_channel::Receiver<()>), String> {
        Err(natsu_core::i18n::tr(
            "Global shortcuts for Quick composer are not supported on Linux yet.",
        )
        .into())
    }
}
