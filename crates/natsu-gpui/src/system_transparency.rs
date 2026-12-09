//! Windows' Settings > Personalization > Colors > Transparency effects.
//!
//! With the setting off, DWM stops blurring and fills an acrylic window with
//! its tint, which GPUI sets to black. The theme's translucent shell over
//! that comes out almost black, so glass falls back to the solid theme until
//! the setting is turned back on. The setting changes without a light/dark
//! change, so GPUI's appearance callback never fires; a thread watches the
//! registry value instead and repaints the windows.
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(true);

/// Whether the system draws transparency effects. Always true where there
/// is no such setting.
pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

#[cfg(windows)]
mod watch {
    use windows_sys::Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_READ, REG_NOTIFY_CHANGE_LAST_SET,
            RRF_RT_REG_DWORD, RegCloseKey, RegGetValueW, RegNotifyChangeKeyValue, RegOpenKeyExW,
        },
    };

    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    const VALUE: &str = "EnableTransparency";

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    /// `EnableTransparency`; on when Windows has not written it.
    pub(super) fn read() -> bool {
        let (key, value) = (wide(KEY), wide(VALUE));
        let mut data = 1u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut data as *mut u32).cast(),
                &mut size,
            )
        };
        status != ERROR_SUCCESS || data != 0
    }

    /// Blocks until a value under the key changes. False when the key
    /// cannot be watched.
    fn wait(key: HKEY) -> bool {
        let status = unsafe {
            RegNotifyChangeKeyValue(key, 0, REG_NOTIFY_CHANGE_LAST_SET, std::ptr::null_mut(), 0)
        };
        status == ERROR_SUCCESS
    }

    /// Calls `changed` with the new setting each time it flips.
    pub(super) fn run(changed: impl Fn(bool)) {
        let name = wide(KEY);
        let mut key: HKEY = std::ptr::null_mut();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                name.as_ptr(),
                0,
                KEY_NOTIFY | KEY_READ,
                &mut key,
            )
        };
        if status != ERROR_SUCCESS {
            return;
        }
        while wait(key) {
            changed(read());
        }
        unsafe { RegCloseKey(key) };
    }
}

/// Reads the setting and follows it for the life of the app.
#[cfg(windows)]
pub(crate) fn start(cx: &mut gpui::App) {
    ENABLED.store(watch::read(), Ordering::Relaxed);
    let (sender, changes) = async_channel::bounded::<()>(1);
    let spawned = std::thread::Builder::new()
        .name("natsu-transparency".into())
        .spawn(move || {
            watch::run(|enabled| {
                if ENABLED.swap(enabled, Ordering::Relaxed) != enabled {
                    let _ = sender.try_send(());
                }
            })
        });
    if spawned.is_err() {
        return;
    }
    cx.spawn(async move |cx| {
        while changes.recv().await.is_ok() {
            // Each window picks its backdrop and theme fills as it renders.
            let _ = cx.update(|cx| cx.refresh_windows());
        }
    })
    .detach();
}

#[cfg(not(windows))]
pub(crate) fn start(_: &mut gpui::App) {}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn the_setting_reads_without_failing() {
        // Either value is valid; reading must not panic or block.
        let _ = super::watch::read();
    }
}
