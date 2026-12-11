//! Read desktop webview localStorage without writing WebKit or WebView2 files.
use super::DesktopPreferences;
#[cfg(any(target_os = "macos", target_os = "linux", test))]
use rusqlite::{types::ValueRef, Connection, OpenFlags};
#[cfg(any(windows, test))]
use std::path::PathBuf;
use std::{collections::BTreeMap, path::Path};

impl DesktopPreferences {
    pub(super) fn load_installed(data_dir: &Path) -> Self {
        #[cfg(target_os = "macos")]
        {
            let _ = data_dir;
            crate::accounts::home()
                .map(|home| {
                    Self::load_webkit(
                        &home.join("Library/WebKit/com.chenruot.natsu/WebsiteData/Default"),
                    )
                })
                .unwrap_or_default()
        }
        #[cfg(target_os = "linux")]
        {
            Self::load_webkitgtk(&data_dir.join("localstorage"))
        }
        #[cfg(windows)]
        {
            let _ = data_dir;
            Self::load_webview2()
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = data_dir;
            Self::default()
        }
    }

    /// WebKit stores origins under two opaque directory components. Do not
    /// merge localhost development origins or Inspector storage into the app.
    #[cfg(any(target_os = "macos", test))]
    pub(super) fn load_webkit(root: &Path) -> Self {
        let mut paths = Vec::new();
        if let Ok(first) = std::fs::read_dir(root) {
            for directory in first.flatten() {
                if let Ok(second) = std::fs::read_dir(directory.path()) {
                    for origin in second.flatten() {
                        let path = origin.path();
                        if std::fs::read(path.join("origin"))
                            .ok()
                            .is_some_and(|bytes| desktop_origin(&bytes))
                        {
                            let database = path.join("LocalStorage/localstorage.sqlite3");
                            if database.is_file() {
                                paths.push(database);
                            }
                        }
                    }
                }
            }
        }
        paths.sort();
        paths
            .into_iter()
            .find_map(|path| {
                Self::read_database(&path)
                    .ok()
                    .filter(|prefs| prefs.available)
            })
            .unwrap_or_default()
    }

    #[cfg(any(target_os = "linux", test))]
    pub(super) fn load_webkitgtk(directory: &Path) -> Self {
        let mut ranked = Vec::new();
        if let Ok(entries) = std::fs::read_dir(directory) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                if let Some(rank) = webkitgtk_filename_rank(name) {
                    ranked.push((rank, path));
                }
            }
        }
        ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        ranked
            .into_iter()
            .find_map(|(_, path)| {
                Self::read_database(&path)
                    .ok()
                    .filter(|prefs| prefs.available)
            })
            .unwrap_or_default()
    }

    #[cfg(any(target_os = "macos", target_os = "linux", test))]
    fn read_database(path: &Path) -> Result<Self, String> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
        conn.busy_timeout(std::time::Duration::from_millis(150))
            .map_err(|e| e.to_string())?;
        let mut query = conn
            .prepare(
                "SELECT key,value FROM ItemTable WHERE (key LIKE 'natsu.%' OR key LIKE 'natsu:%')",
            )
            .map_err(|e| e.to_string())?;
        let rows = query
            .query_map([], |row| {
                let key: String = row.get(0)?;
                let value = match row.get_ref(1)? {
                    ValueRef::Text(bytes) => std::str::from_utf8(bytes).ok().map(str::to_owned),
                    ValueRef::Blob(bytes) => decode_webkit_value(bytes),
                    _ => None,
                };
                Ok((key, value))
            })
            .map_err(|e| e.to_string())?;
        let mut values = BTreeMap::new();
        for row in rows {
            let (key, value) = row.map_err(|e| e.to_string())?;
            if let Some(value) = value {
                values.insert(key, value);
            }
        }
        Ok(Self::from_storage(values))
    }

    /// A snapshot read successfully from desktop storage. Callers that find
    /// the desktop app running downgrade the state afterwards.
    #[cfg(any(target_os = "macos", target_os = "linux", windows, test))]
    fn from_storage(values: BTreeMap<String, String>) -> Self {
        let available = !values.is_empty();
        Self {
            available,
            values,
            state: if available {
                super::ImportState::Complete
            } else {
                super::ImportState::None
            },
        }
    }

    #[cfg(any(windows, test))]
    pub(super) fn load_webview2() -> Self {
        let Some(base) = std::env::var_os("LOCALAPPDATA") else {
            return Self::default();
        };
        let root = PathBuf::from(base).join("com.chenruot.natsu");
        Self::load_webview2_from(&root)
    }

    #[cfg(any(windows, test))]
    fn load_webview2_from(root: &Path) -> Self {
        use super::ImportState;
        let mut state = ImportState::None;
        for relative in [
            "EBWebView/Default/Local Storage/leveldb",
            "Default/Local Storage/leveldb",
        ] {
            let path = root.join(relative);
            if !path.is_dir() {
                continue;
            }
            // While the desktop app runs, its pending writes sit in memory or
            // the tail of the log, so the copy may be missing recent changes.
            // Check on both sides of the copy so a start or exit mid-copy counts.
            let running = leveldb_locked(&path);
            let result = Self::read_chromium_localstorage(&path);
            let running = running || leveldb_locked(&path);
            match result {
                Ok(mut loaded) if loaded.available => {
                    if running {
                        loaded.state = ImportState::DesktopRunning;
                    }
                    return loaded;
                }
                Ok(_) if running => state = ImportState::DesktopRunning,
                Ok(_) => {}
                Err(error) => {
                    eprintln!(
                        "Could not read desktop WebView2 preferences from {}: {error}",
                        path.display()
                    );
                    if running {
                        state = ImportState::DesktopRunning;
                    } else if state == ImportState::None {
                        state = ImportState::Unreadable;
                    }
                }
            }
        }
        Self {
            state,
            ..Self::default()
        }
    }

    #[cfg(any(windows, test))]
    pub(super) fn read_chromium_localstorage(path: &Path) -> Result<Self, String> {
        // LevelDB opens can write recovery data and logs, even before taking its lock.
        let staging = tempfile::Builder::new()
            .prefix("natsu-webview-ls-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        copy_leveldb(path, staging.path())?;
        // The LevelDB reader asserts on malformed table footers and other corrupt
        // input. Keep the database and its iterators inside the unwind boundary:
        // a best-effort copy must fail like an I/O error, not terminate startup.
        std::panic::catch_unwind(|| Self::open_chromium_localstorage(staging.path()))
            .unwrap_or_else(|_| Err("WebView2 localStorage is damaged or incomplete".into()))
    }

    #[cfg(any(windows, test))]
    fn open_chromium_localstorage(path: &Path) -> Result<Self, String> {
        Self::open_chromium_with(path, rusty_leveldb::CompressionType::CompressionSnappy).or_else(
            |_| Self::open_chromium_with(path, rusty_leveldb::CompressionType::CompressionNone),
        )
    }

    #[cfg(any(windows, test))]
    fn open_chromium_with(
        path: &Path,
        compression_type: rusty_leveldb::CompressionType,
    ) -> Result<Self, String> {
        let options = rusty_leveldb::Options {
            create_if_missing: false,
            error_if_exists: false,
            compression_type,
            ..Default::default()
        };
        let mut db = rusty_leveldb::DB::open(path, options).map_err(|e| e.to_string())?;
        let mut iter = db.new_iter().map_err(|e| e.to_string())?;
        let mut best_rank = u8::MAX;
        let mut values = BTreeMap::new();
        while let Some((key, value)) = rusty_leveldb::LdbIterator::next(&mut iter) {
            if let (Some(rank), Some((key, value))) =
                (chromium_item_rank(&key), chromium_natsu_entry(&key, &value))
            {
                if rank < best_rank {
                    values.clear();
                    best_rank = rank;
                }
                if rank == best_rank {
                    values.insert(key, value);
                }
            }
        }
        Ok(Self::from_storage(values))
    }
}

/// Whether another process (the desktop app's WebView2) holds the LevelDB
/// `LOCK` file. Chromium keeps it open with write access for as long as the
/// profile's localStorage is open; a handle that shares only reading cannot
/// coexist with that, so the open fails with a sharing violation. Nothing is
/// written: the file is opened read-only and closed at once. (A desktop app
/// starting within the same instant could see the file briefly in use.)
/// Chromium reuses its log across launches, so "the log is newer than the
/// last table" is the normal closed state and is not used as a signal.
#[cfg(windows)]
fn leveldb_locked(directory: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x1;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    match std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(directory.join("LOCK"))
    {
        Ok(_) => false,
        Err(error) => matches!(
            error.raw_os_error(),
            Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
        ),
    }
}

/// WebView2 storage only exists on Windows; tests elsewhere read unlocked copies.
#[cfg(all(test, not(windows)))]
fn leveldb_locked(_: &Path) -> bool {
    false
}

fn origin_rank(scheme: &str, host: &str) -> Option<u8> {
    match (scheme, host) {
        ("tauri", "localhost") => Some(0),
        ("https", "tauri.localhost") => Some(1),
        ("http", "tauri.localhost") => Some(2),
        _ => None,
    }
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn webkitgtk_filename_rank(name: &str) -> Option<u8> {
    let stem = name.strip_suffix(".localstorage")?;
    let (rest, port) = stem.rsplit_once('_')?;
    let port: u16 = port.parse().ok()?;
    let (scheme, host) = rest.split_once('_')?;
    if port != 0 && !matches!((scheme, port), ("http", 80) | ("https", 443)) {
        return None;
    }
    origin_rank(scheme, host)
}

pub(super) fn decode_webkit_value(bytes: &[u8]) -> Option<String> {
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    String::from_utf16(
        &pairs
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect::<Vec<_>>(),
    )
    .ok()
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn desktop_origin(mut bytes: &[u8]) -> bool {
    fn string(bytes: &mut &[u8]) -> Option<String> {
        let length = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
        let ascii = *bytes.get(4)? == 1;
        *bytes = bytes.get(5..)?;
        if !ascii {
            return None;
        }
        let value = std::str::from_utf8(bytes.get(..length)?).ok()?.to_owned();
        *bytes = bytes.get(length..)?;
        Some(value)
    }
    let Some(scheme) = string(&mut bytes) else {
        return false;
    };
    let Some(host) = string(&mut bytes) else {
        return false;
    };
    origin_rank(&scheme, &host).is_some()
}

#[cfg(any(windows, test))]
fn copy_leveldb(src: &Path, dest: &Path) -> Result<(), String> {
    for entry in std::fs::read_dir(src).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        // Chromium may leave a subfolder (such as `lost`); only files matter.
        if name == "LOCK" || name == "LOG" || name == "LOG.old" || !entry.path().is_file() {
            continue;
        }
        std::fs::copy(entry.path(), dest.join(name)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(any(windows, test))]
pub(super) fn chromium_origin_rank(origin: &str) -> Option<u8> {
    let origin = origin.trim_end_matches('/');
    let (scheme, rest) = origin.split_once("://")?;
    let host = match rest.split_once(':') {
        Some((host, port)) if matches!((scheme, port), ("http", "80") | ("https", "443")) => host,
        Some(_) => return None,
        None => rest,
    };
    origin_rank(scheme, host)
}

#[cfg(any(windows, test))]
fn chromium_item_rank(key: &[u8]) -> Option<u8> {
    chromium_origin_rank(chromium_item_origin(key)?.0)
}

#[cfg(any(windows, test))]
fn chromium_item_origin(key: &[u8]) -> Option<(&str, &[u8])> {
    let key = key.strip_prefix(b"_")?;
    let split = key.iter().position(|&byte| byte == 0)?;
    let origin = std::str::from_utf8(key.get(..split)?)
        .ok()?
        .trim_end_matches('/');
    Some((origin, key.get(split + 1..)?))
}

#[cfg(any(windows, test))]
fn chromium_natsu_entry(key: &[u8], value: &[u8]) -> Option<(String, String)> {
    let script = chromium_item_origin(key)?.1;
    let name = decode_chromium_string(script)?;
    if !name.starts_with("natsu.") && !name.starts_with("natsu:") {
        return None;
    }
    Some((name, decode_chromium_string(value)?))
}

#[cfg(any(windows, test))]
pub(super) fn decode_chromium_string(bytes: &[u8]) -> Option<String> {
    let (&prefix, rest) = bytes.split_first()?;
    match prefix {
        0 => decode_webkit_value(rest),
        1 => Some(rest.iter().map(|&byte| char::from(byte)).collect()),
        _ => std::str::from_utf8(bytes)
            .ok()
            .map(str::to_owned)
            .or_else(|| decode_webkit_value(bytes)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn utf16(value: &str) -> Vec<u8> {
        value.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn write_localstorage(path: &Path, key: &str, value: &str) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch("CREATE TABLE ItemTable(key TEXT,value BLOB)")
            .unwrap();
        conn.execute(
            "INSERT INTO ItemTable VALUES(?1,?2)",
            rusqlite::params![key, utf16(value)],
        )
        .unwrap();
    }

    #[test]
    fn webkitgtk_filenames_keep_packaged_origins_and_drop_vite() {
        assert_eq!(
            webkitgtk_filename_rank("tauri_localhost_0.localstorage"),
            Some(0)
        );
        assert_eq!(
            webkitgtk_filename_rank("https_tauri.localhost_0.localstorage"),
            Some(1)
        );
        assert_eq!(
            webkitgtk_filename_rank("http_tauri.localhost_0.localstorage"),
            Some(2)
        );
        assert_eq!(
            webkitgtk_filename_rank("http_localhost_1420.localstorage"),
            None
        );
        assert_eq!(
            webkitgtk_filename_rank("http_localhost_0.localstorage"),
            None
        );
        assert_eq!(webkitgtk_filename_rank("localstorage.sqlite3"), None);
    }

    #[test]
    fn linux_localstorage_prefers_the_packaged_origin() {
        let root = tempfile::tempdir().unwrap();
        write_localstorage(
            &root.path().join("http_localhost_1420.localstorage"),
            "natsu.workspaceTheme",
            "ember",
        );
        write_localstorage(
            &root.path().join("tauri_localhost_0.localstorage"),
            "natsu.workspaceTheme",
            "tidepool",
        );
        let preferences = DesktopPreferences::load_webkitgtk(root.path());
        assert_eq!(preferences.get("natsu.workspaceTheme"), Some("tidepool"));
        assert!(preferences.available);
        let mut workspace = serde_json::json!({});
        preferences.apply_workspace(&mut workspace);
        assert_eq!(workspace["preferences"]["workspace_theme"], "tidepool");
    }

    #[test]
    fn webkitgtk_empty_origin_does_not_hide_saved_projects() {
        let root = tempfile::tempdir().unwrap();
        let empty = root.path().join("tauri_localhost_0.localstorage");
        write_localstorage(&empty, "unrelated", "value");
        let unavailable = DesktopPreferences::read_database(&empty).unwrap();
        assert!(!unavailable.is_available());
        let mut workspace = serde_json::json!({"preferences": {"workspace_theme": "ember"}});
        let original = workspace.clone();
        unavailable.apply_workspace(&mut workspace);
        assert_eq!(workspace, original);

        let projects: Vec<_> = (0..8)
            .map(|i| serde_json::json!({"path": format!("/code/project-{i}")}))
            .collect();
        write_localstorage(
            &root.path().join("https_tauri.localhost_0.localstorage"),
            "natsu.recentProjects",
            &serde_json::to_string(&projects).unwrap(),
        );
        let loaded = DesktopPreferences::load_webkitgtk(root.path());
        assert_eq!(
            loaded.json("natsu.recentProjects"),
            Some(serde_json::json!(projects))
        );
        loaded.apply_workspace(&mut workspace);
        assert_eq!(workspace["projects"].as_array().unwrap().len(), 8);
    }

    #[test]
    fn chromium_origins_match_tauri_webview2() {
        assert_eq!(chromium_origin_rank("tauri://localhost"), Some(0));
        assert_eq!(chromium_origin_rank("https://tauri.localhost"), Some(1));
        assert_eq!(chromium_origin_rank("https://tauri.localhost/"), Some(1));
        assert_eq!(chromium_origin_rank("http://tauri.localhost"), Some(2));
        assert_eq!(chromium_origin_rank("http://localhost:1420"), None);
        assert_eq!(chromium_origin_rank("https://localhost"), None);
        assert_eq!(chromium_origin_rank("http://tauri.localhost:1234"), None);
        assert_eq!(chromium_origin_rank("https://tauri.localhost:443"), Some(1));
        assert_eq!(chromium_origin_rank("http://tauri.localhost:80"), Some(2));
        assert_eq!(chromium_origin_rank("https://tauri.localhost/path"), None);
        assert_eq!(
            webkitgtk_filename_rank("http_tauri.localhost_1234.localstorage"),
            None
        );
    }

    #[test]
    fn chromium_strings_accept_type_prefixes_and_plain_utf8() {
        let mut utf16_prefixed = vec![0];
        utf16_prefixed.extend(utf16("natsu.colorScheme"));
        assert_eq!(
            decode_chromium_string(&utf16_prefixed).as_deref(),
            Some("natsu.colorScheme")
        );
        let mut latin1 = vec![1];
        latin1.extend(b"tidepool");
        assert_eq!(decode_chromium_string(&latin1).as_deref(), Some("tidepool"));
        assert_eq!(
            decode_chromium_string(b"natsu.workspaceTheme").as_deref(),
            Some("natsu.workspaceTheme")
        );
    }

    #[test]
    fn webview2_loader_is_quiet_without_an_edge_profile() {
        let loaded = DesktopPreferences::load_webview2();
        if !loaded.available {
            assert!(loaded.values.is_empty());
        }
    }

    fn assert_webview2_read_preserves_source(keep_open: bool) {
        let root = tempfile::tempdir().unwrap();
        let options = rusty_leveldb::Options {
            create_if_missing: true,
            ..Default::default()
        };
        let mut db = rusty_leveldb::DB::open(root.path(), options).unwrap();
        let mut vite_key = b"_http://localhost:1420\x00".to_vec();
        vite_key.extend(b"\x01natsu.workspaceTheme");
        db.put(&vite_key, b"\x01ember").unwrap();
        let mut key = b"_https://tauri.localhost\x00".to_vec();
        key.extend(b"\x01natsu.workspaceTheme");
        db.put(&key, b"\x01tidepool").unwrap();
        // An origin with no Natsu settings must not shadow the populated one.
        db.put(b"_tauri://localhost\x00\x01unrelated", b"\x01value")
            .unwrap();
        db.flush().unwrap();
        let source = keep_open.then_some(db);
        let before = snapshot_leveldb(root.path());
        let preferences = DesktopPreferences::read_chromium_localstorage(root.path()).unwrap();
        assert_eq!(preferences.get("natsu.workspaceTheme"), Some("tidepool"));
        assert!(preferences.available);
        assert_eq!(
            snapshot_leveldb(root.path()),
            before,
            "source WebView2 files changed"
        );
        let mut workspace = serde_json::json!({});
        preferences.apply_workspace(&mut workspace);
        assert_eq!(workspace["preferences"]["workspace_theme"], "tidepool");
        drop(source);
    }

    fn snapshot_leveldb(path: &Path) -> BTreeMap<std::ffi::OsString, Option<Vec<u8>>> {
        std::fs::read_dir(path)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let name = entry.file_name();
                // Windows denies reads of the byte-range-locked LOCK file.
                let contents = (name != "LOCK").then(|| std::fs::read(entry.path()).unwrap());
                (name, contents)
            })
            .collect()
    }

    #[test]
    fn webview2_corrupt_tables_preserve_source_and_native_workspace() {
        for short_table in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("EBWebView/Default/Local Storage/leveldb");
            std::fs::create_dir_all(&path).unwrap();
            let mut db = rusty_leveldb::DB::open(&path, Default::default()).unwrap();
            db.put(
                b"_https://tauri.localhost\x00\x01natsu.workspaceTheme",
                b"\x01tidepool",
            )
            .unwrap();
            // Existing fixtures only exercise WAL recovery. Flush this setting
            // into a table so the importer must parse its footer.
            db.compact_range(b"", b"\xff").unwrap();
            db.close().unwrap();
            drop(db);
            let mut tables = 0;
            for entry in std::fs::read_dir(&path).unwrap() {
                let table = entry.unwrap().path();
                if table
                    .extension()
                    .is_some_and(|extension| extension == "ldb")
                {
                    let length = std::fs::metadata(&table).unwrap().len();
                    assert!(length > 56);
                    std::fs::OpenOptions::new()
                        .write(true)
                        .open(table)
                        .unwrap()
                        .set_len(if short_table { 17 } else { length - 8 })
                        .unwrap();
                    tables += 1;
                }
            }
            assert!(tables > 0);
            let before = snapshot_leveldb(&path);
            assert!(DesktopPreferences::read_chromium_localstorage(&path).is_err());

            let preferences = DesktopPreferences::load_webview2_from(root.path());
            assert!(!preferences.is_available());
            assert_eq!(
                preferences.import_state(),
                crate::desktop_preferences::ImportState::Unreadable
            );
            let mut workspace = serde_json::json!({
                "projects": ["/code/native"],
                "project": "/code/native",
                "preferences": {"workspace_theme": "ember"}
            });
            let original = workspace.clone();
            preferences.apply_workspace(&mut workspace);
            assert_eq!(workspace, original);
            assert_eq!(
                snapshot_leveldb(&path),
                before,
                "source WebView2 files changed"
            );
        }
    }

    #[test]
    fn webview2_empty_origin_is_unavailable() {
        let root = tempfile::tempdir().unwrap();
        let mut db = rusty_leveldb::DB::open(root.path(), Default::default()).unwrap();
        db.put(b"_https://tauri.localhost\x00\x01unrelated", b"\x01value")
            .unwrap();
        db.flush().unwrap();
        drop(db);
        let loaded = DesktopPreferences::read_chromium_localstorage(root.path()).unwrap();
        assert!(!loaded.is_available());
        assert!(loaded.values.is_empty());
    }

    /// A Chromium localStorage key: `_<origin>\0` then a type-prefixed name.
    fn chromium_key(origin: &str, name: &str) -> Vec<u8> {
        let mut key = format!("_{origin}\x00\x01").into_bytes();
        key.extend(name.as_bytes());
        key
    }

    /// Chromium stores a value as Latin-1 (prefix 1) when every character
    /// fits, else as UTF-16 (prefix 0).
    fn chromium_value(value: &str) -> Vec<u8> {
        if value.chars().all(|c| (c as u32) < 0x100) {
            std::iter::once(1)
                .chain(value.chars().map(|c| c as u32 as u8))
                .collect()
        } else {
            std::iter::once(0).chain(utf16(value)).collect()
        }
    }

    /// The shape of a packaged Windows profile: the app origin is
    /// `http://tauri.localhost`, the Vite origin holds different values, some
    /// settings sit in a table and the rest only in the reused log.
    fn write_production_profile(root: &Path) -> std::path::PathBuf {
        let path = root.join("EBWebView/Default/Local Storage/leveldb");
        std::fs::create_dir_all(&path).unwrap();
        let mut db = rusty_leveldb::DB::open(&path, Default::default()).unwrap();
        let app = "http://tauri.localhost";
        let swarm = r#"{"version":1,"kinds":{"decide":{"harness":"claude","model":"claude:opus-4.8","modelSettings":{"effort":"high"}},"execute":{"harness":"codex","model":"codex:gpt-6.1-sol"}},"specialties":{"text":{"harness":"dsh","model":"dsh:chat"}}}"#;
        for (name, value) in [
            ("natsu.colorScheme", "light"),
            ("natsu.workspaceTheme", "glacier"),
            ("natsu.themeDarkLightness", "12"),
            ("natsu.sidebarOpacity", "0.6"),
            ("natsu.language", "zh-CN"),
            (
                "natsu.recentProjects",
                r#"[{"path":"C:/code/alpha"},{"path":"D:/work/beta"},{"path":"C:/code/archived"}]"#,
            ),
            ("natsu.archivedProjects", r#"[{"path":"C:/code/archived"}]"#),
            (
                "natsu.projectRailOrder",
                r#"["D:/work/beta","C:/code/alpha"]"#,
            ),
        ] {
            db.put(&chromium_key(app, name), &chromium_value(value))
                .unwrap();
        }
        db.compact_range(b"", b"\xff").unwrap();
        for (name, value) in [
            ("natsu.defaultModels", r#"{"dsh":"dsh:chat"}"#),
            (
                "natsu.lastModel",
                r#"{"harness":"claude","model":"claude:opus-4.8"}"#,
            ),
            (
                "natsu.lastModelSettings",
                r#"{"effort":"high","reasoningEffort":"xhigh"}"#,
            ),
            ("natsu.terminalShell", "pwsh"),
            ("natsu.swarm.modelPreferences", swarm),
            (
                "natsu.statistics.modelRates",
                r#"{"[\"claude\",\"claude-opus-4-8\"]":{"input":"15","output":"75"}}"#,
            ),
            ("natsu:tab-group:labels", r#"{"C:/code/alpha":"Alpha ☀"}"#),
        ] {
            db.put(&chromium_key(app, name), &chromium_value(value))
                .unwrap();
        }
        for (name, value) in [
            ("natsu.language", "en"),
            ("natsu.terminalShell", "cmd"),
            ("natsu.workspaceTheme", "ember"),
        ] {
            db.put(
                &chromium_key("http://localhost:1420", name),
                &chromium_value(value),
            )
            .unwrap();
        }
        db.flush().unwrap();
        db.close().unwrap();
        drop(db);
        path
    }

    #[test]
    fn production_shaped_webview2_profile_imports_every_migrated_setting() {
        use crate::desktop_preferences::ImportState;
        let root = tempfile::tempdir().unwrap();
        let path = write_production_profile(root.path());
        let before = snapshot_leveldb(&path);
        let loaded = DesktopPreferences::load_webview2_from(root.path());
        assert_eq!(
            snapshot_leveldb(&path),
            before,
            "source WebView2 files changed"
        );
        assert_eq!(loaded.import_state(), ImportState::Complete);
        assert_eq!(loaded.get("natsu.language"), Some("zh-CN"));
        assert_eq!(loaded.get("natsu.terminalShell"), Some("pwsh"));

        let mut workspace = serde_json::json!({});
        loaded.apply_workspace(&mut workspace);
        let settings = &workspace["preferences"];
        assert_eq!(settings["theme"], "light");
        assert_eq!(settings["workspace_theme"], "glacier");
        assert_eq!(settings["theme_dark_lightness"], 12);
        assert_eq!(settings["sidebar_opacity"], 60);
        assert_eq!(settings["language"], "zh-CN");
        assert_eq!(settings["terminal_shell"], "pwsh");
        assert_eq!(settings["default_models"]["dsh"], "chat");
        assert_eq!(settings["default_provider"], "claude");
        assert_eq!(
            workspace["projects"],
            serde_json::json!(["D:/work/beta", "C:/code/alpha"])
        );
        assert_eq!(
            workspace["project_appearance"]["C:/code/alpha"]["name"],
            "Alpha ☀"
        );
        let swarm = &workspace["desktop_preferences_metadata"]["natsu.swarm.modelPreferences"];
        assert!(swarm.is_string());
        let rates = DesktopPreferences::imported_model_rates(&workspace).unwrap();
        let rates = DesktopPreferences::parse_model_rates(rates).unwrap();
        assert_eq!(rates[r#"["claude","claude-opus-4-8"]"#]["output"], "75");
        let parsed = loaded.swarm_model_preferences().unwrap();
        assert_eq!(parsed["kinds"]["decide"]["harness"], "claude");
        assert_eq!(parsed["kinds"]["decide"]["modelSettings"]["effort"], "high");
        assert_eq!(parsed["specialties"]["text"]["model"], "dsh:chat");
        let new_session = loaded.session_defaults("claude", "C:/code/alpha").unwrap();
        assert_eq!(new_session.model.as_deref(), Some("claude-opus-4-8"));
        assert_eq!(new_session.effort.as_deref(), Some("high"));
        assert!(DesktopPreferences::migration_recorded(&workspace));
    }

    #[cfg(windows)]
    #[test]
    fn webview2_profile_held_by_the_desktop_app_reports_it_running() {
        use crate::desktop_preferences::ImportState;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("EBWebView/Default/Local Storage/leveldb");
        std::fs::create_dir_all(&path).unwrap();
        let mut db = rusty_leveldb::DB::open(&path, Default::default()).unwrap();
        db.put(
            &chromium_key("http://tauri.localhost", "natsu.workspaceTheme"),
            &chromium_value("tidepool"),
        )
        .unwrap();
        db.flush().unwrap();
        // The open database holds LOCK, as the running desktop app's WebView2 does.
        let held = DesktopPreferences::load_webview2_from(root.path());
        assert_eq!(held.import_state(), ImportState::DesktopRunning);
        assert_eq!(held.get("natsu.workspaceTheme"), Some("tidepool"));
        let mut workspace = serde_json::json!({});
        held.apply_workspace(&mut workspace);
        assert_eq!(workspace["preferences"]["workspace_theme"], "tidepool");
        assert!(held.should_ask_to_close_desktop(&workspace));
        db.close().unwrap();
        drop(db);
        let closed = DesktopPreferences::load_webview2_from(root.path());
        assert_eq!(closed.import_state(), ImportState::Complete);
        closed.apply_workspace(&mut workspace);
        assert!(DesktopPreferences::migration_recorded(&workspace));
        assert!(!held.should_ask_to_close_desktop(&workspace));
    }

    #[test]
    fn webview2_leveldb_preserves_unlocked_source_and_ignores_vite() {
        assert_webview2_read_preserves_source(false);
    }

    #[test]
    fn webview2_leveldb_preserves_locked_source_and_ignores_vite() {
        assert_webview2_read_preserves_source(true);
    }
}
