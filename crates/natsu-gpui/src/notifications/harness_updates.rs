//! Shared harness update notice and scheduler. The parent positions this
//! entity in the shared top-right notification stack and Settings reads its
//! live check state via [`Shared`].
use crate::theme::*;
use gpui::{App, Context, Entity, EventEmitter, Global, Render, Role, Window, div, prelude::*, px};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::{
    harness_updates::{self, HarnessCheck, HarnessCheckOutcome, Update},
    provider::Kind,
};
use std::collections::{HashMap, HashSet};

const CHECK_INTERVAL_MS: u64 = 4 * 60 * 60 * 1_000;

#[derive(Clone)]
pub(crate) struct Shared(pub Entity<HarnessUpdates>);
impl Global for Shared {}

pub(crate) fn shared(hidden: Vec<String>, cx: &mut App) -> Entity<HarnessUpdates> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let entity = cx.new(|cx| HarnessUpdates::new(hidden, cx));
    cx.set_global(Shared(entity.clone()));
    entity
}

pub(crate) enum HarnessUpdatesEvent {
    Changed,
    Updated(Kind),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RowState {
    Updating,
    Updated(String),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ManualCheckReport {
    results: Vec<HarnessCheck>,

    completed_at_ms: u64,
}

#[derive(Default)]
struct State {
    updates: Vec<Update>,
    rows: HashMap<Kind, RowState>,
    dismissed: HashMap<Kind, String>,
    last_installed: HashMap<Kind, String>,
    scope: Vec<(Kind, Option<std::path::PathBuf>)>,
    generation: u64,
    checking: bool,
    check_manual: bool,
    last_check_completed_at: Option<u64>,
    manual_report: Option<ManualCheckReport>,
}

impl State {
    fn configure(&mut self, scope: Vec<(Kind, Option<std::path::PathBuf>)>) -> bool {
        if self.scope == scope {
            return false;
        }
        for entry in &self.scope {
            if !scope.contains(entry) {
                let kind = entry.0;
                self.updates.retain(|u| u.harness != kind);
                if !matches!(self.rows.get(&kind), Some(RowState::Updating)) {
                    self.rows.remove(&kind);
                }
                self.dismissed.remove(&kind);
                self.last_installed.remove(&kind);
            }
        }
        self.scope = scope;
        self.generation += 1;
        self.manual_report = None;
        self.last_check_completed_at = None;
        true
    }

    fn discard_stale(&mut self, generation: u64) -> bool {
        if self.generation == generation {
            return false;
        }
        self.checking = false;
        true
    }

    fn is_visible(&self) -> bool {
        !self.updates.is_empty()
    }

    fn busy(&self) -> bool {
        self.rows.values().any(|s| matches!(s, RowState::Updating))
    }

    fn is_due(&self, now_ms: u64) -> bool {
        if self.checking || self.busy() {
            return false;
        }
        match self.last_check_completed_at {
            None => true,
            Some(at) => now_ms.saturating_sub(at) >= CHECK_INTERVAL_MS,
        }
    }

    fn begin_check(&mut self, manual: bool) -> bool {
        if self.checking {
            if manual {
                self.check_manual = true;
            }
            return false;
        }
        if self.busy() {
            return false;
        }
        self.checking = true;
        self.check_manual = manual;
        true
    }

    /// Merges structured check results into the active notice state while
    /// preserving failed harnesses and rows currently `Updating`. Returns any
    /// harnesses whose local version changed externally so their model caches
    /// can be invalidated.
    fn finish_check(
        &mut self,
        results: Vec<HarnessCheck>,
        hidden: &[String],
        now_ms: u64,
    ) -> Vec<Kind> {
        let manual = self.check_manual;
        self.checking = false;
        self.check_manual = false;
        self.last_check_completed_at = Some(now_ms);

        if manual {
            self.manual_report = Some(ManualCheckReport {
                results: results.clone(),
                completed_at_ms: now_ms,
            });
        }

        let hidden_set: HashSet<&str> = hidden.iter().map(String::as_str).collect();
        let mut by_kind: HashMap<Kind, Update> = self
            .updates
            .drain(..)
            .map(|update| (update.harness, update))
            .collect();
        let mut externally_updated = Vec::new();

        // Remove harnesses that became hidden unless actively updating.
        let hidden_kinds: Vec<Kind> = by_kind
            .keys()
            .copied()
            .filter(|kind| {
                hidden_set.contains(kind.id())
                    && !matches!(self.rows.get(kind), Some(RowState::Updating))
            })
            .collect();
        for kind in hidden_kinds {
            by_kind.remove(&kind);
            self.rows.remove(&kind);
        }

        for check in results {
            let kind = check.harness;
            if matches!(self.rows.get(&kind), Some(RowState::Updating)) {
                continue;
            }
            if hidden_set.contains(kind.id()) {
                continue;
            }
            // A successful local probe is useful even if npm is offline.
            let installed = match &check.outcome {
                HarnessCheckOutcome::UpdateAvailable(update) => Some(&update.installed),
                HarnessCheckOutcome::UpToDate { installed, .. } => Some(installed),
                HarnessCheckOutcome::CheckFailed { installed, .. } => installed.as_ref(),
                _ => None,
            };
            if let Some(version) = installed
                && self
                    .last_installed
                    .insert(kind, version.clone())
                    .is_some_and(|prev| prev != *version)
            {
                externally_updated.push(kind);
            }
            match check.outcome {
                HarnessCheckOutcome::UpdateAvailable(update) => {
                    let suppressed = !manual
                        && self.dismissed.get(&kind).is_some_and(|dismissed| {
                            harness_updates::compare_versions(&update.latest, dismissed).is_le()
                        });
                    if suppressed {
                        continue;
                    }
                    self.dismissed.remove(&kind);
                    if !matches!(self.rows.get(&kind), Some(RowState::Updating)) {
                        self.rows.remove(&kind);
                    }
                    by_kind.insert(kind, update);
                }
                HarnessCheckOutcome::UpToDate { .. } => {
                    self.dismissed.remove(&kind);
                    by_kind.remove(&kind);
                    self.rows.remove(&kind);
                }
                HarnessCheckOutcome::NotInstalled => {
                    if self.last_installed.remove(&kind).is_some() {
                        externally_updated.push(kind);
                    }
                    self.dismissed.remove(&kind);
                    by_kind.remove(&kind);
                    self.rows.remove(&kind);
                }
                HarnessCheckOutcome::CheckFailed { .. } | HarnessCheckOutcome::Unsupported => {
                    // Keep any existing notice and row state intact on failure.
                }
            }
        }

        // Keep deterministic ordering matching harness_updates::SUPPORTED.
        for kind in harness_updates::SUPPORTED {
            if let Some(update) = by_kind.remove(&kind) {
                self.updates.push(update);
            }
        }
        self.updates.extend(by_kind.into_values());

        externally_updated
    }

    fn dismiss(&mut self) -> bool {
        if self.busy() {
            return false;
        }
        for update in &self.updates {
            self.dismissed.insert(update.harness, update.latest.clone());
        }
        self.updates.clear();
        self.rows.clear();
        true
    }

    fn record_in_app_update(&mut self, kind: Kind, result: Result<String, String>) -> bool {
        match result {
            Ok(version) => {
                self.last_installed.insert(kind, version.clone());
                self.dismissed.remove(&kind);
                self.rows.insert(kind, RowState::Updated(version));
                true
            }
            Err(error) => {
                self.rows.insert(kind, RowState::Failed(error));
                false
            }
        }
    }
}

pub(crate) struct HarnessUpdates {
    state: State,
    poll: Option<gpui::Task<()>>,
}
impl EventEmitter<HarnessUpdatesEvent> for HarnessUpdates {}

impl HarnessUpdates {
    pub(crate) fn new(hidden: Vec<String>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            state: State::default(),
            poll: None,
        };
        this.configure(hidden, cx);
        this
    }

    pub(crate) fn configure(&mut self, hidden: Vec<String>, cx: &mut Context<Self>) {
        let scope = harness_updates::SUPPORTED
            .into_iter()
            .filter(|k| !hidden.iter().any(|id| id == k.id()))
            .map(|k| (k, natsu_core::cli::configured(k)))
            .collect();
        if self.state.configure(scope) {
            self.poll = None;
            self.check_if_due(cx);
            cx.emit(HarnessUpdatesEvent::Changed);
            cx.notify();
        }
    }

    // Arm one timer from completion. A launch-aligned tick can arrive just
    // before the deadline and otherwise delay the next check by four hours.
    fn schedule(&mut self, cx: &mut Context<Self>) {
        self.poll = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(super::updater::CHECK_INTERVAL)
                .await;
            let _ = this.update(cx, |this, cx| this.check(false, cx));
        }));
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.state.is_visible()
    }

    fn busy(&self) -> bool {
        self.state.busy()
    }

    /// Triggers a background check if at least 4 hours have passed on the wall
    /// clock since the last completed check.
    pub(crate) fn check_if_due(&mut self, cx: &mut Context<Self>) {
        if self.state.is_due(natsu_core::time::now_ms()) {
            self.check(self.state.check_manual, cx);
        }
    }

    /// Explicit refresh triggered from Settings. Ignores dismissed versions and
    /// records a status report for the Settings row.
    pub(crate) fn check_manual(&mut self, cx: &mut Context<Self>) {
        self.check(true, cx);
    }

    fn check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if !self.state.begin_check(manual) {
            if manual {
                cx.emit(HarnessUpdatesEvent::Changed);
                cx.notify();
            }
            return;
        }
        cx.emit(HarnessUpdatesEvent::Changed);
        cx.notify();
        self.poll = None;
        let generation = self.state.generation;
        let hidden: Vec<String> = harness_updates::SUPPORTED
            .into_iter()
            .filter(|k| !self.state.scope.iter().any(|(kind, _)| kind == k))
            .map(|k| k.id().to_owned())
            .collect();
        let worker_hidden = hidden.clone();
        let work = cx
            .background_executor()
            .spawn(async move { harness_updates::check_updates(&worker_hidden) });
        cx.spawn(async move |this, cx| {
            let results = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.state.discard_stale(generation) {
                    this.check(this.state.check_manual, cx);
                    return;
                }
                this.schedule(cx);
                let externally_updated =
                    this.state
                        .finish_check(results, &hidden, natsu_core::time::now_ms());
                for kind in externally_updated {
                    harness_updates::invalidate_external_update(kind);
                    cx.emit(HarnessUpdatesEvent::Updated(kind));
                }
                cx.emit(HarnessUpdatesEvent::Changed);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn dismiss(&mut self, cx: &mut Context<Self>) {
        if !self.state.dismiss() {
            return;
        }
        cx.emit(HarnessUpdatesEvent::Changed);
        cx.notify();
    }

    fn start(&mut self, targets: Vec<Update>, cx: &mut Context<Self>) {
        for update in targets {
            let kind = update.harness;
            if !self.state.updates.contains(&update)
                || matches!(
                    self.state.rows.get(&kind),
                    Some(RowState::Updating | RowState::Updated(_))
                )
            {
                continue;
            }
            // A probe started before installation could finish after it.
            if self.state.checking {
                self.state.generation += 1;
                self.state.last_check_completed_at = None;
            }
            self.state.manual_report = None;
            let generation = self.state.generation;
            self.state.rows.insert(kind, RowState::Updating);
            let work = cx
                .background_executor()
                .spawn(async move { harness_updates::run_update(&update) });
            cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    if generation != this.state.generation
                        && !this.state.updates.iter().any(|u| u.harness == kind)
                    {
                        this.state.rows.remove(&kind);
                    } else if this.state.record_in_app_update(kind, result) {
                        cx.emit(HarnessUpdatesEvent::Updated(kind));
                    }
                    this.check_if_due(cx);
                    cx.emit(HarnessUpdatesEvent::Changed);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.emit(HarnessUpdatesEvent::Changed);
        cx.notify();
    }
}

/// What the harness updater offers right now, for Settings' About button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Check,
    Checking,
    Updating,
}

pub(crate) fn action(entity: &Entity<HarnessUpdates>, cx: &App) -> Action {
    let state = &entity.read(cx).state;
    if state.checking {
        Action::Checking
    } else if state.busy() {
        Action::Updating
    } else {
        Action::Check
    }
}

fn supported_labels(hidden: &[String]) -> Vec<&'static str> {
    harness_updates::SUPPORTED
        .into_iter()
        .filter(|k| !hidden.iter().any(|id| id == k.id()))
        .map(Kind::label)
        .collect()
}

fn all_supported_labels() -> String {
    harness_updates::SUPPORTED
        .into_iter()
        .map(Kind::label)
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_checked_age(at_ms: u64, now_ms: u64) -> String {
    let minutes = now_ms.saturating_sub(at_ms) / 60_000;
    match minutes {
        0 => tr("checked just now").to_owned(),
        1..60 => tr_fmt("checked {minutes}m ago", &[("minutes", &minutes)]),
        _ => tr_fmt("checked {hours}h ago", &[("hours", &(minutes / 60))]),
    }
}

fn compact_reason(reason: &str) -> &str {
    reason
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(str::trim)
        .unwrap_or("unknown error")
}

fn format_status(state: &State, hidden: &[String], now_ms: u64) -> String {
    let visible = supported_labels(hidden);
    let coverage = if visible.is_empty() {
        all_supported_labels()
    } else {
        visible.join(", ")
    };

    if visible.is_empty() {
        return tr_fmt(
            "All supported harnesses are hidden ({harnesses}).",
            &[("harnesses", &coverage)],
        );
    }
    if state.checking {
        return tr_fmt("Checking {harnesses}…", &[("harnesses", &coverage)]);
    }
    let Some(report) = &state.manual_report else {
        return tr_fmt("Checks {harnesses}.", &[("harnesses", &coverage)]);
    };
    let mut available = Vec::new();
    let mut current = Vec::new();
    let mut missing = Vec::new();
    let mut failures = Vec::new();
    for check in &report.results {
        let label = check.harness.label();
        match &check.outcome {
            HarnessCheckOutcome::UpdateAvailable(_) => available.push(label),
            HarnessCheckOutcome::UpToDate { .. } => current.push(label),
            HarnessCheckOutcome::NotInstalled => missing.push(label),
            HarnessCheckOutcome::CheckFailed { reason, .. } => {
                failures.push(format!("{}: {}", label, compact_reason(reason)));
            }
            HarnessCheckOutcome::Unsupported => {}
        }
    }

    let mut parts = Vec::new();
    if available.len() == 1 {
        parts.push(tr_fmt(
            "1 update available ({harnesses})",
            &[("harnesses", &available[0])],
        ));
    } else if !available.is_empty() {
        parts.push(tr_fmt(
            "{count} updates available ({harnesses})",
            &[
                ("count", &available.len()),
                ("harnesses", &available.join(", ")),
            ],
        ));
    }
    if !current.is_empty() {
        parts.push(tr_fmt(
            "{harnesses} up to date",
            &[("harnesses", &current.join(", "))],
        ));
    }
    if !missing.is_empty() {
        parts.push(tr_fmt(
            "Not installed ({harnesses})",
            &[("harnesses", &missing.join(", "))],
        ));
    }
    if !failures.is_empty() {
        parts.push(tr_fmt(
            "Couldn’t check {failures}",
            &[("failures", &failures.join("; "))],
        ));
    }
    parts.push(format_checked_age(report.completed_at_ms, now_ms));
    parts.join(" · ")
}

pub(crate) fn status(entity: &Entity<HarnessUpdates>, hidden: &[String], cx: &App) -> String {
    format_status(&entity.read(cx).state, hidden, natsu_core::time::now_ms())
}

pub(crate) fn default_status(hidden: &[String]) -> String {
    format_status(&State::default(), hidden, natsu_core::time::now_ms())
}

impl Render for HarnessUpdates {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_visible() {
            return div().into_any_element();
        }
        let busy = self.busy();
        let pending = self
            .state
            .updates
            .iter()
            .filter(|u| {
                !matches!(
                    self.state.rows.get(&u.harness),
                    Some(RowState::Updating | RowState::Updated(_))
                )
            })
            .cloned()
            .collect::<Vec<_>>();
        let updated = self
            .state
            .rows
            .values()
            .any(|s| matches!(s, RowState::Updated(_)));
        let mut header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .border_b_1()
            .border_color(content(0.1))
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(if self.state.updates.len() == 1 {
                        tr("Harness update available")
                    } else {
                        tr("Harness updates available")
                    }),
            );
        if pending.len() > 1 {
            header = header.child(
                div()
                    .id("update-all-harnesses")
                    .role(Role::Button)
                    .aria_label(tr("Update all"))
                    .cursor_pointer()
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .text_size(px(11.))
                    .text_color(content(0.7))
                    .hover(|s| s.bg(content(0.1)))
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(move |this, _, _, cx| this.start(pending.clone(), cx)))
                    .child(tr("Update all")),
            );
        }
        header = header.child(
            div()
                .id("dismiss-harness-updates")
                .role(Role::Button)
                .aria_label(tr("Dismiss harness updates"))
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .text_color(content(if busy { 0.16 } else { 0.4 }))
                .when(!busy, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(content(0.1)))
                        .tab_index(0)
                        .focus_visible(crate::theme::focus_ring)
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx)))
                })
                .child(icon("x", 12.)),
        );
        let mut panel = div().relative().child(header);
        for update in &self.state.updates {
            let state = self.state.rows.get(&update.harness);
            let mut line = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(provider_icon(update.harness.id(), 16.))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(update.harness.label()),
                );
            if let Some(RowState::Updated(version)) = state {
                line = line.child(
                    div()
                        .text_size(px(11.))
                        .text_color(gpui::rgb(0x34d399))
                        .child(tr_fmt("✓ Updated to {version}", &[("version", &version)])),
                );
            } else {
                let updating = matches!(state, Some(RowState::Updating));
                let target = update.clone();
                line = line
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_family("monospace")
                            .text_color(content(0.5))
                            .child(format!("{} → {}", update.installed, update.latest)),
                    )
                    .child(
                        div()
                            .id(gpui::SharedString::from(format!(
                                "update-harness-{}",
                                update.harness.id()
                            )))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .bg(content(0.1))
                            .text_size(px(11.))
                            .opacity(if updating { 0.6 } else { 1. })
                            .when(!updating, |el| {
                                el.cursor_pointer()
                                    .hover(|s| s.bg(content(0.15)))
                                    .tab_index(0)
                                    .focus_visible(crate::theme::focus_ring)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.start(vec![target.clone()], cx)
                                    }))
                            })
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .when(updating, |el| {
                                el.child(crate::pulse::looping(
                                    "harness-update-spinner",
                                    std::time::Duration::from_secs(1),
                                    crate::pulse::Rate::Smooth,
                                    move |delta| {
                                        icon("loader", 12.).with_transformation(
                                            gpui::Transformation::rotate(gpui::percentage(delta)),
                                        )
                                    },
                                ))
                            })
                            .child(if updating {
                                tr("Updating")
                            } else if matches!(state, Some(RowState::Failed(_))) {
                                tr("Retry")
                            } else {
                                tr("Update")
                            }),
                    );
            }
            let mut row = div()
                .px(px(12.))
                .py(px(10.))
                .border_b_1()
                .border_color(content(0.1))
                .child(line);
            if let Some(RowState::Failed(error)) = state {
                row = row.child(
                    div()
                        .mt(px(6.))
                        .text_size(px(11.))
                        .text_color(gpui::rgb(0xfca5a5))
                        .child(error.clone()),
                );
            }
            panel = panel.child(row);
        }
        super::surface::glass_frame()
            .id("harness-update-notice")
            .role(Role::Status)
            .aria_label(tr("Harness updates"))
            .child(
                panel.child(
                    div()
                        .px(px(12.))
                        .py(px(8.))
                        .text_size(px(11.))
                        .text_color(content(0.5))
                        .child(if updated {
                            tr("Model picker refreshed with the new version’s models.")
                        } else {
                            tr("New models often need the latest version.")
                        }),
                ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(harness: Kind, installed: &str, latest: &str) -> Update {
        Update {
            harness,
            installed: installed.into(),
            latest: latest.into(),
        }
    }

    fn available(harness: Kind, installed: &str, latest: &str) -> HarnessCheck {
        HarnessCheck {
            harness,
            outcome: HarnessCheckOutcome::UpdateAvailable(update(harness, installed, latest)),
        }
    }

    fn current(harness: Kind, version: &str) -> HarnessCheck {
        HarnessCheck {
            harness,
            outcome: HarnessCheckOutcome::UpToDate {
                installed: version.into(),
                latest: version.into(),
            },
        }
    }

    fn failed(harness: Kind, reason: &str) -> HarnessCheck {
        HarnessCheck {
            harness,
            outcome: HarnessCheckOutcome::CheckFailed {
                installed: None,
                reason: reason.into(),
            },
        }
    }

    #[test]
    fn wall_clock_staleness_triggers_after_four_hours() {
        let mut state = State::default();
        assert!(state.is_due(1_000));
        assert!(state.begin_check(false));
        assert!(!state.is_due(1_000));
        state.finish_check(vec![current(Kind::Claude, "2.1.0")], &[], 10_000);
        assert!(!state.is_due(10_000 + CHECK_INTERVAL_MS - 1));
        assert!(state.is_due(10_000 + CHECK_INTERVAL_MS));
    }

    #[test]
    fn dismissed_version_stays_hidden_in_background_but_shows_newer_or_manual() {
        let mut state = State::default();
        assert!(state.begin_check(false));
        state.finish_check(vec![available(Kind::Claude, "2.1.0", "2.1.1")], &[], 1_000);
        assert_eq!(state.updates.len(), 1);

        assert!(state.dismiss());
        assert!(!state.is_visible());

        // Same version on background check stays dismissed.
        assert!(state.begin_check(false));
        state.finish_check(
            vec![available(Kind::Claude, "2.1.0", "2.1.1")],
            &[],
            1_000 + CHECK_INTERVAL_MS,
        );
        assert!(!state.is_visible());

        // Manual check resurfaces the dismissed version.
        assert!(state.begin_check(true));
        state.finish_check(
            vec![available(Kind::Claude, "2.1.0", "2.1.1")],
            &[],
            2_000 + CHECK_INTERVAL_MS,
        );
        assert_eq!(state.updates, vec![update(Kind::Claude, "2.1.0", "2.1.1")]);

        // Dismiss again, then a higher version appears on background check.
        assert!(state.dismiss());
        assert!(state.begin_check(false));
        state.finish_check(
            vec![available(Kind::Claude, "2.1.0", "2.1.2")],
            &[],
            2_000 + 2 * CHECK_INTERVAL_MS,
        );
        assert_eq!(state.updates, vec![update(Kind::Claude, "2.1.0", "2.1.2")]);
    }

    #[test]
    fn failed_checks_preserve_existing_updates_and_row_states() {
        let mut state = State::default();
        assert!(state.begin_check(false));
        state.finish_check(
            vec![
                available(Kind::Claude, "2.1.0", "2.1.1"),
                available(Kind::Pi, "1.10.0", "1.11.0"),
            ],
            &[],
            1_000,
        );
        state
            .rows
            .insert(Kind::Pi, RowState::Failed("permission denied".into()));

        // Offline manual check: both fail, existing notice and failure row stay intact.
        assert!(state.begin_check(true));
        state.finish_check(
            vec![
                failed(Kind::Claude, "network unreachable"),
                failed(Kind::Pi, "network unreachable"),
            ],
            &[],
            2_000,
        );
        assert_eq!(
            state.updates,
            vec![
                update(Kind::Claude, "2.1.0", "2.1.1"),
                update(Kind::Pi, "1.10.0", "1.11.0"),
            ]
        );
        assert_eq!(
            state.rows.get(&Kind::Pi),
            Some(&RowState::Failed("permission denied".into()))
        );
    }

    #[test]
    fn check_finishing_during_active_update_preserves_updating_row() {
        let mut state = State::default();
        assert!(state.begin_check(false));
        state.finish_check(
            vec![
                available(Kind::Claude, "2.1.0", "2.1.1"),
                available(Kind::Codex, "0.9.0", "0.10.0"),
            ],
            &[],
            1_000,
        );

        // Start a new check, then user clicks Update on Claude while check is in flight.
        assert!(state.begin_check(false));
        state.rows.insert(Kind::Claude, RowState::Updating);

        // In-flight check completes: Claude's Updating row must remain untouched,
        // while Codex still updates normally.
        state.finish_check(
            vec![
                current(Kind::Claude, "2.1.1"),
                available(Kind::Codex, "0.9.0", "0.11.0"),
            ],
            &[],
            2_000,
        );
        assert_eq!(state.rows.get(&Kind::Claude), Some(&RowState::Updating));
        assert_eq!(
            state.updates,
            vec![
                update(Kind::Claude, "2.1.0", "2.1.1"),
                update(Kind::Codex, "0.9.0", "0.11.0"),
            ]
        );
    }

    #[test]
    fn external_upgrade_removes_stale_row_and_reports_cache_invalidation() {
        let mut state = State::default();
        assert!(state.begin_check(false));
        assert!(
            state
                .finish_check(vec![available(Kind::Claude, "2.1.0", "2.1.1")], &[], 1_000)
                .is_empty()
        );
        assert!(state.is_visible());

        // User upgrades Claude in an external terminal; next check sees UpToDate.
        assert!(state.begin_check(false));
        let invalidated = state.finish_check(vec![current(Kind::Claude, "2.1.1")], &[], 2_000);
        assert_eq!(invalidated, vec![Kind::Claude]);
        assert!(!state.is_visible());

        // In-app update records the installed version so the following check does
        // not falsely report a second external invalidation.
        assert!(state.begin_check(false));
        state.finish_check(vec![available(Kind::Pi, "1.10.0", "1.11.0")], &[], 3_000);
        assert!(state.record_in_app_update(Kind::Pi, Ok("1.11.0".into())));
        assert!(state.begin_check(false));
        assert!(
            state
                .finish_check(vec![current(Kind::Pi, "1.11.0")], &[], 4_000)
                .is_empty()
        );
    }

    #[test]
    fn manual_status_formats_all_four_categories_with_coverage_and_time() {
        natsu_core::i18n::set_locale(natsu_core::i18n::Locale::En);
        let mut state = State::default();
        assert_eq!(
            format_status(&state, &[], 10_000),
            "Checks Claude Code, Codex, OpenCode, Pi."
        );

        // 1. Checking state.
        assert!(state.begin_check(true));
        assert_eq!(
            format_status(&state, &[], 10_000),
            "Checking Claude Code, Codex, OpenCode, Pi…"
        );

        // 2. Updates available.
        state.finish_check(
            vec![
                available(Kind::Claude, "2.1.0", "2.1.1"),
                current(Kind::Codex, "0.10.0"),
                HarnessCheck {
                    harness: Kind::OpenCode,
                    outcome: HarnessCheckOutcome::NotInstalled,
                },
                HarnessCheck {
                    harness: Kind::Pi,
                    outcome: HarnessCheckOutcome::NotInstalled,
                },
            ],
            &[],
            10_000,
        );
        assert_eq!(
            format_status(&state, &[], 10_000),
            "1 update available (Claude Code) · Codex up to date · Not installed (OpenCode, Pi) · checked just now"
        );

        // 3. All up to date (with elapsed minutes).
        assert!(state.begin_check(true));
        state.finish_check(
            vec![
                current(Kind::Claude, "2.1.1"),
                current(Kind::Codex, "0.10.0"),
            ],
            &[],
            10_000,
        );
        assert_eq!(
            format_status(&state, &[], 10_000 + 5 * 60_000),
            "Claude Code, Codex up to date · checked 5m ago"
        );

        // 4. Partial failure (lists succeeded & failed items).
        assert!(state.begin_check(true));
        state.finish_check(
            vec![
                available(Kind::Claude, "2.1.0", "2.1.1"),
                failed(Kind::Codex, "timed out"),
            ],
            &[],
            10_000,
        );
        assert_eq!(
            format_status(&state, &[], 10_000),
            "1 update available (Claude Code) · Couldn’t check Codex: timed out · checked just now"
        );

        // 5. All failed.
        assert!(state.begin_check(true));
        state.finish_check(
            vec![
                failed(Kind::Claude, "dns failed"),
                failed(Kind::Codex, "dns failed"),
            ],
            &[],
            10_000,
        );
        assert_eq!(
            format_status(&state, &[], 10_000),
            "Couldn’t check Claude Code: dns failed; Codex: dns failed · checked just now"
        );
    }

    #[test]
    fn changed_scope_rejects_old_checks_even_after_switching_back() {
        let mut state = State::default();
        let auto = vec![(Kind::Pi, None)];
        assert!(state.configure(auto.clone()));
        state.finish_check(vec![available(Kind::Pi, "1.0.0", "2.0.0")], &[], 100);
        assert!(state.begin_check(true));
        let generation = state.generation;
        assert!(!state.configure(auto.clone()));
        assert!(state.configure(vec![(Kind::Pi, Some("custom".into()))]));
        assert!(!state.is_visible());
        assert!(state.configure(vec![]));
        assert!(state.configure(auto));
        assert!(state.discard_stale(generation));
        assert!(state.is_due(101));
        assert!(state.check_manual);
        assert!(state.manual_report.is_none());
    }

    #[test]
    fn downgrades_invalidate_with_or_without_a_registry_response() {
        let mut state = State::default();
        state.finish_check(vec![current(Kind::Pi, "3.0.0")], &[], 1);
        assert_eq!(
            state.finish_check(vec![available(Kind::Pi, "2.0.0", "3.0.0")], &[], 2),
            vec![Kind::Pi]
        );
        let offline = HarnessCheck {
            harness: Kind::Pi,
            outcome: HarnessCheckOutcome::CheckFailed {
                installed: Some("1.5.0".into()),
                reason: "offline".into(),
            },
        };
        assert_eq!(state.finish_check(vec![offline], &[], 3), vec![Kind::Pi]);
        assert!(state.is_visible());
        assert_eq!(
            state.finish_check(vec![current(Kind::Pi, "1.0.0")], &[], 4),
            vec![Kind::Pi]
        );
    }

    #[gpui::test]
    fn timer_starts_at_completion_even_after_a_slow_check(cx: &mut gpui::TestAppContext) {
        use std::time::Duration;
        // Empty scope keeps the simulated check free of CLI and network I/O.
        let view = cx.update(|cx| {
            cx.new(|_| HarnessUpdates {
                state: State::default(),
                poll: None,
            })
        });
        cx.executor().advance_clock(Duration::from_secs(15));
        view.update(cx, |this, cx| this.schedule(cx));
        cx.run_until_parked();
        cx.executor()
            .advance_clock(Duration::from_millis(CHECK_INTERVAL_MS - 1));
        cx.run_until_parked();
        view.update(cx, |this, _| {
            assert!(this.state.last_check_completed_at.is_none())
        });
        cx.executor().advance_clock(Duration::from_millis(1));
        cx.run_until_parked();
        view.update(cx, |this, _| {
            assert!(this.state.last_check_completed_at.is_some())
        });
    }

    #[gpui::test]
    fn windows_share_one_harness_updater_and_prevent_reentrant_checks(
        cx: &mut gpui::TestAppContext,
    ) {
        let first = cx.update(|cx| shared(Vec::new(), cx));
        let second = cx.update(|cx| shared(Vec::new(), cx));
        assert_eq!(first.entity_id(), second.entity_id());

        first.update(cx, |view, cx| {
            view.state.checking = true;
            view.state.check_manual = false;
            view.check_manual(cx);
            assert!(view.state.checking);
            assert!(view.state.check_manual);
        });
        assert_eq!(cx.update(|cx| action(&first, cx)), Action::Checking);

        first.update(cx, |view, _| {
            view.state.checking = false;
            view.state.rows.insert(Kind::Claude, RowState::Updating);
        });
        assert_eq!(cx.update(|cx| action(&first, cx)), Action::Updating);

        first.update(cx, |view, _| {
            view.state.rows.clear();
        });
        assert_eq!(cx.update(|cx| action(&first, cx)), Action::Check);
    }
}
