//! Windows may create a pin from a running window without the original
//! shortcut arguments. Give Explorer the identity and relaunch command of
//! the selected data store before it creates that pin.
use std::{path::Path, sync::OnceLock};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, PROPERTYKEY, WPARAM},
        Storage::EnhancedStorage::{
            PKEY_AppUserModel_ID, PKEY_AppUserModel_RelaunchCommand,
            PKEY_AppUserModel_RelaunchDisplayNameResource,
        },
        System::{
            Com::StructuredStorage::{PROPVARIANT, PVCHF_DEFAULT, PropVariantChangeType},
            Variant::VT_LPWSTR,
        },
        UI::{
            Shell::{
                DefSubclassProc,
                PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
                RemoveWindowSubclass, SetWindowSubclass,
            },
            WindowsAndMessaging::WM_DESTROY,
        },
    },
    core::Result,
};

#[derive(Clone, Copy)]
pub(crate) struct Identity {
    pub id: &'static str,
    pub name: &'static str,
    flag: Option<&'static str>,
}

impl Identity {
    fn for_store(use_natsu: bool, custom: bool) -> Self {
        if use_natsu {
            Self {
                id: natsu_core::app_update::APP_ID,
                name: natsu_core::app_update::APP_NAME,
                flag: (!custom).then_some("--natsu-data"),
            }
        } else {
            Self {
                id: crate::notifications::DEV_APP_ID,
                name: "Natsu Development",
                flag: Some("--dev-data"),
            }
        }
    }

    fn command(self, exe: &Path) -> Option<String> {
        // Never replay --cwd, fixture arguments or a custom database path.
        let flag = self.flag?;
        let exe = natsu_core::instance::strip_verbatim(exe.to_str()?);
        Some(format!(r#""{exe}" {flag}"#))
    }
}

static IDENTITY: OnceLock<Identity> = OnceLock::new();

pub(crate) fn identity() -> Identity {
    IDENTITY
        .get()
        .copied()
        .unwrap_or_else(|| Identity::for_store(!cfg!(debug_assertions), false))
}

pub(crate) fn initialize(cx: &gpui::App, use_natsu: bool, database: &Path) {
    let app = IDENTITY.get_or_init(|| {
        Identity::for_store(
            use_natsu,
            use_natsu && database != natsu_core::store::natsu_database(),
        )
    });
    cx.set_app_identity(app.id, app.name);
}

pub(crate) fn configure(window: &gpui::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let app = identity();
    let Some(command) = std::env::current_exe()
        .ok()
        .and_then(|exe| app.command(&exe))
    else {
        return;
    };
    // SAFETY: GPUI lends this live HWND on its owning UI thread.
    if let Err(error) = unsafe { install(HWND(handle.hwnd.get() as *mut _), app, &command) } {
        eprintln!("Could not configure taskbar relaunch: {error}");
    }
}

const KEYS: [PROPERTYKEY; 3] = [
    PKEY_AppUserModel_RelaunchCommand,
    PKEY_AppUserModel_RelaunchDisplayNameResource,
    PKEY_AppUserModel_ID,
];

unsafe fn install(hwnd: HWND, app: Identity, command: &str) -> Result<()> {
    // SAFETY: The caller owns a live window on this thread. Install cleanup
    // before setting any properties, including when a later SetValue fails.
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd)?;
        SetWindowSubclass(hwnd, Some(on_destroy), 1, 0).ok()?;
        // Setting the ID publishes the relaunch properties to Explorer, so
        // supply the command and its required display name first.
        for (key, text) in KEYS.iter().zip([command, app.name, app.id]) {
            let mut value = PROPVARIANT::default();
            PropVariantChangeType(
                &mut value,
                &PROPVARIANT::from(text),
                PVCHF_DEFAULT,
                VT_LPWSTR,
            )?;
            store.SetValue(key, &value)?;
        }
    }
    Ok(())
}

unsafe extern "system" fn on_destroy(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: Windows invokes the subclass on the owning thread before
    // destroying the HWND. The window property store needs explicit VT_EMPTY.
    unsafe {
        if message == WM_DESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(on_destroy), id);
            if let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd) {
                for key in KEYS.iter().rev() {
                    let _ = store.SetValue(key, &PROPVARIANT::default());
                }
            }
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow};

    #[test]
    fn one_executable_can_relaunch_both_stores_without_replaying_private_arguments() {
        let exe = Path::new(r"\\?\C:\Apps with spaces\夏\natsu-gpui.exe");
        let desktop = Identity::for_store(true, false);
        let dev = Identity::for_store(false, false);
        assert_ne!(desktop.id, dev.id);
        assert_ne!(desktop.name, dev.name);
        assert_eq!(desktop.id, natsu_core::app_update::APP_ID);
        assert_eq!(
            desktop.command(exe).unwrap(),
            r#""C:\Apps with spaces\夏\natsu-gpui.exe" --natsu-data"#
        );
        assert_eq!(
            dev.command(exe).unwrap(),
            r#""C:\Apps with spaces\夏\natsu-gpui.exe" --dev-data"#
        );
        assert!(Identity::for_store(true, true).command(exe).is_none());
    }

    #[test]
    fn hidden_window_exposes_the_selected_pin_properties() {
        use std::ptr::{null, null_mut};
        // SAFETY: The test creates and destroys each hidden window on this
        // thread. No actual shortcut, registry entry or taskbar pin is made.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            for desktop in [false, true] {
                let hwnd = HWND(CreateWindowExW(
                    0,
                    windows_sys::core::w!("STATIC"),
                    null(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                ));
                assert!(!hwnd.0.is_null());
                let app = Identity::for_store(desktop, false);
                let command = app.command(Path::new(r"C:\Apps\Natsu.exe")).unwrap();
                install(hwnd, app, &command).unwrap();
                let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).unwrap();
                for (key, expected) in KEYS.iter().zip([command.as_str(), app.name, app.id]) {
                    let value = store.GetValue(key).unwrap();
                    assert_eq!(
                        windows::core::BSTR::try_from(&value).unwrap().to_string(),
                        expected
                    );
                }
                drop(store);
                assert_ne!(DestroyWindow(hwnd.0), 0);
            }
            CoUninitialize();
        }
    }
}
