//! The authenticated loopback bridge. A lead's client sends one JSON line
//! `{token, namespace, action, input, requestId}` (at most 256 KiB); the app
//! receives it as a [`ControlRequest`] and answers with
//! [`ControlRequest::respond`]. Callers never get anything but the actions of
//! the run they lead.
//!
//! The host also keeps the desktop's checkout reservations: a lead's grant
//! on its checkout, members' exclusive worktrees, the turns in flight and the
//! short merge window, so no unrelated session writes where a team works.
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// Largest request line, in bytes.
pub const MAX_REQUEST: usize = 262_144;
/// How much of an oversized request is read and discarded before refusing.
const DRAIN_LIMIT: u64 = 4 * 1024 * 1024;
/// Requests waiting for the app at once, across every lead.
pub const MAX_PENDING: usize = 24;
/// How long a request waits for the app's answer.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(35);
/// Connections served at once, including unauthenticated ones.
const MAX_CONNECTIONS: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunKind {
    #[default]
    Orchestrator,
    Swarm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProtectedCheckoutRole {
    SharedLead,
    WorkerWorktree,
}

/// A checkout currently protected by an active or paused Swarm/Orchestrator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtectedCheckout {
    pub kind: RunKind,
    pub label: Option<String>,
    pub cwd: String,
    pub role: ProtectedCheckoutRole,
}

fn format_target(label: Option<&str>, display_cwd: &str) -> String {
    let label = label.map(str::trim).filter(|s| !s.is_empty());
    let cwd = display_cwd.trim();
    match (label, !cwd.is_empty()) {
        (Some(title), true) => format!("\"{title}\", {cwd}"),
        (Some(title), false) => format!("\"{title}\""),
        (None, true) => cwd.to_owned(),
        (None, false) => String::new(),
    }
}

fn lead_checkout_blocked_message(kind: RunKind, label: Option<&str>, display_cwd: &str) -> String {
    let target = format_target(label, display_cwd);
    match kind {
        RunKind::Swarm if !target.is_empty() => format!(
            "This checkout is controlled by an active swarm ({target}). Stop that swarm or switch to Plan mode before starting independent work."
        ),
        RunKind::Swarm => "This checkout is controlled by an active swarm. Stop that swarm or switch to Plan mode before starting independent work.".into(),
        RunKind::Orchestrator if !target.is_empty() => format!(
            "This checkout is controlled by an orchestrator ({target}). Stop that run or switch to Plan mode before starting independent work."
        ),
        RunKind::Orchestrator => "This checkout is controlled by an orchestrator. Stop that run or switch to Plan mode before starting independent work.".into(),
    }
}

fn worker_checkout_blocked_message(
    kind: RunKind,
    label: Option<&str>,
    display_cwd: &str,
) -> String {
    let target = format_target(label, display_cwd);
    match kind {
        RunKind::Swarm if !target.is_empty() => format!(
            "This worktree belongs to an active swarm member ({target}). Stop or finish the swarm before starting independent work here."
        ),
        RunKind::Swarm => "This worktree belongs to an active swarm member. Stop or finish the swarm before starting independent work here.".into(),
        RunKind::Orchestrator if !target.is_empty() => format!(
            "This worktree belongs to an active orchestration worker ({target}). Stop that run before starting independent work here."
        ),
        RunKind::Orchestrator => "This worktree belongs to an active orchestration worker. Stop that run before starting independent work here.".into(),
    }
}

fn already_controlled_message(kind: RunKind) -> &'static str {
    match kind {
        RunKind::Swarm => "This checkout already has an active swarm in another session",
        RunKind::Orchestrator => "This checkout already has an orchestrator in another session",
    }
}

#[derive(Clone)]
struct Grant {
    session: String,
    cwd: String,
    display_cwd: String,
    label: Option<String>,
    token: String,
    kind: RunKind,
    /// Shared-folder mode: independent write turns in `cwd` are blocked;
    /// read-only Plan turns stay allowed. In worktree mode only member
    /// worktrees and the short merge window are exclusive.
    exclusive_lead: bool,
}

#[derive(Clone)]
struct WorkerAttachment {
    lead: String,
    /// Exclusive worktree owned by this worker when apart from the lead's.
    cwd: Option<String>,
    display_cwd: Option<String>,
}

struct ActiveTurn {
    cwd: String,
    read_only: bool,
    ambient: bool,
}

#[derive(Default)]
struct Inner {
    grants: HashMap<String, Grant>,
    workers: HashMap<String, WorkerAttachment>,
    scratch: HashMap<String, PathBuf>,
    active: HashMap<String, ActiveTurn>,
    /// Target checkouts currently taking a merge.
    merging: HashSet<String>,
    pending: usize,
}

impl Inner {
    fn kind_of(&self, lead: &str) -> RunKind {
        self.grants
            .get(lead)
            .map(|grant| grant.kind)
            .unwrap_or_default()
    }

    fn label_of(&self, lead: &str) -> Option<&str> {
        self.grants
            .get(lead)
            .and_then(|grant| grant.label.as_deref())
    }

    fn enable(
        &mut self,
        session_id: &str,
        cwd: String,
        display_cwd: String,
        kind: RunKind,
        exclusive_lead: bool,
        label: Option<String>,
    ) -> Result<(), String> {
        if let Some(existing) = self
            .grants
            .values()
            .find(|grant| paths_overlap(&grant.cwd, &cwd) && grant.session != session_id)
        {
            return Err(already_controlled_message(existing.kind).into());
        }
        if let Some(worker) = self.workers.values().find(|worker| {
            worker
                .cwd
                .as_deref()
                .is_some_and(|worker_cwd| paths_overlap(worker_cwd, &cwd))
        }) {
            let worker_display = worker
                .display_cwd
                .as_deref()
                .or(worker.cwd.as_deref())
                .unwrap_or_default();
            return Err(worker_checkout_blocked_message(
                self.kind_of(&worker.lead),
                self.label_of(&worker.lead),
                worker_display,
            ));
        }
        if exclusive_lead {
            if let Some((id, _)) = self.active.iter().find(|(id, turn)| {
                *id != session_id
                    && !turn.ambient
                    && !turn.read_only
                    && paths_overlap(&turn.cwd, &cwd)
            }) {
                let target = match kind {
                    RunKind::Swarm => "starting a swarm",
                    RunKind::Orchestrator => "enabling orchestration",
                };
                return Err(format!(
                    "Another session ({id}) is running in this checkout. Stop it before {target}."
                ));
            }
        }
        self.grants.insert(
            session_id.to_owned(),
            Grant {
                session: session_id.to_owned(),
                cwd,
                display_cwd,
                label: label
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                token: format!(
                    "{}{}",
                    uuid::Uuid::new_v4().simple(),
                    uuid::Uuid::new_v4().simple()
                ),
                kind,
                exclusive_lead,
            },
        );
        Ok(())
    }

    fn disable(&mut self, session_id: &str) {
        if self.grants.remove(session_id).is_some() {
            self.workers.retain(|_, worker| worker.lead != session_id);
            let workers = &self.workers;
            self.scratch.retain(|id, _| workers.contains_key(id));
        }
    }

    fn attach_worker(
        &mut self,
        lead_id: &str,
        session_id: &str,
        cwd: Option<(String, String)>,
    ) -> Result<(), String> {
        let Some(lead) = self.grants.get(lead_id) else {
            return Err("Lead connection is inactive".into());
        };
        let exclusive = cwd.filter(|(path, _)| path != &lead.cwd);
        if let Some((worker_cwd, _)) = &exclusive {
            if let Some((id, _)) = self.active.iter().find(|(id, turn)| {
                *id != session_id && !turn.ambient && paths_overlap(&turn.cwd, worker_cwd)
            }) {
                return Err(format!(
                    "Another session ({id}) is running in this worktree. Stop it first."
                ));
            }
            if let Some((_, other)) = self.workers.iter().find(|(id, other)| {
                *id != session_id
                    && other
                        .cwd
                        .as_deref()
                        .is_some_and(|other_cwd| paths_overlap(other_cwd, worker_cwd))
            }) {
                let other_display = other
                    .display_cwd
                    .as_deref()
                    .or(other.cwd.as_deref())
                    .unwrap_or_default();
                return Err(worker_checkout_blocked_message(
                    self.kind_of(&other.lead),
                    self.label_of(&other.lead),
                    other_display,
                ));
            }
        }
        let (exclusive_cwd, display_cwd) = match exclusive {
            Some((key, display)) => (Some(key), Some(display)),
            None => (None, None),
        };
        self.workers.insert(
            session_id.to_owned(),
            WorkerAttachment {
                lead: lead_id.to_owned(),
                cwd: exclusive_cwd,
                display_cwd,
            },
        );
        Ok(())
    }

    fn release_worker_checkout(&mut self, lead_id: &str, session_id: &str) {
        if let Some(worker) = self
            .workers
            .get_mut(session_id)
            .filter(|worker| worker.lead == lead_id)
        {
            worker.cwd = None;
            worker.display_cwd = None;
        }
    }

    fn begin_merge(&mut self, cwd: &str) -> Result<(), String> {
        if self.merging.iter().any(|target| paths_overlap(target, cwd)) {
            return Err(
                "Another merge into this checkout is already in progress. Retry in a moment."
                    .into(),
            );
        }
        if let Some((id, _)) = self.active.iter().find(|(id, turn)| {
            !turn.ambient
                && !turn.read_only
                && paths_overlap(&turn.cwd, cwd)
                && !self
                    .grants
                    .get(id.as_str())
                    .is_some_and(|grant| paths_overlap(&grant.cwd, cwd))
        }) {
            return Err(format!(
                "Cannot merge while another session ({id}) is actively writing in the lead checkout. Wait for it to finish and retry merge."
            ));
        }
        self.merging.insert(cwd.to_owned());
        Ok(())
    }

    fn authorize_turn(
        &mut self,
        session_id: &str,
        cwd: String,
        read_only: bool,
        ambient: bool,
    ) -> Result<(), String> {
        // A cancelled provider can still be draining its final events. Do
        // not replace its entry: its eventual release would unlock both.
        if self.active.contains_key(session_id) {
            return Err("The previous turn is still finishing. Try again in a moment.".into());
        }
        if !ambient {
            // Worker worktrees are exclusive: nobody but the owning worker runs
            // turns there, even in Plan mode.
            if let Some(worker) = self.workers.iter().find_map(|(worker_id, worker)| {
                (worker_id != session_id
                    && worker
                        .cwd
                        .as_deref()
                        .is_some_and(|worker_cwd| paths_overlap(worker_cwd, &cwd)))
                .then_some(worker)
            }) {
                let worker_display = worker
                    .display_cwd
                    .as_deref()
                    .or(worker.cwd.as_deref())
                    .unwrap_or_default();
                return Err(worker_checkout_blocked_message(
                    self.kind_of(&worker.lead),
                    self.label_of(&worker.lead),
                    worker_display,
                ));
            }
            if !read_only
                && self
                    .merging
                    .iter()
                    .any(|target| paths_overlap(target, &cwd))
            {
                return Err(
                    "A merge into this checkout is in progress. Try again in a moment.".into(),
                );
            }
            let foreign_lead = self
                .grants
                .values()
                .find(|grant| grant.exclusive_lead && paths_overlap(&grant.cwd, &cwd))
                .filter(|lead| {
                    lead.session != session_id
                        && self
                            .workers
                            .get(session_id)
                            .map(|worker| worker.lead.as_str())
                            != Some(lead.session.as_str())
                });
            if let Some(lead) = foreign_lead.filter(|_| !read_only) {
                return Err(lead_checkout_blocked_message(
                    lead.kind,
                    lead.label.as_deref(),
                    &lead.display_cwd,
                ));
            }
        }
        self.active.insert(
            session_id.to_owned(),
            ActiveTurn {
                cwd,
                read_only,
                ambient,
            },
        );
        Ok(())
    }

    fn protected_checkouts(&self) -> Vec<ProtectedCheckout> {
        let mut out = Vec::new();
        for grant in self.grants.values() {
            if grant.exclusive_lead {
                out.push(ProtectedCheckout {
                    kind: grant.kind,
                    label: grant.label.clone(),
                    cwd: grant.display_cwd.clone(),
                    role: ProtectedCheckoutRole::SharedLead,
                });
            }
        }
        for worker in self.workers.values() {
            if let Some(cwd) = worker.display_cwd.as_ref().or(worker.cwd.as_ref()) {
                out.push(ProtectedCheckout {
                    kind: self.kind_of(&worker.lead),
                    label: self.label_of(&worker.lead).map(str::to_owned),
                    cwd: cwd.clone(),
                    role: ProtectedCheckoutRole::WorkerWorktree,
                });
            }
        }
        out.sort_by(|a, b| {
            a.cwd
                .cmp(&b.cwd)
                .then_with(|| a.role.cmp(&b.role))
                .then_with(|| a.label.cmp(&b.label))
        });
        out
    }
}

fn paths_overlap(a: &str, b: &str) -> bool {
    path_inside(a, b) || path_inside(b, a)
}

/// Whether `path` is `root` or inside it. A root that already ends with `/`
/// (`c:/`, `/`) holds everything below it.
fn path_inside(root: &str, path: &str) -> bool {
    path.strip_prefix(root)
        .is_some_and(|rest| rest.is_empty() || root.ends_with('/') || rest.starts_with('/'))
}

/// The comparison key of an existing folder: canonical, forward slashes,
/// without the `\\?\` prefix, case-folded on Windows.
fn checkout_key(path: &str) -> Result<String, String> {
    let expanded = crate::scm::expand_home(Path::new(path));
    let canonical = std::fs::canonicalize(&expanded)
        .map_err(|error| format!("Working directory {}: {error}", expanded.display()))?;
    if !canonical.is_dir() {
        return Err("Choose a project folder first".into());
    }
    Ok(comparison_path(&canonical))
}

fn comparison_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    // Only Windows has verbatim paths; elsewhere `\\?\` is an ordinary name.
    let verbatim = if cfg!(windows) {
        raw.strip_prefix(r"\\?\")
    } else {
        None
    };
    let raw = match verbatim {
        Some(rest) if rest.to_ascii_lowercase().starts_with(r"unc\") => {
            format!(r"\\{}", &rest[4..])
        }
        Some(rest) => rest.to_owned(),
        None => raw.into_owned(),
    };
    let value = raw.replace('\\', "/");
    if cfg!(windows) {
        value.to_lowercase()
    } else {
        value
    }
}

fn create_worker_scratch() -> Result<PathBuf, String> {
    let path = std::env::temp_dir().join(format!("natsu-worker-{}", uuid::Uuid::new_v4()));
    let builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder.create(&path).map_err(|error| error.to_string())?;
    // Canonical, so the member's prompt and TMP agree, but without the
    // verbatim prefix shells cannot use.
    std::fs::canonicalize(path)
        .map(|path| plain_path(&path))
        .map_err(|error| error.to_string())
}

/// One lead request for the app. Dropping it unanswered tells the client
/// the request was lost, so it retries with the same request ID.
pub struct ControlRequest {
    /// `"swarm"` for the Swarm engine, `"control"` for the Orchestrator.
    pub namespace: String,
    /// The lead whose grant the request carried.
    pub session_id: String,
    pub request_id: String,
    pub action: String,
    /// Always a JSON object.
    pub input: Value,
    reply: mpsc::Sender<Value>,
}

impl ControlRequest {
    /// Answer the client: `{"ok":true,"result":...}` or
    /// `{"ok":false,"error":"..."}`.
    pub fn respond(self, result: Result<Value, String>) {
        let response = match result {
            Ok(value) => json!({"ok": true, "result": value}),
            Err(error) => json!({"ok": false, "error": error}),
        };
        let _ = self.reply.send(response);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Wire {
    token: String,
    namespace: String,
    action: String,
    input: Value,
    request_id: String,
}

/// Stops the accept loop when the last [`ControlHost`] clone is dropped.
struct Listener {
    endpoint: String,
    stop: AtomicBool,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Wake the blocking accept so its thread sees the stop flag.
        let _ = TcpStream::connect(&self.endpoint);
    }
}

/// The app's control bridge. Cheap to clone; the listener stops when the
/// last clone is dropped.
#[derive(Clone)]
pub struct ControlHost {
    listener: Arc<Listener>,
    inner: Arc<Mutex<Inner>>,
}

/// Held while a merge preflights and writes into a target checkout; turns
/// that would write there are refused until it is dropped.
pub struct MergeGuard {
    inner: Arc<Mutex<Inner>>,
    cwd: String,
}

impl Drop for MergeGuard {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.merging.remove(&self.cwd);
        }
    }
}

impl ControlHost {
    /// Bind `127.0.0.1:0` and start serving. Requests arrive on the
    /// returned channel; answer each with [`ControlRequest::respond`].
    pub fn start() -> Result<(Self, async_channel::Receiver<ControlRequest>), String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
        let endpoint = listener
            .local_addr()
            .map_err(|error| error.to_string())?
            .to_string();
        let inner = Arc::new(Mutex::new(Inner::default()));
        let shared = Arc::new(Listener {
            endpoint,
            stop: AtomicBool::new(false),
        });
        let (tx, rx) = async_channel::bounded(MAX_PENDING);
        let weak = Arc::downgrade(&shared);
        let serving = inner.clone();
        std::thread::spawn(move || {
            let connections = Arc::new(AtomicUsize::new(0));
            for stream in listener.incoming() {
                let stopped = weak
                    .upgrade()
                    .is_none_or(|listener| listener.stop.load(Ordering::Relaxed));
                if stopped {
                    break;
                }
                let Ok(stream) = stream else { continue };
                if connections.fetch_add(1, Ordering::Relaxed) >= MAX_CONNECTIONS {
                    connections.fetch_sub(1, Ordering::Relaxed);
                    continue;
                }
                let tx = tx.clone();
                let inner = serving.clone();
                let connections = connections.clone();
                std::thread::spawn(move || {
                    serve(stream, &inner, &tx);
                    connections.fetch_sub(1, Ordering::Relaxed);
                });
            }
        });
        Ok((
            Self {
                listener: shared,
                inner,
            },
            rx,
        ))
    }

    /// `127.0.0.1:PORT`.
    pub fn endpoint(&self) -> &str {
        &self.listener.endpoint
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Inner>, String> {
        self.inner
            .lock()
            .map_err(|_| "Control service unavailable".to_owned())
    }

    /// Grant a lead control of its run in `cwd` and return the executable
    /// its client runs. `exclusive_lead` (shared-folder mode) blocks other
    /// sessions' write turns in the folder. A lead's next provider process
    /// must start after this, so it gets [`ControlHost::environment`].
    pub fn enable(
        &self,
        session_id: &str,
        cwd: &str,
        kind: RunKind,
        exclusive_lead: bool,
    ) -> Result<String, String> {
        self.enable_with_label(session_id, cwd, kind, exclusive_lead, None)
    }

    /// Grant a lead control of its run in `cwd` with an optional display label
    /// (such as the Swarm title) shown in conflict messages and protected
    /// checkout listings.
    pub fn enable_with_label(
        &self,
        session_id: &str,
        cwd: &str,
        kind: RunKind,
        exclusive_lead: bool,
        label: Option<&str>,
    ) -> Result<String, String> {
        let key = checkout_key(cwd)?;
        self.lock()?.enable(
            session_id,
            key,
            cwd.to_owned(),
            kind,
            exclusive_lead,
            label.map(str::to_owned),
        )?;
        client_executable()
    }

    /// Revoke a lead's grant and release its members' worktrees.
    pub fn disable(&self, session_id: &str) {
        if let Ok(mut inner) = self.lock() {
            inner.disable(session_id);
        }
    }

    /// Whether the session holds a grant now.
    pub fn enabled(&self, session_id: &str) -> bool {
        self.lock()
            .is_ok_and(|inner| inner.grants.contains_key(session_id))
    }

    /// Reserve a member's worktree (`cwd`, when apart from the lead's) for it
    /// alone and return its private scratch directory, created once.
    pub fn attach_worker(
        &self,
        lead_id: &str,
        session_id: &str,
        cwd: Option<&str>,
    ) -> Result<String, String> {
        let cwd = cwd
            .map(|raw| checkout_key(raw).map(|key| (key, raw.to_owned())))
            .transpose()?;
        let mut inner = self.lock()?;
        inner.attach_worker(lead_id, session_id, cwd)?;
        let scratch = match inner.scratch.get(session_id) {
            Some(path) if path.is_dir() => path.clone(),
            _ => create_worker_scratch()?,
        };
        inner.scratch.insert(session_id.to_owned(), scratch.clone());
        Ok(scratch.to_string_lossy().into_owned())
    }

    /// The member's worktree was merged or removed; it no longer reserves it.
    pub fn release_worker_checkout(&self, lead_id: &str, session_id: &str) {
        if let Ok(mut inner) = self.lock() {
            inner.release_worker_checkout(lead_id, session_id);
        }
    }

    /// Check a turn about to start in `cwd` against the reservations, and
    /// record it until [`ControlHost::turn_finished`]. `read_only`: a Plan turn.
    pub fn authorize_turn(
        &self,
        session_id: &str,
        cwd: &str,
        read_only: bool,
    ) -> Result<(), String> {
        self.authorize_turn_with_scope(session_id, cwd, read_only, false)
    }

    /// Like [`ControlHost::authorize_turn`], allowing `ambient = true` for
    /// neutral home-directory sessions (such as Mono chats, habits, and
    /// heartbeats) that do not claim exclusive ownership over their starting
    /// directory and must not block or be blocked by Swarms underneath it.
    pub fn authorize_turn_with_scope(
        &self,
        session_id: &str,
        cwd: &str,
        read_only: bool,
        ambient: bool,
    ) -> Result<(), String> {
        let cwd = checkout_key(cwd)?;
        self.lock()?
            .authorize_turn(session_id, cwd, read_only, ambient)
    }

    /// Snapshot of all checkouts currently protected by exclusive shared-folder
    /// leads or active member worktrees.
    pub fn protected_checkouts(&self) -> Vec<ProtectedCheckout> {
        self.lock()
            .map(|inner| inner.protected_checkouts())
            .unwrap_or_default()
    }

    /// Check a workspace capability against the existing reservation, without
    /// registering a second writer or widening a delegated worker's scope.
    pub fn workspace_access(
        &self,
        session: &str,
        cwd: &str,
        active: bool,
        target: Option<&str>,
    ) -> Result<bool, String> {
        let cwd = checkout_key(cwd)?;
        let target = target.map(checkout_key).transpose()?;
        let inner = self.lock()?;
        let turn = inner.active.get(session);
        if active && turn.is_none() || turn.is_some_and(|t| t.cwd != cwd) {
            return Err("Workspace turn is no longer active".into());
        }
        for path in std::iter::once(&cwd).chain(target.as_ref()) {
            if inner.workers.iter().any(|(id, w)| {
                id != session && w.cwd.as_ref().is_some_and(|p| paths_overlap(p, path))
            }) || inner.merging.iter().any(|p| paths_overlap(p, path))
                || inner.grants.values().any(|g| {
                    g.exclusive_lead && g.session != session && paths_overlap(&g.cwd, path)
                })
            {
                // Shared lead checkouts can still host read-only workers.
                return Ok(false);
            }
        }
        Ok(!inner.workers.contains_key(session) && !turn.is_some_and(|t| t.read_only))
    }

    /// Hold the reservation gate through the compare-and-swap. No provider
    /// start, merge or worker attachment can slip between check and commit.
    pub fn with_idle_workspace<T>(
        &self,
        session: &str,
        source: &str,
        target: &str,
        commit: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let paths = [checkout_key(source)?, checkout_key(target)?];
        let inner = self.lock()?;
        if inner.active.contains_key(session)
            || inner.workers.contains_key(session)
            || inner.grants.contains_key(session)
            || paths.iter().any(|path| {
                inner.merging.iter().any(|m| paths_overlap(path, m))
                    || inner
                        .workers
                        .values()
                        .any(|w| w.cwd.as_ref().is_some_and(|p| paths_overlap(p, path)))
                    || inner
                        .grants
                        .values()
                        .any(|g| g.exclusive_lead && paths_overlap(&g.cwd, path))
            })
        {
            return Err("The session or worktree is still reserved".into());
        }
        commit()
    }

    pub fn turn_finished(&self, session_id: &str) {
        if let Ok(mut inner) = self.lock() {
            inner.active.remove(session_id);
        }
    }

    /// Hold the merge window on a target checkout.
    pub fn acquire_merge_lock(&self, cwd: &str) -> Result<MergeGuard, String> {
        let key = checkout_key(cwd)?;
        self.lock()?.begin_merge(&key)?;
        Ok(MergeGuard {
            inner: self.inner.clone(),
            cwd: key,
        })
    }

    /// What a session's provider process gets: the control endpoint, token
    /// and client executable for a lead, the private temp directory for a
    /// member. Merge it into the session's `AgentSettings::environment`;
    /// provider spawn passes it through [`super::configure_child`], which
    /// removes [`super::ENV_KEYS`] from every other child.
    pub fn environment(&self, session_id: &str) -> HashMap<String, String> {
        let mut environment = HashMap::new();
        let Ok(inner) = self.lock() else {
            return environment;
        };
        if let Some(grant) = inner.grants.get(session_id) {
            environment.insert(super::ENDPOINT_ENV.into(), self.endpoint().to_owned());
            environment.insert(super::TOKEN_ENV.into(), grant.token.clone());
            if let Ok(cli) = client_executable() {
                environment.insert(super::CLI_ENV.into(), cli);
            }
        }
        if let Some(scratch) = inner.scratch.get(session_id) {
            // Temp-file helpers and shell mktemp use the private scope the
            // member's prompt names.
            let path = scratch.to_string_lossy().into_owned();
            for key in ["TMPDIR", "TMP", "TEMP"] {
                environment.insert(key.into(), path.clone());
            }
        }
        environment
    }
}

/// The executable a lead's client runs: this app.
fn client_executable() -> Result<String, String> {
    std::env::current_exe()
        .map(|path| plain_path(&path).to_string_lossy().into_owned())
        .map_err(|error| error.to_string())
}

/// `path` without Windows' `\\?\` verbatim prefix, which shells and many
/// CLIs cannot use. Elsewhere, and for verbatim forms that have no plain
/// equivalent (`\\?\Volume{..}`), the path is returned unchanged.
pub(crate) fn plain_path(path: &Path) -> PathBuf {
    if !cfg!(windows) {
        return path.to_path_buf();
    }
    let raw = path.to_string_lossy();
    match raw.strip_prefix(r"\\?\") {
        Some(rest)
            if rest
                .get(..4)
                .is_some_and(|unc| unc.eq_ignore_ascii_case(r"unc\")) =>
        {
            PathBuf::from(format!(r"\\{}", &rest[4..]))
        }
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |diff, (x, y)| diff | (x ^ y))
            == 0
}

fn read_request(stream: &mut TcpStream) -> Result<Wire, String> {
    let mut raw = String::new();
    let mut reader = BufReader::new(&mut *stream);
    reader
        .by_ref()
        .take(MAX_REQUEST as u64 + 1)
        .read_line(&mut raw)
        .map_err(|error| error.to_string())?;
    if raw.len() > MAX_REQUEST {
        // Read the rest of the line before refusing: closing a socket with
        // unread input makes macOS reset the connection, and the client
        // would never see the refusal.
        if !raw.ends_with('\n') {
            let mut rest = Vec::new();
            let _ = reader.take(DRAIN_LIMIT).read_until(b'\n', &mut rest);
        }
        return Err("Request exceeds 256 KiB".into());
    }
    let wire: Wire = serde_json::from_str(&raw).map_err(|_| "Invalid control request")?;
    if !wire.input.is_object() || wire.request_id.is_empty() || wire.request_id.len() > 128 {
        return Err("Invalid input or request ID".into());
    }
    Ok(wire)
}

fn serve(
    mut stream: TcpStream,
    inner: &Arc<Mutex<Inner>>,
    tx: &async_channel::Sender<ControlRequest>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let result = (|| -> Result<Value, String> {
        let wire = read_request(&mut stream)?;
        let session = {
            let mut host = inner.lock().map_err(|_| "Control service unavailable")?;
            if !matches!(wire.namespace.as_str(), "control" | "swarm") {
                return Err("Unknown control namespace".into());
            }
            // A Swarm lead holds the same grant; the namespace only routes
            // the request to the Swarm engine instead of the Orchestrator.
            let session = host
                .grants
                .values()
                .find(|grant| constant_time_eq(&grant.token, &wire.token))
                .map(|grant| grant.session.clone())
                .ok_or("Connection revoked or unauthorized")?;
            if host.pending >= MAX_PENDING {
                return Err("Too many pending control requests".into());
            }
            host.pending += 1;
            session
        };
        let (reply, answer) = mpsc::channel();
        let sent = tx.try_send(ControlRequest {
            namespace: wire.namespace,
            session_id: session,
            request_id: wire.request_id,
            action: wire.action,
            input: wire.input,
            reply,
        });
        let result = match sent {
            // The queue holds requests that already timed out here but the
            // app has not taken yet; they still count against the limit.
            Err(async_channel::TrySendError::Full(_)) => {
                Err("Too many pending control requests".to_owned())
            }
            Err(async_channel::TrySendError::Closed(_)) => {
                Err("Natsu executor is unavailable".to_owned())
            }
            Ok(()) => match answer.recv_timeout(REPLY_TIMEOUT) {
                Ok(value) => Ok(value),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    Err("Control request timed out. Retry with the same request ID.".into())
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    Err("Natsu dropped the request. Retry with the same request ID.".into())
                }
            },
        };
        if let Ok(mut host) = inner.lock() {
            host.pending = host.pending.saturating_sub(1);
        }
        result
    })();
    let response = result.unwrap_or_else(|error| json!({"ok": false, "error": error}));
    let _ = writeln!(stream, "{response}");
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
