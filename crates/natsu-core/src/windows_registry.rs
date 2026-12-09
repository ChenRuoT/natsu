//! Registry values Windows copies into every new process's environment, and
//! the Apps & Features install entries. Ported from `src-tauri/src/windows.rs`.
//!
//! A running app keeps the environment it started with, so a PATH an installer
//! (or `setx`) wrote after Natsu launched is only visible here.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ,
};

const MACHINE_ENVIRONMENT: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";
const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL_WOW64: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

/// A string value. `REG_EXPAND_SZ` data such as `%USERPROFILE%\bin` comes
/// back expanded against our own environment, as Windows does at logon.
fn string(root: HKEY, subkey: &str, name: &str) -> Option<String> {
    let subkey = wide(subkey);
    let name = wide(name);
    let mut buffer = vec![0u16; 512];
    // Expansion can outgrow the size the first call reported, so retry a
    // few times with whatever is larger.
    for _ in 0..6 {
        let mut bytes = (buffer.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                root,
                subkey.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if status == ERROR_MORE_DATA {
            let wanted = (bytes as usize).div_ceil(2);
            buffer.resize(wanted.max(buffer.len() * 2), 0);
            continue;
        }
        if status != ERROR_SUCCESS {
            return None;
        }
        // The reported size is the stored, unexpanded one. Expansion can
        // shrink the text (`%SystemRoot%` is longer than `C:\WINDOWS`),
        // leaving stale bytes after the terminator, so stop at the first NUL.
        let end = buffer
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(buffer.len());
        buffer.truncate(end);
        let value = String::from_utf16(&buffer).ok()?;
        return (!value.is_empty()).then_some(value);
    }
    None
}

/// A per-user environment variable (`HKCU\Environment`).
pub fn user_environment(name: &str) -> Option<String> {
    string(HKEY_CURRENT_USER, "Environment", name)
}

/// A system environment variable.
pub fn machine_environment(name: &str) -> Option<String> {
    string(HKEY_LOCAL_MACHINE, MACHINE_ENVIRONMENT, name)
}

/// A string value under `HKEY_CURRENT_USER`.
pub fn user_string(subkey: &str, name: &str) -> Option<String> {
    string(HKEY_CURRENT_USER, subkey, name)
}

/// `InstallLocation` of each installed program, per-user or machine-wide
/// (64-bit and 32-bit views), whose Apps & Features name is exactly
/// `display_name`.
pub fn install_locations(display_name: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for (root, base) in [
        (HKEY_CURRENT_USER, UNINSTALL),
        (HKEY_LOCAL_MACHINE, UNINSTALL),
        (HKEY_LOCAL_MACHINE, UNINSTALL_WOW64),
    ] {
        for key in subkeys(root, base) {
            let entry = format!(r"{base}\{key}");
            if string(root, &entry, "DisplayName").as_deref() != Some(display_name) {
                continue;
            }
            if let Some(location) = string(root, &entry, "InstallLocation") {
                let path = PathBuf::from(location.trim().trim_matches('"'));
                if !found.contains(&path) {
                    found.push(path);
                }
            }
        }
    }
    found
}

fn subkeys(root: HKEY, path: &str) -> Vec<String> {
    let path = wide(path);
    let mut key: HKEY = null_mut();
    if unsafe { RegOpenKeyExW(root, path.as_ptr(), 0, KEY_READ, &mut key) } != ERROR_SUCCESS {
        return Vec::new();
    }
    let mut names = Vec::new();
    // Registry key names are at most 255 characters.
    let mut buffer = [0u16; 256];
    let mut index = 0;
    loop {
        let mut len = buffer.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                key,
                index,
                buffer.as_mut_ptr(),
                &mut len,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        index += 1;
        if status == ERROR_SUCCESS {
            names.push(String::from_utf16_lossy(&buffer[..len as usize]));
        } else if status != ERROR_MORE_DATA {
            break;
        }
    }
    unsafe { RegCloseKey(key) };
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_system_path_expanded() {
        let path = machine_environment("Path").expect("system PATH");
        assert!(!path.contains("%SystemRoot%"), "{path}");
        assert!(!path.contains('\0'), "{path:?}");
        assert!(path.to_ascii_lowercase().contains(r"\system32"), "{path}");
        if let Some(user) = user_environment("Path") {
            assert!(!user.contains('\0'), "{user:?}");
        }
    }

    #[test]
    fn missing_values_and_programs_are_empty() {
        assert_eq!(user_environment("NATSU_SURELY_UNSET_VARIABLE"), None);
        assert_eq!(
            user_string(r"Software\NatsuSurelyMissing", "Directory"),
            None
        );
        assert!(install_locations("Natsu Surely Not Installed").is_empty());
    }

    #[test]
    fn lists_uninstall_entries() {
        assert!(!subkeys(HKEY_LOCAL_MACHINE, UNINSTALL).is_empty());
    }
}
