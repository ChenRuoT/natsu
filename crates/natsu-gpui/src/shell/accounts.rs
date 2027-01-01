use super::*;
use crate::accounts::AccountEvent;
impl Shell {
    pub(super) fn observe_accounts(&mut self, cx: &mut Context<Self>) {
        let Some(center) = crate::accounts::get(cx) else {
            return;
        };
        self.observations.push(cx.subscribe(
            &center,
            |this, _, event: &AccountEvent, cx| match event {
                AccountEvent::Select {
                    kind,
                    id,
                    project,
                    session,
                } => {
                    this.select_provider_account(*kind, id, project, *session, cx);
                    this.mark_settings_context_dirty();
                }
                AccountEvent::Removing(kind, id) => {
                    for view in this.sessions.values() {
                        if view.read(cx).summary.provider == kind.id()
                            && view.read(cx).settings.account.id == *id
                        {
                            view.update(cx, |v, cx| v.account_unavailable(cx));
                        }
                    }
                    if let Some(monos) = &this.monos {
                        monos.update(cx, |m, cx| m.account_changed(*kind, id, true, cx));
                    }
                    this.mark_settings_context_dirty();
                }
                AccountEvent::Authenticated(kind, id) => {
                    for view in this.sessions.values() {
                        if view.read(cx).summary.provider == kind.id()
                            && view.read(cx).settings.account.id == *id
                        {
                            view.update(cx, |v, cx| v.account_authenticated(cx));
                        }
                    }
                    if let Some(monos) = &this.monos {
                        monos.update(cx, |m, cx| m.account_changed(*kind, id, false, cx));
                    }
                    this.update_usage_provider(cx);
                    this.rewarm_session_model(*kind, id, cx);
                    this.mark_settings_context_dirty();
                }
                AccountEvent::Updated => {
                    this.update_usage_provider(cx);
                    this.mark_settings_context_dirty();
                }
                AccountEvent::PickerDismiss | AccountEvent::AuthStarted => {}
                AccountEvent::Manage => {
                    cx.spawn(async move |this, cx| {
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.open_settings(crate::settings::Section::Providers, window, cx)
                        });
                    })
                    .detach();
                }
                AccountEvent::ViewLimits => {
                    cx.spawn(async move |this, cx| {
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.open_settings(crate::settings::Section::Limits, window, cx)
                        });
                    })
                    .detach();
                }
            },
        ));
    }
    pub(super) fn poll_usage_resumes(&mut self, cx: &mut Context<Self>) {
        self.poll_usage_resumes_at(natsu_core::usage::now_ms(), cx);
    }
    pub(super) fn poll_usage_resumes_at(&mut self, now: i64, cx: &mut Context<Self>) {
        if self.usage_resume_polling || self.finish_exit.is_some() {
            return;
        }
        self.usage_resume_polling = true;
        let store = self.store.clone();
        let work = cx
            .background_executor()
            .spawn(async move { locked(&store)?.armed_usage_resumes() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.usage_resume_polling = false;
                if this.finish_exit.is_some() {
                    return;
                }
                let Ok(armed) = result else {
                    return;
                };
                let resets = armed
                    .iter()
                    .filter_map(|e| Some((e.session_id, e.resets_at?)))
                    .collect();
                let mut touched_sidebar = this.armed_resets != resets;
                this.armed_resets = resets;
                for entry in armed {
                    let id = entry.session_id;
                    if this.deleting.contains(&id) || this.usage_resuming.contains(&id) {
                        continue;
                    }
                    let mut resets_at = entry.resets_at;
                    if resets_at.is_none()
                        && let Some(center) = crate::accounts::get(cx)
                    {
                        let kind = Kind::from_id(&entry.provider);
                        let mut profile = entry.account.clone();
                        if profile.id != natsu_core::accounts::DEFAULT && profile.root.is_none() {
                            profile = center.read(cx).profile(&profile.id);
                        }
                        let key = crate::accounts::Key::new(kind, profile, entry.model.as_deref());
                        center.update(cx, |center, cx| center.refresh(key.clone(), false, cx));
                        resets_at = center
                            .read(cx)
                            .usage
                            .get(&key)
                            .and_then(|state| state.snapshot.as_ref())
                            .and_then(|snapshot| snapshot.exhausted_reset());
                    }
                    let limit = natsu_core::usage::Limit {
                        resets_at,
                        resume_at_reset: true,
                    };
                    if !limit.resume_due(now, false) {
                        continue;
                    }
                    if let Some(monos) = &this.monos
                        && monos.read(cx).is_mono_session(id)
                    {
                        let monos = monos.clone();
                        if monos.update(cx, |m, cx| {
                            m.resume_usage_for_session(id, entry.resets_at, cx)
                        }) {
                            touched_sidebar = true;
                        }
                        continue;
                    }
                    if let Some(view) = this.sessions.get(&id) {
                        let chat = view.read(cx);
                        if chat.busy
                            || chat.usage_resume_pending()
                            || !chat
                                .settings
                                .usage_limit
                                .as_ref()
                                .is_some_and(|l| l.resume_at_reset)
                        {
                            continue;
                        }
                    }
                    this.usage_resuming.insert(id);
                    let Some(view) = this.ensure_session(id, cx) else {
                        this.usage_resuming.remove(&id);
                        continue;
                    };
                    let _ = view.update(cx, |view, cx| {
                        if entry.resets_at.is_none()
                            && let Some(at) = resets_at
                        {
                            view.set_usage_reset_at(at, cx);
                        }
                        view.resume_usage_auto(entry.resets_at, cx)
                    });
                    if !view.read(cx).usage_resume_pending() {
                        this.usage_resuming.remove(&id);
                    }
                    this.refresh_session_mark(id, cx);
                    touched_sidebar = true;
                }
                if touched_sidebar {
                    this.invalidate_chrome(cx);
                    if this.workspace.sidebar_visible {
                        this.notify_sidebar(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn select_provider_account(
        &mut self,
        kind: Kind,
        id: &str,
        project: &str,
        session: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        let Some(center) = crate::accounts::get(cx) else {
            return;
        };
        if !center.read(cx).book.exists(kind, id) {
            return;
        }
        let profile = center.read(cx).profile(id);
        let view = session
            .and_then(|id| self.sessions.get(&id).cloned())
            .or_else(|| {
                self.monos
                    .as_ref()
                    .and_then(|m| m.read(cx).chat())
                    .filter(|v| Some(v.read(cx).summary.id) == session)
            });
        let Some(view) = view else {
            return;
        };
        let current = view.read(cx);
        if current.summary.provider != kind.id() || current.summary.cwd != project {
            return;
        }
        // The footer can be used while a restored/evicted conversation is
        // loading. Resolve its actual account and terminal error before
        // deciding whether the selection needs a new conversation.
        if current.needs_history_restore() {
            let owner = cx.weak_entity();
            let id = id.to_owned();
            let project = project.to_owned();
            let session = Some(current.summary.id);
            view.update(cx, |view, cx| {
                view.defer_history_action(
                    move |_, cx| {
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |shell, cx| {
                                shell.select_provider_account(kind, &id, &project, session, cx)
                            });
                        });
                    },
                    cx,
                );
            });
            return;
        }
        if current.settings.account.id == id {
            return;
        }
        // An idle conversation moves to the account in place, limited or not.
        // Only a running turn falls through to a fresh session.
        if !current.busy {
            if current.summary.has_messages || current.account_recovery_limit(cx).is_some() {
                view.update(cx, |v, cx| v.switch_account(profile, cx));
            } else {
                view.update(cx, |v, cx| v.set_blank_account(profile, cx));
                self.update_usage_provider(cx);
            }
            return;
        }
        let mut settings = current.settings.clone();
        settings.account = profile;
        settings.mono = None;
        settings.usage_limit = None;
        settings.handoff = None;
        settings.turns.clear();
        settings.operator_enabled = false;
        settings.revision = 0;
        let cwd = current.summary.cwd.clone();
        let store = self.store.clone();
        let revision = self.navigation_revision;
        let work = cx.background_executor().spawn(async move {
            let store = locked(&store)?;
            let summary = store.create(kind.id(), &cwd)?;
            store.save_agent_settings(summary.id, &settings)?;
            Ok::<_, String>((summary, settings))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((summary, settings)) => {
                    let id = summary.id;
                    this.add(summary, cx);
                    this.sessions[&id].update(cx, |v, cx| v.install_transfer(settings, None, cx));
                    if this.navigation_revision == revision {
                        this.activate_session(id, window, cx);
                    } else {
                        this.invalidate_chrome(cx);
                        cx.notify();
                    }
                }
                Err(error) => {
                    this.error = Some(error);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account_switch(cx: &mut gpui::TestAppContext, carry: bool, cold: bool, limited: bool) {
        use natsu_core::{accounts::Profile, transcript::Row};
        let (window, _, id) = crate::shell::tests::window(cx);
        let (target, destination, original_count, active, tab_count) = window
            .update(cx, |shell, _, cx| {
                let center = crate::accounts::get(cx).unwrap();
                let (source, target) = center.update(cx, |center, _| {
                    (
                        center.book.add(Kind::Claude, "Limited").unwrap(),
                        center.book.add(Kind::Claude, "Available").unwrap(),
                    )
                });
                let root = center.read(cx).root.clone();
                let source = Profile::new(&source.id, &root);
                let destination = Profile::new(&target.id, &root)
                    .home(Kind::Claude)
                    .unwrap()
                    .join("projects/-fixture/saved-thread.jsonl");
                if carry {
                    let transcript = source
                        .home(Kind::Claude)
                        .unwrap()
                        .join("projects/-fixture/saved-thread.jsonl");
                    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
                    std::fs::write(transcript, "{\"conversation\":\"original\"}\n").unwrap();
                }
                let mut rows = vec![
                    Row {
                        role: "user".into(),
                        text: "Finish the integration".into(),
                        first: true,
                        sent_at: None,
                        delivered: false,
                    },
                    Row {
                        role: "assistant".into(),
                        text: "The integration is partly implemented".into(),
                        first: true,
                        sent_at: None,
                        delivered: false,
                    },
                ];
                if limited {
                    // Older native saves persisted this as a system notice and
                    // have no structured usage_limit setting.
                    rows.push(Row {
                        role: "system".into(),
                        text: "rate_limit".into(),
                        first: true,
                        sent_at: None,
                        delivered: false,
                    });
                }
                {
                    let mut store = locked(&shell.store).unwrap();
                    store.save_provider_accounts(&center.read(cx).book).unwrap();
                    store.provider_id(id, "saved-thread").unwrap();
                    store.write_rows(id, 0, &rows).unwrap();
                }
                shell.sessions[&id].update(cx, |view, cx| {
                    let mut settings = view.settings.clone();
                    settings.account = source;
                    // Block provider launch at preflight: these tests exercise the
                    // account transfer and routing without making a live request.
                    settings.worktree_removed = true;
                    view.install_transfer(settings, None, cx);
                    view.summary.has_messages = true;
                    view.summary.provider_id = Some("saved-thread".into());
                    view.transcript.update(cx, |v, cx| {
                        if cold {
                            v.visible(false, cx);
                        }
                        v.patch(0, rows, cx);
                    });
                    assert!(view.settings.usage_limit.is_none());
                    if cold {
                        assert!(view.unload_history(cx));
                    }
                });
                let state = (
                    target.id.clone(),
                    destination,
                    shell.sessions.len(),
                    shell.workspace.active,
                    shell.workspace.tabs.len(),
                );
                center.update(cx, |center, cx| {
                    center.choose(Kind::Claude, target.id, "/work/natsu".into(), Some(id), cx);
                });
                state
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(shell.sessions.len(), original_count);
                assert_eq!(
                    locked(&shell.store).unwrap().sessions().unwrap().len(),
                    original_count
                );
                assert_eq!(shell.workspace.active, active);
                assert_eq!(shell.workspace.tabs.len(), tab_count);
                let view = shell.sessions[&id].read(cx);
                assert_eq!(view.summary.id, id);
                assert_eq!(view.settings.account.id, target);
                assert!(
                    view.transcript
                        .read(cx)
                        .source_rows()
                        .iter()
                        .any(|row| row.text == "The integration is partly implemented")
                );
                if carry {
                    assert_eq!(view.summary.provider_id.as_deref(), Some("saved-thread"));
                    assert!(view.settings.pending_provider_switch.is_none());
                    assert!(view.settings.handoff.is_none());
                    assert_eq!(
                        std::fs::read_to_string(&destination).unwrap(),
                        "{\"conversation\":\"original\"}\n"
                    );
                } else {
                    assert!(view.summary.provider_id.is_none());
                    let pending = view.settings.pending_provider_switch.as_ref().unwrap();
                    assert_eq!(pending.provider_id.as_deref(), Some("saved-thread"));
                    assert_ne!(pending.account.id, target);
                    assert_eq!(
                        pending.reason == natsu_core::agent::SwitchReason::QuotaExhausted,
                        limited
                    );
                }
            })
            .unwrap();
    }

    #[gpui::test]
    fn footer_account_switch_carries_a_limited_session_in_place(cx: &mut gpui::TestAppContext) {
        account_switch(cx, true, false, true);
    }

    #[gpui::test]
    fn footer_account_switch_restores_a_saved_limit_before_choosing_a_session(
        cx: &mut gpui::TestAppContext,
    ) {
        account_switch(cx, true, true, true);
    }

    #[gpui::test]
    fn footer_account_switch_keeps_the_local_session_when_native_history_is_missing(
        cx: &mut gpui::TestAppContext,
    ) {
        account_switch(cx, false, false, true);
    }

    #[gpui::test]
    fn footer_account_switch_carries_an_unlimited_session_in_place(cx: &mut gpui::TestAppContext) {
        account_switch(cx, true, false, false);
    }

    #[gpui::test]
    fn footer_account_switch_hands_off_an_unlimited_session_without_native_history(
        cx: &mut gpui::TestAppContext,
    ) {
        account_switch(cx, false, false, false);
    }

    #[gpui::test]
    fn switching_accounts_reuses_the_session_with_or_without_messages(
        cx: &mut gpui::TestAppContext,
    ) {
        let (window, _, id) = crate::shell::tests::window(cx);
        let count = window
            .update(cx, |shell, _, cx| {
                let center = crate::accounts::get(cx).unwrap();
                let account = center.update(cx, |center, _| {
                    center.book.add(Kind::Claude, "Work").unwrap()
                });
                locked(&shell.store)
                    .unwrap()
                    .save_provider_accounts(&center.read(cx).book)
                    .unwrap();
                let count = shell.sessions.len();
                shell.select_provider_account(
                    Kind::Claude,
                    &account.id,
                    "/work/natsu",
                    Some(id),
                    cx,
                );
                assert_eq!(shell.sessions.len(), count);
                assert_eq!(shell.sessions[&id].read(cx).settings.account.id, account.id);
                shell.sessions[&id].update(cx, |v, _| v.summary.has_messages = true);
                shell.select_provider_account(
                    Kind::Claude,
                    natsu_core::accounts::DEFAULT,
                    "/work/natsu",
                    Some(id),
                    cx,
                );
                count
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                let view = shell.sessions[&id].read(cx);
                assert_eq!(view.settings.account.id, natsu_core::accounts::DEFAULT);
                assert!(view.settings.usage_limit.is_none());
                assert_eq!(shell.sessions.len(), count);
            })
            .unwrap();
    }

    #[gpui::test]
    fn shell_poll_usage_resumes_loads_and_resumes_unopened_overdue_session_once(
        cx: &mut gpui::TestAppContext,
    ) {
        let (window, _, _) = crate::shell::tests::window(cx);
        let now = natsu_core::usage::now_ms();
        let past = now - 60_000;
        let unopened_id = window
            .update(cx, |shell, _, _| {
                let mut store = locked(&shell.store).unwrap();
                let cwd = std::env::temp_dir().to_string_lossy().into_owned();
                let mut summary = store.create("codex", &cwd).unwrap();
                store
                    .write_rows(
                        summary.id,
                        0,
                        &[natsu_core::transcript::Row {
                            role: "user".into(),
                            text: "work before limit".into(),
                            first: true,
                            sent_at: None,
                            delivered: true,
                        }],
                    )
                    .unwrap();
                summary.has_messages = true;
                let settings = natsu_core::agent::Settings {
                    usage_grant: Some(natsu_core::usage::ResumeGrant {
                        id: "offline-grant".into(),
                        provider: "codex".into(),
                        account: natsu_core::accounts::DEFAULT.into(),
                        model: None,
                        cwd,
                        reset: Some(past),
                        prompt: natsu_core::usage::ResumeGrant::prompt_key(
                            &store.load(summary.id).unwrap().rows,
                        ),
                    }),
                    usage_limit: Some(natsu_core::usage::Limit {
                        resets_at: Some(past),
                        resume_at_reset: true,
                    }),
                    ..Default::default()
                };
                store.save_agent_settings(summary.id, &settings).unwrap();
                let unopened_id = summary.id;
                shell.order.push(unopened_id);
                shell.session_summaries.insert(unopened_id, summary);
                assert!(!shell.sessions.contains_key(&unopened_id));
                unopened_id
            })
            .unwrap();

        window
            .update(cx, |shell, _, cx| {
                // Back-to-back polls simulate overlapping startup/30s ticks.
                shell.poll_usage_resumes_at(now, cx);
                shell.poll_usage_resumes_at(now, cx);
            })
            .unwrap();
        cx.run_until_parked();

        window
            .update(cx, |shell, _, cx| {
                let view = shell
                    .sessions
                    .get(&unopened_id)
                    .expect("shell should materialize overdue session on demand")
                    .clone();
                assert!(view.read(cx).settings.usage_limit.is_none());
                assert!(!shell.usage_resuming.contains(&unopened_id));
                assert!(
                    locked(&shell.store)
                        .unwrap()
                        .setting(&format!("usage-resume:{unopened_id}:offline-grant"))
                        .unwrap()
                        .is_some()
                );
                let prompts = view
                    .read(cx)
                    .transcript
                    .read(cx)
                    .source_rows()
                    .iter()
                    .filter(|row| row.text.contains("Continue from where you left off."))
                    .count();
                assert_eq!(prompts, 1);

                // A subsequent Shell poll and per-conversation tick must not duplicate.
                shell.poll_usage_resumes_at(now, cx);
                view.update(cx, |v, cx| v.tick_usage(cx));
            })
            .unwrap();
        cx.run_until_parked();

        window
            .update(cx, |shell, _, cx| {
                let view = &shell.sessions[&unopened_id];
                let prompts = view
                    .read(cx)
                    .transcript
                    .read(cx)
                    .source_rows()
                    .iter()
                    .filter(|row| row.text.contains("Continue from where you left off."))
                    .count();
                assert_eq!(prompts, 1);
                assert!(
                    locked(&shell.store)
                        .unwrap()
                        .agent_settings(unopened_id)
                        .unwrap()
                        .unwrap()
                        .usage_limit
                        .is_none()
                );
            })
            .unwrap();
    }
}
