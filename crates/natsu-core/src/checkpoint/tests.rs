use super::*;

struct Fixture {
    dir: PathBuf,
    repo: PathBuf,
    store: Store,
}

impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("natsu-turn-test-{}", unique_id()));
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        run_git(&repo, &["init"]).unwrap();
        run_git(&repo, &["config", "user.name", "Test"]).unwrap();
        run_git(&repo, &["config", "user.email", "test@example.invalid"]).unwrap();
        run_git(&repo, &["config", "core.autocrlf", "false"]).unwrap();
        std::fs::write(repo.join("a.txt"), "original\n").unwrap();
        std::fs::write(repo.join("delete.txt"), "remove me\n").unwrap();
        run_git(&repo, &["add", "."]).unwrap();
        run_git(&repo, &["commit", "-m", "initial"]).unwrap();
        Self {
            store: Store::new(dir.join("checkpoints")),
            dir,
            repo,
        }
    }
    fn cwd(&self) -> &str {
        self.repo.to_str().unwrap()
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
#[ignore = "manual timing of Git captures with many untracked files"]
fn benchmark_unchanged_turns() {
    let f = Fixture::new();
    for n in 0..1600 {
        f.write(
            &format!("notes/{n}.md"),
            &format!("{n}{}", "x".repeat(8192)),
        );
    }
    let index = std::fs::read(f.repo.join(".git/index")).unwrap();
    for n in 0..4 {
        let id = format!("turn{n}");
        let start = std::time::Instant::now();
        f.store.begin_turn("test", f.cwd(), &id).unwrap();
        f.store.finish_turn("test", f.cwd(), &id).unwrap();
        eprintln!("unchanged pair {n}: {:?}", start.elapsed());
        assert!(f.store.status("test", f.cwd()).unwrap().files.is_empty());
        assert_eq!(std::fs::read(f.repo.join(".git/index")).unwrap(), index);
    }
}

#[test]
fn cached_index_matches_a_fresh_capture_across_edits_ignores_and_branch_changes() {
    let f = Fixture::new();
    let snapshot = |store: &Store| {
        let oid = store
            .capture_workspace(&f.repo, "refs/natsu/test-index")
            .unwrap();
        run_git(&f.repo, &["rev-parse", &format!("{oid}^{{tree}}")]).unwrap()
    };
    let fresh = || snapshot(&Store::new(f.dir.join("fresh")));
    snapshot(&f.store);
    assert!(f.store.indexes.lock().unwrap().is_empty());
    for n in 0..240 {
        f.write(&format!("notes/file-{n}.md"), "unchanged");
    }
    f.write("a.txt", "staged");
    run_git(&f.repo, &["add", "a.txt"]).unwrap();
    f.write("a.txt", "before");
    f.write("notes/a.md", "record");
    f.write(".gitignore", "notes/b.md\n");
    let index = std::fs::read(f.repo.join(".git/index")).unwrap();
    let first = snapshot(&f.store);
    assert_eq!(snapshot(&f.store), first);
    assert_eq!(f.store.indexes.lock().unwrap().len(), 1);
    f.write("a.txt", "edited");
    f.write("notes/a.md", "change");
    let changed = snapshot(&f.store);
    assert_ne!(changed, first);
    assert_eq!(changed, fresh());
    f.write(".gitignore", "notes/a.md\n");
    assert_eq!(snapshot(&f.store), fresh());
    std::fs::remove_file(f.repo.join("delete.txt")).unwrap();
    assert_eq!(snapshot(&f.store), fresh());
    assert_eq!(std::fs::read(f.repo.join(".git/index")).unwrap(), index);
    f.store.indexes.lock().unwrap()[0].bytes = b"broken".to_vec();
    f.write("delete.txt", "restored");
    assert_eq!(snapshot(&f.store), fresh());
    f.store.indexes.lock().unwrap()[0].bytes = b"broken".to_vec();
    assert_eq!(snapshot(&f.store), fresh());
    run_git(&f.repo, &["switch", "-c", "other"]).unwrap();
    run_git(&f.repo, &["commit", "-m", "commit staged change"]).unwrap();
    assert_eq!(snapshot(&f.store), fresh());
    f.write(".gitattributes", "*.txt text eol=lf\n");
    assert_eq!(snapshot(&f.store), fresh());
    assert!(f.store.indexes.lock().unwrap().is_empty());
}

#[test]
fn records_shell_changes_and_preserves_the_index_head_and_saved_result() {
    let f = Fixture::new();
    f.write("a.txt", "user change\n");
    f.write("user.txt", "existing untracked work\n");
    run_git(&f.repo, &["add", "a.txt"]).unwrap();
    let index = std::fs::read(f.repo.join(".git/index")).unwrap();
    let head = run_git(&f.repo, &["rev-parse", "HEAD"]).unwrap();
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    // No structured edit events: the actual file state is authoritative.
    f.write("a.txt", "user change\nagent change\n");
    f.write("new.txt", "one\ntwo\n");
    std::fs::remove_file(f.repo.join("delete.txt")).unwrap();
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    let status = f.store.status("session", f.cwd()).unwrap();
    assert_eq!(
        status
            .files
            .iter()
            .map(|file| file.relative.as_str())
            .collect::<Vec<_>>(),
        ["a.txt", "delete.txt", "new.txt"]
    );
    assert_eq!(
        (status.files[0].additions, status.files[0].deletions),
        (1, 0)
    );
    assert!(status.files.iter().all(|file| file.exact && file.undoable));
    assert_eq!(std::fs::read(f.repo.join(".git/index")).unwrap(), index);
    assert_eq!(run_git(&f.repo, &["rev-parse", "HEAD"]).unwrap(), head);

    f.write("a.txt", "a later editor change\n");
    // Reopening the store proves the review survives a restart and never reads
    // later contents as though they were this turn's result.
    let reopened = Store::new(f.dir.join("checkpoints"));
    let diff = reopened.file_diff("session", f.cwd(), "a.txt").unwrap();
    assert_eq!(diff.original, "user change\n");
    assert_eq!(diff.current, "user change\nagent change\n");
    let status = reopened.status("session", f.cwd()).unwrap();
    assert!(status.files[0].exact);
    assert!(!status.files[0].undoable);
    assert!(reopened.undo("session", f.cwd(), None).is_err());
    assert!(f.repo.join("new.txt").exists());
    assert!(!f.repo.join("delete.txt").exists());
}

#[test]
fn pending_work_carries_into_later_turns_until_kept_undone_or_committed() {
    let f = Fixture::new();
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.write("a.txt", "original\nfirst turn\n");
    f.write("new.txt", "created\n");
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    f.store.begin_turn("session", f.cwd(), "second").unwrap();
    f.write("a.txt", "first turn\nsecond turn\n");
    f.store.finish_turn("session", f.cwd(), "second").unwrap();
    // A turn without edits still shows the session's work.
    f.store.begin_turn("session", f.cwd(), "third").unwrap();
    f.store.finish_turn("session", f.cwd(), "third").unwrap();
    let status = f.store.status("session", f.cwd()).unwrap();
    assert_eq!(
        status
            .files
            .iter()
            .map(|file| (file.relative.as_str(), file.additions, file.deletions))
            .collect::<Vec<_>>(),
        [("a.txt", 2, 1), ("new.txt", 1, 0)]
    );
    let diff = f.store.file_diff("session", f.cwd(), "a.txt").unwrap();
    assert_eq!(diff.original, "original\n");
    assert_eq!(diff.current, "first turn\nsecond turn\n");
    assert!(status.files.iter().all(|file| file.undoable));

    // Undo reverts the whole session, including files from earlier turns.
    f.store.undo("session", f.cwd(), None).unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
        "original\n"
    );
    assert!(!f.repo.join("new.txt").exists());
    assert!(f.store.status("session", f.cwd()).unwrap().files.is_empty());
    assert!(f.dir.join("checkpoints/session/turns/first.json").exists());
}

#[test]
fn files_discarded_outside_the_app_leave_the_review_for_good() {
    let f = Fixture::new();
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.write("a.txt", "agent\n");
    f.write("new.txt", "created\n");
    std::fs::remove_file(f.repo.join("delete.txt")).unwrap();
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    assert_eq!(f.store.status("session", f.cwd()).unwrap().files.len(), 3);
    // The Git panel's Discard: restore tracked files, remove the new one.
    run_git(&f.repo, &["checkout", "--", "a.txt", "delete.txt"]).unwrap();
    std::fs::remove_file(f.repo.join("new.txt")).unwrap();
    assert!(f.store.status("session", f.cwd()).unwrap().files.is_empty());
    // A later edit outside a turn does not bring the old diff back.
    f.write("a.txt", "agent\n");
    assert!(f.store.status("session", f.cwd()).unwrap().files.is_empty());
}

#[test]
fn discarding_one_file_keeps_the_others_pending() {
    let f = Fixture::new();
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.write("a.txt", "agent\n");
    f.write("b.txt", "agent b\n");
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    run_git(&f.repo, &["checkout", "--", "a.txt"]).unwrap();
    let status = f.store.status("session", f.cwd()).unwrap();
    assert_eq!(
        status
            .files
            .iter()
            .map(|f| f.relative.as_str())
            .collect::<Vec<_>>(),
        ["b.txt"]
    );
}

#[test]
fn kept_committed_and_untouched_files_start_each_turn_fresh() {
    let f = Fixture::new();
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.write("a.txt", "agent\n");
    f.write("b.txt", "agent b\n");
    f.write("c.txt", "agent c\n");
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    f.store.keep("session", f.cwd(), Some("b.txt")).unwrap();
    run_git(&f.repo, &["add", "c.txt"]).unwrap();
    run_git(&f.repo, &["commit", "-m", "c"]).unwrap();
    f.write("user.txt", "edited between turns\n");
    f.store.begin_turn("session", f.cwd(), "second").unwrap();
    f.write("b.txt", "agent b\nagain\n");
    f.store.finish_turn("session", f.cwd(), "second").unwrap();
    let status = f.store.status("session", f.cwd()).unwrap();
    assert_eq!(
        status
            .files
            .iter()
            .map(|file| (file.relative.as_str(), file.additions, file.deletions))
            .collect::<Vec<_>>(),
        // a.txt carries over; b.txt was kept, so only its new line counts;
        // the commit took c.txt and nobody's turn wrote user.txt.
        [("a.txt", 1, 1), ("b.txt", 1, 0)]
    );
}

#[test]
fn continuing_an_unfinished_turn_preserves_its_baseline_and_edit_evidence() {
    let f = Fixture::new();
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.store.begin_turn("other", f.cwd(), "other").unwrap();
    f.write("a.txt", "session edit\n");
    f.store
        .capture("session", f.cwd(), &["a.txt".into()])
        .unwrap();
    f.write("foreign.txt", "other session\n");
    // The UI reloads before it can finish the first checkpoint, then continues.
    let reopened = Store::new(f.dir.join("checkpoints"));
    reopened.begin_turn("session", f.cwd(), "continue").unwrap();
    reopened
        .finish_turn("session", f.cwd(), "continue")
        .unwrap();
    let status = reopened.status("session", f.cwd()).unwrap();
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].relative, "a.txt");
    assert!(!status.files[0].undoable);
    let diff = reopened.file_diff("session", f.cwd(), "a.txt").unwrap();
    assert_eq!(diff.original, "original\n");
    assert_eq!(diff.current, "session edit\n");
}

#[test]
fn recovers_edits_when_an_older_version_replaced_an_unfinished_baseline() {
    for committed in [false, true] {
        let f = Fixture::new();
        f.store.begin_turn("session", f.cwd(), "first").unwrap();
        f.write("a.txt", "session edit\n");
        f.write("foreign.txt", "other session\n");
        // Simulate the old Continue path losing the active metadata, but
        // leaving its original Git-backed baseline reference intact.
        let mut review = read_review(&f.store.session_dir("session"))
            .unwrap()
            .unwrap();
        review.active = None;
        write_review(&f.store.session_dir("session"), &review).unwrap();
        if committed {
            run_git(&f.repo, &["add", "a.txt"]).unwrap();
            run_git(&f.repo, &["commit", "-m", "accept edit"]).unwrap();
        }
        f.store.begin_turn("session", f.cwd(), "continue").unwrap();
        f.store.finish_turn("session", f.cwd(), "continue").unwrap();
        assert!(f.store.status("session", f.cwd()).unwrap().files.is_empty());
        f.store
            .recover_orphaned_turn("session", f.cwd(), &["removed-fixture.txt".into()])
            .unwrap();
        assert!(f.store.status("session", f.cwd()).unwrap().files.is_empty());
        f.store
            .recover_orphaned_turn("session", f.cwd(), &["a.txt".into()])
            .unwrap();
        let reopened = Store::new(f.dir.join("checkpoints"));
        let status = reopened.status("session", f.cwd()).unwrap();
        if committed {
            assert!(status.files.is_empty());
        } else {
            assert_eq!(status.files.len(), 1);
            assert_eq!(status.files[0].relative, "a.txt");
            assert!(!status.files[0].undoable);
            let diff = reopened.file_diff("session", f.cwd(), "a.txt").unwrap();
            assert_eq!(diff.original, "original\n");
            assert_eq!(diff.current, "session edit\n");
        }
    }
}

#[test]
fn overlapping_turns_keep_exact_diffs_but_cannot_restore_shared_work() {
    let f = Fixture::new();
    f.write("a.txt", "top\n\nbottom\n");
    f.store.begin_turn("a", f.cwd(), "first").unwrap();
    f.store.begin_turn("b", f.cwd(), "second").unwrap();
    f.write("a.txt", "top edited by a\n\nbottom edited by b\n");
    for id in ["a", "b"] {
        f.store.capture(id, f.cwd(), &["a.txt".into()]).unwrap();
    }
    f.store.finish_turn("a", f.cwd(), "first").unwrap();
    f.store.finish_turn("b", f.cwd(), "second").unwrap();
    for id in ["a", "b"] {
        let status = f.store.status(id, f.cwd()).unwrap();
        assert_eq!(
            (status.files[0].additions, status.files[0].deletions),
            (2, 2)
        );
        assert!(status.files[0].exact);
        assert!(!status.files[0].undoable);
        assert!(f.store.undo(id, f.cwd(), None).is_err());
        assert_eq!(
            f.store.file_diff(id, f.cwd(), "a.txt").unwrap().current,
            "top edited by a\n\nbottom edited by b\n"
        );
    }
}

#[test]
fn abandoned_turns_from_exited_processes_do_not_share_later_turns() {
    let f = Fixture::new();
    f.store.begin_turn("crashed", f.cwd(), "first").unwrap();
    f.store.begin_turn("legacy", f.cwd(), "second").unwrap();
    let crashed = f.store.session_dir("crashed");
    let mut review = read_review(&crashed).unwrap().unwrap();
    review
        .active
        .as_mut()
        .unwrap()
        .owner
        .as_mut()
        .unwrap()
        .launch = "exited".into();
    write_review(&crashed, &review).unwrap();
    let legacy = f.store.session_dir("legacy");
    let mut review = read_review(&legacy).unwrap().unwrap();
    review.active.as_mut().unwrap().owner = None;
    write_review(&legacy, &review).unwrap();

    f.store.begin_turn("live", f.cwd(), "third").unwrap();
    f.write("a.txt", "edited from the shell\n");
    f.store.finish_turn("live", f.cwd(), "third").unwrap();
    let status = f.store.status("live", f.cwd()).unwrap();
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].relative, "a.txt");
    assert!(status.files[0].undoable);
}

#[test]
fn shared_turns_only_review_files_with_their_own_successful_edit_events() {
    let f = Fixture::new();
    f.store.begin_turn("reader", f.cwd(), "first").unwrap();
    f.store.begin_turn("writer", f.cwd(), "second").unwrap();
    f.write("a.txt", "edited by the writer\n");
    f.store
        .capture("writer", f.cwd(), &["a.txt".into()])
        .unwrap();
    // The reader's temporary test fixture is removed before it finishes.
    f.write("temporary.txt", "temporary test\n");
    f.store
        .capture("reader", f.cwd(), &["temporary.txt".into()])
        .unwrap();
    std::fs::remove_file(f.repo.join("temporary.txt")).unwrap();
    f.store.finish_turn("reader", f.cwd(), "first").unwrap();
    f.store.finish_turn("writer", f.cwd(), "second").unwrap();

    let reopened = Store::new(f.dir.join("checkpoints"));
    let reader = reopened.status("reader", f.cwd()).unwrap();
    assert!(reader.files.is_empty());
    assert!(reader.unattributed);
    let status = reopened.status("writer", f.cwd()).unwrap();
    assert!(!status.unattributed);
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].relative, "a.txt");
    assert!(!status.files[0].undoable);
    // The complete workspace recording is retained separately from attribution.
    assert_eq!(
        reopened
            .file_diff("reader", f.cwd(), "a.txt")
            .unwrap()
            .current,
        "edited by the writer\n"
    );
}

#[test]
fn shared_turns_with_different_edits_do_not_claim_each_others_files() {
    let f = Fixture::new();
    f.store.begin_turn("a", f.cwd(), "first").unwrap();
    f.store.begin_turn("b", f.cwd(), "second").unwrap();
    f.write("a.txt", "edited by a\n");
    // Windows strips trailing spaces from file names, so only the leading
    // space can be exercised there.
    let literal = if cfg!(windows) {
        " literal name .txt"
    } else {
        " literal name .txt "
    };
    f.write(literal, "edited by b\n");
    f.store.capture("a", f.cwd(), &["a.txt".into()]).unwrap();
    f.store
        .capture(
            "b",
            f.cwd(),
            &[f.repo.join(literal).to_string_lossy().into()],
        )
        .unwrap();
    f.store.finish_turn("a", f.cwd(), "first").unwrap();
    f.store.finish_turn("b", f.cwd(), "second").unwrap();
    for (id, relative) in [("a", "a.txt"), ("b", literal)] {
        let status = f.store.status(id, f.cwd()).unwrap();
        assert!(status.unattributed);
        assert_eq!(status.files.len(), 1);
        assert_eq!(status.files[0].relative, relative);
    }
}

#[test]
fn old_shared_recordings_without_edit_evidence_do_not_claim_workspace_changes() {
    let f = Fixture::new();
    f.store.begin_turn("reader", f.cwd(), "first").unwrap();
    f.store.begin_turn("writer", f.cwd(), "second").unwrap();
    f.write("a.txt", "foreign change\n");
    f.store.finish_turn("reader", f.cwd(), "first").unwrap();
    let path = f.dir.join("checkpoints/reader/turn-review.json");
    let mut review: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    review["latest"].as_object_mut().unwrap().remove("edited");
    std::fs::write(path, serde_json::to_vec(&review).unwrap()).unwrap();
    let reopened = Store::new(f.dir.join("checkpoints"));
    assert!(reopened.status("reader", f.cwd()).unwrap().files.is_empty());
}

#[test]
fn nested_turns_share_work_but_sibling_path_prefixes_do_not() {
    let f = Fixture::new();
    f.write("nested/a.txt", "child baseline\n");
    f.write("nested-other/a.txt", "sibling baseline\n");
    let child = f.repo.join("nested");
    let sibling = f.repo.join("nested-other");
    let child_cwd = child.to_str().unwrap();
    let sibling_cwd = sibling.to_str().unwrap();

    f.store.begin_turn("child", child_cwd, "first").unwrap();
    f.store.begin_turn("sibling", sibling_cwd, "first").unwrap();
    f.write("nested/a.txt", "independent child change\n");
    f.store.finish_turn("child", child_cwd, "first").unwrap();
    let status = f.store.status("child", child_cwd).unwrap();
    assert_eq!(status.files.len(), 1);
    assert!(status.files[0].undoable);
    f.store
        .finish_turn("sibling", sibling_cwd, "first")
        .unwrap();

    f.store.begin_turn("parent", f.cwd(), "second").unwrap();
    f.store.begin_turn("child", child_cwd, "second").unwrap();
    f.write("nested/a.txt", "shared parent and child change\n");
    f.store
        .capture("parent", f.cwd(), &["nested/a.txt".into()])
        .unwrap();
    f.store
        .capture("child", child_cwd, &["a.txt".into()])
        .unwrap();
    f.store.finish_turn("parent", f.cwd(), "second").unwrap();
    f.store.finish_turn("child", child_cwd, "second").unwrap();
    for (id, cwd) in [("parent", f.cwd()), ("child", child_cwd)] {
        let status = f.store.status(id, cwd).unwrap();
        assert_eq!(status.files.len(), 1);
        assert!(status.files[0].exact);
        assert!(!status.files[0].undoable);
        assert!(f.store.undo(id, cwd, None).is_err());
    }
}

#[test]
fn undo_restores_only_recorded_files_and_keep_retains_history() {
    let f = Fixture::new();
    f.write("user.txt", "user baseline\n");
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.write("a.txt", "agent\n");
    f.write("user.txt", "user baseline\nagent addition\n");
    f.write("new.txt", "created\n");
    std::fs::remove_file(f.repo.join("delete.txt")).unwrap();
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    f.write("unrelated.txt", "later work\n");
    let index = std::fs::read(f.repo.join(".git/index")).unwrap();
    f.store.keep("session", f.cwd(), Some("a.txt")).unwrap();
    f.store.undo("session", f.cwd(), None).unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
        "agent\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.repo.join("user.txt")).unwrap(),
        "user baseline\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.repo.join("delete.txt")).unwrap(),
        "remove me\n"
    );
    assert!(f.repo.join("unrelated.txt").exists());
    assert!(!f.repo.join("new.txt").exists());
    assert!(f.store.status("session", f.cwd()).unwrap().files.is_empty());
    assert_eq!(std::fs::read(f.repo.join(".git/index")).unwrap(), index);
    assert!(f.dir.join("checkpoints/session/turns/first.json").exists());
    f.store.forget("session").unwrap();
    assert!(run_git(
        &f.repo,
        &["for-each-ref", "refs/natsu/checkpoints/session/"]
    )
    .unwrap()
    .is_empty());
}

#[test]
fn failures_and_incomplete_turns_never_fall_back_to_the_previous_result() {
    let f = Fixture::new();
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.write("a.txt", "first\n");
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    f.store.begin_turn("session", f.cwd(), "second").unwrap();
    assert!(f
        .store
        .status("session", f.cwd())
        .unwrap_err()
        .contains("without a final"));
    // Stale completion from a cancelled turn must not settle a newer turn.
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    assert!(f.store.status("session", f.cwd()).is_err());
    run_git(&f.repo, &["config", "core.sparseCheckout", "true"]).unwrap();
    assert!(f.store.finish_turn("session", f.cwd(), "second").is_err());
    assert!(f
        .store
        .status("session", f.cwd())
        .unwrap_err()
        .contains("sparse"));
    run_git(&f.repo, &["config", "core.sparseCheckout", "false"]).unwrap();
    f.store.begin_turn("session", f.cwd(), "third").unwrap();
    f.store.finish_turn("session", f.cwd(), "third").unwrap();
    assert!(f.store.status("session", f.cwd()).unwrap().files.is_empty());
}

#[test]
fn records_empty_binary_and_unusual_paths_without_the_old_file_limit() {
    let f = Fixture::new();
    f.write(".gitignore", "ignored/\n");
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.write("ignored/file.txt", "ignored\n");
    for index in 0..501 {
        f.write(&format!("new/{index}.txt"), "");
    }
    f.write("binary.bin", "\0binary");
    let path = if cfg!(windows) {
        "café name.txt"
    } else {
        "café\tname\n.txt"
    };
    f.write(path, "new\n");
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    let status = f.store.status("session", f.cwd()).unwrap();
    assert_eq!(status.files.len(), 503);
    assert!(status
        .files
        .iter()
        .any(|file| file.relative == path && file.additions == 1));
    assert!(
        f.store
            .file_diff("session", f.cwd(), "binary.bin")
            .unwrap()
            .binary
    );
    assert_eq!(
        f.store.file_diff("session", f.cwd(), path).unwrap().current,
        "new\n"
    );
}

#[test]
fn commits_during_the_turn_clear_review_but_preserve_the_recorded_diff() {
    let f = Fixture::new();
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.write("a.txt", "committed during the turn\n");
    run_git(&f.repo, &["add", "."]).unwrap();
    run_git(&f.repo, &["commit", "-m", "agent changes"]).unwrap();
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    assert!(run_git(&f.repo, &["status", "--porcelain"])
        .unwrap()
        .is_empty());
    assert!(f.store.status("session", f.cwd()).unwrap().files.is_empty());
    let diff = f.store.file_diff("session", f.cwd(), "a.txt").unwrap();
    assert_eq!(diff.original, "original\n");
    assert_eq!(diff.current, "committed during the turn\n");
}

#[test]
fn commits_after_the_turn_clear_modified_created_and_deleted_files() {
    let f = Fixture::new();
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.write("a.txt", "agent change\n");
    f.write("new.txt", "new file\n");
    std::fs::remove_file(f.repo.join("delete.txt")).unwrap();
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    assert_eq!(f.store.status("session", f.cwd()).unwrap().files.len(), 3);

    // The commit can include further edits made after the recorded turn.
    f.write("a.txt", "agent change\nuser addition\n");
    run_git(&f.repo, &["add", "-A"]).unwrap();
    run_git(&f.repo, &["commit", "-m", "accept changes"]).unwrap();
    assert!(f.store.status("session", f.cwd()).unwrap().files.is_empty());
    assert_eq!(
        f.store
            .file_diff("session", f.cwd(), "a.txt")
            .unwrap()
            .current,
        "agent change\n"
    );
    assert!(f.dir.join("checkpoints/session/turns/first.json").exists());
}

#[test]
fn unrelated_and_partial_commits_preserve_pending_files_and_exact_counts() {
    let f = Fixture::new();
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.write("a.txt", "agent change\n");
    f.write("new.txt", "new file\n");
    f.store.finish_turn("session", f.cwd(), "first").unwrap();

    f.write("unrelated.txt", "other work\n");
    run_git(&f.repo, &["add", "unrelated.txt"]).unwrap();
    run_git(&f.repo, &["commit", "-m", "unrelated work"]).unwrap();
    assert_eq!(f.store.status("session", f.cwd()).unwrap().files.len(), 2);

    run_git(&f.repo, &["add", "a.txt"]).unwrap();
    run_git(&f.repo, &["commit", "-m", "accept one file"]).unwrap();
    let status = f.store.status("session", f.cwd()).unwrap();
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].relative, "new.txt");
    assert_eq!(
        (status.files[0].additions, status.files[0].deletions),
        (1, 0)
    );
    assert!(status.files[0].exact);
    assert!(!status.files[0].undoable);
}

#[test]
fn committing_only_part_of_a_files_changes_keeps_it_pending() {
    let f = Fixture::new();
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.write("a.txt", "first change\nsecond change\n");
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    f.write("a.txt", "first change\n");
    run_git(&f.repo, &["add", "a.txt"]).unwrap();
    run_git(&f.repo, &["commit", "-m", "accept part of the file"]).unwrap();
    f.write("a.txt", "first change\nsecond change\n");
    let status = f.store.status("session", f.cwd()).unwrap();
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].relative, "a.txt");
    assert_eq!(
        (status.files[0].additions, status.files[0].deletions),
        (2, 1)
    );
}

#[test]
fn committed_results_do_not_reappear_after_later_edits_or_restarts() {
    let f = Fixture::new();
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.write("a.txt", "agent change\n");
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    run_git(&f.repo, &["add", "a.txt"]).unwrap();
    run_git(&f.repo, &["commit", "-m", "accept changes"]).unwrap();
    // A later edit must not keep the already committed turn's card alive.
    f.write("a.txt", "later editor change\n");
    assert!(f.store.status("session", f.cwd()).unwrap().files.is_empty());

    run_git(&f.repo, &["add", "a.txt"]).unwrap();
    run_git(&f.repo, &["commit", "-m", "later work"]).unwrap();
    f.write("a.txt", "another editor change\n");
    let reopened = Store::new(f.dir.join("checkpoints"));
    assert!(reopened
        .status("session", f.cwd())
        .unwrap()
        .files
        .is_empty());
    assert_eq!(
        reopened
            .file_diff("session", f.cwd(), "a.txt")
            .unwrap()
            .current,
        "agent change\n"
    );
}

#[test]
fn presentation_status_never_writes_the_recording_index_head_or_dirty_files() {
    let f = Fixture::new();
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.write("a.txt", "agent change\n");
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    assert_eq!(
        f.store
            .status_readonly("session", f.cwd())
            .unwrap()
            .files
            .len(),
        1
    );
    run_git(&f.repo, &["add", "a.txt"]).unwrap();
    run_git(&f.repo, &["commit", "-m", "accept changes"]).unwrap();
    f.write("a.txt", "later user edit\n");
    f.write("user.txt", "untracked user work\n");
    let review = f.store.session_dir("session").join("turn-review.json");
    let recording = std::fs::read(&review).unwrap();
    let index = std::fs::read(f.repo.join(".git/index")).unwrap();
    let head = run_git(&f.repo, &["rev-parse", "HEAD"]).unwrap();
    assert!(f
        .store
        .status_readonly("session", f.cwd())
        .unwrap()
        .files
        .is_empty());
    assert_eq!(std::fs::read(&review).unwrap(), recording);
    assert_eq!(std::fs::read(f.repo.join(".git/index")).unwrap(), index);
    assert_eq!(run_git(&f.repo, &["rev-parse", "HEAD"]).unwrap(), head);
    assert_eq!(
        std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
        "later user edit\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.repo.join("user.txt")).unwrap(),
        "untracked user work\n"
    );
    // The ordinary review read still durably dismisses accepted paths.
    assert!(f.store.status("session", f.cwd()).unwrap().files.is_empty());
    assert_ne!(std::fs::read(&review).unwrap(), recording);
}

#[test]
fn presentation_status_reads_the_latest_native_or_original_desktop_session_id_in_place() {
    let f = Fixture::new();
    let desktop = "44f70dd0-6ad2-47f0-baea-aebad5f36d2c";
    let aliases = vec!["42".to_string(), desktop.to_string()];
    f.store.begin_turn(desktop, f.cwd(), "desktop").unwrap();
    f.write("a.txt", "desktop result\n");
    f.store.finish_turn(desktop, f.cwd(), "desktop").unwrap();
    assert_eq!(
        f.store
            .status_readonly_aliases(&aliases, f.cwd())
            .unwrap()
            .files[0]
            .relative,
        "a.txt"
    );
    assert!(!f.store.session_dir("42").exists());
    f.store.begin_turn("42", f.cwd(), "native").unwrap();
    f.write("delete.txt", "native result\n");
    f.store.finish_turn("42", f.cwd(), "native").unwrap();
    let set_time = |session: &str, seconds| {
        std::fs::File::options()
            .write(true)
            .open(f.store.session_dir(session).join("turn-review.json"))
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)),
            )
            .unwrap();
    };
    set_time(desktop, 1_000);
    set_time("42", 2_000);
    assert_eq!(
        f.store
            .status_readonly_aliases(&aliases, f.cwd())
            .unwrap()
            .files[0]
            .relative,
        "delete.txt"
    );
    set_time(desktop, 3_000);
    assert_eq!(
        f.store
            .status_readonly_aliases(&aliases, f.cwd())
            .unwrap()
            .files[0]
            .relative,
        "a.txt"
    );
}

#[test]
fn commits_clear_review_in_nested_workspaces_and_repositories_without_head() {
    let f = Fixture::new();
    let nested = f.repo.join("nested");
    let unborn = f.dir.join("unborn");
    std::fs::create_dir(&nested).unwrap();
    std::fs::create_dir(&unborn).unwrap();
    run_git(&unborn, &["init"]).unwrap();
    run_git(&unborn, &["config", "user.name", "Test"]).unwrap();
    run_git(&unborn, &["config", "user.email", "test@example.invalid"]).unwrap();

    for (session, root) in [("nested", nested), ("unborn", unborn)] {
        let cwd = root.to_str().unwrap();
        let pending = "café pending.txt";
        f.store.begin_turn(session, cwd, "first").unwrap();
        std::fs::write(root.join("committed.txt"), "accepted\n").unwrap();
        std::fs::write(root.join(pending), "pending\n").unwrap();
        f.store.finish_turn(session, cwd, "first").unwrap();
        run_git(&root, &["add", "committed.txt"]).unwrap();
        run_git(&root, &["commit", "-m", "accept one file"]).unwrap();
        let status = f.store.status(session, cwd).unwrap();
        assert_eq!(status.files.len(), 1);
        assert_eq!(status.files[0].relative, pending);
        run_git(&root, &["add", pending]).unwrap();
        run_git(&root, &["commit", "-m", "accept remaining work"]).unwrap();
        assert!(f.store.status(session, cwd).unwrap().files.is_empty());
    }
}

#[test]
fn linked_worktrees_have_independent_recordings_and_indexes() {
    let f = Fixture::new();
    let linked = f.dir.join("linked");
    run_git(
        &f.repo,
        &["worktree", "add", "-b", "linked", linked.to_str().unwrap()],
    )
    .unwrap();
    let cwd = linked.to_str().unwrap();
    let git_dir = run_git(&linked, &["rev-parse", "--absolute-git-dir"]).unwrap();
    let index_path = PathBuf::from(String::from_utf8(git_dir).unwrap().trim()).join("index");
    let index = std::fs::read(&index_path).unwrap();
    for n in 0..240 {
        let name = format!("file-{n}.md");
        f.write(&name, "main");
        std::fs::write(linked.join(name), "side").unwrap();
    }
    f.store.begin_turn("main", f.cwd(), "first").unwrap();
    f.store.begin_turn("linked", cwd, "second").unwrap();
    assert_eq!(f.store.indexes.lock().unwrap().len(), 2);
    f.write("a.txt", "main change\n");
    std::fs::write(linked.join("delete.txt"), "linked change\n").unwrap();
    f.store.finish_turn("main", f.cwd(), "first").unwrap();
    f.store.finish_turn("linked", cwd, "second").unwrap();
    assert_eq!(
        f.store.status("main", f.cwd()).unwrap().files[0].relative,
        "a.txt"
    );
    let status = f.store.status("linked", cwd).unwrap();
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].relative, "delete.txt");
    assert!(status.files[0].undoable);
    assert_eq!(std::fs::read(&index_path).unwrap(), index);
    f.store.undo("linked", cwd, None).unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
        "main change\n"
    );
}

#[cfg(unix)]
#[test]
fn preserves_literal_paths_and_records_modes_and_symlinks_safely() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let f = Fixture::new();
    run_git(&f.repo, &["config", "core.fileMode", "true"]).unwrap();
    let path = " literal => name .txt ";
    f.write(path, "baseline\n");
    f.store.begin_turn("session", f.cwd(), "first").unwrap();
    f.write(path, "changed\n");
    std::fs::set_permissions(f.repo.join("a.txt"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(f.repo.join("delete.txt"), f.repo.join("renamed.txt")).unwrap();
    symlink("a.txt", f.repo.join("link.txt")).unwrap();
    f.store.finish_turn("session", f.cwd(), "first").unwrap();
    let status = f.store.status("session", f.cwd()).unwrap();
    assert_eq!(status.files.len(), 5);
    let link = status
        .files
        .iter()
        .find(|file| file.relative == "link.txt")
        .unwrap();
    assert!(link.exact);
    assert!(!link.undoable);
    let diff = f.store.file_diff("session", f.cwd(), path).unwrap();
    assert_eq!(diff.original, "baseline\n");
    assert_eq!(diff.current, "changed\n");
    f.store.undo("session", f.cwd(), Some(path)).unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join(path)).unwrap(),
        "baseline\n"
    );
    f.store.undo("session", f.cwd(), Some("a.txt")).unwrap();
    assert_eq!(file_mode(&f.repo.join("a.txt")).unwrap() & 0o111, 0);
    for path in ["../a.txt", "/a.txt", "a/../a.txt", "./a.txt", ".git/config"] {
        assert!(f.store.file_diff("session", f.cwd(), path).is_err());
    }
}

#[test]
fn checkpoints_scope_nested_workspaces_and_repositories_without_head() {
    let f = Fixture::new();
    f.write("nested/a.txt", "nested\n");
    let cwd = f.repo.join("nested");
    let cwd = cwd.to_str().unwrap();
    f.store.begin_turn("nested", cwd, "first").unwrap();
    f.write("nested/a.txt", "nested\nchanged\n");
    f.write("a.txt", "outside scope\n");
    f.store.finish_turn("nested", cwd, "first").unwrap();
    let status = f.store.status("nested", cwd).unwrap();
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].relative, "a.txt");
    assert_eq!(
        f.store.file_diff("nested", cwd, "a.txt").unwrap().current,
        "nested\nchanged\n"
    );
    f.store.undo("nested", cwd, None).unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
        "outside scope\n"
    );

    let unborn = f.dir.join("unborn");
    std::fs::create_dir(&unborn).unwrap();
    run_git(&unborn, &["init"]).unwrap();
    let cwd = unborn.to_str().unwrap();
    f.store.begin_turn("unborn", cwd, "first").unwrap();
    std::fs::write(unborn.join("new.txt"), "new\n").unwrap();
    f.store.finish_turn("unborn", cwd, "first").unwrap();
    assert_eq!(f.store.status("unborn", cwd).unwrap().files[0].additions, 1);
    f.store.undo("unborn", cwd, None).unwrap();
    assert!(!unborn.join("new.txt").exists());
}

fn ids(turns: &[&str]) -> Vec<String> {
    turns.iter().map(|id| id.to_string()).collect()
}

#[test]
fn restoring_turns_keeps_earlier_turns_and_the_users_own_edits() {
    let f = Fixture::new();
    let read = |path: &str| std::fs::read_to_string(f.repo.join(path)).unwrap();
    f.store.begin_turn("session", f.cwd(), "turn-1").unwrap();
    f.write("a.txt", "turn 1\n");
    f.write("created.txt", "by turn 1\n");
    f.store.finish_turn("session", f.cwd(), "turn-1").unwrap();
    // The user's own work between two turns.
    f.write("mine.txt", "user\n");
    f.store.begin_turn("session", f.cwd(), "turn-2").unwrap();
    f.write("a.txt", "turn 2\n");
    f.write("second.txt", "by turn 2\n");
    f.store.finish_turn("session", f.cwd(), "turn-2").unwrap();
    f.store.begin_turn("session", f.cwd(), "turn-3").unwrap();
    f.write("a.txt", "turn 3\n");
    f.store.finish_turn("session", f.cwd(), "turn-3").unwrap();

    // `turn-1` is still pending, so the baseline of `turn-2` holds the
    // contents from before it. Going back to `turn-2` must keep its work.
    f.store
        .restore_before_turns("session", f.cwd(), &ids(&["turn-2", "turn-3"]))
        .unwrap();
    assert_eq!(read("a.txt"), "turn 1\n");
    assert_eq!(read("created.txt"), "by turn 1\n");
    assert_eq!(read("mine.txt"), "user\n");
    assert!(!f.repo.join("second.txt").exists());
    // The review is back to what was pending then, and can still be undone.
    let status = f.store.status("session", f.cwd()).unwrap();
    let pending: Vec<_> = status.files.iter().map(|f| f.relative.as_str()).collect();
    assert_eq!(pending, ["a.txt", "created.txt"]);
    assert!(status.files.iter().all(|file| file.undoable));

    // The replacement turn continues from there and can be replaced as well.
    f.store.begin_turn("session", f.cwd(), "turn-4").unwrap();
    f.write("a.txt", "turn 4\n");
    f.store.finish_turn("session", f.cwd(), "turn-4").unwrap();
    f.store
        .restore_before_turns("session", f.cwd(), &ids(&["turn-1", "turn-4"]))
        .unwrap();
    assert_eq!(read("a.txt"), "original\n");
    assert_eq!(read("mine.txt"), "user\n");
    assert!(!f.repo.join("created.txt").exists());
}

#[test]
fn restoring_turns_refuses_files_edited_outside_them_without_touching_any() {
    let f = Fixture::new();
    let read = |path: &str| std::fs::read_to_string(f.repo.join(path)).unwrap();
    f.store.begin_turn("session", f.cwd(), "turn-1").unwrap();
    f.write("a.txt", "turn 1\n");
    f.write("created.txt", "by turn 1\n");
    f.store.finish_turn("session", f.cwd(), "turn-1").unwrap();
    let restore = |turns: &[&str]| {
        f.store
            .restore_before_turns("session", f.cwd(), &ids(turns))
    };

    // Edited after the last turn.
    f.write("created.txt", "user\n");
    assert!(restore(&["turn-1"]).unwrap_err().contains("created.txt"));
    assert_eq!(read("a.txt"), "turn 1\n");

    // Edited between two turns, then changed again by the later one: the
    // current contents match the last recording, so only the gap shows it.
    f.write("created.txt", "by turn 1\n");
    f.write("a.txt", "user\n");
    f.store.begin_turn("session", f.cwd(), "turn-2").unwrap();
    f.write("a.txt", "turn 2\n");
    f.store.finish_turn("session", f.cwd(), "turn-2").unwrap();
    assert!(restore(&["turn-1", "turn-2"])
        .unwrap_err()
        .contains("a.txt"));
    assert_eq!(read("a.txt"), "turn 2\n");
    assert_eq!(read("created.txt"), "by turn 1\n");

    // A list that misses the latest turn, or names an unknown one.
    assert!(restore(&["turn-1"]).is_err());
    assert!(restore(&["unknown", "turn-2"]).is_err());
    assert!(restore(&[]).is_err());
    // Going back only over the later turn returns to the user's edit.
    restore(&["turn-2"]).unwrap();
    assert_eq!(read("a.txt"), "user\n");
}

#[test]
fn batched_turn_status_undo_and_restore_preserve_edge_cases() {
    let f = Fixture::new();
    f.write(".gitattributes", "*.crlf text eol=crlf\n");
    f.write("dir with space/a b.txt", "space-orig\n");
    f.write("日本語/文件.txt", "uni-orig\n");
    // As a pattern this would match the fixture's `a.txt`.
    f.write("[ab].txt", "glob-orig\n");
    f.write("line.crlf", "one\r\ntwo\r\n");
    // Windows allows none of these names.
    #[cfg(unix)]
    {
        f.write("[glob]*.txt", "glob-orig\n");
        use std::os::unix::fs::PermissionsExt;
        f.write("script.sh", "#!/bin/sh\necho orig\n");
        std::fs::set_permissions(
            f.repo.join("script.sh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        f.write("\"quoted\".txt", "quoted-orig\n");
        f.write("line\nbreak.txt", "nl-orig\n");
    }
    run_git(&f.repo, &["add", "."]).unwrap();
    run_git(&f.repo, &["commit", "-m", "edge cases"]).unwrap();

    f.store.begin_turn("session", f.cwd(), "t1").unwrap();
    f.write("dir with space/a b.txt", "space-edit\n");
    f.write("日本語/文件.txt", "uni-edit\n");
    f.write("[ab].txt", "glob-edit\n");
    f.write("line.crlf", "one\r\ntwo\r\nthree\r\n");
    f.write("created with space.txt", "new\n");
    std::fs::remove_file(f.repo.join("delete.txt")).unwrap();
    #[cfg(unix)]
    {
        f.write("[glob]*.txt", "glob-edit\n");
        f.write("script.sh", "#!/bin/sh\necho edit\n");
        f.write("\"quoted\".txt", "quoted-edit\n");
        f.write("line\nbreak.txt", "nl-edit\n");
    }
    f.store.finish_turn("session", f.cwd(), "t1").unwrap();
    // The user's own edits after the turn, one of them to a path the pattern matches.
    f.write("a.txt", "user edit\n");
    f.write("glob.txt", "user file\n");

    let status = f.store.status("session", f.cwd()).unwrap();
    assert!(status.files.iter().all(|file| file.undoable));
    assert!(status.files.iter().any(|f| f.relative == "line.crlf"));
    assert!(status
        .files
        .iter()
        .any(|f| f.relative == "dir with space/a b.txt"));
    assert!(status.files.iter().any(|f| f.relative == "日本語/文件.txt"));
    assert!(status.files.iter().any(|f| f.relative == "[ab].txt"));
    #[cfg(unix)]
    assert!(status.files.iter().any(|f| f.relative == "[glob]*.txt"));

    // Turning an executable into non-executable makes it non-undoable without hashing mismatch.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            f.repo.join("script.sh"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        let mode_status = f.store.status("session", f.cwd()).unwrap();
        let script = mode_status
            .files
            .iter()
            .find(|f| f.relative == "script.sh")
            .unwrap();
        assert!(!script.undoable);
        std::fs::set_permissions(
            f.repo.join("script.sh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }

    // Undo restores all existing files (including CRLF, spaces, Unicode, globs, quotes, newlines)
    // and removes newly created files.
    f.store.undo("session", f.cwd(), None).unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("dir with space/a b.txt")).unwrap(),
        "space-orig\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.repo.join("日本語/文件.txt")).unwrap(),
        "uni-orig\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.repo.join("[ab].txt")).unwrap(),
        "glob-orig\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
        "user edit\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.repo.join("glob.txt")).unwrap(),
        "user file\n"
    );
    assert_eq!(
        std::fs::read(f.repo.join("line.crlf")).unwrap(),
        b"one\r\ntwo\r\n"
    );
    assert!(!f.repo.join("created with space.txt").exists());
    assert_eq!(
        std::fs::read_to_string(f.repo.join("delete.txt")).unwrap(),
        "remove me\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::read_to_string(f.repo.join("[glob]*.txt")).unwrap(),
            "glob-orig\n"
        );
        assert_eq!(
            std::fs::read_to_string(f.repo.join("\"quoted\".txt")).unwrap(),
            "quoted-orig\n"
        );
        assert_eq!(
            std::fs::read_to_string(f.repo.join("line\nbreak.txt")).unwrap(),
            "nl-orig\n"
        );
        let mode = std::fs::metadata(f.repo.join("script.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(mode & 0o111, 0);
    }

    // Multi-turn restore_before_turns handles the same edge-case paths cleanly.
    f.store.begin_turn("session", f.cwd(), "t2").unwrap();
    f.write("dir with space/a b.txt", "t2\n");
    f.write("日本語/文件.txt", "t2\n");
    f.write("created-t2.txt", "t2\n");
    f.store.finish_turn("session", f.cwd(), "t2").unwrap();
    f.store.begin_turn("session", f.cwd(), "t3").unwrap();
    f.write("dir with space/a b.txt", "t3\n");
    f.write("line.crlf", "t3\r\n");
    f.store.finish_turn("session", f.cwd(), "t3").unwrap();
    f.store
        .restore_before_turns("session", f.cwd(), &ids(&["t2", "t3"]))
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("dir with space/a b.txt")).unwrap(),
        "space-orig\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.repo.join("日本語/文件.txt")).unwrap(),
        "uni-orig\n"
    );
    assert_eq!(
        std::fs::read(f.repo.join("line.crlf")).unwrap(),
        b"one\r\ntwo\r\n"
    );
    assert!(!f.repo.join("created-t2.txt").exists());
}

/// Git converts line endings by the `.gitattributes` it finds on disk while it
/// writes, so the turn's own rules must be gone before the text comes back.
#[test]
fn undoing_a_turn_that_changed_gitattributes_keeps_the_line_endings() {
    // Every file and its bytes before the turn, then what the turn writes.
    // `!first.txt` and `sub/!first.txt` sort before the attribute files.
    type Files<'a> = &'a [(&'a str, &'a str)];
    let cases: [(Files, Files); 3] = [
        // Changed rules, at the root and in a folder.
        (
            &[
                (".gitattributes", "*.txt text eol=lf\n"),
                ("!first.txt", "one\ntwo\n"),
                ("z.txt", "one\ntwo\n"),
                ("sub/.gitattributes", "*.txt text eol=crlf\n"),
                ("sub/!first.txt", "one\r\ntwo\r\n"),
                ("sub/z.txt", "one\r\ntwo\r\n"),
            ],
            &[
                (".gitattributes", "*.txt text eol=crlf\n"),
                ("!first.txt", "edit\r\n"),
                ("z.txt", "edit\r\n"),
                ("sub/.gitattributes", "*.txt text eol=lf\n"),
                ("sub/!first.txt", "edit\n"),
                ("sub/z.txt", "edit\n"),
            ],
        ),
        // Rules the turn added, at the root and in a folder.
        (
            &[
                ("!first.txt", "one\ntwo\n"),
                ("z.txt", "one\ntwo\n"),
                ("sub/z.txt", "one\ntwo\n"),
            ],
            &[
                (".gitattributes", "*.txt text eol=crlf\n"),
                ("!first.txt", "edit\r\n"),
                ("z.txt", "edit\r\n"),
                ("sub/.gitattributes", "*.txt text eol=crlf\n"),
                ("sub/z.txt", "edit\r\n"),
            ],
        ),
        // Rules that cover the attribute files themselves.
        (
            &[
                (".gitattributes", "* text eol=crlf\r\n"),
                ("sub/.gitattributes", "*.md text eol=lf\r\n"),
                ("sub/a.md", "one\ntwo\n"),
                ("z.txt", "one\r\ntwo\r\n"),
            ],
            &[
                (".gitattributes", "* text eol=lf\n"),
                ("sub/.gitattributes", "*.md text eol=crlf\n"),
                ("sub/a.md", "edit\r\n"),
                ("z.txt", "edit\n"),
            ],
        ),
    ];
    for (case, (before, edits)) in cases.into_iter().enumerate() {
        let f = Fixture::new();
        for (path, text) in before {
            f.write(path, text);
        }
        run_git(&f.repo, &["add", "."]).unwrap();
        run_git(&f.repo, &["commit", "-m", "rules"]).unwrap();
        let turn = |id: &str| {
            f.store.begin_turn("session", f.cwd(), id).unwrap();
            for (path, text) in edits {
                f.write(path, text);
            }
            f.store.finish_turn("session", f.cwd(), id).unwrap();
        };
        let assert_restored = |how: &str| {
            for (path, text) in before {
                assert_eq!(
                    std::fs::read_to_string(f.repo.join(path)).unwrap(),
                    *text,
                    "case {case}, {how}: {path}"
                );
            }
            for (path, _) in edits {
                let known = before.iter().any(|(known, _)| known == path);
                assert_eq!(f.repo.join(path).exists(), known, "case {case}: {path}");
            }
        };
        turn("t1");
        let status = f.store.undo("session", f.cwd(), None).unwrap();
        assert!(status.files.is_empty());
        assert_restored("undo");
        turn("t2");
        f.store
            .restore_before_turns("session", f.cwd(), &ids(&["t2"]))
            .unwrap();
        assert_restored("restore");
    }
}

#[test]
fn undoing_a_turn_brings_back_a_folder_it_replaced_with_a_file() {
    let f = Fixture::new();
    f.write("folder/one.txt", "one\n");
    f.write("folder/deep/two.txt", "two\n");
    run_git(&f.repo, &["add", "."]).unwrap();
    run_git(&f.repo, &["commit", "-m", "folder"]).unwrap();
    let read = |path: &str| std::fs::read_to_string(f.repo.join(path)).unwrap();
    let turn = |id: &str| {
        f.store.begin_turn("session", f.cwd(), id).unwrap();
        std::fs::remove_dir_all(f.repo.join("folder")).unwrap();
        f.write("folder", "now a file\n");
        f.store.finish_turn("session", f.cwd(), id).unwrap();
    };
    let assert_restored = || {
        assert_eq!(read("folder/one.txt"), "one\n");
        assert_eq!(read("folder/deep/two.txt"), "two\n");
    };

    turn("t1");
    let status = f.store.status("session", f.cwd()).unwrap();
    assert_eq!(status.files.len(), 3);
    assert!(status.files.iter().all(|file| file.undoable));
    let status = f.store.undo("session", f.cwd(), None).unwrap();
    assert!(status.files.is_empty());
    assert_restored();

    turn("t2");
    f.store
        .restore_before_turns("session", f.cwd(), &ids(&["t2"]))
        .unwrap();
    assert_restored();

    // One file of the folder cannot come back while the new file is there, and
    // asking for it must not delete that file.
    turn("t3");
    let error = f
        .store
        .undo("session", f.cwd(), Some("folder/one.txt"))
        .unwrap_err();
    assert!(error.contains("folder is now a file"), "{error}");
    assert_eq!(read("folder"), "now a file\n");
    let status = f.store.undo("session", f.cwd(), Some("folder")).unwrap();
    assert_eq!(status.files.len(), 2);
    let status = f.store.undo("session", f.cwd(), None).unwrap();
    assert!(status.files.is_empty());
    assert_restored();
}

/// A turn that replaces the committed file `thing` with a folder.
fn replace_file_with_folder(f: &Fixture, root: &Path, id: &str) {
    let cwd = root.to_str().unwrap();
    f.store.begin_turn("session", cwd, id).unwrap();
    std::fs::remove_file(root.join("thing")).unwrap();
    std::fs::create_dir_all(root.join("thing/deep/er")).unwrap();
    std::fs::write(root.join("thing/in.txt"), "in\n").unwrap();
    std::fs::write(root.join("thing/deep/er/two.txt"), "two\n").unwrap();
    f.store.finish_turn("session", cwd, id).unwrap();
}

fn commit_file(f: &Fixture, path: &str) {
    f.write(path, "original thing\n");
    run_git(&f.repo, &["add", "."]).unwrap();
    run_git(&f.repo, &["commit", "-m", "thing"]).unwrap();
}

fn relatives(status: &CheckpointStatus) -> Vec<&str> {
    status.files.iter().map(|f| f.relative.as_str()).collect()
}

#[test]
fn a_pending_file_to_folder_change_carries_into_the_next_turn_and_can_be_undone() {
    // The workspace can also be a folder inside the repository.
    for folder in ["", "nested/work"] {
        let f = Fixture::new();
        commit_file(&f, Path::new(folder).join("thing").to_str().unwrap());
        let root = f.repo.join(folder);
        let cwd = root.to_str().unwrap();
        let index = std::fs::read(f.repo.join(".git/index")).unwrap();
        let pending = ["thing", "thing/deep/er/two.txt", "thing/in.txt"];

        replace_file_with_folder(&f, &root, "t1");
        let status = f.store.status("session", cwd).unwrap();
        assert_eq!(relatives(&status), pending);
        assert!(status.files.iter().all(|file| file.undoable), "{status:?}");

        f.store.begin_turn("session", cwd, "t2").unwrap();
        std::fs::write(root.join("thing/later.txt"), "later\n").unwrap();
        f.store.finish_turn("session", cwd, "t2").unwrap();
        let status = f.store.status("session", cwd).unwrap();
        assert_eq!(
            relatives(&status),
            [
                "thing",
                "thing/deep/er/two.txt",
                "thing/in.txt",
                "thing/later.txt"
            ]
        );
        assert!(status.files.iter().all(|file| file.undoable), "{status:?}");
        let diff = f.store.file_diff("session", cwd, "thing").unwrap();
        assert_eq!(
            (diff.status.as_str(), diff.original.as_str()),
            ("deleted", "original thing\n")
        );

        let status = f.store.undo("session", cwd, None).unwrap();
        assert!(status.files.is_empty());
        assert_eq!(
            std::fs::read_to_string(root.join("thing")).unwrap(),
            "original thing\n"
        );
        assert_eq!(
            std::fs::read(f.repo.join(".git/index")).unwrap(),
            index,
            "the user's Git index is untouched"
        );
    }
}

#[test]
fn restoring_before_a_file_to_folder_turn_brings_the_file_back() {
    let f = Fixture::new();
    commit_file(&f, "thing");
    let read = || std::fs::read_to_string(f.repo.join("thing")).unwrap();
    replace_file_with_folder(&f, &f.repo, "t1");
    f.store
        .restore_before_turns("session", f.cwd(), &ids(&["t1"]))
        .unwrap();
    assert_eq!(read(), "original thing\n");

    // Only the later turn goes; the folder of the earlier one stays.
    replace_file_with_folder(&f, &f.repo, "t2");
    f.store.begin_turn("session", f.cwd(), "t3").unwrap();
    f.write("thing/later.txt", "later\n");
    f.store.finish_turn("session", f.cwd(), "t3").unwrap();
    f.store
        .restore_before_turns("session", f.cwd(), &ids(&["t3"]))
        .unwrap();
    assert!(f.repo.join("thing/in.txt").exists());
    assert!(!f.repo.join("thing/later.txt").exists());
    f.store.undo("session", f.cwd(), None).unwrap();
    assert_eq!(read(), "original thing\n");
}

#[test]
fn a_pending_folder_to_file_change_carries_into_the_next_turn_and_can_be_undone() {
    let f = Fixture::new();
    f.write("folder/one.txt", "one\n");
    f.write("folder/deep/er/two.txt", "two\n");
    run_git(&f.repo, &["add", "."]).unwrap();
    run_git(&f.repo, &["commit", "-m", "folder"]).unwrap();
    f.store.begin_turn("session", f.cwd(), "t1").unwrap();
    std::fs::remove_dir_all(f.repo.join("folder")).unwrap();
    f.write("folder", "now a file\n");
    f.store.finish_turn("session", f.cwd(), "t1").unwrap();

    f.store.begin_turn("session", f.cwd(), "t2").unwrap();
    f.write("folder", "still a file\n");
    f.store.finish_turn("session", f.cwd(), "t2").unwrap();
    let status = f.store.status("session", f.cwd()).unwrap();
    assert_eq!(
        relatives(&status),
        ["folder", "folder/deep/er/two.txt", "folder/one.txt"]
    );
    f.store.undo("session", f.cwd(), None).unwrap();
    for (path, text) in [
        ("folder/one.txt", "one\n"),
        ("folder/deep/er/two.txt", "two\n"),
    ] {
        assert_eq!(std::fs::read_to_string(f.repo.join(path)).unwrap(), text);
    }
}

#[test]
fn undo_never_deletes_other_files_in_a_folder_that_replaced_a_file() {
    let f = Fixture::new();
    f.write(".gitignore", "*.log\n");
    commit_file(&f, "thing");
    replace_file_with_folder(&f, &f.repo, "t1");
    let untouched = || {
        assert!(f.repo.join("thing/in.txt").exists());
        assert!(f.repo.join("thing/deep/er/two.txt").exists());
    };

    // The file cannot come back alone while the turn's folder is there.
    let error = f.store.undo("session", f.cwd(), Some("thing")).unwrap_err();
    assert!(error.contains("thing is now a folder"), "{error}");
    untouched();

    // Git ignores this file, so no checkpoint has it.
    f.write("thing/deep/build.log", "mine\n");
    for turn in ["same turn", "t2"] {
        if turn == "t2" {
            f.store.begin_turn("session", f.cwd(), turn).unwrap();
            f.store.finish_turn("session", f.cwd(), turn).unwrap();
        }
        let error = f.store.undo("session", f.cwd(), None).unwrap_err();
        assert!(error.contains("thing/deep/build.log"), "{error}");
        untouched();
        assert_eq!(
            std::fs::read_to_string(f.repo.join("thing/deep/build.log")).unwrap(),
            "mine\n"
        );
    }
    std::fs::remove_file(f.repo.join("thing/deep/build.log")).unwrap();
    // An undo of the folder's files leaves only empty folders behind.
    f.store
        .undo("session", f.cwd(), Some("thing/in.txt"))
        .unwrap();
    f.store.undo("session", f.cwd(), None).unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("thing")).unwrap(),
        "original thing\n"
    );
}

#[test]
fn a_carried_path_that_no_longer_fits_does_not_stop_the_next_turn() {
    // Kept, or added by the user: the folder's file stays, so the baseline
    // cannot also have a file where the folder is.
    for kept in [true, false] {
        let f = Fixture::new();
        commit_file(&f, "thing");
        replace_file_with_folder(&f, &f.repo, "t1");
        if kept {
            f.store
                .keep("session", f.cwd(), Some("thing/in.txt"))
                .unwrap();
        } else {
            f.write("thing/mine.txt", "mine\n");
        }
        f.store.begin_turn("session", f.cwd(), "t2").unwrap();
        f.write("a.txt", "changed\n");
        f.store.finish_turn("session", f.cwd(), "t2").unwrap();
        let status = f.store.status("session", f.cwd()).unwrap();
        let expected: &[&str] = if kept {
            &["a.txt", "thing/deep/er/two.txt"]
        } else {
            &["a.txt", "thing/deep/er/two.txt", "thing/in.txt"]
        };
        assert_eq!(relatives(&status), expected);
        f.store.undo("session", f.cwd(), None).unwrap();
        let stays = if kept {
            "thing/in.txt"
        } else {
            "thing/mine.txt"
        };
        assert!(f.repo.join(stays).exists());
        assert_eq!(
            std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
            "original\n"
        );
    }

    let f = Fixture::new();
    commit_file(&f, "folder/one.txt");
    f.store.begin_turn("session", f.cwd(), "t1").unwrap();
    std::fs::remove_dir_all(f.repo.join("folder")).unwrap();
    f.write("folder", "now a file\n");
    f.store.finish_turn("session", f.cwd(), "t1").unwrap();
    f.store.keep("session", f.cwd(), Some("folder")).unwrap();
    f.store.begin_turn("session", f.cwd(), "t2").unwrap();
    f.store.finish_turn("session", f.cwd(), "t2").unwrap();
    assert!(f.store.status("session", f.cwd()).unwrap().files.is_empty());
    assert_eq!(
        std::fs::read_to_string(f.repo.join("folder")).unwrap(),
        "now a file\n"
    );
}

#[test]
fn batched_turn_workflows_use_constant_git_subprocesses() {
    let measure = |count: usize| {
        let f = Fixture::new();
        for i in 0..count {
            f.write(&format!("batch/file_{i:03}.txt"), &format!("orig-{i}\n"));
        }
        run_git(&f.repo, &["add", "."]).unwrap();
        run_git(&f.repo, &["commit", "-m", "seed"]).unwrap();

        f.store.begin_turn("s", f.cwd(), "t1").unwrap();
        for i in 0..count {
            f.write(&format!("batch/file_{i:03}.txt"), &format!("edit1-{i}\n"));
        }
        f.store.finish_turn("s", f.cwd(), "t1").unwrap();

        let (status, status_spawns) = count_git_spawns(|| f.store.status("s", f.cwd()).unwrap());
        assert_eq!(status.files.len(), count);
        assert!(status.files.iter().all(|file| file.undoable));

        // Second turn for multi-turn restore_before_turns.
        f.store.begin_turn("s", f.cwd(), "t2").unwrap();
        for i in 0..count {
            f.write(&format!("batch/file_{i:03}.txt"), &format!("edit2-{i}\n"));
        }
        f.store.finish_turn("s", f.cwd(), "t2").unwrap();

        let ((), restore_spawns) = count_git_spawns(|| {
            f.store
                .restore_before_turns("s", f.cwd(), &ids(&["t1", "t2"]))
                .unwrap();
        });
        for i in 0..count {
            assert_eq!(
                std::fs::read_to_string(f.repo.join(format!("batch/file_{i:03}.txt"))).unwrap(),
                format!("orig-{i}\n")
            );
        }

        // Fresh turn for undo_turn.
        f.store.begin_turn("s", f.cwd(), "t3").unwrap();
        for i in 0..count {
            f.write(&format!("batch/file_{i:03}.txt"), &format!("edit3-{i}\n"));
        }
        f.store.finish_turn("s", f.cwd(), "t3").unwrap();

        let (after_undo, undo_spawns) =
            count_git_spawns(|| f.store.undo("s", f.cwd(), None).unwrap());
        assert!(after_undo.files.is_empty());
        for i in 0..count {
            assert_eq!(
                std::fs::read_to_string(f.repo.join(format!("batch/file_{i:03}.txt"))).unwrap(),
                format!("orig-{i}\n")
            );
        }

        (status_spawns, undo_spawns, restore_spawns)
    };

    let (status_10, undo_10, restore_10) = measure(10);
    let (status_120, undo_120, restore_120) = measure(120);

    assert_eq!(status_10, status_120);
    assert_eq!(undo_10, undo_120);
    assert_eq!(restore_10, restore_120);
    // 1 rev-parse HEAD + 2 diff (--raw, --numstat) + 1 batched hash-object = 4
    assert!(status_120 <= 6, "status spawns={status_120}");
    // 1 rev-parse HEAD + 2 raw diffs (1 per turn, no --numstat) + 1 hash-object + 1 restore = 5
    assert_eq!(restore_120, 5, "restore spawns={restore_120}");
    assert!(undo_120 <= 15, "undo spawns={undo_120}");
}

#[test]
fn overlay_baseline_uses_constant_git_subprocesses() {
    let measure = |count: usize| {
        let f = Fixture::new();
        let modified_count = count / 2;
        let deleted_count = count / 4;
        let added_count = count - modified_count - deleted_count;
        for i in 0..modified_count {
            f.write(&format!("mix/mod_{i:03}.txt"), &format!("orig-mod-{i}\n"));
        }
        for i in 0..deleted_count {
            f.write(&format!("mix/del_{i:03}.txt"), &format!("orig-del-{i}\n"));
        }
        run_git(&f.repo, &["add", "."]).unwrap();
        run_git(&f.repo, &["commit", "-m", "seed mixed"]).unwrap();

        f.store.begin_turn("s", f.cwd(), "t1").unwrap();
        for i in 0..modified_count {
            f.write(&format!("mix/mod_{i:03}.txt"), &format!("edit1-mod-{i}\n"));
        }
        for i in 0..deleted_count {
            std::fs::remove_file(f.repo.join(format!("mix/del_{i:03}.txt"))).unwrap();
        }
        for i in 0..added_count {
            f.write(&format!("mix/add_{i:03}.txt"), &format!("new-add-{i}\n"));
        }
        f.store.finish_turn("s", f.cwd(), "t1").unwrap();

        let ((), begin_spawns) = count_git_spawns(|| {
            f.store.begin_turn("s", f.cwd(), "t2").unwrap();
        });
        f.write("mix/mod_000.txt", "edit2-mod-0\n");
        f.store.finish_turn("s", f.cwd(), "t2").unwrap();

        let status = f.store.status("s", f.cwd()).unwrap();
        assert_eq!(status.files.len(), count);
        f.store.undo("s", f.cwd(), None).unwrap();
        for i in 0..modified_count {
            assert_eq!(
                std::fs::read_to_string(f.repo.join(format!("mix/mod_{i:03}.txt"))).unwrap(),
                format!("orig-mod-{i}\n")
            );
        }
        for i in 0..deleted_count {
            assert_eq!(
                std::fs::read_to_string(f.repo.join(format!("mix/del_{i:03}.txt"))).unwrap(),
                format!("orig-del-{i}\n")
            );
        }
        for i in 0..added_count {
            assert!(!f.repo.join(format!("mix/add_{i:03}.txt")).exists());
        }
        begin_spawns
    };

    let begin_10 = measure(10);
    let begin_120 = measure(120);
    assert_eq!(begin_10, begin_120);
    assert!(begin_120 <= 25, "begin_turn spawns={begin_120}");
}

#[test]
fn overlay_baseline_handles_special_filenames_subdirs_and_partial_carried_sets() {
    // 1. Special filenames: spaces, non-ASCII (and tabs/quotes/newlines on Unix).
    let f = Fixture::new();
    let mut mod_names = vec!["dir with spaces/file one.txt", "中文目录/测试文件.txt"];
    let mut add_names = vec!["dir with spaces/new file.txt", "中文目录/新建文件.txt"];
    #[cfg(unix)]
    {
        mod_names.extend([
            "special/tab\tname.txt",
            "special/quote\"name.txt",
            "special/line\nbreak.txt",
        ]);
        add_names.extend([
            "special/new\ttab.txt",
            "special/new\"quote.txt",
            "special/new\nline.txt",
        ]);
    }
    for name in &mod_names {
        f.write(name, "before\n");
    }
    run_git(&f.repo, &["add", "."]).unwrap();
    run_git(&f.repo, &["commit", "-m", "seed special names"]).unwrap();

    f.store.begin_turn("s", f.cwd(), "t1").unwrap();
    for name in &mod_names {
        f.write(name, "after-t1\n");
    }
    for name in &add_names {
        f.write(name, "added-t1\n");
    }
    f.store.finish_turn("s", f.cwd(), "t1").unwrap();

    f.store.begin_turn("s", f.cwd(), "t2").unwrap();
    f.write("a.txt", "after-t2\n");
    f.store.finish_turn("s", f.cwd(), "t2").unwrap();

    let status = f.store.status("s", f.cwd()).unwrap();
    assert_eq!(status.files.len(), mod_names.len() + add_names.len() + 1);
    f.store.undo("s", f.cwd(), None).unwrap();
    for name in &mod_names {
        assert_eq!(
            std::fs::read_to_string(f.repo.join(name)).unwrap(),
            "before\n"
        );
    }
    for name in &add_names {
        assert!(!f.repo.join(name).exists());
    }
    assert_eq!(
        std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
        "original\n"
    );

    // 2. Subdirectory workspace (non-repo-root cwd), including D/F conflict.
    let f = Fixture::new();
    let sub = f.repo.join("nested/work");
    f.write("nested/work/keep.txt", "sub-before\n");
    f.write("nested/work/del.txt", "sub-del\n");
    f.write("nested/work/thing", "sub-thing\n");
    run_git(&f.repo, &["add", "."]).unwrap();
    run_git(&f.repo, &["commit", "-m", "seed sub"]).unwrap();
    let sub_cwd = sub.to_str().unwrap();

    f.store.begin_turn("sub", sub_cwd, "t1").unwrap();
    f.write("nested/work/keep.txt", "sub-after\n");
    std::fs::remove_file(sub.join("del.txt")).unwrap();
    f.write("nested/work/added.txt", "sub-added\n");
    std::fs::remove_file(sub.join("thing")).unwrap();
    f.write("nested/work/thing/in.txt", "in folder\n");
    f.store.finish_turn("sub", sub_cwd, "t1").unwrap();

    // User adds an unrelated file inside `thing/`, creating a D/F conflict for carried `thing`.
    f.write("nested/work/thing/mine.txt", "mine\n");
    f.store.begin_turn("sub", sub_cwd, "t2").unwrap();
    f.write("nested/work/keep.txt", "sub-after-t2\n");
    f.store.finish_turn("sub", sub_cwd, "t2").unwrap();

    let status = f.store.status("sub", sub_cwd).unwrap();
    assert_eq!(
        relatives(&status),
        &["added.txt", "del.txt", "keep.txt", "thing/in.txt"]
    );
    f.store.undo("sub", sub_cwd, None).unwrap();
    assert_eq!(
        std::fs::read_to_string(sub.join("keep.txt")).unwrap(),
        "sub-before\n"
    );
    assert_eq!(
        std::fs::read_to_string(sub.join("del.txt")).unwrap(),
        "sub-del\n"
    );
    assert!(!sub.join("added.txt").exists());
    assert!(sub.join("thing/mine.txt").exists());

    // 3. Carried set with only added files (`blob.is_none()`).
    let f = Fixture::new();
    f.store.begin_turn("add-only", f.cwd(), "t1").unwrap();
    f.write("only_new_1.txt", "new1\n");
    f.write("only_new_2.txt", "new2\n");
    f.store.finish_turn("add-only", f.cwd(), "t1").unwrap();
    f.store.begin_turn("add-only", f.cwd(), "t2").unwrap();
    f.write("only_new_2.txt", "new2-edited\n");
    f.store.finish_turn("add-only", f.cwd(), "t2").unwrap();
    assert_eq!(
        relatives(&f.store.status("add-only", f.cwd()).unwrap()),
        &["only_new_1.txt", "only_new_2.txt"]
    );
    f.store.undo("add-only", f.cwd(), None).unwrap();
    assert!(!f.repo.join("only_new_1.txt").exists());
    assert!(!f.repo.join("only_new_2.txt").exists());

    // 4. Carried set with only modified files (`Some(blob)`).
    let f = Fixture::new();
    f.store.begin_turn("mod-only", f.cwd(), "t1").unwrap();
    f.write("a.txt", "mod1\n");
    f.store.finish_turn("mod-only", f.cwd(), "t1").unwrap();
    f.store.begin_turn("mod-only", f.cwd(), "t2").unwrap();
    f.write("a.txt", "mod2\n");
    f.store.finish_turn("mod-only", f.cwd(), "t2").unwrap();
    assert_eq!(
        relatives(&f.store.status("mod-only", f.cwd()).unwrap()),
        &["a.txt"]
    );
    f.store.undo("mod-only", f.cwd(), None).unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
        "original\n"
    );
}

#[test]
fn overlay_baseline_rejects_invalid_blob_metadata() {
    let f = Fixture::new();
    let head = String::from_utf8(run_git(&f.repo, &["rev-parse", "HEAD"]).unwrap())
        .unwrap()
        .trim()
        .to_string();
    let valid_oid = String::from_utf8(run_git(&f.repo, &["rev-parse", "HEAD:a.txt"]).unwrap())
        .unwrap()
        .trim()
        .to_string();
    let ref_name = "refs/natsu/test-invalid-overlay";

    // Non-digit mode / injection attempt.
    assert!(overlay_baseline(
        &f.repo,
        &head,
        &[(
            "a.txt".into(),
            Some(Blob {
                mode: "100644\tbad".into(),
                oid: valid_oid.clone(),
            }),
        )],
        ref_name,
    )
    .is_err());

    // All-zero mode must be rejected rather than silently removing the entry.
    assert!(overlay_baseline(
        &f.repo,
        &head,
        &[(
            "a.txt".into(),
            Some(Blob {
                mode: "000000".into(),
                oid: valid_oid.clone(),
            }),
        )],
        ref_name,
    )
    .is_err());

    // Malformed OID (wrong length).
    assert!(overlay_baseline(
        &f.repo,
        &head,
        &[(
            "a.txt".into(),
            Some(Blob {
                mode: "100644".into(),
                oid: "deadbeef".into(),
            }),
        )],
        ref_name,
    )
    .is_err());

    // Non-hex OID.
    assert!(overlay_baseline(
        &f.repo,
        &head,
        &[(
            "a.txt".into(),
            Some(Blob {
                mode: "100644".into(),
                oid: "g".repeat(40),
            }),
        )],
        ref_name,
    )
    .is_err());

    // Well-formed but nonexistent blob OID in the object database.
    assert!(overlay_baseline(
        &f.repo,
        &head,
        &[(
            "a.txt".into(),
            Some(Blob {
                mode: "100644".into(),
                oid: "1".repeat(40),
            }),
        )],
        ref_name,
    )
    .is_err());
}

#[test]
#[ignore = "manual timing of 500-file turn workflows"]
fn benchmark_batched_500_file_turn_workflows() {
    let f = Fixture::new();
    let count = MAX_WORKER_FILES;
    for i in 0..count {
        f.write(&format!("bench/file_{i:03}.txt"), &format!("orig-{i}\n"));
    }
    run_git(&f.repo, &["add", "."]).unwrap();
    run_git(&f.repo, &["commit", "-m", "seed 500"]).unwrap();

    f.store.begin_turn("s", f.cwd(), "t1").unwrap();
    for i in 0..count {
        f.write(&format!("bench/file_{i:03}.txt"), &format!("turn1-{i}\n"));
    }
    f.store.finish_turn("s", f.cwd(), "t1").unwrap();

    let start = std::time::Instant::now();
    let (status, status_spawns) =
        count_git_spawns(|| f.store.exclusive(|s| s.status("s", f.cwd())).unwrap());
    let status_ms = start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(status.files.len(), count);

    let start = std::time::Instant::now();
    let ((), begin_t2_spawns) = count_git_spawns(|| {
        f.store
            .exclusive(|s| s.begin_turn("s", f.cwd(), "t2"))
            .unwrap()
    });
    let begin_t2_ms = start.elapsed().as_secs_f64() * 1000.0;
    for i in 0..count {
        f.write(&format!("bench/file_{i:03}.txt"), &format!("turn2-{i}\n"));
    }
    f.store.finish_turn("s", f.cwd(), "t2").unwrap();

    let start = std::time::Instant::now();
    let ((), restore_spawns) = count_git_spawns(|| {
        f.store
            .exclusive(|s| s.restore_before_turns("s", f.cwd(), &ids(&["t1", "t2"])))
            .unwrap()
    });
    let restore_ms = start.elapsed().as_secs_f64() * 1000.0;

    f.store.begin_turn("s", f.cwd(), "t3").unwrap();
    for i in 0..count {
        f.write(&format!("bench/file_{i:03}.txt"), &format!("turn3-{i}\n"));
    }
    f.store.finish_turn("s", f.cwd(), "t3").unwrap();

    let start = std::time::Instant::now();
    let (_, undo_spawns) =
        count_git_spawns(|| f.store.exclusive(|s| s.undo("s", f.cwd(), None)).unwrap());
    let undo_ms = start.elapsed().as_secs_f64() * 1000.0;

    eprintln!(
        "500-file turn benchmark: status={status_ms:.1}ms ({status_spawns} git), begin_turn(t2)={begin_t2_ms:.1}ms ({begin_t2_spawns} git), undo={undo_ms:.1}ms ({undo_spawns} git), restore_turns(2)={restore_ms:.1}ms ({restore_spawns} git)"
    );
}

#[test]
fn workspace_move_preserves_pending_reviews_and_isolates_undo() {
    let f = Fixture::new();
    let b = f.dir.join("second");
    let cwd = b.to_str().unwrap();
    run_git(&f.repo, &["worktree", "add", "--detach", cwd]).unwrap();
    let s = &f.store;
    s.begin_turn("chat", f.cwd(), "one").unwrap();
    assert!(s.verify_idle("chat", f.cwd()).is_err());
    f.write("a.txt", "a edit\n");
    s.finish_turn("chat", f.cwd(), "one").unwrap();
    s.verify_idle("chat", f.cwd()).unwrap();
    assert!(s.status("chat", cwd).unwrap().files.is_empty());
    s.begin_turn("chat", cwd, "two").unwrap();
    std::fs::write(b.join("a.txt"), "b edit\n").unwrap();
    s.finish_turn("chat", cwd, "two").unwrap();
    let reopened = Store::new(f.dir.join("checkpoints"));
    for path in [cwd, f.cwd()] {
        assert_eq!(reopened.status("chat", path).unwrap().files.len(), 1);
    }
    assert!(reopened
        .restore_before_turns("chat", cwd, &["one".into(), "two".into()])
        .is_err());
    reopened.undo("chat", cwd, None).unwrap();
    assert_eq!(std::fs::read(b.join("a.txt")).unwrap(), b"original\n");
    assert_eq!(std::fs::read(f.repo.join("a.txt")).unwrap(), b"a edit\n");
    reopened.begin_turn("chat", f.cwd(), "three").unwrap();
    reopened.finish_turn("chat", f.cwd(), "three").unwrap();
    assert_eq!(reopened.status("chat", f.cwd()).unwrap().files.len(), 1);
    run_git(&f.repo, &["worktree", "remove", cwd]).unwrap();
    run_git(&f.repo, &["worktree", "add", "--detach", cwd]).unwrap();
    assert!(reopened.status("chat", cwd).is_err());
    reopened.forget("chat").unwrap();
}

fn seed_completed_historical_sessions(store: &Store, repo: &Path, count: usize) {
    let root = std::fs::canonicalize(repo).unwrap();
    let cwd = path_to_js(&root);
    let head = String::from_utf8(run_git(&root, &["rev-parse", "--verify", "HEAD"]).unwrap())
        .unwrap()
        .trim()
        .to_string();
    let review = TurnReview {
        checkout: crate::git::inventory::checkout_identity(&root),
        cwd: cwd.clone(),
        repo: cwd,
        active: None,
        latest: Some(RecordedTurn {
            id: "done".into(),
            before: Some(head.clone()),
            start: Some(head.clone()),
            after: Some(head.clone()),
            head: Some(head),
            shared: false,
            owner: None,
            error: None,
            dismissed: BTreeSet::new(),
            edited: BTreeSet::new(),
        }),
    };
    let bytes = serde_json::to_vec(&review).unwrap();
    for i in 0..count {
        let dir = store.session_dir(&format!("history-{i:04}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("turn-review.json"), &bytes).unwrap();
    }
}

fn active_marker_files(store: &Store) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(store.active_dir()) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| is_active_marker_file(path))
        .collect()
}

#[test]
fn active_index_avoids_scanning_inactive_historical_sessions() {
    let f = Fixture::new();
    let other_repo = f.dir.join("other-repo");
    std::fs::create_dir_all(&other_repo).unwrap();
    run_git(&other_repo, &["init"]).unwrap();
    run_git(&other_repo, &["config", "user.name", "Test"]).unwrap();
    run_git(
        &other_repo,
        &["config", "user.email", "test@example.invalid"],
    )
    .unwrap();
    std::fs::write(other_repo.join("x.txt"), "other\n").unwrap();
    run_git(&other_repo, &["add", "."]).unwrap();
    run_git(&other_repo, &["commit", "-m", "init"]).unwrap();

    // Seed an active turn in a different repository and one completed turn in this repo.
    f.store
        .begin_turn("other-active", other_repo.to_str().unwrap(), "other-1")
        .unwrap();
    f.store.begin_turn("session", f.cwd(), "t1").unwrap();
    f.write("a.txt", "turn 1\n");
    f.store.finish_turn("session", f.cwd(), "t1").unwrap();

    // Seed 600 completed historical sessions after the index is initialized.
    seed_completed_historical_sessions(&f.store, &f.repo, 600);
    assert!(f.store.active_initialized_path().exists());

    let canonical_repo = std::fs::canonicalize(&f.repo).unwrap();
    let session_dir = f.store.session_dir("session");
    let other_dir = f.store.session_dir("other-active");
    let is_history = |dir: &Path| {
        dir.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("history-"))
    };

    // 1. active_turns reads 0 turn-review.json files when no overlapping turns are active.
    let (active, reads) =
        capture_review_reads(|| f.store.active_turns(&canonical_repo, "session").unwrap());
    assert!(active.is_empty());
    assert!(reads.is_empty(), "expected 0 review reads, got {reads:?}");

    // 2. status only reads its own turn-review.json.
    let (status, reads) = capture_review_reads(|| f.store.status("session", f.cwd()).unwrap());
    assert_eq!(status.files.len(), 1);
    assert!(status.files[0].undoable);
    assert!(reads.iter().all(|dir| dir == &session_dir), "{reads:?}");
    assert!(!reads.iter().any(|dir| is_history(dir) || dir == &other_dir));

    // 3. begin_turn only reads its own turn-review.json (never historical or non-overlapping active).
    let ((), reads) =
        capture_review_reads(|| f.store.begin_turn("session", f.cwd(), "t2").unwrap());
    assert!(reads.iter().all(|dir| dir == &session_dir), "{reads:?}");
    f.write("a.txt", "turn 2\n");
    f.store.finish_turn("session", f.cwd(), "t2").unwrap();

    // 4. restore_before_turns only reads its own turn-review.json.
    let ((), reads) = capture_review_reads(|| {
        f.store
            .restore_before_turns("session", f.cwd(), &ids(&["t2"]))
            .unwrap();
    });
    assert!(reads.iter().all(|dir| dir == &session_dir), "{reads:?}");

    // 5. With one overlapping active peer, active_turns reads only that peer's turn-review.json.
    f.store.begin_turn("peer", f.cwd(), "p1").unwrap();
    let peer_dir = f.store.session_dir("peer");
    let (active, reads) =
        capture_review_reads(|| f.store.active_turns(&canonical_repo, "session").unwrap());
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].0, peer_dir);
    assert_eq!(reads, vec![peer_dir]);
}

#[test]
fn begin_turn_queries_active_turns_once_with_pending_previous_turn() {
    let f = Fixture::new();
    f.store.begin_turn("session", f.cwd(), "t1").unwrap();
    f.write("a.txt", "first turn\n");
    f.store.finish_turn("session", f.cwd(), "t1").unwrap();

    let ((), calls) =
        count_active_turns_calls(|| f.store.begin_turn("session", f.cwd(), "t2").unwrap());
    assert_eq!(calls, 1, "begin_turn should query active_turns only once");

    f.write("a.txt", "second turn\n");
    f.store.finish_turn("session", f.cwd(), "t2").unwrap();

    let diff = f.store.file_diff("session", f.cwd(), "a.txt").unwrap();
    assert_eq!(diff.original, "original\n");
    assert_eq!(diff.current, "second turn\n");
}

#[test]
fn legacy_store_bootstraps_active_index_on_first_query() {
    let f = Fixture::new();
    let secondary = f.dir.join("secondary");
    let secondary_cwd = secondary.to_str().unwrap();
    run_git(&f.repo, &["worktree", "add", "--detach", secondary_cwd]).unwrap();

    seed_completed_historical_sessions(&f.store, &f.repo, 50);

    // Active turn in primary checkout.
    f.store.begin_turn("active-root", f.cwd(), "r1").unwrap();
    // Multi-checkout session: completed in primary, active in secondary checkout.
    f.store
        .begin_turn("active-secondary", f.cwd(), "s1")
        .unwrap();
    f.store
        .finish_turn("active-secondary", f.cwd(), "s1")
        .unwrap();
    f.store
        .begin_turn("active-secondary", secondary_cwd, "s2")
        .unwrap();
    // Abandoned turn from an exited process.
    f.store.begin_turn("abandoned", f.cwd(), "a1").unwrap();
    let abandoned_dir = f.store.session_dir("abandoned");
    let mut abandoned = read_review(&abandoned_dir).unwrap().unwrap();
    abandoned
        .active
        .as_mut()
        .unwrap()
        .owner
        .as_mut()
        .unwrap()
        .launch = "exited".into();
    write_review(&abandoned_dir, &abandoned).unwrap();

    // Remove .active/ completely to simulate an existing legacy store layout.
    std::fs::remove_dir_all(f.store.active_dir()).unwrap();
    assert!(!f.store.active_dir().exists());

    let reopened = Store::new(f.dir.join("checkpoints"));
    let canonical_repo = std::fs::canonicalize(&f.repo).unwrap();
    let canonical_secondary = std::fs::canonicalize(&secondary).unwrap();

    // First query bootstraps .active/ and publishes a generation.
    let active_primary = reopened.active_turns(&canonical_repo, "probe").unwrap();
    assert!(reopened.active_initialized_path().exists());
    assert_eq!(active_primary.len(), 1);
    assert_eq!(active_primary[0].0, reopened.session_dir("active-root"));
    assert_eq!(active_marker_files(&reopened).len(), 2);

    // An older app may publish a review without touching the generation.
    // Every cold open must reconcile it, then use O(A) for subsequent queries.
    let legacy = reopened.session_dir("added-by-legacy");
    write_review(&legacy, &active_primary[0].1).unwrap();
    let reopened_again = Store::new(f.dir.join("checkpoints"));
    assert_eq!(
        reopened_again
            .active_turns(&canonical_repo, "probe")
            .unwrap()
            .len(),
        2
    );
    assert!(reopened_again
        .active_marker_path("added-by-legacy", &legacy)
        .exists());
    let (active_sec, reads) = capture_review_reads(|| {
        reopened_again
            .active_turns(&canonical_secondary, "probe")
            .unwrap()
    });
    assert_eq!(active_sec.len(), 1);
    let expected_sec_dir = reopened_again
        .review_dir("active-secondary", secondary_cwd)
        .unwrap();
    assert_eq!(active_sec[0].0, expected_sec_dir);
    assert_eq!(reads, vec![expected_sec_dir]);
}

#[test]
fn forget_removes_active_markers_for_session() {
    let f = Fixture::new();
    let secondary = f.dir.join("secondary");
    let secondary_cwd = secondary.to_str().unwrap();
    run_git(&f.repo, &["worktree", "add", "--detach", secondary_cwd]).unwrap();

    f.store.begin_turn("doomed", f.cwd(), "d1").unwrap();
    f.store.begin_turn("doomed", secondary_cwd, "d2").unwrap();
    f.store.begin_turn("survivor", f.cwd(), "s1").unwrap();
    assert_eq!(active_marker_files(&f.store).len(), 3);

    f.store.forget("doomed").unwrap();
    assert_eq!(active_marker_files(&f.store).len(), 1);

    let canonical_repo = std::fs::canonicalize(&f.repo).unwrap();
    let active = f.store.active_turns(&canonical_repo, "probe").unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].0, f.store.session_dir("survivor"));
}

#[test]
fn marker_damage_cannot_hide_a_live_writer_or_enable_restore() {
    let f = pending_with_writer();
    let dir = f.store.session_dir("live");
    let path = f.store.active_marker_path("live", &dir);
    let original = std::fs::read(&path).unwrap();
    for damage in 0..6 {
        let mut marker: ActiveTurnMarker = serde_json::from_slice(&original).unwrap();
        match damage {
            0 => std::fs::remove_file(&path).unwrap(),
            1 => std::fs::write(&path, "{").unwrap(),
            _ => {
                match damage {
                    2 => marker.owner.launch = "exited".into(),
                    3 => marker.cwd = "unrelated".into(),
                    4 => marker.session_id = "done".into(),
                    _ => marker.review_dir = f.store.session_dir("done"),
                }
                write_json(&path, &marker).unwrap();
            }
        }
        assert!(f.store.undo("done", f.cwd(), None).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        std::fs::remove_file(&path).unwrap();
        assert!(f
            .store
            .restore_before_turns("done", f.cwd(), &ids(&["d"]))
            .is_err());
        assert_eq!(
            std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
            "pending"
        );
    }
    std::fs::remove_file(&path).unwrap();
    f.store.begin_turn("peer", f.cwd(), "p").unwrap();
    for id in ["peer", "live"] {
        assert!(
            read_review(&f.store.session_dir(id))
                .unwrap()
                .unwrap()
                .active
                .unwrap()
                .shared
        );
    }
}

fn pending_with_writer() -> Fixture {
    let f = Fixture::new();
    f.store.begin_turn("done", f.cwd(), "d").unwrap();
    f.write("a.txt", "pending");
    f.store.finish_turn("done", f.cwd(), "d").unwrap();
    f.store.begin_turn("live", f.cwd(), "c").unwrap();
    f
}

#[test]
fn interrupted_publication_and_unwritable_index_fall_back_to_reviews() {
    let f = pending_with_writer();
    // Crash after review rename but before the new generation was published.
    std::fs::remove_file(f.store.active_initialized_path()).unwrap();
    std::fs::remove_dir_all(f.store.active_dir()).unwrap();
    std::fs::write(f.store.active_dir(), "blocked").unwrap();
    assert!(!f.store.status("done", f.cwd()).unwrap().files[0].undoable);
    assert!(f.store.undo("done", f.cwd(), None).is_err());
    assert!(!f.store.active_initialized_path().exists());
    f.store.begin_turn("another", f.cwd(), "a").unwrap();
    assert!(
        read_review(&f.store.session_dir("live"))
            .unwrap()
            .unwrap()
            .active
            .unwrap()
            .shared
    );
    std::fs::remove_file(f.store.active_dir()).unwrap();
    let peer = Store::new(f.store.root.clone());
    assert!(!peer.status("done", f.cwd()).unwrap().files[0].undoable);
    assert_eq!(active_marker_files(&peer).len(), 2);
    std::fs::write(peer.session_dir("live").join("turn-review.json"), "{").unwrap();
    std::fs::write(peer.active_initialized_path(), "broken").unwrap();
    assert!(!f.store.status("done", f.cwd()).unwrap().files[0].undoable);
    assert!(f.store.undo("done", f.cwd(), None).is_err());
    assert!(f
        .store
        .restore_before_turns("done", f.cwd(), &ids(&["d"]))
        .is_err());
    assert_eq!(
        std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
        "pending"
    );
}

#[test]
fn failed_marker_write_invalidates_other_stores_and_retries() {
    let f = Fixture::new();
    f.store.begin_turn("done", f.cwd(), "d").unwrap();
    f.write("a.txt", "pending");
    f.store.finish_turn("done", f.cwd(), "d").unwrap();
    let peer = Store::new(f.store.root.clone());
    assert!(peer.status("done", f.cwd()).unwrap().files[0].undoable);
    let marker = peer.active_marker_path("live", &peer.session_dir("live"));
    // Block the temporary file used by the atomic marker write.
    std::fs::create_dir(marker.with_extension("json.tmp")).unwrap();
    peer.begin_turn("live", f.cwd(), "c").unwrap();
    assert!(!peer.active_initialized_path().exists());
    assert!(f.store.undo("done", f.cwd(), None).is_err());
    std::fs::remove_dir(marker.with_extension("json.tmp")).unwrap();
    assert!(!f.store.status("done", f.cwd()).unwrap().files[0].undoable);
    assert!(marker.is_file());
    peer.finish_turn("live", f.cwd(), "c").unwrap();
    assert!(f.store.status("done", f.cwd()).unwrap().files[0].undoable);
    assert!(!marker.exists());
}

#[test]
fn failed_review_write_keeps_previous_writer_protected() {
    let f = pending_with_writer();
    let peer = f.store.session_dir("peer");
    std::fs::create_dir_all(peer.join("turn-review.json.tmp")).unwrap();
    assert!(f.store.begin_turn("peer", f.cwd(), "p").is_err());
    assert!(!f.store.active_initialized_path().exists());
    assert!(f.store.undo("done", f.cwd(), None).is_err());
    assert!(
        read_review(&f.store.session_dir("live"))
            .unwrap()
            .unwrap()
            .active
            .unwrap()
            .shared
    );
}

#[test]
fn simultaneous_stores_mark_both_writers_shared() {
    let f = Fixture::new();
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for id in ["first", "second"] {
            let store = Store::new(f.store.root.clone());
            let barrier = &barrier;
            let cwd = f.cwd();
            scope.spawn(move || {
                barrier.wait();
                store.begin_turn(id, cwd, id).unwrap();
            });
        }
    });
    for id in ["first", "second"] {
        assert!(
            read_review(&f.store.session_dir(id))
                .unwrap()
                .unwrap()
                .active
                .unwrap()
                .shared
        );
    }
}

#[test]
#[ignore = "manual timing comparison of active_turns with 1000 historical sessions"]
fn benchmark_active_turns_with_1000_historical_sessions() {
    let f = Fixture::new();
    f.store.begin_turn("session", f.cwd(), "t0").unwrap();
    f.write("a.txt", "pending edit\n");
    f.store.finish_turn("session", f.cwd(), "t0").unwrap();
    seed_completed_historical_sessions(&f.store, &f.repo, 1000);

    let canonical_repo = std::fs::canonicalize(&f.repo).unwrap();

    // Baseline: full-directory scan of all 1000 historical sessions (legacy behavior).
    let full_scan_start = std::time::Instant::now();
    let mut full_scan_reads = 0usize;
    for entry in std::fs::read_dir(&f.store.root).unwrap() {
        let entry = entry.unwrap();
        if !entry.file_type().unwrap().is_dir()
            || entry.file_name() == ACTIVE_DIR_NAME
            || entry.file_name() == "session"
        {
            continue;
        }
        for dir in review_dirs(entry.path()).unwrap() {
            if read_review(&dir).unwrap().is_some() {
                full_scan_reads += 1;
            }
        }
    }
    let full_scan_ms = full_scan_start.elapsed().as_secs_f64() * 1000.0;

    // Optimized: .active/ index lookup.
    let active_start = std::time::Instant::now();
    let (active, active_reads) =
        capture_review_reads(|| f.store.active_turns(&canonical_repo, "session").unwrap());
    let active_ms = active_start.elapsed().as_secs_f64() * 1000.0;
    assert!(active.is_empty());

    let status_start = std::time::Instant::now();
    let (status, status_reads) =
        capture_review_reads(|| f.store.status("session", f.cwd()).unwrap());
    let status_ms = status_start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(status.files.len(), 1);

    let begin_start = std::time::Instant::now();
    let (((), begin_active_calls), begin_reads) = capture_review_reads(|| {
        count_active_turns_calls(|| f.store.begin_turn("session", f.cwd(), "t1").unwrap())
    });
    let begin_ms = begin_start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(begin_active_calls, 1);

    eprintln!(
        "1000-history-sessions benchmark: legacy_full_scan={full_scan_ms:.2}ms ({full_scan_reads} reviews), active_turns={active_ms:.2}ms ({} reviews), status={status_ms:.2}ms ({} reviews), begin_turn={begin_ms:.2}ms ({} reviews, {begin_active_calls} active_turns call)",
        active_reads.len(),
        status_reads.len(),
        begin_reads.len()
    );
}

#[test]
fn forget_batch_deletes_loose_refs_in_constant_git_spawns_and_skips_turns_scan() {
    let f = Fixture::new();
    for i in 0..8 {
        let turn = format!("t{i}");
        f.store.begin_turn("target", f.cwd(), &turn).unwrap();
        f.write("a.txt", &format!("turn {i}\n"));
        f.store.finish_turn("target", f.cwd(), &turn).unwrap();
    }
    // Another session (including one whose id shares a prefix) must stay untouched.
    f.store.begin_turn("target_other", f.cwd(), "t0").unwrap();
    f.write("a.txt", "other session\n");
    f.store.finish_turn("target_other", f.cwd(), "t0").unwrap();

    // Corrupt a file in turns/ to prove the normal path uses turn-review.json
    // and never scans turns/*.json when review.repo is non-empty.
    std::fs::write(
        f.store
            .session_dir("target")
            .join("turns")
            .join("corrupt.json"),
        b"not valid json",
    )
    .unwrap();

    let (result, spawns) = count_git_spawns(|| f.store.forget("target"));
    result.unwrap();
    // Exactly 1 `for-each-ref` + 1 batched `update-ref -z --stdin` regardless of turn count.
    assert_eq!(spawns, 2, "expected constant 2 git spawns, got {spawns}");
    assert!(!f.store.session_dir("target").exists());
    assert!(
        run_git(&f.repo, &["for-each-ref", "refs/natsu/checkpoints/target/"])
            .unwrap()
            .is_empty()
    );
    assert!(!run_git(
        &f.repo,
        &["for-each-ref", "refs/natsu/checkpoints/target_other/"]
    )
    .unwrap()
    .is_empty());
}

#[test]
fn forget_batch_deletes_packed_refs_and_preserves_other_sessions() {
    let f = Fixture::new();
    for i in 0..6 {
        let turn = format!("t{i}");
        f.store.begin_turn("packed", f.cwd(), &turn).unwrap();
        f.write("a.txt", &format!("packed {i}\n"));
        f.store.finish_turn("packed", f.cwd(), &turn).unwrap();
    }
    f.store.begin_turn("survivor", f.cwd(), "t0").unwrap();
    f.write("a.txt", "survivor\n");
    f.store.finish_turn("survivor", f.cwd(), "t0").unwrap();

    run_git(&f.repo, &["pack-refs", "--all"]).unwrap();
    let survivor_before = run_git(
        &f.repo,
        &["for-each-ref", "refs/natsu/checkpoints/survivor/"],
    )
    .unwrap();
    assert!(!survivor_before.is_empty());

    let (result, spawns) = count_git_spawns(|| f.store.forget("packed"));
    result.unwrap();
    assert_eq!(spawns, 2, "expected constant 2 git spawns, got {spawns}");
    assert!(
        run_git(&f.repo, &["for-each-ref", "refs/natsu/checkpoints/packed/"])
            .unwrap()
            .is_empty()
    );
    let survivor_after = run_git(
        &f.repo,
        &["for-each-ref", "refs/natsu/checkpoints/survivor/"],
    )
    .unwrap();
    assert_eq!(survivor_after, survivor_before);
}

#[test]
fn forget_skips_update_ref_when_no_matching_refs_exist() {
    let f = Fixture::new();
    f.store.begin_turn("empty", f.cwd(), "t0").unwrap();
    f.store.finish_turn("empty", f.cwd(), "t0").unwrap();
    // Delete refs beforehand so forget finds zero matching refs.
    let refs = run_git(
        &f.repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/natsu/checkpoints/empty/",
        ],
    )
    .unwrap();
    for reference in String::from_utf8_lossy(&refs).lines() {
        run_git(&f.repo, &["update-ref", "-d", reference]).unwrap();
    }

    let (result, spawns) = count_git_spawns(|| f.store.forget("empty"));
    result.unwrap();
    // Only `for-each-ref` runs; `update-ref` is skipped when there are no refs to delete.
    assert_eq!(spawns, 1, "expected 1 git spawn, got {spawns}");
    assert!(!f.store.session_dir("empty").exists());
}

#[test]
fn forget_cleans_up_multiple_checkout_directories_and_repos() {
    let f = Fixture::new();
    let repo2 = f.dir.join("repo2");
    std::fs::create_dir_all(&repo2).unwrap();
    run_git(&repo2, &["init"]).unwrap();
    run_git(&repo2, &["config", "user.name", "Test"]).unwrap();
    run_git(&repo2, &["config", "user.email", "test@example.invalid"]).unwrap();
    std::fs::write(repo2.join("b.txt"), "initial\n").unwrap();
    run_git(&repo2, &["add", "."]).unwrap();
    run_git(&repo2, &["commit", "-m", "initial"]).unwrap();
    let cwd2 = repo2.to_str().unwrap();

    // Record turns in two distinct repos under the same session (primary dir + checkouts/<hash>).
    f.store.begin_turn("multi", f.cwd(), "t1").unwrap();
    f.write("a.txt", "repo1 edit\n");
    f.store.finish_turn("multi", f.cwd(), "t1").unwrap();

    f.store.begin_turn("multi", cwd2, "t2").unwrap();
    std::fs::write(repo2.join("b.txt"), "repo2 edit\n").unwrap();
    f.store.finish_turn("multi", cwd2, "t2").unwrap();

    // Concurrent session in both repos must remain intact.
    f.store.begin_turn("other", f.cwd(), "o1").unwrap();
    f.store.finish_turn("other", f.cwd(), "o1").unwrap();
    f.store.begin_turn("other", cwd2, "o2").unwrap();
    f.store.finish_turn("other", cwd2, "o2").unwrap();

    let (result, spawns) = count_git_spawns(|| f.store.forget("multi"));
    result.unwrap();
    // 2 repos * (1 for-each-ref + 1 batched update-ref) = 4 spawns.
    assert_eq!(
        spawns, 4,
        "expected 4 git spawns across 2 repos, got {spawns}"
    );
    assert!(!f.store.session_dir("multi").exists());
    for repo in [&f.repo, &repo2] {
        assert!(
            run_git(repo, &["for-each-ref", "refs/natsu/checkpoints/multi/"])
                .unwrap()
                .is_empty()
        );
        assert!(
            !run_git(repo, &["for-each-ref", "refs/natsu/checkpoints/other/"])
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn forget_falls_back_to_turns_scan_when_turn_review_is_missing_or_repo_empty() {
    for mode in ["missing", "empty_repo"] {
        let f = Fixture::new();
        f.store.begin_turn("legacy", f.cwd(), "t1").unwrap();
        f.write("a.txt", "turn1\n");
        f.store.finish_turn("legacy", f.cwd(), "t1").unwrap();
        f.store.begin_turn("legacy", f.cwd(), "t2").unwrap();
        f.write("a.txt", "turn2\n");
        f.store.finish_turn("legacy", f.cwd(), "t2").unwrap();

        f.store.begin_turn("keep", f.cwd(), "k1").unwrap();
        f.store.finish_turn("keep", f.cwd(), "k1").unwrap();

        let review_path = f.store.session_dir("legacy").join("turn-review.json");
        if mode == "missing" {
            std::fs::remove_file(&review_path).unwrap();
        } else {
            let mut review = read_review(&f.store.session_dir("legacy"))
                .unwrap()
                .unwrap();
            review.repo.clear();
            write_review(&f.store.session_dir("legacy"), &review).unwrap();
        }

        let (result, spawns) = count_git_spawns(|| f.store.forget("legacy"));
        result.unwrap();
        assert_eq!(
            spawns, 2,
            "mode={mode}: expected 2 git spawns, got {spawns}"
        );
        assert!(!f.store.session_dir("legacy").exists());
        assert!(
            run_git(&f.repo, &["for-each-ref", "refs/natsu/checkpoints/legacy/"])
                .unwrap()
                .is_empty()
        );
        assert!(
            !run_git(&f.repo, &["for-each-ref", "refs/natsu/checkpoints/keep/"])
                .unwrap()
                .is_empty()
        );
    }
}
