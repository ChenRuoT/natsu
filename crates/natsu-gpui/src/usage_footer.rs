use crate::{
    popover::{Anchor, AnchorSlot, Side, popover},
    theme::*,
};
use gpui::{
    AnyElement, App, Context, FocusHandle, FontWeight, KeyBinding, Role, Window, actions, div,
    prelude::*, px,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::keep_awake::KeepAwakeMode;
#[cfg(test)]
use natsu_core::usage::{FetchError, Snapshot};
use natsu_core::{provider::Kind, usage};
use std::time::{Duration, Instant};

mod resets;

actions!(usage_footer, [DismissUsage, ToggleUsage, RefreshUsage]);
pub(crate) fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", DismissUsage, Some("UsageDetails")),
        KeyBinding::new("enter", ToggleUsage, Some("UsageChip")),
        KeyBinding::new("space", ToggleUsage, Some("UsageChip")),
        KeyBinding::new("enter", RefreshUsage, Some("UsageRefresh")),
        KeyBinding::new("space", RefreshUsage, Some("UsageRefresh")),
    ]);
}

use crate::accounts::{Cached as CachedUsage, Key};

/// natsu-core reports fetch failures in English; translate the ones the
/// Antigravity quota check sends.
fn error_text(message: &str) -> String {
    use natsu_core::usage::antigravity as agy;
    match message {
        agy::CLI_UNAVAILABLE => tr("Install or update the Antigravity CLI, then refresh."),
        agy::SIGN_IN_REQUIRED => tr("Run agy acp --login in your terminal, then refresh."),
        agy::TIMED_OUT => {
            tr("Quota check timed out. Check your sign-in with agy acp --login and try again.")
        }
        agy::UNAVAILABLE => tr("The CLI did not report quota for this account."),
        agy::ERROR => tr("Could not check Antigravity quota. Try refreshing."),
        _ => return message.to_owned(),
    }
    .to_owned()
}

fn index(kind: Kind) -> usize {
    match kind {
        Kind::Codex => 0,
        Kind::Claude => 1,
        _ => {
            2 + Kind::ALL
                .iter()
                .filter(|k| !matches!(k, Kind::Codex | Kind::Claude))
                .position(|k| *k == kind)
                .unwrap()
        }
    }
}

pub(crate) enum UsageFooterEvent {
    CycleKeepAwake,
}

/// Its own cached surface: clock ticks and probe completions don't rebuild chat.
pub(crate) struct UsageFooter {
    kind: Kind,
    key: Key,
    project: String,
    session: Option<i64>,
    show_accounts: bool,
    confirm_reset: Option<String>,
    confirm_query: bool,
    _accounts_observation: Option<gpui::Subscription>,
    _account_events: Option<gpui::Subscription>,
    cache: [CachedUsage; Kind::ALL.len()],
    anchor: AnchorSlot,
    trigger: FocusHandle,
    refresh_focus: FocusHandle,
    details: FocusHandle,
    previous_focus: Option<FocusHandle>,
    open: bool,
    /// UsageFooter's `footer` variant: the classic layout's bordered strip.
    classic: bool,
    visible: bool,
    show_remaining: bool,
    keep_awake_mode: KeepAwakeMode,
    keep_awake_active: bool,
    keep_awake_failed: bool,
    _clock: gpui::Task<()>,
}
impl gpui::EventEmitter<UsageFooterEvent> for UsageFooter {}
impl UsageFooter {
    pub(crate) fn context(
        &mut self,
        kind: Kind,
        profile: natsu_core::accounts::Profile,
        model: Option<&str>,
        project: String,
        session: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        let key = Key::new(kind, profile, model);
        self.project = project;
        self.session = session;
        if self.key != key {
            self.kind = kind;
            self.key = key;
            self.open = false;
            self.show_accounts = false;
            self.confirm_reset = None;
            self.confirm_query = false;
            self.cache[index(kind)] = Default::default();
            if self.visible {
                self.refresh(false, cx);
            }
            cx.notify();
        }
    }
    pub(crate) fn new(kind: Kind, cx: &mut Context<Self>) -> Self {
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(30))
                    .await;
                if this
                    .update(cx, |this, cx| {
                        if this.visible {
                            this.refresh(false, cx);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let observation = crate::accounts::get(cx).map(|center| {
            cx.observe(&center, |this, center, cx| {
                if let Some(state) = center.read(cx).usage.get(&this.key).cloned() {
                    this.cache[index(this.kind)] = state;
                }
                cx.notify();
            })
        });
        let mut this = Self {
            _account_events: crate::accounts::get(cx).map(|center| {
                cx.subscribe(
                    &center,
                    |_this, center, event: &crate::accounts::AccountEvent, cx| {
                        let modal_auth =
                            matches!(event, crate::accounts::AccountEvent::AuthStarted)
                                && center.read(cx).has_modal_auth();
                        if modal_auth
                            || matches!(
                                event,
                                crate::accounts::AccountEvent::Select { .. }
                                    | crate::accounts::AccountEvent::PickerDismiss
                                    | crate::accounts::AccountEvent::Manage
                            )
                        {
                            cx.spawn(async move |this, cx| {
                                let _ =
                                    this.update_in(cx, |this, window, cx| this.dismiss(window, cx));
                            })
                            .detach();
                        }
                    },
                )
            }),
            kind,
            key: Key::new(kind, Default::default(), None),
            project: String::new(),
            session: None,
            show_accounts: false,
            confirm_reset: None,
            confirm_query: false,
            _accounts_observation: observation,
            cache: Default::default(),
            anchor: AnchorSlot::default(),
            trigger: cx.focus_handle(),
            refresh_focus: cx.focus_handle(),
            details: cx.focus_handle(),
            previous_focus: None,
            open: false,
            classic: false,
            visible: true,
            show_remaining: false,
            keep_awake_mode: KeepAwakeMode::Agent,
            keep_awake_active: false,
            keep_awake_failed: false,
            _clock: clock,
        };
        this.refresh(false, cx);
        this
    }
    pub(crate) fn set_keep_awake(
        &mut self,
        mode: KeepAwakeMode,
        active: bool,
        failed: bool,
        cx: &mut Context<Self>,
    ) {
        if self.keep_awake_mode != mode
            || self.keep_awake_active != active
            || self.keep_awake_failed != failed
        {
            self.keep_awake_mode = mode;
            self.keep_awake_active = active;
            self.keep_awake_failed = failed;
            cx.notify();
        }
    }
    pub(crate) fn set_remaining(&mut self, remaining: bool, cx: &mut Context<Self>) {
        if self.show_remaining != remaining {
            self.show_remaining = remaining;
            cx.notify();
        }
    }
    /// How the default Claude account signs in, when not through claude.ai.
    fn claude_auth(&self) -> Option<usage::ClaudeAuth> {
        self.cache[index(self.kind)]
            .snapshot
            .as_ref()
            .and_then(|s| s.claude_auth)
    }
    fn display_percent(&self, used: f64) -> f64 {
        if self.show_remaining {
            100. - used
        } else {
            used
        }
    }
    fn percent_label(&self, used: f64) -> String {
        let percent = format!("{:.0}", self.display_percent(used));
        if self.show_remaining {
            tr_fmt("{percent}% left", &[("percent", &percent)])
        } else {
            tr_fmt("{percent}% used", &[("percent", &percent)])
        }
    }
    pub(crate) fn set_classic(&mut self, classic: bool, cx: &mut Context<Self>) {
        if self.classic != classic {
            self.classic = classic;
            cx.notify();
        }
    }
    pub(crate) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible != visible {
            self.visible = visible;
            if visible {
                self.refresh(false, cx);
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn is_visible(&self) -> bool {
        self.visible
    }
    #[cfg(test)]
    pub(crate) fn provider(&mut self, kind: Kind, cx: &mut Context<Self>) {
        if self.kind != kind {
            self.kind = kind;
            self.key = Key::new(kind, Default::default(), None);
            self.open = false;
            self.refresh(false, cx);
            cx.notify();
        }
    }
    fn refresh(&mut self, force: bool, cx: &mut Context<Self>) {
        if let Some(center) = crate::accounts::get(cx) {
            let key = self.key.clone();
            center.update(cx, |center, cx| center.refresh(key.clone(), force, cx));
            if let Some(state) = center.read(cx).usage.get(&key).cloned() {
                self.cache[index(self.kind)] = state;
            }
            cx.notify();
            return;
        }
        if cfg!(test) {
            return;
        }
        let slot = index(self.kind);
        let state = &mut self.cache[slot];
        if !state.begin_refresh(force, Instant::now()) {
            return;
        }
        let kind = self.kind;
        let work = cx
            .background_executor()
            .spawn(async move { usage::fetch(kind) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                // Store by the requested provider, even if the user changed tabs.
                this.cache[slot].complete(result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    /// The Refresh button. A Claude token login reports its quota only in a
    /// reply, so the details open to ask before sending a message for it.
    fn refresh_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh(true, cx);
        let asks = self.key.profile.id == natsu_core::accounts::DEFAULT
            && crate::accounts::get(cx)
                .is_some_and(|center| center.read(cx).asks_for_quota(self.kind));
        if asks {
            if !self.open {
                self.toggle(window, cx);
            }
            self.show_accounts = false;
            self.confirm_query = true;
            cx.notify();
        }
    }
    fn query_notice(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        use crate::accounts::claude_quota::{Answer, notice_view};
        if self.kind != Kind::Claude || self.key.profile.id != natsu_core::accounts::DEFAULT {
            return None;
        }
        let notice = crate::accounts::get(cx)?
            .read(cx)
            .quota_notice(self.confirm_query)?;
        let this = cx.weak_entity();
        Some(
            notice_view("usage-claude-quota", notice, move |answer, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.confirm_query = answer == Answer::Retry;
                    if let Some(center) = crate::accounts::get(cx) {
                        center.update(cx, |center, cx| match answer {
                            Answer::Send => center.query_claude_quota(cx),
                            Answer::Close => center.close_quota_notice(cx),
                            Answer::Retry => {}
                        });
                    }
                    cx.notify();
                });
            })
            .mb_2()
            .into_any_element(),
        )
    }
    #[cfg(test)]
    pub(crate) fn kind(&self) -> Kind {
        self.kind
    }
    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.dismiss(window, cx);
        } else {
            self.previous_focus = window.focused(cx).filter(|f| *f != self.trigger);
            self.open = true;
            self.show_accounts = false;
            if let Some(center) = crate::accounts::get(cx) {
                let kind = self.kind;
                let key = self.key.clone();
                center.update(cx, |center, cx| {
                    if center
                        .reset_actions
                        .get(&key)
                        .is_some_and(|a| !a.applying() && a.row.is_none())
                    {
                        center.reset_actions.remove(&key);
                    }
                    center.hide_emails();
                    center.load_provider(kind, false, cx);
                });
            }
            window.focus(&self.details, cx);
            cx.notify();
        }
    }
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.confirm_reset = None;
        self.confirm_query = false;
        window.focus(self.previous_focus.as_ref().unwrap_or(&self.trigger), cx);
        cx.notify();
    }
    fn login_view(&self, cx: &App) -> bool {
        let state = &self.cache[index(self.kind)];
        // Only a sign-in that no longer works outranks usage that is there.
        let signed_out = state.error.as_ref().is_some_and(|e| e.signed_out());
        natsu_core::accounts::login_arguments(self.kind, natsu_core::accounts::AuthAction::SignIn)
            .is_some()
            && (signed_out
                || state.snapshot.as_ref().is_none_or(|s| s.windows.is_empty())
                    && (state.error.as_ref().is_some_and(|e| e.unavailable)
                        || crate::accounts::get(cx).is_some_and(|center| {
                            center
                                .read(cx)
                                .has_footer_auth(self.kind, &self.key.profile.id)
                        })))
    }
    /// React's AccountSwitchRow, above the sign-in panel.
    fn account_row(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let label = crate::accounts::get(cx)
            .and_then(|center| {
                center
                    .read(cx)
                    .book
                    .list(self.kind)
                    .into_iter()
                    .find(|a| a.id == self.key.profile.id)
            })
            .map(|a| crate::settings::plan_limits::widgets::account_label(&a))
            .unwrap_or_else(|| tr("Removed account").into());
        div()
            .id("usage-switch-account")
            .role(Role::Button)
            .aria_label(tr_fmt("Switch account from {label}", &[("label", &label)]))
            .h_8()
            .px(px(10.))
            .rounded_lg()
            .bg(content(0.045))
            .border_1()
            .border_color(content(0.06))
            .hover(|s| s.bg(content(0.08)))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(11.))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(content(0.4))
                    .child(tr("Switch")),
            )
            .child(icon("chevron-right", 12.).text_color(content(0.35)))
            .tab_index(0)
            .focus_visible(crate::theme::focus_ring)
            .on_click(cx.listener(|this, _, window, cx| this.open_accounts(window, cx)))
            .into_any_element()
    }
    fn details(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.show_accounts
            && let Some(center) = crate::accounts::get(cx)
        {
            let kind = self.kind;
            let selected = self.key.profile.id.clone();
            let project = self.project.clone();
            let session = self.session;
            let weak = cx.weak_entity();
            let picker = center.update(cx, |center, cx| {
                center.picker(
                    kind,
                    &selected,
                    &project,
                    session,
                    move |window, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.show_accounts = false;
                            window.focus(&this.details, cx);
                            cx.notify();
                        });
                    },
                    cx,
                )
            });
            return div()
                .id("footer-account-picker")
                .role(Role::Dialog)
                .aria_label(tr("Choose account"))
                .track_focus(&self.details)
                .key_context("UsageDetails")
                .on_action(
                    cx.listener(|this, _: &DismissUsage, window, cx| this.dismiss(window, cx)),
                )
                .child(picker)
                .into_any_element();
        }

        if self.login_view(cx)
            && let Some(center) = crate::accounts::get(cx)
        {
            let panel = center.update(cx, |center, cx| {
                center.footer_auth_panel(self.kind, &self.key.profile.id, cx)
            });
            return div()
                .id("usage-details-content")
                .role(Role::Dialog)
                .aria_label(format!("{} usage details", self.kind.label()))
                .track_focus(&self.details)
                .key_context("UsageDetails")
                .on_action(
                    cx.listener(|this, _: &DismissUsage, window, cx| this.dismiss(window, cx)),
                )
                .flex()
                .flex_col()
                .when(natsu_core::accounts::supports_accounts(self.kind), |d| {
                    d.child(div().px(px(10.)).pt(px(10.)).child(self.account_row(cx)))
                })
                .child(panel)
                .into_any_element();
        }
        let state = &self.cache[index(self.kind)];
        let now = usage::now_ms();
        let updated = match &state.snapshot {
            Some(snapshot) if snapshot.updated_at > 0 => {
                match (now - snapshot.updated_at).max(0) / 60_000 {
                    0 => tr("Updated just now").to_owned(),
                    minutes @ 1..60 => tr_fmt("Updated {minutes}m ago", &[("minutes", &minutes)]),
                    minutes => tr_fmt("Updated {hours}h ago", &[("hours", &(minutes / 60))]),
                }
            }
            _ => tr("Rate-limit details").into(),
        };
        let windows = state.snapshot.iter().flat_map(|s| &s.windows);
        let has_windows = state
            .snapshot
            .as_ref()
            .is_some_and(|s| !s.windows.is_empty());
        div()
            .id("usage-details-content")
            .role(Role::Dialog)
            .aria_label(format!("{} usage details", self.kind.label()))
            .track_focus(&self.details)
            .key_context("UsageDetails")
            .on_action(cx.listener(|this, _: &DismissUsage, window, cx| {
                this.dismiss(window, cx);
            }))
            .flex()
            .flex_col()
            .text_size(px(11.))
            .text_color(content(1.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .px_1()
                    .pt(px(2.))
                    .pb(px(10.))
                    .child(
                        div()
                            .size_7()
                            .flex_shrink_0()
                            .rounded_lg()
                            .bg(content(0.06))
                            .border_1()
                            .border_color(content(0.07))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(provider_icon(self.kind.id(), 16.)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .line_height(px(16.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(tr_fmt(
                                        "{provider} usage",
                                        &[("provider", &self.kind.label())],
                                    )),
                            )
                            .child(
                                div()
                                    .mt(px(2.))
                                    .text_size(px(10.))
                                    .line_height(px(16.))
                                    .text_color(content(0.4))
                                    .child(updated),
                            )
                            .when(natsu_core::accounts::supports_accounts(self.kind), |d| {
                                d.child(self.account_line(cx))
                            }),
                    )
                    .when(state.fetching, |d| {
                        d.child(
                            div()
                                .mt(px(2.))
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(px(10.))
                                .text_color(content(0.4))
                                .child(icon("refresh", 10.).text_color(content(0.4)))
                                .child(tr("Updating")),
                        )
                    }),
            )
            .when(
                state.error.is_some() && (has_windows || self.has_banked_resets()),
                |d| {
                    let detail = state
                        .error
                        .as_ref()
                        .map(|e| error_text(&e.message))
                        .unwrap_or_default();
                    d.child(
                        div()
                            .mb_2()
                            .rounded_lg()
                            .px(px(10.))
                            .py_2()
                            .bg(gpui::rgba(0xfbbf241a))
                            .text_size(px(10.))
                            .line_height(px(16.))
                            .text_color(warning_ink())
                            .child(tr("Couldn’t refresh. Showing the last available snapshot."))
                            .when(!detail.is_empty(), |d| {
                                d.child(div().mt(px(2.)).text_color(content(0.65)).child(detail))
                            }),
                    )
                },
            )
            .children(self.query_notice(cx))
            .when(!has_windows && !self.has_banked_resets(), |d| {
                let loading = state.fetching || (state.snapshot.is_none() && state.error.is_none());
                d.child(
                    div()
                        .rounded_lg()
                        .bg(content(0.04))
                        .border_1()
                        .border_color(content(0.06))
                        .px_3()
                        .py_4()
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(0.65))
                                .child(if loading {
                                    tr("Loading usage…")
                                } else if self.claude_auth() == Some(usage::ClaudeAuth::OauthToken)
                                {
                                    tr("Signed in with a Claude token. Refresh to read its quota.")
                                } else if state
                                    .error
                                    .as_ref()
                                    .is_some_and(|e| e.unavailable || e.signed_out())
                                {
                                    tr("Not connected")
                                } else {
                                    tr("Usage unavailable")
                                }),
                        )
                        .children(state.error.as_ref().map(|error| {
                            div()
                                .mt_1()
                                .max_w(px(240.))
                                .text_center()
                                .text_size(px(10.))
                                .line_height(px(16.))
                                .text_color(content(0.4))
                                .child(error_text(&error.message))
                        })),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .children(windows.map(|w| {
                        let updated_at = state.snapshot.as_ref().map_or(0, |s| s.updated_at);
                        self.window_card(w, updated_at, now)
                    })),
            )
            .children(
                state
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.extra_usage_balance)
                    .map(|balance| {
                        div()
                            .mt(px(6.))
                            .rounded_lg()
                            .bg(content(0.045))
                            .border_1()
                            .border_color(content(0.06))
                            .px_3()
                            .py(px(10.))
                            .flex()
                            .justify_between()
                            .items_baseline()
                            .gap_3()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(content(0.65))
                                    .child(tr("Extra usage balance")),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(format!("${balance:.2}")),
                            )
                    }),
            )
            .children(self.suggestion(cx))
            .children(self.banked_resets(cx))
            .when(crate::accounts::get(cx).is_some(), |d| {
                d.child(
                    div()
                        .id("usage-open-all-limits")
                        .role(Role::Button)
                        .aria_label(tr("View all plan limits"))
                        .mt_2()
                        .pt_2()
                        .border_t_1()
                        .border_color(content(0.06))
                        .flex()
                        .items_center()
                        .justify_between()
                        .rounded_md()
                        .px_1()
                        .py_1()
                        .cursor_pointer()
                        .text_size(px(11.))
                        .text_color(content(0.55))
                        .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(icon("gauge", 12.))
                                .child(tr("View all plan limits")),
                        )
                        .child(icon("chevron-right", 12.).text_color(content(0.4)))
                        .tab_index(0)
                        .focus_visible(crate::theme::focus_ring)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss(window, cx);
                            if let Some(center) = crate::accounts::get(cx) {
                                center.update(cx, |_, cx| {
                                    cx.emit(crate::accounts::AccountEvent::ViewLimits);
                                });
                            }
                        })),
                )
            })
            .into_any()
    }
    /// The active account under the title: "Default account Pro · email ›".
    fn account_line(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let kind = self.kind;
        let id = self.key.profile.id.clone();
        let center = crate::accounts::get(cx);
        let label = center
            .as_ref()
            .and_then(|center| {
                center
                    .read(cx)
                    .book
                    .list(kind)
                    .into_iter()
                    .find(|a| a.id == id)
            })
            .map(|a| crate::settings::plan_limits::widgets::account_label(&a))
            .unwrap_or_else(|| tr("Removed account").into());
        let subtitle = center
            .and_then(|center| center.update(cx, |center, cx| center.subtitle(kind, &id, cx)))
            .or_else(|| {
                self.claude_auth()
                    .map(|auth| div().truncate().child(tr(auth.label())))
            });
        div()
            .id("usage-switch-account")
            .role(Role::Button)
            .aria_label(tr_fmt(
                "Switch {provider} account",
                &[("provider", &kind.label())],
            ))
            .mt_1()
            .ml(px(-4.))
            .max_w_full()
            .px_1()
            .py(px(2.))
            .rounded_sm()
            .flex()
            .items_center()
            .gap_1()
            .text_size(px(10.))
            .text_color(content(0.55))
            .cursor_pointer()
            .hover(|s| s.bg(content(0.1)))
            .child(
                div()
                    .max_w(gpui::relative(0.6))
                    .flex_shrink_0()
                    .truncate()
                    .child(label),
            )
            .children(subtitle.map(|d| d.text_color(content(0.35))))
            .child(icon("chevron-right", 10.).text_color(content(0.55)))
            .tab_index(0)
            .focus_visible(crate::theme::focus_ring)
            .on_click(cx.listener(|this, _, window, cx| this.open_accounts(window, cx)))
            .into_any_element()
    }
    fn open_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_reset = None;
        self.show_accounts = true;
        if let Some(center) = crate::accounts::get(cx) {
            center.update(cx, |center, cx| {
                center.open_picker(
                    self.kind,
                    &self.key.profile.id,
                    &self.project,
                    self.session,
                    window,
                    cx,
                )
            });
        }
        cx.notify();
    }
    fn window_card(&self, w: &usage::Window, updated_at: i64, now: i64) -> gpui::Div {
        use crate::settings::plan_limits::widgets::{format_eta_summary, pace_bar, status_chip};
        let forecast = usage::forecast::forecast(w, updated_at, now);
        let used = forecast.used_percent;
        let shown = self.display_percent(used);
        let label = match w.minutes {
            1_440 => tr("Daily limit"),
            10_080 => tr("Weekly limit"),
            43_200 => tr("Monthly limit"),
            _ => tr("5-hour limit"),
        };
        let forecast_note = if forecast.hits_limit_before_reset
            && let Some(eta) = forecast.eta_ms
        {
            Some(tr_fmt(
                "Hits 100% in {eta}",
                &[("eta", &format_eta_summary(eta, now))],
            ))
        } else if forecast.baseline_ready
            && let Some(projected) = forecast.projected_end_percent
        {
            Some(tr_fmt(
                "Projected {percent}%",
                &[("percent", &format!("{projected:.0}"))],
            ))
        } else {
            None
        };
        div()
            .rounded_lg()
            .bg(content(0.045))
            .border_1()
            .border_color(content(0.06))
            .px_3()
            .py(px(10.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(content(0.65))
                            .child(label),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(status_chip(&forecast))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_features(crate::right_panel::tabular())
                                    .font_weight(FontWeight::MEDIUM)
                                    .child({
                                        let percent = format!("{shown:.0}");
                                        if self.show_remaining {
                                            tr_fmt("{percent}% remaining", &[("percent", &percent)])
                                        } else {
                                            tr_fmt("{percent}% used", &[("percent", &percent)])
                                        }
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .mt_2()
                    .child(pace_bar(&forecast, self.show_remaining, 6.)),
            )
            .child(
                div()
                    .mt(px(6.))
                    .flex()
                    .justify_between()
                    .gap_3()
                    .font_features(crate::right_panel::tabular())
                    .text_size(px(10.))
                    .line_height(px(16.))
                    .text_color(content(0.4))
                    .child(forecast_note.unwrap_or_else(|| {
                        let percent = format!("{:.0}", 100. - shown);
                        if self.show_remaining {
                            tr_fmt("{percent}% used", &[("percent", &percent)])
                        } else {
                            tr_fmt("{percent}% remaining", &[("percent", &percent)])
                        }
                    }))
                    .child(
                        div()
                            .truncate()
                            .child(crate::settings::plan_limits::widgets::reset_text(w, now)),
                    ),
            )
    }
    fn suggestion(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let center = crate::accounts::get(cx)?;
        let account = center
            .read(cx)
            .suggestion(self.kind, &self.key.profile.id)?;
        let kind = self.kind;
        let project = self.project.clone();
        let session = self.session;
        let (status, exhausted) = {
            let center = center.read(cx);
            (
                center.status(kind, &account.id),
                center.status(kind, &self.key.profile.id).tone == crate::accounts::Tone::Exhausted,
            )
        };
        Some(
            div()
                .mt_2()
                .rounded_lg()
                .bg(content(0.045))
                .border_1()
                .border_color(content(0.06))
                .px_3()
                .py(px(10.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(10.))
                                .line_height(px(16.))
                                .text_color(content(0.45))
                                .child(if exhausted {
                                    tr("Out of usage · switch to")
                                } else {
                                    tr("Running low · switch to")
                                }),
                        )
                        .child(
                            div()
                                .mt(px(2.))
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(account.label.clone()),
                                )
                                .child(
                                    crate::accounts::ui::status_label(&status).text_size(px(10.)),
                                ),
                        ),
                )
                .child(
                    crate::settings::widgets::primary_button(
                        "switch-suggested-account",
                        tr("Switch account"),
                        false,
                    )
                    .h_7()
                    .flex_shrink_0()
                    .px(px(10.))
                    .rounded_md()
                    .text_size(px(11.))
                    .child(tr("Switch"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        center.update(cx, |center, cx| {
                            center.choose(kind, account.id.clone(), project.clone(), session, cx)
                        });
                    })),
                )
                .into_any_element(),
        )
    }
}
use crate::accounts::ui::bar_color as usage_color;
impl Render for UsageFooter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.cache[index(self.kind)];
        let now = usage::now_ms();
        let signed_out = state.error.as_ref().is_some_and(|e| e.signed_out());
        // A snapshot without windows has nothing to show in the chip.
        let label = if !signed_out
            && let Some(snapshot) = state
                .snapshot
                .as_ref()
                .filter(|snapshot| !snapshot.windows.is_empty())
        {
            snapshot
                .windows
                .iter()
                .map(|w| {
                    format!(
                        "{:.0}% {}",
                        self.display_percent(w.used_percent),
                        w.countdown(now)
                    )
                })
                .collect::<Vec<_>>()
                .join(" · ")
        } else if !signed_out && let Some(auth) = self.claude_auth() {
            tr(auth.label()).into()
        } else if state.fetching || state.error.is_none() {
            "···".into()
        } else if signed_out || state.error.as_ref().is_some_and(|e| e.unavailable) {
            tr("not connected").into()
        } else {
            tr("usage unavailable").into()
        };
        let description = (!signed_out)
            .then_some(state.snapshot.as_ref())
            .flatten()
            .filter(|s| !s.windows.is_empty() || s.claude_auth.is_none())
            .map(|s| {
                s.windows
                    .iter()
                    .map(|w| {
                        format!(
                            "{} · {}",
                            self.percent_label(w.used_percent),
                            crate::settings::plan_limits::widgets::reset_text(w, now)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" · ")
            })
            .or_else(|| {
                (!signed_out)
                    .then(|| self.claude_auth())
                    .flatten()
                    .map(|auth| tr(auth.label()).into())
            })
            .or_else(|| state.error.as_ref().map(|e| error_text(&e.message)))
            .unwrap_or_else(|| tr("Loading usage").into());
        let fetching = state.fetching;
        let tightest = (!signed_out)
            .then_some(state.snapshot.as_ref())
            .flatten()
            .and_then(|s| s.windows.iter().map(|w| w.used_percent).reduce(f64::max));
        let weak = cx.weak_entity();
        let classic = self.classic;
        div()
            .id("usage-footer")
            .debug_selector(|| "usage-footer".into())
            .role(Role::Group)
            .aria_label(tr("Provider usage"))
            .h(px(if classic { 28. } else { 30. }))
            .w_full()
            .flex_shrink_0()
            .when(!classic, |d| d.pb(px(2.)))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(11.))
            .text_color(content(0.55))
            .child(
                div()
                    .id("usage-provider-chip")
                    .role(Role::Button)
                    .aria_label(tr_fmt(
                        "{provider} usage details",
                        &[("provider", &self.kind.label())],
                    ))
                    .aria_description(description)
                    .track_focus(&self.trigger)
                    .key_context("UsageChip")
                    .tab_index(0)
                    .relative()
                    .h(px(20.))
                    .map(|d| {
                        if classic {
                            d.mx(px(-4.)).px(px(4.)).rounded_md()
                        } else {
                            d.px(px(8.)).rounded_full()
                        }
                    })
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(content(0.1)).text_color(content(1.)))
                    .child(self.anchor.probe())
                    .child(provider_icon(self.kind.id(), 12.))
                    .when_some(tightest, |d, percent| {
                        d.child(
                            div()
                                .w(px(32.))
                                .h(px(4.))
                                .rounded_full()
                                .bg(content(0.1))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(percent as f32 / 100.))
                                        .rounded_full()
                                        .bg(usage_color(percent)),
                                ),
                        )
                    })
                    .child(label)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)))
                    .on_action(
                        cx.listener(|this, _: &ToggleUsage, window, cx| this.toggle(window, cx)),
                    ),
            )
            .child(
                div()
                    .id("refresh-usage")
                    .role(Role::Button)
                    .aria_label(tr("Refresh usage"))
                    .track_focus(&self.refresh_focus)
                    .tab_index(0)
                    .key_context("UsageRefresh")
                    .map(|d| {
                        if classic {
                            d.size(px(18.)).rounded_md()
                        } else {
                            d.size(px(20.)).ml(px(-4.)).rounded_full()
                        }
                    })
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .opacity(if fetching { 0.5 } else { 1. })
                    .when(!fetching, |d| d.hover(|s| s.bg(content(0.1))))
                    .child(icon("refresh", 12.))
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(|this, _, window, cx| this.refresh_now(window, cx)))
                    .on_action(cx.listener(|this, _: &RefreshUsage, window, cx| {
                        this.refresh_now(window, cx)
                    })),
            )
            .child(self.keep_awake_chip(cx))
            .when(self.open, |d| {
                d.child(
                    popover("usage-details", Anchor::Slot(self.anchor.clone()))
                        .side(Side::Top)
                        .gap(7.)
                        .width(if self.show_accounts { 340. } else { 300. })
                        .max_height(460.)
                        .padding(if !self.show_accounts && self.login_view(cx) {
                            0.
                        } else {
                            10.
                        })
                        .on_dismiss(move |window, cx| {
                            let _ = weak.update(cx, |this, cx| this.dismiss(window, cx));
                        })
                        .child(self.details(cx)),
                )
            })
    }
}

impl UsageFooter {
    fn keep_awake_chip(&self, cx: &mut Context<Self>) -> AnyElement {
        let mode_label = match self.keep_awake_mode {
            KeepAwakeMode::Agent => tr("Agent"),
            KeepAwakeMode::On => tr("On"),
            KeepAwakeMode::Off => tr("Off"),
        };
        let status_label = if self.keep_awake_failed {
            tr("Unavailable")
        } else if self.keep_awake_active {
            tr("Active")
        } else {
            tr("Idle")
        };
        let aria = tr_fmt(
            "Keep awake: {mode} ({status})",
            &[("mode", &mode_label), ("status", &status_label)],
        );
        let active = self.keep_awake_active && !self.keep_awake_failed;
        let classic = self.classic;
        div()
            .id("keep-awake-chip")
            .role(Role::Button)
            .aria_label(aria)
            .aria_toggled(if active {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .ml_auto()
            .mr(px(4.))
            .h(px(20.))
            .map(|d| {
                if classic {
                    d.px(px(6.)).rounded_md()
                } else {
                    d.px(px(8.)).rounded_full()
                }
            })
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .cursor_pointer()
            .text_color(if active {
                accent_color()
            } else {
                content(0.45)
            })
            .hover(|s| s.bg(content(0.1)).text_color(content(1.)))
            .child(icon("zap", 11.))
            .child(if active { tr("Awake") } else { mode_label })
            .tab_index(0)
            .focus_visible(crate::theme::focus_ring)
            .on_click(cx.listener(|_, _, _, cx| {
                cx.emit(UsageFooterEvent::CycleKeepAwake);
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn antigravity_quota_failures_are_translated() {
        use natsu_core::usage::antigravity as agy;
        for message in [
            agy::CLI_UNAVAILABLE,
            agy::SIGN_IN_REQUIRED,
            agy::TIMED_OUT,
            agy::UNAVAILABLE,
            agy::ERROR,
        ] {
            assert!(natsu_core::i18n::has_chinese(message), "{message}");
            assert_eq!(super::error_text(message), tr(message_key(message)));
        }
        assert_eq!(super::error_text("Offline"), "Offline");
    }
    fn message_key(message: &str) -> &'static str {
        use natsu_core::usage::antigravity as agy;
        [
            agy::CLI_UNAVAILABLE,
            agy::SIGN_IN_REQUIRED,
            agy::TIMED_OUT,
            agy::UNAVAILABLE,
            agy::ERROR,
        ]
        .into_iter()
        .find(|known| *known == message)
        .unwrap()
    }
    use super::*;
    #[gpui::test]
    fn details_open_with_keyboard_escape_restores_focus_and_provider_caches_stay_separate(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(bind);
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| UsageFooter::new(Kind::Codex, cx))
            })
            .unwrap()
        });
        window
            .update(cx, |footer, w, cx| {
                footer.cache[0].complete(Ok(Snapshot {
                    windows: vec![usage::Window {
                        used_percent: 28.,
                        minutes: 300,
                        resets_at: None,
                    }],
                    updated_at: usage::now_ms(),
                    ..Default::default()
                }));
                w.focus(&footer.trigger, cx);
            })
            .unwrap();
        cx.refresh().unwrap();
        cx.simulate_keystrokes(window.into(), "enter");
        cx.run_until_parked();
        window
            .update(cx, |footer, w, cx| {
                assert!(footer.open);
                assert!(footer.details.is_focused(w));
                cx.notify();
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "escape");
        cx.run_until_parked();
        window
            .update(cx, |footer, w, cx| {
                assert!(!footer.open);
                assert!(footer.trigger.is_focused(w));
                footer.provider(Kind::Claude, cx);
                assert!(footer.cache[index(footer.kind)].snapshot.is_none());
                // A late Codex response belongs to Codex, while Claude stays in view.
                footer.cache[0].complete(Ok(Snapshot {
                    windows: vec![usage::Window {
                        used_percent: 42.,
                        minutes: 300,
                        resets_at: None,
                    }],
                    updated_at: usage::now_ms(),
                    ..Default::default()
                }));
                assert!(footer.cache[index(footer.kind)].snapshot.is_none());
                footer.provider(Kind::Codex, cx);
                assert_eq!(
                    footer.cache[0].snapshot.as_ref().unwrap().windows[0].used_percent,
                    42.
                );
            })
            .unwrap();
    }
    #[test]
    fn failed_refresh_keeps_snapshot_but_sign_out_clears_it() {
        let mut state = CachedUsage::default();
        state.complete(Ok(Snapshot::default()));
        assert!(state.begin_refresh(false, Instant::now()));
        state.complete(Err(FetchError {
            message: "Offline".into(),
            unavailable: false,
        }));
        assert!(state.snapshot.is_some());
        assert!(!state.fetching);
        state.complete(Err(FetchError {
            message: "Signed out".into(),
            unavailable: true,
        }));
        assert!(state.snapshot.is_none());
        state.complete(Ok(Snapshot::default()));
        assert!(state.error.is_none());
    }

    #[gpui::test]
    fn login_view_opens_on_codex_auth_expiry_even_with_stale_windows(
        cx: &mut gpui::TestAppContext,
    ) {
        let store = std::sync::Arc::new(std::sync::Mutex::new(
            natsu_core::store::Store::open(std::path::Path::new(":memory:")).unwrap(),
        ));
        cx.update(|cx| crate::accounts::install(store, cx));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| UsageFooter::new(Kind::Codex, cx))
            })
            .unwrap()
        });
        let stale_snapshot = Snapshot {
            windows: vec![usage::Window {
                used_percent: 25.,
                minutes: 10080,
                resets_at: None,
            }],
            updated_at: usage::now_ms(),
            ..Default::default()
        };
        window
            .update(cx, |footer, _, cx| {
                // Ordinary transient network error with stale snapshot stays on snapshot banner.
                footer.cache[0].snapshot = Some(stale_snapshot.clone());
                footer.cache[0].error = Some(FetchError {
                    message: "Offline".into(),
                    unavailable: false,
                });
                assert!(!footer.login_view(cx));

                // Auth-expiry error opens the login recovery view even if stale windows remain.
                footer.cache[0].snapshot = Some(stale_snapshot.clone());
                footer.cache[0].error = Some(FetchError {
                    message: "Your access token could not be refreshed because your refresh token was already used. Please log out and sign in again.".into(),
                    unavailable: false,
                });
                assert!(footer.login_view(cx));

                // Unavailable error with residual snapshot also opens login recovery view.
                footer.cache[0].snapshot = Some(stale_snapshot);
                footer.cache[0].error = Some(FetchError {
                    message: "Sign in with codex login, then refresh usage.".into(),
                    unavailable: true,
                });
                assert!(footer.login_view(cx));
            })
            .unwrap();
    }

    #[gpui::test]
    fn usage_read_after_signing_in_again_replaces_the_sign_in_panel(cx: &mut gpui::TestAppContext) {
        let store = std::sync::Arc::new(std::sync::Mutex::new(
            natsu_core::store::Store::open(std::path::Path::new(":memory:")).unwrap(),
        ));
        cx.update(|cx| crate::accounts::install(store, cx));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| UsageFooter::new(Kind::Codex, cx))
            })
            .unwrap()
        });
        let usage = || Snapshot {
            windows: vec![usage::Window {
                used_percent: 7.,
                minutes: 300,
                resets_at: None,
            }],
            updated_at: usage::now_ms(),
            ..Default::default()
        };
        window
            .update(cx, |footer, _, cx| {
                let center = crate::accounts::get(cx).unwrap();
                footer.cache[0].complete(Err(FetchError {
                    message: "Sign in with codex login, then refresh usage.".into(),
                    unavailable: true,
                }));
                assert!(footer.login_view(cx));
                center.update(cx, |center, _| {
                    center.footer_signed_in_for_test(Kind::Codex)
                });
                // Signed in, and the usage is still being read.
                footer.cache[0] = Default::default();
                assert!(footer.login_view(cx));
                // The bar and the panel switch to the usage together.
                footer.cache[0].complete(Ok(usage()));
                assert!(!footer.login_view(cx));
                // A failed request later keeps the usage and gives its reason.
                footer.cache[0].complete(Err(FetchError {
                    message: "Codex usage request timed out or exited".into(),
                    unavailable: false,
                }));
                assert!(!footer.login_view(cx));
                assert!(footer.cache[0].snapshot.is_some());
            })
            .unwrap();
    }
}
