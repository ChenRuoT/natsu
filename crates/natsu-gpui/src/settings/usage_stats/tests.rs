use super::*;
use crate::settings::{Preferences, Section, SettingsContext, SettingsView};
use gpui::{
    Bounds, TestAppContext, VisualTestContext, WindowBounds, WindowHandle, WindowOptions, point,
    size,
};
use natsu_core::store::Store;
use serde_json::json;
use std::sync::Mutex;

const CODEX: &str = r#"["codex","codex:gpt"]"#;

/// A desktop database with three timed Claude turns and one Codex turn in the
/// last day, and the desktop's saved Codex rate in the imported metadata.
fn database(dir: &std::path::Path, now: i64) -> Database {
    let path = dir.join("natsu.db");
    let store = Store::open_natsu(&path).unwrap();
    let claude = |id: &str, ago: i64, seconds: i64| {
        json!({"id":id,"role":"user","text":"private prompt","startedAt":now - ago,
            "durationMs":seconds * 1000,"turnModel":{"harness":"claude","id":"claude:opus"},
            "turnMetrics":{"inputTokens":1000,"outputTokens":200,"cacheReadTokens":500,
                "cacheHitPercent":33,"costUsd":0.25,
                "timedOutputTokens":200,"timedOutputMs":seconds * 1000}})
    };
    let blocks = json!([
        claude("u1", 3_600_000, 10),
        {"id":"a1","role":"assistant","text":"answer"},
        claude("u2", 3_000_000, 20),
        claude("u3", 2_400_000, 40),
        {"id":"u4","role":"user","startedAt":now - 7_200_000,"durationMs":5_000,
            "turnModel":{"harness":"codex","id":"codex:gpt"},
            "turnMetrics":{"inputTokens":3000,"outputTokens":100,
                "timedOutputTokens":100,"timedOutputMs":5_000}},
    ]);
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO sessions(id,cwd,harness,model,runtime_mode,title,blocks_json,created_at,updated_at)
         VALUES('s','/repo','claude','claude:opus','default','t',?1,?2,?2)",
        rusqlite::params![blocks.to_string(), now],
    )
    .unwrap();
    Arc::new(Mutex::new(store))
}

fn window(cx: &mut TestAppContext) -> WindowHandle<SettingsView> {
    let window = cx.update(|cx| {
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(1200.), px(1400.)),
                ))),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|cx| {
                    SettingsView::new(
                        Section::Statistics,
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

fn stats(window: &WindowHandle<SettingsView>, cx: &mut VisualTestContext) -> Entity<UsageStats> {
    window
        .update(cx, |view, _, _| view.usage_stats.clone().unwrap())
        .unwrap()
}

#[gpui::test]
fn the_page_reads_desktop_turns_and_keeps_custom_rates_in_the_sidecar(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("natsu-usage-stats-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let now = natsu_core::time::now_ms() as i64;
    let store = database(&dir, now);
    let imported =
        json!({MODEL_RATES_KEY: format!(r#"{{{CODEX:?}:{{"input":"2","output":"8"}}}}"#)});
    cx.update(|cx| Source::install(store.clone(), Some(&imported), cx));
    let window = window(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let page = stats(&window, visual);
    page.read_with(visual, |page, _| {
        let total = page.figures.summary.total;
        assert_eq!(total.turns, 4);
        assert_eq!(page.providers, vec!["claude", "codex"]);
        // Claude reports its cost; Codex is priced from the imported rate.
        assert!((total.reported - 0.75).abs() < 1e-9);
        assert!((total.estimated - (3000. * 2. + 100. * 8.) / 1e6).abs() < 1e-12);
        assert_eq!(page.figures.efficiency.len(), 2);
    });
    for selector in [
        "usage-statistics",
        "usage-metric-3",
        "usage-trend",
        "usage-model-0",
        "usage-model-1",
        "usage-frontier-plot",
        "usage-provider-1",
    ] {
        assert!(visual.debug_bounds(selector).is_some(), "{selector}");
    }

    let click = |visual: &mut VisualTestContext, id: &'static str| {
        let at = visual.debug_bounds(id).unwrap().center();
        visual.simulate_click(at, Default::default());
        visual.run_until_parked();
    };
    let plot = visual.debug_bounds("usage-trend").unwrap();
    let left = visual.debug_bounds("usage-chart-style-0").unwrap();
    let right = visual.debug_bounds("usage-grouping-1").unwrap();
    assert!(left.right() <= plot.left() && plot.right() <= right.left());
    assert!(left.size.height > left.size.width && right.size.height > right.size.width);
    click(visual, "usage-chart-style-1");
    assert!(visual.debug_bounds("usage-heatmap").is_some());
    click(visual, "usage-grouping-1");
    assert!(visual.debug_bounds("usage-trend").is_some());
    click(visual, "usage-chart-style-0");
    click(visual, "usage-metric-2");
    page.read_with(visual, |page, _| {
        assert_eq!(page.chart, ChartMode::ByModel);
        assert_eq!(page.metric, Metric::Cache);
        assert_ne!(
            page.model_color(CODEX),
            page.model_color(r#"["claude","claude:opus"]"#)
        );
    });
    click(visual, "usage-grouping-0");
    page.read_with(visual, |page, _| assert_eq!(page.chart, ChartMode::Trend));
    click(visual, "usage-metric-0");

    // Point selection uses the positions painted by the native canvas.
    let (key, at) = page.read_with(visual, |page, _| {
        let (key, x, y) = page.frontier_marks.borrow()[0].clone();
        (
            key,
            page.frontier_plot.get().unwrap().origin + point(px(x), px(y)),
        )
    });
    visual.simulate_click(at, Default::default());
    visual.run_until_parked();
    page.read_with(visual, |page, _| {
        assert_eq!(page.emphasis(), Some(key.as_str()))
    });
    visual.simulate_click(at, Default::default());
    visual.run_until_parked();
    page.read_with(visual, |page, _| assert_eq!(page.emphasis(), None));

    // Picking a model emphasises it; the provider filter narrows the figures.
    let row = visual.debug_bounds("usage-model-0").unwrap();
    visual.simulate_click(row.center(), Default::default());
    visual.run_until_parked();
    page.read_with(visual, |page, _| {
        assert_eq!(page.emphasis(), Some(r#"["claude","claude:opus"]"#))
    });
    let clear = visual.debug_bounds("usage-clear-model").unwrap();
    visual.simulate_click(clear.center(), Default::default());
    visual.run_until_parked();
    page.read_with(visual, |page, _| {
        assert_eq!(page.emphasis(), None);
        assert_eq!(page.figures.summary.total.turns, 4);
    });
    visual.simulate_click(row.center(), Default::default());
    visual.run_until_parked();
    let codex = visual.debug_bounds("usage-provider-2").unwrap();
    visual.simulate_click(codex.center(), Default::default());
    visual.run_until_parked();
    page.read_with(visual, |page, _| {
        assert_eq!(page.figures.summary.total.turns, 1);
        assert_eq!(page.emphasis(), None, "the Claude model left the period");
    });

    // A changed rate is applied at once and saved under the shared key.
    // Typing "1" then "4" saves "4", whichever save reaches the store first.
    page.update(visual, |page, cx| {
        page.update_rate(CODEX, RateField::Input, "1".into(), cx);
        page.update_rate(CODEX, RateField::Input, "4".into(), cx);
    });
    visual.run_until_parked();
    page.read_with(visual, |page, _| {
        let total = page.figures.summary.total;
        assert!((total.estimated - (3000. * 4. + 100. * 8.) / 1e6).abs() < 1e-12);
        assert!(!page.storage_error);
    });
    let saved = store
        .lock()
        .unwrap()
        .setting(MODEL_RATES_KEY)
        .unwrap()
        .unwrap();
    assert_eq!(Rates::parse(&saved).get(CODEX).unwrap().input, "4");

    // A blank cache rate shows what it stands for; a typed one is saved.
    page.update(visual, |page, cx| {
        page.rates_open = true;
        page.ensure_fields(cx);
        let field = page.fields[&(CODEX.to_owned(), RateField::CacheRead)].clone();
        assert_eq!(field.read(cx).placeholder().as_ref(), "0.2");
        page.update_rate(CODEX, RateField::Input, "8".into(), cx);
        assert_eq!(field.read(cx).placeholder().as_ref(), "0.4");
        page.update_rate(CODEX, RateField::CacheRead, "0.5".into(), cx);
    });
    visual.run_until_parked();
    let saved = store
        .lock()
        .unwrap()
        .setting(MODEL_RATES_KEY)
        .unwrap()
        .unwrap();
    assert_eq!(Rates::parse(&saved).get(CODEX).unwrap().cache_read, "0.5");

    // The 365-day range opens on the heatmap.
    let year = visual.debug_bounds("usage-range-3").unwrap();
    visual.simulate_click(year.center(), Default::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("usage-heatmap").is_some());
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn without_turns_the_page_shows_its_empty_states(cx: &mut TestAppContext) {
    let store: Database = Arc::new(Mutex::new(
        Store::open(std::path::Path::new(":memory:")).unwrap(),
    ));
    cx.update(|cx| Source::install(store, None, cx));
    let window = window(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let page = stats(&window, visual);
    page.read_with(visual, |page, _| {
        assert!(page.error.is_none());
        assert_eq!(page.figures.summary.total.turns, 0);
    });
    assert!(visual.debug_bounds("usage-model-usage").is_some());
    assert!(visual.debug_bounds("usage-model-0").is_none());
    assert!(visual.debug_bounds("usage-frontier-plot").is_none());
    assert!(visual.debug_bounds("usage-provider-0").is_none());
    visual.simulate_resize(size(px(820.), px(900.)));
    visual.run_until_parked();
    let split = visual.debug_bounds("usage-grouping-1").unwrap();
    assert!(split.right() <= px(820.));
    visual.simulate_click(split.center(), Default::default());
    visual.run_until_parked();
    page.read_with(visual, |page, _| assert_eq!(page.chart, ChartMode::ByModel));
}

#[gpui::test]
fn calendar_lens_keeps_usage_targets_and_missing_values_in_every_range(cx: &mut TestAppContext) {
    let store: Database = Arc::new(Mutex::new(
        Store::open(std::path::Path::new(":memory:")).unwrap(),
    ));
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        Source::install(store, None, cx);
    });
    let window = window(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let page = stats(&window, visual);
    for (range, last) in [
        (Range::Day, "usage-cell-23"),
        (Range::Week, "usage-cell-6"),
        (Range::Month, "usage-cell-29"),
        (Range::Year, "usage-cell-364"),
    ] {
        page.update(visual, |page, cx| {
            page.set_range(range, cx);
            page.chart = ChartMode::Heatmap;
            page.metric = Metric::Cache;
            cx.notify();
        });
        visual.run_until_parked();
        let first = visual.debug_bounds("usage-cell-0").unwrap();
        let end = visual.debug_bounds(last).unwrap();
        assert!(
            end.left() > first.left() || end.top() > first.top(),
            "{range:?}"
        );
        if range == Range::Month {
            let second = visual.debug_bounds("usage-cell-7").unwrap();
            let previous = visual.debug_bounds("usage-cell-22").unwrap();
            assert!((first.left() - second.left()).abs() <= px(1.));
            assert!((end.left() - previous.left()).abs() <= px(1.));
        }
        let base = visual.debug_bounds("usage-cell-2").unwrap();
        let painted = |visual: &mut VisualTestContext| {
            visual.update(|w, _| {
                let scale = w.scale_factor();
                w.painted_quads()
                    .into_iter()
                    .find(|q| {
                        q.border_style == gpui::BorderStyle::Dashed
                            && (q.bounds.center().x.0 - base.center().x.as_f32() * scale).abs()
                                <= 1.
                            && (q.bounds.center().y.0 - base.center().y.as_f32() * scale).abs()
                                <= 1.
                    })
                    .unwrap_or_else(|| panic!("missing dashed bucket at {base:?} in {range:?}"))
                    .bounds
            })
        };
        let idle = painted(visual);
        visual.simulate_mouse_move(base.center(), None, Default::default());
        visual.run_until_parked();
        let zoom = painted(visual);
        assert!(
            zoom.size.height > idle.size.height,
            "{range:?}: {idle:?} -> {zoom:?}"
        );
        visual.simulate_click(base.center(), Default::default());
        visual.run_until_parked();
        assert_eq!(visual.debug_bounds("usage-cell-2"), Some(base));
        assert_eq!(visual.debug_bounds(last), Some(end));
        assert_eq!(painted(visual), zoom);
        visual.simulate_mouse_move(point(px(0.), px(0.)), None, Default::default());
        visual.run_until_parked();
        assert_eq!(painted(visual), idle);
    }
}

#[gpui::test]
fn initial_load_fetches_selected_day_and_widens_on_demand(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("natsu-usage-range-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let now = natsu_core::time::now_ms() as i64;
    let store = database(&dir, now);
    let old = json!([
        {"id":"old-turn","role":"user","startedAt":now - 10 * 86_400_000,"durationMs":5_000,
         "turnModel":{"harness":"claude","id":"claude:opus"},
         "turnMetrics":{"inputTokens":500,"outputTokens":50,
             "timedOutputTokens":50,"timedOutputMs":5_000}}
    ]);
    let conn = rusqlite::Connection::open(dir.join("natsu.db")).unwrap();
    conn.execute(
        "INSERT INTO sessions(id,cwd,harness,model,runtime_mode,title,blocks_json,created_at,updated_at)
         VALUES('older','/repo','claude','claude:opus','default','older',?1,?2,?2)",
        rusqlite::params![old.to_string(), now - 10 * 86_400_000],
    )
    .unwrap();
    drop(conn);

    cx.update(|cx| Source::install(store.clone(), None, cx));
    let window = window(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let page = stats(&window, visual);
    let day_since = page.read_with(visual, |page, _| {
        assert_eq!(page.range, Range::Day);
        assert_eq!(page.figures.summary.total.turns, 4);
        assert_eq!(page.rows.as_ref().unwrap().len(), 4);
        let expected = stats::range_start(&chrono::Local, page.end, Range::Day);
        assert_eq!(page.loaded_since, Some(expected));
        expected
    });

    let month = visual.debug_bounds("usage-range-2").unwrap();
    visual.simulate_click(month.center(), Default::default());
    visual.run_until_parked();
    let month_since = page.read_with(visual, |page, _| {
        assert_eq!(page.range, Range::Month);
        assert_eq!(page.figures.summary.total.turns, 5);
        assert_eq!(page.rows.as_ref().unwrap().len(), 5);
        let have = page.loaded_since.unwrap();
        assert!(have < day_since);
        have
    });

    let day = visual.debug_bounds("usage-range-0").unwrap();
    visual.simulate_click(day.center(), Default::default());
    visual.run_until_parked();
    page.read_with(visual, |page, _| {
        assert_eq!(page.range, Range::Day);
        assert_eq!(page.figures.summary.total.turns, 4);
        assert_eq!(page.loaded_since, Some(month_since));
    });
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn right_click_independently_toggles_cache_savings_and_actual_cost_tiles_and_charts(
    cx: &mut TestAppContext,
) {
    let dir = std::env::temp_dir().join(format!("natsu-usage-cache-toggle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let now = natsu_core::time::now_ms() as i64;
    let path = dir.join("natsu.db");
    let store = Store::open_natsu(&path).unwrap();
    // Estimated turns with cache reads & writes so list cost, actual cost,
    // and cache savings all differ cleanly.
    let claude_key = r#"["claude","claude:opus"]"#;
    let blocks = json!([
        {"id":"u1","role":"user","startedAt":now - 3_600_000,"durationMs":10_000,
         "turnModel":{"harness":"claude","id":"claude:opus"},
         "turnMetrics":{"inputTokens":1000,"outputTokens":200,"cacheReadTokens":9000,
             "cacheWriteTokens":2000,"cacheHitPercent":75,
             "timedOutputTokens":200,"timedOutputMs":10_000}},
        {"id":"u2","role":"user","startedAt":now - 7_200_000,"durationMs":10_000,
         "turnModel":{"harness":"codex","id":"codex:gpt"},
         "turnMetrics":{"inputTokens":10000,"outputTokens":500,"cacheReadTokens":8000,
             "cacheHitPercent":80,
             "timedOutputTokens":500,"timedOutputMs":10_000}},
    ]);
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO sessions(id,cwd,harness,model,runtime_mode,title,blocks_json,created_at,updated_at)
         VALUES('s','/repo','claude','claude:opus','default','t',?1,?2,?2)",
        rusqlite::params![blocks.to_string(), now],
    )
    .unwrap();
    drop(conn);
    let store: Database = Arc::new(Mutex::new(store));
    let imported = json!({
        MODEL_RATES_KEY: format!(
            r#"{{{claude_key:?}:{{"input":"10","output":"50"}},{CODEX:?}:{{"input":"2","output":"8"}}}}"#
        )
    });
    cx.update(|cx| Source::install(store.clone(), Some(&imported), cx));
    let window = window(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let page = stats(&window, visual);

    // Default state: slot 2 is Cache hit rate, slot 3 is undiscounted Turn cost.
    page.read_with(visual, |page, _| {
        assert!(!page.cache_as_savings);
        assert!(!page.cost_as_actual);
        assert_eq!(page.visible_metrics()[2], Metric::Cache);
        assert_eq!(page.visible_metrics()[3], Metric::Cost);
        let total = page.figures.summary.total;
        assert!(total.cost().unwrap() > total.actual_cost().unwrap());
        assert!(total.cache_savings().unwrap() > 0.);
    });

    let right_click = |visual: &mut VisualTestContext, id: &'static str| {
        let at = visual.debug_bounds(id).unwrap().center();
        visual.simulate_mouse_down(at, MouseButton::Right, Default::default());
        visual.simulate_mouse_up(at, MouseButton::Right, Default::default());
        visual.run_until_parked();
    };
    let click = |visual: &mut VisualTestContext, id: &'static str| {
        let at = visual.debug_bounds(id).unwrap().center();
        visual.simulate_click(at, Default::default());
        visual.run_until_parked();
    };

    // Right-clicking slot 2 toggles only slot 2 to Cache savings; slot 3 stays undiscounted.
    right_click(visual, "usage-metric-2");
    page.read_with(visual, |page, _| {
        assert!(page.cache_as_savings);
        assert!(!page.cost_as_actual);
        assert_eq!(page.visible_metrics()[2], Metric::Savings);
        assert_eq!(page.visible_metrics()[3], Metric::Cost);
    });
    // Left-clicking slot 2 selects Metric::Savings for the chart (trend + heatmap + by-model).
    click(visual, "usage-metric-2");
    page.read_with(visual, |page, _| assert_eq!(page.metric, Metric::Savings));
    click(visual, "usage-chart-style-1");
    assert!(visual.debug_bounds("usage-heatmap").is_some());
    click(visual, "usage-grouping-1");
    assert!(visual.debug_bounds("usage-trend").is_some());
    click(visual, "usage-grouping-0");

    // Right-clicking slot 2 while selected flips both the tile and active chart back to Cache.
    right_click(visual, "usage-metric-2");
    page.read_with(visual, |page, _| {
        assert!(!page.cache_as_savings);
        assert_eq!(page.metric, Metric::Cache);
    });

    // Right-clicking slot 3 independently toggles slot 3 to Actual cost while slot 2 stays Cache.
    click(visual, "usage-metric-3");
    page.read_with(visual, |page, _| assert_eq!(page.metric, Metric::Cost));
    right_click(visual, "usage-metric-3");
    page.read_with(visual, |page, _| {
        assert!(!page.cache_as_savings);
        assert!(page.cost_as_actual);
        assert_eq!(page.metric, Metric::ActualCost);
        assert_eq!(page.visible_metrics()[2], Metric::Cache);
        assert_eq!(page.visible_metrics()[3], Metric::ActualCost);
    });

    // Opening the rate editor exposes cache read/write fields and persists overrides.
    click(visual, "usage-rates-toggle");
    page.read_with(visual, |page, _| {
        assert!(page.rates_open);
        assert!(
            page.fields
                .contains_key(&(claude_key.to_owned(), RateField::CacheRead))
        );
        assert!(
            page.fields
                .contains_key(&(claude_key.to_owned(), RateField::CacheWrite))
        );
    });
    page.update(visual, |page, cx| {
        page.update_rate(claude_key, RateField::CacheRead, "0.5".into(), cx);
        page.update_rate(claude_key, RateField::CacheWrite, "20".into(), cx);
    });
    visual.run_until_parked();
    let saved = store
        .lock()
        .unwrap()
        .setting(MODEL_RATES_KEY)
        .unwrap()
        .unwrap();
    let parsed = Rates::parse(&saved);
    assert_eq!(parsed.get(claude_key).unwrap().cache_read, "0.5");
    assert_eq!(parsed.get(claude_key).unwrap().cache_write, "20");

    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}
