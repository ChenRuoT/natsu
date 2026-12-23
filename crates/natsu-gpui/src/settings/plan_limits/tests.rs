use super::*;
use crate::{
    accounts::Accounts,
    settings::{Preferences, Section, SettingsContext, SettingsView},
};
use gpui::{
    Bounds, TestAppContext, VisualTestContext, WindowBounds, WindowHandle, WindowOptions, point,
    size,
};
use natsu_core::{
    accounts as core_accounts,
    store::Store,
    usage::{FetchError, Snapshot, Window, WindowGroup, WindowGroupItem},
};
use std::sync::{Arc, Mutex};

fn install_accounts(cx: &mut TestAppContext) -> gpui::Entity<Accounts> {
    let dir = std::env::temp_dir().join(format!("natsu-plan-limits-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(Mutex::new(
        Store::open_natsu(&dir.join("natsu.db")).unwrap(),
    ));
    cx.update(|cx| {
        accounts::install(store, cx);
        accounts::get(cx).unwrap()
    })
}

fn open_limits_settings(cx: &mut TestAppContext) -> WindowHandle<SettingsView> {
    let window = cx.update(|cx| {
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    // Tall enough to click every row without scrolling.
                    size(px(1200.), px(1800.)),
                ))),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|cx| {
                    SettingsView::new(
                        Section::Limits,
                        Preferences::default(),
                        SettingsContext::default(),
                        cx,
                    )
                })
            },
        )
        .unwrap()
    });
    cx.refresh().unwrap();
    cx.run_until_parked();
    window
}

#[gpui::test]
fn plan_limits_renders_groups_errors_and_filters_at_risk(cx: &mut TestAppContext) {
    let center = install_accounts(cx);
    let now = usage::now_ms();
    center.update(cx, |center, cx| {
        // Codex: healthy weekly window
        let codex_key = Key::new(Kind::Codex, center.profile(core_accounts::DEFAULT), None);
        let mut codex = Cached::default();
        codex.complete(Ok(Snapshot {
            windows: vec![Window {
                used_percent: 20.0,
                minutes: 10_080,
                resets_at: Some(now + 5 * 24 * 60 * 60_000),
            }],
            updated_at: now,
            ..Default::default()
        }));
        center.usage.insert(codex_key, codex);

        // Claude: ahead of pace + stale refresh error (must NOT hide the error text)
        let claude_key = Key::new(Kind::Claude, center.profile(core_accounts::DEFAULT), None);
        let mut claude = Cached::default();
        claude.complete(Ok(Snapshot {
            windows: vec![Window {
                used_percent: 82.0,
                minutes: 300,
                resets_at: Some(now + 4 * 60 * 60_000),
            }],
            updated_at: now,
            ..Default::default()
        }));
        claude.complete(Err(FetchError {
            message: "Token expired".into(),
            unavailable: false,
        }));
        center.usage.insert(claude_key, claude);
        center.identities.insert(
            (Kind::Claude, core_accounts::DEFAULT.into()),
            core_accounts::Identity {
                email: Some("alice@example.com".into()),
                plan: Some("Max".into()),
                name: None,
                organization: None,
            },
        );

        // Antigravity: model groups preserved
        let agy_key = Key::new(
            Kind::Antigravity,
            center.profile(core_accounts::DEFAULT),
            None,
        );
        let mut agy = Cached::default();
        agy.complete(Ok(Snapshot {
            windows: vec![Window {
                used_percent: 60.0,
                minutes: 300,
                resets_at: Some(now + 3 * 60 * 60_000),
            }],
            groups: vec![WindowGroup {
                name: "Gemini".into(),
                windows: vec![WindowGroupItem {
                    id: "gemini-5h".into(),
                    label: Some("Gemini 5h".into()),
                    window: Window {
                        used_percent: 60.0,
                        minutes: 300,
                        resets_at: Some(now + 3 * 60 * 60_000),
                    },
                }],
            }],
            updated_at: now,
            ..Default::default()
        }));
        center.usage.insert(agy_key, agy);

        // Pi: never connected, so it is listed quietly and is not a risk.
        let pi_key = Key::new(Kind::Pi, center.profile(core_accounts::DEFAULT), None);
        let mut pi = Cached::default();
        pi.complete(Err(FetchError {
            message: "Not signed in".into(),
            unavailable: true,
        }));
        center.usage.insert(pi_key, pi);
        cx.notify();
    });

    let window = open_limits_settings(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();

    for selector in [
        "plan-limits-page",
        "limits-provider-codex",
        "limits-provider-claude",
        "limits-provider-antigravity",
        "limits-window-antigravity-group:Gemini:gemini-5h",
        "limits-idle-pi",
        "limits-unmetered",
    ] {
        assert!(visual.debug_bounds(selector).is_some(), "{selector}");
    }
    // The summary window only repeats the group's, and Pi has no block.
    for selector in [
        "limits-window-antigravity-window:300m",
        "limits-provider-pi",
    ] {
        assert!(visual.debug_bounds(selector).is_none(), "{selector}");
    }

    // Verify rail summary spots Critical/Watch + error
    let (worst, has_error) = center.read_with(visual, |c, _| c.limits_rail_summary(now));
    assert!(worst.is_some_and(|r| r >= Risk::Watch));
    assert!(has_error);

    // Filter to At risk hides healthy Codex card
    let view = window
        .update(visual, |v, _, _| v.plan_limits.clone().unwrap())
        .unwrap();
    view.update(visual, |page, cx| {
        page.filter = FilterMode::AtRisk;
        cx.notify();
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("limits-provider-codex").is_none());
    assert!(visual.debug_bounds("limits-idle-pi").is_none());
    assert!(visual.debug_bounds("limits-provider-claude").is_some());
    assert!(visual.debug_bounds("limits-provider-antigravity").is_some());
    // Toggle back to All accounts and verify mode toggle + Open Statistics emit events
    let show_all = visual.debug_bounds("limits-show-all");
    assert!(
        show_all.is_none(),
        "At risk is non-empty so empty card is hidden"
    );

    let remaining = visual.debug_bounds("limits-display-mode-1").unwrap();
    visual.simulate_click(remaining.center(), Default::default());
    visual.run_until_parked();
    window
        .update(visual, |v, _, _| assert!(v.prefs.show_remaining_usage))
        .unwrap();

    // Open Statistics jumps straight to Section::Statistics
    let stats_btn = visual.debug_bounds("limits-open-statistics").unwrap();
    visual.simulate_click(stats_btn.center(), Default::default());
    visual.run_until_parked();
    window
        .update(visual, |v, _, _| assert_eq!(v.section, Section::Statistics))
        .unwrap();
}

#[test]
fn mask_email_hides_local_part_and_handles_invalid_strings() {
    assert_eq!(mask_email("alice@example.com"), "al•••@example.com");
    assert_eq!(mask_email("a@b.co"), "a•••@b.co");
    assert_eq!(mask_email("not-an-email"), "•••");
}

#[test]
fn an_unsaved_reading_is_drawn_but_not_counted_as_a_sample() {
    let now = 1_800_000_000_000;
    let minute = 60_000;
    let resets_at = Some(now + 120 * minute);
    let window = Window {
        used_percent: 30.,
        minutes: 300,
        resets_at,
    };
    let saved: Vec<QuotaSample> = [(60, 10.), (30, 20.)]
        .into_iter()
        .map(|(ago, used_percent)| QuotaSample {
            recorded_at: now - ago * minute,
            used_percent,
            resets_at,
        })
        .collect();
    let drawn = forecast::cycle_samples(&window, now, now, &saved);
    assert_eq!(drawn.len(), 3);
    assert_eq!(widgets::recorded_samples(&window, now, now, &saved), 2);
}

#[test]
fn window_titles_drop_only_names_that_repeat_the_length() {
    assert_eq!(
        window_title(10_080, Some("Weekly Limit Remaining")),
        "Weekly limit"
    );
    assert_eq!(
        window_title(300, Some("Five Hour Limit Remaining")),
        "5-hour limit"
    );
    // The length does not match, or the name is unknown: keep the original.
    assert_eq!(
        window_title(300, Some("Weekly Limit Remaining")),
        "Weekly Limit Remaining"
    );
    assert_eq!(window_title(300, Some("Gemini 5h")), "Gemini 5h");
    assert_eq!(window_title(300, None), "5-hour limit");
}

#[test]
fn durations_match_the_core_text_in_english() {
    for minutes in [0, 39, 60, 231, 1_440, 6_600] {
        let ms = minutes * 60_000 + 1;
        let core = usage::duration(ms);
        assert_eq!(duration_text(ms), core, "{minutes}");
        let window = Window {
            used_percent: 1.,
            resets_at: Some(ms),
            minutes: 300,
        };
        assert_eq!(
            super::widgets::reset_text(&window, 0),
            window.reset_label(0)
        );
    }
}

#[gpui::test]
fn expanding_window_loads_burndown_curve_and_degrades_gracefully(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!(
        "natsu-plan-limits-burndown-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(Mutex::new(
        Store::open_natsu(&dir.join("natsu.db")).unwrap(),
    ));
    let now = usage::now_ms();
    let min = 60_000_i64;
    let reset = Some(now + 180 * min);

    // Seed 3 same-cycle Claude 5h samples in the temp sidecar SQLite DB.
    {
        let guard = store.lock().unwrap();
        let records = [
            usage::QuotaSampleRecord {
                key: usage::QuotaSampleKey::summary("claude", core_accounts::DEFAULT, "", 300),
                scope: String::new(),
                label: String::new(),
                minutes: 300,
                resets_at: reset,
                used_percent: 12.0,
                recorded_at: now - 60 * min,
            },
            usage::QuotaSampleRecord {
                key: usage::QuotaSampleKey::summary("claude", core_accounts::DEFAULT, "", 300),
                scope: String::new(),
                label: String::new(),
                minutes: 300,
                resets_at: reset,
                used_percent: 28.0,
                recorded_at: now - 30 * min,
            },
            usage::QuotaSampleRecord {
                key: usage::QuotaSampleKey::summary("claude", core_accounts::DEFAULT, "", 300),
                scope: String::new(),
                label: String::new(),
                minutes: 300,
                resets_at: reset,
                used_percent: 48.0,
                recorded_at: now,
            },
        ];
        assert_eq!(guard.record_quota_samples(&records).unwrap(), 3);
    }

    // Two saved turns: one in the window, one from before it.
    {
        let turn = |id: &str, at: i64| {
            serde_json::json!({"id":id,"role":"user","startedAt":at,
                "turnModel":{"harness":"claude","id":"claude:opus"},
                "turnMetrics":{"inputTokens":1200,"outputTokens":300}})
        };
        let blocks = serde_json::json!([turn("old", now - 300 * min), turn("new", now - 20 * min)]);
        rusqlite::Connection::open(dir.join("natsu.db"))
            .unwrap()
            .execute(
                "INSERT INTO sessions(id,cwd,harness,model,model_settings,runtime_mode,title,blocks_json,created_at,updated_at)
                 VALUES('s','/repo','claude','','{}','default','t',?1,?2,?2)",
                rusqlite::params![blocks.to_string(), now],
            )
            .unwrap();
    }

    let center = cx.update(|cx| {
        accounts::install(store, cx);
        accounts::get(cx).unwrap()
    });
    center.update(cx, |center, cx| {
        let claude_key = Key::new(Kind::Claude, center.profile(core_accounts::DEFAULT), None);
        let mut claude = Cached::default();
        claude.complete(Ok(Snapshot {
            windows: vec![Window {
                used_percent: 48.0,
                minutes: 300,
                resets_at: reset,
            }],
            updated_at: now,
            ..Default::default()
        }));
        center.usage.insert(claude_key, claude);

        // Codex window with no reset time -> degraded empty burndown panel.
        let codex_key = Key::new(Kind::Codex, center.profile(core_accounts::DEFAULT), None);
        let mut codex = Cached::default();
        codex.complete(Ok(Snapshot {
            windows: vec![Window {
                used_percent: 20.0,
                minutes: 10_080,
                resets_at: None,
            }],
            updated_at: now,
            ..Default::default()
        }));
        center.usage.insert(codex_key, codex);
        cx.notify();
    });

    let window = open_limits_settings(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();

    // Both quotas are in the shared chart, one length of window at a time.
    assert!(visual.debug_bounds("limits-trend-chart").is_some());
    assert!(visual.debug_bounds("limits-trend-series-0").is_some());
    assert!(visual.debug_bounds("limits-trend-series-1").is_none());
    let short = visual.debug_bounds("limits-trend-span-1").unwrap();
    visual.simulate_click(short.center(), Default::default());
    visual.run_until_parked();
    let line = visual.debug_bounds("limits-trend-series-0").unwrap();
    visual.simulate_click(line.center(), Default::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("limits-trend-chart").is_some());

    // Expand Claude 5h row -> renders burndown panel + chart canvas.
    let claude_row = visual
        .debug_bounds("limits-window-claude-window:300m")
        .unwrap();
    visual.simulate_click(claude_row.center(), Default::default());
    visual.run_until_parked();

    assert!(
        visual
            .debug_bounds("limits-burndown-panel-window:300m")
            .is_some()
    );
    assert!(
        visual
            .debug_bounds("limits-burndown-chart-window:300m")
            .is_some()
    );
    // Below it, what the window's saved turns used.
    assert!(
        visual
            .debug_bounds("limits-use-models-window:300m")
            .is_some()
    );
    assert!(
        visual
            .debug_bounds("limits-use-projects-window:300m")
            .is_some()
    );

    // Expand Codex weekly row (missing resets_at) -> shows degraded panel, NO chart canvas.
    let codex_row = visual
        .debug_bounds("limits-window-codex-window:10080m")
        .unwrap();
    visual.simulate_click(codex_row.center(), Default::default());
    visual.run_until_parked();

    assert!(
        visual
            .debug_bounds("limits-burndown-panel-window:10080m")
            .is_some()
    );
    assert!(
        visual
            .debug_bounds("limits-burndown-chart-window:10080m")
            .is_none()
    );
    // No reset, so no window to count turns in.
    assert!(visual.debug_bounds("limits-use-window:10080m").is_none());

    // Clean up temp test dir.
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn refreshing_a_claude_token_login_asks_before_sending_a_message(cx: &mut TestAppContext) {
    let center = install_accounts(cx);
    let now = usage::now_ms();
    let reading = Window {
        used_percent: 41.,
        minutes: 300,
        resets_at: Some(now + 2 * 60 * 60_000),
    };
    center.update(cx, |center, cx| {
        let key = Key::new(Kind::Claude, center.profile(core_accounts::DEFAULT), None);
        center.usage.entry(key).or_default().complete(Ok(Snapshot {
            windows: vec![reading.clone()],
            updated_at: now,
            claude_auth: Some(usage::ClaudeAuth::OauthToken),
            ..Default::default()
        }));
        cx.notify();
    });
    let window = open_limits_settings(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let click = |visual: &mut VisualTestContext, selector: &'static str| {
        let bounds = visual.debug_bounds(selector).expect(selector);
        visual.simulate_click(bounds.center(), Default::default());
        visual.run_until_parked();
    };
    assert!(visual.debug_bounds("limits-claude-quota").is_none());

    // Another provider's Refresh asks nothing; Cancel sends nothing.
    click(visual, "limits-refresh-codex");
    assert!(visual.debug_bounds("limits-claude-quota").is_none());
    click(visual, "limits-refresh-claude");
    assert!(visual.debug_bounds("limits-claude-quota").is_some());
    click(visual, "claude-quota-close");
    assert!(visual.debug_bounds("limits-claude-quota").is_none());
    assert_eq!(center.read_with(visual, |c, _| c.quota_notice(false)), None);

    // A failed query (tests never send one) keeps the reading and says why.
    click(visual, "limits-refresh-claude");
    click(visual, "claude-quota-send");
    assert!(matches!(
        center.read_with(visual, |c, _| c.quota_notice(false)),
        Some(accounts::claude_quota::Notice::Failed {
            has_reading: true,
            ..
        })
    ));
    assert!(
        visual
            .debug_bounds("limits-window-claude-window:300m")
            .is_some()
    );
    // Trying again asks again.
    click(visual, "claude-quota-send");
    let confirming = window
        .update(visual, |v, _, cx| {
            v.plan_limits.clone().unwrap().read(cx).confirm_query
        })
        .unwrap();
    assert!(confirming);
    click(visual, "claude-quota-close");
    assert!(visual.debug_bounds("limits-claude-quota").is_none());

    // Refresh for every provider asks at the top of the page.
    let view = window
        .update(visual, |v, _, _| v.plan_limits.clone().unwrap())
        .unwrap();
    view.update(visual, |page, cx| page.refresh_all(cx));
    visual.run_until_parked();
    let notice = visual.debug_bounds("limits-claude-quota").unwrap();
    let row = visual.debug_bounds("limits-provider-claude").unwrap();
    assert!(notice.bottom() < row.top());
}
