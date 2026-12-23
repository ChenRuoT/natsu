//! Plan usage for a Claude token login. The usage endpoint has nothing for
//! it, so its windows come only with a reply: from a Claude session, or from
//! one minimal message the user agrees to send when they click Refresh. Both
//! feed the same snapshot and samples as every other provider.
use super::*;
use crate::{
    settings::widgets::{primary_button, secondary_button},
    theme::*,
};
use gpui::{Div, FontWeight, Role, Stateful, div, px};
use natsu_core::usage::{ClaudeAuth, QuotaSampleKey, claude_query};

/// The message that reads the quota. Nothing sends one on a timer.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum QuotaQuery {
    #[default]
    Idle,
    Running,
    /// Why the last one gave no reading. The figures before it stay.
    Failed(String),
}

/// What a surface shows about the query, if anything.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Notice {
    Confirm,
    Running,
    Failed { error: String, has_reading: bool },
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Answer {
    Send,
    /// Ask for confirmation again after a failure.
    Retry,
    Close,
}

/// Show the last saved reading until a newer one arrives. A window that has
/// reset since, or may have, is left out. True when there was one to restore.
pub(super) fn restore(store: &natsu_core::store::Store, now: i64) -> bool {
    let mut recorded_at = 0;
    let windows: Vec<_> = [300, 10_080]
        .into_iter()
        .filter_map(|minutes| {
            let key = QuotaSampleKey::summary(Kind::Claude.id(), accounts::DEFAULT, "", minutes);
            let since = now - minutes as i64 * 60_000;
            let last = store
                .quota_samples_for_window(&key, None, since)
                .ok()?
                .pop()
                .filter(|sample| sample.resets_at.is_some_and(|at| at > now))?;
            recorded_at = recorded_at.max(last.recorded_at);
            Some(usage::Window {
                used_percent: last.used_percent,
                minutes,
                resets_at: last.resets_at,
            })
        })
        .collect();
    let found = !windows.is_empty();
    if found {
        usage::restore_claude_token_windows(windows, recorded_at);
    }
    found
}

fn error_text(message: &str) -> String {
    claude_query::ALL
        .into_iter()
        .find(|known| *known == message)
        .map_or_else(|| message.to_owned(), |known| tr(known).to_owned())
}

impl Accounts {
    pub(super) fn claude_key(&self) -> Key {
        Key::new(Kind::Claude, self.profile(accounts::DEFAULT), None)
    }
    fn token_snapshot(&self) -> Option<&Snapshot> {
        self.usage
            .get(&self.claude_key())?
            .snapshot
            .as_ref()
            .filter(|s| s.claude_auth == Some(ClaudeAuth::OauthToken))
    }
    /// Refreshing this provider needs a message, so ask before sending it.
    pub(crate) fn asks_for_quota(&self, kind: Kind) -> bool {
        kind == Kind::Claude
            && self.claude_query != QuotaQuery::Running
            && self.token_snapshot().is_some()
    }
    /// The first login check is still running, so whether to ask is not known
    /// yet. `quota_notice` shows the question once it is, or never.
    pub(crate) fn may_ask_for_quota(&self, kind: Kind) -> bool {
        self.asks_for_quota(kind)
            || (kind == Kind::Claude
                && self
                    .usage
                    .get(&self.claude_key())
                    .is_some_and(|state| state.fetching && state.snapshot.is_none()))
    }
    pub(crate) fn quota_notice(&self, confirming: bool) -> Option<Notice> {
        let snapshot = self.token_snapshot()?;
        match &self.claude_query {
            QuotaQuery::Running => Some(Notice::Running),
            _ if confirming => Some(Notice::Confirm),
            QuotaQuery::Failed(error) => Some(Notice::Failed {
                error: error_text(error),
                has_reading: !snapshot.windows.is_empty(),
            }),
            QuotaQuery::Idle => None,
        }
    }
    pub(crate) fn close_quota_notice(&mut self, cx: &mut Context<Self>) {
        if matches!(self.claude_query, QuotaQuery::Failed(_)) {
            self.claude_query = QuotaQuery::Idle;
            cx.notify();
        }
    }
    /// Send the message. Only a click that confirmed it may call this.
    pub(crate) fn query_claude_quota(&mut self, cx: &mut Context<Self>) {
        // A test must never spend the quota of whoever runs it.
        let query = if cfg!(test) {
            |_: &Profile| Err(claude_query::NO_FIGURES.to_owned())
        } else {
            usage::query_claude_token_windows
        };
        self.query_claude_quota_with(query, cx);
    }
    pub(crate) fn query_claude_quota_with(
        &mut self,
        query: impl FnOnce(&Profile) -> Result<Vec<usage::Window>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if !self.asks_for_quota(Kind::Claude) {
            return;
        }
        self.claude_query = QuotaQuery::Running;
        let key = self.claude_key();
        let state = self.usage.entry(key.clone()).or_default();
        // A login check still in flight must not overwrite the reading.
        state.generation += 1;
        state.fetching = true;
        let generation = state.generation;
        let profile = key.profile.clone();
        let work = cx
            .background_executor()
            .spawn(async move { query(&profile) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let Some(state) = this.usage.get_mut(&key) else {
                    return;
                };
                // The account signed in again meanwhile.
                if state.generation != generation {
                    return;
                }
                let queued = std::mem::take(&mut state.queued);
                state.fetching = false;
                match result {
                    Ok(windows) => {
                        let now = usage::now_ms();
                        usage::record_claude_token_windows(windows, now);
                        let (windows, updated_at) = usage::claude_token_windows(now);
                        let snapshot = Snapshot {
                            windows,
                            updated_at,
                            claude_auth: Some(ClaudeAuth::OauthToken),
                            ..Default::default()
                        };
                        state.attempted = Some(Instant::now());
                        state.complete(Ok(snapshot.clone()));
                        this.claude_query = QuotaQuery::Idle;
                        this.persist_samples(&key, &snapshot, cx);
                        if queued {
                            this.refresh(key, true, cx);
                        }
                    }
                    Err(error) => {
                        // Keep the last reading, and check the login again:
                        // a change there is the likeliest reason.
                        this.claude_query = QuotaQuery::Failed(error);
                        this.refresh(key, true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// The question, its progress or its failure, for the page and the popover.
pub(crate) fn notice_view(
    id: &'static str,
    notice: Notice,
    answer: impl Fn(Answer, &mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let (title, detail, actions) = match notice {
        Notice::Confirm => (
            tr("Send Claude one short message to read its quota?").to_owned(),
            Some(tr("With a token login, Claude only reports its quota in a reply. This uses a tiny part of the quota and starts a 5-hour window if none is running.").to_owned()),
            Some((Answer::Close, tr("Cancel"), Answer::Send, tr("Send and read"))),
        ),
        Notice::Running => (tr("Reading Claude’s quota…").to_owned(), None, None),
        Notice::Failed { error, has_reading } => (
            if has_reading {
                tr("Couldn’t read Claude’s quota. Showing the last reading.")
            } else {
                tr("Couldn’t read Claude’s quota.")
            }
            .to_owned(),
            Some(error),
            Some((Answer::Close, tr("Dismiss"), Answer::Retry, tr("Try again"))),
        ),
    };
    let failed = matches!(actions, Some((_, _, Answer::Retry, _)));
    let actions = actions.map(|(left, left_label, right, right_label)| {
        let (on_left, on_right) = (answer.clone(), answer);
        div()
            .ml_auto()
            .flex()
            .flex_shrink_0()
            .gap_1p5()
            .child(
                secondary_button("claude-quota-close", left_label, false, false)
                    .debug_selector(|| "claude-quota-close".into())
                    .child(left_label)
                    .on_click(move |_, window, cx| on_left(left, window, cx)),
            )
            .child(
                primary_button("claude-quota-send", right_label, false)
                    .debug_selector(|| "claude-quota-send".into())
                    .child(right_label)
                    .on_click(move |_, window, cx| on_right(right, window, cx)),
            )
    });
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(if failed { Role::Alert } else { Role::Status })
        .min_w_0()
        .rounded_lg()
        .border_1()
        .border_color(content(0.06))
        .bg(content(0.045))
        .px_3()
        .py(px(10.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_2()
        .child(
            div()
                .min_w_0()
                .flex_grow(1.)
                .flex_shrink(1.)
                .flex_basis(px(220.))
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if failed { warning_ink() } else { content(0.9) })
                        .child(title),
                )
                .children(detail.map(|detail| {
                    div()
                        .mt(px(2.))
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(content(0.55))
                        .child(detail)
                })),
        )
        .children(actions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use natsu_core::store::Store;

    fn center(cx: &mut gpui::TestAppContext, auth: ClaudeAuth) -> Entity<Accounts> {
        let store = Arc::new(std::sync::Mutex::new(
            Store::open(Path::new(":memory:")).unwrap(),
        ));
        cx.update(|cx| install(store, cx));
        let center = cx.update(|cx| get(cx).unwrap());
        usage::clear_claude_token_windows();
        center.update(cx, |center, _| {
            let key = center.claude_key();
            center.usage.entry(key).or_default().complete(Ok(Snapshot {
                claude_auth: Some(auth),
                ..Default::default()
            }));
        });
        center
    }
    fn window(used_percent: f64) -> usage::Window {
        usage::Window {
            used_percent,
            minutes: 300,
            resets_at: Some(usage::now_ms() + 3_600_000),
        }
    }

    #[gpui::test]
    fn a_query_updates_the_snapshot_and_a_failure_keeps_it(cx: &mut gpui::TestAppContext) {
        let center = center(cx, ClaudeAuth::OauthToken);
        center.update(cx, |center, cx| {
            let key = center.claude_key();
            let known = center.usage.insert(
                key.clone(),
                Cached {
                    fetching: true,
                    ..Default::default()
                },
            );
            // Refresh before the login is known: ask when it turns out so.
            assert!(!center.asks_for_quota(Kind::Claude));
            assert!(center.may_ask_for_quota(Kind::Claude));
            assert_eq!(center.quota_notice(true), None);
            center.usage.insert(key, known.unwrap());
            assert!(center.asks_for_quota(Kind::Claude));
            assert!(!center.asks_for_quota(Kind::Codex));
            assert_eq!(center.quota_notice(true), Some(Notice::Confirm));
            center.query_claude_quota_with(|_| Ok(vec![window(45.)]), cx);
            assert_eq!(center.quota_notice(true), Some(Notice::Running));
            // One at a time.
            center.query_claude_quota_with(|_| panic!("a second message"), cx);
        });
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            assert_eq!(center.quota_notice(false), None);
            let snapshot = center.token_snapshot().unwrap();
            assert_eq!(snapshot.windows[0].used_percent, 45.);
            assert!(snapshot.updated_at > 0);
            center.query_claude_quota_with(|_| Err(claude_query::TIMED_OUT.into()), cx);
        });
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            assert_eq!(
                center.quota_notice(false),
                Some(Notice::Failed {
                    error: claude_query::TIMED_OUT.into(),
                    has_reading: true
                })
            );
            assert_eq!(center.token_snapshot().unwrap().windows.len(), 1);
            assert!(!center.usage[&center.claude_key()].fetching);
            center.close_quota_notice(cx);
            assert_eq!(center.quota_notice(false), None);
        });
        usage::clear_claude_token_windows();
    }

    #[gpui::test]
    fn only_a_token_login_is_asked(cx: &mut gpui::TestAppContext) {
        let center = center(cx, ClaudeAuth::ApiKey);
        center.update(cx, |center, cx| {
            assert!(!center.asks_for_quota(Kind::Claude));
            assert_eq!(center.quota_notice(true), None);
            center.query_claude_quota_with(|_| panic!("no message for this login"), cx);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn signing_in_again_drops_a_query_in_flight(cx: &mut gpui::TestAppContext) {
        let center = center(cx, ClaudeAuth::OauthToken);
        center.update(cx, |center, cx| {
            center.query_claude_quota_with(|_| Ok(vec![window(45.)]), cx);
            center.invalidate(Kind::Claude, accounts::DEFAULT, cx);
            assert_eq!(center.claude_query, QuotaQuery::Idle);
        });
        cx.run_until_parked();
        center.update(cx, |center, _| assert!(center.token_snapshot().is_none()));
        assert!(usage::claude_token_windows(0).0.is_empty());
    }

    #[test]
    fn a_saved_reading_is_restored_without_the_windows_that_reset() {
        let dir = std::env::temp_dir().join(format!("natsu-claude-quota-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_natsu(&dir.join("natsu.db")).unwrap();
        let now = usage::now_ms();
        let read = |minutes, resets_at| usage::Window {
            used_percent: 41.,
            minutes,
            resets_at: Some(resets_at),
        };
        let weekly = read(10_080, now + 86_400_000);
        let samples = usage::snapshot_samples(
            "claude",
            accounts::DEFAULT,
            "",
            &Snapshot {
                windows: vec![read(300, now - 1_000), weekly.clone()],
                updated_at: now - 60_000,
                ..Default::default()
            },
        );
        store.record_quota_samples(&samples).unwrap();
        usage::clear_claude_token_windows();
        assert!(restore(&store, now));
        assert_eq!(
            usage::claude_token_windows(now),
            (vec![weekly], now - 60_000)
        );
        usage::clear_claude_token_windows();
        assert!(!restore(&store, now + 2 * 86_400_000));
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
