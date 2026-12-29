use super::*;
use natsu_core::agent::Settings;
pub(crate) struct MonoSession {
    pub id: i64,
    pub title: String,
    pub cwd: String,
    /// Running, waiting on Mono input, or still settling a stop.
    pub busy: bool,
    pub has_messages: bool,
    pub archived: bool,
    pub updated_at: u64,
    pub needs_input: bool,
    pub branch: Option<String>,
    pub model: SharedString,
}
impl Shell {
    pub(crate) fn mono_install_app(
        &mut self,
        summary: Session,
        settings: Settings,
        draft: bool,
        cx: &mut Context<Self>,
    ) {
        let id = summary.id;
        self.draft_sessions.insert(id);
        self.session_worktrees
            .insert(id, settings.worktree_cwd.clone());
        self.add_loaded(summary, cx);
        self.sessions[&id].update(cx, |view, cx| view.install_app_launch(settings, !draft, cx));
        self.invalidate_chrome(cx);
    }
    pub(crate) fn close_mono_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_right_panel_open(false, window, cx);
    }
    /// As a restart would: the store's session list omits hidden launches.
    #[cfg(test)]
    pub(crate) fn mono_forget_session(&mut self, id: i64) {
        self.order.retain(|s| *s != id);
        self.session_summaries.remove(&id);
        self.sessions.remove(&id);
    }
    #[cfg(test)]
    pub(crate) fn mono_manager(&self) -> Entity<crate::monos::Monos> {
        self.monos.as_ref().unwrap().clone()
    }
    #[cfg(all(target_os = "macos", not(test)))]
    pub(crate) fn mono_quick_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_quick_composer(window, cx);
    }
    pub(super) fn mono_active(&self, cx: &App) -> bool {
        self.monos
            .as_ref()
            .is_some_and(|m| m.read(cx).active.is_some())
    }
    pub(super) fn resolve_open_path(
        &self,
        raw: &str,
        fallback_cwd: &str,
        cx: &App,
    ) -> (String, Option<(usize, usize)>, String) {
        let mut mono_projects = Vec::new();
        let mut mono_cwd = None;
        if let Some(monos) = &self.monos {
            let monos = monos.read(cx);
            if let Some(active_id) = monos.active.as_deref() {
                if let Some(mono) = monos.roster.get(active_id) {
                    mono_projects.extend(mono.projects.iter().filter(|p| !p.is_empty()).cloned());
                }
                mono_cwd = monos.chat().map(|chat| chat.read(cx).summary.cwd.clone());
            }
        }
        let mut known_projects = mono_projects.clone();
        for project in &self.workspace.projects {
            if !project.is_empty() && !known_projects.contains(project) {
                known_projects.push(project.clone());
            }
        }
        if !fallback_cwd.is_empty() && !known_projects.iter().any(|p| p == fallback_cwd) {
            known_projects.push(fallback_cwd.to_owned());
        }

        let (direct_path, direct_location) = crate::file_editor::file_location(raw, "");
        if std::path::Path::new(&direct_path).is_absolute() {
            let cwd = crate::file_editor::owning_root(&direct_path, &mono_projects)
                .or_else(|| crate::file_editor::owning_root(&direct_path, &known_projects))
                .unwrap_or(fallback_cwd)
                .to_owned();
            return (direct_path, direct_location, cwd);
        }

        let mut search_roots = if !mono_projects.is_empty() || mono_cwd.is_some() {
            let mut roots = mono_projects.clone();
            if let Some(home) = mono_cwd
                && !home.is_empty()
                && !roots.contains(&home)
            {
                roots.push(home);
            }
            if !fallback_cwd.is_empty() && !roots.iter().any(|p| p == fallback_cwd) {
                roots.push(fallback_cwd.to_owned());
            }
            roots
        } else if !fallback_cwd.is_empty() {
            vec![fallback_cwd.to_owned()]
        } else {
            Vec::new()
        };
        if search_roots.is_empty() {
            search_roots = known_projects.clone();
        }
        let (path, location, matched) =
            crate::file_editor::resolve_file_location_in(raw, &search_roots);
        let cwd = crate::file_editor::owning_root(&path, &mono_projects)
            .or_else(|| crate::file_editor::owning_root(&path, &known_projects))
            .or(matched)
            .unwrap_or(fallback_cwd)
            .to_owned();
        (path, location, cwd)
    }
    pub(crate) fn mono_session_views(&self, cx: &App) -> Vec<MonoSession> {
        // A Mono's launches are usually hidden from the sidebar, so they are
        // known by summary only, outside the sidebar's order.
        let listed: HashSet<_> = self.order.iter().collect();
        let hidden = self
            .session_summaries
            .keys()
            .filter(|id| !listed.contains(id));
        self.order
            .iter()
            .chain(hidden)
            .map(|&id| {
                let metadata = self.session_metadata(id, cx);
                let live = self.sessions.get(&id).map(|v| v.read(cx));
                MonoSession {
                    id,
                    title: metadata.summary.title.clone(),
                    cwd: metadata.summary.cwd.clone(),
                    busy: metadata.busy
                        || live.is_some_and(|v| v.mono_external_pending() || v.mono_stopping()),
                    has_messages: metadata.summary.has_messages,
                    archived: metadata.summary.archived,
                    updated_at: metadata.summary.updated_at,
                    needs_input: metadata.needs_approval(),
                    branch: live.and_then(|v| v.branch_name()).map(str::to_owned),
                    model: live.map(|v| v.mono_model_label()).unwrap_or_default(),
                }
            })
            .collect()
    }
    /// Load the sessions a Mono launched that the sidebar hides, so its panel
    /// can list and open them. They stay out of the sidebar.
    pub(crate) fn mono_track_sessions(&mut self, ids: Vec<i64>, cx: &mut Context<Self>) {
        let missing: Vec<_> = ids
            .into_iter()
            .filter(|id| !self.session_summaries.contains_key(id) && !self.deleting.contains(id))
            .collect();
        if missing.is_empty() {
            return;
        }
        let store = self.store.clone();
        let work = cx.background_executor().spawn(async move {
            let store = locked(&store)?;
            Ok::<_, String>(
                missing
                    .into_iter()
                    .filter_map(|id| store.mono_session(id).ok().flatten())
                    .collect::<Vec<_>>(),
            )
        });
        cx.spawn(async move |this, cx| {
            let Ok(found) = work.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                for summary in found {
                    if this.session_summaries.contains_key(&summary.id) {
                        continue;
                    }
                    this.sidebar_hidden_sessions.insert(summary.id);
                    this.session_summaries.insert(summary.id, summary);
                }
                if let Some(monos) = &this.monos {
                    monos.update(cx, |_, cx| cx.notify());
                }
            });
        })
        .detach();
    }
    pub(crate) fn mono_session_entity(&self, id: i64) -> Option<Entity<Conversation>> {
        self.sessions.get(&id).cloned()
    }
    pub(crate) fn mono_ensure_session(
        &mut self,
        id: i64,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Conversation>> {
        self.ensure_session(id, cx)
    }
    pub(crate) fn mono_groups(&self, project: &str) -> natsu_core::session_groups::Groups {
        self.groups.get(project).cloned().unwrap_or_default()
    }
    pub(crate) fn mono_apply_groups(
        &mut self,
        project: String,
        groups: natsu_core::session_groups::Groups,
        cx: &mut Context<Self>,
    ) {
        self.groups.insert(project, groups);
        self.invalidate_chrome(cx);
    }
    pub(crate) fn mono_remove(
        &mut self,
        id: i64,
        delete: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if delete {
            self.delete_session(id, window, cx);
        } else if self.session_summaries.contains_key(&id)
            && !self.session_metadata(id, cx).summary.archived
        {
            self.toggle_archive(id, cx);
        }
    }
}
