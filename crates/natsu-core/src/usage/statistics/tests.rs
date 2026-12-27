//! Ported from usageStatistics.test.ts, plus the rate and format behaviour
//! the native page relies on.
use super::*;
use crate::i18n::Locale;
use chrono::{FixedOffset, NaiveDate, Utc};

const HOUR_MS: i64 = 3_600_000;

fn turn() -> UsageTurn {
    UsageTurn {
        id: Some("a".into()),
        at: 10,
        provider: "codex".into(),
        model: Some("m".into()),
        metrics: Metrics {
            input_tokens: Some(100.),
            cache_read_tokens: Some(30.),
            output_tokens: Some(10.),
            cache_hit_percent: Some(30.),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn with(id: &str, change: impl FnOnce(&mut UsageTurn)) -> UsageTurn {
    let mut row = turn();
    row.id = Some(id.into());
    change(&mut row);
    row
}

fn metrics(input: f64) -> Metrics {
    Metrics {
        input_tokens: Some(input),
        ..Default::default()
    }
}

#[test]
fn weights_reported_cache_reads_and_counts_shared_fork_history_once() {
    let rows = vec![
        turn(),
        turn(),
        with("b", |r| {
            r.provider = "claude".into();
            r.metrics = Metrics {
                input_tokens: Some(50.),
                cache_read_tokens: Some(30.),
                cache_write_tokens: Some(20.),
                cache_hit_percent: Some(30.),
                ..Default::default()
            };
        }),
        with("c", |r| r.metrics = metrics(500.)),
        with("old", |r| r.at = 1),
    ];
    let total = summarize(&Utc, &rows, 86_400_005, Range::Day, &Rates::default()).total;
    assert_eq!(total.input, 700.);
    assert_eq!(total.output, 10.);
    assert_eq!(total.turns, 3);
    assert_eq!(total.eligible, 200.);
    assert_eq!(total.reads, 60.);
    assert_eq!(total.priced, 0);
}

#[test]
fn uses_an_explicit_zero_cost_before_an_estimate_and_prices_only_complete_rates() {
    let rows = vec![turn(), with("b", |r| r.metrics.cost_usd = Some(0.))];
    let key = model_key("codex", Some("m"));
    assert_eq!(key, r#"["codex","m"]"#);
    let rates = Rates::parse(&format!(r#"{{{key:?}: {{"input":"1","output":"10"}}}}"#));
    let total = summarize(&Utc, &rows, 86_400_000, Range::Day, &rates).total;
    assert!((total.estimated - 0.0002).abs() < 1e-12);
    assert_eq!(total.reported, 0.);
    assert_eq!(total.priced, 2);
    assert_eq!(total.priced_output, 20.);
    let mut partial = Rates::default();
    partial.set(&key, RateField::Output, "10".into());
    assert_eq!(
        summarize(&Utc, &rows, 86_400_000, Range::Day, &partial)
            .total
            .priced,
        1
    );
    for bad in ["-1", "abc", " ", "NaN", "Infinity"] {
        let mut rates = Rates::default();
        rates.set(&key, RateField::Input, bad.into());
        rates.set(&key, RateField::Output, "10".into());
        assert_eq!(
            summarize(&Utc, &rows, 86_400_000, Range::Day, &rates)
                .total
                .priced,
            1,
            "{bad:?} is not a rate"
        );
    }
    // A turn without a recorded model is never estimated.
    let unnamed = vec![with("u", |r| r.model = None)];
    let mut rates = Rates::default();
    rates.set(&model_key("codex", None), RateField::Input, "1".into());
    rates.set(&model_key("codex", None), RateField::Output, "1".into());
    assert_eq!(
        summarize(&Utc, &unnamed, 86_400_000, Range::Day, &rates)
            .total
            .priced,
        0
    );
}

#[test]
fn uses_the_same_weighted_cache_denominator_and_known_costs_in_each_chart_bucket() {
    let rows = vec![
        turn(),
        with("b", |r| {
            r.metrics = Metrics {
                input_tokens: Some(900.),
                cache_read_tokens: Some(0.),
                cache_hit_percent: Some(0.),
                cost_usd: Some(0.05),
                ..Default::default()
            }
        }),
    ];
    let summary = summarize(&Utc, &rows, 86_400_000, Range::Day, &Rates::default());
    let bucket = summary.activity.get(&0);
    assert_eq!(bucket_value(bucket, Metric::Cache), Some(3.));
    assert_eq!(bucket_value(bucket, Metric::Input), Some(1000.));
    assert_eq!(bucket_value(bucket, Metric::Output), Some(10.));
    assert_eq!(bucket_value(bucket, Metric::Cost), Some(0.05));
    assert_eq!(bucket_value(None, Metric::Cache), None);
    assert_eq!(bucket_value(None, Metric::Cost), Some(0.));
    let unpriced = summarize(&Utc, &[turn()], 86_400_000, Range::Day, &Rates::default());
    assert_eq!(bucket_value(unpriced.activity.get(&0), Metric::Cost), None);
}

fn local(tz: &FixedOffset, y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
    tz.from_local_datetime(
        &NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, min, 0)
            .unwrap(),
    )
    .unwrap()
    .timestamp_millis()
}

#[test]
fn uses_24_elapsed_hours_and_includes_both_window_endpoints() {
    let tz = FixedOffset::east_opt(8 * 3600).unwrap();
    let end = local(&tz, 2026, 1, 1, 15, 30);
    let start = range_start(&tz, end, Range::Day);
    assert_eq!(end - start, 24 * HOUR_MS);
    let buckets = activity_buckets(&tz, start, Range::Day);
    assert_eq!(buckets.len(), 24);
    let rows: Vec<_> = [-1, 0, HOUR_MS, 24 * HOUR_MS, 24 * HOUR_MS + 1]
        .into_iter()
        .map(|offset| with("a", |r| r.at = start + offset))
        // Each row is its own turn.
        .enumerate()
        .map(|(i, mut r)| {
            r.id = Some(i.to_string());
            r
        })
        .collect();
    let keys: Vec<_> = summarize(&tz, &rows, end, Range::Day, &Rates::default())
        .activity
        .into_keys()
        .collect();
    assert_eq!(keys, vec![buckets[0], buckets[1], buckets[23]]);
}

#[test]
fn includes_today_and_exactly_the_range_of_calendar_dates() {
    for tz in [
        FixedOffset::east_opt(0).unwrap(),
        FixedOffset::east_opt(8 * 3600).unwrap(),
        FixedOffset::west_opt(5 * 3600).unwrap(),
    ] {
        for (range, count) in [(Range::Week, 7), (Range::Month, 30), (Range::Year, 365)] {
            let end = local(&tz, 2024, 3, 1, 15, 0);
            let start = range_start(&tz, end, range);
            let buckets = activity_buckets(&tz, start, range);
            assert_eq!(buckets.len(), count);
            let first = NaiveDate::from_ymd_opt(2024, 3, 1).unwrap()
                - chrono::Duration::days(count as i64 - 1);
            assert_eq!(
                start,
                local(&tz, first.year(), first.month(), first.day(), 0, 0)
            );
            assert_eq!(buckets[count - 1], local(&tz, 2024, 3, 1, 0, 0));
            let rows: Vec<_> = [start - 1, start, end, end + 1]
                .into_iter()
                .enumerate()
                .map(|(i, at)| with(&i.to_string(), |r| r.at = at))
                .collect();
            let keys: Vec<_> = summarize(&tz, &rows, end, range, &Rates::default())
                .activity
                .into_keys()
                .collect();
            assert_eq!(keys, vec![buckets[0], buckets[count - 1]], "{range:?}");
        }
    }
}

use chrono::Datelike;

#[test]
fn measures_speed_and_expense_per_unit_of_output_whatever_the_turn_size() {
    let sized = |id: &str, scale: f64, seconds: f64| {
        with(id, |r| {
            r.metrics = Metrics {
                input_tokens: Some(400. * scale),
                output_tokens: Some(10. * scale),
                cost_usd: Some(0.002 * scale),
                timed_output_tokens: Some(10. * scale),
                timed_output_ms: Some(seconds * 1000.),
                ..Default::default()
            };
        })
    };
    let summary = summarize(
        &Utc,
        &[
            sized("small", 1., 1.),
            sized("large", 100., 50.),
            sized("slow", 10., 20.),
            // Neither an untimed turn nor one without output has a speed.
            {
                let mut r = sized("untimed", 1., 1.);
                r.metrics.timed_output_ms = None;
                r
            },
            with("silent", |r| r.metrics = metrics(5.)),
        ],
        86_400_000,
        Range::Day,
        &Rates::default(),
    );
    let efficiency = model_efficiency(&summary);
    assert_eq!(efficiency.len(), 1);
    let e = &efficiency[0];
    assert_eq!(e.key, r#"["codex","m"]"#);
    assert_eq!((e.provider.as_str(), e.model.as_str()), ("codex", "m"));
    assert_eq!(e.turns, 3);
    assert_eq!((e.speed, e.speed_low, e.speed_high), (10., 7.5, 15.));
    assert!((e.cost.unwrap() - 0.2).abs() < 1e-12);
    assert!((e.load.unwrap() - (400. * 112. + 5.) / (10. * 112.)).abs() < 1e-12);
    let unnamed = summarize(
        &Utc,
        &[with("x", |r| r.model = None)],
        86_400_000,
        Range::Day,
        &Rates::default(),
    );
    assert!(model_efficiency(&unnamed).is_empty());
}

fn efficiency(name: &str, speed: f64, cost: Option<f64>, turns: usize) -> ModelEfficiency {
    ModelEfficiency {
        key: name.into(),
        provider: "p".into(),
        model: name.into(),
        turns,
        speed,
        speed_low: speed,
        speed_high: speed,
        cost,
        actual_cost: cost,
        load: Some(100.),
    }
}

#[test]
fn ranks_a_model_as_beaten_only_by_a_clear_lead_on_speed_or_expense() {
    let points = efficiency_frontier(
        &[
            efficiency("quick", 40., Some(0.4), 10),
            efficiency("lean", 20., Some(0.1), 10),
            efficiency("beaten", 15., Some(0.3), 10),
            efficiency("close", 38., Some(0.42), 10),
            efficiency("sparse", 90., Some(0.01), 2),
            efficiency("unpriced", 50., None, 10),
        ],
        Expense::Cost,
    );
    let summary: Vec<_> = points
        .iter()
        .map(|p| {
            (
                p.point.model.as_str(),
                p.status,
                p.rival.as_ref().map(|r| r.model.as_str()),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            ("sparse", Status::Sparse, None),
            ("lean", Status::Frontier, None),
            ("beaten", Status::Beaten, Some("lean")),
            ("quick", Status::Frontier, None),
            ("close", Status::Near, Some("quick")),
        ]
    );
    assert_eq!(points[2].rival_expense(Expense::Cost), Some(0.1));
    // Every model reads the same input per output, so only speed separates them.
    let frontier: Vec<_> = efficiency_frontier(
        &[
            efficiency("a", 20., None, 10),
            efficiency("b", 30., None, 10),
        ],
        Expense::Load,
    )
    .into_iter()
    .filter(|p| p.status == Status::Frontier)
    .map(|p| p.point.model)
    .collect();
    assert_eq!(frontier, vec!["b"]);
}

#[test]
fn builds_round_axis_ticks_that_cover_the_data() {
    assert_eq!(
        linear_scale(0., 103_365_472., 3).ticks,
        vec![0., 5e7, 1e8, 1.5e8]
    );
    assert_eq!(
        linear_scale(16.2, 33.9, 4).ticks,
        vec![15., 20., 25., 30., 35.]
    );
    assert!(linear_scale(0., 0., 4).ticks.len() > 1);
    let log = log_scale(0.012, 0.9);
    assert_eq!(log.ticks, vec![0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.]);
    assert_eq!(log.at(0.01), 0.);
    assert!((log.at(1.) - 1.).abs() < 1e-9);
    assert_eq!(
        positive_scale(100., 500.).ticks,
        vec![100., 200., 300., 400., 500.]
    );
    assert_eq!(
        positive_scale(2., 300.).ticks,
        vec![2., 5., 10., 20., 50., 100., 200., 500.]
    );
}

#[test]
fn rates_round_trip_the_desktop_shape_and_ignore_bad_text() {
    let raw = r#"{"[\"claude\",\"claude:opus\"]":{"input":"15","output":"75"},"[\"codex\",\"codex:gpt\"]":{"input":"2","output":"8","cacheRead":"0.2","cacheWrite":"2"},"bad":3,"half":{"input":2}}"#;
    let rates = Rates::parse(raw);
    assert_eq!(
        rates.get(r#"["claude","claude:opus"]"#),
        Some(&Rate {
            input: "15".into(),
            output: "75".into(),
            cache_read: String::new(),
            cache_write: String::new(),
        })
    );
    assert_eq!(
        rates.get(r#"["codex","codex:gpt"]"#),
        Some(&Rate {
            input: "2".into(),
            output: "8".into(),
            cache_read: "0.2".into(),
            cache_write: "2".into(),
        })
    );
    assert!(rates.get("bad").is_none());
    assert_eq!(rates.get("half"), Some(&Rate::default()));
    let serialized = rates.to_json();
    let parsed: serde_json::Value = serde_json::from_str(&serialized).unwrap();
    assert!(parsed[r#"["claude","claude:opus"]"#]
        .get("cacheRead")
        .is_none());
    assert_eq!(
        parsed[r#"["codex","codex:gpt"]"#]["cacheRead"],
        serde_json::json!("0.2")
    );
    let again = Rates::parse(&serialized);
    assert_eq!(again, rates);
    for unreadable in ["", "not json", "[]", "null", "3"] {
        assert_eq!(Rates::parse(unreadable), Rates::default());
    }
}

#[test]
fn computes_cache_adjusted_actual_cost_and_savings_with_provider_defaults_and_overrides() {
    let claude_key = model_key("claude", Some("claude:opus"));
    let codex_key = model_key("codex", Some("codex:gpt"));
    let mut rates = Rates::default();
    rates.set(&claude_key, RateField::Input, "10".into());
    rates.set(&claude_key, RateField::Output, "50".into());
    rates.set(&codex_key, RateField::Input, "2".into());
    rates.set(&codex_key, RateField::Output, "8".into());
    let blank = |provider, model, field| rates.inherited(provider, model, None, field);
    assert_eq!(
        blank("claude", "claude:opus", RateField::CacheRead),
        Some(0.5)
    );
    assert_eq!(
        blank("claude", "claude:opus", RateField::CacheWrite),
        Some(20.)
    );
    assert_eq!(blank("codex", "codex:gpt", RateField::CacheRead), Some(0.1));
    let rows = vec![
        // Claude: fresh=1000, read=9000, write=2000, output=100 -> total input = 12000.
        // List = (12000 * 10 + 100 * 50) / 1e6 = 0.125
        // Actual = (1000 * 10 + 9000 * 0.5 + 2000 * 20 + 100 * 50) / 1e6 = 0.0595
        // Savings = 0.125 - 0.0595 = 0.0655
        with("c1", |r| {
            r.provider = "claude".into();
            r.model = Some("claude:opus".into());
            r.metrics = Metrics {
                input_tokens: Some(1000.),
                cache_read_tokens: Some(9000.),
                cache_write_tokens: Some(2000.),
                output_tokens: Some(100.),
                cache_hit_percent: Some(75.),
                timed_output_tokens: Some(100.),
                timed_output_ms: Some(1000.),
                ..Default::default()
            };
        }),
        // Codex: inputTokens (10000) ALREADY includes cacheReadTokens (8000) -> fresh=2000.
        // List = (10000 * 2 + 500 * 8) / 1e6 = 0.024
        // Actual = (2000 * 2 + 8000 * 0.1 + 500 * 8) / 1e6 = 0.0088
        // Savings = 0.024 - 0.0088 = 0.0152
        with("x1", |r| {
            r.provider = "codex".into();
            r.model = Some("codex:gpt".into());
            r.metrics = Metrics {
                input_tokens: Some(10000.),
                cache_read_tokens: Some(8000.),
                output_tokens: Some(500.),
                cache_hit_percent: Some(80.),
                timed_output_tokens: Some(500.),
                timed_output_ms: Some(1000.),
                ..Default::default()
            };
        }),
    ];
    let summary = summarize(&Utc, &rows, 86_400_000, Range::Day, &rates);
    let claude = summary.model(&claude_key).unwrap().totals;
    assert!((claude.cost().unwrap() - 0.125).abs() < 1e-12);
    assert!((claude.actual_cost().unwrap() - 0.0595).abs() < 1e-12);
    assert!((claude.cache_savings().unwrap() - 0.0655).abs() < 1e-12);
    let codex = summary.model(&codex_key).unwrap().totals;
    assert!((codex.cost().unwrap() - 0.024).abs() < 1e-12);
    assert!((codex.actual_cost().unwrap() - 0.0088).abs() < 1e-12);
    assert!((codex.cache_savings().unwrap() - 0.0152).abs() < 1e-12);
    assert!(
        (summary.total.cost().unwrap()
            - summary.total.actual_cost().unwrap()
            - summary.total.cache_savings().unwrap())
        .abs()
            < 1e-12
    );
    let bucket = summary.activity.get(&0);
    assert!((bucket_value(bucket, Metric::Savings).unwrap() - 0.0807).abs() < 1e-12);
    assert!((bucket_value(bucket, Metric::ActualCost).unwrap() - 0.0683).abs() < 1e-12);
    assert_eq!(bucket_value(None, Metric::Savings), Some(0.));
    assert_eq!(bucket_value(None, Metric::ActualCost), Some(0.));

    // Overriding cache read/write rates replaces the provider default immediately.
    rates.set(&claude_key, RateField::CacheRead, "1".into());
    rates.set(&claude_key, RateField::CacheWrite, "12.5".into());
    let overridden = summarize(&Utc, &rows, 86_400_000, Range::Day, &rates);
    let claude_over = overridden.model(&claude_key).unwrap().totals;
    // Actual = (1000 * 10 + 9000 * 1 + 2000 * 12.5 + 100 * 50) / 1e6 = 0.049
    assert!((claude_over.cost().unwrap() - 0.125).abs() < 1e-12);
    assert!((claude_over.actual_cost().unwrap() - 0.049).abs() < 1e-12);
    assert!((claude_over.cache_savings().unwrap() - 0.076).abs() < 1e-12);

    // Efficiency frontier switches cost axis when actual_cost is enabled.
    let eff = model_efficiency(&summary);
    let list_frontier = efficiency_frontier_for(&eff, Expense::Cost, false);
    let actual_frontier = efficiency_frontier_for(&eff, Expense::Cost, true);
    let claude_list = list_frontier
        .iter()
        .find(|p| p.point.key == claude_key)
        .unwrap();
    let claude_actual = actual_frontier
        .iter()
        .find(|p| p.point.key == claude_key)
        .unwrap();
    assert!((claude_list.expense - 1.25).abs() < 1e-12);
    assert!((claude_actual.expense - 0.595).abs() < 1e-12);
}

fn claude_turn(id: &str, model: &str) -> UsageTurn {
    with(id, |r| {
        r.provider = "claude".into();
        r.model = Some(model.into());
        r.alias = Some("claude:opus".into());
        r.metrics = Metrics {
            input_tokens: Some(1e6),
            output_tokens: Some(1e6),
            cache_read_tokens: Some(1e6),
            cache_write_tokens: Some(1e6),
            ..Default::default()
        };
    })
}

#[test]
fn versions_behind_one_alias_are_separate_rows_priced_by_its_saved_rates() {
    let rows = vec![
        claude_turn("1", "claude:claude-opus-5-5"),
        claude_turn("2", "claude:claude-opus-5-6"),
        claude_turn("3", "claude:opus"),
    ];
    let saved = r#"{"[\"claude\",\"claude:opus\"]":{"input":"4.00","output":"20.00"}}"#;
    let mut rates = Rates::parse(saved);
    // Actual cost by model; the list price of each is 3 * input + output.
    let check = |rates: &Rates, wanted: [(&str, f64, f64); 3]| {
        let models = summarize(&Utc, &rows, 86_400_000, Range::Day, rates).models;
        assert_eq!(models.len(), 3);
        for (found, (model, actual, list)) in models.iter().zip(wanted) {
            assert_eq!(found.model.as_deref(), Some(model));
            let totals = &found.totals;
            assert!((totals.actual_estimated - actual).abs() < 1e-9, "{model}");
            assert!((totals.estimated - list).abs() < 1e-9, "{model}");
        }
    };
    // 4 input + 20 output + 0.2 cache read + 8 cache write.
    check(
        &rates,
        [
            ("claude:claude-opus-5-5", 32.2, 32.),
            ("claude:claude-opus-5-6", 32.2, 32.),
            ("claude:opus", 32.2, 32.),
        ],
    );
    // A version's own rates win field by field; its cache follows its input,
    // also while the typed cache rate cannot be read.
    let key = model_key("claude", Some("claude:claude-opus-5-6"));
    rates.set(&key, RateField::Input, "8".into());
    rates.set(&key, RateField::CacheRead, "x".into());
    rates.set(&key, RateField::CacheWrite, "10".into());
    check(
        &rates,
        [
            ("claude:claude-opus-5-5", 32.2, 32.),
            ("claude:claude-opus-5-6", 38.4, 44.),
            ("claude:opus", 32.2, 32.),
        ],
    );
}

#[test]
fn turns_read_leniently_from_the_store_projection() {
    let row = serde_json::json!({
        "id": null, "at": 12.0, "provider": "claude", "model": null,
        "metrics": {"inputTokens": 3, "outputTokens": "7", "costUsd": 0, "timedOutputMs": "x"}
    });
    let turn = UsageTurn::from_json(&row).unwrap();
    assert_eq!(turn.id, None);
    assert_eq!(turn.at, 12);
    assert_eq!(turn.metrics.timed_output_ms, None);
    assert_eq!(turn.metrics.input_tokens, Some(3.));
    assert_eq!(turn.metrics.output_tokens, None);
    assert_eq!(turn.metrics.cost_usd, Some(0.));
    assert!(UsageTurn::from_json(&serde_json::json!({"provider":"claude"})).is_none());
}

#[test]
fn ranked_models_put_the_most_tokens_first() {
    let rows = vec![
        with("1", |r| r.model = Some("small".into())),
        with("2", |r| {
            r.model = Some("big".into());
            r.metrics = metrics(10_000.);
        }),
    ];
    let summary = summarize(&Utc, &rows, 86_400_000, Range::Day, &Rates::default());
    let names: Vec<_> = summary
        .ranked()
        .iter()
        .map(|m| m.model.clone().unwrap())
        .collect();
    assert_eq!(names, vec!["big", "small"]);
    assert_eq!(summary.models[0].model.as_deref(), Some("small"));
    assert!(summary.model(r#"["codex","big"]"#).is_some());
}

#[test]
fn numbers_read_like_intl_in_english_and_chinese() {
    let en = Format::new(Locale::En);
    let zh = Format::new(Locale::ZhCn);
    for (value, english, chinese) in [
        (0., "0", "0"),
        (999., "999", "999"),
        (999.94, "999.9", "999.9"),
        (999.96, "1K", "1000"),
        (1_234., "1.2K", "1234"),
        (12_345., "12.3K", "1.2万"),
        (99_999., "100K", "10万"),
        (999_940., "999.9K", "100万"),
        (999_960., "1M", "100万"),
        (123_456_789., "123.5M", "1.2亿"),
        (2.5e9, "2.5B", "25亿"),
        (1e12, "1T", "1万亿"),
    ] {
        assert_eq!(en.compact(value), english, "{value}");
        assert_eq!(zh.compact(value), chinese, "{value}");
    }
    assert_eq!(en.number(1234.56), "1,234.6");
    assert_eq!(en.number(2.), "2");
    assert_eq!(en.speed(12.), "12.0");
    assert_eq!(en.speed(1234.56), "1,234.6");
    assert_eq!(en.ratio(1.234), "1.2");
    assert_eq!(en.ratio(12.5), "13");
    assert_eq!(en.ratio(123.), "120");
    assert_eq!(en.percent(45.25), "45.3%");
    assert_eq!(en.percent(100.), "100%");
    assert_eq!(en.money(1234.5), "$1,234.50");
    assert_eq!(en.money(0.), "$0.00");
    assert_eq!(en.money(0.01234), "$0.012");
    assert_eq!(en.money(0.0996), "$0.1");
    assert_eq!(en.money(-0.0375), "-$0.038");
    assert_eq!(en.money(-2.5), "-$2.50");
    assert_eq!(en.usd_fine(0.2), "$0.2");
    assert_eq!(en.usd_fine(-0.2), "-$0.2");
    assert_eq!(en.usd_axis(10.), "$10");
    assert_eq!(en.usd_axis(-10.), "-$10");
    assert_eq!(en.usd_axis(0.000123), "$0.000123");
    assert_eq!(en.usd_axis(1.5), "$1.5");
    assert_eq!(en.rate(1.5), "1.5");
    assert_eq!(en.rate(18.75), "18.75");
    assert_eq!(en.rate(2.0), "2");
}

#[test]
fn dates_read_like_intl_in_english_and_chinese() {
    let en = Format::new(Locale::En);
    let zh = Format::new(Locale::ZhCn);
    let at = NaiveDate::from_ymd_opt(2026, 12, 6)
        .unwrap()
        .and_hms_opt(9, 5, 0)
        .unwrap();
    assert_eq!(en.date(at), "Dec 6, 2026");
    assert_eq!(zh.date(at), "2026年12月6日");
    assert_eq!(en.day(at), "12/6");
    assert_eq!(zh.day(at), "12/6");
    assert_eq!(en.month(at), "Dec");
    assert_eq!(zh.month(at), "12月");
    assert_eq!(en.weekday(at), "Sun");
    assert_eq!(zh.weekday(at), "周日");
    assert_eq!(en.clock(at), "09:05");
}

#[test]
fn subagents_add_tokens_and_cost_to_their_model_but_no_turn() {
    let used = |model: &str| {
        with("c", |r| {
            r.provider = "claude".into();
            r.model = Some(model.into());
            r.alias = claude_alias(model);
            r.subagent = true;
            r.metrics = Metrics {
                input_tokens: Some(100.),
                cache_read_tokens: Some(700.),
                cache_write_tokens: Some(200.),
                output_tokens: Some(50.),
                ..Default::default()
            };
        })
    };
    let main = with("c", |r| {
        r.provider = "claude".into();
        r.model = Some("claude:claude-opus-5-5".into());
        r.metrics.cost_usd = Some(1.);
        r.metrics.timed_output_tokens = Some(10.);
        r.metrics.timed_output_ms = Some(2000.);
    });
    let rows = vec![
        main.clone(),
        used("claude:claude-haiku-5-5"),
        used("claude:claude-opus-5-5"),
        // A fork of the chat repeats the turn and its subagents.
        main,
        used("claude:claude-haiku-5-5"),
        used("claude:claude-opus-5-5"),
    ];
    let mut rates = Rates::default();
    let haiku = model_key("claude", Some("claude:haiku"));
    rates.set(&haiku, RateField::Input, "1".into());
    rates.set(&haiku, RateField::Output, "5".into());
    let summary = summarize(&Utc, &rows, 86_400_005, Range::Day, &rates);
    let total = summary.total;
    assert_eq!((total.turns, total.priced), (1, 1));
    assert_eq!((total.input, total.output), (2130., 110.));
    assert_eq!(total.subagents, 2100.);
    let key = model_key("claude", Some("claude:claude-haiku-5-5"));
    let model = summary.model(&key).unwrap();
    assert_eq!((model.totals.turns, model.totals.priced), (0, 0));
    assert!(model.speeds.is_empty());
    // (1000 * 1 + 50 * 5) / 1e6
    assert!((model.totals.cost().unwrap() - 0.00125).abs() < 1e-12);
    // Five-minute cache writes: (100 + 700 * 0.1 + 200 * 1.25 + 50 * 5) / 1e6
    assert!((model.totals.actual_cost().unwrap() - 0.00067).abs() < 1e-12);
    // Without a rate for Opus only the reported cost of its turn counts.
    let key = model_key("claude", Some("claude:claude-opus-5-5"));
    let opus = summary.model(&key).unwrap();
    assert_eq!((opus.totals.turns, opus.speeds.len()), (1, 1));
    assert_eq!(opus.totals.cost(), Some(1.));
}
