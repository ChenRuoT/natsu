//! Persistent quota usage samples kept in the native sidecar (`native_db()`)
//! so the shared desktop schema (`natsu.db`) stays untouched and older GPUI
//! binaries remain compatible without bumping `PRAGMA user_version`.
use super::{shared::has_table, Store};
use crate::usage::{
    forecast::{MIN_EWMA_SAMPLES, MIN_PERCENT_DELTA},
    QuotaSample, QuotaSampleKey, QuotaSampleRecord,
};
use rusqlite::{params, Connection};
use std::collections::HashMap;

/// Minimum interval between identical samples (unchanged percent & reset time).
pub const MIN_UNCHANGED_SAMPLE_INTERVAL_MS: i64 = 5 * 60_000;
/// Retain up to 45 days so 30-day monthly windows always keep a full history.
pub const MAX_SAMPLE_AGE_MS: i64 = 45 * 24 * 60 * 60_000;
/// Hard cap on stored samples per logical window series.
pub const MAX_SAMPLES_PER_WINDOW: usize = 500;
/// APIs occasionally round `resets_at` by a second or two; match within 60 s.
pub const CYCLE_MATCH_TOLERANCE_MS: i64 = 60_000;
/// Readings kept of a stretch where usage stood still: the first two and the
/// last, which moves on. Its middle says nothing more, and would push the start
/// of a long window out of `MAX_SAMPLES_PER_WINDOW`. As many as the EWMA needs,
/// so a forecast comes out the same.
const LEVEL_SAMPLES: usize = MIN_EWMA_SAMPLES;

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS quota_samples (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    provider TEXT NOT NULL,
    account_id TEXT NOT NULL,
    billing TEXT NOT NULL DEFAULT '',
    window_id TEXT NOT NULL,
    scope TEXT NOT NULL DEFAULT '',
    label TEXT NOT NULL DEFAULT '',
    minutes INTEGER NOT NULL,
    resets_at INTEGER,
    used_percent REAL NOT NULL,
    recorded_at INTEGER NOT NULL
  );
  CREATE INDEX IF NOT EXISTS quota_samples_window_time
    ON quota_samples(provider, account_id, billing, window_id, recorded_at);
  CREATE INDEX IF NOT EXISTS quota_samples_recorded_at
    ON quota_samples(recorded_at);";

#[derive(Clone, Copy)]
struct LatestRow {
    id: i64,
    recorded_at: i64,
    used_percent: f64,
    resets_at: Option<i64>,
}

fn same_reset(a: Option<i64>, b: Option<i64>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

fn near_reset(a: Option<i64>, b: Option<i64>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.saturating_sub(y).abs() <= CYCLE_MATCH_TOLERANCE_MS,
        _ => false,
    }
}

fn sql<T>(result: rusqlite::Result<T>) -> Result<T, String> {
    result.map_err(|e| e.to_string())
}

impl Store {
    fn is_read_only(&self) -> bool {
        self.shared
            .as_ref()
            .is_some_and(super::shared::Shared::is_read_only)
    }

    fn quota_samples_db(&self, create: bool) -> Result<Option<&Connection>, String> {
        let Some(conn) = self.native_db() else {
            return Ok(None);
        };
        if create {
            if self.is_read_only() {
                return Ok(None);
            }
            sql(conn.execute_batch(SCHEMA))?;
            Ok(Some(conn))
        } else if has_table(conn, "quota_samples")? {
            Ok(Some(conn))
        } else {
            Ok(None)
        }
    }

    /// Record a batch of quota window observations with throttling, duplicate
    /// timestamp collapsing, age pruning, and per-window count capping.
    /// Returns the number of rows inserted or updated.
    pub fn record_quota_samples(&self, samples: &[QuotaSampleRecord]) -> Result<usize, String> {
        if samples.is_empty() {
            return Ok(0);
        }
        let Some(conn) = self.quota_samples_db(true)? else {
            return Ok(0);
        };
        let tx = sql(conn.unchecked_transaction())?;
        let mut changed = 0usize;
        let mut max_recorded_at = 0i64;
        let mut touched_keys: Vec<&QuotaSampleKey> = Vec::new();

        for sample in samples {
            if sample.minutes == 0
                || sample.recorded_at <= 0
                || !sample.used_percent.is_finite()
                || sample.key.provider.trim().is_empty()
                || sample.key.account_id.trim().is_empty()
                || sample.key.window_id.trim().is_empty()
            {
                continue;
            }
            let used = sample.used_percent.clamp(0.0, 100.0);
            if sample.recorded_at > max_recorded_at {
                max_recorded_at = sample.recorded_at;
            }

            // Newest first.
            let recent: Vec<LatestRow> = {
                let mut stmt = sql(tx.prepare(
                    "SELECT id, recorded_at, used_percent, resets_at
                     FROM quota_samples
                     WHERE provider = ?1 AND account_id = ?2 AND billing = ?3 AND window_id = ?4
                     ORDER BY recorded_at DESC, id DESC
                     LIMIT ?5",
                ))?;
                let rows = sql(stmt.query_map(
                    params![
                        sample.key.provider,
                        sample.key.account_id,
                        sample.key.billing,
                        sample.key.window_id,
                        LEVEL_SAMPLES as i64
                    ],
                    |row| {
                        Ok(LatestRow {
                            id: row.get(0)?,
                            recorded_at: row.get(1)?,
                            used_percent: row.get(2)?,
                            resets_at: row.get(3)?,
                        })
                    },
                ))?;
                let rows: rusqlite::Result<_> = rows.collect();
                sql(rows)?
            };

            if let Some(last) = recent.first().copied() {
                if sample.recorded_at < last.recorded_at {
                    // Out-of-order / stale replay: ignore cleanly.
                    continue;
                }
                let unchanged_value = (used - last.used_percent).abs() < MIN_PERCENT_DELTA
                    && same_reset(sample.resets_at, last.resets_at);
                if sample.recorded_at == last.recorded_at {
                    if unchanged_value {
                        continue;
                    }
                    // Same millisecond with updated reading: replace in place so
                    // the time series never carries conflicting values at one ts.
                    sql(tx.execute(
                        "UPDATE quota_samples
                         SET scope = ?2, label = ?3, minutes = ?4, resets_at = ?5, used_percent = ?6
                         WHERE id = ?1",
                        params![
                            last.id,
                            sample.scope,
                            sample.label,
                            sample.minutes.min(i64::MAX as u64) as i64,
                            sample.resets_at,
                            used
                        ],
                    ))?;
                    changed += 1;
                    continue;
                }
                if unchanged_value
                    && sample.recorded_at.saturating_sub(last.recorded_at)
                        < MIN_UNCHANGED_SAMPLE_INTERVAL_MS
                {
                    continue;
                }
                let level = recent.len() == LEVEL_SAMPLES
                    && recent.iter().all(|row| {
                        (used - row.used_percent).abs() < MIN_PERCENT_DELTA
                            && near_reset(sample.resets_at, row.resets_at)
                    });
                if level {
                    sql(tx.execute(
                        "UPDATE quota_samples
                         SET recorded_at = ?2, used_percent = ?3, resets_at = ?4
                         WHERE id = ?1",
                        params![last.id, sample.recorded_at, used, sample.resets_at],
                    ))?;
                    changed += 1;
                    continue;
                }
            }

            sql(tx.execute(
                "INSERT INTO quota_samples(
                    provider, account_id, billing, window_id, scope, label,
                    minutes, resets_at, used_percent, recorded_at
                 ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    sample.key.provider,
                    sample.key.account_id,
                    sample.key.billing,
                    sample.key.window_id,
                    sample.scope,
                    sample.label,
                    sample.minutes.min(i64::MAX as u64) as i64,
                    sample.resets_at,
                    used,
                    sample.recorded_at
                ],
            ))?;
            changed += 1;
            touched_keys.push(&sample.key);
        }

        if changed > 0 {
            let cutoff = max_recorded_at.saturating_sub(MAX_SAMPLE_AGE_MS);
            sql(tx.execute("DELETE FROM quota_samples WHERE recorded_at < ?1", [cutoff]))?;

            for key in touched_keys {
                sql(tx.execute(
                    "DELETE FROM quota_samples
                     WHERE provider = ?1 AND account_id = ?2 AND billing = ?3 AND window_id = ?4
                       AND id NOT IN (
                           SELECT id FROM quota_samples
                           WHERE provider = ?1 AND account_id = ?2 AND billing = ?3 AND window_id = ?4
                           ORDER BY recorded_at DESC, id DESC
                           LIMIT ?5
                       )",
                    params![
                        key.provider,
                        key.account_id,
                        key.billing,
                        key.window_id,
                        MAX_SAMPLES_PER_WINDOW as i64
                    ],
                ))?;
            }
        }

        sql(tx.commit())?;
        Ok(changed)
    }

    /// Query ascending samples for a single window series since `since` (Unix ms).
    /// When `resets_at` is `Some(target)`, keeps only observations matching the
    /// same cycle (within `CYCLE_MATCH_TOLERANCE_MS`).
    pub fn quota_samples_for_window(
        &self,
        key: &QuotaSampleKey,
        resets_at: Option<i64>,
        since: i64,
    ) -> Result<Vec<QuotaSample>, String> {
        let Some(conn) = self.quota_samples_db(false)? else {
            return Ok(Vec::new());
        };
        let mut stmt = sql(conn.prepare(
            "SELECT recorded_at, used_percent, resets_at
             FROM quota_samples
             WHERE provider = ?1 AND account_id = ?2 AND billing = ?3 AND window_id = ?4
               AND recorded_at >= ?5
             ORDER BY recorded_at ASC, id ASC",
        ))?;
        let rows = sql(stmt.query_map(
            params![
                key.provider,
                key.account_id,
                key.billing,
                key.window_id,
                since
            ],
            |row| {
                Ok(QuotaSample {
                    recorded_at: row.get(0)?,
                    used_percent: row.get(1)?,
                    resets_at: row.get(2)?,
                })
            },
        ))?;
        let mut out = Vec::new();
        for row in rows {
            let sample = sql(row)?;
            if !sample.used_percent.is_finite() {
                continue;
            }
            if let Some(target) = resets_at {
                let matches = sample
                    .resets_at
                    .is_some_and(|at| at.saturating_sub(target).abs() <= CYCLE_MATCH_TOLERANCE_MS);
                if !matches {
                    continue;
                }
            }
            out.push(sample);
        }
        Ok(out)
    }

    /// Load recent samples for every tracked window in one round trip, grouped
    /// by logical window key and ordered ascending by `recorded_at`.
    pub fn all_quota_samples(
        &self,
        since: i64,
    ) -> Result<HashMap<QuotaSampleKey, Vec<QuotaSample>>, String> {
        let Some(conn) = self.quota_samples_db(false)? else {
            return Ok(HashMap::new());
        };
        let mut stmt = sql(conn.prepare(
            "SELECT provider, account_id, billing, window_id, recorded_at, used_percent, resets_at
             FROM quota_samples
             WHERE recorded_at >= ?1
             ORDER BY recorded_at ASC, id ASC",
        ))?;
        let rows = sql(stmt.query_map([since], |row| {
            Ok((
                QuotaSampleKey {
                    provider: row.get(0)?,
                    account_id: row.get(1)?,
                    billing: row.get(2)?,
                    window_id: row.get(3)?,
                },
                QuotaSample {
                    recorded_at: row.get(4)?,
                    used_percent: row.get(5)?,
                    resets_at: row.get(6)?,
                },
            ))
        }))?;
        let mut map: HashMap<QuotaSampleKey, Vec<QuotaSample>> = HashMap::new();
        for row in rows {
            let (key, sample) = sql(row)?;
            if !sample.used_percent.is_finite() {
                continue;
            }
            map.entry(key).or_default().push(sample);
        }
        Ok(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{snapshot_samples, Snapshot, Window, WindowGroup, WindowGroupItem};

    const BASE: i64 = 1_800_000_000_000;
    const MIN: i64 = 60_000;

    fn sample_record(
        provider: &str,
        account_id: &str,
        minutes: u64,
        resets_at: Option<i64>,
        used_percent: f64,
        recorded_at: i64,
    ) -> QuotaSampleRecord {
        QuotaSampleRecord {
            key: QuotaSampleKey::summary(provider, account_id, "", minutes),
            scope: String::new(),
            label: String::new(),
            minutes,
            resets_at,
            used_percent,
            recorded_at,
        }
    }

    #[test]
    fn persists_in_sidecar_without_touching_desktop_schema_or_user_version() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("natsu.db");
        let store = Store::open_natsu(&db_path).unwrap();

        let snap = Snapshot {
            windows: vec![Window {
                used_percent: 25.0,
                minutes: 300,
                resets_at: Some(BASE + 240 * MIN),
            }],
            groups: vec![WindowGroup {
                name: "Gemini".into(),
                windows: vec![WindowGroupItem {
                    id: "gemini-5h".into(),
                    label: Some("Gemini 5h".into()),
                    window: Window {
                        used_percent: 42.0,
                        minutes: 300,
                        resets_at: Some(BASE + 240 * MIN),
                    },
                }],
            }],
            updated_at: BASE,
            ..Default::default()
        };
        let records = snapshot_samples("antigravity", "default", "", &snap);
        assert_eq!(records.len(), 2);
        assert_eq!(store.record_quota_samples(&records).unwrap(), 2);

        // Reopen cleanly (idempotent migration)
        drop(store);
        let reopened = Store::open_natsu(&db_path).unwrap();
        let all = reopened.all_quota_samples(0).unwrap();
        assert_eq!(all.len(), 2);

        let group_key =
            QuotaSampleKey::grouped("antigravity", "default", "", "Gemini", "gemini-5h", 300);
        let group_rows = reopened
            .quota_samples_for_window(&group_key, Some(BASE + 240 * MIN), 0)
            .unwrap();
        assert_eq!(group_rows.len(), 1);
        assert_eq!(group_rows[0].used_percent, 42.0);
        drop(reopened);

        // Shared desktop DB must NOT gain a quota_samples table.
        let desktop = Connection::open(&db_path).unwrap();
        let desktop_tables: i64 = desktop
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='quota_samples'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(desktop_tables, 0);

        // Sidecar user_version must stay at 1 for backwards compatibility.
        let sidecar = Connection::open(dir.path().join("natsu.db.gpui.sqlite3")).unwrap();
        let version: i64 = sidecar
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 1);
    }

    #[test]
    fn throttles_unchanged_samples_collapses_duplicate_timestamps_and_ignores_stale() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let reset = Some(BASE + 300 * MIN);
        let key = QuotaSampleKey::summary("codex", "default", "", 300);

        // Initial sample recorded
        assert_eq!(
            store
                .record_quota_samples(&[sample_record("codex", "default", 300, reset, 10.0, BASE)])
                .unwrap(),
            1
        );
        // Same value 2m later -> throttled
        assert_eq!(
            store
                .record_quota_samples(&[sample_record(
                    "codex",
                    "default",
                    300,
                    reset,
                    10.02,
                    BASE + 2 * MIN
                )])
                .unwrap(),
            0
        );
        // Out-of-order older timestamp -> ignored
        assert_eq!(
            store
                .record_quota_samples(&[sample_record(
                    "codex",
                    "default",
                    300,
                    reset,
                    50.0,
                    BASE - MIN
                )])
                .unwrap(),
            0
        );
        // Same timestamp with changed value -> updates in place (no duplicate row)
        assert_eq!(
            store
                .record_quota_samples(&[sample_record("codex", "default", 300, reset, 12.0, BASE)])
                .unwrap(),
            1
        );
        // Unchanged value after 5m interval -> recorded
        assert_eq!(
            store
                .record_quota_samples(&[sample_record(
                    "codex",
                    "default",
                    300,
                    reset,
                    12.0,
                    BASE + MIN_UNCHANGED_SAMPLE_INTERVAL_MS
                )])
                .unwrap(),
            1
        );
        // Immediate change >= 0.05 pp -> recorded
        assert_eq!(
            store
                .record_quota_samples(&[sample_record(
                    "codex",
                    "default",
                    300,
                    reset,
                    15.5,
                    BASE + MIN_UNCHANGED_SAMPLE_INTERVAL_MS + 10_000
                )])
                .unwrap(),
            1
        );
        // Cycle reset change -> recorded immediately even with same percent
        let next_reset = Some(BASE + 600 * MIN);
        assert_eq!(
            store
                .record_quota_samples(&[sample_record(
                    "codex",
                    "default",
                    300,
                    next_reset,
                    15.5,
                    BASE + MIN_UNCHANGED_SAMPLE_INTERVAL_MS + 20_000
                )])
                .unwrap(),
            1
        );

        let rows = store.quota_samples_for_window(&key, None, 0).unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].used_percent, 12.0);

        let cycle1 = store.quota_samples_for_window(&key, reset, 0).unwrap();
        assert_eq!(cycle1.len(), 3);
        let cycle2 = store.quota_samples_for_window(&key, next_reset, 0).unwrap();
        assert_eq!(cycle2.len(), 1);
    }

    #[test]
    fn prunes_old_samples_and_caps_rows_per_window() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let key = QuotaSampleKey::summary("claude", "default", "", 10_080);

        // Insert an ancient sample first
        store
            .record_quota_samples(&[sample_record(
                "claude",
                "default",
                10_080,
                None,
                5.0,
                BASE - MAX_SAMPLE_AGE_MS - MIN,
            )])
            .unwrap();

        // Insert MAX_SAMPLES_PER_WINDOW + 15 newer samples
        let total = MAX_SAMPLES_PER_WINDOW + 15;
        let batch: Vec<_> = (0..total)
            .map(|i| {
                sample_record(
                    "claude",
                    "default",
                    10_080,
                    None,
                    (i % 100) as f64,
                    BASE + (i as i64) * MIN,
                )
            })
            .collect();
        store.record_quota_samples(&batch).unwrap();

        let rows = store.quota_samples_for_window(&key, None, 0).unwrap();
        assert_eq!(rows.len(), MAX_SAMPLES_PER_WINDOW);
        assert!(rows[0].recorded_at >= BASE + 15 * MIN);
    }

    #[test]
    fn a_level_stretch_keeps_its_ends_and_the_same_forecast() {
        use crate::usage::forecast::{forecast_with_samples, ForecastSource};
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let key = QuotaSampleKey::summary("codex", "default", "", 10_080);
        let reset = BASE + 10_080 * MIN;
        // A reading every 15 minutes for six days: up by a point, then level
        // for two hours. The reset time jitters, as some providers' does.
        let every = 15 * MIN;
        let readings: Vec<_> = (0..6 * 96i64)
            .map(|i| {
                let resets_at = Some(reset + i % 2 * 1_000);
                let used = (i / 8) as f64;
                sample_record(
                    "codex",
                    "default",
                    10_080,
                    resets_at,
                    used,
                    BASE + i * every,
                )
            })
            .collect();
        assert!(readings.len() > MAX_SAMPLES_PER_WINDOW);
        for (count, reading) in readings.iter().enumerate() {
            store
                .record_quota_samples(std::slice::from_ref(reading))
                .unwrap();
            // Compared at every length a stretch can have, not only at the end.
            if count % 7 != 0 {
                continue;
            }
            let window = Window {
                used_percent: reading.used_percent,
                minutes: 10_080,
                resets_at: Some(reset),
            };
            let all: Vec<_> = readings[..=count]
                .iter()
                .map(|r| QuotaSample {
                    recorded_at: r.recorded_at,
                    used_percent: r.used_percent,
                    resets_at: r.resets_at,
                })
                .collect();
            let kept = store.quota_samples_for_window(&key, None, 0).unwrap();
            let now = reading.recorded_at;
            let expected = forecast_with_samples(&window, now, now, &all);
            let forecast = forecast_with_samples(&window, now, now, &kept);
            assert_eq!(forecast.source, expected.source, "after {count}");
            let rate =
                |f: &crate::usage::forecast::WindowForecast| f.burn_rate_per_hour.unwrap_or(-1.);
            assert!((rate(&forecast) - rate(&expected)).abs() < 1e-9);
            if count > 100 {
                assert_eq!(forecast.source, ForecastSource::EwmaRecent);
            }
        }
        let rows = store.quota_samples_for_window(&key, None, 0).unwrap();
        assert_eq!(rows.len(), 72 * LEVEL_SAMPLES);
        assert_eq!(rows[0].recorded_at, BASE);
        // Each stretch ends where the next begins, so none looks unrecorded.
        assert_eq!(rows[2].recorded_at, BASE + 7 * every);
        assert_eq!(rows[3].recorded_at, BASE + 8 * every);
        assert_eq!(
            rows.last().unwrap().recorded_at,
            readings.last().unwrap().recorded_at
        );
    }

    #[test]
    fn read_only_store_returns_empty_without_creating_table() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("natsu.db");
        drop(Store::open_natsu(&db_path).unwrap());
        let reader = Store::read_natsu(&db_path).unwrap();
        let key = QuotaSampleKey::summary("codex", "default", "", 300);
        assert!(reader
            .quota_samples_for_window(&key, None, 0)
            .unwrap()
            .is_empty());
        assert!(reader.all_quota_samples(0).unwrap().is_empty());
        assert_eq!(
            reader
                .record_quota_samples(&[sample_record("codex", "default", 300, None, 10.0, BASE)])
                .unwrap(),
            0
        );
    }
}
