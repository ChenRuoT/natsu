//! Deletes the worktree and branch of a merged pull request once the user
//! confirmed it in the Inbox (`inbox::cleanup`).
use super::*;
use crate::inbox::cleanup::Request;
use natsu_core::files::is_equal_or_inside;
use natsu_core::merged_worktree::{Refused, delete_branch, verify};
use std::path::Path;

impl Shell {
    pub(super) fn clean_up_merged_worktree(&mut self, request: Request, cx: &mut Context<Self>) {
        let path = request.shown.path.clone();
        if self
            .terminals
            .values()
            .flatten()
            .any(|t| is_equal_or_inside(&t.read(cx).cwd, &path))
        {
            let error = tr("Close the terminals using this worktree first.");
            return self.finish_merged_worktree(Err(Refused::Git(error.into())), cx);
        }
        let busy = self.session_summaries.keys().any(|id| {
            is_equal_or_inside(self.session_working_copy(*id, cx), &path)
                && self.sessions.get(id).is_some_and(|v| v.read(cx).busy)
        });
        if busy {
            let error = tr("Stop the running sessions using this worktree first.");
            return self.finish_merged_worktree(Err(Refused::Git(error.into())), cx);
        }
        // From here until Git is done no process starts inside it.
        let Ok(reservation) = natsu_core::worktree_management::reserve_removal(Path::new(&path))
        else {
            let error = tr(
                "This working copy is starting a process or being deleted. Try again when it finishes.",
            );
            return self.finish_merged_worktree(Err(Refused::Git(error.into())), cx);
        };
        let pending = self.group_writes.take();
        let store = self.store.clone();
        let archive = request.archive;
        cx.spawn(async move |this, cx| {
            if let Some(task) = pending {
                task.await;
            }
            let work = cx.background_executor().spawn(async move {
                let _removal = reservation;
                let shown = &request.shown;
                verify(shown, request.confirmed)?;
                let main = shown.main.to_string_lossy().into_owned();
                // Detach the sessions behind a journal before Git runs, as
                // for a removal from Settings.
                let detached = locked(&store)
                    .and_then(|store| store.begin_worktree_removal(&shown.path, &main))
                    .map_err(Refused::Git)?;
                if let Err(error) =
                    natsu_core::worktree_management::remove(&shown.main, Path::new(&shown.path))
                {
                    let restored = locked(&store)
                        .and_then(|store| store.finish_worktree_removal(&shown.path, true));
                    return Err(Refused::Git(match restored {
                        Ok(()) => error,
                        Err(restore) => format!(
                            "{error}. Sessions remain detached until recovery on restart: {restore}"
                        ),
                    }));
                }
                if let Err(error) = locked(&store)
                    .and_then(|store| store.finish_worktree_removal(&shown.path, false))
                {
                    eprintln!(
                        "Worktree removed; its recovery journal is cleared on the next launch: {error}"
                    );
                }
                Ok((detached, delete_branch(shown).err()))
            });
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let result = result.map(|(detached, branch_error)| {
                    // Only the sessions that were in this worktree. Others
                    // about the same pull request may be running elsewhere.
                    let ids: Vec<i64> = detached.iter().map(|(summary, _)| summary.id).collect();
                    for (summary, settings) in detached {
                        this.session_summaries.insert(summary.id, summary.clone());
                        this.session_worktrees
                            .insert(summary.id, settings.worktree_cwd.clone());
                        if let Some(view) = this.sessions.get(&summary.id) {
                            view.update(cx, |v, cx| v.worktree_deleted(summary, settings, cx));
                        }
                    }
                    this.worktree_focus
                        .retain(|_, focus| !is_equal_or_inside(&focus.path, &path));
                    for id in ids.into_iter().filter(|_| archive) {
                        if !this.deleting.contains(&id)
                            && !this.session_metadata(id, cx).summary.archived
                        {
                            this.set_session_archived(id, true, archive::Feedback::Silent, cx);
                        }
                    }
                    branch_error
                });
                this.finish_merged_worktree(result, cx);
            });
        })
        .detach();
    }

    fn finish_merged_worktree(
        &mut self,
        result: Result<Option<String>, Refused>,
        cx: &mut Context<Self>,
    ) {
        if let Some(inbox) = &self.inbox {
            inbox.update(cx, |inbox, cx| inbox.finish_cleanup(result, cx));
        }
        self.sync_git(cx);
        self.sync_settings(cx);
        self.invalidate_chrome(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::tests::window;
    use gpui::TestAppContext;
    use natsu_core::merged_worktree::{Confirmed, MergedPr, find};

    fn git(cwd: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(cwd)
            .args(args)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}: {error}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    #[gpui::test]
    fn cleanup_archives_only_the_sessions_of_the_deleted_worktree(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!(
            "natsu-merged-worktree-{}",
            natsu_core::mono::new_id()
        ));
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.email", "test@example.invalid"]);
        git(&repo, &["config", "user.name", "Test"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        std::fs::write(repo.join("README.md"), "hello\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "Initial"]);
        for name in ["fix", "other"] {
            let tree = dir.join(name);
            git(
                &repo,
                &["worktree", "add", "-b", name, tree.to_str().unwrap()],
            );
        }
        let tree = dir.join("fix");
        std::fs::write(tree.join("fix.txt"), "").unwrap();
        git(&tree, &["add", "."]);
        git(&tree, &["commit", "-m", "Fix"]);
        let head = git(&tree, &["rev-parse", "HEAD"]);
        let pr = MergedPr {
            number: 7,
            repo: "team/app".into(),
            head_repo: "team/app".into(),
            branch: "fix".into(),
            base: "main".into(),
            commits: vec![head.clone()],
            head,
        };
        std::fs::write(tree.join("draft.txt"), "").unwrap();
        let shown = find(&repo, &pr).unwrap().unwrap();
        assert_eq!(shown.changes, ["draft.txt"]);

        let (window, _, _) = window(cx);
        let ids = window
            .update(cx, |shell, _, _| {
                let store = shell.store.clone();
                let db = locked(&store).unwrap();
                ["fix", "other"].map(|name| {
                    let summary = db.create("codex", repo.to_str().unwrap()).unwrap();
                    // As Git writes it, which the app saves too.
                    let trees = natsu_core::git::worktrees(&repo).unwrap();
                    let tree = trees.iter().find(|t| t.branch.as_deref() == Some(name));
                    let path = tree.unwrap().path.clone();
                    let settings = natsu_core::agent::Settings {
                        worktree_cwd: Some(path.clone()),
                        ..Default::default()
                    };
                    db.save_agent_settings(summary.id, &settings).unwrap();
                    let id = summary.id;
                    shell.session_summaries.insert(id, summary);
                    shell.session_worktrees.insert(id, Some(path));
                    id
                })
            })
            .unwrap();
        let clean_up = |confirmed: Confirmed, cx: &mut TestAppContext| {
            let request = Request {
                shown: shown.clone(),
                confirmed,
                archive: true,
            };
            window
                .update(cx, |shell, _, cx| {
                    shell.clean_up_merged_worktree(request, cx)
                })
                .unwrap();
            cx.run_until_parked();
        };
        // The core checks the confirmation again, whatever the dialog sent.
        clean_up(Confirmed::default(), cx);
        assert!(tree.join("draft.txt").is_file());
        assert_ne!(git(&repo, &["branch", "--list", "fix"]), "");

        let changes = Confirmed {
            changes: true,
            commits: false,
        };
        clean_up(changes, cx);
        assert!(!tree.exists());
        assert_eq!(git(&repo, &["branch", "--list", "fix"]), "");
        assert!(dir.join("other").is_dir());
        let archived = window
            .update(cx, |shell, _, _| {
                let sessions = locked(&shell.store).unwrap().sessions().unwrap();
                ids.map(|id| sessions.iter().any(|s| s.id == id && s.archived))
            })
            .unwrap();
        assert_eq!(archived, [true, false]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
