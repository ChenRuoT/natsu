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
    // Tall enough to click every row without scrolling.
    open_limits_settings_at(1800., cx)
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let bounds = visual.debug_bounds(selector).expect(selector);
    visual.simulate_click(bounds.center(), Default::default());
    visual.run_until_parked();
}

fn open_limits_settings_at(height: f32, cx: &mut TestAppContext) -> WindowHandle<SettingsView> {
    let window = cx.update(|cx| {
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(1200.), px(height)),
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
fn the_table_shows_groups_and_errors_and_filters_by_risk(cx: &mut TestAppContext) {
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
        "limits-error-claude-default",
    ] {
        assert!(visual.debug_bounds(selector).is_some(), "{selector}");
    }
    // The summary window only repeats the group's, Pi has no block, and the
    // quiet providers wait behind their buttons.
    for selector in [
        "limits-window-antigravity-window:300m",
        "limits-provider-pi",
        "limits-idle-pi",
        "limits-unmetered-cursor",
    ] {
        assert!(visual.debug_bounds(selector).is_none(), "{selector}");
    }
    click(visual, "limits-toggle-idle");
    click(visual, "limits-toggle-unmetered");
    assert!(visual.debug_bounds("limits-idle-pi").is_some());
    assert!(visual.debug_bounds("limits-unmetered-cursor").is_some());

    // Verify rail summary spots Critical/Watch + error
    let (worst, has_error) = center.read_with(visual, |c, _| c.limits_rail_summary(now));
    assert!(worst.is_some_and(|r| r >= Risk::Watch));
    assert!(has_error);

    // The attention tile leaves only the accounts at risk in the table.
    click(visual, "limits-kpi-2");
    assert!(visual.debug_bounds("limits-provider-codex").is_none());
    assert!(visual.debug_bounds("limits-idle-pi").is_none());
    assert!(visual.debug_bounds("limits-provider-claude").is_some());
    assert!(visual.debug_bounds("limits-provider-antigravity").is_some());
    click(visual, "limits-show-all");
    assert!(visual.debug_bounds("limits-provider-codex").is_some());
    assert!(visual.debug_bounds("limits-show-all").is_none());

    // The first tile leads to the window that runs out soonest.
    assert!(visual.debug_bounds("limits-burndown").is_none());
    click(visual, "limits-kpi-0");
    assert!(visual.debug_bounds("limits-burndown").is_some());
    click(visual, "limits-chart-back");
    assert!(visual.debug_bounds("limits-burndown").is_none());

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
fn a_picked_window_leads_the_chart_and_the_lists(cx: &mut TestAppContext) {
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
    click(visual, "limits-trend-span-1");
    let trend = visual.debug_bounds("limits-trend").unwrap();
    let table = visual.debug_bounds("limits-table").unwrap();

    // A line in the legend opens its window's curve; the table stays put.
    click(visual, "limits-trend-series-0");
    assert!(visual.debug_bounds("limits-trend-chart").is_none());
    assert!(visual.debug_bounds("limits-burndown-chart").is_some());
    let curve = visual.debug_bounds("limits-burndown").unwrap();
    assert_eq!(curve.size.height, trend.size.height);
    assert_eq!(visual.debug_bounds("limits-table"), Some(table));

    // Its row is the picked one, and picking it again goes back.
    click(visual, "limits-window-claude-window:300m");
    assert!(visual.debug_bounds("limits-trend-chart").is_some());
    click(visual, "limits-window-claude-window:300m");
    assert!(visual.debug_bounds("limits-burndown-chart").is_some());

    // The lists count only the picked window's turns, with an estimate.
    click(visual, "limits-view-1");
    let page = window
        .update(visual, |v, _, _| v.plan_limits.clone().unwrap())
        .unwrap();
    for selector in ["limits-scope", "limits-use-0", "limits-use-quota-0"] {
        assert!(visual.debug_bounds(selector).is_some(), "{selector}");
    }
    // A small page still leaves room to tell the models apart.
    visual.simulate_resize(size(px(720.), px(1800.)));
    visual.run_until_parked();
    let width = page.read_with(visual, |page, _| page.frame.get().unwrap().size.width);
    assert!(width > px(600.) && width < px(860.), "{width:?}");
    let name = visual.debug_bounds("limits-use-name-0").unwrap();
    assert!(name.size.width > px(220.), "{name:?}");
    visual.simulate_resize(size(px(1200.), px(1800.)));
    visual.run_until_parked();
    let tokens = |visual: &mut VisualTestContext| {
        page.read_with(visual, |page, _| {
            let week = page.recorded(Range::Week).unwrap().unwrap();
            let turns: Vec<u64> = page.window_use.turns_by_window();
            (week.total.turns, turns)
        })
    };
    assert_eq!(tokens(visual), (2, vec![1]));
    click(visual, "limits-view-2");
    assert!(visual.debug_bounds("limits-use-0").is_some());
    click(visual, "limits-scope");
    assert!(visual.debug_bounds("limits-range-0").is_some());
    assert!(visual.debug_bounds("limits-use-0").is_some());

    // Without a reset there is neither a curve nor a cycle to count in.
    click(visual, "limits-view-0");
    click(visual, "limits-window-codex-window:10080m");
    assert!(visual.debug_bounds("limits-burndown").is_some());
    assert!(visual.debug_bounds("limits-burndown-chart").is_none());
    click(visual, "limits-view-1");
    assert!(visual.debug_bounds("limits-use-0").is_none());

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
    assert!(visual.debug_bounds("limits-claude-quota").is_none());

    // Another provider's Refresh asks nothing; Cancel sends nothing.
    click(visual, "limits-toggle-idle");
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

#[gpui::test]
fn a_short_window_keeps_the_table_and_opens_the_chart_on_demand(cx: &mut TestAppContext) {
    let center = install_accounts(cx);
    let now = usage::now_ms();
    center.update(cx, |center, cx| {
        let key = Key::new(Kind::Codex, center.profile(core_accounts::DEFAULT), None);
        center.usage.entry(key).or_default().complete(Ok(Snapshot {
            windows: vec![Window {
                used_percent: 20.,
                minutes: 10_080,
                resets_at: Some(now + 5 * 24 * 60 * 60_000),
            }],
            updated_at: now,
            ..Default::default()
        }));
        cx.notify();
    });
    let window = open_limits_settings_at(760., cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let row = "limits-window-codex-window:10080m";
    assert!(visual.debug_bounds("limits-trend").is_none());
    assert!(visual.debug_bounds(row).unwrap().bottom() < px(760.));

    click(visual, "limits-toggle-chart");
    assert!(visual.debug_bounds("limits-trend").is_some());
    click(visual, "limits-toggle-chart");
    assert!(visual.debug_bounds("limits-trend").is_none());
    // Picking a window asks for its curve, even after the chart was closed.
    click(visual, row);
    assert!(visual.debug_bounds("limits-burndown").is_some());
    click(visual, "limits-chart-back");
    assert!(visual.debug_bounds("limits-burndown").is_none());
}

// GPUI parks simulated timers, but a real 30-second cache boundary can still
// fall between two mouse moves. Settle the page at the sample time first.
fn set_page_time(page: &gpui::Entity<PlanLimits>, visual: &mut VisualTestContext, now: i64) {
    page.update(visual, |p, cx| {
        p.test_now_ms = Some(now);
        cx.notify();
    });
    visual.run_until_parked();
}

#[gpui::test]
fn pointer_hover_updates_only_chart_plot_entity_and_clears_on_mode_changes(
    cx: &mut TestAppContext,
) {
    let dir = std::env::temp_dir().join(format!(
        "natsu-plan-limits-hover-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(Mutex::new(
        Store::open_natsu(&dir.join("natsu.db")).unwrap(),
    ));
    let now = usage::now_ms();
    let min = 60_000_i64;
    let reset_5h = Some(now + 180 * min);
    let reset_7d = Some(now + 5 * 24 * 60 * min);

    {
        let guard = store.lock().unwrap();
        let records = [
            usage::QuotaSampleRecord {
                key: usage::QuotaSampleKey::summary("claude", core_accounts::DEFAULT, "", 300),
                scope: String::new(),
                label: String::new(),
                minutes: 300,
                resets_at: reset_5h,
                used_percent: 15.0,
                recorded_at: now - 60 * min,
            },
            usage::QuotaSampleRecord {
                key: usage::QuotaSampleKey::summary("claude", core_accounts::DEFAULT, "", 300),
                scope: String::new(),
                label: String::new(),
                minutes: 300,
                resets_at: reset_5h,
                used_percent: 32.0,
                recorded_at: now - 30 * min,
            },
            usage::QuotaSampleRecord {
                key: usage::QuotaSampleKey::summary("claude", core_accounts::DEFAULT, "", 300),
                scope: String::new(),
                label: String::new(),
                minutes: 300,
                resets_at: reset_5h,
                used_percent: 50.0,
                recorded_at: now,
            },
            usage::QuotaSampleRecord {
                key: usage::QuotaSampleKey::summary("codex", core_accounts::DEFAULT, "", 10_080),
                scope: String::new(),
                label: String::new(),
                minutes: 10_080,
                resets_at: reset_7d,
                used_percent: 10.0,
                recorded_at: now - 24 * 60 * min,
            },
            usage::QuotaSampleRecord {
                key: usage::QuotaSampleKey::summary("codex", core_accounts::DEFAULT, "", 10_080),
                scope: String::new(),
                label: String::new(),
                minutes: 10_080,
                resets_at: reset_7d,
                used_percent: 25.0,
                recorded_at: now,
            },
        ];
        assert_eq!(guard.record_quota_samples(&records).unwrap(), 5);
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
                used_percent: 50.0,
                minutes: 300,
                resets_at: reset_5h,
            }],
            updated_at: now,
            ..Default::default()
        }));
        center.usage.insert(claude_key, claude);

        let codex_key = Key::new(Kind::Codex, center.profile(core_accounts::DEFAULT), None);
        let mut codex = Cached::default();
        codex.complete(Ok(Snapshot {
            windows: vec![Window {
                used_percent: 25.0,
                minutes: 10_080,
                resets_at: reset_7d,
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

    let page = window
        .update(visual, |v, _, _| v.plan_limits.clone().unwrap())
        .unwrap();
    set_page_time(&page, visual, now);
    let chart = page.read_with(visual, |p, _| p.chart.clone());

    let trend_bounds = visual.debug_bounds("limits-trend-chart").unwrap();
    assert!(chart.read_with(visual, |c, _| c.slot().get().is_some()));

    let (plan_collects, trend_builds, burndown_builds) = page.read_with(visual, |p, _| {
        (
            p.collect_entries_count.get(),
            p.trend_build_count,
            p.burndown_build_count,
        )
    });
    let chart_renders = chart.read_with(visual, |c, _| c.render_count);

    for step in 1..=5 {
        let x = trend_bounds.origin.x + trend_bounds.size.width * (0.2 + 0.1 * step as f32);
        let y = trend_bounds.center().y;
        visual.simulate_mouse_move(point(x, y), None, gpui::Modifiers::none());
    }
    visual.run_until_parked();

    assert!(chart.read_with(visual, |c, _| c.hover().is_some()));
    assert!(chart.read_with(visual, |c, _| c.render_count) > chart_renders);
    assert_eq!(
        page.read_with(visual, |p, _| p.collect_entries_count.get()),
        plan_collects
    );
    assert_eq!(
        page.read_with(visual, |p, _| p.trend_build_count),
        trend_builds
    );
    assert_eq!(
        page.read_with(visual, |p, _| p.burndown_build_count),
        burndown_builds
    );

    // Switching trend_span clears child hover.
    click(visual, "limits-trend-span-1");
    assert_eq!(chart.read_with(visual, |c, _| c.hover()), None);

    // Hovering again then toggling chart closed clears child hover.
    let short_bounds = visual.debug_bounds("limits-trend-chart").unwrap();
    visual.simulate_mouse_move(short_bounds.center(), None, gpui::Modifiers::none());
    visual.run_until_parked();
    assert!(chart.read_with(visual, |c, _| c.hover().is_some()));
    click(visual, "limits-toggle-chart");
    assert_eq!(chart.read_with(visual, |c, _| c.hover()), None);
    click(visual, "limits-toggle-chart");

    // Hovering Trend then switching to Burndown clears child hover.
    let trend_bounds = visual.debug_bounds("limits-trend-chart").unwrap();
    visual.simulate_mouse_move(trend_bounds.center(), None, gpui::Modifiers::none());
    visual.run_until_parked();
    assert!(chart.read_with(visual, |c, _| c.hover().is_some()));
    click(visual, "limits-trend-series-0");
    assert!(visual.debug_bounds("limits-burndown-chart").is_some());
    assert_eq!(chart.read_with(visual, |c, _| c.hover()), None);

    // Hovering Burndown updates only the child entity, with zero recomputation on PlanLimits.
    let burndown_bounds = visual.debug_bounds("limits-burndown-chart").unwrap();
    let (plan_collects, trend_builds, burndown_builds) = page.read_with(visual, |p, _| {
        (
            p.collect_entries_count.get(),
            p.trend_build_count,
            p.burndown_build_count,
        )
    });
    let chart_renders = chart.read_with(visual, |c, _| c.render_count);

    for step in 1..=5 {
        let x = burndown_bounds.origin.x + burndown_bounds.size.width * (0.2 + 0.1 * step as f32);
        let y = burndown_bounds.center().y;
        visual.simulate_mouse_move(point(x, y), None, gpui::Modifiers::none());
    }
    visual.run_until_parked();

    assert!(chart.read_with(visual, |c, _| c.hover().is_some()));
    assert!(chart.read_with(visual, |c, _| c.render_count) > chart_renders);
    assert_eq!(
        page.read_with(visual, |p, _| p.collect_entries_count.get()),
        plan_collects
    );
    assert_eq!(
        page.read_with(visual, |p, _| p.trend_build_count),
        trend_builds
    );
    assert_eq!(
        page.read_with(visual, |p, _| p.burndown_build_count),
        burndown_builds
    );

    // Window resize keeps chart_slot bounds synchronized.
    let width_before = chart.read_with(visual, |c, _| c.slot().get().unwrap().size.width);
    visual.simulate_resize(size(px(900.), px(1800.)));
    visual.run_until_parked();
    let width_after = chart.read_with(visual, |c, _| c.slot().get().unwrap().size.width);
    assert!(
        width_after < width_before,
        "expected chart slot width to shrink on resize: before={width_before:?} after={width_after:?}"
    );

    // New content set while the page renders is drawn in that same frame.
    let renders = chart.read_with(visual, |c, _| c.render_count);
    page.update(visual, |p, cx| {
        p.sync_prefs(true, false, "");
        cx.notify();
    });
    visual.run_until_parked();
    assert!(chart.read_with(visual, |c, _| c.render_count) > renders);

    // Switching Burndown back to Trend clears child hover.
    let burndown_bounds = visual.debug_bounds("limits-burndown-chart").unwrap();
    visual.simulate_mouse_move(burndown_bounds.center(), None, gpui::Modifiers::none());
    visual.run_until_parked();
    assert!(chart.read_with(visual, |c, _| c.hover().is_some()));
    click(visual, "limits-chart-back");
    assert_eq!(chart.read_with(visual, |c, _| c.hover()), None);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn linear_recorded_samples_matches_nested_scan_on_large_and_unsorted_inputs() {
    let now = 1_800_000_000_000_i64;
    let minute = 60_000_i64;
    let resets_at = Some(now + 120 * minute);
    let window = Window {
        used_percent: 88.0,
        minutes: 10_080,
        resets_at,
    };

    // 500 samples spanning old cycle + active cycle, unsorted, with duplicate timestamps.
    let mut samples: Vec<QuotaSample> = (0..500)
        .map(|i| {
            let old_cycle = i < 100;
            QuotaSample {
                recorded_at: now - (500 - i) * 15 * minute,
                used_percent: if old_cycle {
                    (i as f64) * 0.5
                } else {
                    ((i - 100) as f64) * 0.2
                },
                resets_at: if old_cycle {
                    Some(now - 5_000 * minute)
                } else {
                    resets_at
                },
            }
        })
        .collect();
    samples.reverse();

    let cycle = forecast::cycle_samples(&window, now, now, &samples);
    let prior_count = cycle
        .iter()
        .filter(|point| samples.iter().any(|s| s.recorded_at == point.recorded_at))
        .count();
    assert_eq!(
        widgets::recorded_samples(&window, now, now, &samples),
        prior_count
    );
    assert_eq!(
        widgets::recorded_samples_in_cycle(&cycle, &samples),
        prior_count
    );
    // Live unsaved reading at `now` is appended to `cycle` but not in `samples`.
    assert_eq!(cycle.len(), prior_count + 1);
}

#[gpui::test]
fn span_filtered_trend_series_matches_full_series_for_each_span(cx: &mut TestAppContext) {
    let now = 1_800_000_000_000_i64;
    let min = 60_000_i64;
    let reset_5h = Some(now + 180 * min);
    let reset_7d = Some(now + 5 * 24 * 60 * min);

    let make_meter = |provider: &str,
                      kind: Kind,
                      minutes: u64,
                      used: f64,
                      reset: Option<i64>,
                      samples: &[QuotaSample]| {
        let key = QuotaSampleKey::summary(provider, core_accounts::DEFAULT, "", minutes);
        let w = Window {
            used_percent: used,
            minutes,
            resets_at: reset,
        };
        let active = forecast::cycle_samples(&w, now, now, samples);
        let f = forecast::forecast_with_cycle_samples(&w, now, now, &active);
        Meter {
            key,
            kind,
            name: kind.label().into(),
            scope: None,
            title: window_title(minutes, None),
            window: w,
            updated_at: now,
            forecast: f,
            cycle_samples: active.into(),
        }
    };

    let s_5h = vec![
        QuotaSample {
            recorded_at: now - 60 * min,
            used_percent: 10.,
            resets_at: reset_5h,
        },
        QuotaSample {
            recorded_at: now - 30 * min,
            used_percent: 30.,
            resets_at: reset_5h,
        },
        QuotaSample {
            recorded_at: now,
            used_percent: 50.,
            resets_at: reset_5h,
        },
    ];
    let s_7d = vec![
        QuotaSample {
            recorded_at: now - 24 * 60 * min,
            used_percent: 15.,
            resets_at: reset_7d,
        },
        QuotaSample {
            recorded_at: now,
            used_percent: 35.,
            resets_at: reset_7d,
        },
    ];
    let m1 = make_meter("claude", Kind::Claude, 300, 50., reset_5h, &s_5h);
    let m2 = make_meter("claude", Kind::Claude, 10_080, 35., reset_7d, &s_7d);
    let m3 = make_meter("codex", Kind::Codex, 10_080, 20., reset_7d, &s_7d);

    let page = cx.new(|cx| PlanLimits::new(false, false, String::new(), cx));
    page.update(cx, |p, _| {
        p.history.insert(m1.key.clone(), s_5h.clone());
        p.history.insert(m2.key.clone(), s_7d.clone());
        p.history.insert(m3.key.clone(), s_7d.clone());

        let meters = [&m1, &m2, &m3];
        let (span, both) = p.active_span(&meters);
        assert_eq!(span, trend::Span::Long);
        assert!(both);

        let long_series = p.trend_series(&meters, trend::Span::Long, now);
        assert_eq!(long_series.len(), 2);
        let short_series = p.trend_series(&meters, trend::Span::Short, now);
        assert_eq!(short_series.len(), 1);
        // Same provider/account keeps the exact same color across Long and Short spans.
        assert_eq!(long_series[0].color, short_series[0].color);
        assert_ne!(long_series[0].color, long_series[1].color);
    });
}

#[gpui::test]
fn benchmark_500_sample_refresh_and_hover_timings(cx: &mut TestAppContext) {
    use std::time::Instant;

    let dir = std::env::temp_dir().join(format!(
        "natsu-plan-limits-bench-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(Mutex::new(
        Store::open_natsu(&dir.join("natsu.db")).unwrap(),
    ));
    let now = usage::now_ms();
    let min = 60_000_i64;
    let reset_5h = Some(now + 120 * min);
    let reset_7d = Some(now + 3 * 24 * 60 * min);

    let providers = [
        (Kind::Claude, "claude"),
        (Kind::Codex, "codex"),
        (Kind::Antigravity, "antigravity"),
        (Kind::Pi, "pi"),
    ];

    // Seed 4 providers x 2 windows (5h + 7d) x 500 samples = 4,000 samples.
    let mut raw_samples: Vec<(Window, Vec<QuotaSample>)> = Vec::new();
    {
        let guard = store.lock().unwrap();
        let mut records = Vec::with_capacity(providers.len() * 2 * 500);
        for &(_, provider_id) in &providers {
            for (minutes, reset, step_min) in
                [(300_u64, reset_5h, 15_i64), (10_080_u64, reset_7d, 60_i64)]
            {
                let key = QuotaSampleKey::summary(provider_id, core_accounts::DEFAULT, "", minutes);
                let mut series_samples = Vec::with_capacity(500);
                for i in 0..500_i64 {
                    let recorded_at = now - (499 - i) * step_min * min;
                    let used_percent = ((i % 90) as f64) + 5.0;
                    let sample_reset = if i >= 450 {
                        reset
                    } else {
                        Some(recorded_at + 60 * min)
                    };
                    series_samples.push(QuotaSample {
                        recorded_at,
                        used_percent,
                        resets_at: sample_reset,
                    });
                    records.push(usage::QuotaSampleRecord {
                        key: key.clone(),
                        scope: String::new(),
                        label: String::new(),
                        minutes,
                        resets_at: sample_reset,
                        used_percent,
                        recorded_at,
                    });
                }
                raw_samples.push((
                    Window {
                        used_percent: 54.0,
                        minutes,
                        resets_at: reset,
                    },
                    series_samples,
                ));
            }
        }
        guard.record_quota_samples(&records).unwrap();
    }

    // 1. Measure baseline vs deduplicated refresh computation across 8 meters x 500 samples.
    let iterations = 25;
    let baseline_start = Instant::now();
    let mut baseline_sink = 0usize;
    for _ in 0..iterations {
        for (w, samples) in &raw_samples {
            let f = forecast::forecast_with_samples(w, now, now, samples);
            let curve = forecast::build_burndown(w, now, now, samples);
            let cycle = forecast::cycle_samples(w, now, now, samples);
            let recorded = cycle
                .iter()
                .filter(|p| samples.iter().any(|s| s.recorded_at == p.recorded_at))
                .count();
            baseline_sink += f.sample_count + curve.map_or(0, |c| c.actual.len()) + recorded;
        }
    }
    let baseline_refresh_us = baseline_start.elapsed().as_micros() as f64 / iterations as f64;

    let optimized_start = Instant::now();
    let mut optimized_sink = 0usize;
    for _ in 0..iterations {
        for (w, samples) in &raw_samples {
            let active = forecast::cycle_samples(w, now, now, samples);
            let f = forecast::forecast_with_cycle_samples(w, now, now, &active);
            let curve = forecast::build_burndown_with_forecast(w, now, f, &active);
            let recorded = widgets::recorded_samples_in_cycle(&active, samples);
            optimized_sink += f.sample_count + curve.map_or(0, |c| c.actual.len()) + recorded;
        }
    }
    let optimized_refresh_us = optimized_start.elapsed().as_micros() as f64 / iterations as f64;
    assert_eq!(baseline_sink, optimized_sink);

    // 2. Measure post-fix GPUI hover frame timings (60 mouse-move frames) with 0 parent renders.
    let center = cx.update(|cx| {
        accounts::install(store, cx);
        accounts::get(cx).unwrap()
    });
    center.update(cx, |center, cx| {
        for &(kind, _) in &providers {
            let key = Key::new(kind, center.profile(core_accounts::DEFAULT), None);
            let mut cached = Cached::default();
            cached.complete(Ok(Snapshot {
                windows: vec![
                    Window {
                        used_percent: 54.0,
                        minutes: 300,
                        resets_at: reset_5h,
                    },
                    Window {
                        used_percent: 54.0,
                        minutes: 10_080,
                        resets_at: reset_7d,
                    },
                ],
                updated_at: now,
                ..Default::default()
            }));
            center.usage.insert(key, cached);
        }
        cx.notify();
    });

    let window = open_limits_settings(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();

    let page = window
        .update(visual, |v, _, _| v.plan_limits.clone().unwrap())
        .unwrap();
    set_page_time(&page, visual, now);
    let chart = page.read_with(visual, |p, _| p.chart.clone());
    let bounds = visual.debug_bounds("limits-trend-chart").unwrap();

    let (plan_collects, trend_builds, burndown_builds) = page.read_with(visual, |p, _| {
        (
            p.collect_entries_count.get(),
            p.trend_build_count,
            p.burndown_build_count,
        )
    });
    let hover_frames = 60;
    let hover_start = Instant::now();
    for i in 0..hover_frames {
        let frac = 0.1 + 0.8 * (i as f32 / hover_frames as f32);
        let x = bounds.origin.x + bounds.size.width * frac;
        visual.simulate_mouse_move(point(x, bounds.center().y), None, gpui::Modifiers::none());
    }
    visual.run_until_parked();
    let hover_frame_us = hover_start.elapsed().as_micros() as f64 / hover_frames as f64;

    assert_eq!(
        page.read_with(visual, |p, _| p.collect_entries_count.get()),
        plan_collects
    );
    assert_eq!(
        page.read_with(visual, |p, _| p.trend_build_count),
        trend_builds
    );
    assert_eq!(
        page.read_with(visual, |p, _| p.burndown_build_count),
        burndown_builds
    );
    assert!(chart.read_with(visual, |c, _| c.hover().is_some()));

    // A clock tick must still invalidate both time-dependent caches.
    set_page_time(&page, visual, now + 30_000);
    page.read_with(visual, |p, _| {
        assert_eq!(p.collect_entries_count.get(), plan_collects + 1);
        assert_eq!(p.trend_build_count, trend_builds + 1);
        assert_eq!(p.burndown_build_count, burndown_builds);
    });

    eprintln!(
        "[plan_limits benchmark] 8 meters x 500 samples: baseline_refresh={baseline_refresh_us:.1}us, optimized_refresh={optimized_refresh_us:.1}us ({:.2}x faster), post_fix_hover_frame={hover_frame_us:.1}us (0 collect_entries / forecast / chart-build calls across {hover_frames} frames)",
        baseline_refresh_us / optimized_refresh_us.max(1.0),
    );

    let _ = std::fs::remove_dir_all(&dir);
}
