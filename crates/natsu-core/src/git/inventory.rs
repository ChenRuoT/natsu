//! Local Git observations. Neither a path nor a ref is a checkout identifier.
//! No hooks, config writes or marker files in repositories we discover.
use super::{git, worktrees};
use crate::files::{is_equal_or_inside, path_key};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Identity {
    pub host: String,
    pub repository: String,
    pub checkout: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observation {
    pub id: Identity,
    pub path: String,
    pub branch: Option<String>,
    pub head: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Visit {
    pub tree: Observation,
    /// None for the turn execution root. Tool IDs are scoped to this turn.
    pub tool: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Presence<'a> {
    Present(&'a Observation),
    Removed,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inventory {
    common: PathBuf,
    repository: String,
    pub checkouts: Vec<Observation>,
    // Registered but not verifiable, e.g. a linked checkout on a missing drive.
    unavailable: Vec<String>,
    unavailable_ids: Vec<String>,
    stamp: Vec<Stamp>,
}

// Use the identity of the *administrative* directory. Git worktree move leaves
// it in place, while remove/add can reuse even its basename and branch.
// Include birth time as well as file ID (inode numbers can be recycled).
#[cfg(windows)]
fn identity(path: &Path) -> Option<String> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
    };
    let file = fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    let mut data = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file lives for the call and data is writable for the full struct.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut data) } == 0 {
        return None;
    }
    let birth = data.ftCreationTime;
    Some(format!(
        "win:{}:{}:{}:{}:{}",
        data.dwVolumeSerialNumber,
        data.nFileIndexHigh,
        data.nFileIndexLow,
        birth.dwHighDateTime,
        birth.dwLowDateTime
    ))
}
#[cfg(unix)]
fn identity(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let data = fs::metadata(path).ok()?;
    let birth = data
        .created()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(format!(
        "unix:{}:{}:{}",
        data.dev(),
        data.ino(),
        birth.as_nanos()
    ))
}

// Git expands Windows 8.3 names even when the shell (or TEMP) uses
// a short parent. Expand just the existing prefix through the last alias.
// Unlike canonicalize, this does not follow a symlink into another checkout.
#[cfg(windows)]
fn expand_short_parent(path: &str) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;
    let last = path.rfind('~')?;
    let end = path[last..]
        .find(['/', '\\'])
        .map_or(path.len(), |i| last + i);
    let parent = Path::new(&path[..end]);
    if !parent.is_absolute() || path.contains('\0') {
        return None;
    }
    let input: Vec<_> = parent.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut output = vec![0u16; 32768];
    // SAFETY: input is NUL-terminated and the supplied capacity is in WCHARs.
    let n = unsafe { GetLongPathNameW(input.as_ptr(), output.as_mut_ptr(), output.len() as u32) }
        as usize;
    if n == 0 || n >= output.len() {
        return None;
    }
    let mut result = String::from_utf16(&output[..n]).ok()?;
    result.push_str(&path[end..]);
    Some(result)
}

/// Match both live observations and recorded visits using the same path spelling.
pub fn checkout_at<'a>(trees: &'a [Observation], path: &str) -> Option<&'a Observation> {
    #[cfg(windows)]
    let expanded = expand_short_parent(path);
    #[cfg(windows)]
    let path = expanded.as_deref().unwrap_or(path);
    trees
        .iter()
        .filter(|c| is_equal_or_inside(path, &c.path))
        .max_by_key(|c| c.path.len())
}

/// Review checks the same Git administrative directory without spawning a
/// Git process on every status or undo. Subfolders inherit their checkout.
pub(crate) fn checkout_identity(root: &Path) -> Option<String> {
    let marker = root
        .ancestors()
        .map(|p| p.join(".git"))
        .find(|p| p.exists())?;
    if marker.is_dir() {
        identity(&marker)
    } else {
        let admin = pointer(&marker, "gitdir: ")?;
        if identity(&pointer(&admin.join("gitdir"), "")?)? != identity(&marker)? {
            return None;
        }
        identity(&admin)
    }
}

fn pointer(file: &Path, prefix: &str) -> Option<PathBuf> {
    let text = fs::read_to_string(file).ok()?;
    let path = text.trim_end_matches(['\r', '\n']).strip_prefix(prefix)?;
    Some(file.parent()?.join(path))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp(PathBuf, Option<std::time::SystemTime>, Option<String>);

impl Inventory {
    pub fn read(project: &Path) -> Result<Self, String> {
        let common = PathBuf::from(
            git(
                project,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )?
            .trim_end_matches(['\r', '\n']),
        );
        let repository = identity(&common).ok_or("Git directory identity unavailable")?;
        let mut result = Self {
            common,
            repository,
            checkouts: vec![],
            unavailable: vec![],
            unavailable_ids: vec![],
            stamp: vec![],
        };
        for tree in worktrees(project)? {
            let marker = Path::new(&tree.path).join(".git");
            let admin = if tree.main {
                Some(result.repository.clone())
            } else {
                pointer(&marker, "gitdir: ").and_then(|dir| {
                    if identity(dir.parent()?) != identity(&result.common.join("worktrees"))
                        || identity(&dir.join("..").join(".."))? != result.repository
                        || identity(&pointer(&dir.join("gitdir"), "")?)? != identity(&marker)?
                    {
                        return None;
                    }
                    identity(&dir)
                })
            };
            if tree.missing || !marker.exists() || admin.is_none() {
                result.unavailable.push(tree.path);
                continue;
            }
            result.checkouts.push(Observation {
                id: Identity {
                    host: "local".into(),
                    repository: result.repository.clone(),
                    checkout: admin.unwrap(),
                },
                path: tree.path,
                branch: tree.branch,
                head: tree.head,
            });
        }
        if identity(&result.common).as_ref() != Some(&result.repository) {
            return Err("Git directory changed during discovery".into());
        }
        // The drive may disappear after an external move. A registered
        // administrative ID still proves that checkout hasn't been pruned.
        if !result.unavailable.is_empty() {
            let entries = fs::read_dir(result.common.join("worktrees"))
                .into_iter()
                .flatten();
            result.unavailable_ids = entries
                .flatten()
                .filter_map(|e| identity(&e.path()))
                .collect();
            result.unavailable_ids.sort();
        }
        result.stamp = result.metadata();
        Ok(result)
    }

    /// Cheap background poll. No Git processes or recursive watches of the
    /// working directory, objects, logs, build output or dependency trees.
    fn metadata(&self) -> Vec<Stamp> {
        let mut paths = vec![
            self.common.join("HEAD"),
            self.common.join("packed-refs"),
            self.common.join("worktrees"),
        ];
        if let Ok(entries) = fs::read_dir(self.common.join("worktrees")) {
            for entry in entries.flatten() {
                paths.extend([entry.path().join("HEAD"), entry.path().join("gitdir")]);
            }
        }
        for branch in self.checkouts.iter().filter_map(|c| c.branch.as_ref()) {
            paths.push(self.common.join("refs/heads").join(branch));
        }
        paths.sort();
        let mut stamps: Vec<_> = paths
            .into_iter()
            .map(|path| {
                let modified = fs::metadata(&path).and_then(|m| m.modified()).ok();
                Stamp(path, modified, None)
            })
            .collect();
        for root in self
            .checkouts
            .iter()
            .map(|c| &c.path)
            .chain(&self.unavailable)
        {
            let path = Path::new(root).join(".git");
            let id = identity(&path);
            stamps.push(Stamp(path, None, id));
        }
        stamps
    }
    pub fn changed(&self) -> bool {
        identity(&self.common).as_ref() != Some(&self.repository) || self.metadata() != self.stamp
    }
    pub fn at(&self, path: &str) -> Option<&Observation> {
        checkout_at(&self.checkouts, path)
    }
    pub fn contains_repository(&self, id: &Identity) -> bool {
        id.host == "local" && id.repository == self.repository
    }
    pub fn unavailable_paths(&self) -> &[String] {
        &self.unavailable
    }
    pub fn presence(&self, saved: &Observation) -> Presence<'_> {
        if let Some(current) = self.checkouts.iter().find(|c| c.id == saved.id) {
            Presence::Present(current)
        } else if !self.contains_repository(&saved.id)
            || self.unavailable_ids.contains(&saved.id.checkout)
            || self
                .unavailable
                .iter()
                .any(|p| path_key(p) == path_key(&saved.path))
        {
            Presence::Unavailable
        } else {
            Presence::Removed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(root: &Path, args: &[&str]) {
        let mut command = vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "-c",
            "commit.gpgsign=false",
        ];
        command.extend_from_slice(args);
        git(root, &command).unwrap();
    }
    #[test]
    fn inventory_tracks_external_lifecycle_without_reclaiming_history() {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let base = temp.path().canonicalize().unwrap();
        #[cfg(not(unix))]
        let base = temp.path();
        let root = base.join("repo");
        let b = base.join("b");
        let moved = base.join("moved");
        let offline = base.join("offline");
        fs::create_dir(&root).unwrap();
        run(&root, &["init", "-b", "main"]);
        run(&root, &["commit", "--allow-empty", "-m", "seed"]);
        let scan = || Inventory::read(&root).unwrap();
        let one = scan();
        assert_eq!(one.checkouts.len(), 1);
        assert!(!one.changed());
        run(
            &root,
            &["worktree", "add", "-b", "feature", b.to_str().unwrap()],
        );
        assert!(one.changed());
        let two = scan();
        let saved = two.at(b.to_str().unwrap()).unwrap().clone();
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
            let input: Vec<_> = b.as_os_str().encode_wide().chain(Some(0)).collect();
            let mut short = vec![0u16; 32768];
            // SAFETY: NUL-terminated source, output capacity in WCHARs.
            let n = unsafe {
                GetShortPathNameW(input.as_ptr(), short.as_mut_ptr(), short.len() as u32)
            } as usize;
            // Volumes with 8.3 disabled can return the original spelling.
            if n > 0 && n < short.len() {
                let alias = String::from_utf16(&short[..n]).unwrap();
                assert_eq!(two.at(&format!(r"{alias}\new.txt")), Some(&saved));
            }
        }
        assert_ne!(saved.id, two.checkouts[0].id);
        assert_eq!(saved.branch.as_deref(), Some("feature"));
        run(&b, &["switch", "-c", "other"]);
        assert!(two.changed());
        let switched = scan();
        assert_eq!(
            switched.at(b.to_str().unwrap()).unwrap().branch.as_deref(),
            Some("other")
        );
        run(&b, &["switch", "--detach"]);
        assert!(switched.changed());
        let detached = scan();
        assert_eq!(detached.at(b.to_str().unwrap()).unwrap().branch, None);
        run(
            &root,
            &[
                "worktree",
                "move",
                b.to_str().unwrap(),
                moved.to_str().unwrap(),
            ],
        );
        assert!(detached.changed());
        let after = scan();
        let live = after.at(moved.to_str().unwrap()).unwrap();
        assert_eq!(after.presence(&saved), Presence::Present(live));
        assert_eq!(saved.branch.as_deref(), Some("feature"));
        fs::rename(&moved, &offline).unwrap();
        assert!(after.changed());
        let missing = scan();
        assert_eq!(missing.presence(live), Presence::Unavailable);
        assert_eq!(missing.presence(&saved), Presence::Unavailable);
        fs::rename(&offline, &moved).unwrap();
        assert!(missing.changed());
        assert_eq!(scan().presence(&saved), Presence::Present(live));
        run(&root, &["worktree", "remove", moved.to_str().unwrap()]);
        assert!(after.changed());
        assert_eq!(scan().presence(&saved), Presence::Removed);
        run(&root, &["worktree", "add", b.to_str().unwrap(), "feature"]);
        let rebuilt = scan();
        assert_eq!(rebuilt.presence(&saved), Presence::Removed);
        let replacement = rebuilt.at(b.to_str().unwrap()).unwrap();
        assert_ne!(replacement.id, saved.id);
        let mut foreign = replacement.clone();
        foreign.id.host = "other".into();
        assert_eq!(rebuilt.presence(&foreign), Presence::Unavailable);
        foreign.id.host = "local".into();
        foreign.id.repository = "other".into();
        assert_eq!(rebuilt.presence(&foreign), Presence::Unavailable);
    }
}
