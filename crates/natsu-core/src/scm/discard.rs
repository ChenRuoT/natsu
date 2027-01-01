use super::{git_checked, git_output};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::Path,
    time::SystemTime,
};

const MAX_GIT_PATH_CHUNK_COUNT: usize = 200;
const MAX_GIT_PATH_CHUNK_BYTES: usize = 16_384;

pub(super) fn chunk_git_paths(
    paths: &[String],
    max_bytes: usize,
    max_count: usize,
) -> Vec<&[String]> {
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut current_bytes = 0usize;
    for (idx, path) in paths.iter().enumerate() {
        // Account for quoting and separating space on Windows CreateProcess command lines.
        let item_bytes = path.len() + 3;
        let count = idx - start;
        if count > 0 && (count >= max_count || current_bytes + item_bytes > max_bytes) {
            chunks.push(&paths[start..idx]);
            start = idx;
            current_bytes = 0;
        }
        current_bytes += item_bytes;
    }
    if start < paths.len() {
        chunks.push(&paths[start..]);
    }
    chunks
}

const CHANGED: &str = "Discard cancelled: repository or file changed";
const INVALID: &str = "Cannot safely identify Git discard paths";

fn read(root: &Path, args: &[&str]) -> Result<String, String> {
    decode(git_output(root, args).ok_or(INVALID)?)
}

fn decode(bytes: Vec<u8>) -> Result<String, String> {
    String::from_utf8(bytes).map_err(|_| INVALID.into())
}

#[test]
fn discard_all_rejects_non_utf8_status_before_parsing() {
    assert!(decode(b"? safe\0? \xff\0".to_vec()).is_err());
}

// Porcelain paths are repo-relative even with a subdirectory pathspec. Never
// round-trip these through the UI's display names, quoting or lossy decoding.
fn status(root: &Path, prefix: &str, paths: &[String]) -> Result<HashMap<String, String>, String> {
    let mut args = vec![
        "--literal-pathspecs",
        "status",
        "--porcelain=v2",
        "-z",
        "--untracked-files=all",
        "--no-renames",
        "--",
    ];
    if paths.is_empty() {
        args.push(".")
    } else {
        args.extend(paths.iter().map(String::as_str))
    }
    let raw = read(root, &args)?;
    let mut result = HashMap::new();
    if raw.is_empty() {
        return Ok(result);
    }
    for line in raw.strip_suffix('\0').ok_or(INVALID)?.split('\0') {
        let path = if let Some(path) = line.strip_prefix("? ") {
            if path.ends_with('/') {
                continue;
            } // nested repository
            path
        } else if line.starts_with("1 ") {
            let fields: Vec<_> = line.splitn(9, ' ').collect();
            if fields.len() != 9 || fields[1].len() != 2 || fields[..8].contains(&"") {
                return Err(INVALID.into());
            }
            if fields[2].starts_with('S') {
                continue;
            }
            if fields[2] != "N..." {
                return Err(INVALID.into());
            }
            fields[8]
        } else {
            // Includes unmerged paths and unexpected two-record renames.
            return Err(INVALID.into());
        };
        let relative = path.strip_prefix(prefix).ok_or(INVALID)?;
        if relative
            .split('/')
            .any(|s| matches!(s, "" | "." | "..") || s.eq_ignore_ascii_case(".git"))
            || (cfg!(windows)
                && (relative.contains(['\\', ':'])
                    || relative.split('/').any(|s| s.ends_with([' ', '.']))))
            || result
                .insert(relative.to_owned(), line.to_owned())
                .is_some()
        {
            // A staged deletion plus an untracked replacement can share a name.
            return Err(INVALID.into());
        }
    }
    Ok(result)
}

#[derive(PartialEq)]
struct Stamp {
    id: (u64, u64),
    len: u64,
    modified: SystemTime,
}

#[cfg(windows)]
fn identity(path: &Path, _: &fs::Metadata) -> std::io::Result<(u64, u64)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES,
    };
    let file = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file owns the handle throughout the call and info is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((
        info.dwVolumeSerialNumber.into(),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}
#[cfg(unix)]
fn identity(_: &Path, meta: &fs::Metadata) -> std::io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Ok((meta.dev(), meta.ino()))
}

fn stamp(root: &Path, relative: &str, deleted: bool) -> Result<Option<Stamp>, String> {
    let mut path = root.to_owned();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let meta = match fs::symlink_metadata(&path) {
            Err(e) if deleted && e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            other => other.map_err(|e| e.to_string())?,
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes()
                & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                != 0
            {
                return Err(CHANGED.into());
            }
        }
        if parts.peek().is_some() {
            if !meta.is_dir() {
                return Err(CHANGED.into());
            }
        } else if meta.is_file() && !deleted {
            return Ok(Some(Stamp {
                id: identity(&path, &meta).map_err(|e| e.to_string())?,
                len: meta.len(),
                modified: meta.modified().map_err(|e| e.to_string())?,
            }));
        }
    }
    Err(CHANGED.into())
}

pub(super) fn run(root: &Path) -> Result<(), String> {
    execute(root, || {})
}

pub(super) fn execute(root: &Path, after_snapshot: impl FnOnce()) -> Result<(), String> {
    let prefix = if root.join(".git").exists() {
        String::new()
    } else {
        read(root, &["rev-parse", "--show-prefix"])?
            .strip_suffix('\n')
            .ok_or(INVALID)?
            .to_owned()
    };
    let records = status(root, &prefix, &[])?;
    let mut stamps = HashMap::new();
    // Zero denotes restore. Clean in batches of equal repo-relative depth:
    // even without -d, Git clean recurses into an explicitly named directory.
    let mut batches: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for (path, line) in &records {
        let depth = if line.starts_with("? ") {
            prefix.matches('/').count() + path.matches('/').count() + 1
        } else {
            match line.as_bytes()[3] {
                b'.' => continue,
                b'M' | b'D' => 0,
                _ => return Err(INVALID.into()),
            }
        };
        stamps.insert(
            path,
            stamp(root, path, depth == 0 && line.as_bytes()[3] == b'D')?,
        );
        batches.entry(depth).or_default().push(path.clone());
    }
    after_snapshot();
    for (depth, mut paths) in batches {
        paths.sort();
        for chunk in chunk_git_paths(&paths, MAX_GIT_PATH_CHUNK_BYTES, MAX_GIT_PATH_CHUNK_COUNT) {
            let current = status(root, &prefix, chunk)?;
            if current.len() != chunk.len() {
                return Err(CHANGED.into());
            }
            for path in chunk {
                let old = &stamps[path];
                if current.get(path) != records.get(path)
                    || stamp(root, path, old.is_none())? != *old
                {
                    return Err(CHANGED.into());
                }
            }
            apply_batch(root, depth, chunk)?;
        }
    }
    Ok(())
}

// Git rechecks the index and excludes while cleaning. It cannot condition
// unlink on a file ID, so a same-name replacement after stamp() is still a race.
pub(super) fn apply_batch(root: &Path, depth: usize, chunk: &[String]) -> Result<(), String> {
    let exclude = format!("/{}", "*/".repeat(depth));
    let mut args = if depth == 0 {
        vec![
            "--literal-pathspecs",
            "restore",
            "--worktree",
            "--no-recurse-submodules",
            "--",
        ]
    } else {
        vec!["--literal-pathspecs", "clean", "-f", "-e", &exclude, "--"]
    };
    args.extend(chunk.iter().map(String::as_str));
    git_checked(root, &args)
}
