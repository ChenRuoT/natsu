//! Two-tier automatic failover orchestration for local conversations.
//!
//! - Tier 1: Same-provider healthy account migration on `usage_limit` (reusing
//!   `Profile::transfer` and `resume_usage` for lossless native context).
//! - Tier 2: Ordered cross-model fallback chain (reusing `ProviderSwitch` and
//!   `local_handoff`) while preserving the conversation's primary model config.

use super::*;
use crate::accounts::failover::FailureKind;
use natsu_core::{
    accounts::Profile,
    agent::{FailoverInfo, FailoverTier, ProviderSwitch, SwitchReason},
    provider::Kind,
    transcript::Row,
    usage::{self, Limit},
};
use std::collections::HashMap;
use std::path::Path;

/// Maximum automatic failover retries allowed for a single user turn.
pub(crate) const MAX_AUTO_FAILOVER_ATTEMPTS: u8 = 3;

#[derive(Clone, Debug)]
pub(crate) struct PrimaryTarget {
    pub provider: String,
    pub model: Option<String>,
    pub account: Profile,
    pub effort: Option<String>,
    pub fast: bool,
    pub service_tier: Option<String>,
    pub thinking: Option<bool>,
    pub model_settings: HashMap<String, String>,
}

#[derive(Default)]
pub(crate) struct FailoverState {
    /// Original primary target before any Tier-2 cross-model fallback in this turn.
    pub primary: Option<PrimaryTarget>,
    /// User prompt for the turn currently being recovered.
    pub active_prompt: Option<String>,
    /// Automatic failover retries already executed for the current turn.
    pub attempts: u8,
    /// Same-provider account IDs already attempted during this turn.
    pub tried_accounts: Vec<String>,
    /// `(provider_id, model_id)` pairs already attempted during this turn.
    pub tried_models: Vec<(String, Option<String>)>,
    /// Exclusive half-open probe token held by the currently running turn, if any.
    pub active_probe: Option<u64>,
    /// Attribution metadata for the active failover turn.
    pub active_info: Option<FailoverInfo>,
    /// True while an automatic failover retry is launching its turn.
    pub launching_retry: bool,
}

impl FailoverState {
    pub(crate) fn begin_user_turn(&mut self, prompt: &str) {
        if self.launching_retry {
            self.launching_retry = false;
            return;
        }
        self.primary = None;
        self.active_prompt = Some(prompt.to_owned());
        self.attempts = 0;
        self.tried_accounts.clear();
        self.tried_models.clear();
        self.active_info = None;
    }

    pub(crate) fn reset_turn(&mut self) {
        self.primary = None;
        self.active_prompt = None;
        self.attempts = 0;
        self.tried_accounts.clear();
        self.tried_models.clear();
        self.active_probe = None;
        self.active_info = None;
        self.launching_retry = false;
    }
}

/// Classifies a finished non-Ready turn status into a recoverable failover failure kind.
pub(crate) fn classify_failure(status: &str, usage_limit: Option<&Limit>) -> Option<FailureKind> {
    if usage_limit.is_some() || Limit::from_error(status).is_some() {
        return Some(FailureKind::QuotaExhausted);
    }
    let trimmed = status.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("Ready")
        || trimmed.eq_ignore_ascii_case("stopped")
        || trimmed.eq_ignore_ascii_case("cancelled")
        || trimmed.eq_ignore_ascii_case("canceled")
        || trimmed.starts_with("Waiting for")
    {
        return None;
    }
    Some(FailureKind::ProviderError)
}

/// Returns `true` if the latest turn in `rows` already executed a potentially
/// mutating tool call or command before failing.
pub(crate) fn turn_had_side_effects(rows: &[Row]) -> bool {
    let Some(prompt_ix) = rows.iter().rposition(|row| row.first && row.is_prompt()) else {
        return false;
    };
    for row in &rows[prompt_ix + 1..] {
        if row.role != "tool" {
            continue;
        }
        let Ok(call) = serde_json::from_str::<natsu_core::tool::ToolCall>(&row.text) else {
            return true;
        };
        if !is_read_only_tool(&call.name) {
            return true;
        }
    }
    false
}

fn is_read_only_tool(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "provider-handoff"
            | "read"
            | "read_file"
            | "view_file"
            | "glob"
            | "grep"
            | "search"
            | "find"
            | "ls"
            | "list_dir"
            | "list_files"
            | "web_search"
            | "web_fetch"
            | "todo_read"
    )
}

impl Conversation {
    /// Clears any active automatic failover state and releases any in-flight
    /// half-open probe token (called on manual account/model switches or stops).
    pub(super) fn clear_failover_state(&mut self, cx: &mut Context<Self>) {
        if let Some(token) = self.failover.active_probe.take()
            && let Some(center) = crate::accounts::get(cx)
        {
            center.update(cx, |center, _| center.failover.release_probe(token));
        }
        self.failover.reset_turn();
    }

    /// Resolves the display label for the current account on `TurnInfo`.
    pub(super) fn current_account_label(&self, cx: &gpui::App) -> Option<String> {
        let kind = Kind::from_id(&self.summary.provider);
        if !natsu_core::accounts::supports_accounts(kind) {
            return None;
        }
        crate::accounts::get(cx)
            .map(|center| {
                center
                    .read(cx)
                    .account_label(kind, &self.settings.account.id)
            })
            .or_else(|| {
                (self.settings.account.id != natsu_core::accounts::DEFAULT)
                    .then(|| self.settings.account.id.clone())
            })
    }

    /// Called at the end of a local non-mono turn to update the shared cooldown
    /// table and trigger Tier-1 or Tier-2 automatic failover when configured.
    /// Returns `true` if an automatic retry was initiated.
    pub(super) fn handle_turn_finished_failover(
        &mut self,
        stopped: bool,
        source_provider: &str,
        source_account: &Profile,
        model_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        let probe = self.failover.active_probe.take();
        if stopped || self.is_remote() || self.settings.mono.is_some() {
            if let Some(token) = probe
                && let Some(center) = crate::accounts::get(cx)
            {
                center.update(cx, |center, _| center.failover.release_probe(token));
            }
            self.failover.reset_turn();
            return false;
        }

        let kind = Kind::from_id(source_provider);
        let now_ms = usage::now_ms();

        // Turn succeeded: clear cooldowns, restore primary model if Tier-2 ran.
        if self.status == "Ready" && self.settings.usage_limit.is_none() {
            if let Some(center) = crate::accounts::get(cx) {
                center.update(cx, |center, cx| {
                    if center
                        .failover
                        .record_success(kind, &source_account.id, model_id, probe)
                    {
                        cx.notify();
                    }
                });
            }
            if let Some(primary) = self.failover.primary.take() {
                self.restore_primary_after_fallback(primary, cx);
            }
            self.failover.reset_turn();
            return false;
        }

        // Turn failed: classify and update shared cooldown table.
        let Some(failure) = classify_failure(&self.status, self.settings.usage_limit.as_ref())
        else {
            if let Some(token) = probe
                && let Some(center) = crate::accounts::get(cx)
            {
                center.update(cx, |center, _| center.failover.release_probe(token));
            }
            return false;
        };

        let resets_at = self
            .settings
            .usage_limit
            .as_ref()
            .and_then(|limit| limit.resets_at);
        if let Some(center) = crate::accounts::get(cx) {
            center.update(cx, |center, cx| {
                if let Some(token) = probe {
                    center.failover.release_probe(token);
                }
                match failure {
                    FailureKind::QuotaExhausted => {
                        center.failover.record_quota_limit(
                            kind,
                            source_account.id.clone(),
                            resets_at,
                            now_ms,
                        );
                    }
                    FailureKind::ProviderError => {
                        center.failover.record_provider_error(
                            kind,
                            source_account.id.clone(),
                            model_id.map(str::to_owned),
                            now_ms,
                        );
                    }
                }
                cx.notify();
            });
        }

        if self.failover.attempts >= MAX_AUTO_FAILOVER_ATTEMPTS {
            if let Some(primary) = self.failover.primary.take() {
                self.restore_primary_after_fallback(primary, cx);
            }
            self.failover.reset_turn();
            return false;
        }

        let Some(prefs) = cx.try_global::<crate::settings::Preferences>().cloned() else {
            return false;
        };

        let had_side_effects = turn_had_side_effects(self.transcript.read(cx).source_rows());
        let from_account_label = crate::accounts::get(cx)
            .map(|center| center.read(cx).account_label(kind, &source_account.id));

        // Tier 1: Same-provider healthy account migration on quota exhaustion.
        if failure == FailureKind::QuotaExhausted
            && prefs.auto_failover_account
            && natsu_core::accounts::supports_profiles(kind)
            && let Some(center) = crate::accounts::get(cx)
        {
            if !self
                .failover
                .tried_accounts
                .iter()
                .any(|id| id == &source_account.id)
            {
                self.failover.tried_accounts.push(source_account.id.clone());
            }
            let allowed = prefs.failover_allowed_accounts(&self.summary.cwd, kind);
            let candidate = center.update(cx, |center, _| {
                center.failover_account_candidate(
                    kind,
                    &source_account.id,
                    allowed.as_deref(),
                    &self.failover.tried_accounts,
                    now_ms,
                )
            });
            if let Some((account, probe_token)) = candidate {
                let target_profile = center.read(cx).profile(&account.id);
                self.failover.attempts = self.failover.attempts.saturating_add(1);
                self.failover.tried_accounts.push(account.id.clone());
                self.failover.active_probe = probe_token;
                self.failover.active_info = Some(FailoverInfo {
                    tier: FailoverTier::Account,
                    from_provider: Some(source_provider.to_owned()),
                    from_model: model_id.map(str::to_owned),
                    from_account: from_account_label,
                    reason: SwitchReason::QuotaExhausted,
                });
                self.auto_switch_account_and_resume(target_profile, had_side_effects, cx);
                return true;
            }
        }

        // Tier 2: Cross-model fallback chain.
        if prefs.auto_failover_models && !prefs.fallback_models.is_empty() {
            if had_side_effects {
                self.turn_notice = Some(
                    tr("Automatic failover paused because earlier tool actions may have changed files. Review and retry manually.")
                        .into(),
                );
                if let Some(primary) = self.failover.primary.take() {
                    self.restore_primary_after_fallback(primary, cx);
                }
                self.failover.reset_turn();
                return false;
            }

            let current_pair = (source_provider.to_owned(), model_id.map(str::to_owned));
            if !self.failover.tried_models.contains(&current_pair) {
                self.failover.tried_models.push(current_pair);
            }

            let switch_reason = match failure {
                FailureKind::QuotaExhausted => SwitchReason::QuotaExhausted,
                FailureKind::ProviderError => SwitchReason::ProviderError,
            };

            let mut selected: Option<(Kind, Option<String>, Profile, Option<u64>)> = None;
            for choice in &prefs.fallback_models {
                let Some(target_kind) = Kind::parse(&choice.provider) else {
                    continue;
                };
                let pair = (target_kind.id().to_owned(), choice.model.clone());
                if self.failover.tried_models.contains(&pair) {
                    continue;
                }
                let target_account = crate::accounts::get(cx)
                    .map(|center| center.read(cx).selected(target_kind, &self.summary.cwd))
                    .unwrap_or_default();
                let decision = crate::accounts::get(cx)
                    .map(|center| {
                        center.update(cx, |center, _| {
                            center.failover.try_acquire(
                                target_kind,
                                &target_account.id,
                                choice.model.as_deref(),
                                now_ms,
                            )
                        })
                    })
                    .unwrap_or(crate::accounts::failover::ProbeDecision::Available);
                if decision.is_usable() {
                    selected = Some((
                        target_kind,
                        choice.model.clone(),
                        target_account,
                        decision.probe_token(),
                    ));
                    break;
                }
            }

            if let Some((target_kind, target_model, target_account, probe_token)) = selected {
                if self.failover.primary.is_none() {
                    self.failover.primary = Some(PrimaryTarget {
                        provider: self.summary.provider.clone(),
                        model: self.model.clone(),
                        account: self.settings.account.clone(),
                        effort: self.settings.effort.clone(),
                        fast: self.settings.fast,
                        service_tier: self.settings.service_tier.clone(),
                        thinking: self.settings.thinking,
                        model_settings: self.settings.model_settings.clone(),
                    });
                }
                self.failover.attempts = self.failover.attempts.saturating_add(1);
                self.failover
                    .tried_models
                    .push((target_kind.id().to_owned(), target_model.clone()));
                self.failover.active_probe = probe_token;
                self.failover.active_info = Some(FailoverInfo {
                    tier: FailoverTier::Model,
                    from_provider: Some(source_provider.to_owned()),
                    from_model: model_id.map(str::to_owned),
                    from_account: from_account_label,
                    reason: switch_reason,
                });
                self.auto_fallback_to_model(
                    target_kind,
                    target_model,
                    target_account,
                    switch_reason,
                    cx,
                );
                return true;
            }
        }

        // Exhausted candidates: restore primary model if a Tier-2 fallback failed.
        if let Some(primary) = self.failover.primary.take() {
            self.restore_primary_after_fallback(primary, cx);
        }
        self.failover.reset_turn();
        false
    }

    /// Tier-1 automatic same-provider account migration and resume.
    fn auto_switch_account_and_resume(
        &mut self,
        profile: Profile,
        had_side_effects: bool,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.stopping || self.account_switching {
            return;
        }
        self.attach_account(cx);
        let from = self.settings.account.clone();
        let thread = self.summary.provider_id.clone();
        let expected = thread.clone();
        let kind = Kind::from_id(&self.summary.provider);
        let to = profile.clone();
        self.account_switching = true;
        self.status = tr("Switching to healthy account…").into();
        let work = cx.background_executor().spawn(async move {
            thread
                .as_ref()
                .is_some_and(|id| from.transfer(&to, kind, id).is_ok())
        });
        let old = self.settings.account.id.clone();
        cx.spawn(async move |this, cx| {
            let carried = work.await;
            let _ = this.update(cx, |this, cx| {
                this.account_switching = false;
                if this.busy
                    || this.settings.account.id != old
                    || this.summary.provider_id != expected
                    || crate::accounts::get(cx)
                        .is_some_and(|center| !center.read(cx).book.exists(kind, &profile.id))
                {
                    this.clear_failover_state(cx);
                    return;
                }
                if !carried {
                    if had_side_effects {
                        this.turn_notice = Some(
                            tr("Automatic failover paused because earlier tool actions may have changed files. Review and retry manually.")
                                .into(),
                        );
                        this.clear_failover_state(cx);
                        cx.notify();
                        return;
                    }
                    if this.settings.pending_provider_switch.is_none() {
                        this.settings.pending_provider_switch = Some(ProviderSwitch {
                            from: this.summary.provider.clone(),
                            model_label: this.model_label().to_string(),
                            cwd: this.execution_cwd().to_owned(),
                            model: this.model.clone(),
                            model_settings: this.settings.model_settings.clone(),
                            effort: this.settings.effort.clone(),
                            fast: this.settings.fast,
                            service_tier: this.settings.service_tier.clone(),
                            thinking: this.settings.thinking,
                            reason: SwitchReason::QuotaExhausted,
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
                    this.settings.handoff = Some(this.local_handoff(
                        &this.summary.provider,
                        SwitchReason::QuotaExhausted,
                        cx,
                    ));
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
                this.failover.launching_retry = true;
                if !this.resume_usage(cx) {
                    this.failover.launching_retry = false;
                    this.clear_failover_state(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Tier-2 automatic cross-model fallback via `ProviderSwitch` + `local_handoff`.
    fn auto_fallback_to_model(
        &mut self,
        target_kind: Kind,
        target_model: Option<String>,
        target_account: Profile,
        reason: SwitchReason,
        cx: &mut Context<Self>,
    ) {
        let changing_provider = self.summary.provider != target_kind.id();
        if changing_provider {
            let changed = locked(&self.store)
                .and_then(|store| store.change_provider(self.summary.id, target_kind.id()));
            if let Err(error) = changed {
                self.status = error;
                self.clear_failover_state(cx);
                cx.notify();
                return;
            }
            if self.settings.pending_provider_switch.is_none() {
                self.settings.pending_provider_switch = Some(ProviderSwitch {
                    from: self.summary.provider.clone(),
                    model_label: self.model_label().to_string(),
                    cwd: self.execution_cwd().to_owned(),
                    model: self.model.clone(),
                    model_settings: self.settings.model_settings.clone(),
                    effort: self.settings.effort.clone(),
                    fast: self.settings.fast,
                    service_tier: self.settings.service_tier.clone(),
                    thinking: self.settings.thinking,
                    reason,
                    account: self.settings.account.clone(),
                    provider_id: self.summary.provider_id.clone(),
                });
            }
            self.summary.provider_id = None;
            self.settings.handoff = Some(self.local_handoff(&self.summary.provider, reason, cx));
            self.handoff_editor = None;
            self.handoff_summary = None;
            self.summary.provider = target_kind.id().into();
            self.completion.update(cx, |completion, cx| {
                completion.set_provider(target_kind.id(), cx);
            });
            self.catalog.clear();
        }
        self.settings.account = target_account;
        self.model = target_model;
        self.resolved_model = None;
        self.settings.effort = preferred_effort(&self.summary.provider, cx);
        self.settings.fast = false;
        self.settings.thinking = None;
        self.settings.service_tier = None;
        self.settings.model_settings.clear();
        self.settings.usage_limit = None;
        self.bump_usage_resume_generation();
        self.refresh_catalog(cx);
        self.save_settings(cx);

        let prompt = self
            .failover
            .active_prompt
            .clone()
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_else(|| "Continue from where you left off.".into());
        self.failover.launching_retry = true;
        if !self.launch_prompt(prompt, cx) {
            self.failover.launching_retry = false;
            if let Some(primary) = self.failover.primary.take() {
                self.restore_primary_after_fallback(primary, cx);
            }
            self.clear_failover_state(cx);
        }
    }

    /// Restores the conversation's primary provider/model configuration after a
    /// Tier-2 fallback turn completes, preserving the user's primary selection.
    fn restore_primary_after_fallback(&mut self, primary: PrimaryTarget, cx: &mut Context<Self>) {
        let fallback_provider = self.summary.provider.clone();
        if self.summary.provider != primary.provider {
            let _ = locked(&self.store)
                .and_then(|store| store.change_provider(self.summary.id, &primary.provider));
            self.summary.provider = primary.provider.clone();
            self.summary.provider_id = None;
            self.completion.update(cx, |completion, cx| {
                completion.set_provider(&primary.provider, cx);
            });
            self.catalog.clear();
            // Arm a lightweight handoff so the primary model sees what the fallback answered.
            self.settings.handoff =
                Some(self.local_handoff(&fallback_provider, SwitchReason::ManualSwitch, cx));
        }
        self.model = primary.model;
        self.resolved_model = None;
        self.settings.account = primary.account;
        self.settings.effort = primary.effort;
        self.settings.fast = primary.fast;
        self.settings.service_tier = primary.service_tier;
        self.settings.thinking = primary.thinking;
        self.settings.model_settings = primary.model_settings;
        self.refresh_catalog(cx);
        self.save_settings(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(role: &str, text: &str) -> Row {
        Row {
            role: role.into(),
            text: text.into(),
            first: true,
            sent_at: None,
            delivered: false,
        }
    }

    #[test]
    fn classify_failure_distinguishes_quota_provider_and_non_errors() {
        assert_eq!(classify_failure("Ready", None), None);
        assert_eq!(classify_failure("Waiting for approval", None), None);
        assert_eq!(classify_failure("Stopped", None), None);
        assert_eq!(
            classify_failure("Ready", Some(&Limit::default())),
            Some(FailureKind::QuotaExhausted)
        );
        assert_eq!(
            classify_failure("You hit your usage limit. Resets in 2h", None),
            Some(FailureKind::QuotaExhausted)
        );
        assert_eq!(
            classify_failure("HTTP 503 Service Unavailable", None),
            Some(FailureKind::ProviderError)
        );
    }

    #[test]
    fn side_effect_detection_allows_read_only_tools_and_flags_mutations() {
        let read_call =
            serde_json::to_string(&natsu_core::tool::ToolCall::new("1", "Read")).unwrap();
        let bash_call =
            serde_json::to_string(&natsu_core::tool::ToolCall::new("2", "Bash")).unwrap();

        let safe_rows = vec![
            row("user", "Inspect files"),
            row("tool", &read_call),
            row("error", "503"),
        ];
        assert!(!turn_had_side_effects(&safe_rows));

        let mutated_rows = vec![
            row("user", "Run build"),
            row("tool", &read_call),
            row("tool", &bash_call),
            row("error", "503"),
        ];
        assert!(turn_had_side_effects(&mutated_rows));
    }

    #[test]
    fn failover_state_preserves_retry_budget_across_launching_retry() {
        let mut state = FailoverState::default();
        state.begin_user_turn("Fix the bug");
        assert_eq!(state.active_prompt.as_deref(), Some("Fix the bug"));
        assert_eq!(state.attempts, 0);

        state.attempts = 1;
        state.launching_retry = true;
        state.begin_user_turn("Continue from where you left off.");
        // Launching a retry must preserve the original prompt and attempt counter.
        assert_eq!(state.active_prompt.as_deref(), Some("Fix the bug"));
        assert_eq!(state.attempts, 1);
        assert!(!state.launching_retry);

        // Next genuine user turn resets everything.
        state.begin_user_turn("Next question");
        assert_eq!(state.active_prompt.as_deref(), Some("Next question"));
        assert_eq!(state.attempts, 0);
    }
}
