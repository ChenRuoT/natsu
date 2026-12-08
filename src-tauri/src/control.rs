//! Authenticated loopback transport. App windows own execution; callers never
//! receive arbitrary Tauri command access or direct database write access.
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

const APP_TURN_INACTIVE: &str = "Natsu app access is inactive. Use /operator once in this thread to enable it, then call the CLI during an active agent turn. Retrying this request now will not enable access.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunKind {
    #[default]
    Orchestrator,
    Swarm,
}

fn lead_checkout_blocked_message(kind: RunKind) -> &'static str {
    match kind {
        RunKind::Swarm => "This checkout is controlled by an active swarm. Stop that swarm or switch to Plan mode before starting independent work.",
        RunKind::Orchestrator => "This checkout is controlled by an orchestrator. Stop that run or switch to Plan mode before starting independent work.",
    }
}

fn worker_checkout_blocked_message(kind: RunKind) -> &'static str {
    match kind {
        RunKind::Swarm => "This worktree belongs to an active swarm member. Stop or finish the swarm before starting independent work here.",
        RunKind::Orchestrator => "This worktree belongs to an active orchestration worker. Stop that run before starting independent work here.",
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
    window: String,
    session: String,
    cwd: String,
    token: String,
    kind: RunKind,
    /// When true (shared-folder mode without isolated worktrees), independent
    /// write turns in `cwd` are blocked; read-only Plan turns stay allowed.
    /// In worktree mode (`false`), only worker worktrees and the short merge
    /// window are exclusive.
    exclusive_lead: bool,
}
#[derive(Clone)]
struct WorkerAttachment {
    lead: String,
    /// Exclusive worktree path owned by this worker when isolated from the lead checkout.
    cwd: Option<String>,
}
struct Pending {
    window: String,
    reply: mpsc::Sender<Value>,
}
struct ActiveTurn {
    window: String,
    cwd: String,
    app_allowed: bool,
    read_only: bool,
}
#[derive(Default)]
struct Inner {
    grants: HashMap<String, Grant>,
    app_grants: HashMap<String, Grant>,
    pending: HashMap<String, Pending>,
    workers: HashMap<String, WorkerAttachment>,
    scratch: HashMap<String, PathBuf>,
    active: HashMap<String, ActiveTurn>,
    /// Target checkouts currently executing an atomic `checkpoint::apply`.
    merging: HashSet<String>,
}
impl Inner {
    // Provider processes can stay alive between turns, so install the token
    // before their first spawn. request_grant still requires an opted-in turn.
    fn prepare_app_grant(&mut self, session: &str, window: &str, cwd: &str) -> bool {
        if self.workers.contains_key(session) || self.grants.contains_key(session) {
            return false;
        }
        let token = self
            .app_grants
            .get(session)
            .map(|grant| grant.token.clone())
            .unwrap_or_else(|| {
                format!(
                    "{}{}",
                    uuid::Uuid::new_v4().simple(),
                    uuid::Uuid::new_v4().simple()
                )
            });
        self.app_grants.insert(
            session.to_string(),
            Grant {
                window: window.to_string(),
                session: session.to_string(),
                cwd: cwd.to_string(),
                token,
                kind: RunKind::Orchestrator,
                exclusive_lead: false,
            },
        );
        true
    }

    fn window_sessions(&self, label: &str) -> Vec<String> {
        let leads: Vec<String> = self
            .grants
            .values()
            .filter(|grant| grant.window == label)
            .map(|grant| grant.session.clone())
            .collect();
        let mut ids = leads.clone();
        ids.extend(
            self.app_grants
                .values()
                .filter(|grant| grant.window == label)
                .map(|grant| grant.session.clone()),
        );
        ids.extend(
            self.workers
                .iter()
                .filter(|(_, worker)| leads.contains(&worker.lead))
                .map(|(id, _)| id.clone()),
        );
        ids.extend(
            self.active
                .iter()
                .filter(|(_, turn)| turn.window == label)
                .map(|(id, _)| id.clone()),
        );
        ids.sort();
        ids.dedup();
        ids
    }
    fn close_window(&mut self, label: &str) -> Vec<String> {
        let ids = self.window_sessions(label);
        self.grants.retain(|id, _| !ids.contains(id));
        self.app_grants.retain(|id, _| !ids.contains(id));
        self.workers.retain(|id, _| !ids.contains(id));
        self.scratch.retain(|id, _| !ids.contains(id));
        self.active.retain(|id, _| !ids.contains(id));
        self.pending.retain(|_, pending| {
            if pending.window != label {
                return true;
            }
            let _ = pending
                .reply
                .send(json!({"ok":false,"error":"Natsu window closed"}));
            false
        });
        ids
    }

    fn enable(
        &mut self,
        window: &str,
        session_id: &str,
        cwd: String,
        kind: RunKind,
        exclusive_lead: bool,
    ) -> Result<(), String> {
        if let Some(existing) = self.grants.values().find(|g| {
            paths_overlap(&g.cwd, &cwd) && (g.session != session_id || g.window != window)
        }) {
            return Err(already_controlled_message(existing.kind).into());
        }
        if let Some((_, worker)) = self.workers.iter().find(|(_, worker)| {
            worker
                .cwd
                .as_deref()
                .is_some_and(|worker_cwd| paths_overlap(worker_cwd, &cwd))
        }) {
            let owner_kind = self
                .grants
                .get(&worker.lead)
                .map(|grant| grant.kind)
                .unwrap_or(RunKind::Orchestrator);
            return Err(worker_checkout_blocked_message(owner_kind).into());
        }
        if exclusive_lead {
            if let Some((id, _)) = self.active.iter().find(|(id, turn)| {
                *id != session_id && !turn.read_only && paths_overlap(&turn.cwd, &cwd)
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
        // A lead may return to ordinary chat without respawning its provider.
        // Keep its app token installed but unusable until a later opted-in turn.
        self.prepare_app_grant(session_id, window, &cwd);
        self.grants.insert(
            session_id.to_string(),
            Grant {
                window: window.to_string(),
                session: session_id.to_string(),
                cwd,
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

    fn attach_worker(
        &mut self,
        window: &str,
        lead_id: &str,
        session_id: &str,
        cwd: Option<String>,
    ) -> Result<(), String> {
        let Some(lead) = self.grants.get(lead_id).filter(|g| g.window == window) else {
            return Err("Lead connection is inactive".into());
        };
        let exclusive_cwd = cwd.filter(|path| path != &lead.cwd);
        if let Some(ref worker_cwd) = exclusive_cwd {
            if let Some((id, _)) = self
                .active
                .iter()
                .find(|(id, turn)| *id != session_id && paths_overlap(&turn.cwd, worker_cwd))
            {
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
                let owner_kind = self
                    .grants
                    .get(&other.lead)
                    .map(|grant| grant.kind)
                    .unwrap_or(RunKind::Orchestrator);
                return Err(worker_checkout_blocked_message(owner_kind).into());
            }
        }
        self.workers.insert(
            session_id.to_string(),
            WorkerAttachment {
                lead: lead_id.to_string(),
                cwd: exclusive_cwd,
            },
        );
        self.app_grants.remove(session_id);
        Ok(())
    }

    fn release_worker_checkout(&mut self, window: &str, lead_id: &str, session_id: &str) {
        if self
            .grants
            .get(lead_id)
            .is_some_and(|grant| grant.window == window)
        {
            if let Some(worker) = self.workers.get_mut(session_id) {
                if worker.lead == lead_id {
                    worker.cwd = None;
                }
            }
        }
    }

    fn begin_merge(&mut self, cwd: String) -> Result<(), String> {
        if self
            .merging
            .iter()
            .any(|target| paths_overlap(target, &cwd))
        {
            return Err(
                "Another merge into this checkout is already in progress. Retry in a moment."
                    .into(),
            );
        }
        if let Some((id, _)) = self.active.iter().find(|(id, turn)| {
            !turn.read_only
                && paths_overlap(&turn.cwd, &cwd)
                && !self
                    .grants
                    .get(id.as_str())
                    .is_some_and(|grant| paths_overlap(&grant.cwd, &cwd))
        }) {
            return Err(format!(
                "Cannot merge while another session ({id}) is actively writing in the lead checkout. Wait for it to finish and retry merge."
            ));
        }
        self.merging.insert(cwd);
        Ok(())
    }

    fn authorize_turn(
        &mut self,
        window: &str,
        session_id: &str,
        cwd: String,
        app_access: bool,
        read_only: bool,
    ) -> Result<(), String> {
        // Worker worktrees are exclusive and ephemeral: nobody except the owning
        // worker may run turns there, even in Plan mode.
        if let Some((_, worker)) = self.workers.iter().find(|(worker_id, worker)| {
            *worker_id != session_id
                && worker
                    .cwd
                    .as_deref()
                    .is_some_and(|worker_cwd| paths_overlap(worker_cwd, &cwd))
        }) {
            let kind = self
                .grants
                .get(&worker.lead)
                .map(|grant| grant.kind)
                .unwrap_or(RunKind::Orchestrator);
            return Err(worker_checkout_blocked_message(kind).into());
        }
        if !read_only
            && self
                .merging
                .iter()
                .any(|target| paths_overlap(target, &cwd))
        {
            return Err("A merge into this checkout is in progress. Try again in a moment.".into());
        }
        let foreign_exclusive_lead = self
            .grants
            .values()
            .find(|grant| grant.exclusive_lead && paths_overlap(&grant.cwd, &cwd))
            .filter(|lead| {
                lead.window != window
                    || (lead.session != session_id
                        && self.workers.get(session_id).map(|w| w.lead.as_str())
                            != Some(lead.session.as_str()))
            });
        if let Some(lead) = foreign_exclusive_lead {
            if !read_only {
                return Err(lead_checkout_blocked_message(lead.kind).into());
            }
        }
        let foreign_read_only = foreign_exclusive_lead.is_some();
        let eligible = self.prepare_app_grant(session_id, window, &cwd);
        let app_allowed = app_access && eligible && !foreign_read_only;
        self.active.insert(
            session_id.to_string(),
            ActiveTurn {
                window: window.to_string(),
                cwd,
                app_allowed,
                read_only,
            },
        );
        Ok(())
    }
}
#[derive(Clone)]
pub struct ControlHost {
    endpoint: String,
    inner: Arc<Mutex<Inner>>,
}

/// Short RAII lock held while `checkpoint::apply` preflights and writes merged
/// worker files into a target checkout.
pub(crate) struct MergeGuard {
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
    pub(crate) fn acquire_merge_lock(&self, cwd: &Path) -> Result<MergeGuard, String> {
        let canonical = std::fs::canonicalize(cwd)
            .map_err(|e| format!("Target checkout {}: {e}", cwd.display()))?;
        let key = comparison_path(&canonical);
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Control service unavailable".to_string())?;
        inner.begin_merge(key.clone())?;
        Ok(MergeGuard {
            inner: self.inner.clone(),
            cwd: key,
        })
    }
}

fn paths_overlap(a: &str, b: &str) -> bool {
    a == b || a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
}

/** Windows paths compare case-insensitively; POSIX paths must retain case. */
fn comparison_path(path: &Path) -> String {
    let value = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        value.to_lowercase()
    } else {
        value
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    token: String,
    namespace: String,
    action: String,
    input: Value,
    request_id: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    id: String,
    namespace: String,
    session_id: String,
    request_id: String,
    action: String,
    input: Value,
}

fn request_grant(host: &Inner, namespace: &str, token: &str) -> Result<Grant, String> {
    let grant = match namespace {
        // A Swarm lead holds the same grant; the namespace only routes the
        // request to the Swarm engine instead of the Orchestrator.
        "control" | "swarm" => host.grants.values().find(|grant| grant.token == token),
        "app" => host.app_grants.values().find(|grant| grant.token == token),
        _ => return Err("Unknown control namespace".into()),
    }
    .cloned()
    .ok_or("Connection revoked or unauthorized")?;
    if namespace == "app"
        && (host.grants.contains_key(&grant.session)
            || host.workers.contains_key(&grant.session)
            || !host
                .active
                .get(&grant.session)
                .is_some_and(|turn| turn.window == grant.window && turn.app_allowed))
    {
        return Err(APP_TURN_INACTIVE.into());
    }
    Ok(grant)
}

pub fn init(app: &AppHandle) -> Result<(), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let endpoint = listener
        .local_addr()
        .map_err(|e| e.to_string())?
        .to_string();
    let inner = Arc::new(Mutex::new(Inner::default()));
    app.manage(ControlHost {
        endpoint,
        inner: inner.clone(),
    });
    let app = app.clone();
    std::thread::spawn(move || {
        // Limit concurrent readers, including unauthenticated sockets.
        let (tx, rx) = mpsc::sync_channel::<TcpStream>(32);
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..8 {
            let rx = rx.clone();
            let app = app.clone();
            let inner = inner.clone();
            std::thread::spawn(move || loop {
                let stream = match rx.lock() {
                    Ok(rx) => rx.recv(),
                    Err(_) => return,
                };
                let Ok(stream) = stream else { return };
                serve(stream, &app, &inner);
            });
        }
        for stream in listener.incoming().flatten() {
            let _ = tx.try_send(stream);
        }
    });
    Ok(())
}

fn serve(mut stream: TcpStream, app: &AppHandle, inner: &Arc<Mutex<Inner>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let result = (|| -> Result<Value, String> {
        let mut raw = String::new();
        BufReader::new(&mut stream)
            .take(262_145)
            .read_line(&mut raw)
            .map_err(|e| e.to_string())?;
        if raw.len() > 262_144 {
            return Err("Request exceeds 256 KiB".into());
        }
        let request: Request = serde_json::from_str(&raw).map_err(|_| "Invalid control request")?;
        if !request.input.is_object()
            || request.request_id.is_empty()
            || request.request_id.len() > 128
        {
            return Err("Invalid input or request ID".into());
        }
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = mpsc::channel();
        let grant = {
            let mut host = inner.lock().map_err(|_| "Control service unavailable")?;
            let grant = request_grant(&host, &request.namespace, &request.token)?;
            if host.pending.len() >= 24 {
                return Err("Too many pending control requests".into());
            }
            host.pending.insert(
                id.clone(),
                Pending {
                    window: grant.window.clone(),
                    reply: tx,
                },
            );
            grant
        };
        let event = Event {
            id: id.clone(),
            namespace: request.namespace,
            session_id: grant.session,
            request_id: request.request_id,
            action: request.action,
            input: request.input,
        };
        let delivered = app.emit_to(grant.window.as_str(), "natsu-control-request", event);
        let result = if delivered.is_err() {
            Err("Natsu executor is unavailable".into())
        } else {
            rx.recv_timeout(Duration::from_secs(35))
                .map_err(|_| "Control request timed out. Retry with the same request ID.".into())
        };
        if let Ok(mut host) = inner.lock() {
            host.pending.remove(&id);
        }
        result
    })();
    let response = result.unwrap_or_else(|error| {
        if error == APP_TURN_INACTIVE {
            json!({"ok": false, "error": error, "retryable": false})
        } else {
            json!({"ok": false, "error": error})
        }
    });
    let _ = writeln!(stream, "{response}");
}

#[tauri::command]
pub fn control_enable(
    window: WebviewWindow,
    host: State<'_, ControlHost>,
    session_id: String,
    cwd: String,
    kind: Option<RunKind>,
    exclusive_lead: Option<bool>,
) -> Result<String, String> {
    let cwd = std::fs::canonicalize(crate::fs::expand_home(&cwd)).map_err(|e| e.to_string())?;
    if !cwd.is_dir() {
        return Err("Choose a project folder first".into());
    }
    let cwd = comparison_path(&cwd);
    let mut inner = host
        .inner
        .lock()
        .map_err(|_| "Control service unavailable")?;
    inner.enable(
        window.label(),
        &session_id,
        cwd,
        kind.unwrap_or_default(),
        exclusive_lead.unwrap_or(true),
    )?;
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(executable.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn control_disable(
    window: WebviewWindow,
    host: State<'_, ControlHost>,
    session_id: String,
) -> Result<(), String> {
    let mut inner = host
        .inner
        .lock()
        .map_err(|_| "Control service unavailable")?;
    if inner
        .grants
        .get(&session_id)
        .is_some_and(|g| g.window == window.label())
    {
        inner.grants.remove(&session_id);
        inner.workers.retain(|_, worker| worker.lead != session_id);
        let workers = inner.workers.clone();
        inner.scratch.retain(|id, _| workers.contains_key(id));
    }
    Ok(())
}

#[tauri::command]
pub fn control_attach_worker(
    window: WebviewWindow,
    host: State<'_, ControlHost>,
    lead_id: String,
    session_id: String,
    cwd: Option<String>,
) -> Result<String, String> {
    let worker_cwd = match cwd {
        Some(raw) => {
            let workdir = crate::fs::expand_home(&raw);
            let canonical = std::fs::canonicalize(&workdir)
                .map_err(|e| format!("Working directory {}: {e}", workdir.display()))?;
            Some(comparison_path(&canonical))
        }
        None => None,
    };
    let mut inner = host
        .inner
        .lock()
        .map_err(|_| "Control service unavailable")?;
    inner.attach_worker(window.label(), &lead_id, &session_id, worker_cwd)?;
    let scratch = match inner.scratch.get(&session_id) {
        Some(path) if path.is_dir() => path.clone(),
        _ => create_worker_scratch()?,
    };
    inner.scratch.insert(session_id, scratch.clone());
    Ok(scratch.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn control_release_worker_checkout(
    window: WebviewWindow,
    host: State<'_, ControlHost>,
    lead_id: String,
    session_id: String,
) -> Result<(), String> {
    let mut inner = host
        .inner
        .lock()
        .map_err(|_| "Control service unavailable")?;
    inner.release_worker_checkout(window.label(), &lead_id, &session_id);
    Ok(())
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
    builder.create(&path).map_err(|e| e.to_string())?;
    std::fs::canonicalize(path).map_err(|e| e.to_string())
}

fn configure_worker_scratch(cmd: &mut Command, path: &Path) {
    // Native temp-file helpers and shell mktemp use the same private scope
    // that is named in the worker's assignment prompt.
    cmd.env("TMPDIR", path).env("TMP", path).env("TEMP", path);
}

#[tauri::command]
pub fn control_authorize_turn(
    window: WebviewWindow,
    host: State<'_, ControlHost>,
    session_id: String,
    cwd: String,
    app_access: bool,
    read_only: Option<bool>,
) -> Result<(), String> {
    let workdir = crate::fs::expand_home(&cwd);
    let cwd = std::fs::canonicalize(&workdir)
        .map_err(|e| format!("Working directory {}: {e}", workdir.display()))?;
    let cwd = comparison_path(&cwd);
    let mut inner = host
        .inner
        .lock()
        .map_err(|_| "Control service unavailable")?;
    inner.authorize_turn(
        window.label(),
        &session_id,
        cwd,
        app_access,
        read_only.unwrap_or(false),
    )
}

#[tauri::command]
pub fn control_turn_finished(host: State<'_, ControlHost>, session_id: String) {
    if let Ok(mut inner) = host.inner.lock() {
        inner.active.remove(&session_id);
    }
}

pub fn window_closed(app: &AppHandle, label: &str) {
    let host = app.state::<ControlHost>();
    let ids = {
        let Ok(inner) = host.inner.lock() else { return };
        inner.window_sessions(label)
    };
    for id in &ids {
        crate::harness::kill_session_children(&app.state::<crate::harness::HarnessHost>(), id);
    }
    if let Ok(mut inner) = host.inner.lock() {
        inner.close_window(label);
    };
}

pub fn configure_child(app: &AppHandle, child_id: &str, cmd: &mut Command) {
    let session_id = crate::harness::owning_session(child_id);
    cmd.env_remove("NATSU_CONTROL_ENDPOINT")
        .env_remove("NATSU_CONTROL_TOKEN")
        .env_remove("NATSU_APP_ENDPOINT")
        .env_remove("NATSU_APP_TOKEN");
    let Some(host) = app.try_state::<ControlHost>() else {
        return;
    };
    if let Ok(inner) = host.inner.lock() {
        if let Some(grant) = inner.grants.get(session_id) {
            cmd.env("NATSU_CONTROL_ENDPOINT", &host.endpoint)
                .env("NATSU_CONTROL_TOKEN", &grant.token);
        }
        if let Some(grant) = inner.app_grants.get(session_id) {
            cmd.env("NATSU_APP_ENDPOINT", &host.endpoint)
                .env("NATSU_APP_TOKEN", &grant.token);
        }
        if let Some(scratch) = inner.scratch.get(session_id) {
            configure_worker_scratch(cmd, scratch);
        }
    };
}

#[tauri::command]
pub fn app_cli_path() -> Result<String, String> {
    std::env::current_exe()
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn control_reply(
    window: WebviewWindow,
    host: State<'_, ControlHost>,
    id: String,
    response: Value,
) -> Result<(), String> {
    let mut inner = host
        .inner
        .lock()
        .map_err(|_| "Control service unavailable")?;
    if inner
        .pending
        .get(&id)
        .is_some_and(|p| p.window == window.label())
    {
        if let Some(pending) = inner.pending.remove(&id) {
            let _ = pending.reply.send(response);
        }
    }
    Ok(())
}

#[tauri::command]
pub fn control_save(
    store: State<'_, crate::session_store::SessionStore>,
    lead_id: String,
    state: String,
) -> Result<(), String> {
    if state.len() > 8_000_000 {
        return Err("Orchestration history is too large".into());
    }
    let run: Value = serde_json::from_str(&state).map_err(|_| "Invalid run state")?;
    let conn = store.lock_conn()?;
    crate::session_store::save_orchestration(&conn, &lead_id, &run).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn control_load(
    store: State<'_, crate::session_store::SessionStore>,
    lead_id: String,
) -> Result<Option<String>, String> {
    use rusqlite::OptionalExtension;
    store
        .lock_conn()?
        .query_row(
            "SELECT state FROM orchestration_runs WHERE lead_id=?1",
            [lead_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())
}

fn resolve_scope(root: &Path, value: &str) -> Result<String, String> {
    let path = Path::new(value);
    if value.is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
    {
        return Err("Write scopes must be project-relative paths without '..'".into());
    }
    let root = std::fs::canonicalize(root).map_err(|e| e.to_string())?;
    let mut existing = root.join(path);
    let mut missing = Vec::new();
    while !existing.exists() {
        missing.push(existing.file_name().ok_or("Invalid scope")?.to_os_string());
        if !existing.pop() {
            return Err("Invalid scope".into());
        }
    }
    existing = std::fs::canonicalize(existing).map_err(|e| e.to_string())?;
    if !existing.starts_with(&root) {
        return Err("Write scope points outside the project".into());
    }
    for part in missing.into_iter().rev() {
        existing.push(part);
    }
    Ok(comparison_path(&existing))
}

/// Resolve reported writes as well as scopes: aliases and symlinks must not
/// turn a private scratch directory into an exemption for another worker's files.
#[tauri::command]
pub fn control_write_path(path: String) -> Result<String, String> {
    let path = Path::new(&path);
    if !path.is_absolute() {
        return Err("Reported write paths must be absolute".into());
    }
    let mut existing = path;
    let mut missing = Vec::new();
    while !existing.exists() {
        // A dangling symlink cannot be treated as a new ordinary file.
        if std::fs::symlink_metadata(existing).is_ok() {
            return Err("Reported write path contains a dangling symlink".into());
        }
        missing.push(
            existing
                .file_name()
                .ok_or("Invalid write path")?
                .to_os_string(),
        );
        existing = existing.parent().ok_or("Invalid write path")?;
    }
    let mut resolved = std::fs::canonicalize(existing).map_err(|e| e.to_string())?;
    for part in missing.into_iter().rev() {
        resolved.push(part);
    }
    Ok(resolved.to_string_lossy().replace('\\', "/"))
}

#[tauri::command]
pub fn control_scopes(cwd: String, files: Vec<String>) -> Result<Vec<String>, String> {
    if files.len() > 64 {
        return Err("At most 64 write scopes per task".into());
    }
    files
        .iter()
        .map(|file| {
            resolve_scope(&crate::fs::expand_home(&cwd), file)
                .map_err(|error| format!("Invalid write scope \"{file}\": {error}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn app_tokens_are_bound_to_active_turns_and_cannot_control_orchestration() {
        let mut inner = Inner::default();
        inner.app_grants.insert(
            "ordinary".into(),
            Grant {
                window: "main".into(),
                session: "ordinary".into(),
                cwd: "/repo".into(),
                token: "app-token".into(),
                kind: RunKind::Orchestrator,
                exclusive_lead: false,
            },
        );
        assert!(matches!(
            request_grant(&inner, "app", "app-token"),
            Err(error) if error == APP_TURN_INACTIVE
        ));
        inner.active.insert(
            "ordinary".into(),
            ActiveTurn {
                window: "main".into(),
                cwd: "/repo".into(),
                app_allowed: true,
                read_only: false,
            },
        );
        assert!(request_grant(&inner, "app", "app-token").is_ok());
        assert!(request_grant(&inner, "control", "app-token").is_err());
        assert!(request_grant(&inner, "swarm", "app-token").is_err());
        inner.active.get_mut("ordinary").unwrap().app_allowed = false;
        assert!(request_grant(&inner, "app", "app-token").is_err());
        inner.active.remove("ordinary");
        assert!(request_grant(&inner, "app", "app-token").is_err());
    }
    #[test]
    fn app_token_survives_normal_turns_but_only_works_when_opted_in() {
        let mut inner = Inner::default();
        assert!(inner.prepare_app_grant("ordinary", "main", "/repo"));
        let token = inner.app_grants["ordinary"].token.clone();
        inner.active.insert(
            "ordinary".into(),
            ActiveTurn {
                window: "main".into(),
                cwd: "/repo".into(),
                app_allowed: false,
                read_only: false,
            },
        );
        assert!(request_grant(&inner, "app", &token).is_err());
        assert!(inner.prepare_app_grant("ordinary", "main", "/repo"));
        assert_eq!(inner.app_grants["ordinary"].token, token);
        inner.grants.insert(
            "ordinary".into(),
            Grant {
                window: "main".into(),
                session: "ordinary".into(),
                cwd: "/repo".into(),
                token: "control-token".into(),
                kind: RunKind::Orchestrator,
                exclusive_lead: false,
            },
        );
        assert!(!inner.prepare_app_grant("ordinary", "main", "/repo"));
        inner.active.get_mut("ordinary").unwrap().app_allowed = true;
        assert!(request_grant(&inner, "app", &token).is_err());
        inner.grants.remove("ordinary");
        assert!(inner.prepare_app_grant("ordinary", "main", "/repo"));
        assert_eq!(inner.app_grants["ordinary"].token, token);
        inner.active.get_mut("ordinary").unwrap().app_allowed = true;
        assert!(request_grant(&inner, "app", &token).is_ok());
        inner.active.remove("ordinary");
        assert!(request_grant(&inner, "app", &token).is_err());
    }
    #[cfg(not(windows))]
    #[test]
    fn comparison_keys_preserve_posix_case() {
        assert_eq!(comparison_path(Path::new("/tmp/Foo")), "/tmp/Foo");
        assert_ne!(
            comparison_path(Path::new("/tmp/Foo")),
            comparison_path(Path::new("/tmp/foo"))
        );
    }

    #[test]
    fn workers_get_distinct_private_scratch_and_matching_temp_environment() {
        let first = create_worker_scratch().unwrap();
        let second = create_worker_scratch().unwrap();
        assert_ne!(first, second);
        assert!(first.is_absolute());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&first).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        let mut cmd = Command::new("unused");
        configure_worker_scratch(&mut cmd, &first);
        for key in ["TMPDIR", "TMP", "TEMP"] {
            assert!(cmd
                .get_envs()
                .any(|(name, value)| name == key && value == Some(first.as_os_str())));
        }
        let new_file = first.join("new/helper.py");
        assert_eq!(
            control_write_path(new_file.to_string_lossy().into_owned()).unwrap(),
            new_file.to_string_lossy().replace('\\', "/")
        );
        assert!(control_write_path("relative.py".into()).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&second, first.join("escape")).unwrap();
            let resolved = control_write_path(
                first
                    .join("escape/helper.py")
                    .to_string_lossy()
                    .into_owned(),
            )
            .unwrap();
            assert_eq!(resolved, second.join("helper.py").to_string_lossy());
            std::os::unix::fs::symlink(first.join("missing"), first.join("dangling")).unwrap();
            assert!(control_write_path(
                first
                    .join("dangling/helper.py")
                    .to_string_lossy()
                    .into_owned()
            )
            .is_err());
        }
        std::fs::remove_dir_all(first).unwrap();
        std::fs::remove_dir_all(second).unwrap();
    }

    #[test]
    fn numbered_children_take_their_sessions_grant() {
        assert_eq!(crate::harness::owning_session("lead-1#3"), "lead-1");
        assert_eq!(crate::harness::owning_session("lead-1"), "lead-1");
        assert_eq!(
            crate::harness::owning_session("lead-1#other"),
            "lead-1#other"
        );
    }

    #[test]
    fn closing_a_window_releases_ordinary_turns_and_owned_orchestration() {
        let mut inner = Inner::default();
        for (id, window) in [
            ("ordinary", "closing"),
            ("lead", "closing"),
            ("other", "open"),
        ] {
            inner.active.insert(
                id.into(),
                ActiveTurn {
                    window: window.into(),
                    cwd: format!("/{id}"),
                    app_allowed: false,
                    read_only: false,
                },
            );
        }
        for (id, window) in [("lead", "closing"), ("other", "open")] {
            inner.grants.insert(
                id.into(),
                Grant {
                    window: window.into(),
                    session: id.into(),
                    cwd: format!("/{id}"),
                    token: id.into(),
                    kind: RunKind::Orchestrator,
                    exclusive_lead: false,
                },
            );
        }
        inner.workers.insert(
            "worker".into(),
            WorkerAttachment {
                lead: "lead".into(),
                cwd: Some("/wt/worker".into()),
            },
        );
        inner.workers.insert(
            "other-worker".into(),
            WorkerAttachment {
                lead: "other".into(),
                cwd: Some("/wt/other".into()),
            },
        );
        let (reply, response) = mpsc::channel();
        inner.pending.insert(
            "pending".into(),
            Pending {
                window: "closing".into(),
                reply,
            },
        );
        let (reply, other_response) = mpsc::channel();
        inner.pending.insert(
            "other-pending".into(),
            Pending {
                window: "open".into(),
                reply,
            },
        );

        assert_eq!(
            inner.close_window("closing"),
            ["lead", "ordinary", "worker"]
        );
        assert_eq!(inner.active.len(), 1);
        assert_eq!(inner.active["other"].window, "open");
        assert_eq!(inner.grants.len(), 1);
        assert!(inner.grants.contains_key("other"));
        assert_eq!(inner.workers.len(), 1);
        assert_eq!(inner.workers["other-worker"].lead, "other");
        assert_eq!(response.try_recv().unwrap()["ok"], false);
        assert!(other_response.try_recv().is_err());
        assert!(inner.pending.contains_key("other-pending"));
        assert!(inner.close_window("closing").is_empty());
    }

    #[test]
    fn scopes_reject_escape_and_resolve_new_files() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&root).unwrap();
        assert!(resolve_scope(&root, "../escape").is_err());
        assert!(resolve_scope(&root, "/absolute").is_err());
        assert!(control_scopes(
            root.to_string_lossy().into_owned(),
            vec!["../escape".into()]
        )
        .unwrap_err()
        .contains("Invalid write scope \"../escape\""));
        assert!(resolve_scope(&root, "src/new.ts")
            .unwrap()
            .ends_with("/src/new.ts"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(std::env::temp_dir(), root.join("outside")).unwrap();
            assert!(resolve_scope(&root, "outside/file").is_err());
        }
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn checkout_reservations_include_nested_folders() {
        assert!(paths_overlap("/repo", "/repo/src"));
        assert!(paths_overlap("/repo/src", "/repo"));
        assert!(!paths_overlap("/repo", "/repo2"));
    }

    #[test]
    fn worker_worktrees_are_exclusive_while_shared_lead_allows_plan_and_worktree_lead_allows_writes(
    ) {
        let mut inner = Inner::default();
        // Shared-folder mode locks the lead checkout against writes, while allowing Plan turns.
        inner
            .enable("main", "lead", "/repo".into(), RunKind::Swarm, true)
            .unwrap();
        inner
            .attach_worker("main", "lead", "writer", Some("/repo-wt/writer".into()))
            .unwrap();
        // A shared read-only member shares the lead checkout and must not lock out the lead.
        inner
            .attach_worker("main", "lead", "reader", Some("/repo".into()))
            .unwrap();
        assert!(inner.workers["reader"].cwd.is_none());

        // Ordinary write turns in a shared-mode lead checkout are blocked with a Swarm message.
        let err = inner
            .authorize_turn("main", "outsider", "/repo".into(), false, false)
            .unwrap_err();
        assert!(err.contains("active swarm"));
        assert!(err.contains("Plan mode"));

        // Read-only (Plan) turns in the lead checkout are allowed, even from another window,
        // and never receive app_allowed.
        inner
            .authorize_turn("other", "planner", "/repo/src".into(), true, true)
            .unwrap();
        assert!(!inner.active["planner"].app_allowed);
        assert!(inner.active["planner"].read_only);

        // Worker exclusive worktrees reject every other session — including read-only turns,
        // sibling workers, and the lead itself — while allowing the owning worker.
        for (session, read_only) in [
            ("outsider", false),
            ("outsider", true),
            ("reader", false),
            ("lead", false),
        ] {
            let err = inner
                .authorize_turn(
                    "main",
                    session,
                    "/repo-wt/writer/sub".into(),
                    false,
                    read_only,
                )
                .unwrap_err();
            assert!(err.contains("active swarm member"));
        }
        inner
            .authorize_turn("main", "writer", "/repo-wt/writer".into(), false, false)
            .unwrap();

        // Starting another orchestration inside an active worker's worktree is rejected.
        let err = inner
            .enable(
                "main",
                "other-lead",
                "/repo-wt/writer".into(),
                RunKind::Orchestrator,
                false,
            )
            .unwrap_err();
        assert!(err.contains("active swarm member"));

        // Releasing the worker checkout unlocks that worktree path.
        inner.active.remove("writer");
        inner.release_worker_checkout("main", "lead", "writer");
        inner
            .authorize_turn("main", "outsider", "/repo-wt/writer".into(), false, false)
            .unwrap();
    }

    #[test]
    fn worktree_mode_allows_independent_lead_writes_and_short_merge_lock_guards_apply() {
        let mut inner = Inner::default();
        inner
            .enable("main", "lead", "/repo".into(), RunKind::Swarm, false)
            .unwrap();
        // Lead itself may be in an active turn when it invokes `natsu swarm merge`.
        inner
            .authorize_turn("main", "lead", "/repo".into(), false, false)
            .unwrap();

        // Independent sessions may freely run write turns in the lead checkout in worktree mode.
        inner
            .authorize_turn("main", "outsider", "/repo/src".into(), false, false)
            .unwrap();

        // While an independent writer is active in the lead checkout, merge refuses cleanly.
        let err = inner.begin_merge("/repo".into()).unwrap_err();
        assert!(err.contains("actively writing"));

        // Once the independent writer finishes, merge acquires the short lock (ignoring the
        // owning lead's own active turn, which is blocked waiting on the merge command).
        inner.active.remove("outsider");
        inner.begin_merge("/repo".into()).unwrap();

        // During the merge window, new write turns and overlapping merges are blocked,
        // while read-only Plan turns stay allowed.
        assert!(inner
            .authorize_turn("main", "outsider", "/repo".into(), false, false)
            .unwrap_err()
            .contains("merge into this checkout is in progress"));
        assert!(inner
            .begin_merge("/repo/src".into())
            .unwrap_err()
            .contains("already in progress"));
        inner
            .authorize_turn("main", "planner", "/repo".into(), false, true)
            .unwrap();

        // Dropping the merge lock immediately unblocks independent writes again.
        inner.merging.remove("/repo");
        inner
            .authorize_turn("main", "outsider", "/repo".into(), false, false)
            .unwrap();
    }

    #[test]
    fn enabling_a_shared_run_allows_read_only_turns_but_blocks_write_turns() {
        let mut inner = Inner::default();
        inner
            .authorize_turn("main", "planner", "/repo".into(), false, true)
            .unwrap();
        inner
            .enable("main", "lead", "/repo".into(), RunKind::Swarm, true)
            .unwrap();
        inner.grants.remove("lead");

        inner
            .authorize_turn("main", "writer", "/repo".into(), false, false)
            .unwrap();
        // Worktree mode can still enable alongside an ordinary session.
        inner
            .enable("main", "lead", "/repo".into(), RunKind::Swarm, false)
            .unwrap();
        inner.grants.remove("lead");

        // Shared mode blocks while a write turn is active in the folder.
        let err = inner
            .enable("main", "lead", "/repo".into(), RunKind::Swarm, true)
            .unwrap_err();
        assert!(err.contains("starting a swarm"));
    }
}
