//! Project indexes are fetched on workers; opening a row materializes the chat.
use super::*;
use serde_json::json;

impl Shell {
    pub(super) fn refresh_remote_projects(&mut self, cx: &mut Context<Self>) {
        if self.remote_refreshing || !self.workspace.project.starts_with("remote://") {
            return;
        }
        self.remote_refreshing = true;
        let project_key = self.workspace.project.clone();
        let store = self.store.clone();
        let client = self.remote.clone();
        let work = cx.background_executor().spawn(async move {
            let project = locked(&store)?
                .remote_projects()?
                .into_values()
                .find(|p| p.key == project_key)
                .ok_or(tr(
                    "Remote project identity is missing. Open this folder on its machine again.",
                ))?;
            let machine = client.machine_for_environment(&project.environment_id)?;
            let response = client.request(
                &machine.id,
                "sessions.list",
                json!({"projectId":project.project_id}),
            )?;
            let values = response
                .as_array()
                .ok_or(tr("Invalid remote session list"))?;
            let synced = locked(&store)?.sync_remote_project_summaries(&project, values)?;
            Ok::<_, String>((project.key, synced))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.remote_refreshing = false;
                match result {
                    Ok((project, synced)) => {
                        let removed: Vec<_> = this
                            .order
                            .iter()
                            .copied()
                            .filter(|id| {
                                this.session_summaries.get(id).is_some_and(|s| {
                                    s.cwd == project && !synced.retained_ids.contains(id)
                                })
                            })
                            .collect();
                        for id in removed {
                            this.remote_marks.remove(&id);
                            this.set_unread_reply(id, None, cx);
                            this.order.retain(|existing| *existing != id);
                            if let Some(view) = this.sessions.get(&id) {
                                view.update(cx, |view, cx| {
                                    view.remote_connection_error(
                                        tr("This conversation was deleted on the host."),
                                        cx,
                                    )
                                });
                            }
                            // Open tabs retain an explanatory placeholder. A stale
                            // tab must not be rebound to a new host conversation.
                            if this.workspace.tab_of(id).is_none() {
                                this.session_summaries.remove(&id);
                                this.sessions.remove(&id);
                            }
                        }
                        for entry in synced.summaries {
                            let id = entry.summary.id;
                            this.set_unread_reply(id, entry.unread_reply_id, cx);
                            this.remote_marks
                                .insert(id, (entry.running, entry.needs_input));
                            if entry.draft {
                                this.draft_sessions.insert(id);
                            } else {
                                this.draft_sessions.remove(&id);
                            }
                            if !this.session_summaries.contains_key(&id) {
                                this.order.push(id);
                            }
                            if let Some(view) = this.sessions.get(&id) {
                                view.update(cx, |view, cx| {
                                    if !view.busy {
                                        view.summary = entry.summary.clone();
                                        cx.notify();
                                    } else if view.summary.title != entry.summary.title {
                                        // A running turn owns the rest; a host title is metadata.
                                        view.summary.title = entry.summary.title.clone();
                                        cx.emit(crate::conversation::SessionChanged);
                                        cx.notify();
                                    }
                                });
                            }
                            this.session_summaries.insert(id, entry.summary);
                        }
                        if this.workspace.project == project {
                            this.refresh_sidebar_structure(cx);
                            this.invalidate_chrome(cx);
                        }
                    }
                    Err(error) => {
                        // A transient disconnect retains the last host index.
                        // The active conversation exposes the error and Retry.
                        if let Some(id) = this.workspace.active
                            && let Some(view) =
                                this.sessions.get(&this.workspace.session_for_pane(id))
                        {
                            view.update(cx, |view, cx| view.remote_connection_error(&error, cx));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
#[path = "remote_title_tests.rs"]
mod remote_title_tests;
