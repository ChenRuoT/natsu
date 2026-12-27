//! Rebase helpers for GPUI: fetch and rebase onto a base branch, inspect
//! rebase-in-progress state and conflicted paths, continue or abort a rebase,
//! and safely delete local branches after worktree cleanup.
use super::{git, valid_branch, worktrees};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RebaseStatus {
    pub in_progress: bool,
    pub conflicts: Vec<String>,
    pub onto: Option<String>,
    pub current_branch: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RebaseOutcome {
    Completed,
    Conflicts(RebaseStatus),
}

fn git_non_interactive(cwd: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    if crate::files::remote::is_remote(cwd) {
        return Err("This isn’t available for projects on another machine yet.".into());
    }
    let mut command = Command::new("git");
    command
        .current_dir(cwd)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true");
    crate::process::configure_child(&mut command);
    command
        .output()
        .map_err(|e| format!("Could not run Git: {e}"))
}

fn git_path(cwd: &Path, subpath: &str) -> Option<PathBuf> {
    let raw = git(cwd, &["rev-parse", "--git-path", subpath]).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = PathBuf::from(trimmed);
    Some(if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    })
}

fn read_trimmed(path: &Path) -> Option<String> {
    let content = std::fs::read_to_string(path).ok()?;
    let trimmed = content.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Inspects whether `cwd` currently has a Git rebase in progress and lists
/// any unmerged (conflicted) paths relative to the repository root.
pub fn rebase_status(cwd: &Path) -> Result<RebaseStatus, String> {
    if crate::files::remote::is_remote(cwd) {
        return Err("This isn’t available for projects on another machine yet.".into());
    }
    let rebase_merge = git_path(cwd, "rebase-merge").filter(|p| p.is_dir());
    let rebase_apply = git_path(cwd, "rebase-apply").filter(|p| p.is_dir());
    let state_dir = rebase_merge.or(rebase_apply);
    let Some(dir) = state_dir else {
        return Ok(RebaseStatus::default());
    };

    let head_name = read_trimmed(&dir.join("head-name"))
        .map(|s| s.strip_prefix("refs/heads/").unwrap_or(&s).to_owned());
    let onto = read_trimmed(&dir.join("onto"));

    let unmerged = git(
        cwd,
        &[
            "-c",
            "core.quotepath=false",
            "--no-optional-locks",
            "diff",
            "--name-only",
            "--diff-filter=U",
            "-z",
        ],
    )
    .unwrap_or_default();
    let conflicts: Vec<String> = unmerged
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    Ok(RebaseStatus {
        in_progress: true,
        conflicts,
        onto,
        current_branch: head_name,
    })
}

/// Fetches `base` from `origin` when that remote exists, then rebases `HEAD`
/// onto `origin/<base>` (or local `<base>` when no `origin` remote is configured).
/// Returns [`RebaseOutcome::Conflicts`] when the rebase pauses with conflicts.
pub fn rebase_onto_base(cwd: &Path, base: &str) -> Result<RebaseOutcome, String> {
    if crate::files::remote::is_remote(cwd) {
        return Err("This isn’t available for projects on another machine yet.".into());
    }
    let base = base.trim();
    if base.is_empty() || base.starts_with('-') {
        return Err("Enter a valid base branch name".into());
    }
    if rebase_status(cwd)?.in_progress {
        return Err("A rebase is already in progress.".into());
    }

    let branch_name = base.strip_prefix("origin/").unwrap_or(base);
    let has_origin = git(cwd, &["remote", "get-url", "origin"]).is_ok();
    let target = if has_origin {
        if let Err(err) = git(cwd, &["fetch", "origin", "--", branch_name]) {
            return Err(format!("Failed to fetch origin/{branch_name}: {err}"));
        }
        let remote_ref = format!("refs/remotes/origin/{branch_name}");
        if git(cwd, &["rev-parse", "--verify", "--quiet", &remote_ref]).is_ok() {
            format!("origin/{branch_name}")
        } else {
            branch_name.to_owned()
        }
    } else {
        base.to_owned()
    };

    let output = git_non_interactive(cwd, &["rebase", &target])?;
    if output.status.success() {
        return Ok(RebaseOutcome::Completed);
    }

    let status = rebase_status(cwd)?;
    if status.in_progress {
        return Ok(RebaseOutcome::Conflicts(status));
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    Err(if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        "Git rebase failed.".into()
    })
}

/// Runs `git rebase --continue` non-interactively. Returns
/// [`RebaseOutcome::Conflicts`] if conflicts remain or a subsequent commit conflicts.
pub fn rebase_continue(cwd: &Path) -> Result<RebaseOutcome, String> {
    if crate::files::remote::is_remote(cwd) {
        return Err("This isn’t available for projects on another machine yet.".into());
    }
    let output = git_non_interactive(cwd, &["rebase", "--continue"])?;
    if output.status.success() {
        return Ok(RebaseOutcome::Completed);
    }

    let status = rebase_status(cwd)?;
    if status.in_progress {
        return Ok(RebaseOutcome::Conflicts(status));
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    Err(if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        "Could not continue rebase.".into()
    })
}

/// Aborts an in-progress rebase (`git rebase --abort`).
pub fn rebase_abort(cwd: &Path) -> Result<(), String> {
    if crate::files::remote::is_remote(cwd) {
        return Err("This isn’t available for projects on another machine yet.".into());
    }
    let output = git_non_interactive(cwd, &["rebase", "--abort"])?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Err(if stderr.is_empty() {
        "Could not abort rebase.".into()
    } else {
        stderr
    })
}

/// Deletes a local branch unless it is currently checked out in any worktree.
/// Succeeds as a no-op if the local branch does not exist.
pub fn delete_branch(cwd: &Path, branch: &str, force: bool) -> Result<(), String> {
    if crate::files::remote::is_remote(cwd) {
        return Err("This isn’t available for projects on another machine yet.".into());
    }
    let branch = branch.trim();
    valid_branch(cwd, branch)?;
    if worktrees(cwd)?
        .iter()
        .any(|tree| !tree.missing && tree.branch.as_deref() == Some(branch))
    {
        return Err(format!(
            "Cannot delete branch {branch} while it is checked out in a worktree."
        ));
    }
    let reference = format!("refs/heads/{branch}");
    if git(cwd, &["rev-parse", "--verify", "--quiet", &reference]).is_err() {
        return Ok(());
    }
    let flag = if force { "-D" } else { "-d" };
    git(cwd, &["branch", flag, "--", branch])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{create_named_worktree, git};

    fn init_repo() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("project");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]).unwrap();
        git(&repo, &["config", "core.autocrlf", "false"]).unwrap();
        git(&repo, &["config", "user.name", "Native test"]).unwrap();
        git(&repo, &["config", "user.email", "native@example.invalid"]).unwrap();
        git(&repo, &["config", "commit.gpgsign", "false"]).unwrap();
        std::fs::write(repo.join("shared.txt"), "base\n").unwrap();
        git(&repo, &["add", "shared.txt"]).unwrap();
        git(&repo, &["commit", "-m", "Base"]).unwrap();
        (temp, repo)
    }

    #[test]
    fn rebase_cleanly_updates_a_worktree_branch_from_origin() {
        let (temp, repo) = init_repo();
        let bare = temp.path().join("remote.git");
        git(temp.path(), &["init", "--bare", bare.to_str().unwrap()]).unwrap();
        git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]).unwrap();
        git(&repo, &["push", "-u", "origin", "main"]).unwrap();

        let tree = create_named_worktree(&repo, "feature/clean").unwrap();
        let wt = PathBuf::from(&tree.path);
        std::fs::write(wt.join("feature.txt"), "feature work\n").unwrap();
        git(&wt, &["add", "feature.txt"]).unwrap();
        git(&wt, &["commit", "-m", "Feature commit"]).unwrap();

        // Advance main and push to origin.
        std::fs::write(repo.join("main_only.txt"), "main update\n").unwrap();
        git(&repo, &["add", "main_only.txt"]).unwrap();
        git(&repo, &["commit", "-m", "Main update"]).unwrap();
        git(&repo, &["push", "origin", "main"]).unwrap();

        let outcome = rebase_onto_base(&wt, "main").unwrap();
        assert_eq!(outcome, RebaseOutcome::Completed);
        assert!(!rebase_status(&wt).unwrap().in_progress);
        assert!(wt.join("main_only.txt").exists());
        assert!(wt.join("feature.txt").exists());
    }

    #[test]
    fn rebase_conflicts_are_detected_and_can_be_continued_or_aborted() {
        let (_temp, repo) = init_repo();
        let tree = create_named_worktree(&repo, "feature/conflict").unwrap();
        let wt = PathBuf::from(&tree.path);

        // Conflicting commit on feature worktree.
        std::fs::write(wt.join("shared.txt"), "feature version\n").unwrap();
        git(&wt, &["add", "shared.txt"]).unwrap();
        git(&wt, &["commit", "-m", "Feature change"]).unwrap();

        // Conflicting commit on main.
        std::fs::write(repo.join("shared.txt"), "main version\n").unwrap();
        git(&repo, &["add", "shared.txt"]).unwrap();
        git(&repo, &["commit", "-m", "Main change"]).unwrap();

        // 1. Rebase hits conflict.
        let outcome = rebase_onto_base(&wt, "main").unwrap();
        let RebaseOutcome::Conflicts(status) = outcome else {
            panic!("expected conflict outcome, got {outcome:?}");
        };
        assert!(status.in_progress);
        assert_eq!(status.conflicts, vec!["shared.txt".to_string()]);
        assert_eq!(status.current_branch.as_deref(), Some("feature/conflict"));

        // 2. Abort restores original state cleanly.
        rebase_abort(&wt).unwrap();
        assert!(!rebase_status(&wt).unwrap().in_progress);
        assert_eq!(
            std::fs::read_to_string(wt.join("shared.txt")).unwrap(),
            "feature version\n"
        );

        // 3. Rebase again, resolve conflict, stage, and continue.
        let outcome = rebase_onto_base(&wt, "main").unwrap();
        assert!(matches!(outcome, RebaseOutcome::Conflicts(_)));
        std::fs::write(wt.join("shared.txt"), "resolved version\n").unwrap();
        git(&wt, &["add", "shared.txt"]).unwrap();
        let status = rebase_status(&wt).unwrap();
        assert!(status.in_progress);
        assert!(status.conflicts.is_empty());

        let outcome = rebase_continue(&wt).unwrap();
        assert_eq!(outcome, RebaseOutcome::Completed);
        assert!(!rebase_status(&wt).unwrap().in_progress);
        assert_eq!(
            std::fs::read_to_string(wt.join("shared.txt")).unwrap(),
            "resolved version\n"
        );
    }

    #[test]
    fn delete_branch_refuses_checked_out_branch_and_deletes_unattached_branch() {
        let (_temp, repo) = init_repo();
        let tree = create_named_worktree(&repo, "feature/merged").unwrap();
        let wt = PathBuf::from(&tree.path);

        // Refuses while checked out in main or linked worktree.
        assert!(delete_branch(&repo, "main", true).is_err());
        assert!(delete_branch(&repo, "feature/merged", true).is_err());

        // Remove worktree, then delete branch cleanly.
        crate::worktree_management::remove_checked(&repo, &wt, false).unwrap();
        delete_branch(&repo, "feature/merged", true).unwrap();
        assert!(git(
            &repo,
            &["rev-parse", "--verify", "refs/heads/feature/merged"]
        )
        .is_err());
        // Deleting an already-absent branch is a no-op.
        delete_branch(&repo, "feature/merged", true).unwrap();
    }
}
