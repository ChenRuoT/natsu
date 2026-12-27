//! Settings worktree guards; removal keeps the branch and commits. A removal
//! holds [`reserve_removal`] and journals its sessions in the store
//! (`Store::begin_worktree_removal`); process starts hold [`reserve_spawn`].
use std::path::{Path, PathBuf};
mod lifecycle;
pub use lifecycle::{reserve_removal, reserve_spawn, Reservation, BUSY};
pub fn default_root(main: &Path) -> PathBuf {
    main.with_file_name(format!(
        "{}-worktrees",
        main.file_name().unwrap_or_default().to_string_lossy()
    ))
}
pub fn status(cwd: &Path, tree: &crate::git::Worktree) -> (bool, Option<bool>, usize) {
    let locked = crate::git::git(cwd, &["worktree", "list", "--porcelain", "-z"])
        .ok()
        .is_some_and(|s| {
            s.split("\0\0").any(|block| {
                block.starts_with(&format!("worktree {}\0", tree.path))
                    && block
                        .split('\0')
                        .any(|v| v == "locked" || v.starts_with("locked "))
            })
        });
    let dirty = crate::git::git(
        Path::new(&tree.path),
        &["status", "--porcelain", "--untracked-files=normal"],
    )
    .ok()
    .map(|s| !s.is_empty());
    let unpushed = crate::git::git(
        Path::new(&tree.path),
        &["rev-list", "--count", "HEAD", "--not", "--remotes"],
    )
    .ok()
    .and_then(|s| s.trim().parse().ok())
    .unwrap_or(0);
    (locked, dirty, unpushed)
}
fn find_registered(cwd: &Path, path: &Path) -> Result<Option<crate::git::Worktree>, String> {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let key = crate::files::path_key(&canonical.to_string_lossy());
    Ok(crate::git::snapshot(cwd)?.worktrees.into_iter().find(|t| {
        let canonical = Path::new(&t.path)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(&t.path));
        crate::files::path_key(&canonical.to_string_lossy()) == key
    }))
}
pub fn check(cwd: &Path, path: &Path) -> Result<crate::git::Worktree, String> {
    let tree = find_registered(cwd, path)?
        .ok_or("This path is not a registered worktree of this repository")?;
    if tree.main {
        return Err("The main working copy cannot be deleted".into());
    }
    if tree.branch.is_none() {
        return Err("Create a branch for this detached worktree before deleting it.".into());
    }
    if status(cwd, &tree).0 {
        return Err("This worktree is locked. Unlock it in Git before deleting it.".into());
    }
    Ok(tree)
}
pub fn remove(cwd: &Path, path: &Path) -> Result<(), String> {
    remove_checked(cwd, path, true)
}

/// Removes a linked worktree. When `force` is false, refuses to remove a
/// worktree with uncommitted changes so callers can require explicit confirmation.
pub fn remove_checked(cwd: &Path, path: &Path, force: bool) -> Result<(), String> {
    let tree = check(cwd, path)?;
    if !force && status(cwd, &tree).1 == Some(true) {
        return Err(
            "This worktree has uncommitted changes. Confirm force deletion to remove it.".into(),
        );
    }
    crate::provider::discard_worktree(Path::new(&tree.path));
    let target = Path::new(&tree.path);
    let args: &[&str] = if force {
        &["worktree", "remove", "--force", "--", &tree.path]
    } else {
        &["worktree", "remove", "--", &tree.path]
    };
    match crate::git::git(cwd, args) {
        Ok(_) => Ok(()),
        Err(error) => settle_failed_removal(cwd, target, error, &RETRY_DELAYS),
    }
}

const RETRY_DELAYS: [u64; 5] = [100, 200, 400, 800, 1500];

/// On Windows, a handle another process still holds for a moment (the agent
/// that just exited, an editor, antivirus) makes Git report "Permission
/// denied" after it has already deleted the files and unregistered the
/// worktree. Retry briefly, and report success once Git no longer lists the
/// worktree and its folder is gone.
fn settle_failed_removal(
    cwd: &Path,
    target: &Path,
    error: String,
    delays: &[u64],
) -> Result<(), String> {
    let gone = || -> Option<bool> {
        let registered = find_registered(cwd, target).ok()?.is_some();
        Some(!registered && !target.exists())
    };
    for delay in delays {
        if gone() == Some(true) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(*delay));
        match find_registered(cwd, target) {
            // Git already forgot it; only the folder is left behind.
            Ok(None) => {
                let _ = std::fs::remove_dir_all(target);
            }
            Ok(Some(tree)) => {
                let _ = crate::git::git(cwd, &["worktree", "remove", "--force", "--", &tree.path]);
            }
            Err(_) => {}
        }
    }
    if gone() == Some(true) {
        let _ = crate::git::git(cwd, &["worktree", "prune"]);
        return Ok(());
    }
    Err(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| crate::git::git(dir.path(), args).unwrap();
        git(&["init", "-b", "main"]);
        git(&["config", "user.email", "fixture@example.invalid"]);
        git(&["config", "user.name", "Fixture"]);
        std::fs::write(dir.path().join("file"), "before").unwrap();
        git(&["add", "file"]);
        git(&["commit", "-m", "Initial"]);
        dir
    }
    #[test]
    fn a_failed_removal_counts_once_git_and_the_folder_are_gone() {
        let dir = repo();
        let tree = crate::git::create_named_worktree(dir.path(), "settle-gone").unwrap();
        let path = PathBuf::from(&tree.path);
        // Git unregistered the worktree but left its folder behind.
        crate::git::git(
            dir.path(),
            &["worktree", "remove", "--force", "--", &tree.path],
        )
        .unwrap();
        std::fs::create_dir_all(path.join("leftover")).unwrap();
        settle_failed_removal(dir.path(), &path, "Permission denied".into(), &[1, 1]).unwrap();
        assert!(!path.exists());
        let _ = std::fs::remove_dir(default_root(dir.path()));
    }
    #[test]
    fn a_failed_removal_retries_git_and_reports_an_error_it_cannot_settle() {
        let dir = repo();
        let tree = crate::git::create_named_worktree(dir.path(), "settle-retry").unwrap();
        let path = PathBuf::from(&tree.path);
        // Still registered: the retry removes it through Git.
        settle_failed_removal(dir.path(), &path, "Permission denied".into(), &[1]).unwrap();
        assert!(!path.exists());
        assert!(find_registered(dir.path(), &path).unwrap().is_none());
        // Nothing to retry with: the original error comes back.
        let error = settle_failed_removal(dir.path(), dir.path(), "kept".into(), &[]).unwrap_err();
        assert_eq!(error, "kept");
        let _ = std::fs::remove_dir(default_root(dir.path()));
    }
    #[test]
    fn removal_guards_and_branch_retention() {
        let dir = repo();
        assert!(check(dir.path(), dir.path()).unwrap_err().contains("main"));
        let tree = crate::git::create_named_worktree(dir.path(), "settings-parity").unwrap();
        let path = Path::new(&tree.path);
        std::fs::write(path.join("untracked"), "discard in disposable test").unwrap();
        assert_eq!(status(dir.path(), &tree).1, Some(true));
        crate::git::git(dir.path(), &["worktree", "lock", "--", &tree.path]).unwrap();
        assert!(check(dir.path(), path).unwrap_err().contains("locked"));
        crate::git::git(dir.path(), &["worktree", "unlock", "--", &tree.path]).unwrap();
        assert!(remove_checked(dir.path(), path, false)
            .unwrap_err()
            .contains("uncommitted changes"));
        assert!(path.exists());
        remove_checked(dir.path(), path, true).unwrap();
        assert!(!path.exists());
        assert!(crate::git::git(
            dir.path(),
            &["show-ref", "--verify", "refs/heads/settings-parity"]
        )
        .is_ok());
        let _ = std::fs::remove_dir(default_root(dir.path()));
    }
    #[test]
    fn detached_commits_cannot_be_orphaned() {
        let dir = repo();
        let path = dir.path().join("detached");
        crate::git::git(
            dir.path(),
            &[
                "worktree",
                "add",
                "--detach",
                path.to_str().unwrap(),
                "HEAD",
            ],
        )
        .unwrap();
        assert!(remove(dir.path(), &path).unwrap_err().contains("detached"));
        crate::git::git(
            dir.path(),
            &["worktree", "remove", "--force", path.to_str().unwrap()],
        )
        .unwrap();
    }
}
