//! An isolated worker's checkout belongs to that worker alone, so everything
//! that differs from the state it was seeded with is the worker's change,
//! whichever tool or shell command made it. `sync_worker` records that whole
//! difference; integration and cleanup then verify it as before.
use super::turn::run_git;
use super::*;

/// The file as a checkout of HEAD would write it, as the "before" state of a
/// path that was clean when the worker started.
fn snapshot_head_file(dir: &Path, root: &Path, relative: &str) -> Result<SnapshotKind, String> {
    let blob = state_blob_path(&dir.join("files"), relative)?;
    if let Some(parent) = blob.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // A stale blob would keep its old permissions.
    let _ = std::fs::remove_file(&blob);
    let entry = run_git(root, &["ls-tree", "-z", "HEAD", "--", relative]).unwrap_or_default();
    let entry = String::from_utf8_lossy(&entry);
    let Some(mode) = entry.split_whitespace().next() else {
        std::fs::write(&blob, []).map_err(|e| e.to_string())?;
        return Ok(SnapshotKind::Missing);
    };
    // Symbolic links and submodules cannot be checkpointed.
    if mode != "100644" && mode != "100755" {
        return Ok(SnapshotKind::Skipped);
    }
    let object = format!("HEAD:{relative}");
    let size = run_git(root, &["cat-file", "-s", &object])?;
    if String::from_utf8_lossy(&size)
        .trim()
        .parse::<u64>()
        .map_or(true, |size| size > MAX_TEXT_FILE_BYTES)
    {
        return Ok(SnapshotKind::Skipped);
    }
    // --filters applies the line-ending and smudge conversions of a checkout,
    // so the snapshot matches the bytes in the lead's working tree.
    let bytes = run_git(root, &["cat-file", "--filters", &object])?;
    std::fs::write(&blob, bytes).map_err(|e| e.to_string())?;
    if mode == "100755" {
        // As Git does: executable for whoever may read it.
        if let Some(current) = file_mode(&blob) {
            set_file_mode(&blob, Some(current | ((current & 0o444) >> 2)))?;
        }
    }
    Ok(SnapshotKind::Contents)
}

/// Whether Git sees the lead's file as HEAD has it. A clean file need not
/// match a fresh checkout byte for byte: its line endings may predate the
/// repository's conversion settings.
pub(super) fn unchanged_since_head(root: &Path, relative: &str) -> bool {
    in_head(root, relative) && run_git(root, &["diff", "--quiet", "HEAD", "--", relative]).is_ok()
}

impl CheckpointStore {
    /// Record the worker's checkout as it is now. Returns the absolute paths
    /// that differ from the state the worker started with.
    pub(super) fn sync_worker(&self, session_id: &str, cwd: &str) -> Result<Vec<String>, String> {
        let mut manifest = self
            .load_matching(session_id, cwd)?
            .ok_or("This worker has no recoverable change checkpoint")?;
        let root = project_root(cwd)?;
        ensure_worker_head_unchanged(&manifest, &root, None)?;
        let dir = self.session_dir(session_id);

        let mut paths: BTreeSet<String> = manifest.files.keys().cloned().collect();
        paths.extend(manifest.touched.iter().cloned());
        for file in git_diff_files_for(&root).files {
            paths.insert(resolve_repo_path(&root, &file.relative)?);
        }
        if paths.len() > MAX_SNAPSHOT_FILES {
            return Err(format!(
                "This worker changed more than {MAX_SNAPSHOT_FILES} files, too many to integrate safely. The worker worktree was kept."
            ));
        }

        let mut changed = Vec::new();
        for relative in paths {
            let known = manifest.files.get(&relative).copied();
            let before = match known {
                Some(kind) => kind,
                None => {
                    let kind = snapshot_head_file(&dir, &root, &relative)?;
                    manifest.files.insert(relative.clone(), kind);
                    manifest.from_head.insert(relative.clone());
                    kind
                }
            };
            let before_state = stored_snapshot(&dir, &relative, before, false);
            let current = worktree_snapshot(&root, &relative);
            // A path Git reports as changed is the worker's even when its
            // contents cannot be compared.
            let differs =
                current != before_state || (known.is_none() && current.0 == FileState::Skipped);
            if !differs && !manifest.touched.contains(&relative) {
                continue;
            }
            let after = snapshot_after_file(&dir, &root, &relative)?;
            manifest.after.insert(relative.clone(), after);
            manifest.touched.insert(relative.clone());
            manifest.prepared.insert(relative.clone());
            if in_head(&root, &relative) {
                manifest.tracked.insert(relative.clone());
            }
            if differs {
                changed.push(path_to_js(&root.join(&relative)));
            }
        }
        // Nobody else writes here, so no edit is foreign to the worker.
        manifest.diverged.clear();
        write_manifest(&dir, &manifest)?;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{git, init_git_commit, store, tmp, Tmp};
    use super::*;

    /// A lead checkout and a worker checkout at the same commit, both holding
    /// the lead's uncommitted `seeded.txt`.
    fn pair(name: &str) -> Option<(Tmp, Tmp)> {
        let worker = tmp(&format!("{name}-worker"));
        let lead = tmp(&format!("{name}-lead"));
        if !init_git_commit(&worker.0, &[("a.txt", "head\n"), ("b.txt", "head\n")]) {
            return None;
        }
        let from = worker.0.to_string_lossy().into_owned();
        let to = lead.0.to_string_lossy().into_owned();
        if !git(
            &worker.0,
            &["clone", "-c", "core.autocrlf=false", &from, &to],
        ) {
            return None;
        }
        for dir in [&worker.0, &lead.0] {
            std::fs::write(dir.join("seeded.txt"), "lead draft\n").unwrap();
        }
        Some((worker, lead))
    }

    #[test]
    fn a_worker_checkout_integrates_whatever_made_the_change() {
        let Some((worker, lead)) = pair("sync-apply") else {
            return;
        };
        let from = worker.0.to_string_lossy().into_owned();
        let to = lead.0.to_string_lossy().into_owned();
        let (_root, store) = store();
        store.ensure("w", &from).unwrap();
        assert!(store.sync_worker("w", &from).unwrap().is_empty());
        assert!(store.cleanup_safe("w", &from).unwrap());

        // No tool event reported any of these.
        std::fs::write(worker.0.join("a.txt"), "worker\n").unwrap();
        std::fs::remove_file(worker.0.join("b.txt")).unwrap();
        std::fs::write(worker.0.join("new.txt"), "new\n").unwrap();
        std::fs::write(worker.0.join("seeded.txt"), "worker draft\n").unwrap();

        let mut changed = store.sync_worker("w", &from).unwrap();
        changed.sort();
        let names: Vec<_> = changed
            .iter()
            .map(|path| path.rsplit('/').next().unwrap())
            .collect();
        assert_eq!(names, ["a.txt", "b.txt", "new.txt", "seeded.txt"]);
        assert!(!store.cleanup_safe("w", &from).unwrap());

        let applied = store.apply("w", &from, &to).unwrap();
        assert_eq!(applied.files, ["a.txt", "b.txt", "new.txt", "seeded.txt"]);
        assert_eq!(
            std::fs::read_to_string(lead.0.join("a.txt")).unwrap(),
            "worker\n"
        );
        assert!(!lead.0.join("b.txt").exists());
        assert_eq!(
            std::fs::read_to_string(lead.0.join("new.txt")).unwrap(),
            "new\n"
        );
        assert_eq!(
            std::fs::read_to_string(lead.0.join("seeded.txt")).unwrap(),
            "worker draft\n"
        );
    }

    #[test]
    fn a_later_sync_follows_the_checkout_and_a_reverted_file_is_no_change() {
        let Some((worker, lead)) = pair("sync-again") else {
            return;
        };
        let from = worker.0.to_string_lossy().into_owned();
        let to = lead.0.to_string_lossy().into_owned();
        let (_root, store) = store();
        store.ensure("w", &from).unwrap();
        std::fs::write(worker.0.join("a.txt"), "first\n").unwrap();
        std::fs::write(worker.0.join("b.txt"), "stray\n").unwrap();
        assert_eq!(store.sync_worker("w", &from).unwrap().len(), 2);

        std::fs::write(worker.0.join("a.txt"), "second\n").unwrap();
        std::fs::write(worker.0.join("b.txt"), "head\n").unwrap();
        let changed = store.sync_worker("w", &from).unwrap();
        assert_eq!(changed.len(), 1);
        assert!(changed[0].ends_with("/a.txt"));

        assert_eq!(store.apply("w", &from, &to).unwrap().files, ["a.txt"]);
        assert_eq!(
            std::fs::read_to_string(lead.0.join("a.txt")).unwrap(),
            "second\n"
        );
        assert_eq!(
            std::fs::read_to_string(lead.0.join("b.txt")).unwrap(),
            "head\n"
        );
    }

    #[test]
    fn integration_still_refuses_a_file_the_lead_changed_or_an_unsynced_edit() {
        let Some((worker, lead)) = pair("sync-conflict") else {
            return;
        };
        let from = worker.0.to_string_lossy().into_owned();
        let to = lead.0.to_string_lossy().into_owned();
        let (_root, store) = store();
        assert!(store
            .sync_worker("w", &from)
            .unwrap_err()
            .contains("no recoverable change checkpoint"));
        store.ensure("w", &from).unwrap();
        std::fs::write(worker.0.join("a.txt"), "worker\n").unwrap();
        store.sync_worker("w", &from).unwrap();

        std::fs::write(worker.0.join("a.txt"), "after the sync\n").unwrap();
        assert!(store
            .apply("w", &from, &to)
            .unwrap_err()
            .contains("changed after the worker checkpoint"));

        store.sync_worker("w", &from).unwrap();
        std::fs::write(lead.0.join("a.txt"), "lead\n").unwrap();
        assert!(store
            .apply("w", &from, &to)
            .unwrap_err()
            .contains("lead checkout changed"));
        assert_eq!(
            std::fs::read_to_string(lead.0.join("a.txt")).unwrap(),
            "lead\n"
        );
    }

    /// The path a swarm member takes in the app: a seeded worktree of the
    /// lead's checkout, a checkpoint, changes nobody reported, and a merge.
    #[test]
    fn a_seeded_agent_worktree_merges_back_into_the_lead_checkout() {
        let lead = tmp("seeded-lead");
        if !init_git_commit(&lead.0, &[("a.txt", "head\n"), ("b.txt", "head\n")]) {
            return;
        }
        // The lead's own uncommitted work travels into the member's checkout.
        std::fs::write(lead.0.join("b.txt"), "lead draft\n").unwrap();
        std::fs::write(lead.0.join("notes.txt"), "lead notes\n").unwrap();
        let tree = crate::worktrees::create_seeded(&lead.0, "natsu/swarm-writer-abc123").unwrap();
        let checkout = PathBuf::from(&tree.path);
        let _cleanup = Tmp(checkout.parent().unwrap().to_path_buf());
        let to = lead.0.to_string_lossy().into_owned();
        let (_root, store) = store();
        store.ensure("w", &tree.path).unwrap();
        assert!(store.sync_worker("w", &tree.path).unwrap().is_empty());
        assert!(store.cleanup_safe("w", &tree.path).unwrap());

        std::fs::write(checkout.join("hello.txt"), "hello from swarm\n").unwrap();
        std::fs::write(checkout.join("a.txt"), "member\n").unwrap();
        let changed = store.sync_worker("w", &tree.path).unwrap();
        assert_eq!(changed.len(), 2, "{changed:?}");

        let applied = store.apply("w", &tree.path, &to).unwrap();
        assert_eq!(applied.files, ["a.txt", "hello.txt"]);
        assert_eq!(
            std::fs::read_to_string(lead.0.join("hello.txt")).unwrap(),
            "hello from swarm\n"
        );
        assert_eq!(
            std::fs::read_to_string(lead.0.join("a.txt")).unwrap(),
            "member\n"
        );
        assert_eq!(
            std::fs::read_to_string(lead.0.join("b.txt")).unwrap(),
            "lead draft\n"
        );
    }

    #[test]
    fn a_clean_lead_file_with_other_line_endings_still_takes_the_change() {
        let Some((worker, lead)) = pair("sync-eol") else {
            return;
        };
        let from = worker.0.to_string_lossy().into_owned();
        let to = lead.0.to_string_lossy().into_owned();
        // Git reports the lead's file clean although its bytes differ from a
        // checkout, as under core.autocrlf.
        assert!(git(&lead.0, &["config", "core.autocrlf", "true"]));
        std::fs::write(lead.0.join("a.txt"), "head\r\n").unwrap();
        assert!(unchanged_since_head(&lead.0, "a.txt"));
        let (_root, store) = store();
        store.ensure("w", &from).unwrap();
        std::fs::write(worker.0.join("a.txt"), "worker\n").unwrap();
        store.sync_worker("w", &from).unwrap();
        assert_eq!(store.apply("w", &from, &to).unwrap().files, ["a.txt"]);
        assert_eq!(
            std::fs::read_to_string(lead.0.join("a.txt")).unwrap(),
            "worker\n"
        );
    }

    #[test]
    fn integrates_cleanly_after_lead_commits_and_three_way_merges_non_overlapping_edits() {
        let lead = tmp("three-way-lead");
        let base_lines = "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\n";
        if !init_git_commit(&lead.0, &[("shared.txt", base_lines), ("keep.txt", "ok\n")]) {
            return;
        }
        let tree = crate::worktrees::create_seeded(&lead.0, "natsu/swarm-3way-test").unwrap();
        let checkout = PathBuf::from(&tree.path);
        let _cleanup = Tmp(checkout.parent().unwrap().to_path_buf());
        let to = lead.0.to_string_lossy().into_owned();
        let (_root, store) = store();
        store.ensure("w", &tree.path).unwrap();

        // Worker edits the bottom of shared.txt and adds a new file.
        std::fs::write(
            checkout.join("shared.txt"),
            "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7 worker\n",
        )
        .unwrap();
        std::fs::write(checkout.join("added.txt"), "from worker\n").unwrap();
        store.sync_worker("w", &tree.path).unwrap();

        // Meanwhile, the user commits an unrelated file in the lead checkout (moving
        // lead HEAD!) and edits the top of shared.txt.
        std::fs::write(lead.0.join("lead-only.txt"), "committed on lead\n").unwrap();
        assert!(git(&lead.0, &["add", "lead-only.txt"]));
        assert!(git(
            &lead.0,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-m",
                "lead moves forward",
            ]
        ));
        std::fs::write(
            lead.0.join("shared.txt"),
            "line 1 lead\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\n",
        )
        .unwrap();

        let applied = store.apply("w", &tree.path, &to).unwrap();
        assert_eq!(applied.files, ["added.txt", "shared.txt"]);
        assert_eq!(applied.merged, ["shared.txt"]);
        assert_eq!(applied.already_applied, 0);
        assert_eq!(
            std::fs::read_to_string(lead.0.join("shared.txt")).unwrap(),
            "line 1 lead\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7 worker\n"
        );
        assert_eq!(
            std::fs::read_to_string(lead.0.join("added.txt")).unwrap(),
            "from worker\n"
        );
        assert_eq!(
            std::fs::read_to_string(lead.0.join("lead-only.txt")).unwrap(),
            "committed on lead\n"
        );

        // Retrying apply (as cleanupWorker does) is idempotent even after a 3-way merge.
        let retried = store.apply("w", &tree.path, &to).unwrap();
        assert_eq!(retried.already_applied, 2);
        assert!(retried.merged.is_empty());
    }

    #[test]
    fn refuses_conflicting_lines_atomically_and_rejects_worker_head_movement() {
        let Some((worker, lead)) = pair("conflict-and-head") else {
            return;
        };
        let from = worker.0.to_string_lossy().into_owned();
        let to = lead.0.to_string_lossy().into_owned();
        let (_root, store) = store();
        store.ensure("w", &from).unwrap();

        std::fs::write(worker.0.join("a.txt"), "worker line\n").unwrap();
        std::fs::write(worker.0.join("b.txt"), "worker clean\n").unwrap();
        store.sync_worker("w", &from).unwrap();

        // Lead edits the same line of a.txt -> real conflict; b.txt must stay untouched.
        std::fs::write(lead.0.join("a.txt"), "lead conflicting line\n").unwrap();
        let err = store.apply("w", &from, &to).unwrap_err();
        assert!(err.contains("lead checkout changed"));
        assert!(err.contains("conflicting lines"));
        assert_eq!(
            std::fs::read_to_string(lead.0.join("b.txt")).unwrap(),
            "head\n"
        );

        // If the worker itself commits (moving worker HEAD), sync/apply/cleanup all refuse.
        assert!(git(&worker.0, &["add", "a.txt"]));
        assert!(git(
            &worker.0,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-m",
                "worker disobeyed",
            ]
        ));
        assert!(store
            .sync_worker("w", &from)
            .unwrap_err()
            .contains("worker branch moved"));
        assert!(store
            .apply("w", &from, &to)
            .unwrap_err()
            .contains("worker branch moved"));
        assert!(!store.cleanup_safe("w", &from).unwrap());
    }
}
