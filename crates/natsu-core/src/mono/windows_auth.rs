//! Both Windows desktops share this migration. Codex refuses to replace
//! credentials with multiple hard links, including from the ordinary CLI.
use std::{fs, path::Path};

pub(crate) const NAMES: [&str; 2] = ["auth.json", ".credentials.json"];

/// Tauri can be creating either directory. Reject redirects before creating
/// the account subdirectory or syncing any files into an existing home.
pub(crate) fn check_storage(home: &Path) -> Result<(), String> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    for dir in home.ancestors().take(2) {
        let meta = match fs::symlink_metadata(dir) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
        };
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err("Unexpected redirected Mono storage directory".into());
        }
    }
    Ok(())
}

fn detach(source: &Path, home: &Path) -> Result<(), String> {
    check_storage(home)?;
    let private = home.canonicalize().map_err(|e| e.to_string())?;
    if private.starts_with(source) || source.starts_with(&private) {
        return Err("Mono storage overlaps the Codex account directory".into());
    }
    let mut result = Ok(());
    for name in NAMES {
        if let Err(e) = remove_if_same_file(&home.join(name), &source.join(name)) {
            result = Err(e);
        }
    }
    result
}

/// Run before any Mono is opened, including inactive accounts.
pub fn repair(data: &Path, default: Option<&Path>) {
    let Ok(accounts) = fs::read_dir(data.join("codex-monos")) else {
        return;
    };
    for entry in accounts.flatten() {
        let id = entry.file_name();
        let source = if id.eq_ignore_ascii_case("default") {
            let Some(path) = default else { continue };
            path.to_owned()
        } else {
            data.join("provider-accounts/codex").join(id)
        };
        if let Ok(source) = source.canonicalize() {
            if let Err(error) = detach(&source, &entry.path()) {
                eprintln!("Cannot detach legacy Mono credentials: {error}");
            }
        }
    }
}

pub(crate) fn prepare(source: &Path, home: &Path) -> Result<(), String> {
    prepare_with(source, home, |from, to| {
        std::os::windows::fs::symlink_file(from, to)
    })
}

pub(super) fn prepare_with(
    source: &Path,
    home: &Path,
    link: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    let source = source.canonicalize().map_err(|e| e.to_string())?;
    detach(&source, home)?;
    for name in NAMES {
        let from = source.join(name);
        let to = home.join(name);
        // read_link may strip the verbatim Windows prefix. Resolve only
        // the parent, so the comparison also works after logout.
        let points_to_account = || {
            fs::read_link(&to).is_ok_and(|link| {
                link.is_absolute()
                    && link.file_name() == from.file_name()
                    && link.parent().and_then(|p| p.canonicalize().ok()).as_ref() == Some(&source)
            })
        };
        if points_to_account() {
            continue;
        }
        if fs::symlink_metadata(&to).is_ok() {
            return Err(format!(
                "Refusing to replace an independent Mono credential: {}",
                to.display()
            ));
        }
        // A file symlink can be dangling until the first login. Without
        // one, a login from the Mono would create a private, divergent file.
        if let Err(e) = link(&from, &to) {
            if points_to_account() {
                continue;
            }
            // An absent secondary file or a keyring-only account need not
            // block launch on systems without file symlink privileges.
            if !from.try_exists().map_err(|error| error.to_string())? {
                continue;
            }
            if e.raw_os_error()
                == Some(windows_sys::Win32::Foundation::ERROR_PRIVILEGE_NOT_HELD as i32)
            {
                return Err(format!("Codex Mono requires Windows file symlink permission (Developer Mode). Cannot link {name}: {e}"));
            }
            return Err(format!("Cannot link Codex Mono credential {name}: {e}"));
        }
    }
    Ok(())
}

// Delete through the verified handle, never by a second path lookup.
// Do not follow a file symlink to the account credential itself.
pub(crate) fn remove_if_same_file(path: &Path, reference: &Path) -> Result<(), String> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileDispositionInfo, GetFileInformationByHandle, SetFileInformationByHandle,
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    fn identity(file: &std::fs::File) -> Option<(u32, u64)> {
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) };
        if ok == 0 || info.nNumberOfLinks < 2 {
            return None;
        }
        let index = ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64;
        Some((info.dwVolumeSerialNumber, index))
    }

    // FileDispositionInfo requires DELETE access on the handle; plain read
    // access (GENERIC_READ via `.read(true)`) does not include it.
    fn open_shared(path: &Path, access: u32) -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new()
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .access_mode(FILE_READ_ATTRIBUTES | access)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(path)
    }

    let target = match open_shared(path, DELETE) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            // A busy *private* session index lock is normal. No deletion
            // is needed if it could not be a surviving hard link.
            if open_shared(path, 0)
                .ok()
                .as_ref()
                .and_then(identity)
                .is_none()
            {
                return Ok(());
            }
            return Err(format!(
                "Cannot detach legacy Mono file {}: {error}",
                path.display()
            ));
        }
    };
    let Some(target_id) = identity(&target) else {
        return Ok(());
    };
    let reference = match open_shared(reference, 0) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "Cannot check legacy Mono file {}: {error}",
                path.display()
            ))
        }
    };
    if identity(&reference) != Some(target_id) {
        return Ok(());
    }

    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    let ok = unsafe {
        SetFileInformationByHandle(
            target.as_raw_handle() as _,
            FileDispositionInfo,
            &disposition as *const FILE_DISPOSITION_INFO as *const core::ffi::c_void,
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}
