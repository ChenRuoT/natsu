use super::*;
use gpui::App;
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::{
    accounts::Profile,
    usage::{self, Limit},
};
pub(crate) struct UsageResumed;
impl EventEmitter<UsageResumed> for Conversation {}
impl Conversation {
    /// Update notifications refresh the account-specific picker after a CLI update.
    pub(crate) fn refresh_models_after_harness_update(&mut self, cx: &mut Context<Self>) {
        natsu_core::catalog::invalidate(
            Kind::from_id(&self.summary.provider),
            &self.settings.account,
        );
        self.refresh_catalog(cx);
        cx.notify();
    }

    pub(super) fn auth_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let kind = Kind::from_id(&self.summary.provider);
        let action = natsu_core::accounts::AuthAction::SignIn;
        if self.busy || natsu_core::accounts::login_arguments(kind, action).is_none() {
            return None;
        }
        if !usage::is_auth_failure(&self.status) {
            return None;
        }
        let id = self.settings.account.id.clone();
        Some(
            div()
                .mx_2()
                .mb_2()
                .p_3()
                .rounded_lg()
                .bg(content(0.04))
                .flex()
                .items_center()
                .gap_2()
                .child(provider_icon(kind.id(), 20.))
                .child(div().flex_1().child(tr_fmt(
                    "Sign in to {provider} to continue",
                    &[("provider", &kind.label())],
                )))
                .child(
                    crate::settings::widgets::secondary_button(
                        "conversation-sign-in",
                        tr("Sign in"),
                        true,
                        false,
                    )
                    .child(tr("Sign in"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(center) = crate::accounts::get(cx) {
                            center.update(cx, |center, cx| {
                                center.begin_auth(kind, &id, action, None, cx)
                            });
                        }
                    })),
                )
                .into_any_element(),
        )
    }
    pub(crate) fn attach_account(&mut self, cx: &App) {
        if self.is_remote() {
            self.settings.account = Default::default();
            return;
        }
        if self.settings.account.id == natsu_core::accounts::DEFAULT {
            self.settings.account.root = None;
            return;
        }
        if let Some(center) = crate::accounts::get(cx) {
            self.settings.account.root = Some(center.read(cx).root.clone());
        }
    }
    pub(crate) fn account_model(&self) -> Option<&str> {
        self.model.as_deref().or(self.resolved_model.as_deref())
    }
    /// An account change (switch, sign-out or sign-in) closes the composer's
    /// model menu, the Mono model popover and the response picker, so an
    /// open picker never shows one account's models for another.
    pub(crate) fn dismiss_model_pickers(&mut self, cx: &mut Context<Self>) {
        if self.menu_is(ComposerMenu::Model) {
            self.menu = None;
        }
        self.mono_ui.models = None;
        if self.response_menu.is_some() {
            self.close_response_menu(cx);
        }
        cx.notify();
    }
    pub(crate) fn set_blank_account(&mut self, profile: Profile, cx: &mut Context<Self>) {
        if self.busy || self.summary.has_messages {
            return;
        }
        self.dismiss_model_pickers(cx);
        self.settings.account = profile;
        self.catalog.clear();
        self.resolved_model = None;
        self.refresh_catalog(cx);
        self.save_settings(cx);
        cx.emit(SessionChanged);
        cx.notify();
    }
    pub(super) fn detect_usage_limit(&mut self, cx: &mut Context<Self>) {
        if let Some(limit) = self
            .settings
            .usage_limit
            .clone()
            .or_else(|| Limit::from_error(&self.status))
        {
            if let Some(pending) = &mut self.settings.pending_provider_switch {
                pending.reason = natsu_core::agent::SwitchReason::QuotaExhausted;
            }
            if let Some(handoff) = &mut self.settings.handoff {
                handoff.reason = natsu_core::agent::SwitchReason::QuotaExhausted;
            }
            self.settings.usage_limit = Some(limit);
            self.bump_usage_resume_generation();
            self.save_settings(cx);
            self.follow_ups.state.paused = true;
            self.save_follow_ups(cx);
            let kind = Kind::from_id(&self.summary.provider);
            if let Some(center) = crate::accounts::get(cx) {
                let key = crate::accounts::Key::new(
                    kind,
                    self.settings.account.clone(),
                    self.account_model(),
                );
                center.update(cx, |center, cx| center.refresh(key, true, cx));
            }
            self.tick_usage(cx);
        }
    }
    /// Account recovery also works for saved conversations from before native
    /// limit metadata was recorded, and after dismissing the banner. Inspect
    /// only the final error/notice: an older limit must not affect a later turn.
    pub(crate) fn account_recovery_limit(&self, cx: &App) -> Option<Limit> {
        self.settings
            .usage_limit
            .clone()
            .or_else(|| Limit::from_error(&self.status))
            .or_else(|| {
                let rows = self.transcript.read(cx).source_rows();
                let role = rows.last()?.role.as_str();
                let start = rows.iter().rposition(|row| row.first).unwrap_or(0);
                let text: String = rows[start..].iter().map(|row| row.text.as_str()).collect();
                let limit = match role {
                    "error" | "system" => Limit::from_error(&text),
                    // Saved before agy's quota error was told from a reply.
                    "assistant" if self.summary.provider == Kind::Antigravity.id() => {
                        usage::antigravity_quota_notice(&text).map(|(_, limit)| limit)
                    }
                    _ => None,
                }?;
                // "Resets in 4h" counts from when the row was written, which is
                // not known here. The quota check finds the real time.
                Some(Limit {
                    resets_at: None,
                    ..limit
                })
            })
    }
    pub(crate) fn tick_usage(&mut self, cx: &mut Context<Self>) {
        let Some(limit) = self.settings.usage_limit.clone() else {
            return;
        };
        if limit.resets_at.is_none() {
            let kind = Kind::from_id(&self.summary.provider);
            let key = crate::accounts::Key::new(
                kind,
                self.settings.account.clone(),
                self.account_model(),
            );
            if let Some(center) = crate::accounts::get(cx) {
                center.update(cx, |center, cx| center.refresh(key.clone(), false, cx));
            }
            let reset = crate::accounts::get(cx).and_then(|center| {
                center
                    .read(cx)
                    .usage
                    .get(&key)
                    .and_then(|state| state.snapshot.as_ref())
                    .and_then(|s| s.exhausted_reset())
            });
            if let Some(at) = reset {
                self.settings.usage_limit.as_mut().unwrap().resets_at = Some(at);
                self.save_settings(cx);
            }
        }
        cx.notify();
    }
    pub(super) fn bump_usage_resume_generation(&mut self) {
        self.usage_resume_generation = self.usage_resume_generation.wrapping_add(1);
    }
    pub(crate) fn usage_resume_pending(&self) -> bool {
        self.usage_resume_pending
    }
    pub(super) fn run_pending_workspace_usage_resume(&mut self, cx: &mut Context<Self>) {
        if let Some((automatic, resets_at, generation)) = self.pending_workspace_usage_resume.take()
        {
            self.usage_resume_pending = false;
            if !self.resume_usage_inner(automatic, resets_at, Some(generation), cx) {
                cx.emit(SessionChanged);
            }
        }
    }
    pub(crate) fn set_usage_reset_at(&mut self, resets_at: i64, cx: &mut Context<Self>) {
        if let Some(limit) = self.settings.usage_limit.as_mut()
            && limit.resets_at.is_none()
        {
            limit.resets_at = Some(resets_at);
            self.save_settings(cx);
        }
    }
    pub(crate) fn resume_usage(&mut self, cx: &mut Context<Self>) -> bool {
        self.resume_usage_inner(false, None, None, cx)
    }
    pub(crate) fn resume_usage_auto(
        &mut self,
        expected_resets_at: Option<i64>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.resume_usage_inner(true, expected_resets_at, None, cx)
    }
    fn resume_usage_inner(
        &mut self,
        automatic: bool,
        expected_resets_at: Option<i64>,
        expected_generation: Option<u64>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.needs_history_restore() || (!self.loaded && self.settings.usage_limit.is_none()) {
            if self.usage_resume_pending {
                return false;
            }
            self.usage_resume_pending = true;
            let generation = expected_generation.unwrap_or(self.usage_resume_generation);
            let resets_at = expected_resets_at
                .or_else(|| self.settings.usage_limit.as_ref().and_then(|l| l.resets_at));
            self.defer_history_action(
                move |this, cx| {
                    this.usage_resume_pending = false;
                    let _ = this.resume_usage_inner(automatic, resets_at, Some(generation), cx);
                },
                cx,
            );
            return false;
        }
        if self.workspace_checking {
            if self.usage_resume_pending {
                return false;
            }
            self.usage_resume_pending = true;
            let generation = expected_generation.unwrap_or(self.usage_resume_generation);
            let resets_at = expected_resets_at
                .or_else(|| self.settings.usage_limit.as_ref().and_then(|l| l.resets_at));
            self.pending_workspace_usage_resume = Some((automatic, resets_at, generation));
            return false;
        }
        if expected_generation.is_some_and(|generation| generation != self.usage_resume_generation)
        {
            return false;
        }
        if self.busy || self.stopping || self.account_switching || self.workspace_waiting() {
            return false;
        }
        let Some(limit) = self.settings.usage_limit.as_ref() else {
            return false;
        };
        if automatic
            && (!limit.resume_at_reset
                || expected_resets_at.is_some_and(|at| limit.resets_at != Some(at)))
        {
            return false;
        }
        if automatic {
            if !limit.resume_due(usage::now_ms(), false)
                || self.settings.worktree_removed
                || self.settings.new_worktree
                || self.is_remote()
                || self.summary.archived
                || self.editing_last_turn.pending()
                || self.settings.pending_provider_switch.is_some()
                || self.settings.handoff.is_some()
            {
                return false;
            }
            let Some(grant) = self.settings.usage_grant.as_ref() else {
                return false;
            };
            if grant.provider != self.summary.provider
                || grant.account != self.settings.account.id
                || grant.model != self.model
                || grant.cwd != self.execution_cwd()
                || grant.reset != limit.resets_at
                || grant.prompt
                    != usage::ResumeGrant::prompt_key(self.transcript.read(cx).source_rows())
            {
                return false;
            }
        }
        if self.settings.mono.is_some() && !automatic {
            let kind = Kind::from_id(&self.summary.provider);
            if self.settings.account.id != natsu_core::accounts::DEFAULT
                && crate::accounts::get(cx).is_some_and(|center| {
                    !center.read(cx).book.exists(kind, &self.settings.account.id)
                })
            {
                self.account_unavailable(cx);
                return false;
            }
            self.settings.usage_limit = None;
            self.bump_usage_resume_generation();
            self.status = "Ready".into();
            self.save_settings(cx);
            cx.emit(UsageResumed);
            cx.emit(SessionChanged);
            cx.notify();
            return true;
        }
        self.settings.automatic_resume = automatic.then(|| limit.clone());
        let staged = std::mem::take(&mut self.attachments);
        let launched = self.launch_prompt("Continue from where you left off.".into(), cx);
        self.settings.automatic_resume = None;
        self.attachments = staged;
        if launched {
            cx.emit(SessionChanged);
            cx.notify();
        }
        launched
    }
    pub(super) fn recover_usage_after_model_change(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.stopping || self.settings.usage_limit.take().is_none() {
            return;
        }
        self.bump_usage_resume_generation();
        self.status = "Ready".into();
        self.follow_ups.state.paused = false;
        for message in &mut self.follow_ups.state.messages {
            message.error = None;
        }
        self.save_settings(cx);
        self.save_follow_ups(cx);
        if self.settings.mono.is_some() {
            cx.emit(UsageResumed);
        }
        cx.emit(SessionChanged);
        cx.notify();
    }
    /// Moves this conversation to another account in place. A limited
    /// session resumes on the new account; an idle one just waits for the
    /// next message there.
    pub(crate) fn switch_account(&mut self, profile: Profile, cx: &mut Context<Self>) {
        if self.editing_last_turn.pending() {
            return;
        }
        if self.needs_history_restore() {
            self.defer_history_action(move |this, cx| this.switch_account(profile, cx), cx);
            return;
        }
        if self.busy
            || self.stopping
            || self.account_switching
            || self.settings.account.id == profile.id
        {
            return;
        }
        // Manual account switching immediately overrides any automatic failover state.
        self.clear_failover_state(cx);
        let limit = self.account_recovery_limit(cx);
        let limited = limit.is_some();
        if limited {
            self.settings.usage_limit = limit;
        }
        self.attach_account(cx);
        let from = self.settings.account.clone();
        let thread = self.summary.provider_id.clone();
        let expected = thread.clone();
        let kind = Kind::from_id(&self.summary.provider);
        let can_transfer = !(kind == Kind::Codex && self.settings.mono.is_some());
        let to = profile.clone();
        self.account_switching = true;
        let work = cx.background_executor().spawn(async move {
            thread
                .as_ref()
                .is_some_and(|id| can_transfer && from.transfer(&to, kind, id).is_ok())
        });
        let old = self.settings.account.id.clone();
        cx.spawn(async move |this, cx| {
            let carried = work.await;
            let _ = this.update(cx, |this, cx| {
                this.account_switching = false;
                if this.busy
                    || (limited && this.settings.usage_limit.is_none())
                    || this.settings.account.id != old
                    || this.summary.provider_id != expected
                    || crate::accounts::get(cx)
                        .is_some_and(|center| !center.read(cx).book.exists(kind, &profile.id))
                {
                    return;
                }
                if !carried {
                    let switch_reason = if limited {
                        natsu_core::agent::SwitchReason::QuotaExhausted
                    } else if this
                        .transcript
                        .read(cx)
                        .source_rows()
                        .last()
                        .is_some_and(|row| row.role == "error")
                    {
                        natsu_core::agent::SwitchReason::ProviderError
                    } else {
                        natsu_core::agent::SwitchReason::ManualSwitch
                    };
                    if this.settings.pending_provider_switch.is_none() {
                        this.settings.pending_provider_switch =
                            Some(natsu_core::agent::ProviderSwitch {
                                from: this.summary.provider.clone(),
                                model_label: this.model_label().to_string(),
                                cwd: this.execution_cwd().to_owned(),
                                model: this.model.clone(),
                                model_settings: this.settings.model_settings.clone(),
                                effort: this.settings.effort.clone(),
                                fast: this.settings.fast,
                                service_tier: this.settings.service_tier.clone(),
                                thinking: this.settings.thinking,
                                reason: switch_reason,
                                account: this.settings.account.clone(),
                                provider_id: this.summary.provider_id.clone(),
                            });
                    }
                    this.summary.provider_id = None;
                    let store = this.store.clone();
                    let id = this.summary.id;
                    let expected = expected.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let _ = locked(&store)
                                .and_then(|s| s.reset_provider_id_if(id, expected.as_deref()));
                        })
                        .detach();
                    this.handoff_editor = None;
                    this.handoff_summary = None;
                    this.settings.handoff =
                        Some(this.local_handoff(&this.summary.provider, switch_reason, cx));
                } else if let Some(id) = &this.summary.provider_id {
                    natsu_core::provider::forget_session(
                        kind,
                        id,
                        &old,
                        Path::new(this.execution_cwd()),
                    );
                }
                this.dismiss_model_pickers(cx);
                this.settings.account = profile;
                this.catalog.clear();
                this.refresh_catalog(cx);
                this.save_settings(cx);
                if limited {
                    this.resume_usage(cx);
                } else {
                    cx.emit(SessionChanged);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    pub(crate) fn account_unavailable(&mut self, cx: &mut Context<Self>) {
        self.dismiss_model_pickers(cx);
        self.stop_if_busy(natsu_core::agent::StopReason::Account, cx);
        self.follow_ups.state.paused = true;
        self.follow_ups.requested = None;
        self.save_follow_ups(cx);
        self.catalog_epoch += 1;
        self.catalog.clear();
        self.status =
            tr("This provider account is no longer signed in. Choose another account to continue.")
                .into();
        cx.notify();
    }
    pub(crate) fn account_authenticated(&mut self, cx: &mut Context<Self>) {
        self.dismiss_model_pickers(cx);
        self.attach_account(cx);
        self.refresh_catalog(cx);
        cx.notify();
    }
    pub(super) fn usage_notice(&self, mono: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let limit = self.settings.usage_limit.as_ref()?;
        let now = usage::now_ms();
        let armed = limit.resume_at_reset;
        let waiting = limit.waiting(now) || armed;
        let switching = self.account_switching;
        let kind = Kind::from_id(&self.summary.provider);
        let reset = usage_reset_label(limit, now)
            .or_else(|| Some(tr("Reset time unknown. Resume manually.").to_owned()));
        let mut controls = div()
            .flex()
            .when(!mono, |d| d.flex_shrink_0())
            .items_center()
            .gap(px(if mono { 12. } else { 8. }))
            .when(mono, |d| d.flex_wrap().gap_y(px(6.)))
            .when(mono, |d| {
                d.child(
                    usage_button(
                        "usage-model-picker",
                        tr("Choose another model"),
                        false,
                        switching,
                        true,
                    )
                    .h(px(26.))
                    .gap(px(4.))
                    .text_size(px(11.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(content(1.))
                    .bg(content(0.1))
                    .child(tr("Choose another model"))
                    .child(icon("chevron-down", 11.).text_color(content(0.5)))
                    .when(!switching, |d| {
                        d.on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_menu(ComposerMenu::Model, window, cx)
                        }))
                    }),
                )
            });
        if natsu_core::accounts::supports_profiles(kind)
            && crate::accounts::get(cx).is_some_and(|center| {
                center
                    .read(cx)
                    .book
                    .list(kind)
                    .iter()
                    .any(|a| a.id != self.settings.account.id)
            })
        {
            controls = controls.child(
                usage_button(
                    "usage-account-picker",
                    tr("Choose another account"),
                    false,
                    switching,
                    mono,
                )
                .relative()
                .gap(px(4.))
                .when(mono, |d| {
                    d.h(px(26.))
                        .text_size(px(11.))
                        .text_color(content(1.))
                        .bg(content(0.1))
                })
                .child(self.account_anchor.probe())
                .child(if switching {
                    tr("Switching…")
                } else if mono {
                    tr("Choose another account")
                } else {
                    tr("Switch account")
                })
                .child(icon("chevron-down", 12.).text_color(content(0.5)))
                .when(!switching, |d| {
                    d.on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_menu(ComposerMenu::Account, window, cx)
                    }))
                }),
            );
        }
        let resume = if waiting {
            if armed && !limit.waiting(now) {
                tr("Cancel the automatic resume")
            } else if armed {
                tr("Resuming at reset")
            } else {
                tr("Resume at reset")
            }
        } else {
            tr("Resume")
        };
        controls = controls
            .child(
                usage_button(
                    "resume-usage-limit",
                    if waiting && armed {
                        tr("Cancel the automatic resume")
                    } else {
                        resume
                    },
                    waiting && armed,
                    switching,
                    false,
                )
                .when(mono && !(waiting && armed), |d| d.text_color(content(0.6)))
                .child(
                    icon(if waiting { "clock" } else { "play" }, 14.)
                        .text_color(if waiting && armed {
                            gpui::rgb(AMBER_400).into()
                        } else {
                            content(if mono { 0.6 } else { 0.55 })
                        })
                        .group_hover("resume-usage-limit", |s| s.text_color(content(1.))),
                )
                .child(resume)
                .when(!switching, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        if waiting {
                            if let Some(limit) = &this.settings.usage_limit {
                                let enabled = !limit.resume_at_reset;
                                this.set_usage_resume_at_reset(enabled, cx);
                            }
                        } else {
                            let kind = Kind::from_id(&this.summary.provider);
                            let account_id = this.settings.account.id.clone();
                            if let Some(center) = crate::accounts::get(cx) {
                                center.update(cx, |center, cx| {
                                    center.allow_probe_for_account(kind, &account_id, cx);
                                });
                            }
                            this.resume_usage(cx);
                        }
                    }))
                }),
            )
            .when(!mono, |controls| {
                controls.child(
                    usage_button(
                        "dismiss-usage-limit",
                        tr("Dismiss usage limit notice"),
                        false,
                        false,
                        false,
                    )
                    .w(px(24.))
                    .px_0()
                    .child(
                        icon("close", 14.)
                            .text_color(content(0.55))
                            .group_hover("dismiss-usage-limit", |s| s.text_color(content(1.))),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.usage_limit = None;
                        this.bump_usage_resume_generation();
                        this.save_settings(cx);
                        cx.notify();
                    })),
                )
            });
        let heading = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(8.))
            .whitespace_nowrap()
            .child(icon("gauge", 14.).text_color(gpui::rgb(AMBER_400)))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(content(0.85))
                    .child(if mono {
                        tr_fmt(
                            "{provider} usage limit reached",
                            &[("provider", &kind.label())],
                        )
                    } else {
                        tr("Usage limit reached").into()
                    }),
            );
        let notice = div()
            .id("usage-limit-notice")
            .debug_selector(|| "usage-limit-notice".into())
            .role(Role::Status)
            .aria_label(tr("Usage limit reached"))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(content(if mono { 0.6 } else { 0.55 }));
        Some(if mono {
            notice.mx(px(6.)).mb(px(8.)).rounded(px(8.)).border_1().border_color(tint(AMBER_400,0.2)).bg(tint(AMBER_400,0.06))
                .px(px(12.)).py(px(10.)).child(heading)
                .child(div().pl(px(22.))
                    .child(div().mt(px(4.)).text_size(px(12.)).line_height(px(19.5)).text_color(content(0.6))
                        .child(tr("Your conversation is saved. Choose another model or account to keep going.")))
                    .children(reset.map(|label| div().mt(px(4.)).text_color(content(0.45)).child(label)))
                    .child(controls.mt(px(8.))))
                .into_any_element()
        } else {
            notice
                .px(px(8.))
                .child(
                    div()
                        .id("usage-limit-banner")
                        .debug_selector(|| "usage-limit-banner".into())
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded_t(px(10.))
                        .border_1()
                        .border_b_0()
                        .border_color(tint(AMBER_400, 0.25))
                        .bg(tint(AMBER_400, 0.1))
                        .px(px(8.))
                        .child(heading)
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .child(reset.unwrap_or_default()),
                        )
                        .child(controls),
                )
                .into_any_element()
        })
    }
}

fn usage_button(
    id: &'static str,
    label: &'static str,
    primary: bool,
    disabled: bool,
    raised: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .group(id)
        .role(Role::Button)
        .aria_label(label)
        .h(px(24.))
        .px(px(6.))
        .rounded_md()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .text_size(px(12.))
        .line_height(px(16.))
        .whitespace_nowrap()
        .text_color(if primary {
            gpui::rgb(AMBER_400).into()
        } else {
            content(0.55)
        })
        .when(disabled, |d| d.opacity(0.45))
        .when(!disabled, |d| {
            d.cursor_pointer().hover(move |s| {
                s.bg(content(if raised { 0.15 } else { 0.1 }))
                    .text_color(content(1.))
            })
        })
}

/// Shared reset wording for desktop and its paired phone.
pub(super) fn usage_reset_label(limit: &Limit, now: i64) -> Option<String> {
    limit.resets_at.map(|at| {
        if at <= now {
            return tr("Limit has reset").to_owned();
        }
        let when = chrono::DateTime::from_timestamp_millis(at)
            .map(|d| {
                let local = d.with_timezone(&chrono::Local);
                let today = chrono::Local::now().date_naive() == local.date_naive();
                local
                    .format(if today {
                        "%-I:%M %p"
                    } else {
                        "%b %-d, %-I:%M %p"
                    })
                    .to_string()
            })
            .unwrap_or_default();
        format!(
            "Resets {when} · in {}",
            usage::Window {
                used_percent: 100.,
                minutes: 300,
                resets_at: Some(at)
            }
            .countdown(now)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn account_recovery_uses_the_terminal_limit_without_reviving_an_older_failure(
        cx: &mut gpui::TestAppContext,
    ) {
        use natsu_core::transcript::Row;
        let store = Arc::new(std::sync::Mutex::new(
            natsu_core::store::Store::open(Path::new(":memory:")).unwrap(),
        ));
        let summary = locked(&store)
            .unwrap()
            .create("claude", "/fixture")
            .unwrap();
        let view = cx.new(|cx| Conversation::new(summary, store, cx));
        view.update(cx, |view, cx| {
            let row = |role: &str, text: &str| Row {
                role: role.into(),
                text: text.into(),
                first: true,
                sent_at: None,
                delivered: false,
            };
            for role in ["error", "system"] {
                view.transcript.update(cx, |v, cx| {
                    v.patch(
                        0,
                        vec![row("user", "Keep going"), row(role, "rate_limit")],
                        cx,
                    );
                });
                assert!(view.account_recovery_limit(cx).is_some());
            }
            view.transcript.update(cx, |v, cx| {
                v.patch(
                    2,
                    vec![row("user", "Try again"), row("assistant", "Completed")],
                    cx,
                );
            });
            assert!(view.account_recovery_limit(cx).is_none());
            view.transcript.update(cx, |v, cx| {
                v.patch(4, vec![row("system", "Network timeout")], cx);
            });
            assert!(view.account_recovery_limit(cx).is_none());

            // A reply is never an error because of the words in it. Only agy's
            // own quota line, saved as a reply by earlier versions, counts.
            let about = "Done. The banner now appears when the provider reports quota exceeded.";
            let agy = "Parser done.\n⚠ Individual quota reached. Resets in 4h36m24s.";
            for (provider, reply, limited) in [
                ("claude", about, false),
                ("claude", agy, false),
                ("antigravity", about, false),
                ("antigravity", agy, true),
            ] {
                view.summary.provider = provider.into();
                view.transcript.update(cx, |v, cx| {
                    v.patch(4, vec![row("assistant", reply)], cx);
                });
                let limit = view.account_recovery_limit(cx);
                assert_eq!(limit.is_some(), limited, "{provider}: {reply}");
                assert!(limit.is_none_or(|limit| limit.resets_at.is_none()));
            }
        });
    }

    #[gpui::test]
    fn claude_limit_code_opens_recovery_and_preserves_the_reported_reset(
        cx: &mut gpui::TestAppContext,
    ) {
        let store = Arc::new(std::sync::Mutex::new(
            natsu_core::store::Store::open(Path::new(":memory:")).unwrap(),
        ));
        let summary = locked(&store)
            .unwrap()
            .create("claude", "/fixture")
            .unwrap();
        let view = cx.new(|cx| Conversation::new(summary, store, cx));
        view.update(cx, |view, cx| {
            view.status = "rate_limit".into();
            view.detect_usage_limit(cx);
            assert!(view.settings.usage_limit.is_some());
            assert!(view.follow_ups.state.paused);
            let reported = Limit {
                resets_at: Some(usage::now_ms() + 3_600_000),
                resume_at_reset: false,
            };
            view.settings.usage_limit = Some(reported.clone());
            view.detect_usage_limit(cx);
            assert_eq!(view.settings.usage_limit, Some(reported));
        });
    }

    #[gpui::test]
    fn usage_banner_matches_the_composer_and_can_arm_cancel_and_dismiss(
        cx: &mut gpui::TestAppContext,
    ) {
        let store = Arc::new(std::sync::Mutex::new(
            natsu_core::store::Store::open(Path::new(":memory:")).unwrap(),
        ));
        let mut summary = locked(&store)
            .unwrap()
            .create("claude", "/fixture")
            .unwrap();
        summary.has_messages = true;
        let id = summary.id;
        let saved = store.clone();
        let window = cx.update(|cx| {
            crate::accounts::install(store.clone(), cx);
            crate::accounts::get(cx).unwrap().update(cx, |center, _| {
                center.book.add(Kind::Claude, "Other account").unwrap();
            });
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    let mut view = Conversation::new(summary, store, cx);
                    view.loaded = true;
                    view.status = "Claude Code reached its usage limit.".into();
                    view.settings.usage_limit = Some(Limit {
                        resets_at: Some(usage::now_ms() + 3_600_000),
                        resume_at_reset: false,
                    });
                    view
                })
            })
            .unwrap()
        });
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.refresh().unwrap();
        let banner = visual.debug_bounds("usage-limit-banner").unwrap();
        let composer = visual.debug_bounds("composer-box").unwrap();
        let resume = visual.debug_bounds("resume-usage-limit").unwrap();
        let account = visual.debug_bounds("usage-account-picker").unwrap();
        let dismiss = visual.debug_bounds("dismiss-usage-limit").unwrap();
        assert_eq!(banner.size.height, px(32.));
        assert_eq!(resume.size.height, px(24.));
        assert_eq!(dismiss.size, gpui::size(px(24.), px(24.)));
        assert_eq!(banner.bottom(), composer.top());
        assert_eq!(banner.left(), composer.left() + px(8.));
        assert_eq!(banner.right(), composer.right() - px(8.));
        assert_eq!(account.right() + px(8.), resume.left());
        assert_eq!(resume.right() + px(8.), dismiss.left());
        assert!(visual.debug_bounds("usage-model-picker").is_none());
        assert!(visual.debug_bounds("provider-status").is_none());

        visual.simulate_click(resume.center(), Default::default());
        assert!(
            window
                .update(visual, |v, _, _| v
                    .settings
                    .usage_limit
                    .as_ref()
                    .unwrap()
                    .resume_at_reset)
                .unwrap()
        );
        assert!(
            locked(&saved)
                .unwrap()
                .agent_settings(id)
                .unwrap()
                .unwrap()
                .usage_limit
                .unwrap()
                .resume_at_reset
        );
        visual.refresh().unwrap();
        let resume = visual.debug_bounds("resume-usage-limit").unwrap();
        visual.simulate_click(resume.center(), Default::default());
        assert!(
            !window
                .update(visual, |v, _, _| v
                    .settings
                    .usage_limit
                    .as_ref()
                    .unwrap()
                    .resume_at_reset)
                .unwrap()
        );

        // Unknown or elapsed reset times keep a manual Resume control and the
        // same right-aligned actions, as in React's composer variant.
        for resets_at in [None, Some(usage::now_ms() - 1_000)] {
            window
                .update(visual, |v, _, cx| {
                    v.settings.usage_limit.as_mut().unwrap().resets_at = resets_at;
                    cx.notify();
                })
                .unwrap();
            visual.refresh().unwrap();
            assert_eq!(
                visual.debug_bounds("resume-usage-limit").unwrap().right(),
                resume.right()
            );
        }
        visual.simulate_click(dismiss.center(), Default::default());
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("usage-limit-notice").is_none());
        assert!(
            window
                .update(visual, |v, _, _| v.settings.usage_limit.is_none())
                .unwrap()
        );
    }

    #[gpui::test]
    fn subscription_limits_persist_and_release_a_mono_only_once_when_armed(
        cx: &mut gpui::TestAppContext,
    ) {
        let store = Arc::new(std::sync::Mutex::new(
            natsu_core::store::Store::open(Path::new(":memory:")).unwrap(),
        ));
        let summary = locked(&store).unwrap().create("codex", "/fixture").unwrap();
        let id = summary.id;
        let view = cx.new(|cx| Conversation::new(summary, store.clone(), cx));
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            v.settings.mono = Some(natsu_core::agent::MonoContext {
                mono: Default::default(),
                root: "/fixture".into(),
                executable: "/fixture/binary".into(),
            });
            v.status = "Usage limit reached: Fixture subscription exhausted".into();
            v.detect_usage_limit(cx);
            assert!(v.settings.usage_limit.is_some());
            assert!(v.follow_ups.state.paused);
        });
        cx.run_until_parked();
        assert!(
            locked(&store)
                .unwrap()
                .agent_settings(id)
                .unwrap()
                .unwrap()
                .usage_limit
                .is_some()
        );
        let resumed = std::rc::Rc::new(std::cell::Cell::new(0));
        cx.update(|cx| {
            let count = resumed.clone();
            cx.subscribe(&view, move |_, _: &UsageResumed, _| {
                count.set(count.get() + 1)
            })
            .detach();
        });
        view.update(cx, |v, cx| {
            v.settings.usage_limit.as_mut().unwrap().resets_at = Some(usage::now_ms() - 31_000);
            v.tick_usage(cx);
            assert!(v.settings.usage_limit.is_some());
            v.settings.usage_limit.as_mut().unwrap().resume_at_reset = true;
            v.tick_usage(cx);
            assert!(v.settings.usage_limit.is_some());
            v.resume_usage(cx);
            assert!(v.settings.usage_limit.is_none());
            v.tick_usage(cx);
        });
        cx.run_until_parked();
        assert_eq!(resumed.get(), 1);
    }

    #[gpui::test]
    fn auth_notice_shows_for_codex_refresh_token_expiry_and_ignores_network_errors(
        cx: &mut gpui::TestAppContext,
    ) {
        let store = Arc::new(std::sync::Mutex::new(
            natsu_core::store::Store::open(Path::new(":memory:")).unwrap(),
        ));
        let summary = locked(&store).unwrap().create("codex", "/fixture").unwrap();
        let view = cx.new(|cx| Conversation::new(summary, store, cx));
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            for message in [
                "Your access token could not be refreshed because your refresh token was already used. Please log out and sign in again.",
                "refresh_token_reused",
                "Please sign in again",
            ] {
                v.status = message.into();
                assert!(
                    v.auth_notice(cx).is_some(),
                    "expected auth_notice for: {message}"
                );
            }
            v.status = "Network timeout".into();
            assert!(v.auth_notice(cx).is_none());
        });
    }

    #[gpui::test]
    fn resume_usage_keeps_persisted_limit_when_account_is_unavailable(
        cx: &mut gpui::TestAppContext,
    ) {
        let store = Arc::new(std::sync::Mutex::new(
            natsu_core::store::Store::open(Path::new(":memory:")).unwrap(),
        ));
        cx.update(|cx| crate::accounts::install(store.clone(), cx));
        let summary = locked(&store)
            .unwrap()
            .create("claude", "/fixture")
            .unwrap();
        let id = summary.id;
        let past = usage::now_ms() - 60_000;
        let mut settings = natsu_core::agent::Settings::default();
        settings.account.id = "removed-account".into();
        settings.usage_limit = Some(Limit {
            resets_at: Some(past),
            resume_at_reset: true,
        });
        locked(&store)
            .unwrap()
            .save_agent_settings(id, &settings)
            .unwrap();
        let view = cx.new(|cx| Conversation::new(summary, store.clone(), cx));
        view.update(cx, |v, cx| v.load(cx));
        cx.run_until_parked();

        view.update(cx, |v, cx| {
            assert!(!v.resume_usage_auto(Some(past), cx));
            assert!(!v.busy);
            assert_eq!(v.settings.usage_limit, settings.usage_limit);
            assert!(!v.resume_usage(cx));
            assert!(!v.busy);
            assert_eq!(v.settings.usage_limit, settings.usage_limit);
        });
        cx.run_until_parked();
        assert_eq!(
            locked(&store)
                .unwrap()
                .agent_settings(id)
                .unwrap()
                .unwrap()
                .usage_limit,
            settings.usage_limit
        );
    }

    #[gpui::test]
    fn deferred_resume_usage_aborts_when_cancelled_during_history_restore(
        cx: &mut gpui::TestAppContext,
    ) {
        let store = Arc::new(std::sync::Mutex::new(
            natsu_core::store::Store::open(Path::new(":memory:")).unwrap(),
        ));
        let summary = locked(&store).unwrap().create("codex", "/fixture").unwrap();
        let id = summary.id;
        locked(&store)
            .unwrap()
            .write_rows(
                id,
                0,
                &[natsu_core::transcript::Row {
                    role: "user".into(),
                    text: "previous turn".into(),
                    first: true,
                    sent_at: None,
                    delivered: true,
                }],
            )
            .unwrap();
        let past = usage::now_ms() - 60_000;
        let settings = natsu_core::agent::Settings {
            usage_limit: Some(Limit {
                resets_at: Some(past),
                resume_at_reset: true,
            }),
            ..Default::default()
        };
        locked(&store)
            .unwrap()
            .save_agent_settings(id, &settings)
            .unwrap();
        let view = cx.new(|cx| Conversation::new(summary, store.clone(), cx));
        view.update(cx, |v, cx| v.load(cx));
        cx.run_until_parked();

        // Simulate evicted history reloading while an automatic resume is deferred,
        // and the user cancelling resume_at_reset before reload completes.
        view.update(cx, |v, cx| {
            v.history_unloaded = true;
            assert!(!v.resume_usage_auto(Some(past), cx));
            assert!(v.usage_resume_pending());
            v.set_usage_resume_at_reset(false, cx);
        });
        cx.run_until_parked();

        view.update(cx, |v, cx| {
            assert!(!v.usage_resume_pending());
            assert!(!v.busy);
            assert_eq!(
                v.settings.usage_limit,
                Some(Limit {
                    resets_at: Some(past),
                    resume_at_reset: false,
                })
            );
            let prompts = v
                .transcript
                .read(cx)
                .source_rows()
                .iter()
                .filter(|row| row.text.contains("Continue from where you left off."))
                .count();
            assert_eq!(prompts, 0);
        });
    }

    #[gpui::test]
    fn resume_usage_preserves_staged_composer_attachments(cx: &mut gpui::TestAppContext) {
        let store = Arc::new(std::sync::Mutex::new(
            natsu_core::store::Store::open(Path::new(":memory:")).unwrap(),
        ));
        let summary = locked(&store).unwrap().create("codex", "/fixture").unwrap();
        let id = summary.id;
        let past = usage::now_ms() - 60_000;
        let settings = natsu_core::agent::Settings {
            usage_limit: Some(Limit {
                resets_at: Some(past),
                resume_at_reset: true,
            }),
            ..Default::default()
        };
        locked(&store)
            .unwrap()
            .save_agent_settings(id, &settings)
            .unwrap();
        let view = cx.new(|cx| Conversation::new(summary, store.clone(), cx));
        view.update(cx, |v, cx| v.load(cx));
        cx.run_until_parked();

        let staged = std::path::PathBuf::from("/fixture/staged-note.txt");
        view.update(cx, |v, cx| {
            v.attachments.push(staged.clone());
            assert!(v.resume_usage(cx));
            assert_eq!(v.attachments, vec![staged]);
            assert!(v.settings.usage_limit.is_none());
        });
    }
}
