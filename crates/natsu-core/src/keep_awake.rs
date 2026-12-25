//! Cross-platform idle-sleep inhibition with a release grace window.
//!
//! One worker thread creates, holds and drops the OS assertion. Windows ties
//! `SetThreadExecutionState` to the calling thread, so an assertion taken on
//! one thread cannot be released from another; on Linux the D-Bus calls can
//! block, which must not happen on the UI thread.
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Default delay before releasing the OS sleep assertion after the last active
/// run finishes, so back-to-back agent turns do not thrash OS power state.
pub const DEFAULT_GRACE_PERIOD: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeepAwakeMode {
    #[default]
    Agent,
    On,
    Off,
}

impl KeepAwakeMode {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "on" => Self::On,
            "off" => Self::Off,
            _ => Self::Agent,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::On => "on",
            Self::Off => "off",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Agent => Self::On,
            Self::On => Self::Off,
            Self::Off => Self::Agent,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeepAwakeStatus {
    pub mode: KeepAwakeMode,
    /// The assertion is held, or the worker is about to take it.
    pub active: bool,
    /// The OS refused the assertion. It is tried again the next time a hold
    /// starts, not on every update.
    pub failed: bool,
}

/// Handle to an active OS idle-sleep assertion; dropping it releases the
/// assertion. It never leaves the worker thread.
pub trait SleepInhibitor {}

struct OsInhibitor {
    _awake: keepawake::KeepAwake,
}

impl SleepInhibitor for OsInhibitor {}

fn os_inhibitor() -> Result<Box<dyn SleepInhibitor>, String> {
    let awake = keepawake::Builder::default()
        .idle(true)
        .display(false)
        .sleep(false)
        .app_name("Natsu")
        .reason("Agent turn running")
        .create()
        .map_err(|error| error.to_string())?;
    Ok(Box::new(OsInhibitor { _awake: awake }))
}

struct State {
    mode: KeepAwakeMode,
    active_runs: usize,
    failed: bool,
    /// When the last run ended while an assertion was wanted.
    release_at: Option<Instant>,
    shut_down: bool,
}

impl State {
    fn requested(&self) -> bool {
        match self.mode {
            KeepAwakeMode::On => true,
            KeepAwakeMode::Agent => self.active_runs > 0,
            KeepAwakeMode::Off => false,
        }
    }

    fn wanted(&self, now: Instant) -> bool {
        !self.shut_down && (self.requested() || self.release_at.is_some_and(|at| now < at))
    }

    fn status(&self) -> KeepAwakeStatus {
        KeepAwakeStatus {
            mode: self.mode,
            active: self.wanted(Instant::now()) && !self.failed,
            failed: self.failed,
        }
    }
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

/// Keep-awake controller for the desktop. Dropping it releases the assertion.
pub struct KeepAwakeGuard {
    shared: Arc<Shared>,
    grace_period: Duration,
}

impl Default for KeepAwakeGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl KeepAwakeGuard {
    pub fn new() -> Self {
        Self::with_factory(DEFAULT_GRACE_PERIOD, os_inhibitor)
    }

    pub fn with_factory<F>(grace_period: Duration, factory: F) -> Self
    where
        F: Fn() -> Result<Box<dyn SleepInhibitor>, String> + Send + 'static,
    {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                mode: KeepAwakeMode::Agent,
                active_runs: 0,
                failed: false,
                release_at: None,
                shut_down: false,
            }),
            wake: Condvar::new(),
        });
        let worker = Arc::clone(&shared);
        if let Err(error) = std::thread::Builder::new()
            .name("natsu-keep-awake".into())
            .spawn(move || run(&worker, factory))
        {
            eprintln!("[natsu] keep-awake unavailable: {error}");
            let mut state = shared.lock();
            state.failed = true;
            state.shut_down = true;
        }
        Self {
            shared,
            grace_period,
        }
    }

    pub fn status(&self) -> KeepAwakeStatus {
        self.shared.lock().status()
    }

    /// Record the setting and how many turns run. Cheap to call repeatedly and
    /// never waits for the OS.
    pub fn sync(&self, mode: KeepAwakeMode, active_runs: usize) -> KeepAwakeStatus {
        let mut state = self.shared.lock();
        if state.shut_down || (state.mode == mode && state.active_runs == active_runs) {
            return state.status();
        }
        let now = Instant::now();
        let held = state.wanted(now);
        state.mode = mode;
        state.active_runs = active_runs;
        if state.requested() || mode == KeepAwakeMode::Off {
            state.release_at = None;
        } else if held && state.release_at.is_none() {
            state.release_at = Some(now + self.grace_period);
        }
        if !state.wanted(now) || !held {
            // A hold ended or a new one starts: a refusal may be tried again.
            state.failed = false;
        }
        self.shared.wake.notify_all();
        state.status()
    }
}

impl Drop for KeepAwakeGuard {
    /// Does not join: a blocked D-Bus call must not hold up quitting, and the
    /// OS releases the assertion with the process anyway.
    fn drop(&mut self) {
        self.shared.lock().shut_down = true;
        self.shared.wake.notify_all();
    }
}

fn run(shared: &Shared, factory: impl Fn() -> Result<Box<dyn SleepInhibitor>, String>) {
    let mut held: Option<Box<dyn SleepInhibitor>> = None;
    let mut state = shared.lock();
    loop {
        let now = Instant::now();
        let wanted = state.wanted(now);
        // OS calls run without the lock, then the state is looked at again.
        if wanted && held.is_none() && !state.failed {
            drop(state);
            let created = factory();
            state = shared.lock();
            match created {
                Ok(inhibitor) => held = Some(inhibitor),
                Err(error) => {
                    eprintln!("[natsu] keep-awake unavailable: {error}");
                    state.failed = true;
                }
            }
            continue;
        }
        if !wanted && held.is_some() {
            drop(state);
            held = None;
            state = shared.lock();
            continue;
        }
        if state.shut_down {
            return;
        }
        let deadline = state.release_at.filter(|at| now < *at);
        state = match deadline {
            Some(at) => {
                shared
                    .wake
                    .wait_timeout(state, at - now)
                    .unwrap_or_else(|poison| poison.into_inner())
                    .0
            }
            None => shared
                .wake
                .wait(state)
                .unwrap_or_else(|poison| poison.into_inner()),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::KeepAwakeMode::{Agent, Off, On};
    use super::*;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::thread::ThreadId;

    #[derive(Debug, PartialEq)]
    enum Event {
        Created(ThreadId),
        Dropped(ThreadId),
    }

    struct MockInhibitor(Sender<Event>);

    impl SleepInhibitor for MockInhibitor {}

    impl Drop for MockInhibitor {
        fn drop(&mut self) {
            let _ = self.0.send(Event::Dropped(std::thread::current().id()));
        }
    }

    fn mock_guard(grace: Duration) -> (KeepAwakeGuard, Receiver<Event>) {
        let (events, received) = channel();
        let guard = KeepAwakeGuard::with_factory(grace, move || {
            let _ = events.send(Event::Created(std::thread::current().id()));
            Ok(Box::new(MockInhibitor(events.clone())))
        });
        (guard, received)
    }

    fn next(events: &Receiver<Event>) -> Event {
        events.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    fn created(events: &Receiver<Event>) -> ThreadId {
        match next(events) {
            Event::Created(thread) => thread,
            other => panic!("expected a new assertion, got {other:?}"),
        }
    }

    fn quiet(events: &Receiver<Event>) {
        assert!(events.recv_timeout(Duration::from_millis(50)).is_err());
    }

    #[test]
    fn mode_parsing_and_cycling() {
        assert_eq!(KeepAwakeMode::default(), Agent);
        assert_eq!(KeepAwakeMode::parse("agent"), Agent);
        assert_eq!(KeepAwakeMode::parse("ON"), On);
        assert_eq!(KeepAwakeMode::parse("off"), Off);
        assert_eq!(KeepAwakeMode::parse("unknown"), Agent);
        assert_eq!(Agent.next(), On);
        assert_eq!(On.next(), Off);
        assert_eq!(Off.next(), Agent);
    }

    /// Windows only clears an assertion on the thread that took it.
    #[test]
    fn assertion_is_created_and_released_on_the_same_worker_thread() {
        let (guard, events) = mock_guard(Duration::from_millis(20));
        assert!(guard.sync(Agent, 1).active);
        let worker = created(&events);
        assert_ne!(worker, std::thread::current().id());
        guard.sync(Agent, 0);
        assert_eq!(next(&events), Event::Dropped(worker));
        assert!(!guard.status().active);

        guard.sync(On, 0);
        assert_eq!(created(&events), worker);
        assert!(!guard.sync(Off, 0).active);
        assert_eq!(next(&events), Event::Dropped(worker));

        guard.sync(On, 0);
        assert_eq!(created(&events), worker);
        drop(guard);
        assert_eq!(next(&events), Event::Dropped(worker));
    }

    #[test]
    fn one_assertion_covers_overlapping_and_back_to_back_runs() {
        let (guard, events) = mock_guard(Duration::from_secs(60));
        guard.sync(Agent, 1);
        let worker = created(&events);
        guard.sync(Agent, 2);
        guard.sync(Agent, 1);
        assert!(guard.sync(Agent, 0).active, "held during the grace period");
        assert!(guard.sync(Agent, 1).active);
        assert!(guard.sync(Agent, 0).active);
        quiet(&events);
        // Off does not wait for the grace period, even with a turn running.
        guard.sync(Agent, 1);
        assert!(!guard.sync(Off, 1).active);
        assert_eq!(next(&events), Event::Dropped(worker));
        // Leaving Off while idle has nothing to hold on to.
        assert!(!guard.sync(Agent, 0).active);
        quiet(&events);
    }

    #[test]
    fn refusal_is_reported_and_retried_only_for_the_next_hold() {
        let (attempts, attempted) = channel();
        let guard = KeepAwakeGuard::with_factory(Duration::ZERO, move || {
            attempts.send(()).unwrap();
            Err("no session bus".into())
        });
        let wait_failed = || {
            attempted.recv_timeout(Duration::from_secs(10)).unwrap();
            let start = Instant::now();
            while !guard.status().failed {
                assert!(start.elapsed() < Duration::from_secs(10));
                std::thread::yield_now();
            }
            assert!(!guard.status().active);
        };
        guard.sync(Agent, 1);
        wait_failed();
        assert!(guard.sync(Agent, 2).failed);
        assert!(guard.sync(On, 2).failed);
        assert!(attempted.recv_timeout(Duration::from_millis(50)).is_err());

        assert!(!guard.sync(Off, 2).failed);
        guard.sync(Agent, 2);
        wait_failed();
    }
}
