//! A process-wide snapshot of which local harness CLIs are installed, so the
//! model picker, response menu and Settings stop resolving all twelve
//! providers on every open. Reads never touch the filesystem or registry;
//! scans run on the caller's (worker) thread, one at a time, and concurrent
//! callers join the scan already running.
//!
//! Installed entries are trusted for [`INSTALLED_TTL`], missing ones for
//! [`MISSING_TTL`], so a CLI installed while Natsu runs appears quickly
//! without re-resolving the installed ones.
//!
//! Every probe, token and invalidation takes a ticket from one clock, and
//! each provider remembers the ticket of its latest fact (an invalidation or
//! a stored answer). An answer is stored only if its probe started after that
//! fact, so the answer that started last wins: a full scan that started
//! before a Retry, a record or an invalidation never writes its older answer
//! over theirs.
//!
//! "Installed" means [`super::resolve`] returned a path: a configured
//! override (except DSH, which requires a compatible version) counts even when the file is missing, so launching still reports
//! the override's error instead of hiding the provider. Catalog failures
//! (sign-in, timeout, empty catalog) never mark a provider missing.
use super::Kind;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Condvar, Mutex, MutexGuard, OnceLock, RwLock,
    },
    time::{Duration, Instant},
};

/// How long an installed provider is trusted before it is resolved again.
pub const INSTALLED_TTL: Duration = Duration::from_secs(60);
/// How long a missing provider is trusted before it is resolved again.
pub const MISSING_TTL: Duration = Duration::from_secs(30);

/// Resolves one provider; `true` when its CLI is available.
pub type Scanner = Arc<dyn Fn(Kind) -> bool + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    installed: bool,
    checked_at: Instant,
}

/// A copy of the shared availability state at one moment.
#[derive(Clone, Debug)]
pub struct AvailabilitySnapshot {
    entries: HashMap<Kind, Entry>,
    probed_at: Instant,
    epoch: u64,
    now: Instant,
}

impl AvailabilitySnapshot {
    /// Whether the provider was last seen installed. Unknown (never checked
    /// or invalidated) providers are not installed; see [`Self::known`].
    pub fn installed(&self, kind: Kind) -> bool {
        self.known(kind) == Some(true)
    }
    /// `None` until the provider has been checked since its last invalidation.
    pub fn known(&self, kind: Kind) -> Option<bool> {
        self.entries.get(&kind).map(|entry| entry.installed)
    }
    /// Providers last seen missing, in [`Kind::ALL`] order. Unknown providers
    /// are not listed, so callers never hide a provider they have not checked.
    pub fn missing(&self) -> Vec<Kind> {
        Kind::ALL
            .into_iter()
            .filter(|kind| self.known(*kind) == Some(false))
            .collect()
    }
    /// Providers last seen installed, in [`Kind::ALL`] order.
    pub fn installed_kinds(&self) -> Vec<Kind> {
        Kind::ALL
            .into_iter()
            .filter(|kind| self.installed(*kind))
            .collect()
    }
    /// Providers that are unknown or past their TTL, in [`Kind::ALL`] order.
    pub fn stale(&self) -> Vec<Kind> {
        Kind::ALL
            .into_iter()
            .filter(|kind| self.is_stale(*kind))
            .collect()
    }
    fn is_stale(&self, kind: Kind) -> bool {
        self.entries.get(&kind).is_none_or(|entry| {
            let ttl = if entry.installed {
                INSTALLED_TTL
            } else {
                MISSING_TTL
            };
            self.now.saturating_duration_since(entry.checked_at) >= ttl
        })
    }
    /// Every provider is known and within its TTL.
    pub fn is_fresh(&self) -> bool {
        !self.needs_refresh()
    }
    /// Some provider is unknown, installed for at least [`INSTALLED_TTL`] or
    /// missing for at least [`MISSING_TTL`].
    pub fn needs_refresh(&self) -> bool {
        Kind::ALL.into_iter().any(|kind| self.is_stale(kind))
    }
    /// When the oldest entry was checked (the snapshot is at least this fresh).
    pub fn probed_at(&self) -> Instant {
        self.probed_at
    }
    /// Increases on every invalidation; compare to drop results computed for
    /// an older snapshot.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}

/// Counters for tests and benchmarks; cumulative for the process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AvailabilityMetrics {
    /// Scans that resolved every provider.
    pub full_scans: u64,
    /// Scans that resolved only the stale providers.
    pub partial_scans: u64,
    /// Callers that waited for a scan already running instead of starting one.
    pub singleflight_joins: u64,
    /// Providers resolved by scans and per-provider refreshes.
    pub resolve_calls: u64,
    /// `--help` identity checks spawned for same-named binaries.
    pub identity_subprocesses: u64,
}

#[derive(Default)]
struct Counters {
    full_scans: AtomicU64,
    partial_scans: AtomicU64,
    singleflight_joins: AtomicU64,
    resolve_calls: AtomicU64,
}

/// Captured before resolving providers outside the cache (Settings); see
/// [`record_availability_since`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AvailabilityToken(u64);

#[derive(Default)]
struct State {
    entries: HashMap<Kind, Entry>,
    /// Ticket of each provider's latest fact (invalidation or stored answer);
    /// an answer is stored only if its probe's ticket is newer.
    kind_epoch: HashMap<Kind, u64>,
    /// Hands out tickets; every probe, token and invalidation takes one.
    clock: u64,
    epoch: u64,
    /// Id of the scan running now, and whether it is a forced one.
    flight: Option<(u64, bool)>,
    next_flight: u64,
    /// Bumped whenever a scan finishes, waking its joiners.
    finished: u64,
}

impl State {
    fn ticket(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }
    /// Stores an answer whose probe started at `ticket` unless the provider
    /// has a newer fact; the answer then becomes the provider's latest fact.
    fn commit(&mut self, kind: Kind, installed: bool, ticket: u64, now: Instant) -> bool {
        if self.kind_epoch.get(&kind).copied().unwrap_or(0) >= ticket {
            return false;
        }
        self.kind_epoch.insert(kind, ticket);
        self.entries.insert(
            kind,
            Entry {
                installed,
                checked_at: now,
            },
        );
        true
    }
    fn snapshot(&self, now: Instant) -> Option<AvailabilitySnapshot> {
        let probed_at = self.entries.values().map(|entry| entry.checked_at).min()?;
        Some(AvailabilitySnapshot {
            entries: self.entries.clone(),
            probed_at,
            epoch: self.epoch,
            now,
        })
    }
    fn empty_snapshot(&self, now: Instant) -> AvailabilitySnapshot {
        AvailabilitySnapshot {
            entries: HashMap::new(),
            probed_at: now,
            epoch: self.epoch,
            now,
        }
    }
}

/// One availability cache. The process shares [`global`]; tests build their
/// own with a deterministic scanner.
pub(super) struct Availability {
    state: Mutex<State>,
    done: Condvar,
    counters: Counters,
    scanner: Scanner,
    /// Clears the identity cache's negative entries on force and invalidation.
    forget_negative: fn(Option<Kind>),
}

impl Availability {
    pub(super) fn new(scanner: Scanner, forget_negative: fn(Option<Kind>)) -> Self {
        Self {
            state: Mutex::default(),
            done: Condvar::new(),
            counters: Counters::default(),
            scanner,
            forget_negative,
        }
    }
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn cached(&self) -> Option<AvailabilitySnapshot> {
        self.lock().snapshot(Instant::now())
    }
    fn probe(&self, kind: Kind) -> bool {
        self.counters.resolve_calls.fetch_add(1, Ordering::Relaxed);
        (self.scanner)(kind)
    }
    pub(super) fn scan(&self, force: bool) -> AvailabilitySnapshot {
        let mut state = self.lock();
        let (id, kinds, ticket) = loop {
            let now = Instant::now();
            if !force {
                if let Some(snapshot) = state.snapshot(now).filter(|s| s.is_fresh()) {
                    return snapshot;
                }
            }
            match state.flight {
                // Join the running scan; a forced request only joins a forced one.
                Some((_, running_force)) if !force || running_force => {
                    self.counters
                        .singleflight_joins
                        .fetch_add(1, Ordering::Relaxed);
                    let finished = state.finished;
                    while state.finished == finished {
                        state = self.done.wait(state).unwrap_or_else(|e| e.into_inner());
                    }
                    let now = Instant::now();
                    return state
                        .snapshot(now)
                        .unwrap_or_else(|| state.empty_snapshot(now));
                }
                // A forced request waits for a normal scan, then runs its own.
                Some(_) => {
                    let finished = state.finished;
                    while state.finished == finished {
                        state = self.done.wait(state).unwrap_or_else(|e| e.into_inner());
                    }
                    continue;
                }
                None => {}
            }
            let kinds: Vec<Kind> = if force {
                Kind::ALL.to_vec()
            } else {
                state
                    .snapshot(now)
                    .map_or_else(|| Kind::ALL.to_vec(), |snapshot| snapshot.stale())
            };
            state.next_flight += 1;
            let id = state.next_flight;
            state.flight = Some((id, force));
            break (id, kinds, state.ticket());
        };
        drop(state);
        let counter = if kinds.len() == Kind::ALL.len() {
            &self.counters.full_scans
        } else {
            &self.counters.partial_scans
        };
        counter.fetch_add(1, Ordering::Relaxed);
        // Ends the flight even if the scanner panics, so joiners never hang.
        let mut finish = Finish {
            owner: self,
            id,
            results: Vec::new(),
            ticket,
        };
        if force {
            (self.forget_negative)(None);
        }
        finish.results = std::thread::scope(|scope| {
            let jobs: Vec<_> = kinds
                .iter()
                .map(|kind| {
                    let kind = *kind;
                    scope.spawn(move || (kind, self.probe(kind)))
                })
                .collect();
            jobs.into_iter().filter_map(|job| job.join().ok()).collect()
        });
        drop(finish);
        let now = Instant::now();
        let state = self.lock();
        state
            .snapshot(now)
            .unwrap_or_else(|| state.empty_snapshot(now))
    }
    pub(super) fn refresh_kind(&self, kind: Kind, force: bool) -> bool {
        if force {
            (self.forget_negative)(Some(kind));
        }
        let ticket = self.lock().ticket();
        let installed = self.probe(kind);
        self.lock().commit(kind, installed, ticket, Instant::now());
        installed
    }
    pub(super) fn invalidate(&self, kind: Option<Kind>) {
        {
            let mut state = self.lock();
            state.epoch += 1;
            let ticket = state.ticket();
            let kinds: Vec<Kind> = kind.map_or_else(|| Kind::ALL.to_vec(), |kind| vec![kind]);
            for kind in kinds {
                state.kind_epoch.insert(kind, ticket);
                state.entries.remove(&kind);
            }
        }
        (self.forget_negative)(kind);
    }
    pub(super) fn token(&self) -> AvailabilityToken {
        AvailabilityToken(self.lock().ticket())
    }
    /// Stores answers resolved now; newer than any probe still running.
    pub(super) fn record(&self, entries: impl IntoIterator<Item = (Kind, bool)>) {
        let token = self.token();
        self.record_since(token, entries);
    }
    /// Stores answers resolved after `token` was taken, skipping providers
    /// invalidated or answered by a newer probe since. Returns how many landed.
    pub(super) fn record_since(
        &self,
        token: AvailabilityToken,
        entries: impl IntoIterator<Item = (Kind, bool)>,
    ) -> usize {
        let now = Instant::now();
        let mut state = self.lock();
        entries
            .into_iter()
            .filter(|(kind, installed)| state.commit(*kind, *installed, token.0, now))
            .count()
    }
    pub(super) fn metrics(&self) -> AvailabilityMetrics {
        AvailabilityMetrics {
            full_scans: self.counters.full_scans.load(Ordering::Relaxed),
            partial_scans: self.counters.partial_scans.load(Ordering::Relaxed),
            singleflight_joins: self.counters.singleflight_joins.load(Ordering::Relaxed),
            resolve_calls: self.counters.resolve_calls.load(Ordering::Relaxed),
            identity_subprocesses: super::discovery::identity_subprocesses(),
        }
    }
    #[cfg(test)]
    fn is_scanning(&self) -> bool {
        self.lock().flight.is_some()
    }
}

struct Finish<'a> {
    owner: &'a Availability,
    id: u64,
    results: Vec<(Kind, bool)>,
    ticket: u64,
}

impl Drop for Finish<'_> {
    fn drop(&mut self) {
        let now = Instant::now();
        let mut state = self.owner.lock();
        // An invalidation, Retry or record since the scan started wins over
        // the scan's older answer.
        for (kind, installed) in self.results.drain(..) {
            state.commit(kind, installed, self.ticket, now);
        }
        if state.flight.is_some_and(|(id, _)| id == self.id) {
            state.flight = None;
        }
        state.finished += 1;
        drop(state);
        self.owner.done.notify_all();
    }
}

static TEST_SCANNER: RwLock<Option<Scanner>> = RwLock::new(None);

fn default_scan(kind: Kind) -> bool {
    if let Some(scanner) = TEST_SCANNER
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        return scanner(kind);
    }
    super::resolve(kind).is_some()
}

pub(super) fn global() -> &'static Availability {
    static GLOBAL: OnceLock<Availability> = OnceLock::new();
    GLOBAL.get_or_init(|| {
        Availability::new(
            Arc::new(default_scan),
            super::discovery::clear_negative_cache,
        )
    })
}

/// The shared snapshot without probing anything; `None` before the first
/// scan or record. Safe on the UI thread.
pub fn cached_availability() -> Option<AvailabilitySnapshot> {
    global().cached()
}
/// Returns the cached snapshot when fresh (no resolve calls); otherwise
/// resolves the stale providers, or all of them with `force`, which also
/// forgets rejected same-named binaries. Concurrent callers share one scan.
/// Blocking: call from a worker.
pub fn scan_availability(force: bool) -> AvailabilitySnapshot {
    global().scan(force)
}
/// Resolves one provider now (explicit Retry) and stores the answer unless it
/// was invalidated meanwhile. `force` forgets a rejected same-named binary.
/// Blocking: call from a worker.
pub fn refresh_availability_kind(kind: Kind, force: bool) -> bool {
    global().refresh_kind(kind, force)
}
/// Forgets one provider (or all) after an install, update or path change.
pub fn invalidate_availability(kind: Option<Kind>) {
    global().invalidate(kind)
}
/// Stores answers the caller resolved just now. Prefer
/// [`record_availability_since`] when resolving took a while.
pub fn record_availability(entries: impl IntoIterator<Item = (Kind, bool)>) {
    global().record(entries)
}
/// Take before resolving providers outside the cache (Settings discovery),
/// then pass to [`record_availability_since`].
pub fn availability_token() -> AvailabilityToken {
    global().token()
}
/// Stores answers resolved after `token` was taken. A provider invalidated,
/// retried or rescanned since then keeps its newer state. Returns how many
/// answers were stored.
pub fn record_availability_since(
    token: AvailabilityToken,
    entries: impl IntoIterator<Item = (Kind, bool)>,
) -> usize {
    global().record_since(token, entries)
}
pub fn availability_metrics() -> AvailabilityMetrics {
    global().metrics()
}
/// Test hook: replaces real resolution in the shared cache (`None` restores
/// it) and forgets every cached answer.
#[doc(hidden)]
pub fn set_availability_scanner(scanner: Option<Scanner>) {
    *TEST_SCANNER.write().unwrap_or_else(|e| e.into_inner()) = scanner;
    global().invalidate(None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{atomic::AtomicBool, mpsc};

    fn noop(_: Option<Kind>) {}

    fn fixture(installed: &'static [Kind]) -> Availability {
        Availability::new(Arc::new(move |kind| installed.contains(&kind)), noop)
    }

    fn age(cache: &Availability, kind: Kind, by: Duration) {
        let mut state = cache.lock();
        let entry = state.entries.get_mut(&kind).unwrap();
        entry.checked_at = entry.checked_at.checked_sub(by).unwrap();
    }

    fn wait_until(mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready() {
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn cold_cache_has_no_snapshot_and_a_fresh_one_costs_no_resolves() {
        let cache = fixture(&[Kind::Codex, Kind::Claude]);
        assert!(cache.cached().is_none());
        let snapshot = cache.scan(false);
        assert!(snapshot.installed(Kind::Codex));
        assert!(snapshot.installed(Kind::Claude));
        assert!(!snapshot.installed(Kind::Fx));
        assert_eq!(snapshot.missing().len(), Kind::ALL.len() - 2);
        assert_eq!(snapshot.installed_kinds(), vec![Kind::Claude, Kind::Codex]);
        assert!(snapshot.is_fresh() && !snapshot.needs_refresh());
        let before = cache.metrics();
        assert_eq!(before.full_scans, 1);
        assert_eq!(before.resolve_calls, Kind::ALL.len() as u64);
        let again = cache.scan(false);
        assert_eq!(cache.metrics().resolve_calls, before.resolve_calls);
        assert_eq!(cache.metrics().full_scans, 1);
        assert!(again.installed(Kind::Codex));
        assert!(cache.cached().unwrap().is_fresh());
    }

    #[test]
    fn stale_missing_entries_are_rechecked_alone() {
        let present = Arc::new(AtomicBool::new(false));
        let seen = present.clone();
        let cache = Availability::new(
            Arc::new(move |kind| {
                kind == Kind::Codex || (kind == Kind::Fx && seen.load(Ordering::SeqCst))
            }),
            noop,
        );
        cache.scan(false);
        let base = cache.metrics().resolve_calls;
        // Missing entries expire first; installed ones are still trusted.
        for kind in cache.cached().unwrap().missing() {
            age(&cache, kind, MISSING_TTL);
        }
        let snapshot = cache.cached().unwrap();
        assert!(snapshot.needs_refresh());
        assert!(!snapshot.stale().contains(&Kind::Codex));
        present.store(true, Ordering::SeqCst);
        let snapshot = cache.scan(false);
        assert!(snapshot.installed(Kind::Fx), "a new install is found");
        assert_eq!(
            cache.metrics().resolve_calls - base,
            Kind::ALL.len() as u64 - 1
        );
        assert_eq!(cache.metrics().partial_scans, 1);
        assert_eq!(cache.metrics().full_scans, 1);
    }

    #[test]
    fn installed_entries_expire_after_their_ttl() {
        let cache = fixture(&[Kind::Codex]);
        cache.scan(false);
        age(&cache, Kind::Codex, INSTALLED_TTL - Duration::from_secs(1));
        assert!(!cache.cached().unwrap().stale().contains(&Kind::Codex));
        age(&cache, Kind::Codex, Duration::from_secs(1));
        assert_eq!(cache.cached().unwrap().stale(), vec![Kind::Codex]);
        let base = cache.metrics().resolve_calls;
        cache.scan(false);
        assert_eq!(cache.metrics().resolve_calls - base, 1);
    }

    #[test]
    fn force_rescans_everything_and_forgets_negative_identities() {
        static CLEARED: AtomicU64 = AtomicU64::new(0);
        fn count(kind: Option<Kind>) {
            assert!(kind.is_none());
            CLEARED.fetch_add(1, Ordering::SeqCst);
        }
        let cache = Availability::new(Arc::new(|_| true), count);
        cache.scan(false);
        cache.scan(true);
        assert_eq!(cache.metrics().full_scans, 2);
        assert_eq!(cache.metrics().resolve_calls, 2 * Kind::ALL.len() as u64);
        assert_eq!(CLEARED.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn concurrent_scans_join_the_running_one() {
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let cache = Arc::new(Availability::new(
            Arc::new(move |kind| {
                if kind == Kind::Claude {
                    let _ = gate.lock().unwrap().recv();
                }
                true
            }),
            noop,
        ));
        let owner = {
            let cache = cache.clone();
            std::thread::spawn(move || cache.scan(false))
        };
        wait_until(|| cache.is_scanning());
        let joiners: Vec<_> = (0..4)
            .map(|_| {
                let cache = cache.clone();
                std::thread::spawn(move || cache.scan(false))
            })
            .collect();
        wait_until(|| cache.metrics().singleflight_joins == 4);
        release.send(()).unwrap();
        assert!(owner.join().unwrap().installed(Kind::Claude));
        for joiner in joiners {
            assert!(joiner.join().unwrap().installed(Kind::Claude));
        }
        let metrics = cache.metrics();
        assert_eq!(metrics.full_scans, 1);
        assert_eq!(metrics.resolve_calls, Kind::ALL.len() as u64);
    }

    #[test]
    fn invalidation_during_a_scan_wins_over_its_older_answer() {
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let cache = Arc::new(Availability::new(
            Arc::new(move |kind| {
                if kind == Kind::Codex {
                    let _ = gate.lock().unwrap().recv();
                }
                true
            }),
            noop,
        ));
        let owner = {
            let cache = cache.clone();
            std::thread::spawn(move || cache.scan(false))
        };
        wait_until(|| cache.is_scanning());
        cache.invalidate(Some(Kind::Codex));
        release.send(()).unwrap();
        let snapshot = owner.join().unwrap();
        assert_eq!(snapshot.known(Kind::Codex), None);
        assert!(snapshot.installed(Kind::Claude), "other kinds still land");
        assert!(snapshot.needs_refresh());
        assert_eq!(snapshot.epoch(), 1);
    }

    #[test]
    fn invalidation_forgets_only_the_target_and_bumps_the_epoch() {
        static LAST: Mutex<Vec<Option<Kind>>> = Mutex::new(Vec::new());
        fn remember(kind: Option<Kind>) {
            LAST.lock().unwrap().push(kind);
        }
        let cache = Availability::new(Arc::new(|kind| kind != Kind::Fx), remember);
        cache.scan(false);
        cache.invalidate(Some(Kind::Fx));
        let snapshot = cache.cached().unwrap();
        assert_eq!(snapshot.epoch(), 1);
        assert_eq!(snapshot.known(Kind::Fx), None);
        assert!(
            !snapshot.missing().contains(&Kind::Fx),
            "unknown is not missing"
        );
        assert!(snapshot.installed(Kind::Codex));
        assert_eq!(snapshot.stale(), vec![Kind::Fx]);
        let base = cache.metrics().resolve_calls;
        cache.scan(false);
        assert_eq!(cache.metrics().resolve_calls - base, 1);
        cache.invalidate(None);
        assert!(cache.cached().is_none());
        assert_eq!(*LAST.lock().unwrap(), vec![Some(Kind::Fx), None]);
    }

    #[test]
    fn retrying_one_kind_does_not_rescan_the_rest() {
        let present = Arc::new(AtomicBool::new(false));
        let seen = present.clone();
        let cache = Availability::new(
            Arc::new(move |kind| kind == Kind::Codex || seen.load(Ordering::SeqCst)),
            noop,
        );
        cache.scan(false);
        present.store(true, Ordering::SeqCst);
        let base = cache.metrics().resolve_calls;
        assert!(cache.refresh_kind(Kind::Dsh, true));
        assert_eq!(cache.metrics().resolve_calls - base, 1);
        let snapshot = cache.cached().unwrap();
        assert!(snapshot.installed(Kind::Dsh));
        assert!(!snapshot.installed(Kind::Fx));
    }

    #[test]
    fn recorded_results_seed_the_snapshot() {
        let cache = fixture(&[]);
        cache.record(Kind::ALL.into_iter().map(|kind| (kind, kind == Kind::Pi)));
        let snapshot = cache.cached().unwrap();
        assert!(snapshot.is_fresh());
        assert!(snapshot.installed(Kind::Pi));
        cache.scan(false);
        assert_eq!(cache.metrics().resolve_calls, 0);
    }

    /// A cache whose first Hermes probe blocks until released and answers
    /// "missing"; every later probe answers "installed".
    fn blocked_hermes() -> (Arc<Availability>, mpsc::Sender<()>, Arc<AtomicU64>) {
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let calls = Arc::new(AtomicU64::new(0));
        let seen = calls.clone();
        let cache = Arc::new(Availability::new(
            Arc::new(move |kind| {
                if kind != Kind::Hermes {
                    return true;
                }
                if seen.fetch_add(1, Ordering::SeqCst) == 0 {
                    let _ = gate.lock().unwrap().recv();
                    return false;
                }
                true
            }),
            noop,
        ));
        (cache, release, calls)
    }

    #[test]
    fn an_older_scan_never_overwrites_a_newer_retry() {
        let (cache, release, calls) = blocked_hermes();
        let owner = {
            let cache = cache.clone();
            std::thread::spawn(move || cache.scan(false))
        };
        wait_until(|| calls.load(Ordering::SeqCst) == 1);
        assert!(cache.refresh_kind(Kind::Hermes, true));
        assert!(cache.cached().unwrap().installed(Kind::Hermes));
        release.send(()).unwrap();
        let snapshot = owner.join().unwrap();
        assert!(snapshot.installed(Kind::Hermes), "the Retry's answer stays");
        assert!(cache.cached().unwrap().installed(Kind::Hermes));
        assert!(snapshot.installed(Kind::Codex), "other kinds still land");
    }

    #[test]
    fn an_older_scan_never_overwrites_a_newer_record() {
        let (cache, release, calls) = blocked_hermes();
        let owner = {
            let cache = cache.clone();
            std::thread::spawn(move || cache.scan(false))
        };
        wait_until(|| calls.load(Ordering::SeqCst) == 1);
        cache.record([(Kind::Hermes, true)]);
        release.send(()).unwrap();
        assert!(owner.join().unwrap().installed(Kind::Hermes));
    }

    #[test]
    fn a_token_record_skips_kinds_that_changed_after_the_token() {
        let cache = fixture(&[Kind::Codex]);
        let token = cache.token();
        cache.invalidate(Some(Kind::Fx));
        assert!(cache.refresh_kind(Kind::Codex, false));
        // Settings resolved before the invalidation and the Retry finished.
        let stored = cache.record_since(
            token,
            [(Kind::Fx, true), (Kind::Codex, false), (Kind::Pi, true)],
        );
        assert_eq!(stored, 1);
        let snapshot = cache.cached().unwrap();
        assert_eq!(
            snapshot.known(Kind::Fx),
            None,
            "invalidated after the token"
        );
        assert!(snapshot.installed(Kind::Codex), "retried after the token");
        assert!(snapshot.installed(Kind::Pi));
        // A token taken after those changes stores normally.
        let fresh = cache.token();
        assert_eq!(cache.record_since(fresh, [(Kind::Fx, true)]), 1);
        assert!(cache.cached().unwrap().installed(Kind::Fx));
        // And an older scan started before the record cannot overwrite it.
        assert_eq!(cache.record_since(token, [(Kind::Fx, false)]), 0);
    }

    #[test]
    fn a_token_record_beats_an_older_scan_but_not_a_newer_one() {
        let (cache, release, calls) = blocked_hermes();
        let token = cache.token();
        let owner = {
            let cache = cache.clone();
            std::thread::spawn(move || cache.scan(false))
        };
        wait_until(|| calls.load(Ordering::SeqCst) == 1);
        release.send(()).unwrap();
        owner.join().unwrap();
        // The scan started after the token, so its answers are newer.
        assert_eq!(cache.record_since(token, [(Kind::Hermes, true)]), 0);
        assert_eq!(cache.cached().unwrap().known(Kind::Hermes), Some(false));
    }

    #[test]
    fn a_panicking_scanner_releases_joiners() {
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let cache = Arc::new(Availability::new(
            Arc::new(move |kind| {
                if kind == Kind::Claude {
                    let _ = gate.lock().unwrap().recv();
                    panic!("scanner failed");
                }
                true
            }),
            noop,
        ));
        let owner = {
            let cache = cache.clone();
            std::thread::spawn(move || cache.scan(false))
        };
        wait_until(|| cache.is_scanning());
        let joiner = {
            let cache = cache.clone();
            std::thread::spawn(move || cache.scan(false))
        };
        wait_until(|| cache.metrics().singleflight_joins == 1);
        release.send(()).unwrap();
        // The panicking probe is dropped; the rest of the scan still lands.
        assert!(owner.join().unwrap().installed(Kind::Codex));
        let snapshot = joiner.join().unwrap();
        assert!(!cache.is_scanning());
        assert_eq!(snapshot.known(Kind::Claude), None);
    }

    #[test]
    fn a_forced_scan_waits_for_a_normal_one_then_runs() {
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(Some(gate));
        let cache = Arc::new(Availability::new(
            Arc::new(move |kind| {
                if kind == Kind::Claude {
                    // Only the first scan blocks.
                    if let Some(gate) = gate.lock().unwrap().take() {
                        let _ = gate.recv();
                    }
                }
                true
            }),
            noop,
        ));
        let owner = {
            let cache = cache.clone();
            std::thread::spawn(move || cache.scan(false))
        };
        wait_until(|| cache.is_scanning());
        let forced = {
            let cache = cache.clone();
            std::thread::spawn(move || cache.scan(true))
        };
        std::thread::sleep(Duration::from_millis(20));
        release.send(()).unwrap();
        owner.join().unwrap();
        forced.join().unwrap();
        assert_eq!(cache.metrics().full_scans, 2);
        assert_eq!(cache.metrics().singleflight_joins, 0);
    }
}
