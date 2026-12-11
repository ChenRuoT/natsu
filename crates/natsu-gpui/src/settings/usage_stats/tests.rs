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
                "cacheHitPercent":33,"costUsd":0.25}})
    };
    let blocks = json!([
        claude("u1", 3_600_000, 10),
        {"id":"a1","role":"assistant","text":"answer"},
        claude("u2", 3_000_000, 20),
        claude("u3", 2_400_000, 40),
        {"id":"u4","role":"user","startedAt":now - 7_200_000,"durationMs":5_000,
            "turnModel":{"harness":"codex","id":"codex:gpt"},
            "turnMetrics":{"inputTokens":3000,"outputTokens":100}},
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
                    size(px(1200.), px(900.)),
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

    // Picking a model emphasises it; the provider filter narrows the figures.
    let row = visual.debug_bounds("usage-model-0").unwrap();
    visual.simulate_click(row.center(), Default::default());
    visual.run_until_parked();
    page.read_with(visual, |page, _| {
        assert_eq!(page.emphasis(), Some(r#"["claude","claude:opus"]"#))
    });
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
        page.update_rate(CODEX, true, "1".into(), cx);
        page.update_rate(CODEX, true, "4".into(), cx);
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
}
