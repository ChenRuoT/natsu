//! After a pull request is merged: find the worktree it came from, and say
//! what deleting that worktree and its branch would lose.
//!
//! A squash or rebase merge puts new commits on the base branch, so the
//! branch's own commits are never in it. What counts as safe is therefore the
//! pull request itself: a commit that was part of it is on GitHub, every other
//! one may exist nowhere else.
use crate::git::{git, Worktree};
use std::path::{Path, PathBuf};

/// The pull request at the moment it was merged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergedPr {
    pub number: i64,
    /// `owner/name` of the repository it was merged in.
    pub repo: String,
    /// `owner/name` its branch is in; another one for a pull request from a fork.
    pub head_repo: String,
    pub branch: String,
    pub base: String,
    pub head: String,
    pub commits: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cleanup {
    pub pr: MergedPr,
    /// The main working copy.
    pub main: PathBuf,
    pub path: String,
    pub branch: String,
    /// The branch's last commit when this was read.
    pub tip: String,
    /// The reason given to `git worktree lock`, often empty.
    pub locked: Option<String>,
    /// Changed and untracked files.
    pub changes: Vec<String>,
    /// Ignored files and folders. Git deletes them without a word.
    pub ignored: Vec<String>,
    /// Commits that were not part of the pull request, newest first.
    pub commits: Vec<String>,
}

/// What the user explicitly agreed to lose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Confirmed {
    pub changes: bool,
    pub commits: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    Locked,
    Unconfirmed,
    /// Something is different from what the user was shown; `None` when the
    /// worktree is gone or no longer on the branch.
    Changed(Option<Box<Cleanup>>),
    Git(String),
}

/// `owner/name` from any way to write a remote.
fn slug(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let mut parts = url.rsplit(['/', ':']);
    let (name, owner) = (parts.next()?, parts.next()?);
    (!name.is_empty() && !owner.is_empty()).then(|| format!("{owner}/{name}"))
}

fn is_ancestor(cwd: &Path, commit: &str, of: &str) -> bool {
    git(cwd, &["merge-base", "--is-ancestor", commit, of]).is_ok()
}

/// A branch name alone proves nothing: a pull request from a fork often has
/// the name of an unrelated local branch. The branch belongs to the pull
/// request when it ends in one of its commits, holds all of them, or is set to
/// follow its branch.
fn belongs(cwd: &Path, branch: &str, tip: &str, pr: &MergedPr) -> bool {
    if tip == pr.head || pr.commits.iter().any(|commit| commit == tip) {
        return true;
    }
    if is_ancestor(cwd, &pr.head, tip) {
        return true;
    }
    let config = |key: &str| {
        git(cwd, &["config", "--get", &format!("branch.{branch}.{key}")])
            .map(|value| value.trim().to_owned())
            .ok()
    };
    let (Some(remote), Some(merge)) = (config("remote"), config("merge")) else {
        return false;
    };
    // `gh pr checkout` stores a fork's address in place of a remote's name.
    let url = git(cwd, &["remote", "get-url", "--", &remote]).unwrap_or(remote);
    let Some(repo) = slug(&url) else {
        return false;
    };
    (merge == format!("refs/heads/{}", pr.branch) && repo.eq_ignore_ascii_case(&pr.head_repo))
        || (merge == format!("refs/pull/{}/head", pr.number) && repo.eq_ignore_ascii_case(&pr.repo))
}

/// Why a worktree is locked, `Some("")` without a reason.
fn lock_reason(cwd: &Path, path: &str) -> Result<Option<String>, String> {
    let list = git(cwd, &["worktree", "list", "--porcelain", "-z"])?;
    Ok(list
        .split("\0\0")
        .find(|block| block.split('\0').next() == Some(&format!("worktree {path}")))
        .and_then(|block| {
            block.split('\0').find_map(|line| {
                line.strip_prefix("locked")
                    .filter(|rest| rest.is_empty() || rest.starts_with(' '))
                    .map(|rest| rest.trim().to_owned())
            })
        }))
}

/// Changed or untracked files, and ignored ones.
fn uncommitted(path: &Path) -> Result<(Vec<String>, Vec<String>), String> {
    let status = git(
        path,
        &[
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=normal",
            "--ignored=traditional",
        ],
    )?;
    let (mut changes, mut ignored) = (Vec::new(), Vec::new());
    let mut entries = status.split('\0');
    while let Some(entry) = entries.next() {
        let (Some(code), Some(file)) = (entry.get(..2), entry.get(3..)) else {
            continue;
        };
        if code == "!!" {
            ignored.push(file.to_owned());
            continue;
        }
        if code.contains(['R', 'C']) {
            entries.next(); // The old name of a renamed file.
        }
        changes.push(file.to_owned());
    }
    // Single files such as `.env` before folders such as `node_modules/`.
    ignored.sort_by_key(|file| (file.ends_with('/'), file.clone()));
    Ok((changes, ignored))
}

/// The commits of `tip` that were not in the pull request and are not on its
/// base branch either.
fn other_commits(cwd: &Path, tip: &str, pr: &MergedPr) -> Result<Vec<String>, String> {
    let bases: Vec<String> = git(cwd, &["remote"])?
        .lines()
        .map(|remote| format!("refs/remotes/{}/{}", remote.trim(), pr.base))
        .collect();
    // `--ignore-missing`: commits pushed from elsewhere may not be here.
    let mut args = vec![
        "log",
        "-z",
        "--format=%h %s",
        "--ignore-missing",
        tip,
        "--not",
    ];
    args.push(&pr.head);
    args.extend(pr.commits.iter().map(String::as_str));
    args.extend(
        bases
            .iter()
            .map(String::as_str)
            .filter(|base| git(cwd, &["rev-parse", "--verify", "--quiet", base]).is_ok()),
    );
    args.push("--");
    Ok(git(cwd, &args)?
        .split('\0')
        .filter(|commit| !commit.is_empty())
        .map(str::to_owned)
        .collect())
}

fn inspect(main: &Path, tree: &Worktree, pr: &MergedPr) -> Result<Option<Cleanup>, String> {
    let Some(branch) = tree.branch.clone() else {
        return Ok(None);
    };
    let path = Path::new(&tree.path);
    let tip = git(path, &["rev-parse", "--verify", "HEAD"])?
        .trim()
        .to_owned();
    if !belongs(path, &branch, &tip, pr) {
        return Ok(None);
    }
    let (changes, ignored) = uncommitted(path)?;
    Ok(Some(Cleanup {
        pr: pr.clone(),
        main: main.to_owned(),
        path: tree.path.clone(),
        locked: lock_reason(main, &tree.path)?,
        commits: other_commits(path, &tip, pr)?,
        branch,
        tip,
        changes,
        ignored,
    }))
}

/// The worktree `pr` was made in, if this computer has one besides the main
/// working copy.
pub fn find(project: &Path, pr: &MergedPr) -> Result<Option<Cleanup>, String> {
    if crate::files::remote::is_remote(project) || pr.branch.is_empty() || pr.head.is_empty() {
        return Ok(None);
    }
    let trees = crate::git::worktrees(project)?;
    let Some(main) = trees.first().map(|tree| PathBuf::from(&tree.path)) else {
        return Ok(None);
    };
    match trees
        .iter()
        .find(|tree| !tree.main && !tree.missing && tree.branch.as_ref() == Some(&pr.branch))
    {
        Some(tree) => inspect(&main, tree, pr),
        None => Ok(None),
    }
}

/// Whether `shown` can be deleted now: everything is still as the user saw it
/// and they agreed to every loss. Call it right before the removal.
pub fn verify(shown: &Cleanup, confirmed: Confirmed) -> Result<(), Refused> {
    let now = find(&shown.main, &shown.pr).map_err(Refused::Git)?;
    if now.as_ref() != Some(shown) {
        return Err(Refused::Changed(now.map(Box::new)));
    }
    if shown.locked.is_some() {
        return Err(Refused::Locked);
    }
    if (!shown.changes.is_empty() && !confirmed.changes)
        || (!shown.commits.is_empty() && !confirmed.commits)
    {
        return Err(Refused::Unconfirmed);
    }
    Ok(())
}

/// Delete the branch after its worktree, unless it has moved since.
pub fn delete_branch(shown: &Cleanup) -> Result<(), String> {
    let reference = format!("refs/heads/{}", shown.branch);
    let tip = git(&shown.main, &["rev-parse", "--verify", &reference])?;
    if tip.trim() != shown.tip {
        return Err("The branch has new commits.".into());
    }
    git(&shown.main, &["branch", "-D", "--", &shown.branch])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        dir: tempfile::TempDir,
        main: PathBuf,
        tree: PathBuf,
    }

    fn run(cwd: &Path, args: &[&str]) -> String {
        git(cwd, args).unwrap().trim().to_owned()
    }

    fn commit(cwd: &Path, file: &str) -> String {
        std::fs::write(cwd.join(file), file).unwrap();
        run(cwd, &["add", "--", file]);
        run(cwd, &["commit", "-m", &format!("Add {file}")]);
        run(cwd, &["rev-parse", "HEAD"])
    }

    /// A clone of a `team/app` remote with a worktree on `fix`, whose one
    /// commit is the pull request.
    fn fixture() -> (Fixture, MergedPr) {
        let dir = tempfile::tempdir().unwrap();
        let remote = dir.path().join("team/app.git");
        std::fs::create_dir_all(&remote).unwrap();
        run(&remote, &["init", "--bare", "-b", "main"]);
        let main = dir.path().join("app");
        std::fs::create_dir(&main).unwrap();
        run(&main, &["init", "-b", "main"]);
        run(&main, &["config", "user.email", "fixture@example.invalid"]);
        run(&main, &["config", "user.name", "Fixture"]);
        run(&main, &["config", "commit.gpgsign", "false"]);
        run(
            &main,
            &["remote", "add", "origin", &remote.to_string_lossy()],
        );
        std::fs::write(main.join(".gitignore"), ".env\nbuild/\n").unwrap();
        run(&main, &["add", "."]);
        commit(&main, "base");
        run(&main, &["push", "-u", "origin", "main"]);
        let tree = dir.path().join("app-worktrees/fix");
        run(
            &main,
            &["worktree", "add", "-b", "fix", &tree.to_string_lossy()],
        );
        let head = commit(&tree, "fix.txt");
        run(&tree, &["push", "origin", "fix"]);
        let pr = MergedPr {
            number: 7,
            repo: "team/app".into(),
            head_repo: "team/app".into(),
            branch: "fix".into(),
            base: "main".into(),
            commits: vec![head.clone()],
            head,
        };
        (Fixture { dir, main, tree }, pr)
    }

    /// Merge the pull request the way GitHub does and fetch the result.
    fn merge(at: &Fixture, how: &str) {
        let github = at.dir.path().join("github");
        let remote = at.dir.path().join("team/app.git");
        run(
            at.dir.path(),
            &[
                "clone",
                &remote.to_string_lossy(),
                &github.to_string_lossy(),
            ],
        );
        run(&github, &["config", "user.email", "github@example.invalid"]);
        run(&github, &["config", "user.name", "GitHub"]);
        run(&github, &["config", "commit.gpgsign", "false"]);
        // Someone else's commit, so a rebase makes new commits too.
        commit(&github, "other.txt");
        match how {
            "squash" => {
                run(&github, &["merge", "--squash", "origin/fix"]);
                run(&github, &["commit", "-m", "Fix (#7)"]);
            }
            "rebase" => {
                run(&github, &["cherry-pick", "origin/fix"]);
            }
            _ => {
                run(&github, &["merge", "--no-ff", "--no-edit", "origin/fix"]);
            }
        }
        run(&github, &["push", "origin", "main"]);
        run(&at.main, &["fetch", "origin"]);
    }

    #[test]
    fn the_commits_of_a_merged_pull_request_are_not_a_loss_however_it_was_merged() {
        for how in ["merge", "squash", "rebase"] {
            let (at, pr) = fixture();
            merge(&at, how);
            let found = find(&at.main, &pr).unwrap().unwrap();
            assert_eq!(found.commits, Vec::<String>::new(), "{how}");
            assert_eq!(verify(&found, Confirmed::default()), Ok(()), "{how}");
        }
    }

    #[test]
    fn commits_that_were_not_in_the_pull_request_need_their_own_confirmation() {
        for pushed in [false, true] {
            let (at, pr) = fixture();
            commit(&at.tree, "later.txt");
            if pushed {
                // Pushed after the merge: still in no merged pull request.
                run(&at.tree, &["push", "origin", "fix"]);
            }
            merge(&at, "squash");
            let found = find(&at.main, &pr).unwrap().unwrap();
            assert_eq!(found.commits.len(), 1);
            assert!(found.commits[0].ends_with("Add later.txt"));
            for changes in [false, true] {
                let confirmed = Confirmed {
                    changes,
                    commits: false,
                };
                assert_eq!(verify(&found, confirmed), Err(Refused::Unconfirmed));
            }
            let confirmed = Confirmed {
                commits: true,
                changes: false,
            };
            assert_eq!(verify(&found, confirmed), Ok(()));
        }
    }

    #[test]
    fn a_pull_request_that_moved_on_without_this_computer_is_no_loss() {
        let (at, mut pr) = fixture();
        // The head was pushed from elsewhere; this computer never fetched it.
        pr.head = "1111111111111111111111111111111111111111".into();
        pr.commits.push(pr.head.clone());
        let found = find(&at.main, &pr).unwrap().unwrap();
        assert_eq!(found.commits, Vec::<String>::new());
    }

    #[test]
    fn files_that_would_be_lost_are_listed_and_changes_need_confirmation() {
        let (at, pr) = fixture();
        std::fs::write(at.tree.join(".env"), "SECRET=1").unwrap();
        std::fs::create_dir(at.tree.join("build")).unwrap();
        std::fs::write(at.tree.join("build/out"), "").unwrap();
        let found = find(&at.main, &pr).unwrap().unwrap();
        assert_eq!(found.ignored, [".env", "build/"]);
        assert_eq!(found.changes, Vec::<String>::new());
        assert_eq!(verify(&found, Confirmed::default()), Ok(()));

        std::fs::write(at.tree.join("fix.txt"), "edited").unwrap();
        std::fs::write(at.tree.join("new file.txt"), "").unwrap();
        // Not what the user was shown any more.
        let Err(Refused::Changed(Some(now))) = verify(&found, Confirmed::default()) else {
            panic!("a change after the dialog opened must stop the deletion");
        };
        assert_eq!(now.changes, ["fix.txt", "new file.txt"]);
        assert_eq!(
            verify(&now, Confirmed::default()),
            Err(Refused::Unconfirmed)
        );
        let confirmed = Confirmed {
            changes: true,
            commits: false,
        };
        assert_eq!(verify(&now, confirmed), Ok(()));
    }

    #[test]
    fn a_forks_branch_with_the_same_name_is_not_this_worktree() {
        let (at, mut pr) = fixture();
        // Their "fix" and ours have nothing in common but the name.
        pr.head_repo = "someone/app".into();
        pr.head = "2222222222222222222222222222222222222222".into();
        pr.commits = vec![pr.head.clone()];
        assert_eq!(find(&at.main, &pr).unwrap(), None);
        // Following our own `fix` does not help either.
        run(&at.tree, &["branch", "-u", "origin/fix"]);
        assert_eq!(find(&at.main, &pr).unwrap(), None);
        // Checked out from the fork, it is theirs, and our commit is extra.
        run(
            &at.tree,
            &[
                "config",
                "branch.fix.remote",
                "https://github.com/Someone/app.git",
            ],
        );
        let found = find(&at.main, &pr).unwrap().unwrap();
        assert_eq!(found.commits.len(), 1);
    }

    #[test]
    fn a_locked_worktree_says_why_and_is_kept() {
        let (at, pr) = fixture();
        let path = at.tree.to_string_lossy().into_owned();
        run(
            &at.main,
            &["worktree", "lock", "--reason", "on a USB drive", &path],
        );
        let found = find(&at.main, &pr).unwrap().unwrap();
        assert_eq!(found.locked.as_deref(), Some("on a USB drive"));
        let all = Confirmed {
            changes: true,
            commits: true,
        };
        assert_eq!(verify(&found, all), Err(Refused::Locked));
        run(&at.main, &["worktree", "unlock", &path]);
        run(&at.main, &["worktree", "lock", &path]);
        let found = find(&at.main, &pr).unwrap().unwrap();
        assert_eq!(found.locked.as_deref(), Some(""));
    }

    #[test]
    fn the_branch_is_kept_when_it_moved_after_the_check() {
        let (at, pr) = fixture();
        let found = find(&at.main, &pr).unwrap().unwrap();
        commit(&at.tree, "late.txt");
        run(
            &at.main,
            &["worktree", "remove", "--force", &at.tree.to_string_lossy()],
        );
        assert!(delete_branch(&found).is_err());
        assert!(!run(&at.main, &["branch", "--list", "fix"]).is_empty());
        let moved = Cleanup {
            tip: run(&at.main, &["rev-parse", "fix"]),
            ..found
        };
        delete_branch(&moved).unwrap();
        assert!(run(&at.main, &["branch", "--list", "fix"]).is_empty());
    }

    #[test]
    fn the_main_working_copy_is_never_offered() {
        let (at, mut pr) = fixture();
        pr.branch = "main".into();
        assert_eq!(find(&at.main, &pr).unwrap(), None);
    }

    #[test]
    fn remotes_are_read_in_every_spelling() {
        for url in [
            "https://github.com/team/app",
            "https://github.com/team/app.git/",
            "git@github.com:team/app.git",
            "ssh://git@github.com:22/team/app",
        ] {
            assert_eq!(slug(url).as_deref(), Some("team/app"), "{url}");
        }
        assert_eq!(slug("origin"), None);
    }
}
