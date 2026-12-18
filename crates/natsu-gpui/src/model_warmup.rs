// Issue 91's guarded B+ warm-up. After the first frame, one shared
// availability scan runs, then the catalogs the user is most likely to open
// next are fetched in the background: the active local session's harness,
// the model picker's last tab, recent models and favorites. Opening a local
// model picker queues the remaining installed, visible harnesses at
// concurrency 1. Background probes never exceed `MAX_BACKGROUND`; a picker's
// own discovery calls `catalog::models_for` directly and so never waits in
// this queue (natsu-core's singleflight lets it join a warm-up probe).
use gpui::{App, Global};
use natsu_core::{
    accounts::Profile,
    catalog,
    provider::{self, AvailabilitySnapshot, Kind},
};
use std::collections::VecDeque;

/// Background catalog probes running at once, across startup warm-up and
/// picker prefetch together.
pub(crate) const MAX_BACKGROUND: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tier {
    /// The active session, last tab, recents and favorites (up to `MAX_BACKGROUND`).
    Startup,
    /// The rest of a local picker's harnesses, and Fx unless it is the active
    /// session's, one at a time.
    Prefetch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Job {
    kind: Kind,
    profile: Profile,
    tier: Tier,
}

#[derive(Default)]
pub(crate) struct Warmup {
    queue: VecDeque<Job>,
    running: Vec<Job>,
    /// Quiet availability scans started here and still running.
    scanning: usize,
    /// Probes started, in order; read by tests.
    #[cfg(test)]
    started: Vec<(Kind, Tier)>,
}
impl Global for Warmup {}

/// Claude may refresh its OAuth token on every cold start, Devin runs a
/// multi-step ACP session and Dsh edits its workspace: warm them only for the
/// session that is using them. Opening or hovering them still probes.
pub(crate) fn guarded(kind: Kind) -> bool {
    matches!(kind, Kind::Claude | Kind::Devin | Kind::Dsh)
}

/// Whether background discovery may run. Unit tests never start real CLIs;
/// a test turns probing on (against injected fakes) with [`TestProbes`].
pub(crate) fn probes_enabled() -> bool {
    #[cfg(test)]
    {
        test_support::enabled()
    }
    #[cfg(not(test))]
    {
        true
    }
}

/// What startup warm-up prefers, captured on the UI thread after the first frame.
#[derive(Clone, Debug, Default)]
pub(crate) struct Interest {
    /// The active local session's harness and account.
    pub active: Option<(Kind, Profile)>,
    /// The project whose selected accounts and hidden providers apply.
    pub project: String,
    pub tab: Option<Kind>,
    pub recents: Vec<Kind>,
    pub favorites: Vec<Kind>,
    pub hidden: Vec<String>,
}
impl Interest {
    /// Reads the picker preferences; `active` and `project` come from the shell.
    pub(crate) fn from_preferences(
        active: Option<(Kind, Profile)>,
        project: String,
        cx: &App,
    ) -> Self {
        let prefs = cx.try_global::<crate::settings::Preferences>();
        let kinds = |choices: &[crate::settings::ModelChoice]| -> Vec<Kind> {
            choices
                .iter()
                .filter_map(|choice| Kind::parse(&choice.provider))
                .collect()
        };
        Self {
            active,
            tab: prefs
                .and_then(|p| p.model_picker_tab.as_deref())
                .and_then(Kind::parse),
            recents: prefs.map(|p| kinds(&p.recent_models)).unwrap_or_default(),
            favorites: prefs.map(|p| kinds(&p.favorite_models)).unwrap_or_default(),
            hidden: prefs.map(|p| p.hidden_for(&project)).unwrap_or_default(),
            project,
        }
    }
}

/// Startup targets in priority order, one per harness. Only installed,
/// visible harnesses count, and guarded ones only as the active session's.
pub(crate) fn startup_targets(
    interest: &Interest,
    snapshot: &AvailabilitySnapshot,
    profile_for: impl Fn(Kind) -> Profile,
) -> Vec<(Kind, Profile)> {
    let mut targets: Vec<(Kind, Profile)> = Vec::new();
    if let Some((kind, profile)) = &interest.active
        && snapshot.installed(*kind)
    {
        targets.push((*kind, profile.clone()));
    }
    let others = interest
        .tab
        .into_iter()
        .chain(interest.recents.iter().copied())
        .chain(interest.favorites.iter().copied());
    for kind in others {
        if targets.iter().any(|(k, _)| *k == kind)
            || guarded(kind)
            || !snapshot.installed(kind)
            || interest.hidden.iter().any(|id| id == kind.id())
        {
            continue;
        }
        targets.push((kind, profile_for(kind)));
    }
    targets
}

/// A local picker's remaining harnesses: installed, visible, unguarded, with
/// Fx (two subprocesses per catalog) last.
pub(crate) fn prefetch_targets(
    kinds: &[Kind],
    hidden: &[String],
    snapshot: &AvailabilitySnapshot,
) -> Vec<Kind> {
    let mut targets: Vec<Kind> = kinds
        .iter()
        .copied()
        .filter(|kind| {
            !guarded(*kind) && snapshot.installed(*kind) && !hidden.iter().any(|id| id == kind.id())
        })
        .collect();
    targets.sort_by_key(|kind| *kind == Kind::Fx);
    targets.dedup();
    targets
}

/// Queues background catalog probes; already queued or running accounts are
/// skipped, and startup jobs go ahead of picker prefetch.
pub(crate) fn enqueue(jobs: Vec<(Kind, Profile)>, tier: Tier, cx: &mut App) {
    if !probes_enabled() {
        return;
    }
    let warmup = cx.default_global::<Warmup>();
    for (kind, profile) in jobs {
        let job = Job {
            kind,
            profile,
            tier,
        };
        let same = |other: &Job| other.kind == job.kind && other.profile == job.profile;
        if warmup.running.iter().any(same) {
            continue;
        }
        if let Some(ix) = warmup.queue.iter().position(same) {
            // A startup request promotes a queued prefetch of the same account.
            if tier == Tier::Startup && warmup.queue[ix].tier == Tier::Prefetch {
                warmup.queue.remove(ix);
            } else {
                continue;
            }
        }
        match tier {
            Tier::Startup => {
                let at = warmup
                    .queue
                    .iter()
                    .position(|queued| queued.tier == Tier::Prefetch)
                    .unwrap_or(warmup.queue.len());
                warmup.queue.insert(at, job);
            }
            Tier::Prefetch => warmup.queue.push_back(job),
        }
    }
    pump(cx);
}

fn pump(cx: &mut App) {
    loop {
        let warmup = cx.default_global::<Warmup>();
        if warmup.running.len() >= MAX_BACKGROUND {
            return;
        }
        let prefetching = warmup.running.iter().any(|job| job.tier == Tier::Prefetch);
        let Some(ix) = warmup
            .queue
            .iter()
            .position(|job| job.tier == Tier::Startup || !prefetching)
        else {
            return;
        };
        let job = warmup.queue.remove(ix).expect("queued job");
        // Lock-only read: fresh, in flight, backing off or signing in.
        if !catalog::cached_for(job.kind, &job.profile).should_refresh() {
            continue;
        }
        warmup.running.push(job.clone());
        #[cfg(test)]
        warmup.started.push((job.kind, job.tier));
        let (kind, profile) = (job.kind, job.profile.clone());
        let work = cx.background_executor().spawn(async move {
            // Errors land in natsu-core's backoff; the picker reads them there.
            let _ = catalog::models_for_background(kind, &profile);
        });
        cx.spawn(async move |cx| {
            work.await;
            cx.update(|cx| {
                cx.default_global::<Warmup>()
                    .running
                    .retain(|running| running != &job);
                pump(cx);
            });
        })
        .detach();
    }
}

/// Startup warm-up: one shared availability scan, then the startup targets.
/// Call after the first frame; never blocks the UI thread.
pub(crate) fn start(interest: Interest, cx: &mut App) {
    if !probes_enabled() {
        return;
    }
    scan_then(cx, move |snapshot, cx| {
        let center = crate::accounts::get(cx);
        let project = interest.project.clone();
        let targets = startup_targets(&interest, &snapshot, |kind| {
            center
                .as_ref()
                .map(|center| center.read(cx).selected(kind, &project))
                .unwrap_or_default()
        });
        let (startup, prefetch) = split_tiers(&interest, targets);
        enqueue(startup, Tier::Startup, cx);
        enqueue(prefetch, Tier::Prefetch, cx);
    });
}

/// Fx starts two subprocesses per catalog, so unless it is the active
/// session's harness it waits in the serial prefetch tier.
type Jobs = Vec<(Kind, Profile)>;
/// (startup jobs, prefetch jobs).
fn split_tiers(interest: &Interest, targets: Jobs) -> (Jobs, Jobs) {
    let active = interest.active.as_ref().map(|(kind, _)| *kind);
    targets
        .into_iter()
        .partition(|(kind, _)| *kind != Kind::Fx || active == Some(Kind::Fx))
}

/// Window reactivation: refresh an expired availability snapshot quietly so a
/// CLI installed meanwhile is offered without restarting. No polling timer.
pub(crate) fn window_activated(cx: &mut App) {
    if !probes_enabled()
        || cx.default_global::<Warmup>().scanning > 0
        || provider::cached_availability().is_some_and(|snapshot| !snapshot.needs_refresh())
    {
        return;
    }
    scan_then(cx, |_, _| {});
}

/// Runs `scan_availability(false)` on a worker (joining any scan already
/// running), then `then` on the UI thread.
pub(crate) fn scan_then(cx: &mut App, then: impl FnOnce(AvailabilitySnapshot, &mut App) + 'static) {
    cx.default_global::<Warmup>().scanning += 1;
    let work = cx
        .background_executor()
        .spawn(async move { provider::scan_availability(false) });
    cx.spawn(async move |cx| {
        let snapshot = work.await;
        cx.update(|cx| {
            let warmup = cx.default_global::<Warmup>();
            warmup.scanning = warmup.scanning.saturating_sub(1);
            then(snapshot, cx);
        });
    })
    .detach();
}

/// Background probes started so far, in order.
#[cfg(test)]
pub(crate) fn started(cx: &App) -> Vec<(Kind, Tier)> {
    cx.try_global::<Warmup>()
        .map(|warmup| warmup.started.clone())
        .unwrap_or_default()
}

#[cfg(test)]
pub(crate) use test_support::TestProbes;

#[cfg(test)]
mod test_support {
    use super::*;
    use natsu_core::catalog::Model;
    use std::sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    };

    static ENABLED: AtomicBool = AtomicBool::new(false);
    static SERIAL: Mutex<()> = Mutex::new(());

    pub(super) fn enabled() -> bool {
        ENABLED.load(Ordering::SeqCst)
    }

    /// Turns background discovery on against fake CLIs: `installed` decides
    /// availability and `fetch` answers catalog probes. Holding it serializes
    /// tests that share natsu-core's process-wide caches; dropping it restores
    /// the real (never-run-in-tests) behaviour and forgets every cached answer.
    pub(crate) struct TestProbes {
        _serial: MutexGuard<'static, ()>,
    }
    impl TestProbes {
        pub(crate) fn new(
            installed: impl Fn(Kind) -> bool + Send + Sync + 'static,
            fetch: impl Fn(Kind, &Profile) -> Result<Vec<Model>, String> + Send + Sync + 'static,
        ) -> Self {
            let serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
            provider::set_availability_scanner(Some(Arc::new(installed)));
            catalog::set_test_fetcher(Some(Arc::new(fetch)));
            ENABLED.store(true, Ordering::SeqCst);
            Self { _serial: serial }
        }
    }
    impl TestProbes {
        /// Keeps the fakes but stops views from starting background work.
        pub(crate) fn pause(&self) {
            ENABLED.store(false, Ordering::SeqCst);
        }
    }
    impl Drop for TestProbes {
        fn drop(&mut self) {
            ENABLED.store(false, Ordering::SeqCst);
            provider::set_availability_scanner(None);
            catalog::set_test_fetcher(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use natsu_core::catalog::Model;
    use std::sync::{Arc, Mutex};

    pub(crate) fn model(id: &str) -> Model {
        Model {
            id: id.into(),
            name: id.into(),
            alias_target: None,
            efforts: Vec::new(),
            default_effort: None,
            fast: false,
            thinking: false,
            default: false,
            tiers: Vec::new(),
            controls: Vec::new(),
        }
    }
    fn account(id: &str) -> Profile {
        Profile {
            id: id.into(),
            root: None,
        }
    }

    #[gpui::test]
    fn startup_warms_preferences_in_order_and_guards_costly_harnesses(
        cx: &mut gpui::TestAppContext,
    ) {
        let probes: Arc<Mutex<Vec<(Kind, String)>>> = Default::default();
        let log = probes.clone();
        let _probes = TestProbes::new(
            |kind| !matches!(kind, Kind::Cursor),
            move |kind, profile| {
                log.lock().unwrap().push((kind, profile.id.clone()));
                Ok(vec![model(&format!("{}-model", kind.id()))])
            },
        );
        cx.update(|cx| {
            let interest = Interest {
                active: Some((Kind::Codex, account("work"))),
                project: "/work".into(),
                // Claude, Devin and Dsh are only ever warmed when active.
                tab: Some(Kind::Claude),
                recents: vec![Kind::Pi, Kind::Devin, Kind::Codex, Kind::Cursor],
                favorites: vec![Kind::Dsh, Kind::Fx, Kind::Grok, Kind::OpenCode, Kind::Pi],
                hidden: vec!["opencode".into()],
            };
            start(interest, cx);
        });
        cx.run_until_parked();
        let started = cx.update(|cx| started(cx));
        assert_eq!(
            started,
            vec![
                (Kind::Codex, Tier::Startup),
                (Kind::Pi, Tier::Startup),
                (Kind::Grok, Tier::Startup),
                // A favorite Fx waits in the serial prefetch tier.
                (Kind::Fx, Tier::Prefetch),
            ]
        );
        let probed = probes.lock().unwrap().clone();
        assert_eq!(probed[0], (Kind::Codex, "work".into()));
        assert_eq!(probed.len(), 4, "{probed:?}");
        assert!(catalog::cached_for(Kind::Pi, &Profile::default()).fresh);
        // A second start finds everything fresh and probes nothing.
        cx.update(|cx| {
            start(
                Interest {
                    active: Some((Kind::Codex, account("work"))),
                    recents: vec![Kind::Pi, Kind::Grok],
                    ..Default::default()
                },
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(probes_len(&probes), 4);
    }

    #[test]
    fn only_the_active_sessions_fx_is_a_startup_job() {
        let targets = vec![
            (Kind::Fx, Profile::default()),
            (Kind::Pi, Profile::default()),
        ];
        let favorite = Interest {
            active: Some((Kind::Codex, Profile::default())),
            ..Default::default()
        };
        let kinds = |jobs: Vec<(Kind, Profile)>| -> Vec<Kind> {
            jobs.into_iter().map(|(kind, _)| kind).collect()
        };
        let (startup, prefetch) = split_tiers(&favorite, targets.clone());
        assert_eq!(
            (kinds(startup), kinds(prefetch)),
            (vec![Kind::Pi], vec![Kind::Fx])
        );
        let active = Interest {
            active: Some((Kind::Fx, Profile::default())),
            ..Default::default()
        };
        let (startup, prefetch) = split_tiers(&active, targets);
        assert_eq!(kinds(startup), vec![Kind::Fx, Kind::Pi]);
        assert!(prefetch.is_empty());
    }

    fn probes_len(probes: &Arc<Mutex<Vec<(Kind, String)>>>) -> usize {
        probes.lock().unwrap().len()
    }

    #[gpui::test]
    fn active_claude_is_warmed_with_its_own_account(cx: &mut gpui::TestAppContext) {
        let probes: Arc<Mutex<Vec<(Kind, String)>>> = Default::default();
        let log = probes.clone();
        let _probes = TestProbes::new(
            |_| true,
            move |kind, profile| {
                log.lock().unwrap().push((kind, profile.id.clone()));
                Ok(vec![model("m")])
            },
        );
        cx.update(|cx| {
            start(
                Interest {
                    active: Some((Kind::Claude, account("team"))),
                    favorites: vec![Kind::Claude],
                    ..Default::default()
                },
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(
            *probes.lock().unwrap(),
            vec![(Kind::Claude, "team".to_owned())],
            "Claude's default account is never started for a favorite"
        );
        // An account that is signing in is skipped.
        let _signing_in = catalog::begin_auth(Kind::Devin, &account("x"));
        cx.update(|cx| {
            start(
                Interest {
                    active: Some((Kind::Devin, account("x"))),
                    ..Default::default()
                },
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(probes_len(&probes), 1);
    }

    #[gpui::test]
    fn background_probes_are_bounded_and_prefetch_runs_one_at_a_time(
        cx: &mut gpui::TestAppContext,
    ) {
        let _probes = TestProbes::new(|_| true, |_, _| Ok(vec![model("m")]));
        cx.update(|cx| {
            enqueue(
                [Kind::Fx, Kind::Grok, Kind::Pi]
                    .into_iter()
                    .map(|kind| (kind, Profile::default()))
                    .collect(),
                Tier::Prefetch,
                cx,
            );
            enqueue(
                vec![
                    (Kind::Codex, Profile::default()),
                    (Kind::OpenCode, Profile::default()),
                    (Kind::Omp, Profile::default()),
                ],
                Tier::Startup,
                cx,
            );
            // Synchronously: one prefetch started first, then one startup job
            // fills the budget; the rest wait with startup jobs first.
            let warmup = cx.global::<Warmup>();
            assert_eq!(warmup.running.len(), MAX_BACKGROUND);
            assert_eq!(
                warmup
                    .running
                    .iter()
                    .filter(|job| job.tier == Tier::Prefetch)
                    .count(),
                1
            );
            let queued: Vec<_> = warmup.queue.iter().map(|job| job.kind).collect();
            assert_eq!(
                queued,
                vec![Kind::OpenCode, Kind::Omp, Kind::Grok, Kind::Pi]
            );
            // Re-queueing a running or queued account adds nothing.
            enqueue(
                vec![
                    (Kind::Fx, Profile::default()),
                    (Kind::Grok, Profile::default()),
                ],
                Tier::Prefetch,
                cx,
            );
            assert_eq!(cx.global::<Warmup>().queue.len(), 4);
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let warmup = cx.global::<Warmup>();
            assert!(warmup.running.is_empty() && warmup.queue.is_empty());
            assert_eq!(warmup.started.len(), 6);
        });
    }

    /// Issue 91's after-fix numbers on this machine, against real binaries.
    /// Starts only Codex's catalog probe (never Claude, Devin or Dsh). Run:
    /// `node scripts/build-native.mjs test gpui -- --run-ignored only real_cli_timings --no-capture`
    #[test]
    #[ignore = "manual: resolves real binaries and starts Codex"]
    fn real_cli_timings() {
        use std::time::Instant;
        let time = |f: &mut dyn FnMut()| {
            let start = Instant::now();
            f();
            start.elapsed()
        };
        let mut snapshot = None;
        let full = time(&mut || snapshot = Some(provider::scan_availability(true)));
        let snapshot = snapshot.unwrap();
        let metrics = provider::availability_metrics();
        let fresh = time(&mut || {
            provider::scan_availability(false);
        });
        let cached = time(&mut || {
            provider::cached_availability();
        });
        let rescan = provider::availability_metrics();
        println!("installed: {:?}", snapshot.installed_kinds());
        println!("missing: {:?}", snapshot.missing());
        println!("forced full scan: {full:?} ({metrics:?})");
        println!("fresh scan: {fresh:?}; cached read: {cached:?}");
        println!(
            "resolve calls by the fresh scan: {}",
            rescan.resolve_calls - metrics.resolve_calls
        );
        if snapshot.installed(Kind::Codex) {
            let profile = Profile::default();
            let cold = time(&mut || {
                let _ = catalog::models_for(Kind::Codex, &profile);
            });
            let warm = time(&mut || {
                let _ = catalog::models_for(Kind::Codex, &profile);
            });
            let mut rows = 0;
            let seed = time(&mut || {
                rows = catalog::cached_for(Kind::Codex, &profile)
                    .models
                    .map_or(0, |models| models.len())
            });
            println!(
                "codex catalog: cold {cold:?}, warm {warm:?}, cached_for {seed:?} ({rows} models); {:?}",
                catalog::metrics()
            );
        }
    }

    #[test]
    fn prefetch_skips_guarded_hidden_and_missing_harnesses_and_puts_fx_last() {
        let _probes = TestProbes::new(|kind| kind != Kind::Hermes, |_, _| Ok(Vec::new()));
        let snapshot = provider::scan_availability(false);
        assert_eq!(
            prefetch_targets(&Kind::ALL, &["grok".into()], &snapshot),
            vec![
                Kind::Codex,
                Kind::Cursor,
                Kind::OpenCode,
                Kind::Pi,
                Kind::Omp,
                Kind::Antigravity,
                Kind::Fx,
            ]
        );
    }
}
