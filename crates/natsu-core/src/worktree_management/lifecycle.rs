//! Spawn and removal reservations, ported from src-tauri/src/
//! worktree_lifecycle.rs. A process start holds a spawn reservation on its
//! working directory until it is registered; a worktree removal holds a
//! removal reservation from its last in-use check until Git is done. A
//! removal excludes every reservation inside or around its folder, and a
//! spawn only excludes removals, so terminals and agents start in parallel.
use std::path::Path;
use std::sync::Mutex;

/// Shown when a spawn and a removal meet.
pub const BUSY: &str =
    "This working copy is starting a process or being deleted. Try again when it finishes.";

#[derive(Default)]
struct Lifecycle {
    reservations: Mutex<Vec<(String, bool)>>,
}

static LIFECYCLE: Lifecycle = Lifecycle {
    reservations: Mutex::new(Vec::new()),
};

/// Held while a process starts or a worktree is removed; dropping it ends
/// the reservation. The registry lock is held only to take and release it.
#[must_use = "the reservation ends when it is dropped"]
pub struct Reservation {
    lifecycle: &'static Lifecycle,
    key: String,
    removing: bool,
}

impl std::fmt::Debug for Reservation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reservation")
            .field("key", &self.key)
            .field("removing", &self.removing)
            .finish()
    }
}

/// One spelling per folder: with `/`, without the `\\?\` prefix of Windows'
/// canonical paths, and without case on Windows (`files::path_key`).
fn key(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned(),
    };
    crate::files::path_key(&text)
}

fn contains(parent: &str, child: &str) -> bool {
    child == parent || child.starts_with(&format!("{}/", parent.trim_end_matches('/')))
}

impl Lifecycle {
    fn reserve(&'static self, path: &Path, removing: bool) -> Result<Reservation, String> {
        let path = match path.canonicalize() {
            Ok(path) => path,
            // Git can remove a registered worktree whose folder is missing.
            Err(_) if removing => path.to_path_buf(),
            Err(error) => return Err(format!("Cannot open working directory: {error}")),
        };
        let key = key(&path);
        let mut reservations = self
            .reservations
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if reservations.iter().any(|(other, exclusive)| {
            (removing || *exclusive) && (contains(&key, other) || contains(other, &key))
        }) {
            return Err(BUSY.into());
        }
        reservations.push((key.clone(), removing));
        Ok(Reservation {
            lifecycle: self,
            key,
            removing,
        })
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut reservations = self
            .lifecycle
            .reservations
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(index) = reservations
            .iter()
            .position(|(key, removing)| *key == self.key && *removing == self.removing)
        {
            reservations.swap_remove(index);
        }
    }
}

/// Reserve `path` while a process starts in it. Fails while a worktree that
/// holds or is inside `path` is being removed, or when `path` is missing.
pub fn reserve_spawn(path: &Path) -> Result<Reservation, String> {
    LIFECYCLE.reserve(path, false)
}

/// Reserve the worktree at `path` for removal. Fails while a process is
/// starting inside it or another removal overlaps it.
pub fn reserve_removal(path: &Path) -> Result<Reservation, String> {
    LIFECYCLE.reserve(path, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removal_and_in_flight_spawns_exclude_each_other_until_guards_drop() {
        static LIFECYCLE: Lifecycle = Lifecycle {
            reservations: Mutex::new(Vec::new()),
        };
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("tree");
        let child = root.join("src");
        let sibling = temp.path().join("tree-other");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        let first = LIFECYCLE.reserve(&child, false).unwrap();
        let second = LIFECYCLE.reserve(&child, false).unwrap();
        assert_eq!(LIFECYCLE.reserve(&root, true).unwrap_err(), BUSY);
        drop(first);
        assert!(LIFECYCLE.reserve(&root, true).is_err());
        drop(second);
        let removal = LIFECYCLE.reserve(&root, true).unwrap();
        assert!(LIFECYCLE.reserve(&child, false).is_err());
        assert!(LIFECYCLE.reserve(&root.join("src/.."), false).is_err());
        assert!(LIFECYCLE.reserve(&root, true).is_err());
        // A sibling that shares the name as a prefix is another folder.
        assert!(LIFECYCLE.reserve(&sibling, false).is_ok());
        if cfg!(windows) {
            let upper = std::path::PathBuf::from(child.to_string_lossy().to_uppercase());
            assert!(LIFECYCLE.reserve(&upper, false).is_err());
        }
        drop(removal);
        assert!(LIFECYCLE.reserve(&child, false).is_ok());
        std::fs::remove_dir_all(&root).unwrap();
        // A missing folder cannot start a process, but can still be removed.
        assert!(LIFECYCLE.reserve(&child, false).is_err());
        assert!(LIFECYCLE.reserve(&root, true).is_ok());
    }
}
