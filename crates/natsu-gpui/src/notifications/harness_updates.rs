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
    checked: Vec<Kind>,
    completed_at_ms: u64,
}

#[derive(Default)]
struct State {
    updates: Vec<Update>,
    rows: HashMap<Kind, RowState>,
    dismissed: HashMap<Kind, String>,
    last_installed: HashMap<Kind, String>,
    checking: bool,
    check_manual: bool,
    last_check_completed_at: Option<u64>,
    manual_report: Option<ManualCheckReport>,
}

impl State {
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
    /// harnesses whose local version advanced externally so their model caches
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

        let checked: Vec<Kind> = harness_updates::SUPPORTED
            .into_iter()
            .filter(|k| !hidden.iter().any(|id| id == k.id()))
            .collect();
        if manual {
            self.manual_report = Some(ManualCheckReport {
                results: results.clone(),
                checked,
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
            match check.outcome {
                HarnessCheckOutcome::UpdateAvailable(update) => {
                    if let Some(prev) = self.last_installed.get(&kind)
                        && harness_updates::compare_versions(&update.installed, prev).is_gt()
                    {
                        externally_updated.push(kind);
                    }
                    self.last_installed.insert(kind, update.installed.clone());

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
                HarnessCheckOutcome::UpToDate { installed, .. } => {
                    let was_pending = by_kind.contains_key(&kind)
                        && !matches!(self.rows.get(&kind), Some(RowState::Updated(_)));
                    let version_advanced = self.last_installed.get(&kind).is_some_and(|prev| {
                        harness_updates::compare_versions(&installed, prev).is_gt()
                    });
                    if was_pending || version_advanced {
                        externally_updated.push(kind);
                    }
                    self.last_installed.insert(kind, installed);
                    self.dismissed.remove(&kind);
                    by_kind.remove(&kind);
                    self.rows.remove(&kind);
                }
                HarnessCheckOutcome::NotInstalled => {
                    self.last_installed.remove(&kind);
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
    _poll: gpui::Task<()>,
}
impl EventEmitter<HarnessUpdatesEvent> for HarnessUpdates {}

impl HarnessUpdates {
    pub(crate) fn new(hidden: Vec<String>, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(super::updater::CHECK_INTERVAL)
                    .await;
                if this
                    .update(cx, |this, cx| {
                        let hidden = cx
                            .try_global::<crate::settings::Preferences>()
                            .map(|prefs| prefs.hidden_providers.clone())
                            .unwrap_or_default();
                        this.check_if_due(hidden, cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut this = Self {
            state: State::default(),
            _poll: poll,
        };
        this.check(hidden, false, cx);
        this
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.state.is_visible()
    }

    fn busy(&self) -> bool {
        self.state.busy()
    }

    /// Triggers a background check if at least 4 hours have passed on the wall
    /// clock since the last completed check.
    pub(crate) fn check_if_due(&mut self, hidden: Vec<String>, cx: &mut Context<Self>) {
        if self.state.is_due(natsu_core::time::now_ms()) {
            self.check(hidden, false, cx);
        }
    }

    /// Explicit refresh triggered from Settings. Ignores dismissed versions and
    /// records a status report for the Settings row.
    pub(crate) fn check_manual(&mut self, hidden: Vec<String>, cx: &mut Context<Self>) {
        self.check(hidden, true, cx);
    }

    fn check(&mut self, hidden: Vec<String>, manual: bool, cx: &mut Context<Self>) {
        if !self.state.begin_check(manual) {
            if manual {
                cx.emit(HarnessUpdatesEvent::Changed);
                cx.notify();
            }
            return;
        }
        cx.emit(HarnessUpdatesEvent::Changed);
        cx.notify();
        let worker_hidden = hidden.clone();
        let work = cx
            .background_executor()
            .spawn(async move { harness_updates::check_updates(&worker_hidden) });
        cx.spawn(async move |this, cx| {
            let results = work.await;
            let _ = this.update(cx, |this, cx| {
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
            if matches!(
                self.state.rows.get(&kind),
                Some(RowState::Updating | RowState::Updated(_))
            ) {
                continue;
            }
            self.state.rows.insert(kind, RowState::Updating);
            let work = cx
                .background_executor()
                .spawn(async move { harness_updates::run_update(&update) });
            cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    if this.state.record_in_app_update(kind, result) {
                        cx.emit(HarnessUpdatesEvent::Updated(kind));
                    }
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

    if state.checking {
        return tr_fmt("Checking {harnesses}…", &[("harnesses", &coverage)]);
    }

    let Some(report) = &state.manual_report else {
        if visible.is_empty() {
            return tr_fmt(
                "All supported harnesses are hidden ({harnesses}).",
                &[("harnesses", &coverage)],
            );
        }
        return tr_fmt("Checks {harnesses}.", &[("harnesses", &coverage)]);
    };

    let report_coverage = if report.checked.is_empty() {
        all_supported_labels()
    } else {
        report
            .checked
            .iter()
            .map(|k| k.label())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let time = format_checked_age(report.completed_at_ms, now_ms);

    if report.checked.is_empty() {
        return tr_fmt(
            "All supported harnesses are hidden ({harnesses}).",
            &[("harnesses", &report_coverage)],
        );
    }

    let mut available = Vec::new();
    let mut up_to_date = Vec::new();
    let mut failures = Vec::new();
    for check in &report.results {
        match &check.outcome {
            HarnessCheckOutcome::UpdateAvailable(_) => available.push(check.harness.label()),
            HarnessCheckOutcome::UpToDate { .. } => up_to_date.push(check.harness.label()),
            HarnessCheckOutcome::CheckFailed { reason } => {
                failures.push(format!(
                    "{}: {}",
                    check.harness.label(),
                    compact_reason(reason)
                ));
            }
            HarnessCheckOutcome::NotInstalled | HarnessCheckOutcome::Unsupported => {}
        }
    }

    if failures.is_empty() {
        if !available.is_empty() {
            let names = available.join(", ");
            if available.len() == 1 {
                return tr_fmt(
                    "1 update available ({harnesses}) · {time}",
                    &[("harnesses", &names), ("time", &time)],
                );
            }
            let count = available.len();
            return tr_fmt(
                "{count} updates available ({harnesses}) · {time}",
                &[("count", &count), ("harnesses", &names), ("time", &time)],
            );
        }
        if up_to_date.is_empty() {
            return tr_fmt(
                "No supported harnesses installed ({harnesses}) · {time}",
                &[("harnesses", &report_coverage), ("time", &time)],
            );
        }
        return tr_fmt(
            "All checked harnesses are up to date ({harnesses}) · {time}",
            &[("harnesses", &report_coverage), ("time", &time)],
        );
    }

    let failure_text = failures.join("; ");
    if available.is_empty() && up_to_date.is_empty() {
        return tr_fmt(
            "Couldn’t check {failures} · {time}",
            &[("failures", &failure_text), ("time", &time)],
        );
    }

    let ok_summary = match (available.len(), up_to_date.is_empty()) {
        (0, false) => {
            let names = up_to_date.join(", ");
            tr_fmt("{harnesses} up to date", &[("harnesses", &names)])
        }
        (1, true) => {
            let names = available.join(", ");
            tr_fmt("1 update available ({harnesses})", &[("harnesses", &names)])
        }
        (count, true) => {
            let names = available.join(", ");
            tr_fmt(
                "{count} updates available ({harnesses})",
                &[("count", &count), ("harnesses", &names)],
            )
        }
        (1, false) => {
            let names = up_to_date.join(", ");
            tr_fmt(
                "1 update available, {harnesses} up to date",
                &[("harnesses", &names)],
            )
        }
        (count, false) => {
            let names = up_to_date.join(", ");
            tr_fmt(
                "{count} updates available, {harnesses} up to date",
                &[("count", &count), ("harnesses", &names)],
            )
        }
    };

    tr_fmt(
        "{summary}; couldn’t check {failures} · {time}",
        &[
            ("summary", &ok_summary),
            ("failures", &failure_text),
            ("time", &time),
        ],
    )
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
                                el.cursor_pointer().hover(|s| s.bg(content(0.15))).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.start(vec![target.clone()], cx)
                                    }),
                                )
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
            "1 update available (Claude Code) · checked just now"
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
            "All checked harnesses are up to date (Claude Code, Codex, OpenCode, Pi) · checked 5m ago"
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
            "1 update available (Claude Code); couldn’t check Codex: timed out · checked just now"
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
            view.check_manual(Vec::new(), cx);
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
