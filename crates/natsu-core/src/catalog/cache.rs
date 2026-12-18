//! Account-scoped catalog cache shared by every picker, menu and warm-up.
//!
//! One CLI probe runs per (provider, account, version) at a time; later
//! callers wait for it instead of starting another cold CLI. The version is
//! (provider epoch, account generation): [`invalidate_all`] bumps the first,
//! [`invalidate`] the second, so a probe that started earlier — even the very
//! first one for an account — can never store its older answer, success or
//! failure. A failed probe keeps the account's last good catalog and pauses
//! automatic ([`FetchMode::Background`]) retries for 30 s, doubling to 5 min;
//! user requests still probe, and [`FetchMode::Force`] or an invalidation
//! clears the pause. A background request joins a probe already running even
//! during the pause, since joining starts no CLI.
use super::{fetch_models, Model};
use crate::{accounts::Profile, provider::Kind};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Condvar, Mutex, MutexGuard, OnceLock, RwLock,
    },
    time::{Duration, Instant},
};

type Key = (Kind, Profile);
/// (provider epoch, account generation).
type Version = (u64, u64);
/// Fetches one account's catalog; replaces the CLI probe in tests.
pub type Fetcher = Arc<dyn Fn(Kind, &Profile) -> Result<Vec<Model>, String> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FetchMode {
    /// A user is waiting: use a fresh catalog, else probe (ignoring backoff).
    Normal,
    /// Warm-up and prefetch: use a fresh catalog, else join a running probe,
    /// else probe unless the account is signing in or in failure backoff.
    Background,
    /// Explicit Retry: always probe (joining one already running) and clear backoff.
    Force,
}

/// Each Claude probe is a cold CLI start that may refresh the account's OAuth
/// token, so its catalog is kept until a CLI update or sign-in invalidates it.
pub(super) fn fresh_for(kind: Kind) -> Duration {
    if kind == Kind::Claude {
        Duration::from_secs(6 * 60 * 60)
    } else {
        Duration::from_secs(300)
    }
}
const BACKOFF_BASE: Duration = Duration::from_secs(30);
const BACKOFF_CAP: Duration = Duration::from_secs(300);
/// 30 s, 60 s, 120 s, 240 s, then 5 min for the `streak`th failure in a row.
fn backoff(streak: u32) -> Duration {
    BACKOFF_BASE
        .saturating_mul(1 << streak.saturating_sub(1).min(16))
        .min(BACKOFF_CAP)
}

/// What the cache knows about one account's catalog, read under one lock.
#[derive(Clone, Debug, Default)]
pub struct CachedCatalog {
    /// The last successful catalog for exactly this account, however old.
    pub models: Option<Vec<Model>>,
    /// `models` is within its TTL.
    pub fresh: bool,
    /// `models` is past its TTL (shown while a refresh runs).
    pub stale: bool,
    /// A probe for the current version is running.
    pub in_flight: bool,
    /// The last probe failed and automatic retries are paused until `retry_at`.
    pub backoff_error: Option<String>,
    pub retry_at: Option<Instant>,
    /// The account is signing in; background probes skip it.
    pub auth_in_progress: bool,
    /// (provider epoch, account generation) now; a result for another
    /// version is outdated.
    pub version: (u64, u64),
}
impl CachedCatalog {
    /// Whether a background request would start a probe now.
    pub fn should_refresh(&self) -> bool {
        !self.fresh && !self.in_flight && self.backoff_error.is_none() && !self.auth_in_progress
    }
}

/// Counters for tests and benchmarks; cumulative for the process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CatalogMetrics {
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub singleflight_joins: u64,
    pub cli_probes: u64,
    pub backoff_skips: u64,
    pub auth_skips: u64,
}
#[derive(Default)]
struct Counters {
    cache_hits: AtomicU64,
    cache_misses: AtomicU64,
    singleflight_joins: AtomicU64,
    cli_probes: AtomicU64,
    backoff_skips: AtomicU64,
    auth_skips: AtomicU64,
}
fn bump(counter: &AtomicU64) {
    counter.fetch_add(1, Ordering::Relaxed);
}

struct Entry {
    models: Vec<Model>,
    at: Instant,
    /// Set by [`expire_cached_for_test`]: past its TTL whatever `at` says.
    expired: bool,
}
impl Entry {
    fn is_fresh(&self, kind: Kind, now: Instant) -> bool {
        !self.expired && now.saturating_duration_since(self.at) < fresh_for(kind)
    }
}
struct Failure {
    error: String,
    streak: u32,
    until: Instant,
}
#[derive(Default)]
struct Slot {
    result: Mutex<Option<Result<Vec<Model>, String>>>,
    ready: Condvar,
}
impl Slot {
    fn set(&self, result: Result<Vec<Model>, String>) {
        let mut slot = self.result.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(result);
        }
        drop(slot);
        self.ready.notify_all();
    }
    fn wait(&self) -> Result<Vec<Model>, String> {
        let mut slot = self.result.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(result) = slot.as_ref() {
                return result.clone();
            }
            slot = self.ready.wait(slot).unwrap_or_else(|e| e.into_inner());
        }
    }
}
struct Flight {
    id: u64,
    slot: Arc<Slot>,
}

#[derive(Default)]
struct State {
    entries: HashMap<Key, Entry>,
    failures: HashMap<Key, Failure>,
    provider_epoch: HashMap<Kind, u64>,
    account_generation: HashMap<Key, u64>,
    flights: HashMap<(Key, Version), Flight>,
    next_flight: u64,
}
impl State {
    fn version(&self, key: &Key) -> Version {
        (
            self.provider_epoch.get(&key.0).copied().unwrap_or(0),
            self.account_generation.get(key).copied().unwrap_or(0),
        )
    }
}

/// One catalog cache. The process shares [`global`]; tests build their own
/// with a scripted fetcher.
pub(super) struct Catalogs {
    state: Mutex<State>,
    counters: Counters,
    fetcher: Fetcher,
}
impl Catalogs {
    pub(super) fn new(fetcher: Fetcher) -> Self {
        Self {
            state: Mutex::default(),
            counters: Counters::default(),
            fetcher,
        }
    }
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn models(&self, kind: Kind, account: &Profile, mode: FetchMode) -> Result<Vec<Model>, String> {
        let key = (kind, account.clone());
        let mut state = self.lock();
        let now = Instant::now();
        if mode != FetchMode::Force {
            if let Some(entry) = state
                .entries
                .get(&key)
                .filter(|entry| entry.is_fresh(kind, now))
            {
                bump(&self.counters.cache_hits);
                return Ok(entry.models.clone());
            }
        }
        bump(&self.counters.cache_misses);
        let version = state.version(&key);
        let flight_key = (key, version);
        let running = state.flights.contains_key(&flight_key);
        match mode {
            FetchMode::Background => {
                if is_auth_in_progress(kind, account) {
                    bump(&self.counters.auth_skips);
                    return Err(format!("{} sign-in is in progress", kind.label()));
                }
                // Joining a running probe starts no CLI, so the backoff (left
                // by an older failure) only stops new probes.
                if !running {
                    if let Some(failure) =
                        state.failures.get(&flight_key.0).filter(|f| now < f.until)
                    {
                        bump(&self.counters.backoff_skips);
                        return Err(failure.error.clone());
                    }
                }
            }
            FetchMode::Force => {
                state.failures.remove(&flight_key.0);
            }
            FetchMode::Normal => {}
        }
        if let Some(flight) = state.flights.get(&flight_key) {
            bump(&self.counters.singleflight_joins);
            let slot = flight.slot.clone();
            drop(state);
            return slot.wait();
        }
        state.next_flight += 1;
        let id = state.next_flight;
        let slot = Arc::new(Slot::default());
        state.flights.insert(
            flight_key.clone(),
            Flight {
                id,
                slot: slot.clone(),
            },
        );
        drop(state);
        bump(&self.counters.cli_probes);
        let mut guard = FlightGuard {
            owner: self,
            key: flight_key,
            id,
            slot,
            result: None,
        };
        let result = (self.fetcher)(kind, account);
        guard.result = Some(result.clone());
        drop(guard);
        result
    }
    fn cached_for(&self, kind: Kind, account: &Profile) -> CachedCatalog {
        let key = (kind, account.clone());
        let state = self.lock();
        let now = Instant::now();
        let version = state.version(&key);
        let entry = state.entries.get(&key);
        let fresh = entry.is_some_and(|entry| entry.is_fresh(kind, now));
        let failure = state.failures.get(&key).filter(|f| now < f.until);
        CachedCatalog {
            models: entry.map(|entry| entry.models.clone()),
            fresh,
            stale: entry.is_some() && !fresh,
            in_flight: state.flights.contains_key(&(key, version)),
            backoff_error: failure.map(|f| f.error.clone()),
            retry_at: failure.map(|f| f.until),
            auth_in_progress: is_auth_in_progress(kind, account),
            version,
        }
    }
    fn cached_models_for(&self, kind: Kind, account: &Profile) -> Option<Vec<Model>> {
        self.lock()
            .entries
            .get(&(kind, account.clone()))
            .map(|entry| entry.models.clone())
    }
    fn cached_name(&self, kind: Kind, id: &str) -> Option<String> {
        self.lock()
            .entries
            .iter()
            .filter(|((k, _), _)| *k == kind)
            .find_map(|(_, entry)| {
                entry
                    .models
                    .iter()
                    .find(|m| m.id == id)
                    .map(|m| m.name.clone())
            })
    }
    fn invalidate_all(&self, kind: Kind) {
        let mut state = self.lock();
        // A new epoch also outdates first probes no account entry records yet.
        *state.provider_epoch.entry(kind).or_default() += 1;
        state.entries.retain(|(k, _), _| *k != kind);
        state.failures.retain(|(k, _), _| *k != kind);
    }
    fn invalidate(&self, kind: Kind, account: &Profile) {
        let key = (kind, account.clone());
        let mut state = self.lock();
        *state.account_generation.entry(key.clone()).or_default() += 1;
        state.entries.remove(&key);
        state.failures.remove(&key);
    }
    fn metrics(&self) -> CatalogMetrics {
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        CatalogMetrics {
            cache_hits: load(&self.counters.cache_hits),
            cache_misses: load(&self.counters.cache_misses),
            singleflight_joins: load(&self.counters.singleflight_joins),
            cli_probes: load(&self.counters.cli_probes),
            backoff_skips: load(&self.counters.backoff_skips),
            auth_skips: load(&self.counters.auth_skips),
        }
    }
    fn expire(&self, kind: Kind, account: &Profile) -> bool {
        self.lock()
            .entries
            .get_mut(&(kind, account.clone()))
            .map(|entry| entry.expired = true)
            .is_some()
    }
    fn clear(&self) {
        let mut state = self.lock();
        for kind in Kind::ALL {
            *state.provider_epoch.entry(kind).or_default() += 1;
        }
        state.entries.clear();
        state.failures.clear();
    }
}

/// Publishes a probe's result to its waiters and, if its version is still
/// current, to the cache. Runs on drop so a panicking probe still releases
/// waiters and its flight.
struct FlightGuard<'a> {
    owner: &'a Catalogs,
    key: (Key, Version),
    id: u64,
    slot: Arc<Slot>,
    result: Option<Result<Vec<Model>, String>>,
}
impl Drop for FlightGuard<'_> {
    fn drop(&mut self) {
        let (key, version) = &self.key;
        let mut state = self.owner.lock();
        let current = state.version(key) == *version;
        match &self.result {
            Some(Ok(models)) if current => {
                state.entries.insert(
                    key.clone(),
                    Entry {
                        models: models.clone(),
                        at: Instant::now(),
                        expired: false,
                    },
                );
                state.failures.remove(key);
            }
            // The last good catalog stays; only automatic retries pause.
            Some(Err(error)) if current => {
                let streak = state.failures.get(key).map_or(1, |f| f.streak + 1);
                state.failures.insert(
                    key.clone(),
                    Failure {
                        error: error.clone(),
                        streak,
                        until: Instant::now() + backoff(streak),
                    },
                );
            }
            _ => {}
        }
        // Never remove a newer flight registered under the same key.
        if state
            .flights
            .get(&self.key)
            .is_some_and(|flight| flight.id == self.id)
        {
            state.flights.remove(&self.key);
        }
        drop(state);
        self.slot.set(
            self.result
                .take()
                .unwrap_or_else(|| Err("Model discovery failed unexpectedly".into())),
        );
    }
}

static TEST_FETCHER: RwLock<Option<Fetcher>> = RwLock::new(None);
fn global() -> &'static Catalogs {
    static GLOBAL: OnceLock<Catalogs> = OnceLock::new();
    GLOBAL.get_or_init(|| {
        Catalogs::new(Arc::new(|kind, account| {
            let fetcher = TEST_FETCHER
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            match fetcher {
                Some(fetcher) => fetcher(kind, account),
                None => fetch_models(kind, account),
            }
        }))
    })
}

/// Sign-ins in progress per account; background probes skip these accounts.
fn auth() -> MutexGuard<'static, HashMap<Key, usize>> {
    static AUTH: OnceLock<Mutex<HashMap<Key, usize>>> = OnceLock::new();
    AUTH.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}
/// Marks an account as signing in until dropped.
#[must_use]
pub struct AuthGuard(Key);
impl Drop for AuthGuard {
    fn drop(&mut self) {
        let mut auth = auth();
        if let Some(count) = auth.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 {
                auth.remove(&self.0);
            }
        }
    }
}
pub fn begin_auth(kind: Kind, account: &Profile) -> AuthGuard {
    let key = (kind, account.clone());
    *auth().entry(key.clone()).or_default() += 1;
    AuthGuard(key)
}
pub fn is_auth_in_progress(kind: Kind, account: &Profile) -> bool {
    auth().contains_key(&(kind, account.clone()))
}

/// A CLI update changes every account's catalog for that provider.
pub fn invalidate_all(kind: Kind) {
    global().invalidate_all(kind)
}
pub fn invalidate(kind: Kind, account: &Profile) {
    global().invalidate(kind, account)
}
/// A model's catalog name from any account's cached catalog, without
/// querying. Display-only: never use it to fill another account's picker.
pub fn cached_name(kind: Kind, id: &str) -> Option<String> {
    global().cached_name(kind, id)
}
/// Account-scoped catalog for immediate display while a refresh runs.
pub fn cached_models_for(kind: Kind, account: &Profile) -> Option<Vec<Model>> {
    global().cached_models_for(kind, account)
}
/// The account's cached catalog with freshness, flight and backoff state,
/// read under one lock without probing.
pub fn cached_for(kind: Kind, account: &Profile) -> CachedCatalog {
    global().cached_for(kind, account)
}
pub fn models(kind: Kind) -> Result<Vec<Model>, String> {
    models_for(kind, &Profile::default())
}
/// Blocking: call from a worker.
pub fn models_for(kind: Kind, account: &Profile) -> Result<Vec<Model>, String> {
    models_with(kind, account, FetchMode::Normal)
}
/// Blocking: call from a worker.
pub fn models_for_background(kind: Kind, account: &Profile) -> Result<Vec<Model>, String> {
    models_with(kind, account, FetchMode::Background)
}
/// Blocking: call from a worker.
pub fn models_for_force(kind: Kind, account: &Profile) -> Result<Vec<Model>, String> {
    models_with(kind, account, FetchMode::Force)
}
/// Blocking: call from a worker.
pub fn models_with(kind: Kind, account: &Profile, mode: FetchMode) -> Result<Vec<Model>, String> {
    global().models(kind, account, mode)
}
pub fn metrics() -> CatalogMetrics {
    global().metrics()
}
/// Test hook: replaces CLI probes in the shared cache (`None` restores them)
/// and forgets every cached catalog and failure.
#[doc(hidden)]
pub fn set_test_fetcher(fetcher: Option<Fetcher>) {
    *TEST_FETCHER.write().unwrap_or_else(|e| e.into_inner()) = fetcher;
    global().clear();
}
/// Test hook: makes the account's cached catalog stale (past its TTL) while
/// keeping its models, so stale-while-revalidate paths can be exercised
/// without waiting. Returns `false` when nothing is cached.
#[doc(hidden)]
pub fn expire_cached_for_test(kind: Kind, account: &Profile) -> bool {
    global().expire(kind, account)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn rows(id: &str) -> Vec<Model> {
        vec![super::super::model(id, id)]
    }
    fn profile(id: &str) -> Profile {
        Profile {
            id: id.into(),
            root: None,
        }
    }
    /// Each probe takes the next scripted result, blocking until one is sent;
    /// `Err("panic")` panics instead.
    fn scripted() -> (Arc<Catalogs>, mpsc::Sender<Result<Vec<Model>, String>>) {
        let (tx, rx) = mpsc::channel::<Result<Vec<Model>, String>>();
        let rx = Mutex::new(rx);
        let catalogs = Catalogs::new(Arc::new(move |_, _| {
            let result = rx.lock().unwrap().recv().unwrap();
            if result.as_ref().is_err_and(|e| e == "panic") {
                panic!("probe panicked");
            }
            result
        }));
        (Arc::new(catalogs), tx)
    }
    fn wait_until(mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready() {
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    fn spawn(
        catalogs: &Arc<Catalogs>,
        kind: Kind,
        account: &Profile,
        mode: FetchMode,
    ) -> std::thread::JoinHandle<Result<Vec<Model>, String>> {
        let catalogs = catalogs.clone();
        let account = account.clone();
        std::thread::spawn(move || catalogs.models(kind, &account, mode))
    }
    fn age(catalogs: &Catalogs, kind: Kind, account: &Profile, by: Duration) {
        let mut state = catalogs.lock();
        let entry = state.entries.get_mut(&(kind, account.clone())).unwrap();
        entry.at = entry.at.checked_sub(by).unwrap();
    }

    #[test]
    fn backoff_doubles_from_thirty_seconds_to_five_minutes() {
        let steps: Vec<u64> = (1..=7).map(|n| backoff(n).as_secs()).collect();
        assert_eq!(steps, [30, 60, 120, 240, 300, 300, 300]);
        assert_eq!(backoff(u32::MAX), BACKOFF_CAP);
    }

    #[test]
    fn fresh_catalogs_are_served_per_account_without_probing() {
        let (catalogs, results) = scripted();
        let (one, two) = (profile("one"), profile("two"));
        results.send(Ok(rows("one-model"))).unwrap();
        assert_eq!(
            catalogs
                .models(Kind::Codex, &one, FetchMode::Normal)
                .unwrap()[0]
                .id,
            "one-model"
        );
        assert_eq!(
            catalogs
                .models(Kind::Codex, &one, FetchMode::Background)
                .unwrap()[0]
                .id,
            "one-model"
        );
        let metrics = catalogs.metrics();
        assert_eq!((metrics.cli_probes, metrics.cache_hits), (1, 1));
        let cached = catalogs.cached_for(Kind::Codex, &one);
        assert!(cached.fresh && !cached.stale && !cached.in_flight && !cached.should_refresh());
        assert!(catalogs.cached_for(Kind::Codex, &two).models.is_none());
        assert!(catalogs.cached_for(Kind::Claude, &one).models.is_none());
        assert!(catalogs.cached_models_for(Kind::Codex, &two).is_none());
        assert_eq!(
            catalogs.cached_name(Kind::Codex, "one-model").as_deref(),
            Some("one-model")
        );
        catalogs.invalidate(Kind::Codex, &one);
        assert!(catalogs.cached_models_for(Kind::Codex, &one).is_none());
        assert_eq!(catalogs.cached_for(Kind::Codex, &one).version, (0, 1));
    }

    #[test]
    fn concurrent_requests_share_one_probe() {
        let (catalogs, results) = scripted();
        let account = profile("shared");
        let owner = spawn(&catalogs, Kind::Codex, &account, FetchMode::Background);
        wait_until(|| catalogs.cached_for(Kind::Codex, &account).in_flight);
        let joiners: Vec<_> = [
            FetchMode::Normal,
            FetchMode::Background,
            FetchMode::Force,
            FetchMode::Normal,
        ]
        .into_iter()
        .map(|mode| spawn(&catalogs, Kind::Codex, &account, mode))
        .collect();
        wait_until(|| catalogs.metrics().singleflight_joins == 4);
        // Another account is not joined to this flight.
        results.send(Ok(rows("shared-model"))).unwrap();
        assert_eq!(owner.join().unwrap().unwrap()[0].id, "shared-model");
        for joiner in joiners {
            assert_eq!(joiner.join().unwrap().unwrap()[0].id, "shared-model");
        }
        assert_eq!(catalogs.metrics().cli_probes, 1);
        assert!(!catalogs.cached_for(Kind::Codex, &account).in_flight);
        let other = spawn(&catalogs, Kind::Codex, &profile("other"), FetchMode::Normal);
        wait_until(|| catalogs.metrics().cli_probes == 2);
        results.send(Ok(rows("other-model"))).unwrap();
        assert_eq!(other.join().unwrap().unwrap()[0].id, "other-model");
    }

    #[test]
    fn a_first_probe_outdated_by_invalidate_all_stores_nothing() {
        let (catalogs, results) = scripted();
        let account = profile("first-miss");
        let owner = spawn(&catalogs, Kind::Fx, &account, FetchMode::Normal);
        wait_until(|| catalogs.cached_for(Kind::Fx, &account).in_flight);
        // The account has no entry or generation yet; the provider epoch still outdates it.
        catalogs.invalidate_all(Kind::Fx);
        assert!(!catalogs.cached_for(Kind::Fx, &account).in_flight);
        results.send(Ok(rows("pre-update"))).unwrap();
        assert_eq!(owner.join().unwrap().unwrap()[0].id, "pre-update");
        let cached = catalogs.cached_for(Kind::Fx, &account);
        assert!(cached.models.is_none());
        assert_eq!(cached.version, (1, 0));
        // Neither does an outdated failure start a backoff.
        let owner = spawn(&catalogs, Kind::Fx, &account, FetchMode::Normal);
        wait_until(|| catalogs.cached_for(Kind::Fx, &account).in_flight);
        catalogs.invalidate_all(Kind::Fx);
        results.send(Err("timed out".into())).unwrap();
        assert!(owner.join().unwrap().is_err());
        assert!(catalogs
            .cached_for(Kind::Fx, &account)
            .backoff_error
            .is_none());
        results.send(Ok(rows("post-update"))).unwrap();
        assert_eq!(
            catalogs
                .models(Kind::Fx, &account, FetchMode::Background)
                .unwrap()[0]
                .id,
            "post-update"
        );
        assert_eq!(catalogs.metrics().cli_probes, 3);
    }

    #[test]
    fn an_outdated_probe_never_removes_or_overwrites_the_newer_flight() {
        let (catalogs, results) = scripted();
        let account = profile("newer-flight");
        let old = spawn(&catalogs, Kind::Codex, &account, FetchMode::Normal);
        wait_until(|| catalogs.cached_for(Kind::Codex, &account).in_flight);
        catalogs.invalidate(Kind::Codex, &account);
        let new = spawn(&catalogs, Kind::Codex, &account, FetchMode::Normal);
        wait_until(|| catalogs.cached_for(Kind::Codex, &account).in_flight);
        results.send(Ok(rows("old"))).unwrap();
        assert_eq!(old.join().unwrap().unwrap()[0].id, "old");
        let cached = catalogs.cached_for(Kind::Codex, &account);
        assert!(cached.in_flight, "the newer flight is still registered");
        assert!(cached.models.is_none());
        // A request now joins the newer flight instead of probing a third time.
        let joiner = spawn(&catalogs, Kind::Codex, &account, FetchMode::Normal);
        wait_until(|| catalogs.metrics().singleflight_joins == 1);
        results.send(Ok(rows("new"))).unwrap();
        assert_eq!(new.join().unwrap().unwrap()[0].id, "new");
        assert_eq!(joiner.join().unwrap().unwrap()[0].id, "new");
        assert_eq!(
            catalogs.cached_models_for(Kind::Codex, &account).unwrap()[0].id,
            "new"
        );
        assert_eq!(catalogs.metrics().cli_probes, 2);
    }

    #[test]
    fn invalidating_one_account_leaves_other_accounts_and_providers() {
        let (catalogs, results) = scripted();
        let (one, two) = (profile("keep-one"), profile("keep-two"));
        for _ in 0..3 {
            results.send(Ok(rows("m"))).unwrap();
        }
        catalogs
            .models(Kind::Codex, &one, FetchMode::Normal)
            .unwrap();
        catalogs
            .models(Kind::Codex, &two, FetchMode::Normal)
            .unwrap();
        catalogs
            .models(Kind::Claude, &one, FetchMode::Normal)
            .unwrap();
        catalogs.invalidate(Kind::Codex, &one);
        assert!(catalogs.cached_for(Kind::Codex, &two).fresh);
        assert!(catalogs.cached_for(Kind::Claude, &one).fresh);
        catalogs.invalidate_all(Kind::Codex);
        assert!(catalogs.cached_for(Kind::Codex, &two).models.is_none());
        assert!(catalogs.cached_for(Kind::Claude, &one).fresh);
    }

    #[test]
    fn failures_keep_the_last_catalog_and_pause_only_background_probes() {
        let (catalogs, results) = scripted();
        let account = profile("backoff");
        results.send(Ok(rows("last-good"))).unwrap();
        catalogs
            .models(Kind::Codex, &account, FetchMode::Normal)
            .unwrap();
        age(&catalogs, Kind::Codex, &account, fresh_for(Kind::Codex));
        let cached = catalogs.cached_for(Kind::Codex, &account);
        assert!(cached.stale && !cached.fresh && cached.should_refresh());

        results.send(Err("signed out".into())).unwrap();
        let started = Instant::now();
        assert_eq!(
            catalogs
                .models(Kind::Codex, &account, FetchMode::Background)
                .unwrap_err(),
            "signed out"
        );
        let cached = catalogs.cached_for(Kind::Codex, &account);
        assert_eq!(cached.models.as_ref().unwrap()[0].id, "last-good");
        assert!(cached.stale);
        assert_eq!(cached.backoff_error.as_deref(), Some("signed out"));
        assert!(!cached.should_refresh());
        let wait = cached.retry_at.unwrap() - started;
        assert!(wait >= BACKOFF_BASE && wait < BACKOFF_BASE + Duration::from_secs(5));

        // Background requests during backoff do not start a CLI.
        assert_eq!(
            catalogs
                .models(Kind::Codex, &account, FetchMode::Background)
                .unwrap_err(),
            "signed out"
        );
        assert_eq!(catalogs.metrics().backoff_skips, 1);
        assert_eq!(catalogs.metrics().cli_probes, 2);

        // A user request still probes; a second failure doubles the pause.
        results.send(Err("still signed out".into())).unwrap();
        let started = Instant::now();
        assert!(catalogs
            .models(Kind::Codex, &account, FetchMode::Normal)
            .is_err());
        let cached = catalogs.cached_for(Kind::Codex, &account);
        let wait = cached.retry_at.unwrap() - started;
        assert!(wait >= 2 * BACKOFF_BASE && wait < 2 * BACKOFF_BASE + Duration::from_secs(5));
        assert_eq!(cached.models.as_ref().unwrap()[0].id, "last-good");

        // Force ignores and clears the pause; success clears it too.
        results.send(Ok(rows("recovered"))).unwrap();
        assert_eq!(
            catalogs
                .models(Kind::Codex, &account, FetchMode::Force)
                .unwrap()[0]
                .id,
            "recovered"
        );
        let cached = catalogs.cached_for(Kind::Codex, &account);
        assert!(cached.fresh && cached.backoff_error.is_none());
    }

    #[test]
    fn force_probes_past_a_fresh_catalog_and_invalidation_clears_backoff() {
        let (catalogs, results) = scripted();
        let account = profile("force");
        results.send(Ok(rows("a"))).unwrap();
        results.send(Ok(rows("b"))).unwrap();
        catalogs
            .models(Kind::Pi, &account, FetchMode::Normal)
            .unwrap();
        assert_eq!(
            catalogs
                .models(Kind::Pi, &account, FetchMode::Force)
                .unwrap()[0]
                .id,
            "b"
        );
        assert_eq!(catalogs.metrics().cli_probes, 2);

        results.send(Err("down".into())).unwrap();
        catalogs
            .models(Kind::Pi, &account, FetchMode::Force)
            .unwrap_err();
        assert!(catalogs
            .cached_for(Kind::Pi, &account)
            .backoff_error
            .is_some());
        catalogs.invalidate(Kind::Pi, &account);
        assert!(catalogs
            .cached_for(Kind::Pi, &account)
            .backoff_error
            .is_none());
        results.send(Err("down".into())).unwrap();
        catalogs
            .models(Kind::Pi, &account, FetchMode::Normal)
            .unwrap_err();
        catalogs.invalidate_all(Kind::Pi);
        let cached = catalogs.cached_for(Kind::Pi, &account);
        assert!(cached.backoff_error.is_none() && cached.should_refresh());
    }

    #[test]
    fn a_panicking_probe_releases_waiters_and_its_flight() {
        let (catalogs, results) = scripted();
        let account = profile("panic");
        let owner = spawn(&catalogs, Kind::Codex, &account, FetchMode::Normal);
        wait_until(|| catalogs.cached_for(Kind::Codex, &account).in_flight);
        let joiner = spawn(&catalogs, Kind::Codex, &account, FetchMode::Normal);
        wait_until(|| catalogs.metrics().singleflight_joins == 1);
        results.send(Err("panic".into())).unwrap();
        assert!(owner.join().is_err());
        assert!(joiner.join().unwrap().is_err());
        let cached = catalogs.cached_for(Kind::Codex, &account);
        assert!(!cached.in_flight && cached.backoff_error.is_none());
        results.send(Ok(rows("after"))).unwrap();
        assert_eq!(
            catalogs
                .models(Kind::Codex, &account, FetchMode::Background)
                .unwrap()[0]
                .id,
            "after"
        );
    }

    #[test]
    fn background_probes_skip_accounts_that_are_signing_in() {
        let (catalogs, results) = scripted();
        let account = profile("catalog-auth-test");
        let guard = begin_auth(Kind::Claude, &account);
        let nested = begin_auth(Kind::Claude, &account);
        assert!(catalogs.cached_for(Kind::Claude, &account).auth_in_progress);
        assert!(catalogs
            .models(Kind::Claude, &account, FetchMode::Background)
            .is_err());
        assert_eq!(catalogs.metrics().auth_skips, 1);
        assert_eq!(catalogs.metrics().cli_probes, 0);
        assert!(!is_auth_in_progress(
            Kind::Claude,
            &profile("catalog-auth-other")
        ));
        assert!(!is_auth_in_progress(Kind::Codex, &account));
        drop(guard);
        assert!(is_auth_in_progress(Kind::Claude, &account));
        drop(nested);
        assert!(!is_auth_in_progress(Kind::Claude, &account));
        results.send(Ok(rows("opus"))).unwrap();
        assert!(catalogs
            .models(Kind::Claude, &account, FetchMode::Background)
            .is_ok());
    }

    #[test]
    fn background_joins_a_running_probe_even_during_backoff() {
        let (catalogs, results) = scripted();
        let account = profile("join-past-backoff");
        results.send(Err("cold start".into())).unwrap();
        catalogs
            .models(Kind::Codex, &account, FetchMode::Normal)
            .unwrap_err();
        assert!(catalogs
            .cached_for(Kind::Codex, &account)
            .backoff_error
            .is_some());
        // A user request probes again while background retries are paused.
        let owner = spawn(&catalogs, Kind::Codex, &account, FetchMode::Normal);
        wait_until(|| catalogs.cached_for(Kind::Codex, &account).in_flight);
        let joiner = spawn(&catalogs, Kind::Codex, &account, FetchMode::Background);
        wait_until(|| catalogs.metrics().singleflight_joins == 1);
        results.send(Ok(rows("warm"))).unwrap();
        assert_eq!(owner.join().unwrap().unwrap()[0].id, "warm");
        assert_eq!(joiner.join().unwrap().unwrap()[0].id, "warm");
        let metrics = catalogs.metrics();
        assert_eq!(metrics.backoff_skips, 0, "joined instead of skipping");
        assert_eq!(metrics.cli_probes, 2);
        let cached = catalogs.cached_for(Kind::Codex, &account);
        assert!(cached.fresh && cached.backoff_error.is_none());

        // With no probe running, a background request still honours backoff.
        catalogs.invalidate(Kind::Codex, &account);
        results.send(Err("down".into())).unwrap();
        catalogs
            .models(Kind::Codex, &account, FetchMode::Normal)
            .unwrap_err();
        assert_eq!(
            catalogs
                .models(Kind::Codex, &account, FetchMode::Background)
                .unwrap_err(),
            "down"
        );
        assert_eq!(catalogs.metrics().backoff_skips, 1);
        assert_eq!(catalogs.metrics().cli_probes, 3);
    }

    #[test]
    fn expiring_a_cached_catalog_makes_it_stale_but_keeps_its_models() {
        let (catalogs, results) = scripted();
        let account = profile("expire");
        assert!(!catalogs.expire(Kind::Claude, &account), "nothing cached");
        results.send(Ok(rows("opus"))).unwrap();
        catalogs
            .models(Kind::Claude, &account, FetchMode::Normal)
            .unwrap();
        assert!(catalogs.cached_for(Kind::Claude, &account).fresh);
        assert!(catalogs.expire(Kind::Claude, &account));
        let cached = catalogs.cached_for(Kind::Claude, &account);
        assert!(cached.stale && !cached.fresh && cached.should_refresh());
        assert_eq!(cached.models.as_ref().unwrap()[0].id, "opus");
        assert!(catalogs
            .cached_for(Kind::Claude, &profile("other"))
            .models
            .is_none());
        // The next background request revalidates, and its answer is fresh.
        results.send(Ok(rows("opus-2"))).unwrap();
        assert_eq!(
            catalogs
                .models(Kind::Claude, &account, FetchMode::Background)
                .unwrap()[0]
                .id,
            "opus-2"
        );
        assert_eq!(catalogs.metrics().cli_probes, 2);
        assert!(catalogs.cached_for(Kind::Claude, &account).fresh);
    }
}
