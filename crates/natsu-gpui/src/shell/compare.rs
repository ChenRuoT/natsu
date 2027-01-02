//! Native multi-model parallel fan-out and isolated Git worktree comparison.
use super::*;
use natsu_core::files::{is_equal_or_inside, path_key};
use natsu_core::scm::DiffStats;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

#[derive(Clone, Debug)]
pub(super) struct CompareFailure {
    pub kind: Kind,
    pub model: Option<String>,
    pub error: String,
}

#[derive(Default)]
pub(super) struct CompareState {
    /// Session ID -> compare_group_id (persisted via `Settings.compare_group_id`).
    pub groups: HashMap<i64, String>,
    /// Cached `natsu_core::scm::diff_stats` per worktree directory.
    pub diff_stats: HashMap<String, Option<DiffStats>>,
    /// Worktree paths currently refreshing diff stats.
    pub diff_loading: HashSet<String>,
    /// Sibling targets that failed to spawn during fan-out, keyed by `compare_group_id`.
    pub failures: HashMap<String, Vec<CompareFailure>>,
    /// Compare groups currently running "keep winner & clean up others".
    pub cleaning: HashSet<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CompareMemberStatus {
    Running,
    Completed,
    Failed,
}

impl Shell {
    /// Rebuilds or updates sidebar compare folders from `self.compare.groups`
    /// so compare groups recover cleanly after an application restart.
    pub(super) fn reconcile_compare_groups(&mut self) {
        let mut by_project_group: BTreeMap<(String, String), Vec<i64>> = BTreeMap::new();
        for (&id, group_id) in &self.compare.groups {
            if let Some(summary) = self.session_summaries.get(&id) {
                by_project_group
                    .entry((summary.cwd.clone(), group_id.clone()))
                    .or_default()
                    .push(id);
            }
        }
        for ((project, group_id), mut ids) in by_project_group {
            ids.sort_unstable();
            let has_failures = self
                .compare
                .failures
                .get(&group_id)
                .is_some_and(|list| !list.is_empty());
            let already_folder = self
                .groups
                .get(&project)
                .is_some_and(|g| g.folder(&group_id).is_some());
            if ids.len() < 2 && !has_failures && !already_folder {
                continue;
            }
            let total = ids.len() + self.compare.failures.get(&group_id).map_or(0, Vec::len);
            let name = tr_fmt("Compare · {count} models", &[("count", &total)]);
            let groups = self.groups.entry(project).or_default();
            groups.ensure_compare_folder(&group_id, name, &ids);
        }
    }

    pub(super) fn compare_group_members(&self, group_id: &str) -> Vec<i64> {
        let mut ids: Vec<i64> = self
            .compare
            .groups
            .iter()
            .filter(|(id, gid)| gid.as_str() == group_id && self.session_summaries.contains_key(id))
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        ids
    }

    pub(super) fn is_compare_member(&self, id: i64) -> bool {
        self.compare.groups.contains_key(&id)
    }

    pub(super) fn compare_member_status(&self, id: i64, cx: &App) -> CompareMemberStatus {
        if let Some(view) = self.sessions.get(&id) {
            let chat = view.read(cx);
            if chat.busy {
                return CompareMemberStatus::Running;
            }
            if chat.turn_failed() {
                return CompareMemberStatus::Failed;
            }
            return CompareMemberStatus::Completed;
        }
        if self.busy_sessions.contains(&id) {
            CompareMemberStatus::Running
        } else {
            CompareMemberStatus::Completed
        }
    }

    pub(super) fn compare_member_diff_stats(&self, id: i64) -> Option<DiffStats> {
        let wt = self.session_worktrees.get(&id).and_then(|p| p.as_deref())?;
        self.compare.diff_stats.get(wt).cloned().flatten()
    }

    pub(super) fn refresh_compare_diff_stats(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.compare.groups.contains_key(&id) {
            return;
        }
        let Some(wt) = self
            .session_worktrees
            .get(&id)
            .and_then(|p| p.as_ref())
            .cloned()
        else {
            return;
        };
        if !self.compare.diff_loading.insert(wt.clone()) {
            return;
        }
        let path_for_bg = wt.clone();
        let work = cx
            .background_executor()
            .spawn(async move { natsu_core::scm::diff_stats(Path::new(&path_for_bg)).ok() });
        cx.spawn(async move |this, cx| {
            let stats = work.await;
            let _ = this.update(cx, |this, cx| {
                this.compare.diff_loading.remove(&wt);
                this.compare.diff_stats.insert(wt, stats);
                this.invalidate_chrome(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Handles a `CompareFanoutRequest` emitted by a blank local Git session on
    /// first-turn submission, concurrently creating sibling sessions in isolated
    /// worktrees sharing `worktree_base` and `compare_group_id`.
    pub(super) fn handle_compare_fanout(
        &mut self,
        request: crate::conversation::CompareFanoutRequest,
        cx: &mut Context<Self>,
    ) {
        let group_id = request.compare_group_id.clone();
        let project = request.cwd.clone();
        let targets: Vec<(Kind, Option<String>)> = request
            .targets
            .into_iter()
            .take(crate::pickers::MAX_COMPARE_MODELS.saturating_sub(1))
            .collect();
        if targets.is_empty() {
            return;
        }
        self.compare
            .groups
            .insert(request.source_session_id, group_id.clone());
        let total = targets.len() + 1;
        let folder_name = tr_fmt("Compare · {count} models", &[("count", &total)]);
        {
            let groups = self.groups.entry(project.clone()).or_default();
            groups.ensure_compare_folder(
                &group_id,
                folder_name.clone(),
                &[request.source_session_id],
            );
            let groups_to_save = groups.clone();
            let project_to_save = project.clone();
            self.store_write("save compare group", cx, move |store| {
                store.save_groups(&project_to_save, &groups_to_save)
            });
        }
        self.invalidate_chrome(cx);
        cx.notify();

        for (kind, model) in targets {
            let store = self.store.clone();
            let cwd = project.clone();
            let group_id = group_id.clone();
            let folder_name = folder_name.clone();
            let worktree_base = request.worktree_base.clone();
            let prompt = request.prompt.clone();
            let prepared_prompt = request.prepared_prompt.clone();
            let attachments = request.attachments.clone();
            let access = request.access;
            let choice = new_chat_choice::NewChatChoice {
                kind,
                model: model.clone(),
            };
            let defaults = session_loading::NewSessionDefaults::read(choice, &cwd, cx);
            let model_for_err = model.clone();
            let work = cx.background_executor().spawn({
                let cwd = cwd.clone();
                let group_id = group_id.clone();
                let worktree_base = worktree_base.clone();
                async move {
                    let db = locked(&store)?;
                    let (summary, mut settings) =
                        defaults.create_for_editor(&db, &cwd, None, false)?;
                    settings.new_worktree = true;
                    settings.worktree_cwd = None;
                    settings.worktree_base = worktree_base;
                    settings.compare_group_id = Some(group_id);
                    settings.access = access;
                    if let Some(model) = model {
                        settings.model = Some(model);
                    }
                    db.save_agent_settings(summary.id, &settings)?;
                    Ok::<_, String>((summary, settings))
                }
            });
            cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    match result {
                        Ok((summary, settings)) => {
                            let id = summary.id;
                            this.add(summary, cx);
                            this.compare.groups.insert(id, group_id.clone());
                            let groups = this.groups.entry(cwd.clone()).or_default();
                            groups.ensure_compare_folder(&group_id, folder_name, &[id]);
                            let groups_to_save = groups.clone();
                            let project_to_save = cwd.clone();
                            this.store_write("save compare group", cx, move |store| {
                                store.save_groups(&project_to_save, &groups_to_save)
                            });
                            if let Some(view) = this.sessions.get(&id).cloned() {
                                view.update(cx, |view, cx| {
                                    view.seed_new_settings(settings, cx);
                                    view.submit_compare_prompt(
                                        prompt,
                                        prepared_prompt,
                                        attachments,
                                        cx,
                                    );
                                });
                            }
                        }
                        Err(error) => {
                            let failure = CompareFailure {
                                kind,
                                model: model_for_err,
                                error,
                            };
                            let label = crate::pickers::cached_model_name(
                                failure.kind,
                                failure.model.as_deref(),
                            );
                            this.error = Some(format!("{label}: {}", failure.error));
                            this.compare
                                .failures
                                .entry(group_id)
                                .or_default()
                                .push(failure);
                        }
                    }
                    this.invalidate_chrome(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Keeps `winner_id` and safely stops, removes worktrees for (via
    /// `worktree_removals` recovery journal), and deletes all sibling sessions
    /// in the same compare group, then dissolves the group.
    pub(super) fn keep_compare_winner(
        &mut self,
        winner_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(group_id) = self.compare.groups.get(&winner_id).cloned() else {
            return;
        };
        if !self.compare.cleaning.insert(group_id.clone()) {
            return;
        }
        let siblings: Vec<i64> = self
            .compare_group_members(&group_id)
            .into_iter()
            .filter(|&id| id != winner_id)
            .collect();

        // Guardrail: never silently discard unsaved review panes or open terminals
        // belonging to any sibling being deleted.
        for &id in &siblings {
            if self.workspace.review_owners.iter().any(|(pane, owner)| {
                *owner == id
                    && (self.workspace.tab_of(*pane).is_some()
                        || self
                            .reviews
                            .get(pane)
                            .is_some_and(|r| r.read(cx).unsaved_files(cx)))
            }) {
                self.compare.cleaning.remove(&group_id);
                self.error =
                    Some(tr("Close this session's detached file panes before deleting it").into());
                cx.notify();
                return;
            }
            if self
                .workspace
                .terminal_panes
                .iter()
                .any(|(pane, t)| t.owner == id && self.workspace.tab_of(*pane).is_some())
            {
                self.compare.cleaning.remove(&group_id);
                self.error =
                    Some(tr("Close this session's terminal panes before deleting it").into());
                cx.notify();
                return;
            }
            if let Some(wt) = self.session_worktrees.get(&id).and_then(|p| p.as_deref())
                && self
                    .terminals
                    .values()
                    .flatten()
                    .any(|t| is_equal_or_inside(&t.read(cx).cwd, wt))
            {
                self.compare.cleaning.remove(&group_id);
                self.error = Some(tr("Close the terminals using this worktree first.").into());
                cx.notify();
                return;
            }
        }

        // Stop any sibling sessions that are still running.
        for &id in &siblings {
            if let Some(view) = self.sessions.get(&id) {
                view.update(cx, |session, cx| {
                    session.stop_if_busy(natsu_core::agent::StopReason::ChatRemoved, cx);
                });
            }
        }

        let winner_wt = self
            .session_worktrees
            .get(&winner_id)
            .and_then(|p| p.as_deref())
            .map(path_key);
        let project = self
            .session_summaries
            .get(&winner_id)
            .map(|s| s.cwd.clone())
            .unwrap_or_else(|| self.workspace.project.clone());

        // Collect unique sibling worktrees (skipping None, main repo, and winner's worktree).
        let mut worktrees: Vec<(String, String)> = Vec::new();
        let mut seen_keys: HashSet<String> = HashSet::new();
        for &id in &siblings {
            let Some(wt) = self.session_worktrees.get(&id).and_then(|p| p.as_deref()) else {
                continue;
            };
            let main = self
                .session_summaries
                .get(&id)
                .map(|s| s.cwd.clone())
                .unwrap_or_else(|| project.clone());
            let wt_key = path_key(wt);
            if wt_key == path_key(&main) || winner_wt.as_deref() == Some(wt_key.as_str()) {
                continue;
            }
            if seen_keys.insert(wt_key) {
                worktrees.push((wt.to_owned(), main));
            }
        }

        let store = self.store.clone();
        let pending = self.group_writes.take();
        let group_id_bg = group_id.clone();
        let work = cx.background_executor().spawn(async move {
            let mut removed_paths = Vec::new();
            let mut first_error: Option<String> = None;
            for (wt_path, main_cwd) in worktrees {
                if !Path::new(&wt_path).exists() {
                    removed_paths.push(wt_path);
                    continue;
                }
                // Wait briefly for a just-stopped sibling turn to release its checkout reservation.
                let mut reservation = None;
                for attempt in 0..20 {
                    match natsu_core::worktree_management::reserve_removal(Path::new(&wt_path)) {
                        Ok(guard) => {
                            reservation = Some(guard);
                            break;
                        }
                        Err(_) if attempt < 19 => {
                            std::thread::sleep(std::time::Duration::from_millis(100));
                        }
                        Err(err) => {
                            first_error.get_or_insert_with(|| err.to_string());
                            break;
                        }
                    }
                }
                let Some(_reservation) = reservation else {
                    continue;
                };
                match locked(&store)
                    .and_then(|store| store.begin_worktree_removal(&wt_path, &main_cwd))
                {
                    Ok(_) => {}
                    Err(error) => {
                        first_error.get_or_insert(error);
                        continue;
                    }
                }
                if let Err(error) = natsu_core::worktree_management::remove(
                    Path::new(&main_cwd),
                    Path::new(&wt_path),
                ) {
                    let restored = locked(&store)
                        .and_then(|store| store.finish_worktree_removal(&wt_path, true));
                    let msg = match restored {
                        Ok(()) => error,
                        Err(restore) => format!(
                            "{error}. Sessions remain detached until recovery on restart: {restore}"
                        ),
                    };
                    first_error.get_or_insert(msg);
                    continue;
                }
                if let Err(error) = locked(&store)
                    .and_then(|store| store.finish_worktree_removal(&wt_path, false))
                {
                    eprintln!(
                        "Worktree removed; its recovery journal is cleared on the next launch: {error}"
                    );
                }
                removed_paths.push(wt_path);
            }
            (removed_paths, first_error)
        });

        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            if let Some(task) = pending {
                task.await;
            }
            let (removed_paths, first_error) = work.await;
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.compare.cleaning.remove(&group_id_bg);
                    for path in &removed_paths {
                        this.compare.diff_stats.remove(path);
                        this.worktree_focus
                            .retain(|_, focus| !is_equal_or_inside(&focus.path, path));
                    }
                    if let Some(error) = first_error {
                        this.error = Some(error);
                        this.invalidate_chrome(cx);
                        cx.notify();
                        return;
                    }
                    for &id in &siblings {
                        this.compare.groups.remove(&id);
                        this.delete_session(id, window, cx);
                    }
                    this.compare.groups.remove(&winner_id);
                    this.compare.failures.remove(&group_id_bg);
                    // Clear compare_group_id on the winning session and persist.
                    if let Some(view) = this.sessions.get(&winner_id) {
                        view.update(cx, |chat, cx| {
                            chat.settings.compare_group_id = None;
                            chat.save_settings(cx);
                        });
                    } else {
                        this.store_write("clear compare group", cx, move |store| {
                            if let Some(mut settings) = store.agent_settings(winner_id)? {
                                settings.compare_group_id = None;
                                store.save_agent_settings(winner_id, &settings)?;
                            }
                            Ok(())
                        });
                    }
                    // Dissolve the compare folder in the project's sidebar groups.
                    if let Some(groups) = this.groups.get_mut(&project) {
                        groups.dissolve(&group_id_bg);
                        let groups_to_save = groups.clone();
                        let project_to_save = project.clone();
                        this.store_write("dissolve compare group", cx, move |store| {
                            store.save_groups(&project_to_save, &groups_to_save)
                        });
                    }
                    this.invalidate_chrome(cx);
                    cx.notify();
                });
            });
        })
        .detach();
    }

    pub(super) fn compare_member_meta(
        &self,
        id: i64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.is_compare_member(id) {
            return None;
        }
        let status = self.compare_member_status(id, cx);
        let stats = self.compare_member_diff_stats(id);
        let (status_label, status_color) = match status {
            CompareMemberStatus::Running => (tr("Running"), crate::theme::accent_color()),
            CompareMemberStatus::Completed => (tr("Done"), gpui::Hsla::from(rgb(0x4ade80))),
            CompareMemberStatus::Failed => (tr("Failed"), gpui::Hsla::from(rgb(0xf87171))),
        };
        let saved = self.session_details.get(&id);
        let model_name = self
            .sessions
            .get(&id)
            .and_then(|v| v.read(cx).sidebar_details().map(|(m, _)| m))
            .unwrap_or_else(|| {
                let provider = self
                    .session_summaries
                    .get(&id)
                    .map(|s| s.provider.as_str())
                    .unwrap_or("claude");
                crate::pickers::cached_model_name(
                    Kind::from_id(provider),
                    saved.and_then(|d| d.model.as_deref()),
                )
            });
        let model_short: SharedString = model_name
            .strip_prefix("Claude ")
            .map(|s| s.to_owned().into())
            .unwrap_or(model_name);
        Some(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .min_w_0()
                .text_size(px(10.))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(content(0.65))
                        .child(model_short),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(status_color)
                        .child(status_label),
                )
                .when_some(
                    stats.filter(|s| s.files > 0 || s.additions > 0 || s.deletions > 0),
                    |d, s| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .text_color(gpui::Hsla::from(rgb(0x4ade80)))
                                        .child(format!("+{}", s.additions)),
                                )
                                .child(
                                    div()
                                        .text_color(gpui::Hsla::from(rgb(0xf87171)))
                                        .child(format!("-{}", s.deletions)),
                                )
                                .child(
                                    div()
                                        .text_color(content(0.45))
                                        .child(tr_fmt("{count}f", &[("count", &s.files)])),
                                ),
                        )
                    },
                )
                .child(
                    div()
                        .id(("compare-keep", id as usize))
                        .debug_selector(move || format!("compare-keep-{id}"))
                        .role(Role::Button)
                        .aria_label(tr("Keep this & clean up others"))
                        .cursor_pointer()
                        .flex_shrink_0()
                        .ml_auto()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(content(0.08))
                        .hover(|s| s.bg(crate::theme::accent_color().opacity(0.22)))
                        .text_size(px(10.))
                        .text_color(content(0.8))
                        .child(tr("Keep"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.keep_compare_winner(id, window, cx);
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::window;
    use super::*;
    use gpui::TestAppContext;
    use std::process::Command;

    fn git(cwd: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "natsu-compare-test-{label}-{}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[gpui::test]
    fn compare_group_reconciles_from_store_and_cleans_up_siblings_and_worktrees(
        cx: &mut TestAppContext,
    ) {
        let tmp = TempDir::new("cleanup");
        let dir = tmp.path();
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "user.name", "Test"]);
        std::fs::write(repo.join("README.md"), "hello\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "Initial"]);

        for name in ["wt-a", "wt-b", "wt-c"] {
            git(
                &repo,
                &[
                    "worktree",
                    "add",
                    "-b",
                    name,
                    dir.join(name).to_str().unwrap(),
                    "main",
                ],
            );
        }

        let (window, _, _) = window(cx);
        let group_id = "cmp-test-group".to_owned();
        let ids: [i64; 3] = window
            .update(cx, |shell, _, _| {
                let store = shell.store.clone();
                let db = locked(&store).unwrap();
                let trees = natsu_core::git::worktrees(&repo).unwrap();
                let mut created = [0i64; 3];
                for (ix, (provider, name)) in
                    [("claude", "wt-a"), ("codex", "wt-b"), ("claude", "wt-c")]
                        .into_iter()
                        .enumerate()
                {
                    let summary = db.create(provider, repo.to_str().unwrap()).unwrap();
                    let path = trees
                        .iter()
                        .find(|t| t.branch.as_deref() == Some(name))
                        .unwrap()
                        .path
                        .clone();
                    let settings = natsu_core::agent::Settings {
                        worktree_cwd: Some(path.clone()),
                        compare_group_id: Some(group_id.clone()),
                        ..Default::default()
                    };
                    db.save_agent_settings(summary.id, &settings).unwrap();
                    let id = summary.id;
                    shell.session_summaries.insert(id, summary);
                    shell.session_worktrees.insert(id, Some(path));
                    shell.compare.groups.insert(id, group_id.clone());
                    created[ix] = id;
                }
                shell.reconcile_compare_groups();
                created
            })
            .unwrap();

        // Verify startup recovery via Store::compare_groups and folder reconciliation.
        window
            .update(cx, |shell, _, _| {
                let persisted = locked(&shell.store).unwrap().compare_groups().unwrap();
                for id in ids {
                    assert_eq!(
                        persisted.get(&id).map(String::as_str),
                        Some(group_id.as_str())
                    );
                }
                let groups = shell.groups.get(repo.to_str().unwrap()).unwrap();
                let folder = groups.folder(&group_id).unwrap();
                assert_eq!(folder.compare_group_id.as_deref(), Some(group_id.as_str()));
                assert_eq!(folder.session_ids.len(), 3);
            })
            .unwrap();

        // Guardrail: an open detached review pane owned by a sibling must refuse cleanup.
        window
            .update(cx, |shell, window, cx| {
                shell.workspace.tabs.push(99_999);
                shell.workspace.review_owners.insert(99_999, ids[1]);
                shell.keep_compare_winner(ids[0], window, cx);
                assert!(
                    shell.error.is_some(),
                    "cleanup must refuse when a sibling has an open detached review pane"
                );
                assert!(shell.session_summaries.contains_key(&ids[1]));
                assert!(shell.session_summaries.contains_key(&ids[2]));
                shell.workspace.review_owners.remove(&99_999);
                shell.workspace.tabs.retain(|&t| t != 99_999);
                shell.error = None;
            })
            .unwrap();
        assert!(
            dir.join("wt-b").is_dir(),
            "refused cleanup must not touch wt-b"
        );

        // Keep ids[0] ("wt-a") and clean up ids[1] ("wt-b") and ids[2] ("wt-c").
        window
            .update(cx, |shell, window, cx| {
                shell.keep_compare_winner(ids[0], window, cx);
            })
            .unwrap();
        cx.run_until_parked();

        assert!(
            dir.join("wt-a").is_dir(),
            "winner worktree must remain intact"
        );
        assert!(!dir.join("wt-b").exists(), "sibling wt-b must be removed");
        assert!(!dir.join("wt-c").exists(), "sibling wt-c must be removed");

        window
            .update(cx, |shell, _, _| {
                assert!(shell.error.is_none(), "unexpected error: {:?}", shell.error);
                assert!(shell.session_summaries.contains_key(&ids[0]));
                assert!(!shell.session_summaries.contains_key(&ids[1]));
                assert!(!shell.session_summaries.contains_key(&ids[2]));
                assert!(!shell.compare.groups.contains_key(&ids[0]));
                let persisted = locked(&shell.store).unwrap().compare_groups().unwrap();
                assert!(
                    persisted.is_empty(),
                    "winner compare_group_id must be cleared"
                );
                let groups = shell.groups.get(repo.to_str().unwrap()).unwrap();
                assert!(
                    groups.folder(&group_id).is_none(),
                    "compare folder must be dissolved"
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn conversation_compare_guardrails_block_remote_non_git_history_and_swarm(
        cx: &mut TestAppContext,
    ) {
        let tmp = TempDir::new("guardrails");
        let non_git = tmp.path().join("plain");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&non_git).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "user.name", "Test"]);
        std::fs::write(repo.join("a.txt"), "1\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "init"]);

        let (window, _, _) = window(cx);
        let (git_chat, plain_chat, remote_chat) = window
            .update(cx, |shell, _, cx| {
                let db = locked(&shell.store).unwrap();
                let git_summary = db.create("claude", repo.to_str().unwrap()).unwrap();
                let plain_summary = db.create("claude", non_git.to_str().unwrap()).unwrap();
                drop(db);
                let mut remote_summary = git_summary.clone();
                remote_summary.id = git_summary.id + 10_000;
                remote_summary.cwd = "remote://host-1/work/repo".into();

                shell.add(git_summary.clone(), cx);
                shell.add(plain_summary.clone(), cx);
                shell.add(remote_summary.clone(), cx);

                (
                    shell.sessions[&git_summary.id].clone(),
                    shell.sessions[&plain_summary.id].clone(),
                    shell.sessions[&remote_summary.id].clone(),
                )
            })
            .unwrap();
        // Let background git discovery finish before checking compare eligibility.
        cx.run_until_parked();
        window
            .update(cx, |_, _, cx| {
                assert!(git_chat.read(cx).can_multi_model_compare(cx));
                assert!(!plain_chat.read(cx).can_multi_model_compare(cx));
                assert!(!remote_chat.read(cx).can_multi_model_compare(cx));

                // Applying multi-models works on blank local Git session.
                git_chat.update(cx, |chat, cx| {
                    chat.apply_compare_models(
                        &[
                            (Kind::Claude, Some("claude-sonnet-4".into())),
                            (Kind::Codex, Some("gpt-5".into())),
                            (Kind::Claude, Some("claude-opus-4".into())),
                        ],
                        cx,
                    );
                    assert_eq!(chat.compare_models.len(), 2);
                    // Enabling /swarm disables compare and clears pending models.
                    chat.swarm_selected = true;
                    assert!(!chat.can_multi_model_compare(cx));
                    chat.swarm_selected = false;
                    // Having history disables compare.
                    chat.summary.has_messages = true;
                    assert!(!chat.can_multi_model_compare(cx));
                });
            })
            .unwrap();
    }
}
