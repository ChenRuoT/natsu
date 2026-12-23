//! Cross-platform refcounted idle-sleep inhibition for the Tauri desktop app.
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Condvar, Mutex};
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
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeepAwakeStatus {
    pub mode: KeepAwakeMode,
    pub active: bool,
    pub active_runs: usize,
    pub failed: bool,
}

/// Handle to an active OS idle-sleep assertion; dropping it releases the assertion.
pub trait SleepInhibitor: Send + 'static {}

struct OsInhibitor {
    _awake: keepawake::KeepAwake,
}

impl SleepInhibitor for OsInhibitor {}

type InhibitorFactory = Arc<dyn Fn() -> Result<Box<dyn SleepInhibitor>, String> + Send + Sync>;

fn default_inhibitor_factory() -> Result<Box<dyn SleepInhibitor>, String> {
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

struct GuardInner {
    mode: KeepAwakeMode,
    active_runs: usize,
    inhibitor: Option<Box<dyn SleepInhibitor>>,
    failed: bool,
    release_deadline: Option<Instant>,
    shut_down: bool,
}

impl GuardInner {
    fn should_hold(&self) -> bool {
        !self.shut_down
            && match self.mode {
                KeepAwakeMode::On => true,
                KeepAwakeMode::Agent => self.active_runs > 0,
                KeepAwakeMode::Off => false,
            }
    }

    fn status(&self) -> KeepAwakeStatus {
        KeepAwakeStatus {
            mode: self.mode,
            active: self.inhibitor.is_some(),
            active_runs: self.active_runs,
            failed: self.failed,
        }
    }
}

struct Shared {
    state: Mutex<GuardInner>,
    wake: Condvar,
    factory: InhibitorFactory,
    grace_period: Duration,
}

/// Managed Tauri state holding the process-wide idle-sleep assertion.
pub struct KeepAwakeGuard {
    shared: Arc<Shared>,
    timer_thread: Option<std::thread::JoinHandle<()>>,
}

impl Default for KeepAwakeGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl KeepAwakeGuard {
    pub fn new() -> Self {
        Self::with_factory(DEFAULT_GRACE_PERIOD, default_inhibitor_factory)
    }

    pub fn with_factory<F>(grace_period: Duration, factory: F) -> Self
    where
        F: Fn() -> Result<Box<dyn SleepInhibitor>, String> + Send + Sync + 'static,
    {
        let shared = Arc::new(Shared {
            state: Mutex::new(GuardInner {
                mode: KeepAwakeMode::Agent,
                active_runs: 0,
                inhibitor: None,
                failed: false,
                release_deadline: None,
                shut_down: false,
            }),
            wake: Condvar::new(),
            factory: Arc::new(factory),
            grace_period,
        });
        let worker_shared = Arc::clone(&shared);
        let timer_thread = std::thread::Builder::new()
            .name("natsu-keep-awake".into())
            .spawn(move || Self::timer_loop(worker_shared))
            .ok();
        Self {
            shared,
            timer_thread,
        }
    }

    fn timer_loop(shared: Arc<Shared>) {
        let mut guard = shared
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        loop {
            if guard.shut_down {
                guard.inhibitor = None;
                guard.release_deadline = None;
                break;
            }
            let Some(deadline) = guard.release_deadline else {
                guard = shared
                    .wake
                    .wait(guard)
                    .unwrap_or_else(|poison| poison.into_inner());
                continue;
            };
            let now = Instant::now();
            if now >= deadline {
                guard.release_deadline = None;
                if !guard.should_hold() {
                    guard.inhibitor = None;
                }
                continue;
            }
            let (next, _) = shared
                .wake
                .wait_timeout(guard, deadline.saturating_duration_since(now))
                .unwrap_or_else(|poison| poison.into_inner());
            guard = next;
        }
    }

    pub fn sync(&self, mode: KeepAwakeMode, active_runs: usize) -> KeepAwakeStatus {
        let mut guard = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let immediate_release = mode == KeepAwakeMode::Off;
        guard.mode = mode;
        guard.active_runs = active_runs;
        self.reconcile_locked(&mut guard, immediate_release)
    }

    pub fn shutdown(&self) {
        let mut guard = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.shut_down = true;
        guard.release_deadline = None;
        guard.inhibitor = None;
        self.shared.wake.notify_all();
    }

    fn reconcile_locked(&self, guard: &mut GuardInner, immediate_release: bool) -> KeepAwakeStatus {
        if guard.shut_down {
            guard.inhibitor = None;
            guard.release_deadline = None;
            return guard.status();
        }

        if guard.should_hold() {
            guard.release_deadline = None;
            if guard.inhibitor.is_none() {
                match (self.shared.factory)() {
                    Ok(inhibitor) => {
                        guard.inhibitor = Some(inhibitor);
                        guard.failed = false;
                    }
                    Err(error) => {
                        eprintln!("[natsu] keep-awake unavailable: {error}");
                        guard.failed = true;
                    }
                }
            }
            return guard.status();
        }

        if guard.mode == KeepAwakeMode::Off {
            guard.failed = false;
        }
        if immediate_release || self.shared.grace_period.is_zero() || guard.inhibitor.is_none() {
            guard.release_deadline = None;
            guard.inhibitor = None;
            self.shared.wake.notify_all();
        } else if guard.release_deadline.is_none() {
            guard.release_deadline = Some(Instant::now() + self.shared.grace_period);
            self.shared.wake.notify_all();
        }
        guard.status()
    }
}

impl Drop for KeepAwakeGuard {
    fn drop(&mut self) {
        self.shutdown();
        if let Some(handle) = self.timer_thread.take() {
            let _ = handle.join();
        }
    }
}

#[tauri::command]
pub fn set_keep_awake(
    state: tauri::State<'_, KeepAwakeGuard>,
    mode: String,
    active_runs: usize,
) -> KeepAwakeStatus {
    state.sync(KeepAwakeMode::parse(&mode), active_runs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MockInhibitor {
        drops: Arc<AtomicUsize>,
    }

    impl SleepInhibitor for MockInhibitor {}

    impl Drop for MockInhibitor {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn mock_guard(grace: Duration) -> (KeepAwakeGuard, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let creates = Arc::new(AtomicUsize::new(0));
        let drops = Arc::new(AtomicUsize::new(0));
        let creates_clone = Arc::clone(&creates);
        let drops_clone = Arc::clone(&drops);
        let guard = KeepAwakeGuard::with_factory(grace, move || {
            creates_clone.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(MockInhibitor {
                drops: Arc::clone(&drops_clone),
            }))
        });
        (guard, creates, drops)
    }

    #[test]
    fn sync_transitions_and_grace_cancellation() {
        let (guard, creates, drops) = mock_guard(Duration::from_millis(80));
        assert!(!guard.sync(KeepAwakeMode::Agent, 0).active);

        // Acquire when active runs > 0.
        assert!(guard.sync(KeepAwakeMode::Agent, 1).active);
        assert_eq!(creates.load(Ordering::SeqCst), 1);

        // Drop to 0: stays active during grace period.
        assert!(guard.sync(KeepAwakeMode::Agent, 0).active);
        assert_eq!(drops.load(Ordering::SeqCst), 0);

        // Rapid restart cancels grace release.
        std::thread::sleep(Duration::from_millis(30));
        assert!(guard.sync(KeepAwakeMode::Agent, 1).active);
        assert_eq!(creates.load(Ordering::SeqCst), 1);

        // Off releases immediately.
        assert!(!guard.sync(KeepAwakeMode::Off, 1).active);
        assert_eq!(drops.load(Ordering::SeqCst), 1);

        // On holds with 0 runs and Drop cleans up.
        assert!(guard.sync(KeepAwakeMode::On, 0).active);
        assert_eq!(creates.load(Ordering::SeqCst), 2);
        drop(guard);
        assert_eq!(drops.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn failure_is_non_fatal() {
        let guard = KeepAwakeGuard::with_factory(Duration::ZERO, || Err("no power manager".into()));
        let status = guard.sync(KeepAwakeMode::On, 0);
        assert!(!status.active);
        assert!(status.failed);
    }
}
