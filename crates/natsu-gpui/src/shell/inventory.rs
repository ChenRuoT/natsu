//! One debounced reader per local project, shared by all its conversations.
//! Filesystem probes and Git processes only run on the background executor.
use super::*;
use natsu_core::{
    files::path_key,
    git::inventory::{Inventory, Observation, Presence},
};
use std::{path::Path, sync::Arc, time::Duration};

#[derive(Default)]
pub(super) struct Discovery {
    live: HashMap<String, Arc<Inventory>>,
    pending: HashMap<String, Pending>,
}
#[derive(Default)]
struct Pending {
    sessions: HashSet<i64>,
    again: bool,
}

impl Discovery {
    // A burst before the read costs one scan. Signals arriving while it is
    // running request a single trailing read, never an overlapping one.
    fn request(&mut self, key: &str, id: Option<i64>) -> bool {
        let start = !self.pending.contains_key(key);
        let queue = self.pending.entry(key.into()).or_default();
        queue.sessions.extend(id);
        queue.again = true;
        start
    }
}

fn label(tree: &Observation) -> String {
    tree.branch.clone().unwrap_or_else(|| {
        tr_fmt(
            "Detached {head}",
            &[("head", &tree.head.chars().take(7).collect::<String>())],
        )
    })
}

impl Shell {
    /// On demand only. Never materialize a chat, refresh discovery, or use
    /// the selected worktree to filter the repository.
    #[allow(dead_code, reason = "Read boundary for #90 before the map UI lands")]
    pub(super) fn workspace_map(
        &self,
        cx: &App,
    ) -> gpui::Task<Result<natsu_core::store::workspace_map::View, String>> {
        let project = self.workspace.project.clone();
        let git = self.discovery.live.get(&path_key(&project)).cloned();
        let live = self
            .sessions
            .values()
            .filter_map(|v| v.read(cx).workspace_live())
            .collect::<Vec<_>>();
        let db = self.store.clone();
        cx.background_executor().spawn(async move {
            let summaries = locked(&db)?.workspace_summaries()?;
            Ok(summaries.project(&project, git.as_deref(), live))
        })
    }

    pub(super) fn open_workspace_draft(&mut self, parent: i64, id: i64, cx: &mut Context<Self>) {
        let db = self.store.clone();
        let task = cx.background_executor().spawn(async move {
            let store = locked(&db).ok()?;
            if store.started_links().ok()?.get(&id) != Some(&parent) {
                return None;
            }
            let child = store.sessions().ok()?.into_iter().find(|s| s.id == id)?;
            Some((child, store.agent_settings(id).ok()??))
        });
        cx.spawn(async move |this, cx| {
            if let Some((child, settings)) = task.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.session_summaries.contains_key(&id) {
                        return;
                    }
                    let project = child.cwd.clone();
                    this.session_worktrees
                        .insert(id, settings.worktree_cwd.clone());
                    this.started_by.insert(id, parent);
                    this.add(child, cx);
                    if let Some(view) = this.sessions.get(&id) {
                        view.update(cx, |v, cx| v.install_app_launch(settings, false, cx));
                    }
                    this.refresh_checkouts(project.clone(), Some(id), cx);
                    let reveal =
                        this.workspace.project == project && this.workspace.active == Some(parent);
                    this.app_place_launch(id, None, reveal, window, cx);
                    this.invalidate_chrome(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn refresh_projects(&mut self, cx: &mut Context<Self>) {
        let mut projects = self.workspace.projects.clone();
        projects.push(self.workspace.project.clone());
        for project in projects {
            self.refresh_checkouts(project, None, cx);
        }
    }

    pub(super) fn start_discovery(&mut self, cx: &mut Context<Self>) {
        self.refresh_projects(cx);
        cx.spawn(async move |this, cx| {
            let mut ticks = 0u32;
            loop {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                ticks = ticks.wrapping_add(1);
                let Ok(projects) = this.update(cx, |this, _| {
                    this.workspace
                        .projects
                        .iter()
                        .chain([&this.workspace.project])
                        .filter(|p| Path::new(p).is_absolute())
                        .map(|p| (p.clone(), this.discovery.live.get(&path_key(p)).cloned()))
                        .collect::<HashMap<_, _>>()
                }) else {
                    break;
                };
                let changed = cx
                    .background_executor()
                    .spawn(async move {
                        projects
                            .into_iter()
                            .filter_map(|(project, old)| {
                                let changed = match old {
                                    Some(old) => ticks.is_multiple_of(20) || old.changed(),
                                    None => {
                                        ticks.is_multiple_of(10)
                                            || Path::new(&project).join(".git").exists()
                                    }
                                };
                                changed.then_some(project)
                            })
                            .collect::<Vec<_>>()
                    })
                    .await;
                if this
                    .update(cx, |this, cx| {
                        for project in changed {
                            this.refresh_checkouts(project, None, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn refresh_checkouts(
        &mut self,
        project: String,
        id: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        let key = path_key(&project);
        if !Path::new(&project).is_absolute()
            || natsu_core::remote::parse_remote_path(&project).is_some()
            || !self.discovery.request(&key, id)
        {
            return;
        }
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(220))
                    .await;
                let Ok(ids) = this.update(cx, |this, _| {
                    let pending = this.discovery.pending.get_mut(&key).unwrap();
                    pending.again = false;
                    std::mem::take(&mut pending.sessions)
                }) else {
                    break;
                };
                let folder = project.clone();
                let db = store.clone();
                let (inventory, owners) = cx
                    .background_executor()
                    .spawn(async move {
                        let inventory = Inventory::read(Path::new(&folder)).ok().map(Arc::new);
                        let owners = ids
                            .into_iter()
                            .filter_map(|id| Some((id, locked(&db).ok()?.ownership(id).ok()?)))
                            .collect::<Vec<_>>();
                        (inventory, owners)
                    })
                    .await;
                let again = this.update(cx, |this, cx| {
                    let mut changed = false;
                    for (id, owner) in owners {
                        if this.owners.get(&id) != owner.as_ref() {
                            changed = true;
                            if let Some(owner) = owner {
                                this.owners.insert(id, owner);
                            } else {
                                this.owners.remove(&id);
                            }
                        }
                    }
                    if this.discovery.live.get(&key) != inventory.as_ref() {
                        changed = true;
                        // An unreadable project is offline. Its persisted observations remain intact.
                        if let Some(inventory) = inventory {
                            if let Some(focus) = this.worktree_focus.get_mut(&project)
                                && let Some(tree) = inventory.at(&focus.path)
                            {
                                focus.branch = Some(label(tree));
                            }
                            this.discovery.live.insert(key.clone(), inventory);
                        } else {
                            this.discovery.live.remove(&key);
                        }
                    }
                    if changed {
                        this.sync_settings(cx);
                        this.invalidate_chrome(cx);
                        cx.notify();
                    }
                    if this.discovery.pending[&key].again {
                        true
                    } else {
                        this.discovery.pending.remove(&key);
                        false
                    }
                });
                if !matches!(again, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn inventory(&self, project: &str) -> Option<&Inventory> {
        self.discovery
            .live
            .get(&path_key(project))
            .map(AsRef::as_ref)
    }
    /// Only verified primary identities count. A session without receipts
    /// keeps its configured folder for navigation, never a guessed history.
    pub(super) fn primary_path<'a>(&'a self, id: i64, cx: &'a App) -> Option<&'a str> {
        let summary = self.session_metadata(id, cx).summary;
        let inventory = self.inventory(&summary.cwd)?;
        let Some(saved) = self.owners.get(&id) else {
            // Empty composers have a destination but no history to attribute.
            if summary.has_messages {
                return None;
            }
            return inventory
                .at(self.session_working_copy(id, cx))
                .map(|tree| tree.path.as_str());
        };
        match inventory.presence(&saved.primary) {
            Presence::Present(live) => Some(&live.path),
            _ => None,
        }
    }
    pub(super) fn session_branch(
        &self,
        id: i64,
        cx: &App,
        fallback: Option<String>,
    ) -> Option<String> {
        let Some(saved) = self.owners.get(&id) else {
            return fallback;
        };
        let project = &self.session_metadata(id, cx).summary.cwd;
        match self.inventory(project).map(|i| i.presence(&saved.primary)) {
            Some(Presence::Present(live)) => Some(label(live)),
            _ => Some(label(&saved.primary)),
        }
    }

    pub(super) fn primary_counts(&self, project: &str, cx: &App) -> HashMap<String, usize> {
        let mut counts = HashMap::new();
        // Keep the sidebar key in the user's spelling even if Git expanded
        // a short Windows path. Compare against the verified project root.
        let project_root = self.inventory(project).and_then(|i| i.at(project));
        for &id in self.session_summaries.keys() {
            if self.session_metadata(id, cx).summary.cwd == project
                && let Some(path) = self.primary_path(id, cx)
            {
                let path = if project_root.is_some_and(|tree| tree.path == path) {
                    project
                } else {
                    path
                };
                *counts.entry(path_key(path)).or_default() += 1;
            }
        }
        counts
    }

    pub(super) fn ownership_details(&self, id: i64, cx: &App) -> AnyElement {
        let summary = self.session_metadata(id, cx).summary;
        let inventory = self.inventory(&summary.cwd);
        let mut rows = vec![];
        if let Some(saved) = self.owners.get(&id) {
            let describe = |tree: &Observation, primary: bool| {
                let status = match inventory.map(|i| i.presence(tree)) {
                    Some(Presence::Present(live)) if primary => {
                        return format!("{} · {}", label(live), live.path);
                    }
                    Some(Presence::Present(_)) => "",
                    Some(Presence::Removed) => tr("Removed"),
                    _ => tr("Unavailable"),
                };
                [label(tree), tree.path.clone(), status.to_owned()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ")
            };
            rows.push((tr("Primary checkout"), describe(&saved.primary, true)));
            rows.push((tr("First observed"), label(&saved.primary)));
            for temp in &saved.recent {
                rows.push((tr("Temporary activity"), describe(temp, false)));
            }
            if saved.legacy_history {
                rows.push((tr("Earlier checkout"), tr("Unknown").into()));
            }
        } else if summary.has_messages {
            rows.push((tr("Primary checkout"), tr("Unknown").into()));
        } else if let Some(path) = self.primary_path(id, cx) {
            rows.push((tr("Primary checkout"), path.to_owned()));
        }
        div()
            .px_3()
            .text_size(px(11.))
            .line_height(px(16.))
            .children(rows.into_iter().map(|(name, value)| {
                div()
                    .pb_1()
                    .child(div().text_color(content(0.5)).child(name))
                    .child(div().text_color(content(0.85)).child(value))
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::tests::window;
    use gpui::TestAppContext;
    use std::fs;

    #[test]
    fn checkout_discovery_coalesces_bursts_and_keeps_each_dirty_session() {
        let mut discovery = Discovery::default();
        assert!(discovery.request("a", Some(1)));
        assert!(!discovery.request("a", Some(1)));
        assert!(!discovery.request("a", Some(2)));
        assert!(discovery.request("b", None));
        let queue = discovery.pending.get_mut("a").unwrap();
        assert_eq!(std::mem::take(&mut queue.sessions), HashSet::from([1, 2]));
        queue.again = false;
        assert!(!discovery.request("a", None));
        assert!(discovery.pending["a"].again);
    }

    #[gpui::test]
    fn checkout_discovery_refreshes_live_labels_without_moving_sessions(cx: &mut TestAppContext) {
        let temp =
            std::env::temp_dir().join(format!("natsu-discovery-{}", natsu_core::mono::new_id()));
        #[cfg(unix)]
        let temp = temp
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap()
            .join(temp.file_name().unwrap());
        let main = temp.join("repo");
        let other = temp.join("other");
        fs::create_dir_all(&main).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&main)
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.org",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        git(&["commit", "--allow-empty", "-m", "seed"]);
        git(&["worktree", "add", "-b", "feature", other.to_str().unwrap()]);
        let project = main.to_string_lossy().into_owned();
        let path = other.to_string_lossy().into_owned();
        let initial = Inventory::read(&main).unwrap();
        let (win, _, id) = window(cx);
        cx.run_until_parked();
        win.update(cx, |shell, _, cx| {
            shell.workspace.project = project.clone();
            shell.sessions[&id].update(cx, |view, _| view.summary.cwd = project.clone());
            let primary = initial.at(&project).unwrap();
            let temp = initial.at(&path).unwrap();
            {
                let store = locked(&shell.store).unwrap();
                store.record_execution(id, primary, false).unwrap();
                store.record_temporary(id, temp).unwrap();
                store.record_temporary(id, temp).unwrap();
            }
            shell.worktree_focus.insert(
                project.clone(),
                crate::worktree_switcher::WorktreeFocus {
                    path: path.clone(),
                    branch: None,
                },
            );
            shell.refresh_checkouts(project.clone(), Some(id), cx);
            shell.refresh_checkouts(project.clone(), Some(id), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(350));
        cx.run_until_parked();
        win.update(cx, |shell, _, cx| {
            assert_eq!(
                shell.primary_counts(&project, cx),
                HashMap::from([(path_key(&project), 1)])
            );
            assert!(!shell.in_sidebar_worktree_scope(id, cx));
            assert_eq!(
                path_key(shell.session_working_copy(id, cx)),
                path_key(&project)
            );
            assert_eq!(shell.owners[&id].recent.len(), 1);
        })
        .unwrap();
        git(&["switch", "-c", "new-branch"]);
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(350));
        cx.run_until_parked();
        win.update(cx, |shell, _, cx| {
            assert_eq!(
                shell.session_branch(id, cx, None).as_deref(),
                Some("new-branch")
            );
            assert_eq!(shell.owners[&id].primary.branch.as_deref(), Some("main"));
            assert_eq!(shell.working_copy(), path);
        })
        .unwrap();
        // The preview observes the running shell, irrespective of the selected
        // checkout. Archived rows must remain cold, even when absent from order.
        let (archive, before, task) = win
            .update(cx, |shell, _, cx| {
                let archive = {
                    let store = locked(&shell.store).unwrap();
                    let row = store.create("codex", &project).unwrap();
                    store
                        .record_execution(row.id, initial.at(&path).unwrap(), false)
                        .unwrap();
                    store.set_archived(row.id, true).unwrap();
                    row.id
                };
                shell.sessions[&id].update(cx, |v, cx| {
                    v.input
                        .update(cx, |input, cx| input.set_text("Keep draft".into(), cx));
                    v.push_test_approval("pending", "Test", cx);
                });
                let before = (
                    serde_json::to_string(&shell.workspace).unwrap(),
                    shell.sessions.len(),
                );
                (archive, before, shell.workspace_map(cx))
            })
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        cx.spawn(async move |_| tx.send(task.await).unwrap())
            .detach();
        cx.run_until_parked();
        let view = rx.try_recv().unwrap().unwrap();
        let saved = view.sessions.iter().find(|e| e.id == archive).unwrap();
        assert!(saved.archived && saved.activity.is_none());
        let live = view.sessions.iter().find(|e| e.id == id).unwrap();
        assert_eq!(
            live.activity,
            Some(natsu_core::store::workspace_map::Activity::Waiting)
        );
        assert_eq!(live.temporary.len(), 1);
        win.update(cx, |shell, _, cx| {
            assert_eq!(
                before,
                (
                    serde_json::to_string(&shell.workspace).unwrap(),
                    shell.sessions.len()
                )
            );
            assert!(!shell.sessions.contains_key(&archive));
            assert_eq!(shell.working_copy(), path);
            let chat = shell.sessions[&id].read(cx);
            assert_eq!(chat.input.read(cx).content.to_string(), "Keep draft");
            assert!(chat.needs_approval());
        })
        .unwrap();
        fs::remove_dir_all(temp).unwrap();
    }
}
