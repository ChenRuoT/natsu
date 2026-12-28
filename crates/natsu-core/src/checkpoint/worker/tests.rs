//! Ports of src-tauri/src/checkpoint/worker.rs's tests, plus scopes and the
//! seeded worktree a Swarm writer starts from.
use super::*;
use std::fs;

const ID: [&str; 4] = [
    "-c",
    "user.name=Test",
    "-c",
    "user.email=test@example.invalid",
];

fn git(dir: &Path, args: &[&str]) {
    run_git(dir, &[&ID[..], args].concat()).unwrap();
}

fn commit(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(
        dir,
        &["-c", "commit.gpgsign=false", "commit", "-m", message],
    );
}

fn init(dir: &Path, files: &[(&str, &str)]) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    for (name, text) in files {
        fs::write(dir.join(name), text).unwrap();
    }
    commit(dir, "init");
}

fn read(path: PathBuf) -> String {
    fs::read_to_string(path).unwrap()
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

struct Fixture {
    _temp: tempfile::TempDir,
    store: Store,
    worker: PathBuf,
    lead: PathBuf,
}

impl Fixture {
    /// A lead checkout and a worker checkout at the same commit, both holding
    /// the lead's uncommitted `seeded.txt`.
    fn pair() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let worker = temp.path().join("worker");
        let lead = temp.path().join("lead");
        init(&worker, &[("a.txt", "head\n"), ("b.txt", "head\n")]);
        git(
            temp.path(),
            &[
                "clone",
                "-c",
                "core.autocrlf=false",
                &text(&worker),
                &text(&lead),
            ],
        );
        for dir in [&worker, &lead] {
            fs::write(dir.join("seeded.txt"), "lead draft\n").unwrap();
        }
        Self {
            store: Store::new(temp.path().join("checkpoints")),
            _temp: temp,
            worker,
            lead,
        }
    }
    fn from(&self) -> String {
        text(&self.worker)
    }
    fn to(&self) -> String {
        text(&self.lead)
    }
}

#[test]
fn a_worker_checkout_integrates_whatever_made_the_change() {
    let f = Fixture::pair();
    let (from, to) = (f.from(), f.to());
    f.store.worker_baseline("w", &from).unwrap();
    assert!(f.store.worker_sync("w", &from).unwrap().is_empty());
    assert!(f.store.worker_cleanup_safe("w", &from).unwrap());

    // No tool reported any of these.
    fs::write(f.worker.join("a.txt"), "worker\n").unwrap();
    fs::remove_file(f.worker.join("b.txt")).unwrap();
    fs::create_dir(f.worker.join("dir")).unwrap();
    fs::write(f.worker.join("dir/new.txt"), "new\n").unwrap();
    fs::write(f.worker.join("seeded.txt"), "worker draft\n").unwrap();

    let changed = f.store.worker_sync("w", &from).unwrap();
    assert_eq!(changed, ["a.txt", "b.txt", "dir/new.txt", "seeded.txt"]);
    assert!(!f.store.worker_cleanup_safe("w", &from).unwrap());

    let applied = f.store.worker_apply("w", &from, &to).unwrap();
    assert_eq!(applied.files, changed);
    assert_eq!(applied.already_applied, 0);
    assert_eq!(read(f.lead.join("a.txt")), "worker\n");
    assert!(!f.lead.join("b.txt").exists());
    assert_eq!(read(f.lead.join("dir/new.txt")), "new\n");
    assert_eq!(read(f.lead.join("seeded.txt")), "worker draft\n");

    // A retry is a no-op, and the baseline survives a restart of the store.
    let reopened = Store::new(f.store.root.clone());
    let again = reopened.worker_apply("w", &from, &to).unwrap();
    assert_eq!(again.already_applied, 4);
    assert!(again.merged.is_empty());
}

#[test]
fn a_later_sync_follows_the_checkout_and_a_reverted_file_is_no_change() {
    let f = Fixture::pair();
    let (from, to) = (f.from(), f.to());
    f.store.worker_baseline("w", &from).unwrap();
    fs::write(f.worker.join("a.txt"), "first\n").unwrap();
    fs::write(f.worker.join("b.txt"), "stray\n").unwrap();
    assert_eq!(f.store.worker_sync("w", &from).unwrap().len(), 2);

    fs::write(f.worker.join("a.txt"), "second\n").unwrap();
    fs::write(f.worker.join("b.txt"), "head\n").unwrap();
    assert_eq!(f.store.worker_sync("w", &from).unwrap(), ["a.txt"]);

    assert_eq!(
        f.store.worker_apply("w", &from, &to).unwrap().files,
        ["a.txt"]
    );
    assert_eq!(read(f.lead.join("a.txt")), "second\n");
    assert_eq!(read(f.lead.join("b.txt")), "head\n");
}

#[test]
fn integration_refuses_a_file_the_lead_changed_or_an_unsynced_edit() {
    let f = Fixture::pair();
    let (from, to) = (f.from(), f.to());
    assert!(f
        .store
        .worker_sync("w", &from)
        .unwrap_err()
        .contains("no recoverable change checkpoint"));
    f.store.worker_baseline("w", &from).unwrap();
    fs::write(f.worker.join("a.txt"), "worker\n").unwrap();
    f.store.worker_sync("w", &from).unwrap();

    fs::write(f.worker.join("a.txt"), "after the sync\n").unwrap();
    assert!(f
        .store
        .worker_apply("w", &from, &to)
        .unwrap_err()
        .contains("changed after the worker checkpoint"));
    fs::write(f.worker.join("new.txt"), "unsynced\n").unwrap();
    assert!(f
        .store
        .worker_apply("w", &from, &to)
        .unwrap_err()
        .contains("not captured"));
    fs::remove_file(f.worker.join("new.txt")).unwrap();

    f.store.worker_sync("w", &from).unwrap();
    fs::write(f.lead.join("a.txt"), "lead\n").unwrap();
    assert!(f
        .store
        .worker_apply("w", &from, &to)
        .unwrap_err()
        .contains("lead checkout changed"));
    assert_eq!(read(f.lead.join("a.txt")), "lead\n");
    assert!(f
        .store
        .worker_apply("w", &from, &from)
        .unwrap_err()
        .contains("into itself"));
}

#[test]
fn a_clean_lead_file_with_other_line_endings_still_takes_the_change() {
    let f = Fixture::pair();
    let (from, to) = (f.from(), f.to());
    // Git reports the lead's file clean although its bytes differ from a
    // checkout, as under core.autocrlf.
    git(&f.lead, &["config", "core.autocrlf", "true"]);
    fs::write(f.lead.join("a.txt"), "head\r\n").unwrap();
    assert!(unchanged_since_head(&f.lead, "", "a.txt"));
    f.store.worker_baseline("w", &from).unwrap();
    fs::write(f.worker.join("a.txt"), "worker\n").unwrap();
    f.store.worker_sync("w", &from).unwrap();
    assert_eq!(
        f.store.worker_apply("w", &from, &to).unwrap().files,
        ["a.txt"]
    );
    assert_eq!(read(f.lead.join("a.txt")), "worker\n");
}

#[test]
fn refuses_conflicting_lines_atomically_and_a_moved_worker_head() {
    let f = Fixture::pair();
    let (from, to) = (f.from(), f.to());
    f.store.worker_baseline("w", &from).unwrap();
    fs::write(f.worker.join("a.txt"), "worker line\n").unwrap();
    fs::write(f.worker.join("b.txt"), "worker clean\n").unwrap();
    f.store.worker_sync("w", &from).unwrap();

    // The lead edits the same line of a.txt: b.txt must stay untouched too.
    fs::write(f.lead.join("a.txt"), "lead conflicting line\n").unwrap();
    let error = f.store.worker_apply("w", &from, &to).unwrap_err();
    assert!(error.contains("conflicting lines"), "{error}");
    assert_eq!(read(f.lead.join("b.txt")), "head\n");
    assert_eq!(read(f.lead.join("a.txt")), "lead conflicting line\n");

    // A worker that commits moves its HEAD: sync, apply and cleanup refuse.
    commit(&f.worker, "worker disobeyed");
    for error in [
        f.store.worker_sync("w", &from).unwrap_err(),
        f.store.worker_apply("w", &from, &to).unwrap_err(),
    ] {
        assert!(error.contains("worker branch moved"), "{error}");
    }
    assert!(!f.store.worker_cleanup_safe("w", &from).unwrap());
}

/// The path a Swarm writer takes: a seeded worktree of the lead's checkout,
/// a baseline, changes nobody reported, a scope check, then a merge after the
/// lead committed and edited other lines of the same file.
#[test]
fn a_seeded_writer_worktree_merges_back_three_ways() {
    let temp = tempfile::tempdir().unwrap();
    let lead = temp.path().join("lead");
    let lines = "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\n";
    init(&lead, &[("shared.txt", lines), ("b.txt", "head\n")]);
    // The lead's own uncommitted work travels into the writer's checkout.
    fs::write(lead.join("b.txt"), "lead draft\n").unwrap();
    fs::write(lead.join("notes.txt"), "lead notes\n").unwrap();
    let tree = crate::git::create_seeded_worktree(&lead, "natsu/swarm-writer-abc123").unwrap();
    let checkout = PathBuf::from(&tree.path);
    assert_eq!(read(checkout.join("b.txt")), "lead draft\n");
    assert_eq!(read(checkout.join("notes.txt")), "lead notes\n");
    // Creating it again recovers the same worktree.
    let again = crate::git::create_seeded_worktree(&lead, "natsu/swarm-writer-abc123").unwrap();
    assert_eq!(
        crate::files::path_key(&again.path),
        crate::files::path_key(&tree.path)
    );

    let store = Store::new(temp.path().join("checkpoints"));
    store.worker_baseline("w", &tree.path).unwrap();
    assert!(store.worker_sync("w", &tree.path).unwrap().is_empty());
    assert!(store.worker_cleanup_safe("w", &tree.path).unwrap());

    fs::write(
        checkout.join("shared.txt"),
        lines.replace("line 7", "line 7 writer"),
    )
    .unwrap();
    fs::create_dir(checkout.join("src")).unwrap();
    fs::write(checkout.join("src/added.txt"), "from writer\n").unwrap();
    let changed = store.worker_sync("w", &tree.path).unwrap();
    assert_eq!(changed, ["shared.txt", "src/added.txt"]);
    assert_eq!(
        outside_scopes(&changed, &["src".into()]),
        ["shared.txt".to_string()]
    );
    assert!(outside_scopes(&changed, &["src/".into(), "shared.txt".into()]).is_empty());

    // Meanwhile the lead commits and edits the top of shared.txt.
    fs::write(lead.join("lead-only.txt"), "committed on lead\n").unwrap();
    git(&lead, &["add", "lead-only.txt"]);
    git(
        &lead,
        &["-c", "commit.gpgsign=false", "commit", "-m", "lead moves"],
    );
    fs::write(
        lead.join("shared.txt"),
        lines.replace("line 1", "line 1 lead"),
    )
    .unwrap();

    let to = text(&lead);
    let applied = store.worker_apply("w", &tree.path, &to).unwrap();
    assert_eq!(applied.files, ["shared.txt", "src/added.txt"]);
    assert_eq!(applied.merged, ["shared.txt"]);
    assert_eq!(
        read(lead.join("shared.txt")),
        lines
            .replace("line 1", "line 1 lead")
            .replace("line 7", "line 7 writer")
    );
    assert_eq!(read(lead.join("src/added.txt")), "from writer\n");
    assert_eq!(read(lead.join("b.txt")), "lead draft\n");
    let retried = store.worker_apply("w", &tree.path, &to).unwrap();
    assert_eq!(retried.already_applied, 2);
    assert!(retried.merged.is_empty());

    // Forgetting the worker leaves nothing behind.
    store.worker_forget("w").unwrap();
    assert!(!store.worker_cleanup_safe("w", &tree.path).unwrap());
}

#[test]
fn a_checkout_below_the_repository_root_reads_head_from_its_own_folder() {
    let temp = tempfile::tempdir().unwrap();
    let worker = temp.path().join("worker");
    let lead = temp.path().join("lead");
    fs::create_dir_all(worker.join("app")).unwrap();
    fs::write(worker.join("app/a.txt"), "head\n").unwrap();
    init(&worker, &[("root.txt", "root\n")]);
    git(
        temp.path(),
        &[
            "clone",
            "-c",
            "core.autocrlf=false",
            &text(&worker),
            &text(&lead),
        ],
    );
    let store = Store::new(temp.path().join("checkpoints"));
    let (from, to) = (text(&worker.join("app")), text(&lead.join("app")));
    store.worker_baseline("w", &from).unwrap();
    fs::write(worker.join("app/a.txt"), "worker\n").unwrap();
    fs::write(worker.join("root.txt"), "outside the checkout\n").unwrap();
    assert_eq!(store.worker_sync("w", &from).unwrap(), ["a.txt"]);
    assert_eq!(
        store.worker_apply("w", &from, &to).unwrap().files,
        ["a.txt"]
    );
    assert_eq!(read(lead.join("app/a.txt")), "worker\n");
    assert_eq!(read(lead.join("root.txt")), "root\n");
}

#[test]
fn scopes_own_their_descendants_and_dot_owns_everything() {
    let changed: Vec<String> = ["src/a.rs", "src-tauri/b.rs", "README.md", "docs\\x.md"]
        .map(String::from)
        .to_vec();
    assert_eq!(
        outside_scopes(&changed, &["src".into(), "./docs/".into()]),
        ["src-tauri/b.rs", "README.md"]
    );
    assert!(outside_scopes(&changed, &[".".into()]).is_empty());
    assert_eq!(outside_scopes(&changed, &[]), changed);
    if cfg!(windows) {
        assert_eq!(outside_scopes(&changed, &["SRC".into()]).len(), 3);
    }
}

#[test]
fn ids_are_validated_and_a_baseline_is_kept_for_its_checkout() {
    let f = Fixture::pair();
    let from = f.from();
    assert!(f.store.worker_baseline("../x", &from).is_err());
    f.store.worker_baseline("w", &from).unwrap();
    fs::write(f.worker.join("a.txt"), "worker\n").unwrap();
    // A second baseline for the same checkout keeps the first.
    f.store.worker_baseline("w", &from).unwrap();
    assert_eq!(f.store.worker_sync("w", &from).unwrap(), ["a.txt"]);
    // The turn recordings' forget removes the worker baseline too.
    f.store.forget("w").unwrap();
    assert!(f.store.worker_sync("w", &from).is_err());
}

/// A file in the lead checkout where the worker needs a folder must refuse
/// the merge before anything is written, on Windows too, where the blocked
/// path reads as missing rather than as an error.
#[test]
fn a_lead_file_blocking_a_new_folder_refuses_before_writing_anything() {
    let f = Fixture::pair();
    let (from, to) = (f.from(), f.to());
    f.store.worker_baseline("w", &from).unwrap();
    fs::write(f.worker.join("a.txt"), "worker\n").unwrap();
    fs::create_dir(f.worker.join("foo")).unwrap();
    fs::write(f.worker.join("foo/bar.txt"), "new\n").unwrap();
    assert_eq!(
        f.store.worker_sync("w", &from).unwrap(),
        ["a.txt", "foo/bar.txt"]
    );
    fs::write(f.lead.join("foo"), "a lead file\n").unwrap();
    assert!(f.store.worker_apply("w", &from, &to).is_err());
    assert_eq!(read(f.lead.join("a.txt")), "head\n");
    assert_eq!(read(f.lead.join("foo")), "a lead file\n");

    // Once the lead's file is out of the way, the same merge lands whole.
    fs::remove_file(f.lead.join("foo")).unwrap();
    f.store.worker_apply("w", &from, &to).unwrap();
    assert_eq!(read(f.lead.join("a.txt")), "worker\n");
    assert_eq!(read(f.lead.join("foo/bar.txt")), "new\n");
}

#[test]
fn blank_slash_or_escaping_scopes_own_nothing() {
    let changed: Vec<String> = ["src/a.rs", "README.md"].map(String::from).to_vec();
    for scope in ["", "   ", "/", "\\", "//", "/src", "src/../..", "../src"] {
        assert_eq!(
            outside_scopes(&changed, &[scope.into()]),
            changed,
            "{scope:?} must not grant the whole checkout"
        );
    }
    // Only `.` parts stand for the whole checkout.
    for scope in [".", "./", ".\\", "./."] {
        assert!(
            outside_scopes(&changed, &[scope.into()]).is_empty(),
            "{scope:?}"
        );
    }
    // Inner empty and `.` parts are normalized away.
    assert_eq!(
        outside_scopes(&changed, &["./src//./".into()]),
        ["README.md"]
    );
    // A blank entry beside a real scope changes nothing.
    assert_eq!(
        outside_scopes(&changed, &["".into(), "src".into()]),
        ["README.md"]
    );
    if cfg!(windows) {
        assert_eq!(outside_scopes(&changed, &["C:src".into()]), changed);
    }
}

#[test]
fn checkpoint_paths_cannot_be_drive_relative_or_reach_git() {
    assert!(repo_relative(".git/config").is_err());
    assert!(repo_relative("a/.GIT/x").is_err());
    assert!(repo_relative("a/./b").is_err());
    assert_eq!(repo_relative(r"a\b.txt").unwrap(), "a/b.txt");
    if cfg!(windows) {
        assert!(repo_relative("C:foo.txt").is_err());
        assert!(repo_relative("C:/foo.txt").is_err());
    }
}

/// A checkout spelled `\\?\C:\...` (as canonicalize returns it) is the
/// same checkout as its plain spelling, for the manifest and the
/// self-merge guard.
#[test]
fn a_verbatim_spelling_is_the_same_checkout() {
    let f = Fixture::pair();
    let from = f.from();
    let canonical = text(&fs::canonicalize(&f.worker).unwrap());
    f.store.worker_baseline("w", &from).unwrap();
    fs::write(f.worker.join("a.txt"), "worker\n").unwrap();
    assert_eq!(f.store.worker_sync("w", &canonical).unwrap(), ["a.txt"]);
    assert!(f
        .store
        .worker_apply("w", &from, &canonical)
        .unwrap_err()
        .contains("into itself"));
    assert!(same_cwd(&from, &format!("{from}/")));
}

/// Seeding from a folder below the repository root copies the whole
/// checkout's changes to the same places in the worktree.
#[test]
fn a_seeded_worktree_from_a_subfolder_keeps_repository_paths() {
    let temp = tempfile::tempdir().unwrap();
    let lead = temp.path().join("lead");
    fs::create_dir_all(lead.join("app")).unwrap();
    fs::write(lead.join("app/a.txt"), "head\n").unwrap();
    init(&lead, &[("root.txt", "root\n")]);
    fs::write(lead.join("app/a.txt"), "lead draft\n").unwrap();
    fs::write(lead.join("root.txt"), "root draft\n").unwrap();
    let app = lead.join("app");
    let tree = crate::git::create_seeded_worktree(&app, "natsu/swarm-sub-abc123").unwrap();
    let checkout = PathBuf::from(&tree.path);
    assert_eq!(read(checkout.join("app/a.txt")), "lead draft\n");
    assert_eq!(read(checkout.join("root.txt")), "root draft\n");
    assert!(!checkout.join("a.txt").exists());
    // Recovering it compares the same paths.
    let again = crate::git::create_seeded_worktree(&app, "natsu/swarm-sub-abc123").unwrap();
    assert_eq!(
        crate::files::path_key(&again.path),
        crate::files::path_key(&tree.path)
    );
}

#[test]
fn batched_worker_sync_and_apply_preserve_edge_cases() {
    let temp = tempfile::tempdir().unwrap();
    let worker = temp.path().join("worker");
    let lead = temp.path().join("lead");
    fs::create_dir_all(worker.join("dir with space")).unwrap();
    git(&worker, &["init"]);
    git(&worker, &["config", "core.autocrlf", "false"]);
    fs::write(worker.join(".gitattributes"), "*.crlf text eol=crlf\n").unwrap();
    fs::write(worker.join("dir with space/a b.txt"), "space-head\n").unwrap();
    fs::write(worker.join("日本語.txt"), "uni-head\n").unwrap();
    fs::write(worker.join("line.crlf"), "line1\nline2\n").unwrap();
    fs::write(
        worker.join("huge.bin"),
        vec![b'x'; (MAX_TEXT_FILE_BYTES as usize) + 16],
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(worker.join("run.sh"), "#!/bin/sh\necho head\n").unwrap();
        fs::set_permissions(worker.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("日本語.txt", worker.join("link.txt")).unwrap();
    }
    commit(&worker, "init");
    git(
        temp.path(),
        &[
            "clone",
            "-c",
            "core.autocrlf=false",
            &text(&worker),
            &text(&lead),
        ],
    );

    let store = Store::new(temp.path().join("checkpoints"));
    let (from, to) = (text(&worker), text(&lead));
    store.worker_baseline("w", &from).unwrap();

    // Advance lead HEAD on an unrelated file so `worker_head != lead_head` exercises
    // batched `ls-tree` on both roots during `worker_apply`.
    fs::write(lead.join("unrelated.txt"), "lead commit\n").unwrap();
    commit(&lead, "lead advance");

    fs::write(worker.join("dir with space/a b.txt"), "space-worker\n").unwrap();
    fs::write(worker.join("日本語.txt"), "uni-worker\n").unwrap();
    fs::write(worker.join("line.crlf"), "line1\r\nline2\r\nline3\r\n").unwrap();
    fs::write(worker.join("created.txt"), "new-file\n").unwrap();
    #[cfg(unix)]
    fs::write(worker.join("run.sh"), "#!/bin/sh\necho worker\n").unwrap();

    let changed = store.worker_sync("w", &from).unwrap();
    assert!(changed.contains(&"dir with space/a b.txt".to_string()));
    assert!(changed.contains(&"日本語.txt".to_string()));
    assert!(changed.contains(&"line.crlf".to_string()));
    assert!(changed.contains(&"created.txt".to_string()));

    // Verify CRLF filter expanded the stored HEAD snapshot (14 bytes, not 12).
    let stored_crlf = fs::read(store.worker_dir("w").join("files/line.crlf")).unwrap();
    assert_eq!(stored_crlf, b"line1\r\nline2\r\n");

    let applied = store.worker_apply("w", &from, &to).unwrap();
    assert_eq!(applied.files, changed);
    assert_eq!(read(lead.join("dir with space/a b.txt")), "space-worker\n");
    assert_eq!(read(lead.join("日本語.txt")), "uni-worker\n");
    assert_eq!(
        fs::read(lead.join("line.crlf")).unwrap(),
        b"line1\r\nline2\r\nline3\r\n"
    );
    assert_eq!(read(lead.join("created.txt")), "new-file\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(read(lead.join("run.sh")), "#!/bin/sh\necho worker\n");
        let mode = fs::metadata(lead.join("run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(mode & 0o111, 0);
    }

    // Oversized file in HEAD must be marked Skipped and refused on apply.
    fs::write(worker.join("huge.bin"), "shrunk\n").unwrap();
    store.worker_sync("w", &from).unwrap();
    assert!(store
        .worker_apply("w", &from, &to)
        .unwrap_err()
        .contains("cannot be checkpointed"));
}

#[test]
fn batched_worker_workflows_use_constant_git_subprocesses() {
    let measure = |count: usize| {
        let temp = tempfile::tempdir().unwrap();
        let worker = temp.path().join("worker");
        let lead = temp.path().join("lead");
        fs::create_dir_all(worker.join("src")).unwrap();
        git(&worker, &["init"]);
        git(&worker, &["config", "core.autocrlf", "false"]);
        for i in 0..count {
            fs::write(
                worker.join(format!("src/f_{i:03}.txt")),
                format!("head-{i}\n"),
            )
            .unwrap();
        }
        commit(&worker, "init");
        git(
            temp.path(),
            &[
                "clone",
                "-c",
                "core.autocrlf=false",
                &text(&worker),
                &text(&lead),
            ],
        );
        // Make lead files differ byte-for-byte via CRLF while staying Git-clean,
        // and advance lead HEAD on an unrelated file so `worker_apply` runs
        // `ls-tree` on both roots + `diff --name-only` on lead.
        git(&lead, &["config", "core.autocrlf", "true"]);
        fs::write(lead.join("unrelated.txt"), "lead\n").unwrap();
        commit(&lead, "lead advance");
        for i in 0..count {
            fs::write(
                lead.join(format!("src/f_{i:03}.txt")),
                format!("head-{i}\r\n"),
            )
            .unwrap();
        }

        let store = Store::new(temp.path().join("checkpoints"));
        let (from, to) = (text(&worker), text(&lead));
        store.worker_baseline("w", &from).unwrap();

        for i in 0..count {
            fs::write(
                worker.join(format!("src/f_{i:03}.txt")),
                format!("worker-{i}\n"),
            )
            .unwrap();
        }

        let (changed, sync_spawns) =
            super::super::count_git_spawns(|| store.worker_sync("w", &from).unwrap());
        assert_eq!(changed.len(), count);

        let (applied, apply_spawns) =
            super::super::count_git_spawns(|| store.worker_apply("w", &from, &to).unwrap());
        assert_eq!(applied.files.len(), count);
        assert_eq!(applied.already_applied, 0);
        assert_eq!(read(lead.join("src/f_000.txt")), "worker-0\n");

        (sync_spawns, apply_spawns)
    };

    let (sync_10, apply_10) = measure(10);
    let (sync_500, apply_500) = measure(MAX_WORKER_FILES);

    // 500 short paths fit in a single 16 KB chunk, so subprocess counts stay identical and O(1).
    assert_eq!(sync_10, sync_500);
    assert_eq!(apply_10, apply_500);
    // worker_sync: head + prefix + 1 ls-tree -l + 1 cat-file --batch = 4
    assert!(sync_500 <= 6, "sync spawns={sync_500}");
    // worker_apply: worker head + lead head + 1 lead ls-tree + 1 lead diff + 1 worker ls-tree = 5
    assert!(apply_500 <= 7, "apply spawns={apply_500}");
}

#[test]
#[ignore = "manual timing of 500-file worker workflows"]
fn benchmark_batched_500_file_worker_workflows() {
    let temp = tempfile::tempdir().unwrap();
    let worker = temp.path().join("worker");
    let lead = temp.path().join("lead");
    let count = MAX_WORKER_FILES;
    fs::create_dir_all(worker.join("src")).unwrap();
    git(&worker, &["init"]);
    git(&worker, &["config", "core.autocrlf", "false"]);
    for i in 0..count {
        fs::write(
            worker.join(format!("src/f_{i:03}.txt")),
            format!("head-{i}\n"),
        )
        .unwrap();
    }
    commit(&worker, "init");
    git(
        temp.path(),
        &[
            "clone",
            "-c",
            "core.autocrlf=false",
            &text(&worker),
            &text(&lead),
        ],
    );
    git(&lead, &["config", "core.autocrlf", "true"]);
    fs::write(lead.join("unrelated.txt"), "lead\n").unwrap();
    commit(&lead, "lead advance");
    for i in 0..count {
        fs::write(
            lead.join(format!("src/f_{i:03}.txt")),
            format!("head-{i}\r\n"),
        )
        .unwrap();
    }

    let store = Store::new(temp.path().join("checkpoints"));
    let (from, to) = (text(&worker), text(&lead));
    store.worker_baseline("w", &from).unwrap();
    for i in 0..count {
        fs::write(
            worker.join(format!("src/f_{i:03}.txt")),
            format!("worker-{i}\n"),
        )
        .unwrap();
    }

    let start = std::time::Instant::now();
    let (changed, sync_spawns) =
        super::super::count_git_spawns(|| store.exclusive(|s| s.worker_sync("w", &from)).unwrap());
    let sync_ms = start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(changed.len(), count);

    let start = std::time::Instant::now();
    let (applied, apply_spawns) = super::super::count_git_spawns(|| {
        store
            .exclusive(|s| s.worker_apply("w", &from, &to))
            .unwrap()
    });
    let apply_ms = start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(applied.files.len(), count);

    eprintln!(
        "500-file worker benchmark: worker_sync={sync_ms:.1}ms ({sync_spawns} git), worker_apply={apply_ms:.1}ms ({apply_spawns} git)"
    );
}
