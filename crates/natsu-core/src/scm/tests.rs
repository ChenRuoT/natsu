use super::*;
use std::path::PathBuf;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .args([
            "-c",
            "user.name=Natsu",
            "-c",
            "user.email=natsu@test",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Natsu")
        .env("GIT_AUTHOR_EMAIL", "natsu@test")
        .env("GIT_COMMITTER_NAME", "Natsu")
        .env("GIT_COMMITTER_EMAIL", "natsu@test")
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn init_git(dir: &Path, branch: &str) -> bool {
    git(dir, &["init"])
        && git(
            dir,
            &["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")],
        )
        && git(dir, &["config", "user.name", "Natsu"])
        && git(dir, &["config", "user.email", "natsu@test"])
        && git(dir, &["config", "commit.gpgsign", "false"])
        && git(dir, &["config", "core.autocrlf", "false"])
}

fn init_git_commit(dir: &Path, files: &[(&str, &str)]) -> bool {
    if !init_git(dir, "main") {
        return false;
    }
    for (name, contents) in files {
        if std::fs::write(dir.join(name), contents).is_err() {
            return false;
        }
    }
    git(dir, &["add", "."]) && git(dir, &["commit", "-m", "init"])
}

fn init_bare(dir: &Path) -> bool {
    git(dir, &["init", "--bare"])
}

fn index(dir: &Path) -> DiffIndex {
    diff_index(dir).unwrap()
}

fn file(dir: &Path, relative: &str) -> ChangedFile {
    index(dir)
        .files
        .into_iter()
        .find(|file| file.relative == relative)
        .unwrap()
}

#[test]
fn review_versions_invalidate_only_changed_file_sides() {
    let dir = tmp();
    let root = dir.path();
    assert!(init_git_commit(
        root,
        &[("a.txt", "base\n"), ("b.txt", "base\n")]
    ));
    std::fs::write(root.join("a.txt"), "stage\n").unwrap();
    assert!(git(root, &["add", "a.txt"]));
    std::fs::write(root.join("a.txt"), "work1\n").unwrap();
    std::fs::write(root.join("b.txt"), "other\n").unwrap();
    let first = diff_files(root).unwrap();
    let versions = file_diff_versions(root, &first).unwrap();
    assert_eq!(versions, file_diff_versions(root, &first).unwrap());

    std::fs::write(root.join("a.txt"), "work2\n").unwrap();
    let second = diff_files(root).unwrap();
    assert_eq!(first, second, "line counts cannot detect this edit");
    let edited = file_diff_versions(root, &second).unwrap();
    assert_ne!(versions["unstaged:a.txt"], edited["unstaged:a.txt"]);
    assert_eq!(versions["staged:a.txt"], edited["staged:a.txt"]);
    assert_eq!(versions["unstaged:b.txt"], edited["unstaged:b.txt"]);

    assert!(git(root, &["add", "a.txt"]));
    let staged = file_diff_versions(root, &second).unwrap();
    assert_ne!(edited["staged:a.txt"], staged["staged:a.txt"]);
    assert_ne!(edited["unstaged:a.txt"], staged["unstaged:a.txt"]);
    assert_eq!(edited["unstaged:b.txt"], staged["unstaged:b.txt"]);
}

#[test]
fn review_index_revalidates_closed_views_and_subdirectories() {
    let dir = tmp();
    let root = dir.path();
    std::fs::create_dir(root.join("src")).unwrap();
    assert!(init_git_commit(root, &[("src/a.txt", "base\n")]));
    std::fs::write(root.join("src/a.txt"), "edit\n").unwrap();
    let before = diff_files(root).unwrap();
    let added_name = if cfg!(windows) {
        " new file.txt"
    } else {
        " new\tfile.txt"
    };
    std::fs::write(root.join("src").join(added_name), "new\n").unwrap();
    let next = review_index(root, Some(&before)).unwrap();
    assert_eq!(next.files.len(), 2);
    assert_eq!(next.files[1].additions, before.files[0].additions);
    let sub = review_index(&root.join("src"), None).unwrap();
    assert_eq!(sub.files[0].relative, added_name);
    assert_eq!(sub.files[1].relative, "a.txt");
    let versions = file_diff_versions(&root.join("src"), &sub).unwrap();
    assert!(versions.contains_key(&format!("unstaged:{added_name}")));
    assert!(versions.contains_key("unstaged:a.txt"));
    std::fs::remove_file(root.join("src/a.txt")).unwrap();
    let deleted = review_index(root, None).unwrap();
    assert_eq!(deleted.files[1].status, "deleted");
    assert!(file_diff_versions(root, &deleted).is_ok());
}

#[test]
fn review_versions_support_repositories_with_only_untracked_files() {
    let dir = tmp();
    assert!(init_git(dir.path(), "main"));
    std::fs::write(dir.path().join("new.txt"), "new\n").unwrap();
    let snapshot = review_index(dir.path(), None).unwrap();
    assert!(file_diff_versions(dir.path(), &snapshot)
        .unwrap()
        .contains_key("unstaged:new.txt"));
}

#[test]
fn diff_stats_are_zero_outside_a_repo() {
    let dir = tmp();
    std::fs::write(dir.path().join("notes.txt"), "hello\n").unwrap();
    assert_eq!(diff_stats(dir.path()).unwrap(), DiffStats::default());
}

#[test]
fn diff_stats_count_unstaged_and_untracked() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(dir, &[("a.txt", "alpha\nbeta\ngamma\n")]));
    std::fs::write(dir.join("a.txt"), "alpha\ngamma\ndelta\n").unwrap();
    std::fs::write(dir.join("new.txt"), "hello\nworld\n").unwrap();
    std::fs::write(dir.join("ignored.txt"), "nope\n").unwrap();
    std::fs::write(dir.join(".gitignore"), "ignored.txt\n").unwrap();
    // a.txt: -beta +delta; new.txt: +2; .gitignore: +1 untracked
    assert_eq!(
        diff_stats(dir).unwrap(),
        DiffStats {
            files: 3,
            additions: 4,
            deletions: 1
        }
    );
}

#[test]
fn diff_stats_are_zero_when_clean() {
    let dir = tmp();
    assert!(init_git_commit(dir.path(), &[("a.txt", "alpha\n")]));
    assert_eq!(diff_stats(dir.path()).unwrap(), DiffStats::default());
}

#[test]
fn diff_index_lists_modified_and_untracked() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(dir, &[("a.txt", "alpha\nbeta\ngamma\n")]));
    std::fs::write(dir.join("a.txt"), "alpha\ngamma\ndelta\n").unwrap();
    std::fs::write(dir.join("new.txt"), "hello\nworld\n").unwrap();

    let index = index(dir);
    assert_eq!(index.branch.as_deref(), Some("main"));
    assert_eq!(index.files.len(), 2);
    assert_eq!((index.additions, index.deletions), (3, 1));
    let modified = &index.files[0];
    assert_eq!(modified.relative, "a.txt");
    assert_eq!(modified.status, "modified");
    assert_eq!((modified.additions, modified.deletions), (1, 1));
    assert_eq!(modified.path, path_to_js(&dir.join("a.txt")));
    let untracked = &index.files[1];
    assert_eq!(untracked.relative, "new.txt");
    assert_eq!(untracked.status, "untracked");
    assert_eq!((untracked.additions, untracked.deletions), (2, 0));
    assert!(untracked.unstaged && !untracked.staged);
}

#[test]
fn diff_index_reports_added_and_deleted() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(
        dir,
        &[("a.txt", "alpha\n"), ("b.txt", "b\n")]
    ));
    std::fs::write(dir.join("added.txt"), "x\n").unwrap();
    stage_file(dir, "added.txt").unwrap();
    std::fs::remove_file(dir.join("b.txt")).unwrap();
    assert_eq!(file(dir, "added.txt").status, "added");
    assert_eq!(file(dir, "b.txt").status, "deleted");
}

#[test]
fn diff_index_keeps_literal_non_ascii_paths() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(
        dir,
        &[("한글.md", "before\n"), ("my file.txt", "one\n")]
    ));
    assert!(git(dir, &["config", "core.quotePath", "true"]));
    std::fs::write(dir.join("한글.md"), "before\nafter\n").unwrap();
    std::fs::write(dir.join("my file.txt"), "one\ntwo\n").unwrap();

    let hangul = file(dir, "한글.md");
    assert_eq!(hangul.status, "modified");
    assert_eq!(hangul.additions, 1);
    assert!(hangul.unstaged);
    let spaced = file(dir, "my file.txt");
    assert_eq!(spaced.status, "modified");
    assert_eq!(spaced.additions, 1);
}

#[test]
fn diff_index_keeps_paths_relative_to_nested_workspace() {
    let dir = tmp();
    let dir = dir.path();
    let workspace = dir.join("sub");
    std::fs::create_dir_all(workspace.join("sub")).unwrap();
    assert!(init_git_commit(
        dir,
        &[("sub/file.txt", "original\n"), ("sub/second.txt", "old\n")],
    ));
    std::fs::write(workspace.join("file.txt"), "staged\n").unwrap();
    assert!(git(dir, &["add", "--", "sub/file.txt"]));
    std::fs::write(workspace.join("second.txt"), "unstaged\n").unwrap();
    // Without --relative this collides with the tracked sub/file.txt key.
    std::fs::write(workspace.join("sub/file.txt"), "untracked\n").unwrap();

    let changes = index(&workspace);
    assert_eq!(changes.files.len(), 3);
    for (relative, staged, unstaged) in [
        ("file.txt", true, false),
        ("second.txt", false, true),
        ("sub/file.txt", false, true),
    ] {
        let file = changes
            .files
            .iter()
            .find(|file| file.relative == relative)
            .unwrap();
        assert_eq!(file.path, path_to_js(&workspace.join(relative)));
        assert_eq!((file.staged, file.unstaged), (staged, unstaged));
    }
}

#[test]
fn diff_index_works_without_a_head() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git(dir, "main"));
    std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::write(dir.join("b.txt"), "x\n").unwrap();
    stage_file(dir, "a.txt").unwrap();
    let index = index(dir);
    assert_eq!(index.head, None);
    assert_eq!(index.branch.as_deref(), Some("main"));
    let a = &index.files[0];
    assert_eq!((a.relative.as_str(), a.status.as_str()), ("a.txt", "added"));
    assert_eq!(a.additions, 2);
    assert!(a.staged && !a.unstaged);
    assert_eq!(index.files[1].status, "untracked");
}

#[test]
fn parse_decorations_classifies_head_local_remote_and_tags() {
    let remotes = vec!["origin".to_string()];
    let (head, refs) = parse_decorations(
        "HEAD -> main, origin/main, origin/HEAD, tag: v0.1.30, fix/foo",
        Some("abc"),
        "abc",
        &remotes,
    );
    assert!(head);
    let refs: Vec<_> = refs
        .iter()
        .map(|r| (r.name.as_str(), r.kind.as_str()))
        .collect();
    assert_eq!(
        refs,
        [
            ("main", "local"),
            ("origin/main", "remote"),
            ("v0.1.30", "tag"),
            ("fix/foo", "local"),
        ]
    );
    let (head, refs) = parse_decorations("HEAD", None, "abc", &remotes);
    assert!(head && refs.is_empty());
    assert!(!parse_decorations("", Some("def"), "abc", &remotes).0);
}

#[test]
fn parse_history_log_reads_records() {
    let text = "aaaa\0aa\0bbbb cccc\0Ann\x001700000000\0HEAD -> main\0Merge it\x1e\n\
                bbbb\0\0\0Bob\0bad\0\0\x1e\nshort\0record\x1e";
    let commits = parse_history_log(text, Some("aaaa"), &[]);
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].parents, ["bbbb", "cccc"]);
    assert_eq!(commits[0].timestamp, 1_700_000_000);
    assert_eq!(commits[0].subject, "Merge it");
    assert!(commits[0].head);
    assert_eq!(commits[1].short_sha, "bbbb");
    assert_eq!(commits[1].timestamp, 0);
    assert!(commits[1].parents.is_empty() && !commits[1].head);
}

#[test]
fn history_lists_commits_parents_and_head() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(dir, &[("a.txt", "alpha\n")]));
    std::fs::write(dir.join("a.txt"), "beta\n").unwrap();
    assert!(git(dir, &["add", "."]));
    assert!(git(dir, &["commit", "-m", "second"]));

    let history = history(dir, Some(10)).unwrap();
    assert_eq!(history.commits.len(), 2);
    assert_eq!(
        history.head.as_deref(),
        Some(history.commits[0].sha.as_str())
    );
    assert_eq!(history.commits[0].subject, "second");
    assert_eq!(history.commits[1].subject, "init");
    assert_eq!(
        history.commits[0].parents,
        vec![history.commits[1].sha.clone()]
    );
    assert!(history.commits[0].head);
    assert!(!history.commits[1].head);
    assert_eq!(history.commits[0].author, "Natsu");
    assert!(history.commits[0]
        .refs
        .iter()
        .any(|r| r.kind == "local" && r.name == "main"));
    assert_eq!(super::history(dir, Some(1)).unwrap().commits.len(), 1);
}

#[test]
fn history_empty_outside_a_repo() {
    let dir = tmp();
    assert_eq!(history(dir.path(), None).unwrap(), History::default());
}

#[test]
fn history_is_empty_before_the_first_commit() {
    let dir = tmp();
    assert!(git(dir.path(), &["init", "-b", "main"]));
    assert_eq!(history(dir.path(), None).unwrap(), History::default());
}

#[test]
fn history_reports_git_failures() {
    let dir = tmp();
    let dir = dir.path();
    let error = history(&dir.join("missing"), None).unwrap_err();
    assert!(error.contains("cannot change to"), "{error}");

    assert!(init_git_commit(dir, &[("a.txt", "alpha\n")]));
    let head = history(dir, None).unwrap().head.unwrap();
    let reference = dir.join(".git/refs/heads/main");
    std::fs::write(&reference, "broken\n").unwrap();
    let error = history(dir, None).unwrap_err();
    assert!(error.contains("broken"), "{error}");

    // The branch resolves, but its commit is gone.
    std::fs::write(&reference, format!("{}\n", "1".repeat(head.len()))).unwrap();
    let error = history(dir, None).unwrap_err();
    assert!(error.starts_with("fatal: "), "{error}");

    let linked = tmp();
    std::fs::write(linked.path().join(".git"), "gitdir: /missing/gitdir\n").unwrap();
    let error = history(linked.path(), None).unwrap_err();
    // Its wording depends on the git version.
    assert!(error.starts_with("fatal: "), "{error}");
}

#[test]
fn history_records_merge_parents() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(dir, &[("a.txt", "alpha\n")]));
    assert!(git(dir, &["checkout", "-b", "feature"]));
    std::fs::write(dir.join("feat.txt"), "one\n").unwrap();
    assert!(git(dir, &["add", "."]));
    assert!(git(dir, &["commit", "-m", "feature work"]));
    assert!(git(dir, &["checkout", "main"]));
    std::fs::write(dir.join("main.txt"), "two\n").unwrap();
    assert!(git(dir, &["add", "."]));
    assert!(git(dir, &["commit", "-m", "main work"]));
    assert!(git(
        dir,
        &["merge", "feature", "--no-ff", "-m", "Merge feature"]
    ));
    let history = history(dir, Some(20)).unwrap();
    let merge = history
        .commits
        .iter()
        .find(|commit| commit.subject == "Merge feature")
        .unwrap();
    assert_eq!(merge.parents.len(), 2);
}

#[test]
fn history_skips_stash_and_unmerged_branches() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(dir, &[("a.txt", "alpha\n")]));
    assert!(git(dir, &["checkout", "-b", "feature"]));
    std::fs::write(dir.join("feat.txt"), "one\n").unwrap();
    assert!(git(dir, &["add", "."]));
    assert!(git(dir, &["commit", "-m", "feature only"]));
    std::fs::write(dir.join("wip.txt"), "stash me\n").unwrap();
    assert!(git(dir, &["stash", "push", "-u", "-m", "wip stash"]));
    assert!(git(dir, &["checkout", "main"]));
    std::fs::write(dir.join("main.txt"), "two\n").unwrap();
    assert!(git(dir, &["add", "."]));
    assert!(git(dir, &["commit", "-m", "main only"]));

    let history = history(dir, Some(20)).unwrap();
    let subjects: Vec<&str> = history
        .commits
        .iter()
        .map(|commit| commit.subject.as_str())
        .collect();
    assert!(subjects.contains(&"main only"));
    assert!(subjects.contains(&"init"));
    assert!(!subjects.iter().any(|s| s.contains("feature only")));
    assert!(!subjects
        .iter()
        .any(|s| s.contains("wip stash") || s.contains("WIP on")));
}

#[test]
fn stage_and_unstage_file() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(dir, &[("a.txt", "alpha\n")]));
    std::fs::write(dir.join("a.txt"), "beta\n").unwrap();
    stage_file(dir, "a.txt").unwrap();
    let staged = file(dir, "a.txt");
    assert!(staged.staged && !staged.unstaged);
    unstage_file(dir, "a.txt").unwrap();
    let unstaged = file(dir, "a.txt");
    assert!(!unstaged.staged && unstaged.unstaged);
}

#[test]
fn stage_and_unstage_directory() {
    let dir = tmp();
    let dir = dir.path();
    std::fs::create_dir_all(dir.join("src/nested")).unwrap();
    std::fs::create_dir_all(dir.join("src-other")).unwrap();
    assert!(init_git_commit(
        dir,
        &[
            ("src/app.ts", "before\n"),
            ("src/nested/deleted.ts", "delete me\n"),
            ("src-other/app.ts", "before\n"),
            ("ready.txt", "before\n"),
            (".gitignore", "src/ignored.txt\n"),
        ],
    ));
    std::fs::write(dir.join("src/app.ts"), "after\n").unwrap();
    std::fs::remove_dir_all(dir.join("src/nested")).unwrap();
    std::fs::create_dir_all(dir.join("src/added")).unwrap();
    std::fs::write(dir.join("src/added/new.ts"), "new\n").unwrap();
    std::fs::write(dir.join("src/ignored.txt"), "ignored\n").unwrap();
    std::fs::write(dir.join("src-other/app.ts"), "outside\n").unwrap();
    std::fs::write(dir.join("ready.txt"), "ready\n").unwrap();
    stage_file(dir, "ready.txt").unwrap();

    stage_file(dir, "src").unwrap();
    let staged = index(dir);
    assert_eq!(staged.files.len(), 5);
    for file in &staged.files {
        let in_folder = file.relative.starts_with("src/");
        assert_eq!(file.staged, in_folder || file.relative == "ready.txt");
        assert_eq!(file.unstaged, file.relative == "src-other/app.ts");
    }

    unstage_file(dir, "src").unwrap();
    let unstaged = index(dir);
    assert_eq!(unstaged.files.len(), 5);
    for file in &unstaged.files {
        assert_eq!(file.staged, file.relative == "ready.txt");
        assert_eq!(file.unstaged, file.relative != "ready.txt");
    }
    assert_eq!(
        std::fs::read_to_string(dir.join("src/app.ts")).unwrap(),
        "after\n"
    );
}

#[cfg(unix)]
#[test]
fn stage_and_unstage_literal_directory_names() {
    for folder in ["*", "folder?", "[ab]", ":(glob)*"] {
        let dir = tmp();
        let dir = dir.path();
        for directory in [folder, "a", "folderx"] {
            std::fs::create_dir(dir.join(directory)).unwrap();
        }
        let inside = format!("{folder}/inside.txt");
        let tracked = [
            inside.as_str(),
            "a/other.txt",
            "folderx/other.txt",
            "ready.txt",
        ];
        let initial: Vec<_> = tracked.iter().map(|path| (*path, "before\n")).collect();
        assert!(init_git_commit(dir, &initial));
        for path in tracked {
            std::fs::write(dir.join(path), "after\n").unwrap();
        }
        let staged_paths = || {
            git_run(dir, &["diff", "--cached", "--name-only", "-z"])
                .unwrap()
                .split('\0')
                .filter(|path| !path.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        stage_file(dir, "ready.txt").unwrap();
        stage_file(dir, folder).unwrap();
        let mut expected = vec![inside.clone(), "ready.txt".to_string()];
        expected.sort();
        assert_eq!(staged_paths(), expected, "stage folder {folder}");
        unstage_file(dir, folder).unwrap();
        assert_eq!(staged_paths(), vec!["ready.txt"], "unstage folder {folder}");
    }
}

#[test]
fn stage_all_and_unstage_all() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(
        dir,
        &[("a.txt", "alpha\n"), ("b.txt", "b\n")]
    ));
    std::fs::write(dir.join("a.txt"), "beta\n").unwrap();
    std::fs::remove_file(dir.join("b.txt")).unwrap();
    std::fs::write(dir.join("new.txt"), "hello\n").unwrap();
    stage_all(dir).unwrap();
    assert!(index(dir).files.iter().all(|f| f.staged && !f.unstaged));
    assert_eq!(file(dir, "new.txt").status, "added");
    unstage_all(dir).unwrap();
    assert!(index(dir).files.iter().all(|f| !f.staged && f.unstaged));
    assert_eq!(file(dir, "new.txt").status, "untracked");
}

#[test]
fn discard_restores_tracked_and_deletes_untracked() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(dir, &[("a.txt", "alpha\n")]));
    std::fs::write(dir.join("a.txt"), "beta\n").unwrap();
    std::fs::write(dir.join("new.txt"), "hello\n").unwrap();
    std::fs::create_dir(dir.join("newdir")).unwrap();
    std::fs::write(dir.join("newdir/x.txt"), "x\n").unwrap();
    discard_file(dir, "a.txt").unwrap();
    discard_file(dir, "new.txt").unwrap();
    discard_file(dir, "newdir").unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "alpha\n"
    );
    assert!(!dir.join("new.txt").exists());
    assert!(!dir.join("newdir/x.txt").exists());
    assert!(index(dir).files.is_empty());
}

#[test]
fn discard_all_restores_unstaged_and_keeps_staged() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(
        dir,
        &[("a.txt", "alpha\n"), ("b.txt", "one\n")]
    ));
    std::fs::write(dir.join("a.txt"), "beta\n").unwrap();
    std::fs::write(dir.join("b.txt"), "two\n").unwrap();
    stage_file(dir, "b.txt").unwrap();
    std::fs::write(dir.join("b.txt"), "three\n").unwrap();
    std::fs::write(dir.join("new.txt"), "hello\n").unwrap();
    discard_all(dir).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "alpha\n"
    );
    assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "two\n");
    assert!(!dir.join("new.txt").exists());
    let b = file(dir, "b.txt");
    assert!(b.staged && !b.unstaged);
    assert!(index(dir).files.iter().all(|file| !file.unstaged));
}

#[test]
fn discard_keeps_staged_hunks() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(dir, &[("a.txt", "alpha\n")]));
    std::fs::write(dir.join("a.txt"), "beta\n").unwrap();
    stage_file(dir, "a.txt").unwrap();
    std::fs::write(dir.join("a.txt"), "gamma\n").unwrap();
    discard_file(dir, "a.txt").unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "beta\n"
    );
    let a = file(dir, "a.txt");
    assert!(a.staged && !a.unstaged);
}

#[test]
fn stage_rejects_path_escape() {
    let dir = tmp();
    for path in ["../secret.txt", "/etc/passwd", "", "a//b"] {
        assert_eq!(stage_file(dir.path(), path).unwrap_err(), "Invalid path");
        assert!(unstage_file(dir.path(), path).is_err());
        assert!(discard_file(dir.path(), path).is_err());
    }
}

#[test]
fn commit_clears_staged_files() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(dir, &[("a.txt", "alpha\n")]));
    std::fs::write(dir.join("a.txt"), "beta\n").unwrap();
    stage_file(dir, "a.txt").unwrap();
    commit(dir, "update a", false).unwrap();
    let index = index(dir);
    assert!(index.files.is_empty());
    assert_eq!(index.head, git_stdout(dir, &["rev-parse", "HEAD"]));
    assert_eq!(head_message(dir).unwrap(), "update a");
}

#[test]
fn commit_rejects_empty_message() {
    let dir = tmp();
    assert_eq!(
        commit(dir.path(), "   ", false).unwrap_err(),
        "Commit message cannot be empty"
    );
}

#[test]
fn commit_amend_rewrites_head_with_staged_changes() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(dir, &[("a.txt", "alpha\n")]));
    std::fs::write(dir.join("a.txt"), "beta\n").unwrap();
    stage_file(dir, "a.txt").unwrap();
    commit(dir, "amended", true).unwrap();
    assert!(index(dir).files.is_empty());
    assert_eq!(
        git_stdout(dir, &["rev-list", "--count", "HEAD"]).as_deref(),
        Some("1")
    );
    assert_eq!(head_message(dir).unwrap(), "amended");
    assert_eq!(
        git_stdout(dir, &["show", "HEAD:a.txt"]).as_deref(),
        Some("beta")
    );
}

#[test]
fn head_message_returns_subject_and_body() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(dir, &[("a.txt", "alpha\n")]));
    std::fs::write(dir.join("a.txt"), "beta\n").unwrap();
    stage_file(dir, "a.txt").unwrap();
    commit(dir, "Subject line\n\nBody text", false).unwrap();
    assert_eq!(head_message(dir).unwrap(), "Subject line\n\nBody text");
}

#[test]
fn head_message_fails_without_commits() {
    let dir = tmp();
    assert!(init_git(dir.path(), "main"));
    assert_eq!(head_message(dir.path()).unwrap_err(), "No commits yet");
}

#[test]
fn signing_hint_ignores_other_errors() {
    let error = "nothing to commit, working tree clean".to_string();
    assert_eq!(with_signing_hint(error.clone()), error);
}

#[test]
fn commit_reports_signing_failure_with_hint() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(dir, &[("a.txt", "a\n")]));
    std::fs::write(dir.join("a.txt"), "b\n").unwrap();
    for args in [
        ["config", "commit.gpgsign", "true"],
        ["config", "gpg.format", "openpgp"],
        ["config", "gpg.program", "/nonexistent/natsu-gpg"],
    ] {
        assert!(git(dir, &args));
    }
    assert!(git(dir, &["add", "."]));
    let error = commit(dir, "signed", false).unwrap_err();
    assert!(error.contains("Git couldn't sign this commit"), "{error}");
}

#[test]
fn staged_context_reads_cached_diff() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(dir, &[("a.txt", "alpha\n")]));
    std::fs::write(dir.join("a.txt"), "beta\n").unwrap();
    stage_file(dir, "a.txt").unwrap();
    let context = staged_context(dir).unwrap();
    assert_eq!(context.branch.as_deref(), Some("main"));
    assert!(context.summary.contains("a.txt"));
    assert!(context.patch.contains("beta"));
}

#[test]
fn staged_context_falls_back_to_unstaged_and_untracked() {
    let dir = tmp();
    let dir = dir.path();
    assert!(init_git_commit(dir, &[("a.txt", "alpha\n")]));
    assert_eq!(staged_context(dir).unwrap_err(), "No changes to summarize");
    std::fs::write(dir.join("a.txt"), "gamma\n").unwrap();
    std::fs::write(dir.join("new.txt"), "n\n").unwrap();
    let context = staged_context(dir).unwrap();
    assert!(context.patch.contains("gamma"));
    assert!(context.summary.ends_with("\nUntracked files:\nnew.txt"));
}

fn with_origin(repo: &Path, origin: &Path) {
    assert!(init_bare(origin));
    let url = origin.to_string_lossy().into_owned();
    assert!(git(repo, &["remote", "add", "origin", &url]));
    assert!(git(repo, &["push", "-u", "origin", "main"]));
}

#[test]
fn sync_counts_unpushed_commits() {
    let (repo, origin) = (tmp(), tmp());
    let repo = repo.path();
    assert!(init_git_commit(repo, &[("a.txt", "alpha\n")]));
    with_origin(repo, origin.path());
    std::fs::write(repo.join("a.txt"), "beta\n").unwrap();
    stage_file(repo, "a.txt").unwrap();
    commit(repo, "second", false).unwrap();
    let index = index(repo);
    assert_eq!(index.remote.as_deref(), Some("origin"));
    assert_eq!(index.upstream.as_deref(), Some("origin/main"));
    assert_eq!(index.default_branch.as_deref(), Some("main"));
    assert_eq!(
        (index.ahead, index.behind, index.ahead_of_default),
        (1, 0, 1)
    );
    assert!(!index.head_pushed);
    push(repo).unwrap();
    let index = super::diff_index(repo).unwrap();
    assert_eq!(index.ahead, 0);
    assert!(index.head_pushed);
}

#[test]
fn feature_branch_without_upstream_counts_and_ranges() {
    let (repo, origin) = (tmp(), tmp());
    let repo = repo.path();
    assert!(init_git_commit(repo, &[("a.txt", "alpha\n")]));
    with_origin(repo, origin.path());
    assert!(git(repo, &["checkout", "-b", "feature"]));
    assert_eq!(
        range_context(repo).unwrap_err(),
        "No commits to include in a pull request"
    );
    std::fs::write(repo.join("a.txt"), "beta\n").unwrap();
    stage_file(repo, "a.txt").unwrap();
    commit(repo, "feature work", false).unwrap();
    let index = index(repo);
    assert_eq!(index.branch.as_deref(), Some("feature"));
    assert_eq!(index.upstream, None);
    assert_eq!((index.ahead, index.ahead_of_default), (1, 1));
    let range = range_context(repo).unwrap();
    assert_eq!(range.base, "main");
    assert_eq!(range.head, "feature");
    assert!(range.commit_summary.contains("feature work"));
    assert!(range.diff_patch.contains("+beta"));
    // First push sets the upstream.
    push(repo).unwrap();
    assert_eq!(
        super::diff_index(repo).unwrap().upstream.as_deref(),
        Some("origin/feature")
    );
}

#[test]
fn push_without_remote_errors() {
    let dir = tmp();
    assert!(init_git_commit(dir.path(), &[("a.txt", "a\n")]));
    assert_eq!(push(dir.path()).unwrap_err(), "No git remote to push to");
}

#[test]
fn sync_pulls_then_pushes() {
    let (origin, a, b) = (tmp(), tmp(), tmp());
    let (a, b): (PathBuf, PathBuf) = (a.path().into(), b.path().into());
    assert!(init_git_commit(&a, &[("a.txt", "alpha\n")]));
    with_origin(&a, origin.path());
    let url = origin.path().to_string_lossy().into_owned();
    assert!(git(
        origin.path(),
        &["symbolic-ref", "HEAD", "refs/heads/main"]
    ));
    assert!(git(
        &b,
        &[
            "clone",
            "-c",
            "core.autocrlf=false",
            "-b",
            "main",
            &url,
            "."
        ]
    ));
    for args in [
        ["config", "user.name", "Natsu"],
        ["config", "user.email", "natsu@test"],
        ["config", "commit.gpgsign", "false"],
    ] {
        assert!(git(&b, &args));
    }

    std::fs::write(a.join("a.txt"), "beta\n").unwrap();
    stage_file(&a, "a.txt").unwrap();
    commit(&a, "from-a", false).unwrap();
    sync(&a).unwrap();
    pull(&b).unwrap();
    assert_eq!(std::fs::read_to_string(b.join("a.txt")).unwrap(), "beta\n");
    assert_eq!((index(&b).ahead, index(&b).behind), (0, 0));

    std::fs::write(b.join("b.txt"), "from-b\n").unwrap();
    stage_file(&b, "b.txt").unwrap();
    commit(&b, "from-b", false).unwrap();
    std::fs::write(a.join("c.txt"), "from-a-again\n").unwrap();
    stage_file(&a, "c.txt").unwrap();
    commit(&a, "from-a-again", false).unwrap();
    sync(&a).unwrap();
    sync(&b).unwrap();
    assert!(b.join("c.txt").exists());
    sync(&a).unwrap();
    assert!(a.join("b.txt").exists());
}

#[test]
fn parse_gh_pr_list_prefers_open() {
    let json = r#"[{"number":2,"title":"Old","url":"https://example.com/2","state":"MERGED"},{"number":3,"title":"Now","url":"https://example.com/3","state":"OPEN"}]"#;
    let pr = parse_gh_pr_list(json).unwrap();
    assert_eq!(pr.number, 3);
    assert_eq!(pr.state, "open");
    let pr = parse_gh_pr_list(
        r#"[{"number":2,"title":"Old","url":"u","state":"MERGED"},{"number":1,"title":"Older","url":"u","state":"CLOSED"}]"#,
    )
    .unwrap();
    assert_eq!((pr.number, pr.state.as_str()), (2, "merged"));
    assert_eq!(parse_gh_pr_list("[]"), None);
}

#[test]
fn pr_head_filter_qualifies_branch_with_repo_owner() {
    assert_eq!(
        github_pr_head_filter("acme/widget", "feature/x").as_deref(),
        Some("acme:feature/x")
    );
    assert_eq!(github_pr_head_filter("bad", "feature"), None);
}

#[test]
fn split_github_repo_reads_owner_and_name() {
    assert_eq!(
        split_github_repo(" acme/widget ").unwrap(),
        ("acme".into(), "widget".into())
    );
    assert!(split_github_repo("acme").is_err());
    assert!(split_github_repo("acme/a/b").is_err());
    assert!(split_github_repo("ac me/widget").is_err());
}

#[test]
fn pr_create_rejects_empty_title() {
    let dir = tmp();
    assert_eq!(
        pr_create(dir.path(), "  ", "", "main", "feature", false).unwrap_err(),
        "Pull request title cannot be empty"
    );
    assert_eq!(
        pr_create(dir.path(), "", "body", "main", "feature", true).unwrap_err(),
        "Pull request title cannot be empty"
    );
}

#[test]
fn pr_create_args_includes_draft_only_when_enabled() {
    let standard = pr_create_args("Add modal", "/tmp/body.md", "develop", "feat/pr", false);
    assert_eq!(
        standard,
        vec![
            "pr",
            "create",
            "--title",
            "Add modal",
            "--body-file",
            "/tmp/body.md",
            "--base",
            "develop",
            "--head",
            "feat/pr",
        ]
    );
    assert!(!standard.contains(&"--draft"));

    let draft = pr_create_args("Add modal", "/tmp/body.md", "develop", "feat/pr", true);
    assert_eq!(
        draft,
        vec![
            "pr",
            "create",
            "--title",
            "Add modal",
            "--body-file",
            "/tmp/body.md",
            "--base",
            "develop",
            "--head",
            "feat/pr",
            "--draft",
        ]
    );
}

#[test]
fn fallback_pr_content_lists_the_commits_and_diff_summary() {
    let range = |commits: &str, diff: &str| RangeContext {
        base: "main".into(),
        head: "feat/modal".into(),
        commit_summary: commits.into(),
        diff_summary: diff.into(),
        diff_patch: String::new(),
    };
    let (title, body) = fallback_pr_content(&range(
        "Add PR modal\nFade the card in\n",
        " a.rs | 2 +-\n 1 file changed\n",
    ));
    // "Add" and "Fade" are hexadecimal digits but not commit ids.
    assert_eq!(title, "Add PR modal");
    assert_eq!(
        body,
        "## Commits\n\n- Add PR modal\n- Fade the card in\n\n## Changes\n\n```\n a.rs | 2 +-\n 1 file changed\n```"
    );
    // A remote host puts short ids in front.
    let (title, body) = fallback_pr_content(&range("ab12cd3 Add PR modal", ""));
    assert_eq!(title, "Add PR modal");
    assert_eq!(body, "## Commits\n\n- Add PR modal");
    assert_eq!(
        fallback_pr_content(&range("", "")),
        (
            "Changes on feat/modal".to_owned(),
            "Changes on feat/modal".to_owned()
        )
    );
}

fn git_cmd_path(cmd: &Command) -> Vec<PathBuf> {
    let path = cmd
        .get_envs()
        .find(|(key, _)| *key == std::ffi::OsStr::new("PATH"))
        .and_then(|(_, value)| value)
        .expect("git should get an explicit PATH");
    std::env::split_paths(path).collect()
}

#[test]
fn read_only_git_cmd_path_adds_fixed_dirs_to_inherited_path() {
    let path = git_cmd_path(&git_cmd());
    assert!(path.contains(&PathBuf::from("/opt/homebrew/bin")));
    assert!(path.contains(&PathBuf::from("/usr/local/bin")));
    if let Some(inherited) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&inherited) {
            assert!(path.contains(&dir), "missing inherited {dir:?}");
        }
    }
}

#[test]
fn local_git_never_resolves_login_shell_path() {
    for action in ["status", "diff", "add", "restore", "cat-file"] {
        let cmd = git_cmd_for_args_with_path(&[action], || {
            panic!("local git must not resolve the login-shell PATH")
        });
        assert!(git_cmd_path(&cmd).contains(&PathBuf::from("/opt/homebrew/bin")));
    }
}

#[test]
fn git_actions_that_need_helpers_use_login_shell_path() {
    for args in [
        &["commit"][..],
        &["push"],
        &["pull"],
        &["fetch"],
        &["clone"],
        &["--literal-pathspecs", "commit"],
    ] {
        let cmd = git_cmd_for_args_with_path(args, || "gui-git-path".into());
        assert!(cmd.get_envs().any(|(key, value)| {
            key == std::ffi::OsStr::new("PATH")
                && value == Some(std::ffi::OsStr::new("gui-git-path"))
        }));
    }
}

#[test]
fn editor_status_uses_one_literal_path_and_handles_partial_staging() {
    let dir = tmp();
    let root = dir.path();
    let file = "report[1].md";
    assert!(init_git_commit(
        root,
        &[(file, "one\n"), ("report1.md", "one\n")]
    ));
    std::fs::write(root.join("report1.md"), "other\n").unwrap();
    assert!(git(root, &["add", "report1.md"]));
    assert!(!editor_staged_only(root, file).unwrap());
    std::fs::write(root.join(file), "two\n").unwrap();
    assert!(!editor_staged_only(root, file).unwrap());
    assert!(git(root, &["--literal-pathspecs", "add", "--", file]));
    assert!(editor_staged_only(root, file).unwrap());
    std::fs::write(root.join(file), "three\n").unwrap();
    assert!(!editor_staged_only(root, file).unwrap());
    assert!(editor_staged_only(root, "../other").is_err());
}

#[test]
fn file_diff_reads_each_side_and_flags_binary() {
    let dir = tmp();
    assert!(init_git_commit(
        dir.path(),
        &[("a.txt", "one\ntwo\n"), ("gone.txt", "x\n")]
    ));
    std::fs::write(dir.path().join("a.txt"), "one\nTWO\n").unwrap();
    std::fs::remove_file(dir.path().join("gone.txt")).unwrap();
    std::fs::write(dir.path().join("new.txt"), "fresh\n").unwrap();
    std::fs::write(dir.path().join("bin.dat"), [0u8, 1, 2]).unwrap();
    let unstaged = file_diff(dir.path(), "a.txt", false).unwrap();
    assert_eq!(
        (unstaged.original.as_str(), unstaged.current.as_str()),
        ("one\ntwo\n", "one\nTWO\n")
    );
    assert_eq!(unstaged.status, "modified");
    assert_eq!(
        file_diff(dir.path(), "gone.txt", false).unwrap().status,
        "deleted"
    );
    let fresh = file_diff(dir.path(), "new.txt", false).unwrap();
    assert_eq!(
        (fresh.status.as_str(), fresh.original.as_str()),
        ("untracked", "")
    );
    assert!(file_diff(dir.path(), "bin.dat", false).unwrap().binary);
    assert!(file_diff(dir.path(), "../escape", false).is_err());

    assert!(git(dir.path(), &["add", "a.txt"]));
    std::fs::write(dir.path().join("a.txt"), "one\nTWO\nthree\n").unwrap();
    let staged = file_diff(dir.path(), "a.txt", true).unwrap();
    assert_eq!(
        (staged.original.as_str(), staged.current.as_str()),
        ("one\ntwo\n", "one\nTWO\n")
    );
    assert_eq!(
        file_diff(dir.path(), "a.txt", false).unwrap().original,
        "one\nTWO\n"
    );
}

#[test]
fn stage_contents_stages_a_partial_file_only() {
    let dir = tmp();
    assert!(init_git_commit(dir.path(), &[("a.txt", "one\ntwo\n")]));
    std::fs::write(dir.path().join("a.txt"), "ONE\nTWO\n").unwrap();
    stage_contents(dir.path(), "a.txt", b"ONE\ntwo\n").unwrap();
    assert_eq!(
        file_diff(dir.path(), "a.txt", true).unwrap().current,
        "ONE\ntwo\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "ONE\nTWO\n"
    );
    let file = file(dir.path(), "a.txt");
    assert!(file.staged && file.unstaged);
}

#[test]
fn commit_files_and_diffs_include_the_root_commit() {
    let dir = tmp();
    assert!(init_git_commit(dir.path(), &[("a.txt", "one\n")]));
    let root = git_stdout(dir.path(), &["rev-parse", "HEAD"]).unwrap();
    std::fs::write(dir.path().join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "bee\n").unwrap();
    assert!(git(dir.path(), &["add", "."]) && git(dir.path(), &["commit", "-m", "second"]));
    let head = git_stdout(dir.path(), &["rev-parse", "HEAD"]).unwrap();
    let files = commit_files(dir.path(), &head).unwrap();
    let summary: Vec<_> = files
        .iter()
        .map(|f| {
            (
                f.relative.as_str(),
                f.status.as_str(),
                f.additions,
                f.deletions,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [("a.txt", "modified", 1, 0), ("b.txt", "added", 1, 0)]
    );
    let diff = commit_file_diff(dir.path(), &head, "a.txt").unwrap();
    assert_eq!(
        (diff.original.as_str(), diff.current.as_str()),
        ("one\n", "one\ntwo\n")
    );
    let first = commit_file_diff(dir.path(), &root, "a.txt").unwrap();
    assert_eq!(
        (first.status.as_str(), first.original.as_str()),
        ("added", "")
    );
    assert_eq!(commit_files(dir.path(), &root).unwrap().len(), 1);
    assert!(commit_files(dir.path(), "not-a-sha").is_err());
}

#[test]
fn remote_file_diff_versions_sends_one_batch_rpc_and_deserializes_metadata() {
    let cwd = Path::new("remote://linux/home/code");
    let files: Vec<ChangedFile> = (0..25)
        .map(|i| ChangedFile {
            path: format!("remote://linux/home/code/file-{i}.rs"),
            relative: format!("file-{i}.rs"),
            status: "modified".into(),
            additions: 1,
            deletions: 1,
            staged: true,
            unstaged: true,
        })
        .collect();
    let snapshot = DiffIndex {
        head: Some("deadbeef".into()),
        files,
        ..Default::default()
    };

    let mut calls = Vec::new();
    let versions = review::remote_file_diff_versions(cwd, &snapshot, &mut |command, args| {
        calls.push(command.to_string());
        remote_workspace::run_with(command, args, |env, params| {
            assert_eq!(env, "linux");
            assert_eq!(params["command"], "git_file_diff_versions");
            assert_eq!(params["args"]["cwd"], "/home/code");
            assert_eq!(params["args"]["head"], "deadbeef");
            assert_eq!(params["args"]["files"].as_array().unwrap().len(), 25);

            let mut map = serde_json::Map::new();
            for i in 0..25 {
                map.insert(
                    format!("staged:file-{i}.rs"),
                    json!({
                        "index": format!("100644 {i:040x} 0\n"),
                        "head": "deadbeef",
                        "disk": null,
                    }),
                );
                map.insert(
                    format!("unstaged:file-{i}.rs"),
                    json!({
                        "index": format!("100644 {i:040x} 0\n"),
                        "head": null,
                        "disk": {
                            "len": 12,
                            "modifiedNs": "1735344000123456789",
                            "createdNs": "1735343000000000000",
                            "dev": 7,
                            "ino": 100 + i,
                            "ctime": 1735344000,
                            "ctimeNsec": 123456789,
                        },
                    }),
                );
            }
            Ok(serde_json::Value::Object(map))
        })
    })
    .unwrap();

    assert_eq!(calls, vec!["git_file_diff_versions"]);
    assert_eq!(versions.len(), 50);

    // Equal-line-count unstaged edit (only ctimeNsec/modifiedNs changes) invalidates unstaged side.
    let edited = review::remote_file_diff_versions(cwd, &snapshot, &mut |command, args| {
        remote_workspace::run_with(command, args, |_, _| {
            let mut map = serde_json::Map::new();
            for i in 0..25 {
                map.insert(
                    format!("staged:file-{i}.rs"),
                    json!({
                        "index": format!("100644 {i:040x} 0\n"),
                        "head": "deadbeef",
                        "disk": null,
                    }),
                );
                map.insert(
                    format!("unstaged:file-{i}.rs"),
                    json!({
                        "index": format!("100644 {i:040x} 0\n"),
                        "head": null,
                        "disk": if i == 0 {
                            json!({
                                "len": 12,
                                "modifiedNs": "1735344001999999999",
                                "createdNs": "1735343000000000000",
                                "dev": 7,
                                "ino": 100,
                                "ctime": 1735344001,
                                "ctimeNsec": 999999999,
                            })
                        } else if i == 1 {
                            // Deleted file records no disk metadata.
                            serde_json::Value::Null
                        } else {
                            json!({
                                "len": 12,
                                "modifiedNs": "1735344000123456789",
                                "createdNs": "1735343000000000000",
                                "dev": 7,
                                "ino": 100 + i,
                                "ctime": 1735344000,
                                "ctimeNsec": 123456789,
                            })
                        },
                    }),
                );
            }
            Ok(serde_json::Value::Object(map))
        })
    })
    .unwrap();

    assert_ne!(versions["unstaged:file-0.rs"], edited["unstaged:file-0.rs"]);
    assert_eq!(versions["staged:file-0.rs"], edited["staged:file-0.rs"]);
    assert_ne!(versions["unstaged:file-1.rs"], edited["unstaged:file-1.rs"]);
    assert_eq!(versions["unstaged:file-2.rs"], edited["unstaged:file-2.rs"]);
}

fn remote_snapshot(count: usize) -> DiffIndex {
    DiffIndex {
        head: Some("deadbeef".into()),
        files: (0..count)
            .map(|i| ChangedFile {
                path: format!("remote://linux/home/code/{i}.rs"),
                relative: format!("{i}.rs"),
                status: "modified".into(),
                additions: 1,
                deletions: 1,
                staged: i % 2 == 0,
                unstaged: true,
            })
            .collect(),
        ..Default::default()
    }
}

/// A host's reply to `git_file_diff_versions`, one entry per changed side.
fn versions_reply(files: &[serde_json::Value]) -> serde_json::Map<String, serde_json::Value> {
    let mut map = serde_json::Map::new();
    for file in files {
        for side in ["staged", "unstaged"] {
            if file[side] == true {
                map.insert(
                    format!("{side}:{}", file["relative"].as_str().unwrap()),
                    json!({"index": "100644 oid 0\n", "head": null, "disk": null}),
                );
            }
        }
    }
    map
}

#[test]
fn an_older_host_still_reports_edits_that_keep_the_line_count() {
    let cwd = Path::new("remote://linux/home/code");
    let snapshot = remote_snapshot(2);
    let mut calls = Vec::new();
    let mut read = |contents: &str| {
        review::remote_file_diff_versions(cwd, &snapshot, &mut |command, args| {
            remote_workspace::run_with(command, args, |env, params| {
                assert_eq!(env, "linux");
                let (command, args) = (params["command"].as_str().unwrap(), &params["args"]);
                calls.push(command.to_string());
                if command != "git_file_diff" {
                    return Err("Unsupported workspace command".into());
                }
                assert_eq!(args["cwd"], "/home/code");
                let current = if args["relative"] == "1.rs" && args["staged"] == false {
                    contents
                } else {
                    "same\n"
                };
                Ok(json!({
                    "path": args["relative"], "relative": args["relative"],
                    "status": "modified", "original": "base\n", "current": current,
                    "binary": false, "tooLarge": false,
                }))
            })
        })
        .unwrap()
    };
    let first = read("one\n");
    let again = read("one\n");
    let edited = read("two\n");
    assert_eq!(first, again);
    assert_eq!(first.len(), 3);
    assert_ne!(first["unstaged:1.rs"], edited["unstaged:1.rs"]);
    assert_eq!(first["staged:0.rs"], edited["staged:0.rs"]);
    assert_eq!(first["unstaged:0.rs"], edited["unstaged:0.rs"]);
    assert_eq!(
        calls[..4],
        [
            "git_file_diff_versions",
            "git_file_diff",
            "git_file_diff",
            "git_file_diff"
        ]
    );
}

#[test]
fn only_an_older_host_gets_the_file_by_file_requests() {
    let mut calls = 0;
    let error = review::remote_file_diff_versions(
        Path::new("remote://linux/home/code"),
        &remote_snapshot(2),
        &mut |command, args| {
            calls += 1;
            remote_workspace::run_with(command, args, |_, _| {
                Err("Path is outside the workspace".into())
            })
        },
    )
    .unwrap_err();
    assert_eq!(error, "Path is outside the workspace");
    assert_eq!(calls, 1);
}

#[test]
fn long_change_lists_are_requested_in_parts_without_losing_a_file() {
    let cwd = Path::new("remote://linux/home/code");
    let count = review::REMOTE_VERSION_FILES * 2 + 5;
    let snapshot = remote_snapshot(count);
    let mut parts = Vec::new();
    let versions = review::remote_file_diff_versions(cwd, &snapshot, &mut |_, args| {
        let files = args["files"].as_array().unwrap();
        parts.push(files.len());
        Ok(versions_reply(files).into())
    })
    .unwrap();
    assert_eq!(
        parts,
        [
            review::REMOTE_VERSION_FILES,
            review::REMOTE_VERSION_FILES,
            5
        ]
    );
    assert_eq!(versions.len(), count + count.div_ceil(2));
    for file in &snapshot.files {
        assert!(versions.contains_key(&format!("unstaged:{}", file.relative)));
    }

    // A reply that leaves a file out is an error, not a file that never changes.
    let error = review::remote_file_diff_versions(cwd, &remote_snapshot(3), &mut |_, args| {
        let mut reply = versions_reply(args["files"].as_array().unwrap());
        reply.remove("unstaged:1.rs");
        Ok(reply.into())
    })
    .unwrap_err();
    assert!(error.contains("no version for unstaged:1.rs"), "{error}");
}

fn record_git_calls<T>(f: impl FnOnce() -> T) -> (T, Vec<Vec<String>>) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            GIT_CALL_LOG.with(|log| {
                *log.borrow_mut() = None;
            });
        }
    }
    GIT_CALL_LOG.with(|log| {
        *log.borrow_mut() = Some(Vec::new());
    });
    let _reset = Reset;
    let result = f();
    let calls = GIT_CALL_LOG.with(|log| log.borrow_mut().take().unwrap_or_default());
    (result, calls)
}

fn first_git_subcommand(call: &[String]) -> &str {
    match call.first().map(String::as_str) {
        Some("--literal-pathspecs") => call.get(1).map(String::as_str).unwrap_or(""),
        Some(first) => first,
        None => "",
    }
}

#[test]
fn diff_index_subprocess_budget_for_clean_and_dirty_normal_branch() {
    let (repo, origin) = (tmp(), tmp());
    let repo = repo.path();
    assert!(init_git_commit(repo, &[("a.txt", "alpha\n")]));
    with_origin(repo, origin.path());
    assert!(git(
        repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ]
    ));

    // Clean normal branch: 3 git subprocesses (status, remote, symbolic-ref).
    let (clean, clean_calls) = record_git_calls(|| index(repo));
    assert!(clean.files.is_empty());
    assert_eq!(clean.branch.as_deref(), Some("main"));
    assert_eq!(clean.upstream.as_deref(), Some("origin/main"));
    assert_eq!(clean.default_branch.as_deref(), Some("main"));
    assert_eq!(
        (clean.ahead, clean.behind, clean.ahead_of_default),
        (0, 0, 0)
    );
    assert!(clean.head_pushed);
    assert_eq!(clean_calls.len(), 3, "clean calls: {clean_calls:?}");
    assert!(!clean_calls
        .iter()
        .any(|c| first_git_subcommand(c) == "diff"));
    assert!(!clean_calls
        .iter()
        .any(|c| first_git_subcommand(c) == "rev-list"));
    assert!(!clean_calls
        .iter()
        .any(|c| first_git_subcommand(c) == "for-each-ref"));

    // Untracked-only: still 3 git subprocesses (no `git diff --numstat`).
    std::fs::write(repo.join("new.txt"), "hello\nworld\n").unwrap();
    let (untracked_only, untracked_calls) = record_git_calls(|| index(repo));
    assert_eq!(untracked_only.files.len(), 1);
    assert_eq!(untracked_only.files[0].status, "untracked");
    assert_eq!(untracked_only.files[0].additions, 2);
    assert_eq!(
        untracked_calls.len(),
        3,
        "untracked-only calls: {untracked_calls:?}"
    );

    // Dirty tracked + untracked: 4 git subprocesses (status, diff --numstat, remote, symbolic-ref).
    std::fs::write(repo.join("a.txt"), "alpha\nbeta\n").unwrap();
    let (dirty, dirty_calls) = record_git_calls(|| index(repo));
    assert_eq!(dirty.files.len(), 2);
    assert_eq!((dirty.additions, dirty.deletions), (3, 0));
    assert_eq!(dirty_calls.len(), 4, "dirty calls: {dirty_calls:?}");
    assert_eq!(
        dirty_calls
            .iter()
            .filter(|c| first_git_subcommand(c) == "diff")
            .count(),
        1
    );
}

#[test]
fn diff_index_deduplicates_sync_queries_across_upstream_states() {
    let (repo, origin) = (tmp(), tmp());
    let repo = repo.path();
    assert!(init_git_commit(repo, &[("a.txt", "alpha\n")]));
    with_origin(repo, origin.path());
    assert!(git(
        repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ]
    ));

    // Case 1: upstream == default_ref with ahead > 0 reuses ahead as ahead_of_default (no rev-list).
    std::fs::write(repo.join("a.txt"), "beta\n").unwrap();
    stage_file(repo, "a.txt").unwrap();
    commit(repo, "unpushed on main", false).unwrap();
    let (ahead_main, ahead_calls) = record_git_calls(|| index(repo));
    assert_eq!(ahead_main.upstream.as_deref(), Some("origin/main"));
    assert_eq!(
        (
            ahead_main.ahead,
            ahead_main.behind,
            ahead_main.ahead_of_default
        ),
        (1, 0, 1)
    );
    assert!(!ahead_main.head_pushed);
    assert_eq!(
        ahead_calls
            .iter()
            .filter(|c| first_git_subcommand(c) == "rev-list")
            .count(),
        0,
        "ahead_calls: {ahead_calls:?}"
    );
    push(repo).unwrap();

    // Case 2: upstream == None with default_ref present calls rev-list only once.
    assert!(git(repo, &["checkout", "-b", "feature"]));
    std::fs::write(repo.join("a.txt"), "gamma\n").unwrap();
    stage_file(repo, "a.txt").unwrap();
    commit(repo, "feature commit", false).unwrap();
    let (no_up, no_up_calls) = record_git_calls(|| index(repo));
    assert_eq!(no_up.branch.as_deref(), Some("feature"));
    assert_eq!(no_up.upstream, None);
    assert_eq!(
        (no_up.ahead, no_up.behind, no_up.ahead_of_default),
        (1, 0, 1)
    );
    assert!(!no_up.head_pushed);
    assert_eq!(
        no_up_calls
            .iter()
            .filter(|c| first_git_subcommand(c) == "rev-list")
            .count(),
        1,
        "no_up_calls: {no_up_calls:?}"
    );

    // Case 3: pushed feature branch (upstream != default_ref, ahead == 0) skips for-each-ref --contains.
    push(repo).unwrap();
    let (pushed_feat, pushed_feat_calls) = record_git_calls(|| index(repo));
    assert_eq!(pushed_feat.upstream.as_deref(), Some("origin/feature"));
    assert_eq!(
        (
            pushed_feat.ahead,
            pushed_feat.behind,
            pushed_feat.ahead_of_default
        ),
        (0, 0, 1)
    );
    assert!(pushed_feat.head_pushed);
    assert!(
        !pushed_feat_calls
            .iter()
            .any(|c| first_git_subcommand(c) == "for-each-ref"),
        "pushed_feat_calls: {pushed_feat_calls:?}"
    );
}

#[test]
fn diff_index_handles_detached_head_and_missing_remote_head() {
    let (repo, origin) = (tmp(), tmp());
    let repo = repo.path();
    assert!(init_git(repo, "master"));
    std::fs::write(repo.join("a.txt"), "alpha\n").unwrap();
    assert!(git(repo, &["add", "."]) && git(repo, &["commit", "-m", "init"]));
    assert!(init_bare(origin.path()));
    let url = origin.path().to_string_lossy().into_owned();
    assert!(git(repo, &["remote", "add", "origin", &url]));
    assert!(git(repo, &["push", "-u", "origin", "master"]));
    // Deliberately no `refs/remotes/origin/HEAD` symbolic ref.

    let (master_idx, master_calls) = record_git_calls(|| index(repo));
    assert_eq!(master_idx.default_branch.as_deref(), Some("master"));
    assert_eq!(
        master_calls
            .iter()
            .filter(|c| first_git_subcommand(c) == "show-ref")
            .count(),
        0,
        "master_calls: {master_calls:?}"
    );
    assert_eq!(
        master_calls
            .iter()
            .filter(|c| first_git_subcommand(c) == "for-each-ref")
            .count(),
        1,
        "master_calls: {master_calls:?}"
    );

    // Detached HEAD reports short SHA in `branch` and full SHA in `head`.
    let full_head = git_stdout(repo, &["rev-parse", "HEAD"]).unwrap();
    let short_head = git_stdout(repo, &["rev-parse", "--short", "HEAD"]).unwrap();
    assert!(git(repo, &["checkout", "--detach", "HEAD"]));
    let detached = index(repo);
    assert_eq!(detached.head.as_deref(), Some(full_head.as_str()));
    assert_eq!(detached.branch.as_deref(), Some(short_head.as_str()));
    assert_eq!(detached.upstream, None);
    assert!(detached.head_pushed);
}

#[test]
fn diff_index_handles_mixed_staged_unstaged_and_merge_conflicts() {
    let dir = tmp();
    let root = dir.path();
    assert!(init_git_commit(
        root,
        &[("a.txt", "base\n"), ("conflict.txt", "line\n")]
    ));

    // Mixed staged + unstaged edit on the same file, plus binary untracked file.
    std::fs::write(root.join("a.txt"), "staged\n").unwrap();
    stage_file(root, "a.txt").unwrap();
    std::fs::write(root.join("a.txt"), "staged\nunstaged\n").unwrap();
    std::fs::write(root.join("bin.dat"), [0u8, 1, 2, b'\n']).unwrap();

    let snapshot = index(root);
    let a = snapshot
        .files
        .iter()
        .find(|f| f.relative == "a.txt")
        .unwrap();
    assert_eq!(a.status, "modified");
    assert!(a.staged && a.unstaged);
    assert_eq!((a.additions, a.deletions), (2, 1));
    let bin = snapshot
        .files
        .iter()
        .find(|f| f.relative == "bin.dat")
        .unwrap();
    assert_eq!(bin.status, "untracked");
    assert_eq!((bin.additions, bin.deletions), (0, 0));

    // Create a merge conflict (`u UU ...`) and verify it is reported accurately.
    discard_all(root).unwrap();
    unstage_all(root).unwrap();
    discard_all(root).unwrap();
    assert!(git(root, &["checkout", "-b", "side"]));
    std::fs::write(root.join("conflict.txt"), "side\n").unwrap();
    assert!(git(root, &["add", "conflict.txt"]) && git(root, &["commit", "-m", "side"]));
    assert!(git(root, &["checkout", "main"]));
    std::fs::write(root.join("conflict.txt"), "main\n").unwrap();
    assert!(git(root, &["add", "conflict.txt"]) && git(root, &["commit", "-m", "main"]));
    assert!(!git(root, &["merge", "side"]));

    let conflicted = file(root, "conflict.txt");
    assert_eq!(conflicted.status, "modified");
    assert!(conflicted.staged && conflicted.unstaged);
}

#[test]
fn discard_all_skips_remote_sync_queries() {
    let (repo, origin) = (tmp(), tmp());
    let repo = repo.path();
    assert!(init_git_commit(repo, &[("a.txt", "alpha\n")]));
    with_origin(repo, origin.path());
    std::fs::write(repo.join("a.txt"), "beta\n").unwrap();
    std::fs::write(repo.join("temp.txt"), "untracked\n").unwrap();

    let (result, calls) = record_git_calls(|| discard_all(repo));
    result.unwrap();
    assert_eq!(
        std::fs::read_to_string(repo.join("a.txt")).unwrap(),
        "alpha\n"
    );
    assert!(!repo.join("temp.txt").exists());
    for forbidden in ["remote", "symbolic-ref", "rev-list", "for-each-ref"] {
        assert!(
            !calls.iter().any(|c| first_git_subcommand(c) == forbidden),
            "discard_all should not run `{forbidden}`, calls: {calls:?}"
        );
    }
}

#[test]
fn discard_all_batches_tracked_and_untracked_by_depth() {
    let dir = tmp();
    let repo = dir.path();
    std::fs::create_dir_all(repo.join("dir")).unwrap();
    let initial = [
        ("a.txt", "alpha\n"),
        ("b.txt", "beta\n"),
        ("c.txt", "gamma\n"),
        ("dir/nested.txt", "nested\n"),
        ("file [1].txt", "brackets\n"),
        #[cfg(not(windows))]
        ("glob*?.txt", "glob\n"),
    ];
    assert!(init_git_commit(repo, &initial));

    // Modify multiple tracked files including special characters.
    std::fs::write(repo.join("a.txt"), "alpha-dirty\n").unwrap();
    std::fs::write(repo.join("dir/nested.txt"), "nested-dirty\n").unwrap();
    std::fs::write(repo.join("file [1].txt"), "brackets-dirty\n").unwrap();
    #[cfg(not(windows))]
    std::fs::write(repo.join("glob*?.txt"), "glob-dirty\n").unwrap();

    // Mixed staged + unstaged change on b.txt; staged-only change on c.txt.
    std::fs::write(repo.join("b.txt"), "beta-staged\n").unwrap();
    stage_file(repo, "b.txt").unwrap();
    std::fs::write(repo.join("b.txt"), "beta-staged-and-unstaged\n").unwrap();
    std::fs::write(repo.join("c.txt"), "gamma-staged\n").unwrap();
    stage_file(repo, "c.txt").unwrap();

    // Multiple untracked files and untracked directory with special characters.
    std::fs::write(repo.join("u1.txt"), "untracked-1\n").unwrap();
    std::fs::write(repo.join("u2.txt"), "untracked-2\n").unwrap();
    std::fs::create_dir_all(repo.join("untracked dir/sub")).unwrap();
    std::fs::write(repo.join("untracked dir/sub/u3.txt"), "untracked-3\n").unwrap();
    std::fs::write(repo.join("untracked [2].txt"), "untracked-brackets\n").unwrap();
    #[cfg(not(windows))]
    std::fs::write(repo.join("untracked*?.txt"), "untracked-glob\n").unwrap();

    let (result, calls) = record_git_calls(|| discard_all(repo));
    result.unwrap();

    for forbidden in ["diff", "ls-files"] {
        assert!(
            !calls.iter().any(|c| first_git_subcommand(c) == forbidden),
            "discard_all should not run `{forbidden}`, calls: {calls:?}"
        );
    }
    assert!(
        calls.len() <= 7,
        "discard_all should use at most 7 git subprocesses, got {}: {calls:?}",
        calls.len()
    );

    assert_eq!(
        std::fs::read_to_string(repo.join("a.txt")).unwrap(),
        "alpha\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("dir/nested.txt")).unwrap(),
        "nested\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("file [1].txt")).unwrap(),
        "brackets\n"
    );
    #[cfg(not(windows))]
    assert_eq!(
        std::fs::read_to_string(repo.join("glob*?.txt")).unwrap(),
        "glob\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("b.txt")).unwrap(),
        "beta-staged\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("c.txt")).unwrap(),
        "gamma-staged\n"
    );
    assert!(!repo.join("u1.txt").exists());
    assert!(!repo.join("u2.txt").exists());
    assert!(!repo.join("untracked dir/sub/u3.txt").exists());
    assert!(!repo.join("untracked [2].txt").exists());
    #[cfg(not(windows))]
    assert!(!repo.join("untracked*?.txt").exists());

    let remaining = index(repo).files;
    assert_eq!(remaining.len(), 2, "{remaining:?}");
    assert!(remaining.iter().all(|f| f.staged && !f.unstaged));

    // When only staged changes remain, discard_all should return after status alone.
    let (second_result, second_calls) = record_git_calls(|| discard_all(repo));
    second_result.unwrap();
    assert_eq!(
        second_calls.len(),
        1,
        "expected single status call when nothing is unstaged, got: {second_calls:?}"
    );
    assert_eq!(first_git_subcommand(&second_calls[0]), "status");
}

#[test]
fn discard_all_in_subdirectory_only_discards_current_subtree() {
    let dir = tmp();
    let repo = dir.path();
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    assert!(init_git_commit(
        repo,
        &[("outside.txt", "out\n"), ("sub/inside.txt", "in\n")]
    ));
    std::fs::write(repo.join("outside.txt"), "out-dirty\n").unwrap();
    std::fs::write(repo.join("outside-new.txt"), "out-new\n").unwrap();
    std::fs::write(repo.join("sub/inside.txt"), "in-dirty\n").unwrap();
    std::fs::write(repo.join("sub/inside-new.txt"), "in-new\n").unwrap();

    let (result, calls) = record_git_calls(|| discard_all(&repo.join("sub")));
    result.unwrap();
    assert!(
        calls.len() <= 6,
        "subdirectory discard_all should use at most 6 git calls, got {}: {calls:?}",
        calls.len()
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("sub/inside.txt")).unwrap(),
        "in\n"
    );
    assert!(!repo.join("sub/inside-new.txt").exists());
    assert_eq!(
        std::fs::read_to_string(repo.join("outside.txt")).unwrap(),
        "out-dirty\n"
    );
    assert!(repo.join("outside-new.txt").exists());
}

#[test]
fn chunk_git_paths_splits_by_count_and_byte_budget() {
    use super::discard::chunk_git_paths;
    let empty: Vec<String> = Vec::new();
    assert!(chunk_git_paths(&empty, 16_384, 200).is_empty());

    let five: Vec<String> = (0..5).map(|i| format!("file_{i}.txt")).collect();
    let by_count = chunk_git_paths(&five, 16_384, 2);
    assert_eq!(by_count.len(), 3);
    assert_eq!(by_count[0].len(), 2);
    assert_eq!(by_count[1].len(), 2);
    assert_eq!(by_count[2].len(), 1);

    // Each path is 10 bytes + 3 overhead = 13 bytes; budget of 26 fits 2 paths per chunk.
    let fixed: Vec<String> = (0..5).map(|i| format!("012345678{i}")).collect();
    let by_bytes = chunk_git_paths(&fixed, 26, 200);
    assert_eq!(by_bytes.len(), 3);
    assert_eq!(by_bytes[0].len(), 2);
    assert_eq!(by_bytes[1].len(), 2);
    assert_eq!(by_bytes[2].len(), 1);

    // A single path exceeding max_bytes is still emitted in its own chunk.
    let huge = vec!["a".repeat(64), "b.txt".to_string()];
    let oversized = chunk_git_paths(&huge, 16, 200);
    assert_eq!(oversized.len(), 2);
    assert_eq!(oversized[0], &huge[0..1]);
    assert_eq!(oversized[1], &huge[1..2]);
}

#[test]
fn diff_index_keeps_unusual_paths_and_intent_to_add_in_one_entry() {
    let dir = tmp();
    let root = dir.path();
    assert!(init_git_commit(root, &[("keep.txt", "base\n")]));
    let nested = root.join("sub dir");
    std::fs::create_dir(&nested).unwrap();
    std::fs::write(nested.join(" 中文 a.txt"), "one\n").unwrap();
    std::fs::write(nested.join("intent.txt"), "new\n").unwrap();
    assert!(git(root, &["add", "sub dir/ 中文 a.txt"]));
    assert!(git(root, &["commit", "-m", "nested"]));
    std::fs::write(nested.join(" 中文 a.txt"), "one\ntwo\n").unwrap();
    assert!(git(root, &["add", "-N", "sub dir/intent.txt"]));

    for (at, prefix) in [(root, "sub dir/"), (nested.as_path(), "")] {
        let files = index(at).files;
        assert_eq!(files.len(), 2, "{files:?}");
        let edited = files
            .iter()
            .find(|f| f.relative == format!("{prefix} 中文 a.txt"))
            .unwrap();
        assert_eq!((edited.additions, edited.deletions), (1, 0));
        assert_eq!(edited.status, "modified");
        let intent = files
            .iter()
            .find(|f| f.relative == format!("{prefix}intent.txt"))
            .unwrap();
        assert_eq!(intent.status, "added");
        assert!(intent.unstaged && !intent.staged);
    }
}

#[test]
fn diff_index_ignores_submodules_that_only_have_untracked_files() {
    let (dir, source) = (tmp(), tmp());
    let root = dir.path();
    assert!(init_git_commit(source.path(), &[("lib.txt", "lib\n")]));
    assert!(init_git_commit(root, &[("a.txt", "base\n")]));
    let url = source.path().to_string_lossy().into_owned();
    assert!(git(
        root,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            &url,
            "lib",
        ]
    ));
    assert!(git(root, &["commit", "-m", "submodule"]));

    std::fs::write(root.join("lib/untracked.txt"), "x\n").unwrap();
    assert!(index(root).files.is_empty());

    std::fs::write(root.join("lib/lib.txt"), "edited\n").unwrap();
    let changed = file(root, "lib");
    assert_eq!(changed.status, "modified");
    assert!(changed.unstaged && !changed.staged);
}

#[test]
fn a_local_upstream_does_not_count_as_pushed() {
    let (repo, origin) = (tmp(), tmp());
    let repo = repo.path();
    assert!(init_git_commit(repo, &[("a.txt", "alpha\n")]));
    with_origin(repo, origin.path());
    std::fs::write(repo.join("a.txt"), "beta\n").unwrap();
    stage_file(repo, "a.txt").unwrap();
    commit(repo, "only local", false).unwrap();
    assert!(git(repo, &["checkout", "-b", "topic", "--track", "main"]));

    let snapshot = index(repo);
    assert_eq!(snapshot.upstream.as_deref(), Some("main"));
    assert_eq!((snapshot.ahead, snapshot.ahead_of_default), (0, 1));
    assert!(!snapshot.head_pushed);
}

fn full_scan_index_map(root: &Path) -> HashMap<String, String> {
    let listing = git_run(root, &["ls-files", "--stage", "-z", "--", "."]).unwrap();
    let mut map: HashMap<String, String> = HashMap::new();
    for record in listing.split('\0') {
        if let Some((version, path)) = record.split_once('\t') {
            let entry = map.entry(path.to_string()).or_default();
            entry.push_str(version);
            entry.push('\n');
        }
    }
    map
}

#[test]
fn batch_ls_files_paths_respects_count_byte_and_oversized_limits() {
    assert!(review::batch_ls_files_paths(&[], 4, 64).is_empty());

    let short = ["a", "b", "c", "d", "e"];
    assert_eq!(
        review::batch_ls_files_paths(&short, 2, 1024),
        vec![&["a", "b"][..], &["c", "d"][..], &["e"][..]]
    );

    // Each 10-byte path has cost 14; max_bytes = 30 fits 2 per batch.
    let medium = ["0123456789", "abcdefghij", "klmnopqrst", "uvwxyz0123"];
    assert_eq!(
        review::batch_ls_files_paths(&medium, 100, 30),
        vec![
            &["0123456789", "abcdefghij"][..],
            &["klmnopqrst", "uvwxyz0123"][..],
        ]
    );

    // A single path larger than max_bytes still makes progress in its own batch.
    let oversized = ["0123456789abcdef", "x"];
    assert_eq!(
        review::batch_ls_files_paths(&oversized, 10, 8),
        vec![&["0123456789abcdef"][..], &["x"][..]]
    );
}

#[test]
fn file_diff_versions_clean_snapshot_skips_git_subprocess() {
    let dir = tmp();
    let root = dir.path();
    assert!(init_git_commit(root, &[("a.txt", "base\n")]));
    let snapshot = diff_files(root).unwrap();
    assert!(snapshot.files.is_empty());

    let (versions, calls) = record_git_calls(|| file_diff_versions(root, &snapshot).unwrap());
    assert!(versions.is_empty());
    assert!(
        calls.is_empty(),
        "clean snapshot should not spawn git subprocesses, got: {calls:?}"
    );
}

#[test]
fn file_diff_versions_matches_full_scan_for_special_chars_conflicts_and_untracked() {
    let dir = tmp();
    let root = dir.path();
    let tracked_files: &[(&str, &str)] = &[
        ("a[1].txt", "base\n"),
        ("-dash.txt", "base\n"),
        ("my file.txt", "base\n"),
        ("한글.md", "base\n"),
        ("deleted_wt.txt", "gone\n"),
        ("deleted_staged.txt", "gone\n"),
        ("conflict.txt", "base\n"),
        ("untouched.txt", "keep\n"),
        #[cfg(not(windows))]
        ("foo*.rs", "base\n"),
        #[cfg(not(windows))]
        ("what?.txt", "base\n"),
        #[cfg(not(windows))]
        (":(top)literal.txt", "base\n"),
    ];
    assert!(init_git_commit(root, tracked_files));

    // Create a merge conflict on conflict.txt so stages 1, 2, and 3 exist in the index.
    assert!(git(root, &["checkout", "-b", "branch-a"]));
    std::fs::write(root.join("conflict.txt"), "branch-a\n").unwrap();
    assert!(git(root, &["add", "conflict.txt"]));
    assert!(git(root, &["commit", "-m", "branch-a"]));
    assert!(git(root, &["checkout", "main"]));
    std::fs::write(root.join("conflict.txt"), "main-side\n").unwrap();
    assert!(git(root, &["add", "conflict.txt"]));
    assert!(git(root, &["commit", "-m", "main-side"]));
    assert!(!git(root, &["merge", "branch-a"]));

    // Apply various edits: staged, unstaged, deleted, untracked, and special characters.
    for (name, _) in tracked_files {
        if matches!(
            *name,
            "deleted_wt.txt" | "deleted_staged.txt" | "conflict.txt" | "untouched.txt"
        ) {
            continue;
        }
        std::fs::write(root.join(name), "staged\n").unwrap();
        assert!(git(root, &["--literal-pathspecs", "add", "--", name]));
        std::fs::write(root.join(name), "worktree\n").unwrap();
    }
    std::fs::remove_file(root.join("deleted_wt.txt")).unwrap();
    assert!(git(root, &["rm", "deleted_staged.txt"]));
    std::fs::write(root.join("untracked [new].txt"), "untracked\n").unwrap();

    let snapshot = diff_files(root).unwrap();
    let expected_index = full_scan_index_map(root);

    let (versions, calls) = record_git_calls(|| file_diff_versions(root, &snapshot).unwrap());
    assert_eq!(
        calls.len(),
        1,
        "expected 1 batched ls-files call: {calls:?}"
    );
    assert_eq!(
        calls[0]
            .get(..5)
            .map(|s| s.iter().map(String::as_str).collect::<Vec<_>>()),
        Some(vec![
            "--literal-pathspecs",
            "ls-files",
            "--stage",
            "-z",
            "--"
        ])
    );
    assert!(
        !calls[0][5..].iter().any(|arg| arg == "."),
        "calls: {calls:?}"
    );

    // Verify conflict.txt has all 3 stages matching the full scan byte-for-byte.
    let conflict_expected = expected_index
        .get("conflict.txt")
        .expect("conflict.txt should have stage entries");
    assert_eq!(conflict_expected.lines().count(), 3);
    let conflict_version = versions
        .get("unstaged:conflict.txt")
        .or_else(|| versions.get("staged:conflict.txt"))
        .expect("conflict.txt version missing");
    assert_eq!(conflict_version.index(), conflict_expected);

    for file in &snapshot.files {
        let expected = expected_index
            .get(&file.relative)
            .map(String::as_str)
            .unwrap_or("");
        if file.staged {
            let key = format!("staged:{}", file.relative);
            assert_eq!(versions[&key].index(), expected, "mismatch for {key}");
        }
        if file.unstaged {
            let key = format!("unstaged:{}", file.relative);
            assert_eq!(versions[&key].index(), expected, "mismatch for {key}");
        }
    }

    // Deduplication: duplicating an entry in snapshot.files must not duplicate stage lines.
    let mut dup_snapshot = snapshot.clone();
    if let Some(first) = dup_snapshot.files.first().cloned() {
        dup_snapshot.files.push(first);
    }
    let dup_versions = file_diff_versions(root, &dup_snapshot).unwrap();
    assert_eq!(dup_versions, versions);
}

#[test]
fn file_diff_versions_batches_large_change_sets_by_count_and_bytes() {
    // 1. Path-count batching (> LS_FILES_BATCH_MAX_PATHS).
    let dir = tmp();
    let root = dir.path();
    let count = review::LS_FILES_BATCH_MAX_PATHS + 20;
    assert!(init_git(root, "main"));
    for i in 0..count {
        std::fs::write(root.join(format!("f_{i:04}.txt")), "base\n").unwrap();
    }
    assert!(git(root, &["add", "."]));
    assert!(git(root, &["commit", "-m", "init"]));
    for i in 0..count {
        std::fs::write(root.join(format!("f_{i:04}.txt")), "edited\n").unwrap();
    }

    let snapshot = diff_files(root).unwrap();
    assert_eq!(snapshot.files.len(), count);
    let expected_index = full_scan_index_map(root);

    let (versions, calls) = record_git_calls(|| file_diff_versions(root, &snapshot).unwrap());
    assert_eq!(
        calls.len(),
        2,
        "expected 2 batches for {count} files: {calls:?}"
    );
    for call in &calls {
        assert_eq!(
            call.get(..5)
                .map(|s| s.iter().map(String::as_str).collect::<Vec<_>>()),
            Some(vec![
                "--literal-pathspecs",
                "ls-files",
                "--stage",
                "-z",
                "--"
            ])
        );
    }
    assert_eq!(versions.len(), count);
    for file in &snapshot.files {
        let key = format!("unstaged:{}", file.relative);
        assert_eq!(versions[&key].index(), expected_index[&file.relative]);
    }

    // 2. Byte-budget batching (path count < LS_FILES_BATCH_MAX_PATHS, total bytes > LS_FILES_BATCH_MAX_BYTES).
    let dir2 = tmp();
    let root2 = dir2.path();
    assert!(init_git(root2, "main"));
    let deep = "nested_dir_segment_aaaa/nested_dir_segment_bbbb";
    std::fs::create_dir_all(root2.join(deep)).unwrap();
    let long_count = 220;
    for i in 0..long_count {
        let rel = format!("{deep}/file_padding_cccc_{i:03}.txt");
        std::fs::write(root2.join(&rel), "base\n").unwrap();
    }
    assert!(git(root2, &["add", "."]));
    assert!(git(root2, &["commit", "-m", "init"]));
    for i in 0..long_count {
        let rel = format!("{deep}/file_padding_cccc_{i:03}.txt");
        std::fs::write(root2.join(&rel), "edited\n").unwrap();
    }

    let snapshot2 = diff_files(root2).unwrap();
    assert_eq!(snapshot2.files.len(), long_count);
    let expected_index2 = full_scan_index_map(root2);

    let (versions2, calls2) = record_git_calls(|| file_diff_versions(root2, &snapshot2).unwrap());
    assert!(
        calls2.len() >= 2,
        "expected >= 2 batches due to byte budget for {long_count} long paths, got {}",
        calls2.len()
    );
    assert_eq!(versions2.len(), long_count);
    for file in &snapshot2.files {
        let key = format!("unstaged:{}", file.relative);
        assert_eq!(versions2[&key].index(), expected_index2[&file.relative]);
    }
}

#[test]
fn file_diffs_batch_matches_file_diff_across_all_change_types_and_special_paths() {
    let dir = tmp();
    let root = dir.path();
    assert!(init_git_commit(
        root,
        &[
            ("staged_mod.txt", "v0\n"),
            ("mixed.txt", "base\n"),
            ("unstaged_mod.txt", "old\n"),
            ("deleted_wt.txt", "gone\n"),
            ("deleted_staged.txt", "gone_staged\n"),
            ("empty_del.txt", ""),
            ("my file.txt", "space v0\n"),
            ("file missing", "literal missing v0\n"),
            ("a[1].txt", "bracket v0\n"),
            ("한글.md", "이전\n"),
        ],
    ));
    assert!(git(root, &["config", "core.quotePath", "true"]));

    // Staged modified
    std::fs::write(root.join("staged_mod.txt"), "v1\n").unwrap();
    assert!(git(root, &["add", "staged_mod.txt"]));

    // Staged added (including empty file)
    std::fs::write(root.join("staged_add.txt"), "added\n").unwrap();
    std::fs::write(root.join("empty_add.txt"), "").unwrap();
    assert!(git(root, &["add", "staged_add.txt", "empty_add.txt"]));

    // Mixed staged + unstaged
    std::fs::write(root.join("mixed.txt"), "staged\n").unwrap();
    assert!(git(root, &["add", "mixed.txt"]));
    std::fs::write(root.join("mixed.txt"), "worktree\n").unwrap();

    // Unstaged modified
    std::fs::write(root.join("unstaged_mod.txt"), "new\n").unwrap();

    // Deleted (working tree & staged & empty)
    std::fs::remove_file(root.join("deleted_wt.txt")).unwrap();
    assert!(git(root, &["rm", "deleted_staged.txt"]));
    std::fs::remove_file(root.join("empty_del.txt")).unwrap();

    // Untracked, binary, and oversized (> MAX_TEXT_FILE_BYTES)
    std::fs::write(root.join("untracked.txt"), "fresh\n").unwrap();
    std::fs::write(root.join("bin.dat"), b"abc\0def").unwrap();
    let oversized = vec![b'x'; (MAX_TEXT_FILE_BYTES as usize) + 16];
    std::fs::write(root.join("huge.txt"), &oversized).unwrap();

    // Special-character paths
    std::fs::write(root.join("my file.txt"), "space v1\n").unwrap();
    std::fs::write(root.join("file missing"), "literal missing v1\n").unwrap();
    std::fs::write(root.join("a[1].txt"), "bracket v1\n").unwrap();
    std::fs::write(root.join("한글.md"), "이후\n").unwrap();

    #[cfg(unix)]
    {
        std::fs::write(root.join("line\nbreak.txt"), "nl v0\n").unwrap();
        assert!(git(root, &["add", "line\nbreak.txt"]));
        std::fs::write(root.join("line\nbreak.txt"), "nl v1\n").unwrap();
    }

    let requests = [
        FileDiffRequest {
            relative: "staged_mod.txt",
            staged: true,
            untracked: false,
        },
        FileDiffRequest {
            relative: "staged_add.txt",
            staged: true,
            untracked: false,
        },
        FileDiffRequest {
            relative: "empty_add.txt",
            staged: true,
            untracked: false,
        },
        FileDiffRequest {
            relative: "mixed.txt",
            staged: true,
            untracked: false,
        },
        FileDiffRequest {
            relative: "mixed.txt",
            staged: false,
            untracked: false,
        },
        FileDiffRequest {
            relative: "unstaged_mod.txt",
            staged: false,
            untracked: false,
        },
        FileDiffRequest {
            relative: "deleted_wt.txt",
            staged: false,
            untracked: false,
        },
        FileDiffRequest {
            relative: "deleted_staged.txt",
            staged: true,
            untracked: false,
        },
        FileDiffRequest {
            relative: "empty_del.txt",
            staged: false,
            untracked: false,
        },
        FileDiffRequest {
            relative: "untracked.txt",
            staged: false,
            untracked: true,
        },
        FileDiffRequest {
            relative: "bin.dat",
            staged: false,
            untracked: true,
        },
        FileDiffRequest {
            relative: "huge.txt",
            staged: false,
            untracked: true,
        },
        FileDiffRequest {
            relative: "my file.txt",
            staged: false,
            untracked: false,
        },
        FileDiffRequest {
            relative: "file missing",
            staged: false,
            untracked: false,
        },
        FileDiffRequest {
            relative: "a[1].txt",
            staged: false,
            untracked: false,
        },
        FileDiffRequest {
            relative: "한글.md",
            staged: false,
            untracked: false,
        },
        FileDiffRequest {
            relative: "../escape",
            staged: false,
            untracked: false,
        },
        #[cfg(unix)]
        FileDiffRequest {
            relative: "line\nbreak.txt",
            staged: false,
            untracked: false,
        },
    ];

    let batched = file_diffs_batch(root, &requests).unwrap();
    assert_eq!(batched.len(), requests.len());

    for (req, got) in requests.iter().zip(batched) {
        let expected = file_diff(root, req.relative, req.staged);
        assert_eq!(
            got, expected,
            "mismatch for relative={:?} staged={}",
            req.relative, req.staged
        );
    }
}

#[test]
fn file_diffs_batch_supports_subdirectory_prefix_and_unborn_head() {
    // 1. Subdirectory workspace with non-empty --show-prefix
    let dir = tmp();
    let root = dir.path();
    let workspace = root.join("nested/pkg");
    std::fs::create_dir_all(&workspace).unwrap();
    assert!(init_git_commit(
        root,
        &[
            ("nested/pkg/a.txt", "orig a\n"),
            ("nested/pkg/b.txt", "orig b\n"),
            ("nested/pkg/c.txt", "orig c\n"),
        ],
    ));
    std::fs::write(workspace.join("a.txt"), "staged a\n").unwrap();
    assert!(git(root, &["add", "nested/pkg/a.txt"]));
    std::fs::write(workspace.join("b.txt"), "work b\n").unwrap();
    std::fs::remove_file(workspace.join("c.txt")).unwrap();
    std::fs::write(workspace.join("d.txt"), "untracked d\n").unwrap();

    let requests = [
        FileDiffRequest {
            relative: "a.txt",
            staged: true,
            untracked: false,
        },
        FileDiffRequest {
            relative: "b.txt",
            staged: false,
            untracked: false,
        },
        FileDiffRequest {
            relative: "c.txt",
            staged: false,
            untracked: false,
        },
        FileDiffRequest {
            relative: "d.txt",
            staged: false,
            untracked: true,
        },
    ];
    let batched = file_diffs_batch(&workspace, &requests).unwrap();
    for (req, got) in requests.iter().zip(batched) {
        assert_eq!(got, file_diff(&workspace, req.relative, req.staged));
    }

    // 2. Unborn HEAD repository (no commits yet)
    let unborn = tmp();
    assert!(init_git(unborn.path(), "main"));
    std::fs::write(unborn.path().join("first.txt"), "staged\n").unwrap();
    assert!(git(unborn.path(), &["add", "first.txt"]));
    std::fs::write(unborn.path().join("second.txt"), "untracked\n").unwrap();
    let unborn_reqs = [
        FileDiffRequest {
            relative: "first.txt",
            staged: true,
            untracked: false,
        },
        FileDiffRequest {
            relative: "second.txt",
            staged: false,
            untracked: true,
        },
    ];
    let unborn_batched = file_diffs_batch(unborn.path(), &unborn_reqs).unwrap();
    for (req, got) in unborn_reqs.iter().zip(unborn_batched) {
        assert_eq!(got, file_diff(unborn.path(), req.relative, req.staged));
    }
}

#[test]
fn commit_file_diffs_batch_matches_commit_file_diff_including_root_commit() {
    let dir = tmp();
    let root = dir.path();
    assert!(init_git(root, "main"));
    std::fs::write(root.join("a.txt"), "v1\n").unwrap();
    std::fs::write(root.join("gone.txt"), "bye\n").unwrap();
    std::fs::write(root.join("my file.txt"), "space1\n").unwrap();
    std::fs::write(root.join("bin.dat"), b"\x00\x01\x02").unwrap();
    assert!(git(root, &["add", "."]));
    assert!(git(root, &["commit", "-m", "root"]));
    let root_sha = git_stdout(root, &["rev-parse", "HEAD"]).unwrap();

    // Root commit (no parent)
    let root_paths = ["a.txt", "gone.txt", "my file.txt", "bin.dat", "../bad"];
    let root_batched = commit_file_diffs_batch(root, &root_sha, &root_paths).unwrap();
    for (rel, got) in root_paths.iter().zip(root_batched) {
        assert_eq!(got, commit_file_diff(root, &root_sha, rel));
    }

    // Second commit with modified, added, deleted, binary
    std::fs::write(root.join("a.txt"), "v2\n").unwrap();
    std::fs::remove_file(root.join("gone.txt")).unwrap();
    std::fs::write(root.join("added.txt"), "brand new\n").unwrap();
    std::fs::write(root.join("my file.txt"), "space2\n").unwrap();
    assert!(git(root, &["add", "-A"]));
    assert!(git(root, &["commit", "-m", "second"]));
    let head_sha = git_stdout(root, &["rev-parse", "HEAD"]).unwrap();

    let head_paths = [
        "a.txt",
        "gone.txt",
        "added.txt",
        "my file.txt",
        "bin.dat",
        "../bad",
    ];
    let head_batched = commit_file_diffs_batch(root, &head_sha, &head_paths).unwrap();
    for (rel, got) in head_paths.iter().zip(head_batched) {
        assert_eq!(got, commit_file_diff(root, &head_sha, rel));
    }

    assert!(commit_file_diffs_batch(root, "deadbeef", &["a.txt"]).is_err());
}

#[test]
fn batch_diff_subprocess_count_is_constant_regardless_of_file_count() {
    let dir = tmp();
    let root = dir.path();
    assert!(init_git(root, "main"));

    let count = 24usize;
    for i in 0..count {
        std::fs::write(root.join(format!("file_{i:02}.txt")), format!("base {i}\n")).unwrap();
    }
    assert!(git(root, &["add", "."]));
    assert!(git(root, &["commit", "-m", "init"]));

    // 8 staged modified, 8 unstaged modified, 4 deleted, 4 untracked
    for i in 0..8 {
        let name = format!("file_{i:02}.txt");
        std::fs::write(root.join(&name), format!("staged {i}\n")).unwrap();
        assert!(git(root, &["add", &name]));
    }
    for i in 8..16 {
        let name = format!("file_{i:02}.txt");
        std::fs::write(root.join(&name), format!("unstaged {i}\n")).unwrap();
    }
    for i in 16..20 {
        std::fs::remove_file(root.join(format!("file_{i:02}.txt"))).unwrap();
    }
    for i in 0..4 {
        std::fs::write(
            root.join(format!("untracked_{i:02}.txt")),
            format!("new {i}\n"),
        )
        .unwrap();
    }

    let snapshot = diff_files(root).unwrap();
    let requests: Vec<FileDiffRequest<'_>> = snapshot
        .files
        .iter()
        .map(|f| FileDiffRequest {
            relative: f.relative.as_str(),
            staged: f.staged && !f.unstaged,
            untracked: f.status == "untracked",
        })
        .collect();
    assert_eq!(requests.len(), 24);

    let (batched, calls) = record_git_calls(|| file_diffs_batch(root, &requests).unwrap());
    assert_eq!(batched.len(), 24);
    assert!(batched.iter().all(Result::is_ok));
    assert_eq!(
        calls.len(),
        2,
        "expected constant 2 git subprocesses (work-tree check + cat-file --batch) for 24 files, got {}: {calls:?}",
        calls.len()
    );
    assert!(
        calls.iter().any(|c| c == &["cat-file", "--batch"]),
        "expected cat-file --batch call, got: {calls:?}"
    );
    assert!(
        !calls.iter().any(|c| c.iter().any(|a| a == "--show-prefix")),
        "repo root should short-circuit --show-prefix, got: {calls:?}"
    );

    // All-untracked batch skips cat-file completely (only work-tree check).
    let untracked_reqs: Vec<FileDiffRequest<'_>> =
        requests.iter().copied().filter(|r| r.untracked).collect();
    let (untracked_batched, untracked_calls) =
        record_git_calls(|| file_diffs_batch(root, &untracked_reqs).unwrap());
    assert_eq!(untracked_batched.len(), 4);
    assert_eq!(
        untracked_calls.len(),
        1,
        "all-untracked batch should skip cat-file, got: {untracked_calls:?}"
    );

    // Single-file file_diff at repo root also short-circuits --show-prefix (<= 2 calls).
    let (_, single_staged_calls) =
        record_git_calls(|| file_diff(root, "file_00.txt", true).unwrap());
    assert_eq!(
        single_staged_calls.len(),
        2,
        "single staged file_diff at repo root should take 2 calls, got: {single_staged_calls:?}"
    );
    let (_, single_unstaged_calls) =
        record_git_calls(|| file_diff(root, "file_08.txt", false).unwrap());
    assert_eq!(
        single_unstaged_calls.len(),
        2,
        "single unstaged file_diff at repo root should take 2 calls, got: {single_unstaged_calls:?}"
    );

    // Commit batch over 20 files also takes constant O(1) subprocesses (<= 4).
    assert!(git(root, &["add", "-A"]));
    assert!(git(root, &["commit", "-m", "batch commit"]));
    let sha = git_stdout(root, &["rev-parse", "HEAD"]).unwrap();
    let commit_paths: Vec<String> = (0..20).map(|i| format!("file_{i:02}.txt")).collect();
    let commit_refs: Vec<&str> = commit_paths.iter().map(String::as_str).collect();
    let (commit_batched, commit_calls) =
        record_git_calls(|| commit_file_diffs_batch(root, &sha, &commit_refs).unwrap());
    assert_eq!(commit_batched.len(), 20);
    assert!(commit_batched.iter().all(Result::is_ok));
    assert_eq!(
        commit_calls.len(),
        4,
        "expected constant 4 git subprocesses for 20-file commit batch, got {}: {commit_calls:?}",
        commit_calls.len()
    );
    assert!(
        commit_calls.iter().any(|c| c == &["cat-file", "--batch"]),
        "expected cat-file --batch call in commit batch, got: {commit_calls:?}"
    );
}

#[test]
fn file_diffs_batch_falls_back_per_file_above_output_budget() {
    let dir = tmp();
    let root = dir.path();
    assert!(init_git(root, "main"));
    let bytes = vec![0u8; 8 * 1024 * 1024 + 1];
    for name in ["a.bin", "b.bin", "c.bin", "d.bin"] {
        std::fs::write(root.join(name), &bytes).unwrap();
    }
    std::fs::write(root.join("small.txt"), "still visible").unwrap();
    assert!(git(root, &["add", "."]));
    let requests =
        ["a.bin", "b.bin", "c.bin", "d.bin", "small.txt"].map(|relative| FileDiffRequest {
            relative,
            staged: true,
            untracked: false,
        });
    let (diffs, calls) = record_git_calls(|| file_diffs_batch(root, &requests).unwrap());
    assert!(
        calls
            .iter()
            .filter(|args| *args == &["cat-file", "--batch"])
            .count()
            > 1
    );
    assert_eq!(diffs.len(), 5);
    for diff in &diffs[..4] {
        let diff = diff.as_ref().unwrap();
        assert!(diff.binary && diff.too_large);
    }
    assert_eq!(diffs[4].as_ref().unwrap().current, "still visible");
}

#[test]
fn discard_all_exact_names_and_ignored_neighbors() {
    let dir = tmp();
    let repo = dir.path();
    assert!(init_git_commit(
        repo,
        &[
            ("keep", "tracked"),
            (" leading", "old"),
            (".gitignore", "ignored\nfile2\n")
        ]
    ));
    std::fs::write(repo.join(" leading"), "edited").unwrap();
    let names = [
        " keep",
        "file[2]",
        "--help",
        "雪",
        #[cfg(unix)]
        "雪 {from => to}",
        #[cfg(unix)]
        "keep ",
        #[cfg(unix)]
        "old -> keep",
        #[cfg(unix)]
        "x\\y\n\t",
        #[cfg(unix)]
        ":(glob)*",
    ];
    for name in names {
        std::fs::write(repo.join(name), "new").unwrap();
    }
    for name in ["ignored", "file2"] {
        std::fs::write(repo.join(name), "safe").unwrap();
    }
    discard_all(repo).unwrap();
    assert_eq!(std::fs::read(repo.join("keep")).unwrap(), b"tracked");
    assert_eq!(std::fs::read(repo.join(" leading")).unwrap(), b"old");
    for name in names {
        assert!(!repo.join(name).exists(), "{name}");
    }
    for name in ["ignored", "file2"] {
        assert_eq!(std::fs::read(repo.join(name)).unwrap(), b"safe");
    }
}

#[test]
fn discard_all_rechecks_snapshot_before_clean() {
    let dir = tmp();
    let repo = dir.path();
    assert!(init_git_commit(repo, &[("base", "tracked")]));
    let target = repo.join("candidate");
    std::fs::write(&target, "old").unwrap();
    assert!(discard::execute(repo, || {
        std::fs::rename(&target, repo.join("saved")).unwrap();
        std::fs::write(&target, "new").unwrap();
    })
    .is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"new");
    assert!(discard::execute(repo, || {
        std::fs::write(repo.join(".git/info/exclude"), "candidate\n").unwrap();
    })
    .is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"new");
    std::fs::write(repo.join(".git/info/exclude"), "").unwrap();
    assert!(discard::execute(repo, || {
        assert!(git(repo, &["add", "candidate"]));
    })
    .is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"new");
    assert_eq!(git_output(repo, &["show", ":candidate"]).unwrap(), b"new");
    assert!(discard::execute(repo, || {
        std::fs::rename(repo.join("saved"), repo.join("moved")).unwrap();
        std::fs::create_dir(repo.join("saved")).unwrap();
        std::fs::write(repo.join("saved/new"), "safe").unwrap();
    })
    .is_err());
    assert_eq!(std::fs::read(repo.join("saved/new")).unwrap(), b"safe");
}

#[test]
fn discard_all_does_not_expand_to_new_siblings_or_nested_repos() {
    let dir = tmp();
    let repo = dir.path();
    assert!(init_git_commit(repo, &[("base", "tracked")]));
    std::fs::create_dir_all(repo.join("a/b")).unwrap();
    std::fs::write(repo.join("a/b/old"), "old").unwrap();
    assert!(git(repo, &["init", "nested"]));
    std::fs::write(repo.join("nested/new"), "safe").unwrap();
    discard::execute(repo, || {
        std::fs::write(repo.join("a/b/new"), "safe").unwrap()
    })
    .unwrap();
    assert!(!repo.join("a/b/old").exists());
    for name in ["a/b/new", "nested/new"] {
        assert_eq!(std::fs::read(repo.join(name)).unwrap(), b"safe");
    }
}

#[test]
fn discard_all_rejects_symlink_swap() {
    let dir = tmp();
    let repo = dir.path();
    assert!(init_git_commit(repo, &[("keep", "safe")]));
    let file = repo.join("file");
    std::fs::write(&file, "old").unwrap();
    let result = discard::execute(repo, || {
        std::fs::rename(&file, repo.join("saved")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(repo.join("keep"), &file).unwrap();
        #[cfg(windows)]
        if let Err(err) = std::os::windows::fs::symlink_file(repo.join("keep"), &file) {
            assert_eq!(err.raw_os_error(), Some(1314));
            eprintln!("Windows symlink privilege unavailable");
        }
    });
    assert!(result.is_err());
    assert_eq!(std::fs::read(repo.join("keep")).unwrap(), b"safe");
    if file.exists() {
        assert!(file.is_symlink());
        assert!(discard_all(repo).is_err());
    }
}

// APFS rejects the fixture itself. Exercise real non-UTF-8 names on Linux
// and the raw Git byte stream on every platform.
#[cfg(target_os = "linux")]
#[test]
fn discard_all_aborts_on_invalid_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tmp();
    let repo = dir.path();
    assert!(init_git_commit(repo, &[("�", "safe")]));
    let raw = repo.join(std::ffi::OsStr::from_bytes(b"\xff"));
    std::fs::write(&raw, "other").unwrap();
    assert!(discard_all(repo).is_err());
    assert_eq!(std::fs::read(raw).unwrap(), b"other");
    assert_eq!(std::fs::read(repo.join("�")).unwrap(), b"safe");
}

#[test]
fn discard_all_large_batch_budget() {
    let dir = tmp();
    let repo = dir.path();
    assert!(init_git_commit(repo, &[("base", "old")]));
    for i in 0..401 {
        std::fs::write(repo.join(format!("new-{i}")), "new").unwrap();
    }
    std::fs::write(repo.join("base"), "edited").unwrap();
    let start = std::time::Instant::now();
    let (result, calls) = record_git_calls(|| discard_all(repo));
    eprintln!(
        "402 paths in {:?}, {} Git calls",
        start.elapsed(),
        calls.len()
    );
    result.unwrap();
    assert_eq!(calls.len(), 9);
    assert_eq!(git_output(repo, &["status", "--porcelain"]).unwrap(), b"");
}

#[test]
fn discard_all_git_guard_after_last_check() {
    let dir = tmp();
    let repo = dir.path();
    assert!(init_git_commit(repo, &[("base", "tracked")]));
    let sub = repo.join("sub");
    std::fs::create_dir_all(sub.join("a/dir")).unwrap();
    for name in ["a/dir/new", "a/ignored", "a/staged", "a/remove"] {
        std::fs::write(sub.join(name), "contents").unwrap();
    }
    assert!(git(repo, &["add", "sub/a/staged"]));
    std::fs::write(repo.join(".git/info/exclude"), "ignored\n").unwrap();
    discard::apply_batch(
        &sub,
        3,
        &[
            "a/dir".into(),
            "a/ignored".into(),
            "a/staged".into(),
            "a/remove".into(),
        ],
    )
    .unwrap();
    for name in ["a/dir/new", "a/ignored", "a/staged"] {
        assert_eq!(std::fs::read(sub.join(name)).unwrap(), b"contents");
    }
    assert!(!sub.join("a/remove").exists());
}

#[test]
fn discard_all_aborts_on_tracked_file_replaced_by_directory() {
    let dir = tmp();
    let repo = dir.path();
    assert!(init_git_commit(repo, &[("base", "tracked")]));
    std::fs::rename(repo.join("base"), repo.join("moved")).unwrap();
    std::fs::create_dir(repo.join("base")).unwrap();
    std::fs::write(repo.join("base/new"), "safe").unwrap();
    assert!(discard_all(repo).is_err());
    assert_eq!(std::fs::read(repo.join("base/new")).unwrap(), b"safe");
}

#[test]
fn remote_file_diffs_batch_chunks_by_32_isolates_errors_and_continues_on_byte_budget() {
    let cwd = Path::new("remote://linux/home/code");
    let names: Vec<String> = (0..100).map(|i| format!("file_{i:03}.rs")).collect();
    let requests: Vec<FileDiffRequest<'_>> = names
        .iter()
        .enumerate()
        .map(|(i, name)| FileDiffRequest {
            relative: name.as_str(),
            staged: i % 2 == 0,
            untracked: false,
        })
        .collect();

    // 1. 100 files -> ceil(100 / 32) = 4 RPCs, with per-file error isolation.
    let mut rpc_sizes = Vec::new();
    let results = review::remote_file_diffs_batch(cwd, &requests, &mut |command, args| {
        assert_eq!(command, "git_file_diffs_batch");
        let files = args["files"].as_array().unwrap();
        rpc_sizes.push(files.len());
        let items: Vec<serde_json::Value> = files
            .iter()
            .map(|entry| {
                let rel = entry["relative"].as_str().unwrap();
                if rel == "file_005.rs" {
                    json!({"ok": false, "error": "Path is outside the workspace"})
                } else {
                    json!({
                        "ok": true,
                        "diff": {
                            "path": format!("remote://linux/home/code/{rel}"),
                            "relative": rel,
                            "status": "modified",
                            "original": format!("old {rel}\n"),
                            "current": format!("new {rel}\n"),
                            "binary": false,
                            "tooLarge": false,
                        }
                    })
                }
            })
            .collect();
        Ok(json!({"items": items, "nextOffset": null}))
    })
    .unwrap();
    assert_eq!(rpc_sizes, vec![32, 32, 32, 4]);
    assert_eq!(results.len(), 100);
    assert_eq!(
        results[5].as_ref().unwrap_err(),
        "Path is outside the workspace"
    );
    assert_eq!(results[0].as_ref().unwrap().relative, "file_000.rs");
    assert_eq!(results[99].as_ref().unwrap().relative, "file_099.rs");

    // 2. Byte-budget slicing: host returns at most 10 items per call with nextOffset.
    let batch32 = &requests[..32];
    let mut slice_calls = Vec::new();
    let sliced = review::remote_file_diffs_batch(cwd, batch32, &mut |command, args| {
        assert_eq!(command, "git_file_diffs_batch");
        let files = args["files"].as_array().unwrap();
        let take = files.len().min(10);
        slice_calls.push((files.len(), take));
        let items: Vec<serde_json::Value> = files[..take]
            .iter()
            .map(|entry| {
                let rel = entry["relative"].as_str().unwrap();
                json!({
                    "ok": true,
                    "diff": {
                        "path": format!("remote://linux/home/code/{rel}"),
                        "relative": rel,
                        "status": "modified",
                        "original": "",
                        "current": format!("content {rel}"),
                        "binary": false,
                        "tooLarge": false,
                    }
                })
            })
            .collect();
        let next_offset = if take < files.len() { Some(take) } else { None };
        Ok(json!({"items": items, "nextOffset": next_offset}))
    })
    .unwrap();
    assert_eq!(slice_calls, vec![(32, 10), (22, 10), (12, 10), (2, 2)]);
    assert_eq!(sliced.len(), 32);
    for (i, item) in sliced.iter().enumerate() {
        assert_eq!(item.as_ref().unwrap().relative, format!("file_{i:03}.rs"));
    }
}

#[test]
fn remote_batch_diffs_fall_back_on_outdated_host_without_reprobing() {
    let cwd = Path::new("remote://linux/home/code");
    let outdated =
        remote_workspace::run_with("git_file_diffs_batch", json!({"cwd": cwd}), |_, _| {
            Err("Unsupported workspace command".into())
        })
        .unwrap_err();
    assert!(remote_workspace::is_outdated(&outdated));

    let names: Vec<String> = (0..40).map(|i| format!("f_{i:02}.rs")).collect();
    let requests: Vec<FileDiffRequest<'_>> = names
        .iter()
        .map(|name| FileDiffRequest {
            relative: name.as_str(),
            staged: false,
            untracked: false,
        })
        .collect();

    // Working-tree fallback: 1 failed batch probe + 40 single git_file_diff calls.
    let mut commands = Vec::new();
    let diffs = review::remote_file_diffs_batch(cwd, &requests, &mut |command, args| {
        commands.push(command.to_string());
        if command == "git_file_diffs_batch" {
            return Err(outdated.clone());
        }
        assert_eq!(command, "git_file_diff");
        let rel = args["relative"].as_str().unwrap();
        Ok(json!({
            "path": format!("remote://linux/home/code/{rel}"),
            "relative": rel,
            "status": "modified",
            "original": "a",
            "current": "b",
            "binary": false,
            "tooLarge": false,
        }))
    })
    .unwrap();
    assert_eq!(diffs.len(), 40);
    assert_eq!(
        commands
            .iter()
            .filter(|c| c.as_str() == "git_file_diffs_batch")
            .count(),
        1
    );
    assert_eq!(
        commands
            .iter()
            .filter(|c| c.as_str() == "git_file_diff")
            .count(),
        40
    );

    // Commit batch fallback: 1 failed batch probe + 40 single git_commit_file_diff calls.
    let rels: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut commit_commands = Vec::new();
    let commit_diffs =
        review::remote_commit_file_diffs_batch(cwd, "deadbeef", &rels, &mut |command, args| {
            commit_commands.push(command.to_string());
            if command == "git_commit_file_diffs_batch" {
                return Err(outdated.clone());
            }
            assert_eq!(command, "git_commit_file_diff");
            let rel = args["relative"].as_str().unwrap();
            Ok(json!({
                "path": format!("remote://linux/home/code/{rel}"),
                "relative": rel,
                "status": "added",
                "original": "",
                "current": "c",
                "binary": false,
                "tooLarge": false,
            }))
        })
        .unwrap();
    assert_eq!(commit_diffs.len(), 40);
    assert_eq!(
        commit_commands
            .iter()
            .filter(|c| c.as_str() == "git_commit_file_diffs_batch")
            .count(),
        1
    );
    assert_eq!(
        commit_commands
            .iter()
            .filter(|c| c.as_str() == "git_commit_file_diff")
            .count(),
        40
    );
}

#[test]
fn remote_commit_file_diffs_batch_chunks_continues_and_rejects_malformed_responses() {
    let cwd = Path::new("remote://linux/home/code");
    let names: Vec<String> = (0..35).map(|i| format!("c_{i:02}.rs")).collect();
    let rels: Vec<&str> = names.iter().map(String::as_str).collect();

    let mut batch_sizes = Vec::new();
    let diffs =
        review::remote_commit_file_diffs_batch(cwd, "abc1234", &rels, &mut |command, args| {
            assert_eq!(command, "git_commit_file_diffs_batch");
            assert_eq!(args["sha"], "abc1234");
            let files = args["relatives"].as_array().unwrap();
            batch_sizes.push(files.len());
            let items: Vec<serde_json::Value> = files
                .iter()
                .map(|r| {
                    let rel = r.as_str().unwrap();
                    json!({
                        "ok": true,
                        "diff": {
                            "path": format!("remote://linux/home/code/{rel}"),
                            "relative": rel,
                            "status": "modified",
                            "original": "old",
                            "current": "new",
                            "binary": false,
                            "tooLarge": false,
                        }
                    })
                })
                .collect();
            Ok(json!({"items": items, "nextOffset": null}))
        })
        .unwrap();
    assert_eq!(batch_sizes, vec![32, 3]);
    assert_eq!(diffs.len(), 35);

    // Malformed: empty items
    let err = review::remote_commit_file_diffs_batch(cwd, "abc1234", &["a.rs"], &mut |_, _| {
        Ok(json!({"items": [], "nextOffset": null}))
    })
    .unwrap_err();
    assert!(err.contains("unexpected batch size"), "{err}");

    // Malformed: truncated without nextOffset
    let err =
        review::remote_commit_file_diffs_batch(cwd, "abc1234", &["a.rs", "b.rs"], &mut |_, _| {
            Ok(json!({
                "items": [{"ok": false, "error": "err"}],
                "nextOffset": null
            }))
        })
        .unwrap_err();
    assert!(err.contains("truncated batch"), "{err}");
}
