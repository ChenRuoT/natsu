//! The settings surface replaces the rail body and the workspace, preserving
//! open conversations. Its breadcrumb/actions occupy the inset title bar.
use super::*;
use crate::settings::{ArchivedSession, Section, SettingsContext, SettingsEvent, SettingsView};
use std::path::Path;

/// How often the keep-awake state is looked at again while it is active.
const KEEP_AWAKE_CHECK: std::time::Duration = std::time::Duration::from_secs(5);

impl Shell {
    pub(super) fn mark_settings_context_dirty(&mut self) {
        if self.settings.is_some() {
            self.settings_context_dirty = true;
        }
    }
    pub(super) fn mark_settings_prefs_dirty(&mut self) {
        if self.settings.is_some() {
            self.settings_prefs_dirty = true;
        }
    }
    fn settings_context(&self, cx: &App) -> SettingsContext {
        #[cfg(test)]
        self.settings_context_builds
            .set(self.settings_context_builds.get() + 1);
        let mut archived: Vec<_> = self
            .order
            .iter()
            .map(|&id| self.session_metadata(id, cx).summary)
            .filter(|s| s.archived && s.cwd == self.workspace.project)
            .map(|s| ArchivedSession {
                id: s.id,
                title: s.title.clone(),
                provider: s.provider.clone(),
                updated_at: s.updated_at,
            })
            .collect();
        archived.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
        let mut catalogs = HashMap::new();
        let active = self
            .monos
            .as_ref()
            .filter(|_| self.mono_active(cx))
            .and_then(|m| m.read(cx).chat())
            .or_else(|| {
                self.workspace.active.and_then(|id| {
                    self.sessions
                        .get(&self.workspace.session_for_pane(id))
                        .cloned()
                })
            });
        let mut profiles: HashMap<_, _> = Kind::ALL
            .into_iter()
            .map(|kind| {
                (
                    kind,
                    crate::accounts::get(cx)
                        .map(|center| center.read(cx).selected(kind, &self.workspace.project).id)
                        .unwrap_or_else(|| natsu_core::accounts::DEFAULT.into()),
                )
            })
            .collect();
        if let Some(active) = &active {
            let v = active.read(cx);
            profiles.insert(
                Kind::from_id(&v.summary.provider),
                v.settings.account.id.clone(),
            );
        }
        for session in active.iter().chain(self.sessions.values()) {
            let session = session.read(cx);
            if profiles.get(&Kind::from_id(&session.summary.provider))
                != Some(&session.settings.account.id)
            {
                continue;
            }
            if catalogs.contains_key(&session.summary.provider) {
                continue;
            }
            let models = session.settings_models();
            if !models.is_empty() {
                catalogs.insert(session.summary.provider.clone(), models);
            }
        }
        SettingsContext {
            remote: Some(self.remote.clone()),
            mobile: self.mobile_status(),
            mobile_invite: self.mobile.invite.clone(),
            quick_error: self.quick.error.clone(),
            inbox_connections: self
                .inbox
                .as_ref()
                .map(|inbox| inbox.read(cx).connection_statuses())
                .unwrap_or_default(),
            primary_counts: self
                .session_summaries
                .keys()
                .filter_map(|id| self.primary_path(*id, cx))
                .fold(HashMap::new(), |mut counts, path| {
                    *counts.entry(natsu_core::files::path_key(path)).or_default() += 1;
                    counts
                }),
            sessions: self
                .order
                .iter()
                .map(|&id| {
                    (
                        id,
                        self.session_working_copy(id, cx).to_owned(),
                        self.session_metadata(id, cx).busy,
                    )
                })
                .collect(),
            monos: self
                .monos
                .as_ref()
                .map(|m| {
                    m.read(cx)
                        .roster
                        .monos
                        .iter()
                        .map(|m| crate::settings::MonoSetting {
                            id: m.id.clone(),
                            name: m.label(),
                            mascot: m.mascot.clone(),
                            color: m.color,
                            projects: m.projects.iter().map(|p| self.project_label(p)).collect(),
                            show: m.show_started_sessions_in_sidebar,
                            folders: m.use_sidebar_folders,
                        })
                        .collect()
                })
                .unwrap_or_default(),
            catalogs,
            classic: self.workspace.classic_layout,
            new_layout_boxy: self.workspace.new_layout_boxy,
            cwd: self.workspace.project.clone(),
            project_label: self.project_label(&self.workspace.project),
            archived,
            archived_projects: self
                .workspace
                .archived_projects
                .iter()
                .map(|path| (path.clone(), self.project_label(path)))
                .collect(),
            projects: self
                .workspace
                .projects
                .iter()
                .map(|path| (path.clone(), self.project_label(path)))
                .collect(),
            diagnostics_sessions: {
                let mut sessions: HashMap<i64, (String, String)> = self
                    .sessions
                    .iter()
                    .map(|(id, session)| {
                        let summary = &session.read(cx).summary;
                        (*id, (summary.title.clone(), summary.provider.clone()))
                    })
                    .collect();
                if let Some(m) = &self.monos {
                    for (id, info) in m.read(cx).resource_sessions(cx) {
                        sessions.insert(id, (info.title.to_string(), info.provider));
                    }
                }
                sessions
            },
            diagnostics_terminals: self.terminal_programs(cx),
        }
    }
    pub(super) fn open_settings(
        &mut self,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_app_search(cx);
        self.close_preview(cx);
        self.menu = None;
        if self.settings.is_some() {
            self.select_settings(section, cx);
            return;
        }
        self.navigation_revision += 1;
        let context = self.settings_context(cx);
        let prefs = self.workspace.preferences.clone();
        let view = cx.new(|cx| SettingsView::new(section, prefs, context, cx));
        self.settings_context_dirty = false;
        self.settings_prefs_dirty = false;
        self.settings_events = Some(cx.subscribe_in(
            &view,
            window,
            |this, _, event: &SettingsEvent, window, cx| match event {
                SettingsEvent::Section(section) => this.select_settings(*section, cx),
                SettingsEvent::ManageInboxProvider(provider) => {
                    this.open_inbox(window, cx);
                    if let Some(inbox) = &this.inbox {
                        inbox.update(cx, |inbox, cx| inbox.open_connection(provider.clone(), cx));
                    }
                }
                SettingsEvent::WhatsNew => {
                    this.open_whats_new(crate::notifications::updater::version().into(), cx)
                }
                SettingsEvent::CheckAppUpdates => {
                    this.notification_state
                        .updater
                        .update(cx, |updater, cx| updater.check(true, cx));
                }
                SettingsEvent::CheckHarnessUpdates => {
                    this.notification_state
                        .harness
                        .update(cx, |notice, cx| notice.check_manual(cx));
                }
                SettingsEvent::Changed(prefs) => {
                    #[cfg(target_os = "linux")]
                    if this.workspace.preferences.wayland_window_decorations
                        != prefs.wayland_window_decorations
                        && let Some(decorations) = prefs.wayland_decorations(cx.compositor_name())
                    {
                        window.request_decorations(decorations);
                    }
                    this.workspace.preferences = *prefs.clone();
                    this.apply_preferences(cx);
                    this.persist(cx);
                    this.invalidate_chrome(cx);
                    cx.notify();
                }
                SettingsEvent::NewLayout(on) => {
                    if this.workspace.classic_layout == *on {
                        this.toggle_layout(cx);
                    }
                    this.sync_settings(cx);
                }
                SettingsEvent::NewLayoutBoxy(boxy) => {
                    this.workspace.new_layout_boxy = *boxy;
                    this.layout_changed(cx);
                    this.sync_settings(cx);
                }
                SettingsEvent::OpenSession(id) => {
                    this.close_settings(window, cx);
                    this.open(*id, window, cx);
                }
                SettingsEvent::Archive(id, archived) => {
                    if this.session_summaries.contains_key(id)
                        && this.session_metadata(*id, cx).summary.archived != *archived
                    {
                        this.toggle_archive(*id, cx);
                    }
                }
                SettingsEvent::Delete(id) => this.delete_from_settings(*id, window, cx),
                SettingsEvent::UnarchiveProject(path) => this.unarchive_project(path, cx),
                SettingsEvent::DeleteProject(path) => {
                    this.confirm_delete_project(path.clone(), window, cx)
                }
                SettingsEvent::RemoveWorktree {
                    cwd,
                    path,
                    delete_sessions,
                    skip_cleanup,
                } => this.remove_settings_worktree(
                    cwd.clone(),
                    path.clone(),
                    *delete_sessions,
                    *skip_cleanup,
                    window,
                    cx,
                ),
                SettingsEvent::ChooseBackground => this.choose_chat_background(cx),
                SettingsEvent::ResetMono(id) => {
                    if let Some(m) = this.monos.clone() {
                        let reset = m.update(cx, |m, cx| m.reset_defaults(id, cx));
                        cx.spawn(async move |this, cx| {
                            let result = reset.await;
                            let _ = this.update(cx, |this, cx| {
                                if let Some(settings) = &this.settings {
                                    settings.update(cx, |s, cx| s.management_finished(result, cx));
                                }
                                this.sync_settings(cx);
                            });
                        })
                        .detach();
                    }
                }
                SettingsEvent::MonoSidebar(id, show, folders) => {
                    if let Some(m) = this.monos.clone() {
                        m.update(cx, |m, cx| m.sidebar_preferences(id, *show, *folders, cx));
                    }
                    this.sync_settings(cx);
                }
                SettingsEvent::MobileRefresh => this.sync_settings(cx),
                SettingsEvent::MobileConfigure {
                    enabled,
                    open_router,
                    remote_address,
                } => this.mobile_configure(*enabled, *open_router, remote_address.clone(), cx),
                SettingsEvent::MobilePair => this.pair_mobile(cx),
                SettingsEvent::MobileCancelInvite => this.mobile_cancel_invite(cx),
                SettingsEvent::MobileRevoke(id) => this.mobile_revoke(id, cx),
                SettingsEvent::MobilePushDetails(on) => this.mobile_push_details(*on, cx),
                SettingsEvent::DirectAccessChanged => this.publish_mobile_catalog(cx),
                SettingsEvent::StopSession(id) => {
                    if let Some(session) = this.sessions.get(id) {
                        session.update(cx, |session, cx| {
                            session.stop_if_busy(natsu_core::agent::StopReason::Resources, cx)
                        });
                    } else if let Some(m) = this.monos.clone() {
                        m.update(cx, |m, cx| m.stop_session(*id, cx));
                    }
                }
            },
        ));
        // This dialog is painted at the window root, like React's portal.
        // Redraw it for countdown/copy/close changes even when only the
        // Settings entity was notified, without rebuilding the shell for
        // ordinary settings edits.
        let mut overlay_was_open = false;
        // The search lives in the cached rail, so redraw it as the query moves.
        let mut search_was = view.read(cx).search_state();
        let mut section_was = view.read(cx).section;
        self.settings_overlay_watch = Some(cx.observe(&view, move |this, view, cx| {
            let open = view.read(cx).mobile_overlay_open();
            if open || overlay_was_open {
                cx.notify();
            }
            overlay_was_open = open;
            let search = view.read(cx).search_state();
            if search != search_was {
                search_was = search;
                this.invalidate_chrome(cx);
                cx.notify();
            }
            let section = view.read(cx).section;
            if section != section_was {
                section_was = section;
                cx.notify();
            }
        }));
        self.settings = Some(view.clone());
        // Settings has its own complete rail, even when the project rail was hidden.
        self.settings_nav_visible = true;
        self.sidebar_slide = None;
        self.sidebar_fraction = 1.;
        window.focus(&view.focus_handle(cx), cx);
        this_update(self, cx);
    }
    pub(super) fn select_settings(&mut self, section: Section, cx: &mut Context<Self>) {
        if let Some(view) = &self.settings {
            view.update(cx, |v, cx| v.select_section(section, cx));
        }
        this_update(self, cx);
    }
    pub(super) fn flush_dirty_settings(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.settings.clone() else {
            self.settings_context_dirty = false;
            self.settings_prefs_dirty = false;
            return;
        };
        if !self.settings_context_dirty && !self.settings_prefs_dirty {
            return;
        }
        let context =
            std::mem::take(&mut self.settings_context_dirty).then(|| self.settings_context(cx));
        let sync_prefs = std::mem::take(&mut self.settings_prefs_dirty);
        #[cfg(test)]
        if sync_prefs {
            self.settings_prefs_syncs
                .set(self.settings_prefs_syncs.get() + 1);
        }
        let prefs = &self.workspace.preferences;
        view.update(cx, |v, cx| {
            if let Some(context) = context {
                v.set_context(context, cx);
            }
            if sync_prefs {
                v.set_preferences(prefs, cx);
            }
        });
    }
    pub(super) fn sync_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_context_dirty = false;
        self.settings_prefs_dirty = false;
        if let Some(view) = self.settings.clone() {
            let context = self.settings_context(cx);
            #[cfg(test)]
            self.settings_prefs_syncs
                .set(self.settings_prefs_syncs.get() + 1);
            let prefs = &self.workspace.preferences;
            view.update(cx, |v, cx| {
                v.set_context(context, cx);
                v.set_preferences(prefs, cx);
            });
        }
    }
    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings = None;
        self.settings_events = None;
        self.settings_overlay_watch = None;
        self.settings_context_dirty = false;
        self.settings_prefs_dirty = false;
        // A code nobody can see should not stay usable.
        if self.mobile.invite.is_some() {
            self.mobile_cancel_invite(cx);
        }
        self.sidebar_slide = None;
        self.sidebar_fraction = if self.workspace.sidebar_visible {
            1.
        } else {
            0.
        };
        self.focus_active(window, cx);
        this_update(self, cx);
    }
    /// MobileSettings.tsx's pair: the desktop listens only while a phone is
    /// paired or being paired, so start listening before making the code.
    fn pair_mobile(&mut self, cx: &mut Context<Self>) {
        let Some(status) = self.mobile_status() else {
            return;
        };
        if status.enabled && status.listening {
            self.mobile_invite(cx);
            return;
        }
        self.mobile_configure(true, status.open_router, status.remote_address, cx);
        cx.spawn(async move |this, cx| {
            // Binding runs in the background; a failure lands in `error`.
            for _ in 0..100 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let Ok(ready) = this.update(cx, |this, _| {
                    this.mobile_status()
                        .is_some_and(|status| status.enabled && status.listening)
                }) else {
                    return;
                };
                if ready {
                    let _ = this.update(cx, |this, cx| this.mobile_invite(cx));
                    return;
                }
            }
        })
        .detach();
    }
    pub(super) fn apply_preferences(&mut self, cx: &mut Context<Self>) {
        natsu_core::i18n::apply_preference(&self.workspace.preferences.language);
        self.refresh_notification_permission();
        self.configure_quick_composer(cx);
        // Switching search styles closes an open search of the other style.
        if self
            .app_search
            .as_ref()
            .is_some_and(|s| s.panel != self.workspace.preferences.search_panel)
        {
            self.leave_app_search(cx);
            self.update_chat_visibility(cx);
            self.invalidate_chrome(cx);
        }
        natsu_core::cli::initialize(&self.workspace.preferences.binary_paths);
        natsu_core::worktree_hooks::sync_trust_records(
            &self.workspace.preferences.worktree_hook_trust,
        );
        self.keep_visible_idle_agents(cx);
        natsu_core::provider::configure_idle_agents(
            self.workspace.preferences.idle_agents as usize,
        );
        natsu_core::accounts::set_claude_entrypoint(self.workspace.preferences.claude_entrypoint);
        if let Some(monos) = &self.monos {
            let prefs = self.workspace.preferences.clone();
            monos.update(cx, |m, cx| m.set_preferences(prefs, cx));
        }
        crate::settings::apply_keybindings(&self.workspace.preferences, cx);
        // After the keymap, so the menu shows rebound shortcuts.
        crate::app_menu::install(&self.workspace.preferences, cx);
        cx.set_global(self.workspace.preferences.clone());
        let hidden = self.workspace.preferences.hidden_providers.clone();
        self.notification_state
            .harness
            .update(cx, |notice, cx| notice.configure(hidden, cx));
        self.sync_right_panel(cx);
        if let Some(center) = crate::accounts::get(cx) {
            center.update(cx, |center, cx| {
                let changed = center.mask_emails != self.workspace.preferences.mask_emails
                    || center.show_remaining != self.workspace.preferences.show_remaining_usage;
                center.mask_emails = self.workspace.preferences.mask_emails;
                center.show_remaining = self.workspace.preferences.show_remaining_usage;
                if changed {
                    cx.notify();
                }
            });
        }
        for session in self.sessions.values() {
            session.update(cx, |view, cx| {
                view.apply_preferences(&self.workspace.preferences, cx)
            });
        }
        if let Some(handle) = self.quick.window {
            let prefs = self.workspace.preferences.clone();
            let _ = handle.update(cx, |view, window, cx| {
                view.apply_preferences(&prefs, cx);
                crate::window_title::sync_window_title(window, &view.window_title(cx));
            });
        }
        self.usage_footer.update(cx, |footer, cx| {
            footer.set_remaining(self.workspace.preferences.show_remaining_usage, cx)
        });
        self.sync_keep_awake(cx);
    }
    /// Local turns only: a dev server left in a terminal, or a turn on another
    /// machine, is no reason to keep this one from sleeping.
    pub(super) fn sync_keep_awake(&mut self, cx: &mut Context<Self>) {
        let mode = self.workspace.preferences.keep_awake_mode();
        let status = self.keep_awake.sync(mode, self.responding_chats(cx).len());
        self.usage_footer.update(cx, |footer, cx| {
            footer.set_keep_awake(status.mode, status.active, status.failed, cx);
        });
        // The grace period ends, the OS can refuse, and a chat can close
        // without any session event, so look again while it is active.
        self.keep_awake_check = status.active.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(KEEP_AWAKE_CHECK).await;
                let _ = this.update(cx, |this, cx| this.sync_keep_awake(cx));
            })
        });
    }
    fn choose_chat_background(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = prompt.await
                && let Some(path) = paths.first()
            {
                let source = path.clone();
                let directory = crate::data_dir().join("backgrounds");
                let work = cx.background_executor().spawn(async move {
                    natsu_core::project_appearance::import_image(
                        &source, &directory, "global", false,
                    )
                });
                let result = work.await;
                let _ = this.update_in(cx, |this, window, cx| match result {
                    Ok(path) => {
                        this.workspace.preferences.chat_background = Some(path);
                        this.persist(cx);
                        this.sync_settings(cx);
                        cx.notify();
                    }
                    Err(error) => {
                        let prompt = window.prompt(
                            gpui::PromptLevel::Critical,
                            tr("Cannot use this image"),
                            Some(&error),
                            &[tr("OK")],
                            cx,
                        );
                        cx.spawn(async move |_, _| {
                            let _ = prompt.await;
                        })
                        .detach();
                    }
                });
            }
        })
        .detach();
    }
    fn finish_worktree_action(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        if let Some(view) = &self.settings {
            view.update(cx, |v, cx| v.management_finished(result, cx));
        }
        self.sync_git(cx);
        self.sync_settings(cx);
        self.invalidate_chrome(cx);
        cx.notify();
    }
    fn remove_settings_worktree(
        &mut self,
        cwd: String,
        path: String,
        delete_sessions: bool,
        skip_cleanup: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use natsu_core::files::is_equal_or_inside;
        if self
            .terminals
            .values()
            .flatten()
            .any(|t| is_equal_or_inside(&t.read(cx).cwd, &path))
        {
            self.finish_worktree_action(
                Err(tr("Close the terminals using this worktree first.").into()),
                cx,
            );
            return;
        }
        let ids = self
            .session_summaries
            .keys()
            .filter(|id| is_equal_or_inside(self.session_working_copy(**id, cx), &path))
            .copied()
            .collect::<Vec<_>>();
        if ids
            .iter()
            .any(|id| self.sessions.get(id).is_some_and(|v| v.read(cx).busy))
        {
            self.finish_worktree_action(
                Err(tr("Stop the running sessions using this worktree first.").into()),
                cx,
            );
            return;
        }
        let check_cwd = cwd.clone();
        let check_path = path.clone();
        // The cleanup commands come first: nothing is deleted yet when one fails.
        let work = cx.background_executor().spawn(async move {
            let (cwd, path) = (Path::new(&check_cwd), Path::new(&check_path));
            let tree = natsu_core::worktree_management::check(cwd, path)?;
            Ok(if skip_cleanup {
                Ok(())
            } else {
                // The project may be a subfolder or a worktree itself.
                let snapshot = natsu_core::git::snapshot(cwd)?;
                let main = snapshot
                    .worktrees
                    .first()
                    .ok_or(tr("No main working copy found"))?;
                natsu_core::worktree_hooks::run_cleanup(
                    Path::new(&main.path),
                    path,
                    tree.branch.as_deref(),
                )
            })
        });
        cx.spawn(async move|this,cx|{
            match work.await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(view) = &this.settings {
                            view.update(cx, |v, cx| v.worktree_cleanup_failed(e, cx));
                        }
                    });
                    return;
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| this.finish_worktree_action(Err(e), cx));
                    return;
                }
            }
            let deleting_checkout=if delete_sessions {
                let root=cwd.clone();
                let target=path.clone();
                cx.background_executor().spawn(async move {
                    natsu_core::git::inventory::Inventory::read(Path::new(&root)).ok()
                        .and_then(|i|i.at(&target).map(|tree|tree.id.clone()))
                }).await
            }else{None};
            let pending=match this.update_in(cx,|this,window,cx| {
                // Recheck before deleting any conversations after the preflight
                // worker. From here until Git is done no process starts inside it.
                let Ok(reservation)=natsu_core::worktree_management::reserve_removal(Path::new(&path)) else {return Err(tr("This working copy is starting a process or being deleted. Try again when it finishes.").to_owned());};
                // Sessions created or moved into the worktree during the preflight count too.
                let ids=this.session_summaries.keys().filter(|id|is_equal_or_inside(this.session_working_copy(**id,cx),&path)).copied().collect::<Vec<_>>();
                if this.terminals.values().flatten().any(|t|is_equal_or_inside(&t.read(cx).cwd,&path))||ids.iter().any(|id|this.sessions.get(id).is_some_and(|s|s.read(cx).busy)) {return Err("This worktree is now in use. Close its terminals and stop its sessions first.".to_owned());}
                if delete_sessions {
                    // A reused folder cannot authorize deleting the previous
                    // checkout's history, even if the settings page was stale.
                    if ids.iter().any(|id|this.owners.get(id).is_some_and(|owner|Some(&owner.primary.id)!=deleting_checkout.as_ref())){
                        return Err(tr("The original checkout is unavailable or has changed. Check the worktree before continuing.").into());
                    }
                    for id in &ids{this.delete_session(*id,window,cx);}
                }
                Ok((this.group_writes.take(),this.store.clone(),reservation))
            }) {Ok(Ok(v))=>v,Ok(Err(e))=>{let _=this.update(cx,|this,cx|this.finish_worktree_action(Err(e),cx));return;},Err(_)=>return};
            if let Some(task)=pending.0 {task.await;}
            let worker_cwd=cwd.clone();let worker_path=path.clone();let store=pending.1;let reservation=pending.2;
            let work=cx.background_executor().spawn(async move{
                let _removal=reservation;
                if delete_sessions {let store=locked(&store)?;let paths=store.session_worktrees()?;if store.sessions()?.iter().any(|s|is_equal_or_inside(paths.get(&s.id).and_then(|p|p.as_deref()).unwrap_or(&s.cwd),&worker_path)){return Err("Some sessions could not be deleted, so the worktree was kept.".into());}}
                let snapshot=natsu_core::git::snapshot(Path::new(&worker_cwd))?;
                let main=snapshot.worktrees.first().ok_or(tr("No main working copy found"))?;
                // Detach the sessions behind a journal before Git runs, so a crash or
                // a failed removal never leaves them pointing at a deleted folder.
                let detached=locked(&store)?.begin_worktree_removal(&worker_path,&main.path)?;
                if let Err(error)=natsu_core::worktree_management::remove(Path::new(&main.path),Path::new(&worker_path)) {
                    return Err(match locked(&store)?.finish_worktree_removal(&worker_path,true) {Ok(())=>error,Err(restore)=>format!("{error}. Sessions remain detached until recovery on restart: {restore}")});
                }
                if let Err(error)=locked(&store)?.finish_worktree_removal(&worker_path,false) {eprintln!("Worktree removed; its recovery journal is cleared on the next launch: {error}");}
                Ok(detached)
            });let result=work.await;
            let _=this.update(cx,|this,cx|{let result=result.map(|detached|{for(summary,settings)in detached{this.session_summaries.insert(summary.id, summary.clone());this.session_worktrees.insert(summary.id,settings.worktree_cwd.clone());if let Some(view)=this.sessions.get(&summary.id){view.update(cx,|v,cx|v.worktree_deleted(summary,settings,cx));}}this.worktree_focus.retain(|_,focus|!is_equal_or_inside(&focus.path,&path));});this.finish_worktree_action(result,cx);});
        }).detach();
        let _ = window;
    }
    fn delete_from_settings(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = window.prompt(
            gpui::PromptLevel::Critical,
            tr("Delete this conversation permanently?"),
            Some(tr("Its messages and saved settings will be removed.")),
            &crate::modal::confirm_buttons(tr("Delete")),
            cx,
        );
        cx.spawn(async move |this, cx| {
            if prompt.await != Ok(0) {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.delete_session(id, window, cx);
            });
        })
        .detach();
    }
}
fn this_update(this: &mut Shell, cx: &mut Context<Shell>) {
    this.invalidate_chrome(cx);
    this.update_chat_visibility(cx);
    cx.notify();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::tests::window;
    use gpui::TestAppContext;

    #[gpui::test]
    fn pairing_dialog_is_a_window_overlay_and_updates_from_settings_notifications(
        cx: &mut TestAppContext,
    ) {
        cx.update(super::super::bind_keys);
        let (window, _, _) = window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.open_settings(Section::Connections, w, cx)
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(visual.debug_bounds("mobile-pair-overlay").is_none());
        window
            .update(visual, |shell, _, cx| {
                shell.mobile.invite = Some(natsu_core::mobile::Invite {
                    url: format!("natsu://pair?invite={}", "q".repeat(500)),
                    expires: natsu_core::time::now_ms() / 1000 + 900,
                });
                // This notifies Settings alone. The root overlay must observe it.
                shell.sync_settings(cx);
            })
            .unwrap();
        visual.run_until_parked();
        let viewport = window.update(visual, |_, w, _| w.viewport_size()).unwrap();
        let scrim = visual
            .debug_bounds("mobile-pair-overlay")
            .expect("Settings changes show the portal at the shell root");
        assert_eq!(scrim.origin, gpui::point(px(0.), px(0.)));
        assert_eq!(scrim.size, viewport);
        let dialog = visual.debug_bounds("mobile-pair-dialog").unwrap();
        assert_eq!(dialog.size.width, px(560.));
        assert!((dialog.center().x - viewport.width / 2.).abs() < px(1.));
        assert!((dialog.center().y - viewport.height / 2.).abs() < px(1.));
        let qr = visual.debug_bounds("mobile-pair-code").unwrap();
        visual.simulate_click(qr.center(), Default::default());
        visual.run_until_parked();
        assert!(
            visual.debug_bounds("mobile-pair-overlay").is_some(),
            "clicking inside does not dismiss or reach Settings"
        );
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert!(visual.debug_bounds("mobile-pair-overlay").is_none());
        window
            .update(visual, |shell, _, _| {
                assert!(
                    shell.settings.is_some(),
                    "Escape only dismisses the pairing dialog"
                );
                assert!(shell.mobile.invite.is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn settings_skill_form_opens_and_cancels_without_leaving_settings(cx: &mut TestAppContext) {
        cx.update(super::super::bind_keys);
        let (window, _, _) = window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.open_settings(Section::Skills, w, cx)
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let add = visual.debug_bounds("settings-add-skill").unwrap();
        visual.simulate_click(add.center(), Default::default());
        visual.run_until_parked();
        assert!(visual.debug_bounds("settings-skill-form").is_some());
        assert!(visual.debug_bounds("settings-management-dialog").is_none());
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert!(visual.debug_bounds("settings-skill-form").is_none());
        window
            .update(visual, |shell, _, _| assert!(shell.settings.is_some()))
            .unwrap();
    }

    #[gpui::test]
    fn escape_closes_the_inner_settings_dialog_first(cx: &mut TestAppContext) {
        cx.update(super::super::bind_keys);
        let (window, _, _) = window(cx);
        window
            .update(cx, |shell, w, cx| shell.open_settings(Section::Mcp, w, cx))
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let add = visual.debug_bounds("settings-add-mcp").unwrap();
        visual.simulate_click(add.center(), Default::default());
        visual.run_until_parked();
        assert!(visual.debug_bounds("settings-management-dialog").is_some());
        let scope = visual.debug_bounds("settings-select-mcp-scope").unwrap();
        let mut trigger = None;
        for key in ["tab", "shift-tab", "escape"] {
            visual.simulate_click(scope.center(), Default::default());
            visual.run_until_parked();
            assert!(visual.debug_bounds("settings-list-mcp-scope").is_some());
            visual.simulate_keystrokes(key);
            visual.run_until_parked();
            assert!(visual.debug_bounds("settings-list-mcp-scope").is_none());
            assert!(visual.debug_bounds("settings-management-dialog").is_some());
            let restored = visual.update(|w, cx| w.focused(cx).unwrap());
            assert_eq!(trigger.get_or_insert(restored.clone()), &restored);
        }
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| assert!(shell.settings.is_some()))
            .unwrap();
        assert!(visual.debug_bounds("settings-management-dialog").is_none());
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| assert!(shell.settings.is_none()))
            .unwrap();
    }
    #[gpui::test]
    fn settings_nav_search_steps_through_results_with_arrows(cx: &mut TestAppContext) {
        cx.update(|cx| {
            super::super::bind_keys(cx);
            crate::input::bind(cx);
            crate::popover::bind(cx);
        });
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, _) = window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.open_settings(Section::General, w, cx)
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let back = visual.debug_bounds("settings-nav-back").unwrap();
        let search = visual.debug_bounds("settings-search").unwrap();
        let first = visual.debug_bounds("settings-nav-general").unwrap();
        assert!(search.bottom() < first.top() && first.bottom() < back.top());
        visual.simulate_click(search.center(), Default::default());
        visual.simulate_input("theme");
        visual.run_until_parked();
        assert!(visual.debug_bounds("settings-result-1").is_some());
        visual.simulate_keystrokes("down");
        visual.run_until_parked();
        window
            .update(visual, |shell, _, cx| {
                assert_eq!(
                    shell.settings.as_ref().unwrap().read(cx).search_state().1,
                    1
                )
            })
            .unwrap();
    }
    #[gpui::test]
    fn settings_replace_native_rail_and_tabs_and_return_to_the_same_session(
        cx: &mut TestAppContext,
    ) {
        cx.update(super::super::bind_keys);
        let (window, _, active) = window(cx);
        window
            .update(cx, |shell, w, cx| shell.focus_active(w, cx))
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.simulate_keystrokes(&crate::test_keys::chord("cmd-,"));
        visual.run_until_parked();
        let card = visual.debug_bounds("main-pane-frame").unwrap();
        let header = visual.debug_bounds("settings-header").unwrap();
        let page = visual.debug_bounds("settings-page-header").unwrap();
        assert!(
            header.bottom() <= px(40.),
            "breadcrumb and search live in the title bar"
        );
        assert!(
            (page.left()
                - card.left()
                - (card.size.width - px(8.) - px(1024.)).max(px(0.)) / 2.
                - px(33.))
            .abs()
                < px(1.),
            "React's 32px page padding plus the card border: page={page:?}, frame={card:?}"
        );
        assert!(visual.debug_bounds("settings-toggle-sounds").is_some());
        assert!(visual.debug_bounds("sidebar-content").is_none());
        for (section, selector) in Section::ALL.into_iter().zip([
            "settings-nav-general",
            "settings-nav-statistics",
            "settings-nav-limits",
            "settings-nav-connections",
            "settings-nav-appearance",
            "settings-nav-keybindings",
            "settings-nav-diagnostics",
            "settings-nav-chat",
            "settings-nav-providers",
            "settings-nav-mcp",
            "settings-nav-skills",
            "settings-nav-monos",
            "settings-nav-inbox",
            "settings-nav-archive",
            "settings-nav-worktrees",
        ]) {
            let bounds = visual.debug_bounds(selector).unwrap();
            visual.simulate_click(bounds.center(), Default::default());
            visual.run_until_parked();
            window
                .update(visual, |shell, _, cx| {
                    assert_eq!(shell.settings.as_ref().unwrap().read(cx).section, section)
                })
                .unwrap();
            assert!(
                visual.debug_bounds("settings-page-header").is_some(),
                "page {} renders",
                section.label()
            );
        }
        let back = visual.debug_bounds("settings-nav-back").unwrap();
        visual.simulate_click(back.center(), Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert!(shell.settings.is_none());
                assert_eq!(shell.workspace.active, Some(active));
                assert_eq!(shell.workspace.tabs.len(), 2);
            })
            .unwrap();
        assert!(visual.debug_bounds("sidebar-content").is_some());
    }

    #[gpui::test]
    fn settings_nav_collapses_with_search_on_top_and_back_at_the_bottom(cx: &mut TestAppContext) {
        cx.update(super::super::bind_keys);
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, _) = window(cx);
        window
            .update(cx, |shell, w, cx| shell.focus_active(w, cx))
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.simulate_keystrokes(&crate::test_keys::chord("cmd-,"));
        visual.run_until_parked();
        let back = visual.debug_bounds("settings-nav-back").unwrap();
        let search = visual.debug_bounds("settings-search").unwrap();
        let general = visual.debug_bounds("settings-nav-general").unwrap();
        let header = visual.debug_bounds("settings-header").unwrap();
        assert!(
            search.bottom() <= general.top(),
            "search heads the nav, above the pages"
        );
        assert!(general.bottom() <= back.top(), "Back sits below the pages");
        assert!(search.right() <= header.left(), "search lives in the nav");

        let toggle = visual.debug_bounds("toggle-sidebar").unwrap();
        visual.simulate_click(toggle.center(), Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert!(shell.settings.is_some());
                assert_eq!(shell.sidebar_fraction, 0.);
                assert!(
                    shell.workspace.sidebar_visible,
                    "the project sidebar is untouched"
                );
            })
            .unwrap();
        let search = visual.debug_bounds("settings-search").unwrap();
        let header = visual.debug_bounds("settings-header").unwrap();
        assert!(
            search.left() >= header.left() && search.bottom() <= header.bottom(),
            "collapsed, search moves to the title bar"
        );

        let toggle = visual.debug_bounds("toggle-sidebar").unwrap();
        visual.simulate_click(toggle.center(), Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| assert_eq!(shell.sidebar_fraction, 1.))
            .unwrap();
    }

    #[gpui::test]
    fn native_setting_edits_persist_and_theme_switches_live(cx: &mut TestAppContext) {
        let (window, _, _) = window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.open_settings(Section::Appearance, w, cx)
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let light = visual.debug_bounds("settings-theme-light").unwrap();
        visual.simulate_click(light.center(), Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert_eq!(shell.workspace.preferences.theme, "light");
                let saved = shell.latest_state.lock().unwrap().clone();
                let restored: Workspace = serde_json::from_str(&saved).unwrap();
                assert_eq!(restored.preferences.theme, "light");
                assert!(
                    content(1.).l < 0.3,
                    "the native text ink switched to the light palette"
                );
            })
            .unwrap();
        let glass = visual
            .debug_bounds("settings-toggle-main-pane-glass")
            .unwrap();
        assert!(glass.size.width > px(0.));
        let dark = visual.debug_bounds("settings-theme-dark").unwrap();
        visual.simulate_click(dark.center(), Default::default());
        visual.run_until_parked();
    }

    #[gpui::test]
    fn shortcut_recording_rebinds_native_settings_and_reset_restores_it(cx: &mut TestAppContext) {
        cx.update(crate::input::bind);
        cx.update(super::super::bind_keys);
        let (window, _, _) = window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.open_settings(Section::Keybindings, w, cx)
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let recorder = visual.debug_bounds("shortcut-App: Settings").unwrap();
        visual.simulate_click(recorder.center(), Default::default());
        visual.simulate_keystrokes(&crate::test_keys::chord("cmd-k"));
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert!(
                    !shell
                        .workspace
                        .preferences
                        .keybindings
                        .contains_key("App: Settings"),
                    "a default shortcut cannot be claimed twice"
                )
            })
            .unwrap();
        visual.simulate_keystrokes(&crate::test_keys::chord("cmd-alt-y"));
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert!(
                    shell.workspace.preferences.keybindings["App: Settings"]
                        .as_ref()
                        .unwrap()
                        .ends_with('y')
                )
            })
            .unwrap();
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| assert!(shell.settings.is_none()))
            .unwrap();
        visual.simulate_keystrokes(&crate::test_keys::chord("cmd-,"));
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert!(shell.settings.is_none(), "old chord is removed")
            })
            .unwrap();
        visual.simulate_keystrokes(&crate::test_keys::chord("cmd-alt-y"));
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert!(
                    shell.settings.is_some(),
                    "the newly recorded chord dispatches the native action"
                )
            })
            .unwrap();
        window
            .update(visual, |shell, _, cx| {
                shell.select_settings(Section::Keybindings, cx)
            })
            .unwrap();
        visual.run_until_parked();
        let reset = visual.debug_bounds("reset-shortcut-App: Settings").unwrap();
        visual.simulate_click(reset.center(), Default::default());
        visual.run_until_parked();
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        visual.simulate_keystrokes(&crate::test_keys::chord("cmd-,"));
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert!(
                    shell.settings.is_some(),
                    "reset restores the native default shortcut"
                )
            })
            .unwrap();
    }

    #[gpui::test]
    fn settings_idle_render_frames_do_not_rebuild_context_or_sync_preferences(
        cx: &mut TestAppContext,
    ) {
        cx.update(super::super::bind_keys);
        let (window, _, _) = window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.open_settings(Section::General, w, cx)
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();

        let (renders_before, ctx_before, prefs_before) = window
            .update(visual, |shell, _, _| {
                assert!(!shell.settings_context_dirty);
                assert!(!shell.settings_prefs_dirty);
                (
                    shell.render_passes,
                    shell.settings_context_builds.get(),
                    shell.settings_prefs_syncs.get(),
                )
            })
            .unwrap();

        // Trigger multiple consecutive Shell::render passes (simulating
        // animation frames / scroll repaints) with no state changes.
        for _ in 0..6 {
            window.update(visual, |_, _, cx| cx.notify()).unwrap();
            visual.refresh().unwrap();
            visual.run_until_parked();
        }

        window
            .update(visual, |shell, _, _| {
                assert!(
                    shell.render_passes >= renders_before + 6,
                    "expected at least 6 render passes, got {} -> {}",
                    renders_before,
                    shell.render_passes
                );
                assert_eq!(
                    shell.settings_context_builds.get(),
                    ctx_before,
                    "idle render frames must not rebuild SettingsContext"
                );
                assert_eq!(
                    shell.settings_prefs_syncs.get(),
                    prefs_before,
                    "idle render frames must not re-sync Preferences"
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn settings_dirty_flags_gate_context_and_preferences_independently(cx: &mut TestAppContext) {
        cx.update(super::super::bind_keys);
        let (window, _, active) = window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.open_settings(Section::General, w, cx)
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();

        struct SettingsWatcher(#[allow(dead_code)] Subscription);
        let notifications = std::rc::Rc::new(std::cell::Cell::new(0usize));
        let obs_count = notifications.clone();
        let settings_view = window
            .update(visual, |shell, _, _| shell.settings.clone().unwrap())
            .unwrap();
        let _watcher = visual.update(|_, cx| {
            let view = settings_view.clone();
            cx.new(move |cx| {
                let sub = cx.observe(&view, move |_: &mut SettingsWatcher, _, _| {
                    obs_count.set(obs_count.get() + 1);
                });
                SettingsWatcher(sub)
            })
        });

        let assert_settings_matches_shell =
            |visual: &mut gpui::VisualTestContext,
             window: gpui::WindowHandle<Shell>,
             settings_view: &Entity<SettingsView>,
             notifications: &std::rc::Rc<std::cell::Cell<usize>>| {
                let before = notifications.get();
                window
                    .update(visual, |shell, _, cx| {
                        let expected_ctx = shell.settings_context(cx);
                        let expected_prefs = shell.workspace.preferences.clone();
                        settings_view.update(cx, |v, cx| {
                            v.set_context(expected_ctx, cx);
                            v.set_preferences(&expected_prefs, cx);
                        });
                    })
                    .unwrap();
                visual.run_until_parked();
                assert_eq!(
                    notifications.get(),
                    before,
                    "SettingsView must already match Shell's context and preferences"
                );
            };

        // 1. Preferences-only change: syncs preferences without rebuilding SettingsContext.
        let (ctx_before, prefs_before) = window
            .update(visual, |shell, _, cx| {
                let counts = (
                    shell.settings_context_builds.get(),
                    shell.settings_prefs_syncs.get(),
                );
                shell.workspace.preferences.autosave = !shell.workspace.preferences.autosave;
                shell.mark_settings_prefs_dirty();
                cx.notify();
                counts
            })
            .unwrap();
        visual.refresh().unwrap();
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert_eq!(shell.settings_context_builds.get(), ctx_before);
                assert_eq!(shell.settings_prefs_syncs.get(), prefs_before + 1);
            })
            .unwrap();
        assert_settings_matches_shell(visual, window, &settings_view, &notifications);

        // 2. SessionChanged: rebuilds SettingsContext without re-syncing Preferences.
        let (ctx_before, prefs_before) = window
            .update(visual, |shell, _, cx| {
                let counts = (
                    shell.settings_context_builds.get(),
                    shell.settings_prefs_syncs.get(),
                );
                let session = shell.sessions[&active].clone();
                session.update(cx, |s, cx| {
                    s.summary.title = "Updated session title".into();
                    s.busy = true;
                    cx.emit(crate::conversation::SessionChanged);
                });
                counts
            })
            .unwrap();
        visual.refresh().unwrap();
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert_eq!(shell.settings_context_builds.get(), ctx_before + 1);
                assert_eq!(shell.settings_prefs_syncs.get(), prefs_before);
            })
            .unwrap();
        assert_settings_matches_shell(visual, window, &settings_view, &notifications);

        // 3. monos::Changed: rebuilds SettingsContext without re-syncing Preferences.
        let (ctx_before, prefs_before) = window
            .update(visual, |shell, _, cx| {
                let counts = (
                    shell.settings_context_builds.get(),
                    shell.settings_prefs_syncs.get(),
                );
                let monos = shell.monos.clone().unwrap();
                monos.update(cx, |_, cx| cx.emit(crate::monos::Changed));
                counts
            })
            .unwrap();
        visual.refresh().unwrap();
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert_eq!(shell.settings_context_builds.get(), ctx_before + 1);
                assert_eq!(shell.settings_prefs_syncs.get(), prefs_before);
            })
            .unwrap();
        assert_settings_matches_shell(visual, window, &settings_view, &notifications);

        // 4. Terminal add + TerminalEvent: rebuilds SettingsContext without re-syncing Preferences.
        let (ctx_before, prefs_before) = window
            .update(visual, |shell, _, cx| {
                let counts = (
                    shell.settings_context_builds.get(),
                    shell.settings_prefs_syncs.get(),
                );
                let project = shell.workspace.project.clone();
                let terminal = shell.spawn_terminal(project.clone(), None, cx);
                terminal.update(cx, |t, cx| {
                    t.foreground = Some("cargo".into());
                    cx.emit(TerminalEvent::Changed);
                });
                shell.terminals.entry(project).or_default().push(terminal);
                counts
            })
            .unwrap();
        visual.refresh().unwrap();
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert_eq!(shell.settings_context_builds.get(), ctx_before + 1);
                assert_eq!(shell.settings_prefs_syncs.get(), prefs_before);
            })
            .unwrap();
        assert_settings_matches_shell(visual, window, &settings_view, &notifications);

        // 5. Explicit sync_settings (mobile invite) updates immediately and clears dirty flags
        //    so the subsequent render does not re-sync in the same frame.
        window
            .update(visual, |shell, _, cx| {
                shell.select_settings(Section::Connections, cx);
            })
            .unwrap();
        visual.run_until_parked();
        let (ctx_after_sync, prefs_after_sync) = window
            .update(visual, |shell, _, cx| {
                shell.mobile.invite = Some(natsu_core::mobile::Invite {
                    url: "natsu://pair?invite=test".into(),
                    expires: natsu_core::time::now_ms() / 1000 + 900,
                });
                shell.mark_settings_context_dirty();
                shell.mark_settings_prefs_dirty();
                shell.sync_settings(cx);
                assert!(!shell.settings_context_dirty);
                assert!(!shell.settings_prefs_dirty);
                assert!(settings_view.read(cx).mobile_overlay_open());
                (
                    shell.settings_context_builds.get(),
                    shell.settings_prefs_syncs.get(),
                )
            })
            .unwrap();
        visual.refresh().unwrap();
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert_eq!(shell.settings_context_builds.get(), ctx_after_sync);
                assert_eq!(shell.settings_prefs_syncs.get(), prefs_after_sync);
            })
            .unwrap();
        assert_settings_matches_shell(visual, window, &settings_view, &notifications);
    }

    #[gpui::test]
    fn settings_open_and_close_reset_dirty_flags(cx: &mut TestAppContext) {
        cx.update(super::super::bind_keys);
        let (window, _, _) = window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.settings_context_dirty = true;
                shell.settings_prefs_dirty = true;
                shell.open_settings(Section::General, w, cx);
                assert!(!shell.settings_context_dirty);
                assert!(!shell.settings_prefs_dirty);

                shell.mark_settings_context_dirty();
                shell.mark_settings_prefs_dirty();
                assert!(shell.settings_context_dirty);
                assert!(shell.settings_prefs_dirty);

                shell.close_settings(w, cx);
                assert!(!shell.settings_context_dirty);
                assert!(!shell.settings_prefs_dirty);
            })
            .unwrap();
    }

    #[gpui::test]
    #[ignore = "benchmark comparison for 100 and 500 sessions"]
    fn bench_settings_sync_vs_flush_dirty_per_frame(cx: &mut TestAppContext) {
        cx.update(super::super::bind_keys);
        let frames = 60usize;
        for session_count in [100usize, 500usize] {
            let (window, _, _) = window(cx);
            window
                .update(cx, |shell, w, cx| {
                    let cwd = shell.workspace.project.clone();
                    let template = shell.session_summaries.values().next().unwrap().clone();
                    for i in 0..session_count {
                        let id = 10_000 + i as i64;
                        let mut summary = template.clone();
                        summary.id = id;
                        summary.title = format!("Session {i}");
                        summary.provider = "claude".into();
                        summary.cwd = cwd.clone();
                        summary.archived = i % 5 == 0;
                        summary.updated_at = 1_700_000_000_000 + i as u64;
                        summary.has_messages = true;
                        shell.order.push(id);
                        shell.session_summaries.insert(id, summary);
                    }
                    shell.open_settings(Section::General, w, cx);
                })
                .unwrap();
            let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
            visual.run_until_parked();

            // Baseline: unconditional sync_settings(cx) every frame.
            let before_start = std::time::Instant::now();
            let (before_ctx, before_prefs) = window
                .update(visual, |shell, _, cx| {
                    let c0 = shell.settings_context_builds.get();
                    let p0 = shell.settings_prefs_syncs.get();
                    for _ in 0..frames {
                        shell.sync_settings(cx);
                    }
                    (
                        shell.settings_context_builds.get() - c0,
                        shell.settings_prefs_syncs.get() - p0,
                    )
                })
                .unwrap();
            let before_elapsed = before_start.elapsed();

            // After: dirty-flag gated flush_dirty_settings(cx) on unchanged frames.
            let after_start = std::time::Instant::now();
            let (after_ctx, after_prefs) = window
                .update(visual, |shell, _, cx| {
                    let c0 = shell.settings_context_builds.get();
                    let p0 = shell.settings_prefs_syncs.get();
                    for _ in 0..frames {
                        shell.flush_dirty_settings(cx);
                    }
                    (
                        shell.settings_context_builds.get() - c0,
                        shell.settings_prefs_syncs.get() - p0,
                    )
                })
                .unwrap();
            let after_elapsed = after_start.elapsed();

            println!(
                "[bench] sessions={session_count} frames={frames} | BEFORE sync_settings: {:.2} us/frame (ctx_builds={before_ctx}, prefs_syncs={before_prefs}) | AFTER flush_dirty_settings: {:.4} us/frame (ctx_builds={after_ctx}, prefs_syncs={after_prefs})",
                before_elapsed.as_secs_f64() * 1e6 / frames as f64,
                after_elapsed.as_secs_f64() * 1e6 / frames as f64,
            );
            assert_eq!(before_ctx, frames);
            assert_eq!(before_prefs, frames);
            assert_eq!(after_ctx, 0);
            assert_eq!(after_prefs, 0);
        }
    }
}

#[cfg(test)]
#[path = "worktree_setup_tests.rs"]
mod worktree_setup_tests;
