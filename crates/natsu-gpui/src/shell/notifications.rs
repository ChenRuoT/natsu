//! Hosts the same notification stack as App.tsx, and routes native clicks.
use super::*;
use crate::notifications::{
    app_update::{self, AppUpdateEvent, InstalledUpdateNotice, WhatsNew, WhatsNewEvent},
    approvals::{self, ApprovalNotices, SessionInputs},
    delivery::{self, Permission, Target},
    errors,
    file_error::{FileActionError, FileActionErrorEvent},
    github_activity::{self, GithubActivity, GithubActivityEvent},
    harness_updates::{self, HarnessUpdates, HarnessUpdatesEvent},
    layout_notice::{LayoutNotice, LayoutNoticeEvent},
    linked_activity::{Cleanup, LinkedActivity, LinkedActivityEvent},
    platform, reminders,
    updater::{self, Event as UpdaterEvent, Updater},
};
use std::{sync::mpsc::Receiver, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReminderNotificationsPrompt {
    Checking,
    Disabled,
    PermissionDenied,
}

pub(super) struct State {
    pub region: AnchorSlot,
    pub harness: Entity<HarnessUpdates>,
    pub approvals: Entity<ApprovalNotices>,
    pub reminders: Entity<reminders::View>,
    pub layout: Entity<LayoutNotice>,
    pub installed: Entity<InstalledUpdateNotice>,
    pub updater: Entity<Updater>,
    pub file_error: Entity<FileActionError>,
    pub reminder_error: Option<String>,
    reminder_notifications_prompt: Option<ReminderNotificationsPrompt>,
    #[cfg(test)]
    reminder_dispatch: (Vec<bool>, Option<Result<(), String>>),
    pub github: Entity<GithubActivity>,
    linked: HashMap<i64, Entity<LinkedActivity>>,
    linked_cleanup: HashMap<i64, Cleanup>,
    linked_seen_ready: bool,
    linked_last_poll: Option<std::time::Instant>,
    linked_revisions: HashMap<String, i64>,
    linked_primed: bool,
    linked_started_at: u64,
    linked_seen_writes: Option<gpui::Task<()>>,
    pub(super) whats_new: Option<(Entity<WhatsNew>, Subscription, FocusHandle)>,
    pub permission: Permission,
    permission_probe: Option<Receiver<Permission>>,
    announcements: approvals::InputAnnouncements,
    responding: HashSet<i64>,
    sequence: u64,
    badge: usize,
    sounds_enabled: bool,
    sounds_enabled_at: u64,
    reminder_sound_enabled: bool,
    reminder_sound_enabled_at: u64,
    poll: Option<gpui::Task<()>>,
    /// How many notification mute and resume times had passed at the last poll.
    rule_times_passed: usize,
}

impl State {
    pub(super) fn is_responding(&self, id: i64) -> bool {
        self.responding.contains(&id)
    }

    #[cfg(test)]
    pub(super) fn sequence(&self) -> u64 {
        self.sequence
    }

    pub(super) fn new(workspace: &Workspace, store: Database, cx: &mut Context<Shell>) -> Self {
        Self {
            region: AnchorSlot::default(),
            harness: harness_updates::shared(workspace.preferences.hidden_providers.clone(), cx),
            approvals: cx.new(|_| ApprovalNotices::default()),
            reminders: cx.new(|_| reminders::View::default()),
            layout: cx.new(|_| {
                LayoutNotice::new(
                    !workspace.classic_layout,
                    workspace.new_layout_prompt_dismissed,
                )
            }),
            installed: cx.new(|_| InstalledUpdateNotice::new(None)),
            updater: updater::shared(store, cx),
            file_error: cx.new(|_| FileActionError::new()),
            reminder_error: None,
            reminder_notifications_prompt: None,
            #[cfg(test)]
            reminder_dispatch: (Vec::new(), Some(Ok(()))),
            github: cx.new(|_| GithubActivity::new(HashMap::new())),
            linked: HashMap::new(),
            linked_cleanup: HashMap::new(),
            linked_seen_ready: false,
            linked_last_poll: None,
            linked_revisions: HashMap::new(),
            linked_primed: false,
            linked_started_at: natsu_core::time::now_ms(),
            linked_seen_writes: None,
            whats_new: None,
            permission: Permission::Unsupported,
            permission_probe: None,
            announcements: Default::default(),
            responding: HashSet::new(),
            sequence: 0,
            badge: 0,
            sounds_enabled: workspace.preferences.sounds,
            sounds_enabled_at: 0,
            reminder_sound_enabled: workspace.preferences.reminder_sound,
            reminder_sound_enabled_at: 0,
            poll: None,
            rule_times_passed: 0,
        }
    }
}

/// The notification category phones know a waiting request by.
fn input_category(kind: approvals::InputKind) -> &'static str {
    match kind {
        approvals::InputKind::Approval => "agentApproval",
        approvals::InputKind::Question => "agentQuestion",
    }
}

fn should_deliver_mono_finished(event: &crate::monos::NotificationFinished) -> Option<Outcome> {
    let outcome = event.outcome?;
    if event.summary.archived {
        return None;
    }
    if event.habit && outcome != Outcome::Failed {
        return None;
    }
    Some(outcome)
}

/// The title, body and in-app sound of the notice for an ended turn.
fn turn_notice(
    summary: &Session,
    outcome: Outcome,
    body: &str,
) -> (String, String, Option<crate::sound::Cue>) {
    let provider = Kind::from_id(&summary.provider).label();
    let (title, unsaid, cue) = match outcome {
        Outcome::Done => (
            summary.title.clone(),
            format!("{provider} finished"),
            Some(crate::sound::Cue::Finished),
        ),
        Outcome::Failed => (
            tr_fmt("Failed: {title}", &[("title", &summary.title)]),
            tr_fmt("{provider} failed", &[("provider", &provider)]),
            None,
        ),
    };
    let body = if body.trim().is_empty() {
        unsaid
    } else {
        body.to_owned()
    };
    (title, body, cue)
}

impl Shell {
    /// Tracks whether the window is active, which decides how notices are
    /// delivered, and starts native notifications. Runs once, when the shell
    /// first renders into its window.
    pub(super) fn observe_notification_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.window_active = window.is_window_active();
        self.observations
            .push(cx.observe_window_activation(window, |this, window, cx| {
                this.window_active = window.is_window_active();
                if this.window_active {
                    this.refresh_projects(cx);
                    this.finish_exit_window_activated();

                    this.notification_state
                        .harness
                        .update(cx, |notice, cx| notice.check_if_due(cx));
                }
                this.refresh_notification_permission();
                cx.notify();
            }));
        self.start_native_notifications(cx);
    }
    pub(super) fn app_update_footer(&self, cx: &App) -> AnyElement {
        let state = &self.notification_state;
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .when(state.installed.read(cx).is_visible(), |d| {
                d.child(div().mx_2().mt_2().child(state.installed.clone()))
            })
            .when(state.updater.read(cx).actionable(), |d| {
                d.child(
                    div()
                        .mx_2()
                        .mt_2()
                        .child(updater::row(state.updater.clone(), cx)),
                )
            })
            .into_any_element()
    }
    pub(super) fn refresh_notification_permission(&mut self) {
        self.notification_state.permission_probe = Some(platform::permission());
    }

    /// Call from SessionChanged, so a turn beginning and ending between render
    /// frames still produces exactly one completion. Render sync shares the set.
    pub(super) fn notification_session_changed(&mut self, id: i64, cx: &mut Context<Self>) {
        self.process_notification_inputs(cx);
        self.sync_keep_awake(cx);
        let Some(view) = self.sessions.get(&id) else {
            return;
        };
        let chat = view.read(cx);
        if chat.responding() {
            self.notification_state.responding.insert(id);
            return;
        }
        let ended = self.notification_state.responding.remove(&id) && !chat.busy;
        let outcome = chat.turn_outcome(cx).filter(|_| ended);
        if outcome.is_none()
            || chat.summary.archived
            || self.orchestration_worker(id)
            || self
                .monos
                .as_ref()
                .is_some_and(|monos| monos.read(cx).is_mono_session(id))
        {
            // Ended with no finish to send, as when stopped.
            if ended {
                self.mobile_turn_ended(id);
            }
            return;
        }
        let summary = chat.summary.clone();
        let body = chat.notification_reply_body(cx);
        if let Some(outcome) = outcome {
            self.deliver_turn_notice(&summary, outcome, &body, cx);
        }
    }

    pub(super) fn bind_notices(&mut self, cx: &mut Context<Self>) {
        self.bind_linked_activity(cx);
        self.observations.push(cx.subscribe(
            &self.notification_state.updater,
            |this, _, event: &UpdaterEvent, cx| {
                match event {
                    UpdaterEvent::Error(error) => {
                        this.error = Some(error.clone());
                    }
                    UpdaterEvent::PeriodicTick => {
                        this.notification_state
                            .harness
                            .update(cx, |notice, cx| notice.check_if_due(cx));
                    }
                    UpdaterEvent::ConfirmInstall(_) | UpdaterEvent::Changed => {}
                }
                this.invalidate_chrome(cx);
                if let Some(settings) = &this.settings {
                    settings.update(cx, |_, cx| cx.notify());
                }
                cx.notify();
            },
        ));
        self.observations.push(cx.subscribe(
            &self.notification_state.harness,
            |this, _, event, cx| {
                if let HarnessUpdatesEvent::Updated(kind) = event {
                    for view in this.notification_chats(cx) {
                        if Kind::from_id(&view.read(cx).summary.provider) == *kind {
                            view.update(cx, |view, cx| {
                                view.refresh_models_after_harness_update(cx)
                            });
                        }
                    }
                    this.sync_settings(cx);
                }
                if let Some(settings) = &this.settings {
                    settings.update(cx, |_, cx| cx.notify());
                }
                cx.notify();
            },
        ));
        self.observations.push(cx.subscribe(
            &self.notification_state.approvals,
            |this, _, event, cx| match event {
                approvals::Action::OpenSession { session_id } => {
                    if let Ok(id) = session_id.parse() {
                        this.open_notice_target(Target::Session(id), cx);
                    }
                }
                approvals::Action::Decide {
                    session_id,
                    request_id,
                    decision,
                } => {
                    if let Ok(id) = session_id.parse()
                        && let Some(view) = this.notification_chat(id, cx)
                    {
                        view.update(cx, |view, cx| {
                            view.decide_notification_request(request_id, decision.clone(), cx);
                        });
                    }
                    cx.notify();
                }
            },
        ));
        self.observations.push(cx.subscribe(
            &self.notification_state.layout,
            |this, _, event, cx| {
                if matches!(event, LayoutNoticeEvent::Try) && this.workspace.classic_layout {
                    // Dismisses the notice and picks the default frame.
                    this.toggle_layout(cx);
                } else {
                    this.workspace.new_layout_prompt_dismissed = true;
                    this.persist(cx);
                    cx.notify();
                }
            },
        ));
        self.observations.push(cx.subscribe(
            &self.notification_state.reminders,
            |this, _, event, cx| match event {
                reminders::Action::Open { session_id, due_at } => this.open_notice_target(
                    Target::Reminder {
                        session_id: *session_id,
                        due_at: *due_at,
                    },
                    cx,
                ),
                reminders::Action::Dismiss { session_id, due_at } => {
                    this.clear_notification_reminder(*session_id, *due_at, cx)
                }
                reminders::Action::Snooze {
                    session_id,
                    expected_due_at,
                    due_at,
                } => this.snooze_notification_reminder(*session_id, *expected_due_at, *due_at, cx),
                reminders::Action::Retry => this.reload_notification_reminders(cx),
                reminders::Action::OpenSettings => {
                    cx.spawn(async move |this, cx| {
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.open_settings(crate::settings::Section::General, window, cx)
                        });
                    })
                    .detach();
                }
            },
        ));
        self.observations.push(cx.subscribe(
            &self.notification_state.installed,
            |this, _, event, cx| match event {
                AppUpdateEvent::Open(version) => this.open_whats_new(version.clone(), cx),
                AppUpdateEvent::Dismiss => {
                    this.notification_state
                        .installed
                        .update(cx, |notice, cx| notice.set_version(None, cx));
                    this.invalidate_chrome(cx);
                    cx.notify();
                }
            },
        ));
        self.observations.push(cx.subscribe(
            &self.notification_state.file_error,
            |this, _, _: &FileActionErrorEvent, cx| {
                this.notification_state
                    .file_error
                    .update(cx, |notice, cx| notice.set_message(None, cx));
                cx.notify();
            },
        ));
        if let Some(monos) = self.monos.clone() {
            self.observations.push(cx.subscribe(
                &monos,
                |this, _, _: &crate::monos::NotificationChanged, cx| {
                    this.process_notification_inputs(cx);
                    cx.notify()
                },
            ));
            self.observations.push(cx.subscribe(
                &monos,
                |this, _, event: &crate::monos::NotificationPosted, cx| {
                    this.notify_mobile_post(event.session, &event.body, cx)
                },
            ));
            self.observations.push(cx.subscribe(
                &monos,
                |this, _, event: &crate::monos::NotificationFinished, cx| {
                    if let Some(outcome) = should_deliver_mono_finished(event) {
                        this.deliver_turn_notice(&event.summary, outcome, &event.body, cx);
                    }
                },
            ));
        }
        let store = self.store.clone();
        let work = cx.background_executor().spawn(async move {
            locked(&store).and_then(|store| app_update::consume_installed_update(&store))
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Some(version)) = work.await {
                let _ = this.update(cx, |this, cx| {
                    this.notification_state
                        .installed
                        .update(cx, |notice, cx| notice.set_version(Some(version), cx));
                    this.invalidate_chrome(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn start_native_notifications(&mut self, cx: &mut Context<Self>) {
        platform::set_dock_badge(0);
        if platform::initialize() {
            self.notification_state.permission = Permission::Prompt;
            self.notification_state.permission_probe = Some(platform::permission());
        }
        self.notification_state.badge = 0;
        self.process_notification_inputs(cx);
        self.notification_state.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this
                    .update(cx, |this, cx| {
                        let permission = this
                            .notification_state
                            .permission_probe
                            .as_ref()
                            .and_then(|rx| rx.try_recv().ok());
                        if let Some(permission) = permission {
                            this.notification_state.permission_probe = None;
                            this.received_notification_permission(permission);
                            cx.notify();
                        }
                        for target in platform::drain_clicks() {
                            this.open_notice_target(target, cx);
                        }
                        this.poll_reminders(cx);
                        this.poll_linked_activity(cx);
                        // Scheduled mutes expire without a preference change;
                        // redraw when one does, not on every tick.
                        let passed = this
                            .workspace
                            .preferences
                            .notification_times_passed(natsu_core::time::now_ms());
                        if passed != this.notification_state.rule_times_passed {
                            this.notification_state.rule_times_passed = passed;
                            if !this.notification_state.approvals.read(cx).is_empty()
                                || this
                                    .notification_chats(cx)
                                    .iter()
                                    .any(|v| v.read(cx).needs_approval())
                            {
                                cx.notify();
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub(super) fn notification_chats(&self, cx: &App) -> Vec<Entity<Conversation>> {
        let mut views: Vec<_> = self.sessions.values().cloned().collect();
        if let Some(monos) = &self.monos {
            views.extend(monos.read(cx).all_notification_chats(cx));
        }
        let mut seen = HashSet::new();
        views.retain(|view| seen.insert(view.read(cx).summary.id));
        views.sort_by_key(|view| view.read(cx).summary.id);
        views
    }

    pub(super) fn notification_chat(&self, id: i64, cx: &App) -> Option<Entity<Conversation>> {
        self.sessions
            .get(&id)
            .cloned()
            .or_else(|| self.monos.as_ref()?.read(cx).notification_entity(id, cx))
    }

    /// Advance banners and the Dock badge while an occluded window skips render.
    fn process_notification_inputs(&mut self, cx: &mut Context<Self>) {
        let snapshots: Vec<_> = self
            .notification_chats(cx)
            .iter()
            .map(|view| {
                let chat = view.read(cx);
                SessionInputs {
                    session_id: chat.summary.id.to_string(),
                    title: chat.display_title().to_owned(),
                    provider: chat.summary.provider.clone(),
                    harness: Kind::from_id(&chat.summary.provider).label().to_owned(),
                    pending: chat.pending_notification_inputs(cx),
                    inbox_ask: false,
                    orchestration_worker: self.orchestration_worker(chat.summary.id),
                    conversation_focused: false,
                }
            })
            .collect();
        self.notification_state.approvals.update(cx, |notices, _| {
            notices.track_pending(&snapshots);
        });
        let badge = delivery::dock_badge_count(
            snapshots
                .iter()
                .filter_map(|s| Some((s.session_id.parse().ok()?, !s.pending.is_empty()))),
        );
        if badge != self.notification_state.badge {
            self.notification_state.badge = badge;
            platform::set_dock_badge(badge);
        }
        for (session, input) in self.notification_state.announcements.reconcile(&snapshots) {
            if let Ok(id) = session.session_id.parse()
                && let Some(view) = self.notification_chat(id, cx)
            {
                let summary = view.read(cx).summary.clone();
                let body = if input.kind == approvals::InputKind::Approval {
                    tr_fmt("Approve: {label}", &[("label", &input.label)])
                } else {
                    input.label
                };
                self.deliver_session_notice(
                    &summary,
                    input_category(input.kind),
                    &body,
                    Some(crate::sound::Cue::Input),
                    cx,
                );
            }
        }
    }

    pub(super) fn notice_session_visible(&self, id: i64, cx: &App) -> bool {
        if self.app_view_open() || self.settings.is_some() || self.search_page() {
            return false;
        }
        if self.mono_active(cx) {
            return self
                .monos
                .as_ref()
                .and_then(|m| m.read(cx).active_notification_session(cx))
                == Some(id);
        }
        self.workspace.active_tab().is_some_and(|tab| {
            self.workspace
                .layout(tab)
                .leaf_ids()
                .into_iter()
                .any(|pane| {
                    self.workspace.session_for_pane(pane) == id
                        && !self.workspace.is_detached_pane(pane)
                })
        })
    }

    pub(super) fn sync_notices(&mut self, window: &Window, cx: &mut Context<Self>) {
        let now = natsu_core::time::now_ms();
        // This runs on every Shell frame; borrow the preferences below instead
        // of cloning their JSON maps each time.
        let reminder_sound = self.workspace.preferences.reminder_sound;
        if self.notification_state.reminder_sound_enabled != reminder_sound {
            self.notification_state.reminder_sound_enabled = reminder_sound;
            if reminder_sound {
                self.notification_state.reminder_sound_enabled_at = now;
            }
        }
        let sounds = self.workspace.preferences.sounds;
        if self.notification_state.sounds_enabled != sounds {
            self.notification_state.sounds_enabled = sounds;
            if sounds {
                self.notification_state.sounds_enabled_at = now;
            }
        }
        let views = self.notification_chats(cx);
        let mut snapshots = Vec::new();
        let mut directories = HashMap::new();
        let mut completed = Vec::new();
        let mut quiet = Vec::new();
        let mut live_ids = HashSet::new();
        for view in views {
            let chat = view.read(cx);
            let id = chat.summary.id;
            live_ids.insert(id);
            if chat.responding() {
                self.notification_state.responding.insert(id);
            } else if self.notification_state.responding.remove(&id) && !chat.busy {
                if let Some(outcome) = chat.turn_outcome(cx)
                    && !chat.summary.archived
                    && !self.orchestration_worker(id)
                    && self.sessions.contains_key(&id)
                    && !self
                        .monos
                        .as_ref()
                        .is_some_and(|monos| monos.read(cx).is_mono_session(id))
                {
                    completed.push((
                        chat.summary.clone(),
                        outcome,
                        chat.notification_reply_body(cx),
                    ));
                } else {
                    // Ended with no finish to send, as when stopped.
                    quiet.push(id);
                }
            }
            directories.insert(id.to_string(), chat.summary.cwd.clone());
            let mono_visible = self.mono_active(cx) && self.notice_session_visible(id, cx);
            snapshots.push(SessionInputs {
                session_id: id.to_string(),
                title: chat.display_title().to_owned(),
                provider: chat.summary.provider.clone(),
                harness: Kind::from_id(&chat.summary.provider).label().to_owned(),
                pending: chat.pending_notification_inputs(cx),
                inbox_ask: false,
                orchestration_worker: self.orchestration_worker(id),
                conversation_focused: self.window_active
                    && (self.workspace.active == Some(id) || mono_visible)
                    && self.notice_session_visible(id, cx)
                    && chat.composer_focused(window, cx),
            });
        }
        self.notification_state
            .responding
            .retain(|id| live_ids.contains(id));
        for id in quiet {
            self.mobile_turn_ended(id);
        }
        let badge = delivery::dock_badge_count(
            snapshots
                .iter()
                .filter_map(|s| Some((s.session_id.parse().ok()?, !s.pending.is_empty()))),
        );
        if self.notification_state.badge != badge {
            self.notification_state.badge = badge;
            platform::set_dock_badge(badge);
        }
        let announcements = self.notification_state.announcements.reconcile(&snapshots);
        for (session, input) in announcements {
            if let Ok(id) = session.session_id.parse()
                && let Some(view) = self.notification_chat(id, cx)
            {
                let summary = view.read(cx).summary.clone();
                self.deliver_session_notice(
                    &summary,
                    input_category(input.kind),
                    &input.label,
                    Some(crate::sound::Cue::Input),
                    cx,
                );
            }
        }
        for (summary, outcome, body) in completed {
            self.deliver_turn_notice(&summary, outcome, &body, cx);
        }
        let prefs = &self.workspace.preferences;
        self.notification_state.approvals.update(cx, |notices, cx| {
            notices.sync(
                &snapshots,
                |session, at| {
                    let occurred = at
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis()
                        .min(u64::MAX as u128) as u64;
                    directories.get(&session.session_id).is_some_and(|cwd| {
                        prefs.allows_project_notification(cwd, "agentInput", Some(occurred), now)
                    })
                },
                cx,
            )
        });
        let due = self
            .reminders
            .iter()
            .filter(|r| r.due_at <= now)
            .filter_map(|r| {
                let summary = self.session_summaries.get(&r.session_id)?;
                prefs
                    .allows_project_notification(&summary.cwd, "reminders", Some(r.due_at), now)
                    .then(|| reminders::Snapshot {
                        session_id: r.session_id,
                        due_at: r.due_at,
                        title: summary.title.clone(),
                        project: project_name(&summary.cwd),
                        time_label: local_reminder_label(r.due_at),
                    })
            })
            .collect();
        let error = self.notification_state.reminder_error.clone();
        self.notification_state.reminders.update(cx, |notices, cx| {
            notices.sync(due, error, prefs.notifications, cx)
        });
        self.notification_state.layout.update(cx, |notice, cx| {
            notice.set_snapshot(
                !self.workspace.classic_layout,
                self.workspace.new_layout_prompt_dismissed,
                cx,
            )
        });
    }

    /// Machine-wide notice. Never include prompts, paths or session titles
    /// and do not forward a desktop resource warning to linked devices.
    pub(super) fn deliver_memory_notice(&self, notice: &crate::resource_pressure::MemoryNotice) {
        use crate::resource_pressure::MemoryNotice;
        let tag = Target::RunningWork.tag(0);
        let MemoryNotice::High(reading) = notice else {
            platform::dismiss(&tag);
            return;
        };
        if let Some(notification) = self.memory_notification(reading) {
            let _ = platform::show(notification);
        }
    }

    fn memory_notification(&self, reading: &str) -> Option<platform::Notification> {
        let prefs = &self.workspace.preferences;
        delivery::should_notify(
            prefs.notifications,
            self.notification_state.permission,
            self.window_active,
            true,
        )
        .then(|| platform::Notification {
            tag: Target::RunningWork.tag(0),
            subtitle: tr("Low available memory").into(),
            body: tr_fmt("{reasons} · Review running work", &[("reasons", &reading)]),
            sound: prefs.sounds,
        })
    }

    /// A turn ended. One setting covers both outcomes, here and on phones.
    fn deliver_turn_notice(
        &mut self,
        summary: &Session,
        outcome: Outcome,
        body: &str,
        cx: &mut Context<Self>,
    ) {
        let category = "agentFinished";
        self.notify_mobile(summary, category, body, cx);
        let (title, body, cue) = turn_notice(summary, outcome, body);
        self.dispatch_notice(
            summary,
            category,
            Target::Session(summary.id),
            title,
            &body,
            cue,
            cx,
        );
    }

    pub(super) fn deliver_automation_failure_notice(
        &mut self,
        automation_id: &str,
        automation_name: &str,
        cwd: &str,
        error: &str,
    ) {
        let now = natsu_core::time::now_ms();
        let prefs = &self.workspace.preferences;
        if !prefs.allows_project_notification(cwd, "agentFinished", Some(now), now) {
            return;
        }
        if !delivery::should_notify(
            prefs.notifications,
            self.notification_state.permission,
            self.window_active,
            true,
        ) {
            return;
        }
        self.notification_state.sequence = self.notification_state.sequence.wrapping_add(1);
        let title = if automation_name.trim().is_empty() {
            tr("Automation run failed").into()
        } else {
            tr_fmt("Failed: {title}", &[("title", &automation_name)])
        };
        let notice = platform::Notification {
            tag: format!("natsu-automation-failure:{automation_id}"),
            subtitle: title,
            body: delivery::clip_body(error),
            sound: self.notice_sound_allowed("agentFinished", now),
        };
        let _ = platform::show(notice);
    }

    fn deliver_session_notice(
        &mut self,
        summary: &Session,
        category: &str,
        body: &str,
        cue: Option<crate::sound::Cue>,
        cx: &mut Context<Self>,
    ) {
        self.notify_mobile(summary, category, body, cx);
        self.dispatch_notice(
            summary,
            // One setting here for both; phones have one for each.
            match category {
                "agentApproval" | "agentQuestion" => "agentInput",
                category => category,
            },
            Target::Session(summary.id),
            summary.title.clone(),
            body,
            cue,
            cx,
        );
    }

    pub(super) fn deliver_reminder_notice(&mut self, id: i64, due_at: u64, cx: &mut Context<Self>) {
        if let Some(summary) = self.session_summaries.get(&id).cloned() {
            self.dispatch_notice(
                &summary,
                "reminders",
                Target::Reminder {
                    session_id: id,
                    due_at,
                },
                tr("Session reminder").into(),
                &summary.title,
                Some(crate::sound::Cue::Reminder),
                cx,
            );
        }
    }

    pub(super) fn note_reminder_created(&mut self, cx: &mut Context<Self>) {
        let prefs = &self.workspace.preferences;
        let state = &mut self.notification_state;
        state.reminder_notifications_prompt = if prefs.hide_reminder_notification_prompt {
            None
        } else if !prefs.notifications {
            Some(ReminderNotificationsPrompt::Disabled)
        } else if state.permission == Permission::Denied {
            Some(ReminderNotificationsPrompt::PermissionDenied)
        } else if state.permission_probe.is_some() {
            Some(ReminderNotificationsPrompt::Checking)
        } else {
            None
        };
        cx.notify();
    }

    fn received_notification_permission(&mut self, permission: Permission) {
        self.notification_state.permission = permission;
        let prompt = &mut self.notification_state.reminder_notifications_prompt;
        if matches!(
            *prompt,
            Some(
                ReminderNotificationsPrompt::Checking
                    | ReminderNotificationsPrompt::PermissionDenied
            )
        ) {
            *prompt = (permission == Permission::Denied)
                .then_some(ReminderNotificationsPrompt::PermissionDenied);
        }
    }

    pub(super) fn reconcile_reminder_prompt(&mut self) {
        let prefs = &self.workspace.preferences;
        let prompt = &mut self.notification_state.reminder_notifications_prompt;
        let relevant = match *prompt {
            Some(ReminderNotificationsPrompt::Disabled) => !prefs.notifications,
            _ => prefs.notifications,
        };
        if prefs.hide_reminder_notification_prompt || !relevant {
            *prompt = None;
        }
    }

    fn enable_reminder_notifications(&mut self, cx: &mut Context<Self>) {
        self.workspace.preferences.notifications = true;
        self.apply_preferences(cx);
        self.sync_settings(cx);
        self.persist(cx);
        let state = &mut self.notification_state;
        state.reminder_notifications_prompt = Some(ReminderNotificationsPrompt::Checking);
        if state.permission == Permission::Prompt {
            #[cfg(not(test))]
            {
                state.permission_probe = Some(platform::request_permission());
            }
            #[cfg(test)]
            {
                let (tx, rx) = std::sync::mpsc::channel();
                tx.send(Permission::Granted).unwrap();
                state.permission_probe = Some(rx);
            }
        }
        cx.notify();
    }

    fn dismiss_reminder_notifications_prompt(&mut self, cx: &mut Context<Self>) {
        if self
            .notification_state
            .reminder_notifications_prompt
            .take()
            .is_some()
        {
            cx.notify();
        }
    }

    fn reminder_notifications_notice(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let prompt = self.notification_state.reminder_notifications_prompt?;
        let (message, action) = match prompt {
            ReminderNotificationsPrompt::Checking => return None,
            ReminderNotificationsPrompt::Disabled => (
                tr("Notifications are off, so this reminder will only show inside Natsu."),
                div()
                    .id("enable-reminder-notifications")
                    .debug_selector(|| "enable-reminder-notifications".into())
                    .role(Role::Button)
                    .aria_label(tr("Turn on"))
                    .cursor_pointer()
                    .rounded_md()
                    .bg(content(0.1))
                    .hover(|s| s.bg(content(0.15)))
                    .px_2()
                    .py_1()
                    .text_size(px(12.))
                    .text_color(content(0.95))
                    .child(tr("Turn on"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.enable_reminder_notifications(cx);
                    })),
            ),
            ReminderNotificationsPrompt::PermissionDenied => (
                tr(
                    "System notifications are blocked, so this reminder will only show inside Natsu.",
                ),
                div()
                    .id("open-reminder-notification-settings")
                    .debug_selector(|| "open-reminder-notification-settings".into())
                    .role(Role::Button)
                    .aria_label(tr("Open System Settings"))
                    .cursor_pointer()
                    .rounded_md()
                    .bg(content(0.1))
                    .hover(|s| s.bg(content(0.15)))
                    .px_2()
                    .py_1()
                    .text_size(px(12.))
                    .text_color(content(0.95))
                    .child(tr("Open System Settings"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        #[cfg(not(test))]
                        let _ = platform::open_settings();
                        this.refresh_notification_permission();
                        this.dismiss_reminder_notifications_prompt(cx);
                    })),
            ),
        };
        Some(
            div()
                .id("reminder-notifications-prompt")
                .debug_selector(|| "reminder-notifications-prompt".into())
                .role(Role::Status)
                .w_full()
                .p_3()
                .rounded_lg()
                .bg(pane_fill())
                .border_1()
                .border_color(content(0.15))
                .text_size(px(13.))
                .text_color(content(1.))
                .shadow_lg()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(message))
                        .child(
                            icon_button(
                                "dismiss-reminder-notifications-prompt",
                                tr("Dismiss"),
                                "close",
                            )
                            .debug_selector(|| "dismiss-reminder-notifications-prompt".into())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dismiss_reminder_notifications_prompt(cx);
                            })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(action)
                        .child(
                            div()
                                .id("hide-reminder-prompt")
                                .debug_selector(|| "hide-reminder-prompt".into())
                                .role(Role::Button)
                                .aria_label(tr("Don't prompt again"))
                                .cursor_pointer()
                                .rounded_md()
                                .hover(|s| s.bg(content(0.15)))
                                .px_2()
                                .py_1()
                                .text_size(px(12.))
                                .child(tr("Don't prompt again"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workspace.preferences.hide_reminder_notification_prompt =
                                        true;
                                    this.dismiss_reminder_notifications_prompt(cx);
                                    this.sync_settings(cx);
                                    this.persist(cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    fn notice_sound_allowed(&self, category: &str, occurred: u64) -> bool {
        let prefs = &self.workspace.preferences;
        prefs.sounds
            && occurred >= self.notification_state.sounds_enabled_at
            && (category != "reminders"
                || (prefs.reminder_sound
                    && occurred >= self.notification_state.reminder_sound_enabled_at))
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_notice(
        &mut self,
        summary: &Session,
        category: &str,
        target: Target,
        title: String,
        body: &str,
        cue: Option<crate::sound::Cue>,
        cx: &mut Context<Self>,
    ) {
        let now = natsu_core::time::now_ms();
        let occurred = match target {
            Target::Session(_) | Target::RunningWork => now,
            Target::Reminder { due_at, .. } => due_at,
        };
        let prefs = &self.workspace.preferences;
        if !prefs.allows_project_notification(&summary.cwd, category, Some(occurred), now) {
            return;
        }
        let foreground = self.foreground_detached(summary.id, cx);
        let notify = delivery::should_notify(
            prefs.notifications,
            self.notification_state.permission,
            self.window_active || foreground,
            category != "reminders" && (foreground || self.notice_session_visible(summary.id, cx)),
        );
        let sound = self.notice_sound_allowed(category, occurred);
        if !notify {
            if sound && let Some(cue) = cue {
                crate::sound::play(cue);
            }
            return;
        }
        self.notification_state.sequence = self.notification_state.sequence.wrapping_add(1);
        let notice = platform::Notification {
            tag: target.tag(self.notification_state.sequence),
            subtitle: title,
            body: delivery::clip_body(body),
            sound,
        };
        #[cfg(not(test))]
        let receiver = platform::show(notice);
        #[cfg(test)]
        let receiver = if category == "reminders" {
            let (sounds, reply) = &mut self.notification_state.reminder_dispatch;
            sounds.push(notice.sound);
            let (tx, rx) = std::sync::mpsc::channel();
            if let Some(reply) = reply {
                tx.send(reply.clone()).unwrap();
            }
            rx
        } else {
            platform::show(notice)
        };
        let directory = summary.cwd.clone();
        let category = category.to_owned();
        let work = cx
            .background_executor()
            .spawn(async move { receiver.recv_timeout(Duration::from_secs(5)).ok() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, _| {
                let now = natsu_core::time::now_ms();
                let prefs = &this.workspace.preferences;
                // A late OS delivery can still ring after a timeout.
                if (matches!(result, Some(Err(_))) || (result.is_none() && category != "reminders"))
                    && sound
                    && this.notice_sound_allowed(&category, occurred)
                    && prefs.allows_project_notification(&directory, &category, Some(occurred), now)
                    && let Some(cue) = cue
                {
                    crate::sound::play(cue);
                }
            });
        })
        .detach();
    }

    fn open_notice_target(&mut self, target: Target, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let _ = this.update_in(cx, |this, window, cx| {
                let id = match target {
                    Target::RunningWork => {
                        #[cfg(all(windows, not(test)))]
                        super::tray_window::show(window, cx);
                        window.activate_window();
                        this.resources
                            .update(cx, |monitor, cx| monitor.open(window, cx));
                        cx.notify();
                        return;
                    }
                    Target::Session(id) => id,
                    Target::Reminder { session_id, due_at } => {
                        this.clear_notification_reminder(session_id, due_at, cx);
                        session_id
                    }
                };
                if this.focus_detached(id, cx) {
                    return;
                }
                this.close_settings(window, cx);
                this.leave_app_views(cx);
                this.leave_app_search(cx);
                if let Some(monos) = this.monos.clone()
                    && monos.update(cx, |m, cx| m.open_notification_session(id, window, cx))
                {
                    #[cfg(all(windows, not(test)))]
                    super::tray_window::show(window, cx);
                    window.activate_window();
                    return;
                }
                // Habit runs share their live Conversation with the Mono
                // manager. Adopt that entity so controls answer the running
                // provider, rather than constructing a disconnected history.
                if !this.sessions.contains_key(&id)
                    && let Some(view) = this.notification_chat(id, cx)
                {
                    let summary = view.read(cx).summary.clone();
                    this.session_summaries.insert(id, summary.clone());
                    this.session_marks
                        .insert(id, cx.new(|_| SessionMark::new(summary.provider.clone())));
                    this.tab_marks
                        .insert(id, cx.new(|_| SessionMark::tab(summary.provider.clone())));
                    this.observations.push(cx.subscribe(
                        &view,
                        move |this, _, _: &SessionChanged, cx| {
                            this.refresh_session_mark(id, cx);
                            this.notification_session_changed(id, cx);
                            this.invalidate_chrome(cx);
                            cx.notify();
                        },
                    ));
                    this.sessions.insert(id, view);
                    if !this.order.contains(&id) {
                        this.order.push(id);
                    }
                }
                if this.session_summaries.contains_key(&id) {
                    // `open` normally dismisses today's due reminder. A stale
                    // OS target must preserve a newer occurrence instead.
                    let newer = match target {
                        Target::Reminder { due_at, .. } => this
                            .reminders
                            .iter()
                            .find(|r| r.session_id == id && r.due_at != due_at)
                            .cloned(),
                        _ => None,
                    };
                    if newer.is_some() {
                        this.reminders.retain(|r| r.session_id != id);
                    }
                    this.close_settings(window, cx);
                    this.open(id, window, cx);
                    if let Some(newer) = newer {
                        this.reminders.push(newer);
                    }
                    #[cfg(all(windows, not(test)))]
                    super::tray_window::show(window, cx);
                    window.activate_window();
                }
            });
        })
        .detach();
    }

    pub(super) fn clear_notification_reminder(
        &mut self,
        id: i64,
        expected: u64,
        cx: &mut Context<Self>,
    ) {
        let removed = self
            .reminders
            .iter()
            .find(|r| r.session_id == id && r.due_at == expected)
            .cloned();
        self.reminders
            .retain(|r| !(r.session_id == id && r.due_at == expected));
        platform::dismiss(
            &Target::Reminder {
                session_id: id,
                due_at: expected,
            }
            .tag(0),
        );
        let store = self.store.clone();
        let previous = self.group_writes.take();
        self.group_writes = Some(cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let work = cx.background_executor().spawn(async move {
                locked(&store).and_then(|s| s.clear_reminders(&[id], Some(expected)))
            });
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Err(error) => {
                        if let Some(removed) = removed
                            && !this.reminders.iter().any(|r| r.session_id == id)
                        {
                            this.reminders.push(removed);
                        }
                        this.notification_state.reminder_error = Some(error);
                    }
                    Ok(()) => this.notification_state.reminder_error = None,
                }
                this.invalidate_chrome(cx);
                cx.notify();
            });
        }));
        self.invalidate_chrome(cx);
        cx.notify();
    }

    fn snooze_notification_reminder(
        &mut self,
        id: i64,
        expected: u64,
        due_at: u64,
        cx: &mut Context<Self>,
    ) {
        if !self
            .reminders
            .iter()
            .any(|r| r.session_id == id && r.due_at == expected)
        {
            return;
        }
        let store = self.store.clone();
        let previous = self.group_writes.take();
        self.group_writes = Some(cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let work = cx.background_executor().spawn(async move {
                locked(&store).and_then(|s| s.snooze_reminder_if(id, expected, due_at))
            });
            let result = work.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(_) => {
                    platform::dismiss(
                        &Target::Reminder {
                            session_id: id,
                            due_at: expected,
                        }
                        .tag(0),
                    );
                    this.notification_state.reminder_error = None;
                    this.reload_notification_reminders(cx);
                }
                Err(error) => {
                    this.notification_state.reminder_error = Some(error);
                    cx.notify();
                }
            });
        }));
    }

    fn reload_notification_reminders(&mut self, cx: &mut Context<Self>) {
        let expected_snapshot = self.reminders.clone();
        let store = self.store.clone();
        let previous = self.group_writes.take();
        self.group_writes = Some(cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let work = cx
                .background_executor()
                .spawn(async move { locked(&store).and_then(|s| s.reminders()) });
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(reminders) => {
                        // Preserve a newer optimistic schedule/cancel while its
                        // ordered write waits behind this reload operation.
                        if this.reminders == expected_snapshot {
                            this.reminders = reminders;
                        }
                        this.notification_state.reminder_error = None;
                        this.poll_reminders(cx);
                    }
                    Err(error) => this.notification_state.reminder_error = Some(error),
                }
                this.invalidate_chrome(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn open_whats_new(&mut self, version: String, cx: &mut Context<Self>) {
        let view = cx.new(|cx| WhatsNew::new(version.clone(), cx));
        let weak = view.downgrade();
        let store = self.store.clone();
        let work = cx.background_executor().spawn(async move {
            locked(&store).and_then(|store| store.setting("natsu.nativeReleaseNotes"))
        });
        cx.spawn(async move |_, cx| {
            if let Ok(Some(raw)) = work.await
                && let Ok(notes) = serde_json::from_str::<serde_json::Value>(&raw)
                && notes["version"].as_str() == Some(version.as_str())
                && let Some(body) = notes["body"].as_str()
            {
                let _ = weak.update(cx, |view, cx| view.set_release_notes(body, cx));
            }
        })
        .detach();
        let events = cx.subscribe(&view, |this, _, _: &WhatsNewEvent, cx| {
            this.notification_state.whats_new = None;
            cx.notify();
        });
        self.notification_state.whats_new = Some((view, events, cx.focus_handle()));
        cx.notify();
    }

    pub(super) fn notices_overlay(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.notification_state;
        let mono_error = self.monos.as_ref().and_then(|monos| {
            monos
                .read(cx)
                .error
                .clone()
                .map(|message| (monos.clone(), message))
        });
        let stack = div()
            .id("notification-stack")
            .absolute()
            .top(px(12.))
            .right(px(12.))
            .w(px(360.))
            .max_w(px((self.viewport_width - 24.).max(0.)))
            .flex()
            .flex_col()
            .items_end()
            .gap(px(8.))
            .child(state.region.probe())
            .children(self.finish_exit_notice(cx))
            .children(self.archive_notice(cx))
            .children(self.reminder_notifications_notice(cx))
            .when_some(self.error.clone(), |stack, message| {
                stack.child(errors::card(
                    "app-error",
                    message,
                    icon_button("dismiss-error", tr("Dismiss error"), "close")
                        .debug_selector(|| "dismiss-error".into())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.error = None;
                            cx.notify();
                        })),
                ))
            })
            .when_some(mono_error, |stack, (monos, message)| {
                stack.child(errors::card(
                    "mono-error",
                    message,
                    icon_button("mono-error-close", tr("Dismiss Mono error"), "close")
                        .debug_selector(|| "mono-error-close".into())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            monos.update(cx, |monos, cx| monos.dismiss_error(cx));
                        })),
                ))
            })
            .when(state.file_error.read(cx).is_visible(), |stack| {
                stack.child(state.file_error.clone())
            })
            .when(!state.reminders.read(cx).is_empty(), |d| {
                d.child(
                    div()
                        .w(px(320.))
                        .max_w_full()
                        .child(state.reminders.clone()),
                )
            })
            .when(state.harness.read(cx).is_visible(), |d| {
                d.child(div().w(px(340.)).max_w_full().child(state.harness.clone()))
            })
            .when(state.layout.read(cx).is_visible(), |d| {
                d.child(div().w(px(340.)).max_w_full().child(state.layout.clone()))
            })
            .when(!state.approvals.read(cx).is_empty(), |d| {
                d.child(
                    div()
                        .w(px(360.))
                        .max_w_full()
                        .child(state.approvals.clone()),
                )
            });
        // Toasts remain actionable above dialogs, including Mono settings.
        gpui::deferred(stack).with_priority(110).into_any_element()
    }

    pub(super) fn notice_modals(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut elements = Vec::new();
        if let Some((view, _, focus)) = &self.notification_state.whats_new {
            let view = view.clone();
            let focus = focus.clone();
            if !focus.contains_focused(window, cx) {
                window.focus(&focus, cx);
            }
            elements.push(
                div()
                    .id("whats-new-overlay")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::modal::scrim("whats-new-scrim"))
                    .track_focus(&focus)
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            this.notification_state.whats_new = None;
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.notification_state.whats_new = None;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(view),
                    )
                    .into_any_element(),
            );
        }
        elements
    }
}

impl Shell {
    fn bind_linked_activity(&mut self, cx: &mut Context<Self>) {
        self.observations.push(cx.subscribe(
            &self.notification_state.github,
            |this, _, event, cx| {
                match event {
                    GithubActivityEvent::Acknowledged(seen) => {
                        let seen = seen.clone();
                        let store = this.store.clone();
                        let previous = this.notification_state.linked_seen_writes.take();
                        this.notification_state.linked_seen_writes =
                            Some(cx.spawn(async move |_, cx| {
                                if let Some(previous) = previous {
                                    previous.await;
                                }
                                cx.background_executor()
                                    .spawn(async move {
                                        let _ = locked(&store)
                                            .and_then(|s| github_activity::save_seen(&s, &seen));
                                    })
                                    .await;
                            }));
                    }
                    GithubActivityEvent::Changed => {
                        this.observe_linked_activity(cx);
                        this.sync_linked_activity(cx);
                    }
                }
                cx.notify();
            },
        ));
        let store = self.store.clone();
        let metadata = self.workspace.desktop_preferences_metadata.clone();
        let work = cx.background_executor().spawn(async move {
            locked(&store)
                .and_then(|s| github_activity::load_seen_with_metadata(&s, metadata.as_ref()))
        });
        cx.spawn(async move |this, cx| {
            let seen = work.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.notification_state
                    .github
                    .update(cx, |feed, _| feed.restore_seen(seen));
                this.notification_state.linked_seen_ready = true;
                this.poll_linked_activity(cx);
            });
        })
        .detach();
    }

    fn poll_linked_activity(&mut self, cx: &mut Context<Self>) {
        if self.notification_state.linked_seen_ready
            && self
                .notification_state
                .linked_last_poll
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(60))
            && self.notification_state.github.read(cx).ready_to_poll()
        {
            self.notification_state.linked_last_poll = Some(std::time::Instant::now());
            let mut sessions = self.session_summaries.clone();
            for view in self.notification_chats(cx) {
                let summary = view.read(cx).summary.clone();
                sessions.insert(summary.id, summary);
            }
            self.notification_state.github.update(cx, |feed, cx| {
                feed.poll(sessions.into_values().collect(), cx)
            });
        }
        let pending = self.notification_state.linked_cleanup.clone();
        for (id, action) in pending {
            if self.archiving.contains(&id) || self.deleting.contains(&id) {
                continue;
            }
            let success = match action {
                Cleanup::Archive => self.session_summaries.get(&id).is_some_and(|s| s.archived),
                Cleanup::Delete => !self.session_summaries.contains_key(&id),
            };
            self.notification_state.linked_cleanup.remove(&id);
            if let Some(notice) = self.notification_state.linked.get(&id).cloned() {
                notice.update(cx, |notice, cx| notice.finish_cleanup(success, cx));
            }
            if success {
                self.notification_state
                    .github
                    .update(cx, |feed, cx| feed.acknowledge(id, cx));
            }
        }
    }

    fn linked_activity_allowed(&self, card: &github_activity::Card) -> bool {
        let project = format!(
            "repository:github.com/{}",
            card.item.repo.trim().to_lowercase()
        );
        let category = if card.item.kind == "pr" {
            "pullRequests"
        } else {
            "issues"
        };
        let occurred = u64::try_from(card.updated_at).ok();
        occurred.is_some()
            && self.workspace.preferences.allows_notification_project(
                &project,
                category,
                occurred,
                natsu_core::time::now_ms(),
            )
    }

    fn observe_linked_activity(&mut self, cx: &mut Context<Self>) {
        let cards: Vec<_> = self
            .notification_state
            .github
            .read(cx)
            .cards
            .values()
            .cloned()
            .collect();
        for card in cards {
            let key = format!(
                "{}:{}:{}:{}",
                card.session,
                card.item.repo.to_lowercase(),
                card.item.kind,
                card.item.number
            );
            let previous = self.notification_state.linked_revisions.get(&key).copied();
            self.notification_state
                .linked_revisions
                .insert(key, previous.unwrap_or(0).max(card.updated_at));
            // The first successful feed is a baseline, never a new-activity
            // announcement. Acknowledgment and local-turn cutoffs are applied
            // by the feed before a card enters this collection.
            let newly_changed = self.notification_state.linked_primed
                && previous.is_none_or(|at| card.updated_at > at);
            let occurred = u64::try_from(card.updated_at).unwrap_or(0);
            if newly_changed
                && !card.details_error
                && self.linked_activity_allowed(&card)
                && self.workspace.preferences.sounds
                && occurred >= self.notification_state.sounds_enabled_at
                && occurred >= self.notification_state.linked_started_at
            {
                // React uses a deduplicated chime, without an OS/banner here.
                crate::sound::play(crate::sound::Cue::LinkedActivity);
            }
        }
        self.notification_state.linked_primed = true;
    }

    fn sync_linked_activity(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.notification_state.linked.keys().copied().collect();
        for id in ids {
            let card = self
                .notification_state
                .github
                .read(cx)
                .cards
                .get(&id)
                .filter(|card| self.linked_activity_allowed(card))
                .cloned();
            let can_cleanup = self.session_summaries.get(&id).is_some_and(|s| !s.archived);
            if let Some(notice) = self.notification_state.linked.get(&id) {
                notice.update(cx, |notice, cx| {
                    notice.set_snapshot(card, can_cleanup, can_cleanup, cx)
                });
            }
        }
    }

    /// The pane host positions the returned card at top/right 12px, clipped to
    /// the exact session surface, so split chats and Mono sessions stay scoped.
    pub(super) fn linked_notice(
        &mut self,
        id: i64,
        cx: &mut Context<Self>,
    ) -> Option<Entity<LinkedActivity>> {
        let card = self
            .notification_state
            .github
            .read(cx)
            .cards
            .get(&id)
            .filter(|card| self.linked_activity_allowed(card))
            .cloned()?;
        let can_cleanup = self.session_summaries.get(&id).is_some_and(|s| !s.archived);
        if let Some(notice) = self.notification_state.linked.get(&id) {
            notice.update(cx, |notice, cx| {
                notice.set_snapshot(Some(card), can_cleanup, can_cleanup, cx)
            });
            return Some(notice.clone());
        }
        let notice = cx.new(|cx| {
            let mut notice = LinkedActivity::new();
            notice.set_snapshot(Some(card), can_cleanup, can_cleanup, cx);
            notice
        });
        self.observations
            .push(cx.subscribe(&notice, |this, _, event, cx| {
                this.handle_linked_activity(event.clone(), cx)
            }));
        self.notification_state.linked.insert(id, notice.clone());
        Some(notice)
    }

    fn handle_linked_activity(&mut self, event: LinkedActivityEvent, cx: &mut Context<Self>) {
        match event {
            LinkedActivityEvent::Acknowledge(id) | LinkedActivityEvent::Dismiss(id) => {
                self.notification_state
                    .github
                    .update(cx, |feed, cx| feed.acknowledge(id, cx));
            }
            LinkedActivityEvent::OpenUrl(url) => cx.open_url(&url),
            LinkedActivityEvent::OpenDiscussion(id) => {
                // A native threaded discussion pane is not implemented yet.
                if let Some(item) = self
                    .session_summaries
                    .get(&id)
                    .and_then(|s| s.work_item.as_ref())
                {
                    cx.open_url(&item.url);
                }
            }
            LinkedActivityEvent::AddToChat(id, prompt) => {
                cx.spawn(async move |this, cx| {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.close_settings(window, cx);
                        let opened_mono = this.monos.clone().is_some_and(|monos| {
                            monos.update(cx, |m, cx| m.open_notification_session(id, window, cx))
                        });
                        if !opened_mono {
                            this.open(id, window, cx);
                        }
                        if let Some(view) = this.notification_chat(id, cx) {
                            let input = view.read(cx).input.clone();
                            if !input.read(cx).is_composing() {
                                input.update(cx, |input, cx| {
                                    let draft = input.content.to_string();
                                    let separator = if draft.is_empty() || draft.ends_with("\n\n") {
                                        ""
                                    } else if draft.ends_with('\n') {
                                        "\n"
                                    } else {
                                        "\n\n"
                                    };
                                    input.set_text(
                                        format!("{draft}{separator}{}\n\n", prompt.trim()),
                                        cx,
                                    );
                                });
                                window.focus(&input.focus_handle(cx), cx);
                            }
                        }
                        #[cfg(all(windows, not(test)))]
                        super::tray_window::show(window, cx);
                        window.activate_window();
                        cx.notify();
                    });
                })
                .detach();
            }
            LinkedActivityEvent::Archive(id) => {
                cx.spawn(async move |this, cx| {
                    if let Ok(decision) = this.update_in(cx, |this, window, cx| {
                        this.request_archive_sessions(vec![id], window, cx)
                    }) {
                        decision.await;
                    }
                    let _ = this.update(cx, |this, cx| {
                        if this.archiving.contains(&id)
                            || this.session_summaries.get(&id).is_some_and(|s| s.archived)
                        {
                            this.notification_state
                                .linked_cleanup
                                .insert(id, Cleanup::Archive);
                        } else if let Some(notice) = this.notification_state.linked.get(&id) {
                            notice.update(cx, |notice, cx| notice.finish_cleanup(false, cx));
                        }
                    });
                })
                .detach();
            }
            LinkedActivityEvent::Delete(id) => {
                cx.spawn(async move |this, cx| {
                    let prompt = this.update_in(cx, |_, window, cx| {
                        window.prompt(
                            gpui::PromptLevel::Critical,
                            tr("Delete this conversation permanently?"),
                            Some(tr("Its messages and saved settings will be removed.")),
                            &crate::modal::confirm_buttons(tr("Delete")),
                            cx,
                        )
                    });
                    let confirmed = match prompt {
                        Ok(prompt) => matches!(prompt.await, Ok(0)),
                        Err(_) => false,
                    };
                    let _ = this.update_in(cx, |this, window, cx| {
                        if confirmed {
                            this.delete_session(id, window, cx);
                        }
                        if this.deleting.contains(&id) {
                            this.notification_state
                                .linked_cleanup
                                .insert(id, Cleanup::Delete);
                        } else if let Some(notice) = this.notification_state.linked.get(&id) {
                            notice.update(cx, |notice, cx| notice.finish_cleanup(false, cx));
                        }
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    #[gpui::test]
    fn cancelling_linked_archive_keeps_the_turn_and_releases_cleanup(cx: &mut TestAppContext) {
        let (window, _, id) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.sessions[&id].update(cx, |s, _| s.busy = true);
                shell.handle_linked_activity(LinkedActivityEvent::Archive(id), cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                let session = shell.sessions[&id].read(cx);
                assert!(session.busy && !session.summary.archived);
                assert!(!shell.notification_state.linked_cleanup.contains_key(&id));
            })
            .unwrap();
    }

    #[gpui::test]
    fn memory_notifications_follow_settings_and_open_running_work(cx: &mut TestAppContext) {
        let (window, _, _) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.window_active = false;
                shell.notification_state.permission = Permission::Granted;
                shell.workspace.preferences.notifications = false;
                assert!(shell.memory_notification("RAM 96%").is_none());
                shell.workspace.preferences.notifications = true;
                shell.notification_state.permission = Permission::Denied;
                assert!(shell.memory_notification("RAM 96%").is_none());
                shell.notification_state.permission = Permission::Granted;
                shell.window_active = true;
                assert!(shell.memory_notification("RAM 96%").is_none());
                shell.window_active = false;
                shell.workspace.preferences.sounds = false;
                let notice = shell.memory_notification("RAM 96%").unwrap();
                assert!(!notice.sound);
                assert!(notice.body.contains("RAM 96%"));
                let target = Target::from_tag(&notice.tag).unwrap();
                assert_eq!(target, Target::RunningWork);
                shell.open_notice_target(target, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(shell.resources.read(cx).is_open())
            })
            .unwrap();
    }

    #[gpui::test]
    fn error_cards_share_top_right_stack_and_dismiss_independently(cx: &mut TestAppContext) {
        let (window, _, _) = crate::shell::tests::window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        let body = visual.debug_bounds("main-pane-frame").unwrap();
        window
            .update(visual, |shell, _, cx| {
                shell.error = Some("Could not save workspace".into());
                shell
                    .notification_state
                    .file_error
                    .update(cx, |notice, cx| {
                        notice.set_message(Some("Could not rename file".into()), cx);
                    });
                cx.notify();
            })
            .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        let app = visual.debug_bounds("app-error").unwrap();
        let file = visual.debug_bounds("file-action-error").unwrap();
        let viewport = window.update(visual, |_, w, _| w.viewport_size()).unwrap();
        assert_eq!(app.top(), px(12.));
        assert_eq!(app.right(), viewport.width - px(12.));
        assert_eq!(app.size.width, px(360.));
        assert_eq!(file.size.width, app.size.width);
        assert_eq!(file.right(), app.right());
        assert_eq!(file.top(), app.bottom() + px(8.));
        assert_eq!(visual.debug_bounds("main-pane-frame").unwrap(), body);

        let close = visual.debug_bounds("dismiss-error").unwrap();
        visual.simulate_click(close.center(), Default::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("app-error").is_none());
        assert_eq!(
            visual.debug_bounds("file-action-error").unwrap().top(),
            px(12.)
        );

        visual.simulate_resize(gpui::size(px(300.), px(800.)));
        visual.run_until_parked();
        visual.refresh().unwrap();
        let file = visual.debug_bounds("file-action-error").unwrap();
        assert_eq!(file.left(), px(12.));
        assert_eq!(file.right(), px(288.));
        let close = visual.debug_bounds("dismiss-file-action-error").unwrap();
        visual.simulate_click(close.center(), Default::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("file-action-error").is_none());
        window
            .update(visual, |shell, _, cx| {
                assert!(shell.error.is_none());
                assert!(!shell.notification_state.file_error.read(cx).is_visible());
            })
            .unwrap();
    }

    #[gpui::test]
    fn dismissing_installed_update_does_not_open_whats_new(cx: &mut TestAppContext) {
        let (window, _, _) = crate::shell::tests::window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        window
            .update(visual, |shell, _, cx| {
                shell.notification_state.installed.update(cx, |notice, cx| {
                    notice.set_version(Some("1.2.3".into()), cx)
                });
                shell.invalidate_chrome(cx);
                cx.notify();
            })
            .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        let close = visual.debug_bounds("dismiss-installed-update").unwrap();
        visual.simulate_click(close.center(), Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, cx| {
                assert!(!shell.notification_state.installed.read(cx).is_visible());
                assert!(shell.notification_state.whats_new.is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn due_reminder_plays_cue_under_sounds_and_project_mute_rules(cx: &mut TestAppContext) {
        let (window, id, _) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                let due_at = natsu_core::time::now_ms();
                let cwd = shell.session_summaries[&id].cwd.clone();
                shell.window_active = false;
                shell.workspace.preferences.notifications = false;
                shell.workspace.preferences.sounds = true;
                shell.notification_state.sounds_enabled = true;
                shell.notification_state.sounds_enabled_at = 0;
                shell.notification_state.permission = Permission::Prompt;

                let _ = crate::sound::take_played();
                shell.deliver_reminder_notice(id, due_at, cx);
                assert_eq!(
                    crate::sound::take_played(),
                    vec![crate::sound::Cue::Reminder]
                );

                assert!(
                    shell
                        .notification_state
                        .reminder_notifications_prompt
                        .is_none()
                );
                shell.workspace.preferences.reminder_sound = false;
                shell.deliver_reminder_notice(id, due_at, cx);
                assert!(crate::sound::take_played().is_empty());
                assert!(shell.notice_sound_allowed("agentFinished", due_at));
                shell.workspace.preferences.reminder_sound = true;
                shell.notification_state.reminder_sound_enabled_at = due_at + 1;
                shell.deliver_reminder_notice(id, due_at, cx);
                shell.notification_state.reminder_sound_enabled_at = 0;
                shell.notification_state.sounds_enabled_at = due_at + 1;
                shell.deliver_reminder_notice(id, due_at, cx);
                shell.notification_state.sounds_enabled_at = 0;
                assert!(crate::sound::take_played().is_empty());

                let project = shell
                    .workspace
                    .preferences
                    .known_notification_project_id(&cwd)
                    .unwrap();
                for rule in [
                    serde_json::json!({"disabled":["reminders"]}),
                    serde_json::json!({"mutedUntil":due_at + 60_000}),
                    serde_json::json!({"mutedUntil":due_at}),
                    serde_json::json!({"enabledAfter":{"reminders":due_at}}),
                ] {
                    shell.workspace.preferences.project_notifications =
                        serde_json::json!({(project.clone()):rule});
                    shell.deliver_reminder_notice(id, due_at - 1, cx);
                    assert!(crate::sound::take_played().is_empty());
                }
                shell.workspace.preferences.project_notifications = serde_json::json!({});

                // Turning off Sounds silences the reminder cue.
                shell.workspace.preferences.sounds = false;
                shell.deliver_reminder_notice(id, due_at, cx);
                assert!(crate::sound::take_played().is_empty());

                // Muting the project silences the reminder cue even when Sounds is on.
                shell.workspace.preferences.sounds = true;
                shell
                    .workspace
                    .preferences
                    .mute_notification_project(&cwd, None);
                shell.deliver_reminder_notice(id, due_at, cx);
                assert!(crate::sound::take_played().is_empty());

                // Resuming the project allows fallback cue when OS permission is Denied.
                shell
                    .workspace
                    .preferences
                    .resume_notification_project(&cwd);
                std::thread::sleep(Duration::from_millis(2));
                shell.workspace.preferences.notifications = true;
                shell.notification_state.permission = Permission::Denied;
                let after_resume = natsu_core::time::now_ms();
                shell.deliver_reminder_notice(id, after_resume, cx);
                assert_eq!(
                    crate::sound::take_played(),
                    vec![crate::sound::Cue::Reminder]
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn reminder_native_sound_has_only_one_owner(cx: &mut TestAppContext) {
        let (window, id, _) = crate::shell::tests::window(cx);
        for (enabled, reply, fallback) in [
            (true, Some(Ok(())), false),
            (true, None, false),
            (true, Some(Err(String::new())), true),
            (false, Some(Err(String::new())), false),
        ] {
            window
                .update(cx, |shell, _, cx| {
                    shell.workspace.preferences.notifications = true;
                    shell.workspace.preferences.reminder_sound = enabled;
                    shell.notification_state.permission = Permission::Granted;
                    shell.notification_state.reminder_dispatch = (Vec::new(), reply);
                    let _ = crate::sound::take_played();
                    shell.deliver_reminder_notice(id, natsu_core::time::now_ms(), cx);
                    assert_eq!(shell.notification_state.reminder_dispatch.0, vec![enabled]);
                })
                .unwrap();
            cx.run_until_parked();
            assert_eq!(crate::sound::take_played().len(), usize::from(fallback));
        }
    }

    #[gpui::test]
    fn reminder_permission_changes_require_a_user_reminder(cx: &mut TestAppContext) {
        let (window, _, _) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.workspace.preferences.notifications = true;
                shell.received_notification_permission(Permission::Denied);
                assert!(
                    shell
                        .notification_state
                        .reminder_notifications_prompt
                        .is_none()
                );
                shell.notification_state.permission_probe = None;
                for permission in [
                    Permission::Granted,
                    Permission::Prompt,
                    Permission::Unsupported,
                ] {
                    shell.received_notification_permission(permission);
                    shell.note_reminder_created(cx);
                    assert!(
                        shell
                            .notification_state
                            .reminder_notifications_prompt
                            .is_none()
                    );
                }
                shell.notification_state.permission_probe = Some(std::sync::mpsc::channel().1);
                shell.note_reminder_created(cx);
                shell.received_notification_permission(Permission::Denied);
                assert_eq!(
                    shell.notification_state.reminder_notifications_prompt,
                    Some(ReminderNotificationsPrompt::PermissionDenied)
                );
                shell.received_notification_permission(Permission::Granted);
                assert!(
                    shell
                        .notification_state
                        .reminder_notifications_prompt
                        .is_none()
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn reminder_prompt_opt_out_survives_reload(cx: &mut TestAppContext) {
        let (window, id, _) = crate::shell::tests::window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        window
            .update(visual, |shell, window, cx| {
                shell.workspace.preferences.notifications = false;
                shell.run_menu(MenuTarget::Session(id), "reminder:1h", None, window, cx);
            })
            .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        let hide = visual.debug_bounds("hide-reminder-prompt").unwrap();
        visual.simulate_click(hide.center(), Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, window, cx| {
                let saved: Workspace = serde_json::from_str(
                    &locked(&shell.store).unwrap().ui_state().unwrap().unwrap(),
                )
                .unwrap();
                assert!(saved.preferences.hide_reminder_notification_prompt);
                assert!(!saved.preferences.notifications);
                shell.workspace.preferences = saved.preferences;
                shell.run_menu(MenuTarget::Session(id), "reminder:1h", None, window, cx);
                assert!(
                    shell
                        .notification_state
                        .reminder_notifications_prompt
                        .is_none()
                );
                shell.workspace.preferences.notifications = true;
                shell.notification_state.permission = Permission::Denied;
                shell.note_reminder_created(cx);
                assert!(
                    shell
                        .notification_state
                        .reminder_notifications_prompt
                        .is_none()
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn creating_reminder_with_notifications_off_shows_prompt_and_enables_notifications(
        cx: &mut TestAppContext,
    ) {
        let (window, id, other) = crate::shell::tests::window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        window
            .update(visual, |shell, window, cx| {
                shell.workspace.preferences.notifications = false;
                shell.run_menu(MenuTarget::Session(id), "reminder:1h", None, window, cx);
                // Rapidly setting a second reminder reuses the singleton prompt state.
                shell.run_menu(MenuTarget::Session(other), "reminder:1h", None, window, cx);
                assert_eq!(
                    shell.notification_state.reminder_notifications_prompt,
                    Some(ReminderNotificationsPrompt::Disabled)
                );
            })
            .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        let prompt_bounds = visual
            .debug_bounds("reminder-notifications-prompt")
            .expect("reminder notifications prompt should render");
        let turn_on = visual
            .debug_bounds("enable-reminder-notifications")
            .expect("Turn on button should render");
        assert!(prompt_bounds.size.width <= px(360.));

        visual.simulate_click(turn_on.center(), Default::default());
        visual.run_until_parked();
        visual.refresh().unwrap();

        assert!(
            visual
                .debug_bounds("reminder-notifications-prompt")
                .is_none()
        );
        window
            .update(visual, |shell, _, _| {
                assert!(shell.workspace.preferences.notifications);
                assert_eq!(
                    shell.notification_state.reminder_notifications_prompt,
                    Some(ReminderNotificationsPrompt::Checking)
                );
                assert!(shell.notification_state.permission_probe.is_some());
                let saved_raw = locked(&shell.store)
                    .unwrap()
                    .ui_state()
                    .unwrap()
                    .expect("workspace state should be persisted");
                let saved: Workspace = serde_json::from_str(&saved_raw).unwrap();
                assert!(saved.preferences.notifications);
            })
            .unwrap();
    }

    #[gpui::test]
    fn reminder_notifications_prompt_clears_on_dismiss_and_settings_enable(
        cx: &mut TestAppContext,
    ) {
        let (window, id, _) = crate::shell::tests::window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        window
            .update(visual, |shell, window, cx| {
                shell.workspace.preferences.notifications = false;
                shell.run_menu(MenuTarget::Session(id), "reminder:1h", None, window, cx);
            })
            .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        let dismiss = visual
            .debug_bounds("dismiss-reminder-notifications-prompt")
            .expect("dismiss button should render");
        visual.simulate_click(dismiss.center(), Default::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(
            visual
                .debug_bounds("reminder-notifications-prompt")
                .is_none()
        );

        // Creating another reminder shows it again; manually enabling Notifications via
        // apply_preferences automatically clears it.
        window
            .update(visual, |shell, window, cx| {
                shell.run_menu(MenuTarget::Session(id), "reminder:1h", None, window, cx);
                assert_eq!(
                    shell.notification_state.reminder_notifications_prompt,
                    Some(ReminderNotificationsPrompt::Disabled)
                );
                shell.workspace.preferences.notifications = true;
                shell.apply_preferences(cx);
                assert!(
                    shell
                        .notification_state
                        .reminder_notifications_prompt
                        .is_none()
                );
            })
            .unwrap();
    }
}

#[cfg(test)]
mod whats_new_tests {
    use super::*;
    use gpui::{
        ListOffset, Pixels, Point, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase,
        VisualTestContext, point,
    };

    #[gpui::test]
    fn wheel_over_whats_new_leaves_the_session_behind_it_in_place(cx: &mut TestAppContext) {
        let (window, _, session) = crate::shell::tests::window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        let transcript = window
            .update(visual, |shell, _, cx| {
                shell.sessions[&session].update(cx, |session, cx| {
                    session.summary.has_messages = true;
                    cx.notify();
                    session.transcript.clone()
                })
            })
            .unwrap();
        transcript.update(visual, |view, cx| {
            let rows = (0..200)
                .map(|ix| natsu_core::transcript::Row {
                    role: if ix % 2 == 0 { "user" } else { "assistant" }.into(),
                    text: "A message in the history".into(),
                    first: true,
                    sent_at: None,
                    delivered: false,
                })
                .collect();
            view.patch(0, rows, cx);
            view.list = view.list.clone().measure_all();
        });
        visual.run_until_parked();
        visual.refresh().unwrap();
        transcript.update(visual, |view, _| {
            view.list.pause_following_tail();
            view.list.scroll_to(ListOffset {
                item_ix: 100,
                offset_in_item: px(0.),
            });
        });
        visual.refresh().unwrap();

        let offset = |visual: &mut VisualTestContext| {
            transcript.read_with(visual, |view, _| {
                view.list.scroll_px_offset_for_scrollbar().y
            })
        };
        let wheel = |visual: &mut VisualTestContext, position: Point<Pixels>| {
            visual.simulate_event(ScrollWheelEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), px(40.))),
                modifiers: Default::default(),
                touch_phase: TouchPhase::Moved,
            });
            visual.run_until_parked();
            visual.refresh().unwrap();
        };

        let pane = visual.debug_bounds("main-pane-frame").unwrap();
        let start = offset(visual);
        wheel(visual, pane.center());
        let open_position = offset(visual);
        assert_ne!(
            open_position, start,
            "the wheel reaches an unblocked session"
        );

        window
            .update(visual, |shell, _, cx| {
                shell.open_whats_new(crate::notifications::updater::version().into(), cx);
            })
            .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        // The pane center falls on the card; its corner falls on the scrim.
        wheel(visual, pane.center());
        wheel(visual, pane.origin + point(px(8.), px(8.)));
        assert_eq!(offset(visual), open_position);
    }

    #[gpui::test]
    fn a_turn_that_fails_out_of_view_is_not_shown_or_announced_as_done(cx: &mut TestAppContext) {
        let (window, background, active) = crate::shell::tests::window(cx);
        let row = |role: &str, text: &str| natsu_core::transcript::Row {
            role: role.into(),
            text: text.into(),
            first: true,
            sent_at: None,
            delivered: false,
        };
        window
            .update(cx, |shell, w, cx| {
                shell.open(active, w, cx);
                shell.window_active = false;
                shell.workspace.preferences.sounds = true;
                shell.workspace.preferences.notifications = false;
                shell.notification_state.sounds_enabled = true;
                shell.notification_state.sounds_enabled_at = 0;
                let _ = crate::sound::take_played();
                for (last, outcome, body, sounds) in [
                    (
                        vec![row("error", "Rate limited")],
                        Some(Outcome::Failed),
                        "Rate limited",
                        vec![],
                    ),
                    (vec![row("error", "Stopped")], None, "", vec![]),
                    (
                        vec![row("assistant", "All fixed")],
                        Some(Outcome::Done),
                        "All fixed",
                        vec![crate::sound::Cue::Finished],
                    ),
                    // A finished turn without text does not quote the one before.
                    (
                        vec![row("assistant", "")],
                        Some(Outcome::Done),
                        "",
                        vec![crate::sound::Cue::Finished],
                    ),
                ] {
                    let mut rows = vec![
                        row("user", "Earlier"),
                        row("assistant", "The earlier answer"),
                        row("user", "Now this"),
                    ];
                    rows.extend(last);
                    let chat = shell.sessions[&background].clone();
                    chat.update(cx, |chat, cx| {
                        chat.busy = true;
                        chat.transcript
                            .update(cx, |view, cx| view.patch(0, rows, cx));
                    });
                    shell.refresh_session_mark(background, cx);
                    shell.notification_session_changed(background, cx);
                    chat.update(cx, |chat, _| chat.busy = false);
                    shell.refresh_session_mark(background, cx);
                    shell.notification_session_changed(background, cx);
                    assert_eq!(chat.read(cx).turn_outcome(cx), outcome);
                    assert_eq!(chat.read(cx).notification_reply_body(cx), body);
                    assert_eq!(shell.unseen_finished.get(&background).copied(), outcome);
                    let mark = match outcome {
                        Some(Outcome::Done) => MarkState::Done,
                        Some(Outcome::Failed) => MarkState::Failed,
                        None => MarkState::Idle,
                    };
                    assert!(shell.tab_marks[&background].read(cx).state() == mark);
                    assert!(shell.session_marks[&background].read(cx).state() == mark);
                    assert_eq!(crate::sound::take_played(), sounds, "{outcome:?}");
                }
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_failed_turn_has_its_own_notice(cx: &mut TestAppContext) {
        let (window, id, _) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, _, _| {
                let mut summary = shell.session_summaries[&id].clone();
                summary.provider = "claude".into();
                summary.title = "Fix the build".into();
                let (title, body, cue) = turn_notice(&summary, Outcome::Failed, "Rate limited");
                assert_eq!(title, "Failed: Fix the build");
                assert_eq!(body, "Rate limited");
                assert_eq!(cue, None);
                let (_, body, _) = turn_notice(&summary, Outcome::Failed, "");
                assert!(body.ends_with(" failed"), "{body}");
                let (title, body, cue) = turn_notice(&summary, Outcome::Done, "");
                assert_eq!(title, "Fix the build");
                assert!(body.ends_with(" finished"), "{body}");
                assert_eq!(cue, Some(crate::sound::Cue::Finished));
            })
            .unwrap();
    }

    #[gpui::test]
    fn swarm_members_do_not_emit_finished_sound_or_notice(cx: &mut TestAppContext) {
        let (window, lead, _) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, window, cx| {
                shell.window_active = false;
                shell.workspace.preferences.sounds = true;
                shell.workspace.preferences.notifications = false;
                shell.notification_state.sounds_enabled = true;
                shell.notification_state.sounds_enabled_at = 0;
                shell.notification_state.permission = Permission::Granted;

                let project = shell.workspace.project.clone();
                let (member_summary, _) = locked(&shell.store)
                    .unwrap()
                    .create_team_session("member-quiet", "codex", &project)
                    .unwrap();
                let member = member_summary.id;
                shell.swarm_ui(
                    crate::swarm::host::UiCommand::Member {
                        lead: Some(lead),
                        id: "member-quiet".into(),
                        summary: member_summary,
                        settings: Box::new(natsu_core::agent::Settings::default()),
                        created: true,
                    },
                    cx,
                );
                assert!(shell.orchestration_worker(member));

                // Path 1: SessionChanged -> notification_session_changed (in-app sound mode)
                let _ = crate::sound::take_played();
                let seq_before = shell.notification_state.sequence;
                shell.sessions[&member].update(cx, |chat, _| chat.busy = true);
                shell.notification_session_changed(member, cx);
                shell.sessions[&member].update(cx, |chat, _| chat.busy = false);
                shell.notification_session_changed(member, cx);
                assert!(crate::sound::take_played().is_empty());
                assert_eq!(shell.notification_state.sequence, seq_before);

                // Path 2: render sync_notices (OS banner + sound mode)
                shell.workspace.preferences.notifications = true;
                shell.sessions[&member].update(cx, |chat, _| chat.busy = true);
                shell.sync_notices(window, cx);
                shell.sessions[&member].update(cx, |chat, _| chat.busy = false);
                shell.sync_notices(window, cx);
                assert!(crate::sound::take_played().is_empty());
                assert_eq!(shell.notification_state.sequence, seq_before);

                // The Swarm lead itself still plays its finished cue normally.
                shell.workspace.preferences.notifications = false;
                shell.sessions[&lead].update(cx, |chat, _| chat.busy = true);
                shell.notification_session_changed(lead, cx);
                shell.sessions[&lead].update(cx, |chat, _| chat.busy = false);
                shell.notification_session_changed(lead, cx);
                assert_eq!(
                    crate::sound::take_played(),
                    vec![crate::sound::Cue::Finished]
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn mono_habit_failure_notifies_while_success_and_archived_stay_silent(cx: &mut TestAppContext) {
        let (window, id, _) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, _, _| {
                let mut summary = shell.session_summaries[&id].clone();
                summary.archived = false;

                let failed_habit = crate::monos::NotificationFinished {
                    summary: summary.clone(),
                    body: "CLI signed out".into(),
                    habit: true,
                    outcome: Some(Outcome::Failed),
                };
                assert_eq!(
                    should_deliver_mono_finished(&failed_habit),
                    Some(Outcome::Failed)
                );

                let quiet_habit = crate::monos::NotificationFinished {
                    summary: summary.clone(),
                    body: String::new(),
                    habit: true,
                    outcome: Some(Outcome::Done),
                };
                assert_eq!(should_deliver_mono_finished(&quiet_habit), None);

                let stopped_habit = crate::monos::NotificationFinished {
                    summary: summary.clone(),
                    body: String::new(),
                    habit: true,
                    outcome: None,
                };
                assert_eq!(should_deliver_mono_finished(&stopped_habit), None);

                summary.archived = true;
                let archived_failed_habit = crate::monos::NotificationFinished {
                    summary,
                    body: "CLI signed out".into(),
                    habit: true,
                    outcome: Some(Outcome::Failed),
                };
                assert_eq!(should_deliver_mono_finished(&archived_failed_habit), None);
            })
            .unwrap();
    }
}
