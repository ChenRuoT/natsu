//! Shared runtime failover circuit-breaker cooldown table.
//!
//! Tracks per-`(provider, account_id, model_id)` cooldown windows across all
//! concurrent conversations in the workspace, with quota-reset windows,
//! exponential backoff for server/provider errors, and single-probe half-open
//! recovery to prevent probe storms.

use natsu_core::provider::Kind;
use std::collections::HashMap;

/// Default short cooldown window (5 minutes) when a quota error has no `resets_at`.
pub(crate) const DEFAULT_QUOTA_COOLDOWN_MS: i64 = 5 * 60 * 1_000;
/// Base backoff for provider/server errors (30 seconds).
pub(crate) const BASE_ERROR_BACKOFF_MS: i64 = 30 * 1_000;
/// Maximum exponential backoff for provider/server errors (15 minutes).
pub(crate) const MAX_ERROR_BACKOFF_MS: i64 = 15 * 60 * 1_000;
/// Safety timeout after which an uncompleted half-open probe is considered stale.
pub(crate) const PROBE_TIMEOUT_MS: i64 = 2 * 60 * 1_000;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CooldownKey {
    pub provider: Kind,
    pub account_id: String,
    pub model_id: Option<String>,
}

impl CooldownKey {
    pub(crate) fn account(provider: Kind, account_id: impl Into<String>) -> Self {
        Self {
            provider,
            account_id: account_id.into(),
            model_id: None,
        }
    }

    pub(crate) fn model(
        provider: Kind,
        account_id: impl Into<String>,
        model_id: Option<String>,
    ) -> Self {
        Self {
            provider,
            account_id: account_id.into(),
            model_id: model_id.filter(|m| !m.trim().is_empty()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FailureKind {
    QuotaExhausted,
    ProviderError,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CooldownEntry {
    pub until_ms: i64,
    pub reason: FailureKind,
    pub attempts: u32,
    pub probe_token: Option<u64>,
    pub probe_started_ms: Option<i64>,
}

impl CooldownEntry {
    pub(crate) fn is_cooling_down(&self, now_ms: i64) -> bool {
        now_ms < self.until_ms
    }

    pub(crate) fn has_live_probe(&self, now_ms: i64) -> bool {
        self.probe_token.is_some()
            && self
                .probe_started_ms
                .is_some_and(|started| now_ms.saturating_sub(started) < PROBE_TIMEOUT_MS)
    }

    pub(crate) fn remaining_ms(&self, now_ms: i64) -> i64 {
        self.until_ms.saturating_sub(now_ms).max(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProbeDecision {
    /// Target is healthy (no active cooldown entry).
    Available,
    /// Cooldown expired (or manually cleared); caller holds the exclusive single probe token.
    HalfOpenProbe(u64),
    /// Target is still inside its cooldown window.
    CoolingDown { until_ms: i64, reason: FailureKind },
    /// Cooldown expired, but another concurrent session is already probing this target.
    ProbeInFlight,
}

impl ProbeDecision {
    pub(crate) fn probe_token(self) -> Option<u64> {
        match self {
            Self::HalfOpenProbe(token) => Some(token),
            _ => None,
        }
    }

    pub(crate) fn is_usable(self) -> bool {
        matches!(self, Self::Available | Self::HalfOpenProbe(_))
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CooldownTable {
    entries: HashMap<CooldownKey, CooldownEntry>,
    next_probe_token: u64,
}

impl CooldownTable {
    fn alloc_token(&mut self) -> u64 {
        self.next_probe_token = self.next_probe_token.wrapping_add(1).max(1);
        self.next_probe_token
    }

    /// Record a quota exhaustion for `(provider, account_id)`.
    /// Cools down until `resets_at` when known and in the future, otherwise a short default window.
    pub(crate) fn record_quota_limit(
        &mut self,
        provider: Kind,
        account_id: impl Into<String>,
        resets_at: Option<i64>,
        now_ms: i64,
    ) {
        let key = CooldownKey::account(provider, account_id);
        let until_ms = resets_at
            .filter(|&at| at > now_ms)
            .unwrap_or_else(|| now_ms.saturating_add(DEFAULT_QUOTA_COOLDOWN_MS));
        let attempts = self
            .entries
            .get(&key)
            .map_or(1, |entry| entry.attempts.saturating_add(1));
        self.entries.insert(
            key,
            CooldownEntry {
                until_ms,
                reason: FailureKind::QuotaExhausted,
                attempts,
                probe_token: None,
                probe_started_ms: None,
            },
        );
    }

    /// Record a provider/server error for `(provider, account_id, model_id)` with exponential backoff.
    pub(crate) fn record_provider_error(
        &mut self,
        provider: Kind,
        account_id: impl Into<String>,
        model_id: Option<String>,
        now_ms: i64,
    ) {
        let key = CooldownKey::model(provider, account_id, model_id);
        let attempts = self
            .entries
            .get(&key)
            .map_or(1, |entry| entry.attempts.saturating_add(1));
        let shift = attempts.saturating_sub(1).min(5);
        let backoff = BASE_ERROR_BACKOFF_MS
            .saturating_mul(1i64 << shift)
            .min(MAX_ERROR_BACKOFF_MS);
        self.entries.insert(
            key,
            CooldownEntry {
                until_ms: now_ms.saturating_add(backoff),
                reason: FailureKind::ProviderError,
                attempts,
                probe_token: None,
                probe_started_ms: None,
            },
        );
    }

    /// Returns the most restrictive active cooldown entry for `(provider, account_id, model_id)`, if any.
    pub(crate) fn active_cooldown(
        &self,
        provider: Kind,
        account_id: &str,
        model_id: Option<&str>,
        now_ms: i64,
    ) -> Option<&CooldownEntry> {
        let account_key = CooldownKey::account(provider, account_id);
        let account_entry = self
            .entries
            .get(&account_key)
            .filter(|entry| entry.is_cooling_down(now_ms));
        let model_entry = model_id.and_then(|model| {
            let key = CooldownKey::model(provider, account_id, Some(model.to_owned()));
            self.entries
                .get(&key)
                .filter(|entry| entry.is_cooling_down(now_ms))
        });
        match (account_entry, model_entry) {
            (Some(a), Some(m)) => {
                if a.until_ms >= m.until_ms {
                    Some(a)
                } else {
                    Some(m)
                }
            }
            (Some(a), None) => Some(a),
            (None, Some(m)) => Some(m),
            (None, None) => None,
        }
    }

    /// Returns true if `(provider, account_id, model_id)` is currently blocked
    /// (either still cooling down or another session has an active half-open probe).
    pub(crate) fn is_blocked(
        &self,
        provider: Kind,
        account_id: &str,
        model_id: Option<&str>,
        now_ms: i64,
    ) -> bool {
        let keys = Self::lookup_keys(provider, account_id, model_id);
        keys.iter().any(|key| {
            self.entries
                .get(key)
                .is_some_and(|e| e.is_cooling_down(now_ms) || e.has_live_probe(now_ms))
        })
    }

    /// Atomically checks availability and acquires a single half-open probe token
    /// if the target's cooldown window has elapsed.
    pub(crate) fn try_acquire(
        &mut self,
        provider: Kind,
        account_id: &str,
        model_id: Option<&str>,
        now_ms: i64,
    ) -> ProbeDecision {
        let keys = Self::lookup_keys(provider, account_id, model_id);
        // First pass: if any matching key is still cooling down or has a live probe, reject.
        let mut expired_key: Option<CooldownKey> = None;
        for key in &keys {
            if let Some(entry) = self.entries.get(key) {
                if entry.is_cooling_down(now_ms) {
                    return ProbeDecision::CoolingDown {
                        until_ms: entry.until_ms,
                        reason: entry.reason,
                    };
                }
                if entry.has_live_probe(now_ms) {
                    return ProbeDecision::ProbeInFlight;
                }
                expired_key = Some(key.clone());
            }
        }
        // Second pass: if an entry existed and its cooldown expired, grant a single half-open probe.
        if let Some(key) = expired_key {
            let token = self.alloc_token();
            if let Some(entry) = self.entries.get_mut(&key) {
                entry.probe_token = Some(token);
                entry.probe_started_ms = Some(now_ms);
            }
            return ProbeDecision::HalfOpenProbe(token);
        }
        ProbeDecision::Available
    }

    /// Clear cooldown entries after a successful response from `(provider, account_id, model_id)`.
    pub(crate) fn record_success(
        &mut self,
        provider: Kind,
        account_id: &str,
        model_id: Option<&str>,
        probe_token: Option<u64>,
    ) -> bool {
        let mut removed = false;
        for key in Self::lookup_keys(provider, account_id, model_id) {
            if self.entries.remove(&key).is_some() {
                removed = true;
            }
        }
        if let Some(token) = probe_token {
            self.release_probe(token);
        }
        removed
    }

    /// Release an in-flight half-open probe without clearing the cooldown entry
    /// (e.g., if the user cancelled or manually switched models mid-probe).
    pub(crate) fn release_probe(&mut self, token: u64) {
        for entry in self.entries.values_mut() {
            if entry.probe_token == Some(token) {
                entry.probe_token = None;
                entry.probe_started_ms = None;
            }
        }
    }

    /// Expire cooldowns for a specific account so the next request is allowed as a half-open probe.
    pub(crate) fn allow_probe_for_account(
        &mut self,
        provider: Kind,
        account_id: &str,
        now_ms: i64,
    ) -> bool {
        let mut changed = false;
        for (key, entry) in &mut self.entries {
            if key.provider == provider
                && key.account_id == account_id
                && (entry.until_ms > now_ms || entry.probe_token.is_some())
            {
                entry.until_ms = now_ms;
                entry.probe_token = None;
                entry.probe_started_ms = None;
                changed = true;
            }
        }
        changed
    }

    /// Expire cooldowns for all accounts under a provider (e.g. after manual refresh).
    pub(crate) fn allow_probe_for_provider(&mut self, provider: Kind, now_ms: i64) -> bool {
        let mut changed = false;
        for (key, entry) in &mut self.entries {
            if key.provider == provider && (entry.until_ms > now_ms || entry.probe_token.is_some())
            {
                entry.until_ms = now_ms;
                entry.probe_token = None;
                entry.probe_started_ms = None;
                changed = true;
            }
        }
        changed
    }

    fn lookup_keys(provider: Kind, account_id: &str, model_id: Option<&str>) -> Vec<CooldownKey> {
        let mut keys = vec![CooldownKey::account(provider, account_id)];
        if let Some(model) = model_id.filter(|m| !m.trim().is_empty()) {
            keys.push(CooldownKey::model(
                provider,
                account_id,
                Some(model.to_owned()),
            ));
        }
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_cooldown_uses_reset_time_or_default_window() {
        let mut table = CooldownTable::default();
        let now = 1_000_000;

        table.record_quota_limit(Kind::Claude, "work", Some(now + 600_000), now);
        assert_eq!(
            table.try_acquire(Kind::Claude, "work", Some("opus"), now + 10_000),
            ProbeDecision::CoolingDown {
                until_ms: now + 600_000,
                reason: FailureKind::QuotaExhausted,
            }
        );

        table.record_quota_limit(Kind::Codex, "default", None, now);
        assert_eq!(
            table.try_acquire(Kind::Codex, "default", None, now + 1_000),
            ProbeDecision::CoolingDown {
                until_ms: now + DEFAULT_QUOTA_COOLDOWN_MS,
                reason: FailureKind::QuotaExhausted,
            }
        );
    }

    #[test]
    fn provider_error_uses_exponential_backoff_and_caps() {
        let mut table = CooldownTable::default();
        let now = 2_000_000;

        table.record_provider_error(Kind::Claude, "default", Some("sonnet".into()), now);
        assert_eq!(
            table
                .active_cooldown(Kind::Claude, "default", Some("sonnet"), now)
                .map(|e| e.until_ms),
            Some(now + BASE_ERROR_BACKOFF_MS)
        );

        table.record_provider_error(Kind::Claude, "default", Some("sonnet".into()), now);
        assert_eq!(
            table
                .active_cooldown(Kind::Claude, "default", Some("sonnet"), now)
                .map(|e| e.until_ms),
            Some(now + BASE_ERROR_BACKOFF_MS * 2)
        );

        for _ in 0..10 {
            table.record_provider_error(Kind::Claude, "default", Some("sonnet".into()), now);
        }
        assert_eq!(
            table
                .active_cooldown(Kind::Claude, "default", Some("sonnet"), now)
                .map(|e| e.until_ms),
            Some(now + MAX_ERROR_BACKOFF_MS)
        );
    }

    #[test]
    fn half_open_allows_single_probe_and_prevents_concurrent_probe_storm() {
        let mut table = CooldownTable::default();
        let now = 3_000_000;
        let reset = now + 60_000;

        table.record_quota_limit(Kind::Claude, "acc-1", Some(reset), now);

        // Concurrent session 1 arrives after cooldown expires -> gets single probe token.
        let decision1 = table.try_acquire(Kind::Claude, "acc-1", Some("opus"), reset);
        let token = decision1.probe_token().expect("first caller should probe");

        // Concurrent session 2 arrives at the exact same millisecond -> blocked!
        let decision2 = table.try_acquire(Kind::Claude, "acc-1", Some("opus"), reset);
        assert_eq!(decision2, ProbeDecision::ProbeInFlight);

        // Probe succeeds -> cooldown cleared, target becomes Available.
        assert!(table.record_success(Kind::Claude, "acc-1", Some("opus"), Some(token)));
        assert_eq!(
            table.try_acquire(Kind::Claude, "acc-1", Some("opus"), reset + 1),
            ProbeDecision::Available
        );
    }

    #[test]
    fn manual_refresh_allows_half_open_probe_immediately() {
        let mut table = CooldownTable::default();
        let now = 4_000_000;
        table.record_quota_limit(Kind::Claude, "acc-1", Some(now + 3_600_000), now);
        assert!(table.is_blocked(Kind::Claude, "acc-1", None, now + 1_000));

        assert!(table.allow_probe_for_account(Kind::Claude, "acc-1", now + 2_000));
        let decision = table.try_acquire(Kind::Claude, "acc-1", None, now + 2_000);
        assert!(matches!(decision, ProbeDecision::HalfOpenProbe(_)));
    }

    #[gpui::test]
    fn accounts_failover_candidate_respects_headroom_cooldown_whitelist_and_single_probe(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::accounts::{Accounts, Cached, Key};
        use natsu_core::{
            store::Store,
            usage::{Snapshot, Window},
        };
        use std::sync::{Arc, Mutex};

        let db_path = std::env::temp_dir().join(format!(
            "natsu-failover-test-{}.sqlite3",
            natsu_core::mono::new_id()
        ));
        let store = Arc::new(Mutex::new(Store::open(&db_path).unwrap()));
        cx.update(|cx| crate::accounts::install(store, cx));
        let center = cx.update(|cx| crate::accounts::get(cx).unwrap());
        let now = natsu_core::usage::now_ms();

        let make_snapshot = |used: f64| Snapshot {
            updated_at: now,
            windows: vec![Window {
                used_percent: used,
                minutes: 300,
                resets_at: Some(now + 3_600_000),
            }],
            ..Default::default()
        };

        let (acc_work, acc_personal, acc_low) = center.update(cx, |center: &mut Accounts, _| {
            let work = center.book.add(Kind::Claude, "Work").unwrap();
            let personal = center.book.add(Kind::Claude, "Personal").unwrap();
            let low = center.book.add(Kind::Claude, "Low").unwrap();

            for (id, used) in [
                (natsu_core::accounts::DEFAULT, 100.0),
                (&work.id, 30.0),     // 70% headroom
                (&personal.id, 10.0), // 90% headroom
                (&low.id, 85.0),      // 15% headroom (<= 20%, ineligible)
            ] {
                let key = Key::new(Kind::Claude, center.profile(id), None);
                center.usage.insert(
                    key,
                    Cached {
                        snapshot: Some(make_snapshot(used)),
                        ..Default::default()
                    },
                );
            }
            (work.id, personal.id, low.id)
        });

        // 1. Without whitelist, picks highest headroom (>20%): Personal (90%).
        let picked = center.update(cx, |center, _| {
            center.failover_account_candidate(
                Kind::Claude,
                natsu_core::accounts::DEFAULT,
                None,
                &[],
                now,
            )
        });
        assert_eq!(picked.map(|(a, _)| a.id), Some(acc_personal.clone()));

        // 2. With project whitelist excluding Personal, picks Work (70%), never Personal or Low.
        let whitelist = vec![acc_work.clone(), acc_low.clone()];
        let picked = center.update(cx, |center, _| {
            center.failover_account_candidate(
                Kind::Claude,
                natsu_core::accounts::DEFAULT,
                Some(&whitelist),
                &[],
                now,
            )
        });
        assert_eq!(picked.map(|(a, _)| a.id), Some(acc_work.clone()));

        // 3. Put Personal in cooldown -> another concurrent session skips Personal and picks Work.
        center.update(cx, |center, _| {
            center.failover.record_quota_limit(
                Kind::Claude,
                acc_personal.clone(),
                Some(now + 60_000),
                now,
            );
        });
        let picked = center.update(cx, |center, _| {
            center.failover_account_candidate(
                Kind::Claude,
                natsu_core::accounts::DEFAULT,
                None,
                &[],
                now + 1_000,
            )
        });
        assert_eq!(picked.map(|(a, _)| a.id), Some(acc_work.clone()));

        // 4. After cooldown expires, first session acquires single probe on Personal;
        // second concurrent session skips Personal (probe in flight) and picks Work.
        let (first, second) = center.update(cx, |center, _| {
            let a = center.failover_account_candidate(
                Kind::Claude,
                natsu_core::accounts::DEFAULT,
                None,
                &[],
                now + 60_000,
            );
            let b = center.failover_account_candidate(
                Kind::Claude,
                natsu_core::accounts::DEFAULT,
                None,
                &[],
                now + 60_000,
            );
            (a, b)
        });
        assert_eq!(
            first.as_ref().map(|(a, _)| a.id.as_str()),
            Some(acc_personal.as_str())
        );
        assert!(first.as_ref().and_then(|(_, tok)| *tok).is_some());
        assert_eq!(
            second.as_ref().map(|(a, _)| a.id.as_str()),
            Some(acc_work.as_str())
        );
    }
}
