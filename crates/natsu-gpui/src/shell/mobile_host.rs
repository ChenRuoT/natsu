//! A paired phone browses and drives this workspace. The core host pairs and
//! serves devices; the shell answers their requests from its own state, through
//! the same paths as the sidebar, composer and Changes panel.
use super::*;
use crate::{
    accounts::Tone,
    mobile::{catalog as mobile_catalog, project, transcript as turns},
    notifications::delivery,
    pickers,
};
use gpui::{EntityId, Task};
use natsu_core::{
    agent::{AccessMode, Settings, TurnInfo},
    mobile::{Event, Invite, MobileHost, Push, Request, Status, WatchStart, notify, watch},
    transcript::Row,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

/// How often the workspace a phone polls is refreshed while access is on.
const PUBLISH_INTERVAL: Duration = Duration::from_secs(3);
/// At most this often while a reply streams: about 20 frames a second.
const PUSH_INTERVAL: Duration = Duration::from_millis(50);
/// Turns a conversation opens on when the phone does not say.
const DEFAULT_TAIL: usize = 3;
const MAX_PAGE: usize = 100;
const READ_TURNS: usize = 30;
/// Under the host's 25 second wait; the phone asks again with the same ID.
const GIT_ACTION_WAIT: Duration = Duration::from_secs(20);
const MAX_RECEIPTS: usize = 1000;
const MAX_GIT_JOBS: usize = 100;
const MAX_ATTACHMENTS: usize = 10;
const MAX_MESSAGE: usize = 100_000;
/// How often hosts this desktop relays are asked whether phones now reach
/// them directly, which can also be turned on at the host.
const HOST_ACCESS_INTERVAL: Duration = Duration::from_secs(30);
/// Why a phone cannot use a project here (see `Shell::mobile_exposed`).
const DIRECT_HOST: &str = "Phones connect to this machine directly now. Pair your phone with it to keep using its projects.";

#[derive(Default)]
pub(super) struct Mobile {
    host: Option<MobileHost>,
    /// The visible pairing code, until it expires, is used or is closed.
    pub(super) invite: Option<Invite>,
    /// Commands by device-scoped ID, so a phone's retry never runs one twice.
    receipts: HashMap<String, Receipt>,
    receipt_order: VecDeque<String>,
    /// Git actions can outlast a request; the phone asks again until done.
    git_jobs: HashMap<String, GitJob>,
    git_order: VecDeque<String>,
    watches: HashMap<String, Watch>,
    push_scheduled: bool,
    publishing: bool,
    /// Persisted session IDs, which stay stable for paired phones.
    ids: HashMap<i64, String>,
    /// Sessions whose current turn a phone started: their approvals,
    /// questions and finish are sent to it.
    started: HashSet<i64>,
    /// The last message of each Mono conversation not open here, by its
    /// session, with the update time it was read at: read again only once
    /// the conversation has changed.
    mono_previews: HashMap<i64, MonoPreview>,
}

#[derive(Clone)]
struct MonoPreview {
    updated_at: u64,
    text: Value,
}

struct CatalogEntry {
    id: i64,
    project: String,
    summary: Session,
    live: Option<mobile_catalog::LiveSession>,
}

enum Receipt {
    Pending(String),
    Done(String, Result<Value, String>),
}
struct GitJob {
    signature: String,
    result: Arc<Mutex<Option<Result<Value, String>>>>,
}

#[derive(Clone, PartialEq)]
enum Target {
    Session(i64),
    Mono(String),
}

/// A conversation read from disk, reused until the session opens on desktop.
struct Saved {
    id: i64,
    updated_at: u64,
    settings: Settings,
    rows: Vec<Row>,
    harness: String,
    cwd: String,
    /// The store cursor for turns above `rows`: a long Mono loads only its
    /// newest page.
    history: Option<i64>,
    /// The Mono's name, so its saved turns are drawn as Mono turns, as they
    /// are once its chat opens, and keep their heights when it does.
    mono: Option<String>,
    /// The cards of the sessions the Mono started, as they stood on reading.
    launches: HashMap<i64, Value>,
}

/// How an older page's turns are drawn, as the conversation's own are.
struct PageLook {
    mono: Option<String>,
    launches: HashMap<i64, Value>,
    cwd: String,
    harness: String,
    model: Option<String>,
}

/// A read's answer, or the store page it still needs.
enum Read {
    Done(Value),
    /// The turns before the loaded rows, from the page at this cursor.
    Page(i64),
}

struct Watch {
    target: Target,
    tail: usize,
    /// The first turn the watch carries; the window grows from here.
    from: Option<String>,
    incremental: bool,
    baseline: Option<watch::Baseline>,
    follow_up: Option<&'static str>,
    saved: Option<Arc<Saved>>,
    loading: bool,
    observed: Option<EntityId>,
    _observers: Vec<Subscription>,
}

/// What a session's turns are built from, live or saved.
struct Snapshot<'a> {
    /// Comparable with the workspace entry on this computer. This is a
    /// wall clock, not a sequence number or a read receipt.
    updated_at: u64,
    usage_limit: Value,
    rows: &'a [Row],
    turns: &'a HashMap<usize, TurnInfo>,
    cwd: &'a str,
    harness: &'a str,
    model: Option<String>,
    busy: bool,
    waiting: Option<&'static str>,
    mono: Option<String>,
    pending: Vec<turns::Pending>,
    /// A Mono's launched sessions, as the phone's cards show them.
    launches: &'a HashMap<i64, Value>,
    /// The question the agent waits on, as the phone's card shows it; null
    /// for none, as always for a saved conversation.
    question: Value,
    /// The approvals it waits on, likewise; none is an empty list.
    approvals: Value,
    /// The running turn; null for none.
    run_id: Value,
    follow_up: Option<&'static str>,
    /// The store cursor for turns above `rows`, which the phone pages in
    /// through `conversation.older`.
    history: Option<i64>,
}
impl Snapshot<'_> {
    fn read(&self, conversation: &str, requested: Option<i64>) -> Value {
        // A tail opts into turn-shaped recovery. Legacy peers still get the
        // flat message list as well as up to 30 turns.
        let tail = requested
            .unwrap_or(READ_TURNS as i64)
            .clamp(1, READ_TURNS as i64) as usize;
        let (recent, older) = turns::recent(&self.source(), tail);
        let messages = if requested.is_some() {
            Vec::new()
        } else {
            turns::messages(self.rows)
        };
        json!({
            "id": conversation,
            "updatedAt": self.updated_at,
            "messages": messages,
            "turns": recent,
            "busy": self.busy,
            "usageLimit": self.usage_limit,
            "older": older || self.history.is_some(),
            "question": self.question,
            "approvals": self.approvals,
            "runId": self.run_id,
            "followUp": self.follow_up,
        })
    }

    fn source(&self) -> turns::Source<'_> {
        turns::Source {
            rows: self.rows,
            turns: self.turns,
            cwd: self.cwd,
            harness: self.harness,
            model_name: self.model.as_deref().map(|model| {
                pickers::cached_model_name(Kind::from_id(self.harness), Some(model)).to_string()
            }),
            busy: self.busy,
            waiting: self.waiting,
            mono: self.mono.as_deref(),
            pending: &self.pending,
            launches: self.launches,
        }
    }
}

/// `encodeURIComponent`, as paired phones already know projects by it.
/// A visual document's component tree, as its first render draws it.
fn visual_tree(body: &str) -> Result<Value, String> {
    use natsu_core::visual::{VisualDocument, VisualRuntime};
    let visual: VisualDocument = serde_json::from_str(body).map_err(|e| e.to_string())?;
    visual.validate()?;
    let tree = VisualRuntime::new(&visual.source)?.render()?;
    serde_json::to_value(tree).map_err(|e| e.to_string())
}

fn project_id(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
fn hex(color: u32) -> String {
    format!("#{:06x}", color & 0xff_ffff)
}
fn string(params: &Value, key: &str) -> Option<String> {
    params[key].as_str().map(str::to_owned)
}

impl Shell {
    pub(super) fn init_mobile_host(&mut self, cx: &mut Context<Self>) {
        // GPUI's deterministic executor cannot be woken by the link's threads.
        if cx.is_test() {
            return;
        }
        let Some(path) = locked(&self.store)
            .ok()
            .and_then(|store| store.data_dir().map(|dir| dir.join("mobile-access.json")))
        else {
            return;
        };
        let (host, events) = match MobileHost::open(path) {
            Ok(opened) => opened,
            Err(error) => {
                self.error = Some(tr_fmt("Mobile access: {error}", &[("error", &error)]));
                return;
            }
        };
        self.mobile.host = Some(host);
        // Close the link and release the router mapping with the app.
        cx.on_app_quit(|this, _| {
            this.shutdown_mobile_host();
            async {}
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this
                    .update_in(cx, |this, window, cx| {
                        this.handle_mobile_event(event, window, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                if this
                    .update(cx, |this, cx| this.publish_mobile_catalog(cx))
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(PUBLISH_INTERVAL).await;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            // Each reply is remembered by the connections themselves.
            while let Ok(check) = this.update(cx, |this, cx| this.check_host_access(cx)) {
                check.await;
                if this
                    .update(cx, |this, cx| this.close_blocked_watches(cx))
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(HOST_ACCESS_INTERVAL).await;
            }
        })
        .detach();
    }

    /// Asks the machines whose projects phones see here to describe
    /// themselves. One that cannot be reached, or only by logging in again,
    /// keeps its last known answer; opening a session there asks it too.
    fn check_host_access(&self, cx: &App) -> Task<()> {
        if !self.mobile.host.as_ref().is_some_and(MobileHost::enabled) {
            return Task::ready(());
        }
        let environments: HashSet<String> = self
            .workspace_projects(cx)
            .iter()
            .filter_map(|path| Some(natsu_core::remote::parse_remote_path(path)?.environment_id))
            .collect();
        if environments.is_empty() {
            return Task::ready(());
        }
        let remote = self.remote.clone();
        cx.background_executor().spawn(async move {
            for machine in remote.list().unwrap_or_default() {
                if environments.contains(&machine.environment_id)
                    && remote.reachable_without_login(&machine)
                {
                    let _ = remote.request(&machine.id, "environment.describe", json!({}));
                }
            }
        })
    }

    pub(super) fn shutdown_mobile_host(&mut self) {
        if let Some(host) = &self.mobile.host {
            host.shutdown();
        }
    }

    pub(super) fn mobile_status(&self) -> Option<Status> {
        self.mobile.host.as_ref().map(MobileHost::status)
    }

    pub(super) fn mobile_configure(
        &mut self,
        enabled: bool,
        open_router: bool,
        remote_address: String,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.mobile.host.clone() else {
            return;
        };
        if !enabled {
            self.mobile.invite = None;
            self.mobile.watches.clear();
        }
        // Binding the port and reading the keyring can block.
        let work = cx
            .background_executor()
            .spawn(async move { host.configure(enabled, open_router, &remote_address) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.error = Some(tr_fmt("Mobile access: {error}", &[("error", &error)]));
                }
                this.publish_mobile_catalog(cx);
                this.sync_settings(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn mobile_invite(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.mobile.host.clone() else {
            return;
        };
        let work = cx.background_executor().spawn(async move { host.invite() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(invite) => this.mobile.invite = Some(invite),
                    Err(error) => {
                        this.error = Some(tr_fmt("Mobile access: {error}", &[("error", &error)]))
                    }
                }
                this.sync_settings(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn mobile_cancel_invite(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = &self.mobile.host {
            host.cancel_invite();
        }
        self.mobile.invite = None;
        self.sync_settings(cx);
    }

    pub(super) fn mobile_push_details(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(host) = &self.mobile.host
            && let Err(error) = host.set_push_details(on)
        {
            self.error = Some(tr_fmt("Mobile access: {error}", &[("error", &error)]));
        }
        self.sync_settings(cx);
    }

    pub(super) fn mobile_revoke(&mut self, device_id: &str, cx: &mut Context<Self>) {
        if let Some(host) = &self.mobile.host
            && let Err(error) = host.revoke(device_id)
        {
            self.error = Some(tr_fmt("Mobile access: {error}", &[("error", &error)]));
        }
        self.sync_settings(cx);
    }

    fn handle_mobile_event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Request(request) => self.handle_mobile_request(request, window, cx),
            Event::Watch(start) => self.start_mobile_watch(start, cx),
            Event::WatchStop(id) => {
                self.mobile.watches.remove(&id);
            }
        }
    }

    // MARK: exposure

    /// The one check on what paired phones may see and use here: not what is
    /// on a host they reach directly. It would leave a phone revoked there a
    /// way back in. Every phone request, frame and notice goes through it.
    fn mobile_exposed(&self, cwd: &str) -> bool {
        natsu_core::remote::parse_remote_path(cwd)
            .is_none_or(|remote| !self.remote.direct_phone_access(&remote.environment_id))
    }

    fn mobile_target_exposed(&self, target: &Target, cx: &App) -> Result<(), String> {
        let (session, _) = self.mobile_session(target, cx);
        let blocked = session.is_some_and(|id| {
            let live = self.sessions.get(&id).map(|view| &view.read(cx).summary);
            live.or_else(|| self.session_summaries.get(&id))
                .is_some_and(|summary| !self.mobile_exposed(&summary.cwd))
        });
        if blocked {
            Err(DIRECT_HOST.into())
        } else {
            Ok(())
        }
    }

    /// Ends what phones already follow once it is no longer theirs to see.
    fn close_blocked_watches(&mut self, cx: &mut Context<Self>) {
        let blocked: Vec<String> = self
            .mobile
            .watches
            .iter()
            .filter(|(_, watch)| self.mobile_target_exposed(&watch.target, cx).is_err())
            .map(|(id, _)| id.clone())
            .collect();
        for id in blocked {
            self.mobile.watches.remove(&id);
            if let Some(host) = &self.mobile.host {
                host.end_watch(&id, DIRECT_HOST);
            }
        }
    }

    // MARK: catalog

    fn mobile_projects(&self, cx: &App) -> Vec<String> {
        let mut paths = self.workspace_projects(cx);
        paths.retain(|path| self.mobile_exposed(path));
        paths
    }

    /// Projects on the rail and those Monos work in.
    fn workspace_projects(&self, cx: &App) -> Vec<String> {
        let mut paths: Vec<String> = Vec::new();
        let monos = self
            .monos
            .as_ref()
            .map(|m| {
                m.read(cx)
                    .roster
                    .monos
                    .iter()
                    .flat_map(|mono| mono.projects.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for path in self.workspace.projects.iter().cloned().chain(monos) {
            if !path.is_empty()
                && path != "~"
                && !paths
                    .iter()
                    .any(|p| natsu_core::files::path_key(p) == natsu_core::files::path_key(&path))
            {
                paths.push(path);
            }
        }
        paths
    }

    fn mobile_project_path(&self, id: &str, cx: &App) -> Result<String, String> {
        let path = self
            .workspace_projects(cx)
            .into_iter()
            .find(|path| project_id(path) == id)
            .ok_or("Project is no longer available")?;
        if !self.mobile_exposed(&path) {
            return Err(DIRECT_HOST.into());
        }
        Ok(path)
    }

    /// What a new session in `cwd` starts with, as a new desktop tab would.
    fn mobile_defaults(&self, cwd: &str, cx: &App) -> (Kind, Option<String>, AccessMode) {
        let choice = self.new_chat_choice(cwd);
        let model = choice
            .model
            .and_then(|model| natsu_core::store::native_model(&model, choice.kind.id()));
        (choice.kind, model, crate::conversation::default_access(cx))
    }

    fn mobile_catalog_sessions(&self, paths: &[String], cx: &App) -> Vec<CatalogEntry> {
        self.order
            .iter()
            .filter(|id| !self.sidebar_hidden_sessions.contains(id))
            .filter_map(|&id| {
                let metadata = self.session_metadata(id, cx);
                let summary = metadata.summary;
                if summary.archived
                    || !summary.has_messages
                    || self.orchestration_worker(id)
                    || self
                        .monos
                        .as_ref()
                        .is_some_and(|m| m.read(cx).hidden_session(id))
                {
                    return None;
                }
                let key = natsu_core::files::path_key(&summary.cwd);
                let project = paths
                    .iter()
                    .find(|path| natsu_core::files::path_key(path) == key)?;
                let live = self.sessions.get(&id).map(|view| {
                    let view = view.read(cx);
                    mobile_catalog::LiveSession {
                        loaded: view.history_loaded(),
                        metadata: natsu_core::store::MobileSessionMetadata {
                            model: view.mobile_model().map(str::to_owned),
                            branch: view.branch_name().map(str::to_owned),
                            worktree_cwd: view.settings.worktree_cwd.clone(),
                            worktree_removed: view.settings.worktree_removed,
                            access: view.settings.access,
                        },
                        busy: view.responding(),
                        waiting: match view.mobile_waiting(cx) {
                            Some(crate::conversation::MobileWaiting::Approval) => Some("approval"),
                            Some(crate::conversation::MobileWaiting::Question) => Some("question"),
                            None => None,
                        },
                    }
                });
                Some(CatalogEntry {
                    id,
                    project: project_id(project),
                    summary: summary.clone(),
                    live,
                })
            })
            .collect()
    }

    pub(super) fn publish_mobile_catalog(&mut self, cx: &mut Context<Self>) {
        self.close_blocked_watches(cx);
        let Some(host) = self.mobile.host.clone() else {
            return;
        };
        if self.mobile.publishing || !host.enabled() {
            return;
        }
        // A watch that started from disk has no entity to notify it when the
        // desktop opens that session. Reconcile on the existing catalog tick.
        let watches: Vec<_> = self.mobile.watches.keys().cloned().collect();
        for id in watches {
            if self.observe_mobile_watch(&id, cx) {
                self.schedule_mobile_push(cx);
            }
        }
        let paths = self.mobile_projects(cx);
        let projects: Vec<Value> = paths
            .iter()
            .map(|path| {
                let appearance = self.appearance(path);
                let (kind, model, access) = self.mobile_defaults(path, cx);
                let mut project = json!({
                    "id": project_id(path),
                    "path": path,
                    "name": appearance.label(path),
                    "machine": "Desktop",
                    "branch": "",
                    "color": hex(appearance.color(path)),
                    "additions": 0,
                    "deletions": 0,
                    "defaultHarness": kind.id(),
                    "defaultModelName": pickers::cached_model_name(kind, model.as_deref()).to_string(),
                    "defaultRuntimeMode": access.id(),
                });
                if let Some(model) = model {
                    project["defaultModel"] = json!(mobile_catalog::model_id(kind, Some(&model)));
                }
                if let Some(mascot) = appearance.mascot {
                    project["mascot"] = json!(mascot);
                }
                project
            })
            .collect();
        let entries = self.mobile_catalog_sessions(&paths, cx);
        let unread = self.unread_replies.clone();
        let monos: Vec<(natsu_core::mono::Mono, Option<Value>)> = self
            .monos
            .as_ref()
            .map(|m| {
                let manager = m.read(cx);
                manager
                    .roster
                    .monos
                    .iter()
                    .map(|mono| {
                        let live = manager.open_chat(&mono.id).map(|chat| {
                            let chat = chat.read(cx);
                            let rows = chat.transcript.read(cx).source_rows();
                            let waiting = match chat.mobile_waiting(cx) {
                                Some(crate::conversation::MobileWaiting::Approval) => Some("approval"),
                                Some(crate::conversation::MobileWaiting::Question) => Some("question"),
                                None => None,
                            };
                            json!({
                                "status": chat.mono_status(),
                                "waiting": waiting,
                                "busy": chat.busy,
                                "harness": chat.summary.provider,
                                "model": mobile_catalog::model_id(Kind::from_id(&chat.summary.provider), chat.mobile_model()),
                                "lastMessage": turns::last_message(rows),
                                "lastActiveAt": chat.summary.updated_at,
                            })
                        });
                        let mut mono = mono.clone();
                        mono.projects.retain(|path| self.mobile_exposed(path));
                        (mono, live)
                    })
                    .collect()
            })
            .unwrap_or_default();
        // A Mono's conversation not open here still shows its last message
        // on the phone, read from its saved history.
        let saved_monos: Vec<(i64, Option<u64>)> = monos
            .iter()
            .filter(|(_, live)| live.is_none())
            .filter_map(|(mono, _)| mono.session_id)
            .map(|id| (id, self.session_summaries.get(&id).map(|s| s.updated_at)))
            .collect();
        let mut previews = self.mobile.mono_previews.clone();
        let store = self.store.clone();
        let mut ids = self.mobile.ids.clone();
        self.mobile.publishing = true;
        let work = cx.background_executor().spawn(async move {
            let saved = {
                let store = locked(&store)?;
                for id in entries.iter().map(|entry| entry.id).chain(monos.iter().filter_map(|(mono, _)| mono.session_id)) {
                    if let std::collections::hash_map::Entry::Vacant(entry) = ids.entry(id)
                        && let Ok(value) = store.persisted_session_id(id)
                    {
                        entry.insert(value);
                    }
                }
                for (id, updated_at) in &saved_monos {
                    let fresh = previews
                        .get(id)
                        .is_some_and(|p| updated_at.is_some_and(|at| at == p.updated_at));
                    if fresh {
                        continue;
                    }
                    let Ok(history) = store.load(*id) else {
                        continue;
                    };
                    let text = Value::String(turns::last_message(&history.rows));
                    previews.insert(*id, MonoPreview { updated_at: updated_at.unwrap_or(0), text });
                }
                previews.retain(|id, _| saved_monos.iter().any(|(saved, _)| saved == id));
                store.mobile_session_metadata()?
            };
            let mut branches = HashMap::new();
            let mut projects: Vec<_> = projects.into_iter().map(|mut project| {
                let cwd = project["path"].as_str().unwrap_or_default().to_owned();
                project["branch"] = json!(mobile_catalog::checkout_branch(&cwd, &mut branches));
                project
            }).collect();
            let mut sessions = Vec::new();
            let mut counts = HashMap::<String, usize>::new();
            for entry in entries {
                let Some(id) = ids.get(&entry.id) else {
                    continue;
                };
                let metadata = mobile_catalog::metadata(saved.get(&entry.id).unwrap_or(&Default::default()), entry.live.as_ref());
                let branch = if !metadata.worktree_removed && metadata.branch.as_ref().is_none_or(|branch| branch.is_empty()) {
                    mobile_catalog::checkout_branch(metadata.worktree_cwd.as_deref().unwrap_or(&entry.summary.cwd), &mut branches)
                } else { String::new() };
                let mut session = mobile_catalog::session(&entry.summary, id, &entry.project, &metadata, entry.live.as_ref(), &branch);
                if !entry.summary.cwd.starts_with("remote://") {
                    let reply = unread.get(&entry.id);
                    session["unreadReplyId"] = json!(reply);
                    if reply.is_some() {
                        *counts.entry(entry.project).or_default() += 1;
                    }
                }
                sessions.push(session);
            }
            for project in &mut projects {
                // A legacy desktop proxy cannot promise read support on the
                // remote machine. A directly paired host reports its own count.
                if !project["path"].as_str().is_some_and(|path| path.starts_with("remote://")) {
                    let total = counts.get(project["id"].as_str().unwrap_or_default()).copied().unwrap_or(0);
                    project["unreadSessions"] = json!(total);
                }
            }
            sessions.sort_by_key(|s| std::cmp::Reverse(s["updatedAt"].as_u64()));
            let monos: Vec<Value> = monos
                .into_iter()
                .map(|(mono, live)| {
                    let mut value = json!({
                        "id": mono.id,
                        "name": mono.label(),
                        "mascot": mono.mascot,
                        "color": hex(mono.color),
                        "projectIds": mono.projects.iter().map(|p| project_id(p)).collect::<Vec<_>>(),
                        "unread": 0,
                        "status": "idle",
                        "busy": false,
                        "live": live.is_some(),
                        "lastMessage": "",
                        "lastActiveAt": 0,
                    });
                    if let Some(session) = mono.session_id.and_then(|id| ids.get(&id)) {
                        value["sessionId"] = json!(session);
                    }
                    if let Some(subsessions) = &mono.subsessions {
                        value["subsessions"] = json!(subsessions);
                    }
                    if let Some(preview) = mono.session_id.and_then(|id| previews.get(&id)) {
                        value["lastMessage"] = preview.text.clone();
                        value["lastActiveAt"] = json!(preview.updated_at);
                    }
                    if let Some(live) = live {
                        for (key, field) in live.as_object().into_iter().flatten() {
                            if !field.is_null() {
                                value[key] = field.clone();
                            }
                        }
                    }
                    value
                })
                .collect();
            Ok::<_, String>((
                // `monoTools`: this desktop answers the phone's Mono profile,
                // editing, reset, delete and create; the older app doesn't,
                // and its phones hide them. `push`: it notifies phones through
                // Expo, so they no longer post their own alerts. `monoFiles`:
                // it reads and saves a Mono's soul and memory for the phone.
                json!({"projects": projects, "monos": monos, "sessions": sessions, "monoTools": true, "push": true, "monoFiles": true}),
                ids,
                previews,
            ))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, _| {
                this.mobile.publishing = false;
                if let Ok((catalog, ids, previews)) = result {
                    this.mobile.ids = ids;
                    this.mobile.mono_previews = previews;
                    let _ = host.publish(catalog);
                }
            });
        })
        .detach();
    }

    // MARK: requests

    fn mobile_target(&self, id: &str, cx: &App) -> Result<Target, String> {
        if let Some(mono) = id.strip_prefix("mono:") {
            if !self
                .monos
                .as_ref()
                .is_some_and(|m| m.read(cx).roster.get(mono).is_some())
            {
                return Err("Mono is no longer available".into());
            }
            let target = Target::Mono(mono.to_owned());
            self.mobile_target_exposed(&target, cx)?;
            return Ok(target);
        }
        let session = self
            .mobile
            .ids
            .iter()
            .find(|(_, persisted)| *persisted == id)
            .map(|(id, _)| *id)
            .or_else(|| locked(&self.store).ok()?.resolve_existing_session_id(id))
            .filter(|id| self.session_summaries.contains_key(id))
            .ok_or("Session is no longer available")?;
        let target = Target::Session(session);
        self.mobile_target_exposed(&target, cx)?;
        Ok(target)
    }

    /// The sessions a Mono started, as the cards in its chat show them on the
    /// phone: the phone's IDs for each and the project it runs in, its title
    /// and how it stands. None for a session's own conversation.
    fn mobile_launches(&self, target: &Target, cx: &App) -> HashMap<i64, Value> {
        let Target::Mono(mono) = target else {
            return HashMap::new();
        };
        let Some(mono) = self
            .monos
            .as_ref()
            .and_then(|m| m.read(cx).roster.get(mono).cloned())
        else {
            return HashMap::new();
        };
        let projects = self.mobile_projects(cx);
        crate::monos::cards::launch_views(&mono, self, cx)
            .into_iter()
            .filter(|(_, view)| self.mobile_exposed(&view.cwd))
            .map(|(id, view)| {
                // A worktree's session belongs to the project it was made from.
                let cwd = view.cwd.as_str();
                let project = projects
                    .iter()
                    .find(|path| {
                        natsu_core::files::path_key(path) == natsu_core::files::path_key(cwd)
                    })
                    .or_else(|| {
                        mono.projects
                            .iter()
                            .find(|path| projects.contains(path) && cwd.starts_with(path.as_str()))
                    });
                let name = match project {
                    Some(path) => self.appearance(path).label(path),
                    None => std::path::Path::new(cwd)
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                };
                let phone_id = self.mobile.ids.get(&id).cloned().unwrap_or_else(|| {
                    locked(&self.store)
                        .ok()
                        .and_then(|store| store.persisted_session_id(id).ok())
                        .unwrap_or_else(|| id.to_string())
                });
                let card = json!({
                    "id": phone_id,
                    "projectId": project_id(project.map_or(cwd, String::as_str)),
                    "project": name,
                    "title": natsu_core::session_title::display_title(&view.title, &view.harness),
                    "harness": view.harness,
                    // One the desktop can't find any more reads as done.
                    "state": if view.state == "unavailable" { "done" } else { view.state },
                });
                (id, card)
            })
            .collect()
    }

    fn mobile_session_id(&mut self, id: i64) -> String {
        if let Some(value) = self.mobile.ids.get(&id) {
            return value.clone();
        }
        let value = locked(&self.store)
            .ok()
            .and_then(|store| store.persisted_session_id(id).ok())
            .unwrap_or_else(|| id.to_string());
        self.mobile.ids.insert(id, value.clone());
        value
    }

    fn handle_mobile_request(
        &mut self,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let method = request.method.clone();
        match method.as_str() {
            "conversation.read" | "conversation.older" => self.mobile_read(request, cx),
            "conversation.markRead" => {
                let conversation = string(&request.params, "conversationId").unwrap_or_default();
                let id = match self.mobile_target(&conversation, cx) {
                    Ok(Target::Session(id)) => id,
                    Ok(Target::Mono(_)) => {
                        return request.reply(Err("Expected a project conversation".into()));
                    }
                    Err(error) => return request.reply(Err(error)),
                };
                let Some(reply) = string(&request.params, "replyId")
                    .filter(|id| !id.is_empty() && id.len() <= 256)
                else {
                    return request.reply(Err("Missing reply identity".into()));
                };
                if self.unread_replies.get(&id) != Some(&reply) {
                    return request.reply(Ok(json!({"changed":false})));
                }
                self.mark_reply_read(id, reply, Some(request), cx);
            }
            "conversation.visualTab" => self.mobile_visual_tab(request, cx),
            "models.list" => self.mobile_models(request, cx),
            "accounts.usage" => self.mobile_usage(request, cx),
            "mono.document" => self.mobile_document(request, cx),
            "mono.profile" | "mono.update" | "mono.reset" | "mono.delete" => {
                self.mobile_mono(request, cx)
            }
            "mono.file" | "mono.saveFile" => self.mobile_mono_file(request, cx),
            "project.fileHighlight" => {
                let job = string(&request.params, "job").unwrap_or_default();
                let from = request.params["from"].as_u64().unwrap_or(0) as usize;
                request.reply(Ok(project::file_highlight(&job, from)));
            }
            "project.gitAction" => self.mobile_git_action(request, cx),
            "command.status" => {
                let status = self.mobile_command_status(&request);
                request.reply(status);
            }
            "notification.resolve" => {
                let target = self.mobile_resolve_notice(&request.params, cx);
                request.reply(target);
            }
            method if method.starts_with("project.") => self.mobile_project(request, cx),
            _ => self.mobile_command(request, window, cx),
        }
    }

    /// Project reads run on the background executor against a checked root.
    fn mobile_project(&mut self, request: Request, cx: &mut Context<Self>) {
        let params = request.params.clone();
        let cwd =
            match self.mobile_project_path(&string(&params, "projectId").unwrap_or_default(), cx) {
                Ok(cwd) => cwd,
                Err(error) => return request.reply(Err(error)),
            };
        let method = request.method.clone();
        let work = cx.background_executor().spawn(async move {
            let cwd = PathBuf::from(cwd);
            let worktree = params["worktreePath"].as_str();
            let path = string(&params, "path").unwrap_or_default();
            match method.as_str() {
                "project.worktrees" => project::worktrees(&cwd),
                "project.changes" => project::changes(
                    &project::resolve_root(&cwd, worktree)?,
                    worktree,
                    params["supportsFileDiff"] == true,
                ),
                "project.fileDiff" => project::file_diff(
                    &project::resolve_root(&cwd, worktree)?,
                    &path,
                    params["staged"].as_bool(),
                ),
                "project.files" => project::files(&project::resolve_root(&cwd, worktree)?, &path),
                "project.file" => project::file(&project::resolve_root(&cwd, worktree)?, &path),
                "project.search" => project::search(
                    &project::resolve_root(&cwd, worktree)?,
                    params["query"].as_str().unwrap_or_default(),
                ),
                "project.git" => project::git(&project::resolve_root(&cwd, worktree)?),
                _ => Err("Unsupported mobile operation".into()),
            }
        });
        cx.spawn(async move |_, _| request.reply(work.await))
            .detach();
    }

    /// Staging, committing, pushing and pull requests, as the Changes panel
    /// runs them. A slow action keeps running; the phone asks again with the
    /// same command ID until it is done, and asking again never reruns it.
    fn mobile_git_action(&mut self, request: Request, cx: &mut Context<Self>) {
        let signature = request.params.to_string();
        let project = string(&request.params, "projectId").unwrap_or_default();
        let cwd = match self.mobile_project_path(&project, cx) {
            Ok(cwd) => cwd,
            Err(error) => return request.reply(Err(error)),
        };
        let result = match self.mobile.git_jobs.get(&request.command_id) {
            Some(job) if job.signature != signature => {
                return request.reply(Err(
                    "Command ID was already used with different input".into()
                ));
            }
            Some(job) => job.result.clone(),
            None => {
                let result = Arc::new(Mutex::new(None));
                let slot = result.clone();
                let params = request.params.clone();
                let chosen = cx
                    .try_global::<crate::settings::Preferences>()
                    .and_then(|p| p.background_text_model());
                cx.background_executor()
                    .spawn(async move {
                        let cwd = PathBuf::from(cwd);
                        let outcome = project::resolve_root(&cwd, params["worktreePath"].as_str())
                            .and_then(|root| project::git_action(&root, &params, chosen));
                        if let Ok(mut slot) = slot.lock() {
                            *slot = Some(outcome);
                        }
                    })
                    .detach();
                if self.mobile.git_jobs.len() >= MAX_GIT_JOBS
                    && let Some(oldest) = self.mobile.git_order.pop_front()
                {
                    self.mobile.git_jobs.remove(&oldest);
                }
                self.mobile.git_order.push_back(request.command_id.clone());
                self.mobile.git_jobs.insert(
                    request.command_id.clone(),
                    GitJob {
                        signature,
                        result: result.clone(),
                    },
                );
                result
            }
        };
        cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            loop {
                let done = result.lock().ok().and_then(|slot| slot.clone());
                if let Some(done) = done {
                    // The Changes panel and badges read the new state too.
                    let _ = this.update(cx, |this, cx| this.sync_git(cx));
                    return request.reply(done);
                }
                if started.elapsed() >= GIT_ACTION_WAIT {
                    return request.reply(Ok(json!({"pending": true})));
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
        })
        .detach();
    }

    /// A conversation as the phone shows it: its latest turns, or a page of
    /// older ones before a turn it already has.
    fn mobile_read(&mut self, request: Request, cx: &mut Context<Self>) {
        let conversation = string(&request.params, "conversationId").unwrap_or_default();
        let target = match self.mobile_target(&conversation, cx) {
            Ok(target) => target,
            Err(error) => return request.reply(Err(error)),
        };
        let older = request.method == "conversation.older";
        let requested = request.params["tail"].as_i64();
        let before = string(&request.params, "before").unwrap_or_default();
        let limit = (request.params["limit"]
            .as_u64()
            .unwrap_or(DEFAULT_TAIL as u64) as usize)
            .clamp(1, MAX_PAGE);
        // Before a turn of an older page the phone already holds: the store
        // has the rest.
        if older && let Some((cursor, at)) = page_turn(&before) {
            return self.mobile_older_page(request, &target, cursor, Some(at), limit, cx);
        }
        let page = move |snapshot: &Snapshot| -> Result<Read, String> {
            if !older {
                return Ok(Read::Done(snapshot.read(&conversation, requested)));
            }
            let source = snapshot.source();
            let ids = turns::turn_ids(&source);
            let (start, end, more) = watch::before(&ids, &before, limit)?;
            // At the top of the loaded rows, a long Mono keeps the rest in the store.
            if start == end
                && let Some(cursor) = snapshot.history
            {
                return Ok(Read::Page(cursor));
            }
            Ok(Read::Done(json!({
                "turns": turns::build(&source, start..end),
                "older": more || snapshot.history.is_some(),
            })))
        };
        match self.with_live_snapshot(&target, cx, &page) {
            Some(Ok(Read::Done(value))) => request.reply(Ok(value)),
            Some(Ok(Read::Page(cursor))) => {
                self.mobile_older_page(request, &target, cursor, None, limit, cx)
            }
            Some(Err(error)) => request.reply(Err(error)),
            None => {
                let load = self.load_saved(&target, cx);
                cx.spawn(async move |this, cx| {
                    match load.await.and_then(|saved| page(&saved_snapshot(&saved))) {
                        Ok(Read::Done(value)) => request.reply(Ok(value)),
                        Ok(Read::Page(cursor)) => {
                            let _ = this.update(cx, |this, cx| {
                                this.mobile_older_page(request, &target, cursor, None, limit, cx)
                            });
                        }
                        Err(error) => request.reply(Err(error)),
                    }
                })
                .detach();
            }
        }
    }

    fn mobile_visual_tab(&self, request: Request, cx: &mut Context<Self>) {
        let tab = match turns::VisualTab::parse(&request.params) {
            Ok(tab) => tab,
            Err(error) => return request.reply(Err(error)),
        };
        let target = match self.mobile_target(&tab.conversation_id, cx) {
            Ok(target) => target,
            Err(error) => return request.reply(Err(error)),
        };
        let page = page_turn(&tab.turn_id);
        // The live conversation takes precedence over its last persisted
        // version, even if a replacement makes the reference stale.
        let live = if page.is_none() {
            self.with_live_snapshot(&target, cx, |s| {
                tab.resolve(s.rows, s.mono.is_some(), &tab.turn_id)
            })
        } else {
            None
        };
        let (session, mono) = self.mobile_session(&target, cx);
        let store = self.store.clone();
        let work = cx.background_executor().spawn(async move {
            let doc = match live {
                Some(result) => result?,
                None => {
                    let session = session.ok_or("Conversation unavailable")?;
                    let (rows, turn) = match page {
                        Some((cursor, row)) => (
                            locked(&store)?.load_before(session, cursor, false)?.rows,
                            format!("t{row}"),
                        ),
                        None => (locked(&store)?.load(session)?.rows, tab.turn_id.clone()),
                    };
                    tab.resolve(&rows, mono.is_some(), &turn)?
                }
            };
            // QuickJS runs off the UI thread, after releasing the store lock.
            tab.render(&doc)
        });
        cx.spawn(async move |_, _| request.reply(work.await))
            .detach();
    }

    fn mobile_session(&self, target: &Target, cx: &App) -> (Option<i64>, Option<String>) {
        match target {
            Target::Session(id) => (Some(*id), None),
            Target::Mono(mono) => {
                let manager = self.monos.as_ref().map(|m| m.read(cx));
                let found = manager.and_then(|m| m.roster.get(mono));
                (found.and_then(|m| m.session_id), found.map(|m| m.label()))
            }
        }
    }

    /// Turns from the store page at `cursor`, above the loaded rows: before
    /// its turn starting at row `before`, or with none its newest. Their IDs
    /// name the page, so the turns the phone has keep theirs.
    fn mobile_older_page(
        &mut self,
        request: Request,
        target: &Target,
        cursor: i64,
        before: Option<usize>,
        limit: usize,
        cx: &mut Context<Self>,
    ) {
        let (session, name) = self.mobile_session(target, cx);
        let Some(session) = session else {
            return request.reply(Ok(json!({"turns": [], "older": false})));
        };
        // Drawn as the loaded turns are, from the open chat or the summary.
        let look = self
            .with_live_snapshot(target, cx, |s| PageLook {
                mono: s.mono.clone(),
                launches: s.launches.clone(),
                cwd: s.cwd.to_owned(),
                harness: s.harness.to_owned(),
                model: s.model.clone(),
            })
            .unwrap_or_else(|| {
                let summary = self.session_summaries.get(&session);
                PageLook {
                    mono: name,
                    launches: self.mobile_launches(target, cx),
                    cwd: summary.map(|s| s.cwd.clone()).unwrap_or_default(),
                    harness: summary.map(|s| s.provider.clone()).unwrap_or_default(),
                    model: None,
                }
            });
        let store = self.store.clone();
        let work = cx.background_executor().spawn(async move {
            let store = locked(&store)?;
            older_page(&store, session, cursor, before, limit, look)
        });
        cx.spawn(async move |_, _| request.reply(work.await))
            .detach();
    }

    /// Runs `f` on the open chat's transcript when its history is in memory.
    fn with_live_snapshot<T>(
        &self,
        target: &Target,
        cx: &App,
        f: impl FnOnce(&Snapshot) -> T,
    ) -> Option<T> {
        let (view, mono) = match target {
            Target::Session(id) => (self.sessions.get(id)?.clone(), None),
            Target::Mono(id) => {
                let manager = self.monos.as_ref()?.read(cx);
                let name = manager.roster.get(id).map(|m| m.label());
                (manager.open_chat(id)?, name)
            }
        };
        let chat = view.read(cx);
        if !chat.history_loaded() {
            return None;
        }
        // Built for every streamed frame, so only once there's history to show.
        let launches = self.mobile_launches(target, cx);
        let waiting = match chat.mobile_waiting(cx) {
            Some(crate::conversation::MobileWaiting::Approval) => Some("Waiting for approval"),
            Some(crate::conversation::MobileWaiting::Question) => Some("Waiting for answers"),
            None => None,
        };
        let snapshot = Snapshot {
            updated_at: chat.summary.updated_at,
            usage_limit: chat.mobile_usage_limit(cx),
            rows: chat.transcript.read(cx).source_rows(),
            turns: &chat.settings.turns,
            cwd: &chat.summary.cwd,
            harness: &chat.summary.provider,
            model: chat.mobile_model().map(str::to_owned),
            busy: chat.responding(),
            waiting,
            mono,
            pending: chat.mobile_pending(cx),
            launches: &launches,
            question: chat.mobile_question(cx),
            approvals: chat.mobile_approvals(),
            run_id: json!(chat.mobile_run_id()),
            follow_up: chat.mobile_follow_up(cx),
            history: chat.transcript.read(cx).older_history_cursor(),
        };
        Some(f(&snapshot))
    }

    fn load_saved(
        &self,
        target: &Target,
        cx: &mut Context<Self>,
    ) -> Task<Result<Arc<Saved>, String>> {
        let (id, mono) = self.mobile_session(target, cx);
        let summary = id.and_then(|id| self.session_summaries.get(&id).cloned());
        let launches = self.mobile_launches(target, cx);
        let store = self.store.clone();
        cx.background_executor().spawn(async move {
            let Some(id) = id else {
                // A Mono that has not talked yet.
                return Ok(Arc::new(Saved {
                    id: 0,
                    updated_at: 0,
                    settings: Settings::default(),
                    rows: Vec::new(),
                    harness: String::new(),
                    cwd: String::new(),
                    history: None,
                    mono,
                    launches,
                }));
            };
            let store = locked(&store)?;
            let rows = store.load(id)?.rows;
            let history = store.history_before(id)?;
            let settings = store.agent_settings(id)?.unwrap_or_default();
            let (harness, cwd, updated_at) = match summary {
                Some(summary) => (summary.provider, summary.cwd, summary.updated_at),
                None => store
                    .sessions()?
                    .into_iter()
                    .find(|s| s.id == id)
                    .map(|s| (s.provider, s.cwd, s.updated_at))
                    .ok_or("Session is no longer available")?,
            };
            Ok(Arc::new(Saved {
                id,
                updated_at,
                settings,
                rows,
                harness,
                cwd,
                history,
                mono,
                launches,
            }))
        })
    }

    // MARK: watches

    fn start_mobile_watch(&mut self, start: WatchStart, cx: &mut Context<Self>) {
        let target = match self.mobile_target(&start.conversation_id, cx) {
            Ok(target) => target,
            Err(error) => return start.accept(Err(error)),
        };
        let id = start.id.clone();
        self.mobile.watches.insert(
            id,
            Watch {
                target,
                tail: (start.tail.unwrap_or(DEFAULT_TAIL as u64) as usize).clamp(1, MAX_PAGE),
                from: start.from.clone(),
                incremental: start.incremental,
                baseline: None,
                follow_up: None,
                saved: None,
                loading: false,
                observed: None,
                _observers: Vec::new(),
            },
        );
        start.accept(Ok(()));
        // The phone waits for its first frame; send it straight away.
        self.push_mobile_watches(cx);
    }

    fn schedule_mobile_push(&mut self, cx: &mut Context<Self>) {
        if self.mobile.push_scheduled || self.mobile.watches.is_empty() {
            return;
        }
        self.mobile.push_scheduled = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PUSH_INTERVAL).await;
            let _ = this.update(cx, |this, cx| {
                this.mobile.push_scheduled = false;
                this.push_mobile_watches(cx);
            });
        })
        .detach();
    }

    /// Attach to a newly opened chat or drop an obsolete disk snapshot.
    /// The caller owes the phone a frame if the source changed.
    fn observe_mobile_watch(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(watch) = self.mobile.watches.get(id) else {
            return false;
        };
        let view = match &watch.target {
            Target::Session(session) => self.sessions.get(session).cloned(),
            Target::Mono(mono) => self.monos.as_ref().and_then(|m| m.read(cx).open_chat(mono)),
        };
        let observed = view.as_ref().map(|view| view.entity_id());
        let stale = watch.saved.as_ref().is_some_and(|saved| {
            let (session, _) = self.mobile_session(&watch.target, cx);
            saved.id != session.unwrap_or(0)
                || self
                    .session_summaries
                    .get(&saved.id)
                    .is_some_and(|summary| summary.updated_at != saved.updated_at)
        });
        if observed == watch.observed && !stale {
            return false;
        }
        let observers = if let Some(view) = view {
            let transcript = view.read(cx).transcript.clone();
            vec![
                cx.observe(&view, |this, _, cx| this.schedule_mobile_push(cx)),
                cx.observe(&transcript, |this, _, cx| this.schedule_mobile_push(cx)),
            ]
        } else {
            Vec::new()
        };
        if let Some(watch) = self.mobile.watches.get_mut(id) {
            watch.observed = observed;
            watch._observers = observers;
            watch.saved = None;
        }
        true
    }

    fn push_mobile_watches(&mut self, cx: &mut Context<Self>) {
        self.close_blocked_watches(cx);
        let Some(host) = self.mobile.host.clone() else {
            return;
        };
        let ids: Vec<String> = self.mobile.watches.keys().cloned().collect();
        let mut again = false;
        for id in ids {
            self.observe_mobile_watch(&id, cx);
            let Some(watch) = self.mobile.watches.get(&id) else {
                continue;
            };
            let target = watch.target.clone();
            let (tail, from, incremental) = (watch.tail, watch.from.clone(), watch.incremental);
            let frame = |snapshot: &Snapshot| {
                let source = snapshot.source();
                let ids = turns::turn_ids(&source);
                let (start, from, older) = watch::window(&ids, from.as_deref(), tail);
                // Turns above the loaded rows are older history too.
                let older = older || snapshot.history.is_some();
                let built = turns::build(&source, start..ids.len());
                (
                    from,
                    older,
                    built,
                    snapshot.busy,
                    snapshot.question.clone(),
                    snapshot.approvals.clone(),
                    snapshot.run_id.clone(),
                    snapshot.follow_up,
                    snapshot.usage_limit.clone(),
                    snapshot.updated_at,
                )
            };
            let built = match self.with_live_snapshot(&target, cx, frame) {
                Some(built) => built,
                None => match watch.saved.clone() {
                    Some(saved) => frame(&saved_snapshot(&saved)),
                    None => {
                        self.load_mobile_watch(&id, cx);
                        continue;
                    }
                },
            };
            let Some(watch) = self.mobile.watches.get_mut(&id) else {
                continue;
            };
            let (
                from,
                older,
                built,
                busy,
                question,
                approvals,
                run_id,
                follow_up,
                usage_limit,
                updated_at,
            ) = built;
            watch.from = from;
            let changes = watch::update(
                watch.baseline.as_ref(),
                busy,
                older,
                &question,
                &approvals,
                &run_id,
                &built,
                incremental,
                &usage_limit,
            );
            let (mut update, baseline) = match changes {
                Some((frame, baseline)) => (frame, Some(baseline)),
                // A settings change alone should update the Send action,
                // without forcing a new transcript or losing the old baseline.
                None if follow_up != watch.follow_up => (json!({"runId": run_id}), None),
                None => continue,
            };
            update["updatedAt"] = json!(updated_at);
            update["followUp"] = json!(follow_up);
            match host.push(&id, update) {
                Ok(()) => {
                    watch.follow_up = follow_up;
                    if baseline.is_some() {
                        watch.baseline = baseline;
                    }
                }
                // The phone is behind; the next push sends from the old baseline.
                Err(Push::Busy) => again = true,
                Err(Push::Gone) => {
                    self.mobile.watches.remove(&id);
                }
            }
        }
        if again {
            self.schedule_mobile_push(cx);
        }
    }

    /// A closed session is read once per saved version.
    fn load_mobile_watch(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(watch) = self.mobile.watches.get_mut(id) else {
            return;
        };
        if watch.loading {
            return;
        }
        watch.loading = true;
        let target = watch.target.clone();
        let load = self.load_saved(&target, cx);
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            let result = load.await;
            let _ = this.update(cx, |this, cx| {
                let Some(watch) = this.mobile.watches.get_mut(&id) else {
                    return;
                };
                watch.loading = false;
                match result {
                    Ok(saved) => {
                        let limited = saved.settings.usage_limit.is_some();
                        let target = watch.target.clone();
                        watch.saved = Some(saved);
                        // A limited conversation needs the desktop clock even when
                        // first opened from a phone: reset labels and eligibility
                        // must advance without another transcript row arriving.
                        if limited {
                            let view = match target {
                                Target::Session(session) => this.ensure_session(session, cx),
                                Target::Mono(mono) => this
                                    .monos
                                    .clone()
                                    .and_then(|m| m.update(cx, |m, cx| m.mobile_chat(&mono, cx))),
                            };
                            if let Some(view) = view {
                                view.update(cx, |v, cx| v.load(cx));
                            }
                        }
                        this.push_mobile_watches(cx);
                    }
                    Err(error) => {
                        if let Some(host) = &this.mobile.host {
                            let _ = host.push(&id, json!({"error": error}));
                        }
                        this.mobile.watches.remove(&id);
                    }
                }
            });
        })
        .detach();
    }

    // MARK: commands

    fn mobile_command(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let signature = json!([request.method, request.params]).to_string();
        match self.mobile.receipts.get(&request.command_id) {
            Some(Receipt::Pending(seen) | Receipt::Done(seen, _)) if *seen != signature => {
                return request.reply(Err(
                    "Command ID was already used with different input".into()
                ));
            }
            Some(Receipt::Done(_, result)) => return request.reply(result.clone()),
            Some(Receipt::Pending(_)) => {
                return request.reply(Err("Desktop is still working on this; try again".into()));
            }
            None => {}
        }
        if self.mobile.receipts.len() >= MAX_RECEIPTS
            && let Some(oldest) = self.mobile.receipt_order.pop_front()
        {
            self.mobile.receipts.remove(&oldest);
        }
        self.mobile
            .receipt_order
            .push_back(request.command_id.clone());
        self.mobile.receipts.insert(
            request.command_id.clone(),
            Receipt::Pending(signature.clone()),
        );
        let command = request.command_id.clone();
        let finish = move |this: &mut Shell, request: Request, result: Result<Value, String>| {
            // A failed command may be retried with the same ID.
            match &result {
                Ok(_) => {
                    this.mobile.receipts.insert(
                        command.clone(),
                        Receipt::Done(signature.clone(), result.clone()),
                    );
                }
                Err(_) => {
                    this.mobile.receipts.remove(&command);
                }
            }
            request.reply(result);
        };
        match request.method.as_str() {
            // Unlike an update, replaying creation has a second, durable
            // effect. Retain the new ID under the requesting phone's key.
            "mono.create" => {
                let result = self
                    .monos
                    .clone()
                    .ok_or_else(|| "Mono is no longer available".to_string())
                    .and_then(|monos| monos.update(cx, |monos, cx| monos.mobile_create(cx)));
                if result.is_ok() {
                    self.publish_mobile_catalog(cx);
                }
                finish(self, request, result);
            }
            "session.start" => self.mobile_start(request, finish, cx),
            "conversation.send" => self.mobile_send(request, finish, cx),
            "session.decideApproval" => {
                let result = self.mobile_decide_approval(&request.params, &request.device, cx);
                finish(self, request, result);
            }
            _ => {
                let result =
                    self.mobile_session_command(&request.method, &request.params, window, cx);
                finish(self, request, result);
            }
        }
    }

    /// What became of a command whose answer the phone never got, from the
    /// record that keeps a retry from running it twice. Kept in memory only:
    /// after a restart, or once dropped as old, a command is unknown.
    fn mobile_command_status(&self, request: &Request) -> Result<Value, String> {
        let command = request.params["commandId"]
            .as_str()
            .ok_or("Missing command ID")?;
        let id = request.scoped(command);
        let running = json!({"state": "running"});
        let finished = |result: &Result<Value, String>| match result {
            Ok(result) => json!({"state": "done", "result": result}),
            // A failed command may be sent again.
            Err(_) => json!({"state": "unknown"}),
        };
        Ok(match self.mobile.receipts.get(&id) {
            Some(Receipt::Pending(_)) => running,
            Some(Receipt::Done(_, result)) => finished(result),
            None => match self.mobile.git_jobs.get(&id) {
                Some(job) => job
                    .result
                    .lock()
                    .map_err(|_| "Command status is unavailable")?
                    .as_ref()
                    .map_or(running, finished),
                None => json!({"state": "unknown"}),
            },
        })
    }

    /// Allows or denies the one request a phone was shown.
    fn mobile_decide_approval(
        &mut self,
        params: &Value,
        device: &str,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        let conversation = string(params, "conversationId").unwrap_or_default();
        let target = self.mobile_target(&conversation, cx)?;
        let allow = match params["decision"].as_str() {
            Some("allow") => true,
            Some("deny") => false,
            _ => return Err("Choose whether to allow or deny this request".into()),
        };
        let instance = params["instance"].as_str().unwrap_or_default();
        let view = match &target {
            Target::Session(id) => self.sessions.get(id).cloned(),
            Target::Mono(mono) => self.monos.as_ref().and_then(|m| m.read(cx).open_chat(mono)),
        }
        .ok_or("This request is no longer waiting for an answer")?;
        view.update(cx, |v, cx| {
            v.mobile_decide_approval(instance, allow, device, cx)
        })?;
        Ok(Value::Null)
    }

    fn mobile_session_command(
        &mut self,
        method: &str,
        params: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        let conversation = string(params, "conversationId").unwrap_or_default();
        let target = self.mobile_target(&conversation, cx)?;
        let reply = json!({"sessionId": conversation});
        match (method, &target) {
            ("session.cancel", Target::Session(id)) => {
                if let Some(view) = self.sessions.get(id) {
                    view.update(cx, |v, cx| v.mobile_stop(params["runId"].as_str(), cx));
                }
                Ok(reply)
            }
            ("session.cancel", Target::Mono(mono)) => {
                if let Some(chat) = self.monos.as_ref().and_then(|m| m.read(cx).open_chat(mono)) {
                    chat.update(cx, |v, cx| v.mobile_stop(params["runId"].as_str(), cx));
                }
                Ok(reply)
            }
            ("session.resumeUsage" | "session.resumeUsageAtReset", target) => {
                let automatic = if method == "session.resumeUsageAtReset" {
                    Some(
                        params["enabled"]
                            .as_bool()
                            .ok_or("Choose whether to resume at reset")?,
                    )
                } else {
                    None
                };
                let view = match target {
                    Target::Session(id) => self.ensure_session(*id, cx),
                    Target::Mono(mono) => self
                        .monos
                        .clone()
                        .and_then(|m| m.update(cx, |m, cx| m.mobile_chat(mono, cx))),
                }
                .ok_or("This conversation is still opening on desktop; try again")?;
                view.update(cx, |v, cx| {
                    v.mobile_resume_usage(&params["token"], automatic, cx)
                })?;
                Ok(reply)
            }
            ("session.configure", target) => {
                let view = match target {
                    Target::Session(id) => self.ensure_session(*id, cx),
                    Target::Mono(mono) => self
                        .monos
                        .clone()
                        .and_then(|m| m.update(cx, |m, cx| m.mobile_chat(mono, cx))),
                }
                .ok_or("This conversation is still opening on desktop; try again")?;
                let model = match (
                    string(params, "harness").as_deref().and_then(Kind::parse),
                    string(params, "model"),
                ) {
                    (Some(kind), Some(model)) if model.len() <= 256 => {
                        Some((kind, natsu_core::store::native_model(&model, kind.id())))
                    }
                    _ => None,
                };
                let settings = model_settings(params);
                let access = params["runtimeMode"]
                    .as_str()
                    .filter(|mode| {
                        crate::conversation::mobile_access_modes().any(|(id, ..)| id == *mode)
                    })
                    .map(AccessMode::from_id);
                view.update(cx, |v, cx| {
                    v.load(cx);
                    v.mobile_configure(model, &settings, access, cx);
                });
                Ok(reply)
            }
            ("session.rename", Target::Session(id)) => {
                let title = params["title"]
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                if title.is_empty() || title.chars().count() > 200 {
                    return Err("Enter a title under 200 characters".into());
                }
                let id = *id;
                if let Some(summary) = self.session_summaries.get_mut(&id) {
                    summary.title = title.clone();
                }
                if let Some(view) = self.sessions.get(&id) {
                    view.update(cx, |v, cx| v.rename(title.clone(), cx));
                }
                self.store_write("rename the session", cx, move |s| s.title(id, &title));
                self.invalidate_chrome(cx);
                cx.notify();
                Ok(reply)
            }
            ("session.archive", Target::Session(id)) => {
                if !self.session_metadata(*id, cx).summary.archived {
                    self.toggle_archive(*id, cx);
                }
                Ok(reply)
            }
            ("session.delete", Target::Session(id)) => {
                self.delete_session(*id, window, cx);
                Ok(reply)
            }
            ("session.answerQuestion" | "session.keepQuestionOpen", target) => {
                let view = match target {
                    Target::Session(id) => self.sessions.get(id).cloned(),
                    Target::Mono(mono) => {
                        self.monos.as_ref().and_then(|m| m.read(cx).open_chat(mono))
                    }
                }
                .ok_or("This question was already answered")?;
                let request_id = params["requestId"]
                    .as_u64()
                    .ok_or("This question was already answered")?;
                // Keeping it open sends no reply, only holds a timed question.
                let answer = method == "session.answerQuestion";
                let answered = answer.then(|| &params["reply"]);
                view.update(cx, |v, cx| {
                    v.mobile_answer_question(request_id, answered, cx)
                })?;
                Ok(reply)
            }
            ("session.rename", Target::Mono(_)) => {
                Err("A Mono's conversation can't be renamed".into())
            }
            ("session.archive" | "session.delete", Target::Mono(_)) => {
                Err("This session can't be changed from the phone".into())
            }
            _ => Err("Unsupported mobile command".into()),
        }
    }

    fn mobile_send(
        &mut self,
        request: Request,
        finish: impl FnOnce(&mut Shell, Request, Result<Value, String>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let conversation = string(&request.params, "conversationId").unwrap_or_default();
        let staged = (|| {
            let target = self.mobile_target(&conversation, cx)?;
            let text = message_text(&request.params)?;
            Ok::<_, String>((target, text))
        })();
        let (target, text) = match staged {
            Ok(staged) => staged,
            Err(error) => return finish(self, request, Err(error)),
        };
        let stage = self.stage_mobile_attachments(&request.params, cx);
        cx.spawn(async move |this, cx| {
            let attachments = stage.await;
            let _ = this.update(cx, |this, cx| {
                // The host may have taken its phones over in the meantime.
                let exposed = this.mobile_target_exposed(&target, cx);
                let result = exposed
                    .and(attachments)
                    .and_then(|attachments| match &target {
                        Target::Session(id) => {
                            let view = this
                                .ensure_session(*id, cx)
                                .ok_or("Session is no longer available")?;
                            view.update(cx, |v, cx| v.mobile_submit(text, attachments, cx));
                            this.mobile.started.insert(*id);
                            Ok(())
                        }
                        Target::Mono(mono) => this
                            .monos
                            .clone()
                            .ok_or("Mono is no longer available")?
                            .update(cx, |m, cx| {
                                m.mobile_send(
                                    mono,
                                    text,
                                    attachments
                                        .iter()
                                        .map(|p| p.to_string_lossy().into_owned())
                                        .collect(),
                                    cx,
                                )
                            }),
                    });
                let result = result.map(|()| json!({"sessionId": conversation}));
                this.schedule_mobile_push(cx);
                finish(this, request, result);
            });
        })
        .detach();
    }

    /// A new session from the phone, set up as a new desktop tab would be and
    /// to the phone's model sheet choice, then sent its first message.
    fn mobile_start(
        &mut self,
        request: Request,
        finish: impl FnOnce(&mut Shell, Request, Result<Value, String>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let params = request.params.clone();
        let prepared = (|| {
            let text = message_text(&params)?;
            let cwd =
                self.mobile_project_path(&string(&params, "projectId").unwrap_or_default(), cx)?;
            let (default_kind, default_model, default_access) = self.mobile_defaults(&cwd, cx);
            let chosen = string(&params, "harness").as_deref().and_then(Kind::parse);
            let kind = chosen.unwrap_or(default_kind);
            let model = start_model(
                &self.workspace.preferences,
                &cwd,
                chosen,
                string(&params, "model"),
                default_model,
            );
            let access = params["runtimeMode"]
                .as_str()
                .filter(|mode| {
                    crate::conversation::mobile_access_modes().any(|(id, ..)| id == *mode)
                })
                .map_or(default_access, AccessMode::from_id);
            let account = self.mobile_account(kind, &cwd, &params, cx)?;
            Ok::<_, String>((text, cwd, kind, model, access, account))
        })();
        let (text, cwd, kind, model, access, account) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => return finish(self, request, Err(error)),
        };
        let effort = crate::conversation::preferred_effort(kind.id(), cx);
        let mut chosen_settings = model_settings(&params);
        let stage = self.stage_mobile_attachments(&params, cx);
        let store = self.store.clone();
        let work = cx.background_executor().spawn(async move {
            let attachments = stage.await?;
            let root = PathBuf::from(&cwd);
            let worktree = match params["worktreePath"].as_str() {
                Some(path) => Some(
                    project::resolve_root(&root, Some(path))?
                        .to_string_lossy()
                        .into_owned(),
                ),
                None => None,
            };
            let store = locked(&store)?;
            let summary = store.create(kind.id(), &cwd)?;
            let mut settings = session_loading::new_session_settings(
                store
                    .desktop_preferences()
                    .and_then(|preferences| preferences.session_defaults(kind.id(), &cwd)),
                model,
            );
            settings.access = access;
            settings.account = account;
            if let Some(effort) = chosen_settings.remove("effort").or(effort) {
                settings.effort = Some(effort);
            }
            if let Some(fast) = chosen_settings.remove("fast") {
                settings.fast = fast == "true";
            }
            if let Some(thinking) = chosen_settings.remove("thinking") {
                settings.thinking = Some(thinking == "true");
            }
            settings.model_settings.extend(chosen_settings);
            settings.worktree_cwd = worktree;
            // A new worktree off HEAD is made on the first send, as automations do.
            settings.new_worktree = params["workspaceMode"] == "worktree";
            store.save_agent_settings(summary.id, &settings)?;
            Ok::<_, String>((summary, settings, attachments))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let result = result.and_then(|(summary, settings, attachments)| {
                    if !this.mobile_exposed(&summary.cwd) {
                        return Err(DIRECT_HOST.into());
                    }
                    let id = summary.id;
                    this.mobile.started.insert(id);
                    this.add(summary, cx);
                    if let Some(view) = this.sessions.get(&id) {
                        view.update(cx, |v, cx| {
                            v.install_transfer(settings, None, cx);
                            v.mobile_submit(text, attachments, cx);
                        });
                    }
                    this.order.retain(|s| *s != id);
                    this.order.insert(0, id);
                    this.invalidate_chrome(cx);
                    this.persist(cx);
                    cx.notify();
                    Ok(json!({"sessionId": this.mobile_session_id(id)}))
                });
                this.publish_mobile_catalog(cx);
                finish(this, request, result);
            });
        })
        .detach();
    }

    // MARK: notifications

    /// Sends a session's notice to paired phones: always a Mono's, and
    /// another's while a phone started its current turn, which its finish
    /// ends. Not while the desktop shows that session in front of the user.
    pub(super) fn notify_mobile(
        &mut self,
        summary: &Session,
        category: &str,
        body: &str,
        cx: &mut Context<Self>,
    ) {
        let id = summary.id;
        let from_phone = if category == "agentFinished" {
            self.mobile.started.remove(&id)
        } else {
            self.mobile.started.contains(&id)
        };
        // A Mono's own chat, or one of its habit runs.
        let mono = self.monos.as_ref().and_then(|monos| {
            let mono = monos.read(cx).notification_mono(id)?;
            Some((mono.id.clone(), mono.label(), mono.session_id != Some(id)))
        });
        if self.mobile.host.is_none()
            || !self.mobile_exposed(&summary.cwd)
            || (mono.is_none() && !from_phone)
            || (self.window_active && self.notice_session_visible(id, cx))
        {
            return;
        }
        // A Mono's own messages are their own category; its questions and
        // approvals are like any agent's.
        let category = match category {
            "agentApproval" | "agentQuestion" => category,
            _ if mono.is_some() => "monoMessages",
            _ => category,
        };
        let details = self
            .mobile
            .host
            .as_ref()
            .is_some_and(MobileHost::push_details);
        let notice = self.mobile_notice(summary, category, mono, body, details, cx);
        self.send_mobile_notice(category, notice, cx);
    }

    /// What a notice tells phones. Without `details` it only says to look:
    /// what it is about stays between this desktop and the phone.
    fn mobile_notice(
        &mut self,
        summary: &Session,
        category: &str,
        mono: Option<(String, String, bool)>,
        body: &str,
        details: bool,
        cx: &mut Context<Self>,
    ) -> notify::Notice {
        let id = summary.id;
        let kind = match category {
            "agentApproval" => notify::Kind::Approval,
            "agentQuestion" => notify::Kind::Question,
            "monoMessages" => notify::Kind::Mono,
            _ if self
                .notification_chat(id, cx)
                .is_some_and(|chat| chat.read(cx).notification_turn_failed(cx)) =>
            {
                notify::Kind::Failed
            }
            _ => notify::Kind::Finished,
        };
        let details = details.then(|| {
            let body = delivery::clip_body(body);
            match &mono {
                Some((_, name, _)) => notify::Details {
                    title: name.clone(),
                    subtitle: None,
                    body,
                },
                None => notify::Details {
                    title: natsu_core::session_title::display_title(
                        &summary.title,
                        &summary.provider,
                    )
                    .to_owned(),
                    subtitle: Some(self.mobile_notice_project(summary, cx).0),
                    body,
                },
            }
        });
        // A habit run's question is in its own session, not the Mono's chat.
        let reference = match mono {
            Some((mono, _, habit)) if !habit || !self.session_summaries.contains_key(&id) => {
                format!("mono:{mono}")
            }
            _ => self.mobile_session_id(id),
        };
        notify::Notice {
            kind,
            details,
            reference,
            // A phone paired with several computers opens it on this one.
            node: self.mobile.host.as_ref().and_then(MobileHost::fingerprint),
        }
    }

    /// Where a notice's reference leads on the phone; null once it is gone.
    /// A reference is a conversation's own ID, so it outlives a restart.
    fn mobile_resolve_notice(&mut self, params: &Value, cx: &App) -> Result<Value, String> {
        let reference = string(params, "ref").unwrap_or_default();
        let id = match self.mobile_target(&reference, cx) {
            Ok(Target::Mono(mono)) => return Ok(json!({"monoId": mono})),
            Ok(Target::Session(id)) => id,
            Err(error) if error == DIRECT_HOST => return Err(error),
            Err(_) => return Ok(Value::Null),
        };
        let Some(summary) = self.session_summaries.get(&id).cloned() else {
            return Ok(Value::Null);
        };
        let mut data = self.mobile_notice_session(&summary, cx);
        // The phone opens a habit run as it does a Mono's sessions, in any
        // project.
        if let Some(monos) = &self.monos
            && let Some(mono) = monos.read(cx).notification_mono(id)
        {
            data["monoId"] = json!(mono.id);
        }
        Ok(data)
    }

    /// The project a session's notice is filed under, by name and path.
    fn mobile_notice_project(&self, summary: &Session, cx: &App) -> (String, String) {
        let key = natsu_core::files::path_key(&summary.cwd);
        let path = self
            .mobile_projects(cx)
            .into_iter()
            .find(|path| natsu_core::files::path_key(path) == key)
            .unwrap_or_else(|| summary.cwd.clone());
        (self.appearance(&path).label(&path), path)
    }

    /// Where a tap on a session's notice opens it on the phone.
    fn mobile_notice_session(&mut self, summary: &Session, cx: &App) -> Value {
        let (_, path) = self.mobile_notice_project(summary, cx);
        json!({
            "projectId": project_id(&path),
            "sessionId": self.mobile_session_id(summary.id),
        })
    }

    /// A turn the phone started ended with no finish to tell it of, as when
    /// it was stopped: the session's next turns are the desktop's again.
    pub(super) fn mobile_turn_ended(&mut self, id: i64) {
        self.mobile.started.remove(&id);
    }

    /// A Mono's report, posted to its chat on its own.
    pub(super) fn notify_mobile_post(&mut self, session: i64, body: &str, cx: &mut Context<Self>) {
        if let Some(view) = self.notification_chat(session, cx) {
            let summary = view.read(cx).summary.clone();
            self.notify_mobile(&summary, "monoMessages", body, cx);
        }
    }

    fn send_mobile_notice(&self, category: &str, notice: notify::Notice, cx: &App) {
        let Some(host) = self.mobile.host.clone() else {
            return;
        };
        let recipients = host.push_recipients(category);
        if recipients.is_empty() {
            return;
        }
        cx.background_executor()
            .spawn(async move {
                match notify::send(&recipients, &notice) {
                    Ok(gone) if !gone.is_empty() => {
                        let _ = host.forget_push_tokens(&gone);
                    }
                    Ok(_) => {}
                    Err(error) => eprintln!("Mobile notification not sent: {error}"),
                }
            })
            .detach();
    }

    /// The account a new session uses: the phone's pick, checked against the
    /// final provider, else the project's selection.
    fn mobile_account(
        &self,
        kind: Kind,
        cwd: &str,
        params: &Value,
        cx: &App,
    ) -> Result<natsu_core::accounts::Profile, String> {
        let Some(center) = crate::accounts::get(cx) else {
            return Ok(Default::default());
        };
        let center = center.read(cx);
        let Some(id) = params.get("providerAccountId").filter(|v| !v.is_null()) else {
            return Ok(center.selected(kind, cwd));
        };
        if !natsu_core::accounts::supports_profiles(kind) {
            return Err("This provider does not support account switching".into());
        }
        match id.as_str() {
            Some(id) if center.book.exists(kind, id) => Ok(center.profile(id)),
            _ => Err(
                "Account is no longer available. Choose another account in the model picker."
                    .into(),
            ),
        }
    }

    /// Files a phone sent with a message, as `{ name, mimeType, data }` in
    /// base64, written where pasted files go and checked as attachments are.
    fn stage_mobile_attachments(
        &self,
        params: &Value,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<PathBuf>, String>> {
        let value = params["attachments"].clone();
        let store = self.store.clone();
        cx.background_executor().spawn(async move {
            if value.is_null() {
                return Ok(Vec::new());
            }
            let items = value
                .as_array()
                .filter(|items| items.len() <= MAX_ATTACHMENTS)
                .ok_or(format!("Attach up to {MAX_ATTACHMENTS} files"))?;
            if items.is_empty() {
                return Ok(Vec::new());
            }
            let root = locked(&store)?
                .data_dir()
                .map(Path::to_path_buf)
                .unwrap_or_else(std::env::temp_dir)
                .join("attachments");
            std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
            let mut paths = Vec::new();
            for item in items {
                let name = item["name"]
                    .as_str()
                    .map(str::trim)
                    .filter(|name| !name.is_empty() && name.len() <= 255)
                    .ok_or("An attachment is missing its name")?;
                let data = item["data"]
                    .as_str()
                    .ok_or_else(|| format!("{name} has no contents"))?;
                use base64::Engine;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .map_err(|_| format!("{name} could not be read"))?;
                // Only the file name survives; a phone never picks the folder.
                let safe: String = Path::new(name)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "attachment".into())
                    .chars()
                    .map(|c| {
                        if c.is_control() || c == '/' || c == '\\' {
                            '_'
                        } else {
                            c
                        }
                    })
                    .collect();
                let path = root.join(format!("mobile-{}-{safe}", natsu_core::mono::new_id()));
                std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
                paths.push(path);
            }
            natsu_core::composer::validate_attachments(&paths)?;
            Ok(paths)
        })
    }

    // MARK: models and accounts

    /// What the phone's model sheet offers: each provider the desktop picker
    /// shows, their models and settings, the permission modes, the accounts,
    /// and what the conversation or a new session in the project runs with.
    fn mobile_models(&mut self, request: Request, cx: &mut Context<Self>) {
        let params = request.params.clone();
        let current = match string(&params, "conversationId") {
            Some(conversation) => self.mobile_target(&conversation, cx).and_then(|target| {
                let view = match &target {
                    Target::Session(id) => self.sessions.get(id).cloned(),
                    Target::Mono(mono) => {
                        self.monos.as_ref().and_then(|m| m.read(cx).open_chat(mono))
                    }
                };
                match view {
                    Some(view) => {
                        let v = view.read(cx);
                        Ok((
                            v.summary.cwd.clone(),
                            Kind::from_id(&v.summary.provider),
                            v.mobile_model().map(str::to_owned),
                            v.mobile_model_settings(),
                            v.settings.access,
                            Some(v.settings.account.id.clone()),
                        ))
                    }
                    None => match target {
                        Target::Session(id) => {
                            let summary = self
                                .session_summaries
                                .get(&id)
                                .ok_or("Session is no longer available")?;
                            let settings =
                                locked(&self.store)?.agent_settings(id)?.unwrap_or_default();
                            Ok((
                                summary.cwd.clone(),
                                Kind::from_id(&summary.provider),
                                settings.model.clone(),
                                mobile_settings_of(&settings),
                                settings.access,
                                Some(settings.account.id.clone()),
                            ))
                        }
                        // Not open here: what its saved conversation runs with.
                        Target::Mono(mono) => {
                            let id = self
                                .monos
                                .as_ref()
                                .and_then(|m| m.read(cx).roster.get(&mono)?.session_id)
                                .ok_or(
                                    "This conversation is still opening on desktop; try again",
                                )?;
                            let store = locked(&self.store)?;
                            let (cwd, provider) = match self.session_summaries.get(&id) {
                                Some(summary) => (summary.cwd.clone(), summary.provider.clone()),
                                None => store
                                    .sessions()?
                                    .into_iter()
                                    .find(|s| s.id == id)
                                    .map(|s| (s.cwd, s.provider))
                                    .ok_or("Session is no longer available")?,
                            };
                            let settings = store.agent_settings(id)?.unwrap_or_default();
                            Ok((
                                cwd,
                                Kind::from_id(&provider),
                                settings.model.clone(),
                                mobile_settings_of(&settings),
                                settings.access,
                                Some(settings.account.id.clone()),
                            ))
                        }
                    },
                }
            }),
            None => self
                .mobile_project_path(&string(&params, "projectId").unwrap_or_default(), cx)
                .map(|cwd| {
                    let (kind, model, access) = self.mobile_defaults(&cwd, cx);
                    let mut settings = HashMap::new();
                    if let Some(effort) = crate::conversation::preferred_effort(kind.id(), cx) {
                        settings.insert("effort".into(), effort);
                    }
                    (cwd, kind, model, settings, access, None)
                }),
        };
        let (cwd, kind, model, settings, access, account) = match current {
            Ok(current) => current,
            Err(error) => return request.reply(Err(error)),
        };
        let hidden = hidden_providers(&self.workspace.preferences, &cwd);
        let center = crate::accounts::get(cx).map(|c| c.read(cx));
        let account_kinds = [Kind::Claude, Kind::Codex];
        let accounts: Vec<Value> = center
            .map(|center| {
                account_kinds
                    .iter()
                    .flat_map(|kind| center.book.list(*kind))
                    .map(|a| {
                        let mut value =
                            json!({"id": a.id, "provider": a.provider, "label": a.label});
                        if a.id == natsu_core::accounts::DEFAULT {
                            value["isDefault"] = json!(true);
                        }
                        value
                    })
                    .collect()
            })
            .unwrap_or_default();
        let selected: serde_json::Map<String, Value> = account_kinds
            .iter()
            .map(|k| {
                (
                    k.id().to_owned(),
                    json!(
                        center
                            .map(|c| c.book.selected(*k, &cwd))
                            .unwrap_or_default()
                    ),
                )
            })
            .collect();
        let profiles: Vec<(Kind, natsu_core::accounts::Profile)> = Kind::ALL
            .into_iter()
            .map(|k| {
                let profile = center.map(|c| c.selected(k, &cwd)).unwrap_or_default();
                (k, profile)
            })
            .collect();
        let account = account.filter(|_| natsu_core::accounts::supports_profiles(kind));
        let work = cx.background_executor().spawn(async move {
            let harnesses: Vec<Kind> = profiles
                .iter()
                .map(|(k, _)| *k)
                .filter(|k| !hidden.iter().any(|h| h == k.id()))
                .filter(|k| natsu_core::provider::resolve(*k).is_some())
                .collect();
            let mut current_model = mobile_catalog::model_id(kind, model.as_deref());
            let models: Vec<Value> = profiles
                .iter()
                .filter(|(k, _)| harnesses.contains(k))
                .flat_map(|(k, profile)| {
                    let rows = natsu_core::catalog::models_for(*k, profile).unwrap_or_default();
                    if *k == kind {
                        current_model = mobile_catalog::current_model_id(kind, model.as_deref(), &rows);
                    }
                    rows
                        .into_iter()
                        .map(move |m| catalog_model(*k, m))
                })
                .collect();
            let mut current = json!({
                "harness": kind.id(),
                "model": current_model,
                "modelSettings": settings,
                "runtimeMode": access.id(),
            });
            if let Some(account) = account {
                current["providerAccountId"] = json!(account);
            }
            json!({
                "harnesses": harnesses.iter().map(|k| json!({"id": k.id(), "label": k.label()})).collect::<Vec<_>>(),
                "models": models,
                "runtimeModes": crate::conversation::mobile_access_modes()
                    .map(|(id, label, hint)| json!({"id": id, "label": label, "hint": hint}))
                    .collect::<Vec<_>>(),
                "accounts": accounts,
                "selectedAccounts": selected,
                "current": current,
            })
        });
        cx.spawn(async move |_, _| request.reply(Ok(work.await)))
            .detach();
    }

    /// The desktop footer's usage windows for a provider's accounts, from the
    /// same cache; only an explicit refresh probes again.
    /// A document a Mono wrote, for the phone's reader: only one a Mono's
    /// chat lists, read from the store when the roster has no body for it.
    fn mobile_document(&mut self, request: Request, cx: &mut Context<Self>) {
        let id = string(&request.params, "documentId").unwrap_or_default();
        let listed = self.monos.as_ref().and_then(|monos| {
            monos.read(cx).roster.monos.iter().find_map(|mono| {
                let document = mono.documents.iter().find(|d| d.id == id);
                (document.is_some() || mono.desktop_document_ids.contains(&id))
                    .then(|| document.cloned())
            })
        });
        let Some(document) = listed else {
            return request.reply(Err("This document is no longer available".into()));
        };
        // A visual runs here and goes as its rendered tree, which the phone
        // draws with the same dither; its source stays on the desktop.
        let reply = |document: natsu_core::mono::Document| {
            let mut value =
                json!({"title": document.title, "kind": document.kind, "body": document.body});
            if document.kind == "visual" {
                match visual_tree(&document.body) {
                    Ok(tree) => value["tree"] = tree,
                    Err(error) => value["treeError"] = json!(error),
                }
            }
            value
        };
        if let Some(document) = document.filter(|d| !d.body.is_empty()) {
            return request.reply(Ok(reply(document)));
        }
        let store = self.store.clone();
        let work = cx
            .background_executor()
            .spawn(async move { locked(&store)?.mono_document(&id) });
        cx.spawn(async move |_, _| {
            request.reply(work.await.and_then(|document| {
                document
                    .map(reply)
                    .ok_or_else(|| "This document is no longer available".into())
            }))
        })
        .detach();
    }

    /// A Mono's details for the phone's profile, or a change to its look.
    fn mobile_mono(&mut self, request: Request, cx: &mut Context<Self>) {
        let id = string(&request.params, "monoId").unwrap_or_default();
        let Some(monos) = self.monos.clone() else {
            return request.reply(Err("Mono is no longer available".into()));
        };
        let result = if matches!(request.method.as_str(), "mono.reset" | "mono.delete") {
            let reset = request.method == "mono.reset";
            let result = monos.update(cx, |monos, cx| {
                if reset {
                    monos.mobile_reset(&id, cx)
                } else {
                    monos.mobile_delete(&id, cx)
                }
            });
            if result.is_ok() {
                self.publish_mobile_catalog(cx);
                // A reset chat is a new one: phones watching it follow it now.
                self.push_mobile_watches(cx);
            }
            result
        } else if request.method == "mono.update" {
            // Projects come as the phone's IDs; the roster keeps paths.
            let mut params = request.params.clone();
            if let Some(add) = string(&request.params, "addProject") {
                match self.mobile_project_path(&add, cx) {
                    Ok(path) => params["addPath"] = json!(path),
                    Err(error) => return request.reply(Err(error)),
                }
            }
            if let Some(remove) = string(&request.params, "removeProject") {
                let paths: Vec<String> = monos
                    .read(cx)
                    .roster
                    .get(&id)
                    .map(|mono| {
                        mono.projects
                            .iter()
                            .filter(|p| project_id(p) == remove && self.mobile_exposed(p))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                params["removePaths"] = json!(paths);
            }
            let result = monos.update(cx, |monos, cx| monos.mobile_update(&id, &params, cx));
            // The phone's drawer and header show the new look at once.
            if result.is_ok() {
                self.publish_mobile_catalog(cx);
            }
            result
        } else {
            let mut views = self.mono_session_views(cx);
            views.retain(|view| self.mobile_exposed(&view.cwd));
            monos.update(cx, |monos, cx| monos.mobile_profile(&id, &views, cx))
        };
        request.reply(result);
    }

    /// A Mono's soul or memory for the phone to read, or its edit to save.
    fn mobile_mono_file(&mut self, request: Request, cx: &mut Context<Self>) {
        let id = string(&request.params, "monoId").unwrap_or_default();
        let Some(monos) = self.monos.clone() else {
            return request.reply(Err("Mono is no longer available".into()));
        };
        let work = monos.update(cx, |monos, cx| monos.mobile_file(&id, &request.params, cx));
        cx.spawn(async move |_, _| request.reply(work.await))
            .detach();
    }

    fn mobile_usage(&mut self, request: Request, cx: &mut Context<Self>) {
        let kind = match request.params["provider"].as_str() {
            Some("claude") => Kind::Claude,
            Some("codex") => Kind::Codex,
            _ => {
                return request.reply(Err(
                    "Usage is only available for Claude Code and Codex accounts".into(),
                ));
            }
        };
        let Some(center) = crate::accounts::get(cx) else {
            return request.reply(Ok(json!({"accounts": {}})));
        };
        let refresh = request.params["refresh"] == true;
        let accounts: Vec<String> = center
            .read(cx)
            .book
            .list(kind)
            .into_iter()
            .map(|a| a.id)
            .collect();
        center.update(cx, |center, cx| {
            for id in &accounts {
                let key = crate::accounts::Key::new(kind, center.profile(id), None);
                center.refresh(key, refresh, cx);
            }
        });
        let show_remaining = self.workspace.preferences.show_remaining_usage;
        cx.spawn(async move |_, cx| {
            // Wait briefly for probes in flight, as the footer would.
            for _ in 0..50 {
                let fetching = cx
                    .update(|cx| {
                        let center = center.read(cx);
                        accounts.iter().any(|id| {
                            let key = crate::accounts::Key::new(kind, center.profile(id), None);
                            center.usage.get(&key).is_some_and(|state| state.fetching)
                        })
                    });
                if !fetching {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(200)).await;
            }
            let result = cx.update(|cx| {
                let center = center.read(cx);
                let now = natsu_core::usage::now_ms();
                let snapshots: serde_json::Map<String, Value> = accounts
                    .iter()
                    .map(|id| {
                        let key = crate::accounts::Key::new(kind, center.profile(id), None);
                        let state = center.usage.get(&key);
                        let status = center.status(kind, id);
                        let snapshot = state.and_then(|s| s.snapshot.as_ref());
                        let meters: Vec<Value> = snapshot
                            .map(|s| s.windows.as_slice())
                            .unwrap_or_default()
                            .iter()
                            .filter_map(|window| {
                                let title = match window.minutes {
                                    300 => "5h",
                                    10_080 => "Weekly",
                                    43_200 => "Monthly",
                                    _ => return None,
                                };
                                let used = window.used_percent.clamp(0., 100.);
                                let percent = if show_remaining { 100. - used } else { used };
                                let reset = match window.resets_at {
                                    None => window.label(),
                                    Some(at) if at <= now => "reset due".into(),
                                    Some(at) => format!("Resets in {}", natsu_core::usage::duration(at - now)),
                                };
                                Some(json!({
                                    "title": title,
                                    "usedPercent": used,
                                    "percent": percent,
                                    "label": format!("{percent:.0}% {}", if show_remaining { "left" } else { "used" }),
                                    "reset": reset,
                                }))
                            })
                            .collect();
                        (
                            id.clone(),
                            json!({
                                "status": {
                                    "tone": tone_id(status.tone),
                                    "label": status.label,
                                    "detail": status.detail,
                                },
                                "updatedAt": snapshot.map_or(0, |s| s.updated_at),
                                "stale": state.is_none_or(|s| s.fetching || s.error.is_some()),
                                "meters": meters,
                            }),
                        )
                    })
                    .collect();
                json!({"accounts": snapshots})
            });
            request.reply(Ok(result));
        })
        .detach();
    }
}

fn tone_id(tone: Tone) -> &'static str {
    match tone {
        Tone::Ready => "ready",
        Tone::Low => "low",
        Tone::Exhausted => "exhausted",
        Tone::Checking => "checking",
        _ => "unknown",
    }
}

/// An older page's turn ID, `p{cursor}t{row}`: its page's store cursor and
/// the row its turn starts at.
fn page_turn(id: &str) -> Option<(i64, usize)> {
    let (cursor, row) = id.strip_prefix('p')?.split_once('t')?;
    Some((cursor.parse().ok()?, row.parse().ok()?))
}

/// See `Shell::mobile_older_page`. Before a page's first turn it reads the
/// page before that one.
fn older_page(
    store: &natsu_core::store::Store,
    session: i64,
    mut cursor: i64,
    before: Option<usize>,
    limit: usize,
    mut look: PageLook,
) -> Result<Value, String> {
    if look.harness.is_empty()
        && let Some(saved) = store.sessions()?.into_iter().find(|s| s.id == session)
    {
        look.harness = saved.provider;
        look.cwd = saved.cwd;
    }
    let mut page = store.load_before(session, cursor, false)?;
    let mut before = before.map(|row| format!("t{row}"));
    loop {
        // The page's turns, or None when the turn asked for is its first.
        let turns = {
            let snapshot = Snapshot {
                updated_at: 0,
                rows: &page.rows,
                turns: &page.turns,
                cwd: &look.cwd,
                harness: &look.harness,
                model: look.model.clone(),
                busy: false,
                waiting: None,
                mono: look.mono.clone(),
                pending: Vec::new(),
                launches: &look.launches,
                question: Value::Null,
                approvals: json!([]),
                run_id: Value::Null,
                follow_up: None,
                history: page.before,
                usage_limit: Value::Null,
            };
            let source = snapshot.source();
            let ids = turns::turn_ids(&source);
            let end = match &before {
                Some(id) => ids
                    .iter()
                    .position(|turn| turn == id)
                    .ok_or("This part of the conversation is no longer available")?,
                None => ids.len(),
            };
            let start = end.saturating_sub(limit);
            (end > 0).then(|| (start, turns::build(&source, start..end)))
        };
        let Some((start, mut built)) = turns else {
            // Before this page's first turn: the page above it, if any.
            let Some(above) = page.before else {
                return Ok(json!({"turns": [], "older": false}));
            };
            cursor = above;
            page = store.load_before(session, cursor, false)?;
            before = None;
            continue;
        };
        for turn in &mut built {
            let id = turn["id"].as_str().map(|id| format!("p{cursor}{id}"));
            if let Some(id) = id {
                turn["id"] = json!(id);
            }
        }
        return Ok(json!({"turns": built, "older": start > 0 || page.before.is_some()}));
    }
}

fn saved_snapshot(saved: &Saved) -> Snapshot<'_> {
    Snapshot {
        updated_at: saved.updated_at,
        usage_limit: crate::conversation::mobile_usage_state(
            saved.id,
            &saved.harness,
            saved.settings.model.as_deref(),
            &saved.settings,
            saved.settings.usage_limit.as_ref(),
            false,
            saved.cwd.starts_with("remote://"),
        ),
        rows: &saved.rows,
        turns: &saved.settings.turns,
        cwd: &saved.cwd,
        harness: &saved.harness,
        model: saved.settings.model.clone(),
        busy: false,
        waiting: None,
        mono: saved.mono.clone(),
        pending: Vec::new(),
        launches: &saved.launches,
        question: Value::Null,
        approvals: json!([]),
        run_id: Value::Null,
        follow_up: None,
        history: saved.history,
    }
}

fn message_text(params: &Value) -> Result<String, String> {
    let text = params["text"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned();
    let attached = params["attachments"]
        .as_array()
        .is_some_and(|a| !a.is_empty());
    if (text.is_empty() && !attached) || text.len() > MAX_MESSAGE {
        return Err("Enter a message under 100,000 characters".into());
    }
    Ok(text)
}

/// A model sheet's settings, keeping only well-formed ones.
fn model_settings(params: &Value) -> HashMap<String, String> {
    params["modelSettings"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| {
            let value = value.as_str()?;
            (key.len() <= 64 && value.len() <= 64).then(|| (key.clone(), value.to_owned()))
        })
        .collect()
}

fn mobile_settings_of(settings: &Settings) -> HashMap<String, String> {
    let mut values = settings.model_settings.clone();
    if let Some(effort) = &settings.effort {
        values.insert("effort".into(), effort.clone());
    }
    values.insert("fast".into(), settings.fast.to_string());
    if let Some(thinking) = settings.thinking {
        values.insert("thinking".into(), thinking.to_string());
    }
    values
}

fn title_case(value: &str) -> String {
    let mut chars = value.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// A catalog model as the phone's model sheet lists it, with its settings.
fn catalog_model(kind: Kind, model: natsu_core::catalog::Model) -> Value {
    let toggle = |id: &str, label: &str| {
        json!({
            "id": id, "label": label, "kind": "toggle", "value": "false",
            "options": [{"value": "true", "label": "On"}, {"value": "false", "label": "Off"}],
        })
    };
    let mut settings = Vec::new();
    if !model.efforts.is_empty() {
        settings.push(json!({
            "id": "effort",
            "label": "Reasoning",
            "kind": "select",
            "value": model.default_effort.clone().or_else(|| model.efforts.first().cloned()).unwrap_or_default(),
            "options": model.efforts.iter().map(|e| json!({"value": e, "label": title_case(e)})).collect::<Vec<_>>(),
        }));
    }
    if model.fast {
        settings.push(toggle("fast", "Fast"));
    }
    if model.thinking {
        settings.push(toggle("thinking", "Thinking"));
    }
    for control in &model.controls {
        let is_toggle = control.choices.len() == 2
            && control
                .choices
                .iter()
                .all(|(value, _)| value == "true" || value == "false");
        settings.push(json!({
            "id": control.id,
            "label": control.name,
            "kind": if is_toggle { "toggle" } else { "select" },
            "value": control.current,
            "options": control.choices.iter().map(|(value, label)| json!({"value": value, "label": label})).collect::<Vec<_>>(),
        }));
    }
    json!({
        "id": mobile_catalog::model_id(kind, Some(&model.id)),
        "harness": kind.id(),
        "name": pickers::model_display_name(kind, &model.id, &model.name).to_string(),
        "settings": settings,
    })
}

/// The model a provider picked by the phone starts with: project, then Settings.
fn explicit_model(prefs: &crate::settings::Preferences, cwd: &str, kind: Kind) -> Option<String> {
    new_chat_choice::NewChatChoice::explicit(prefs, cwd, kind)
        .model
        .and_then(|model| natsu_core::store::native_model(&model, kind.id()))
}

/// The model a phone-started session gets: the phone's own pick, else the
/// project then Settings model of an explicit provider, else the new-chat default.
fn start_model(
    prefs: &crate::settings::Preferences,
    cwd: &str,
    chosen: Option<Kind>,
    requested: Option<String>,
    default_model: Option<String>,
) -> Option<String> {
    match (chosen, requested) {
        (Some(kind), Some(model)) if model.len() <= 256 => {
            natsu_core::store::native_model(&model, kind.id())
        }
        (Some(kind), _) => explicit_model(prefs, cwd, kind),
        _ => default_model,
    }
}

/// Providers the phone's model sheet leaves out. Remote projects list them all,
/// as the desktop model picker does.
fn hidden_providers(prefs: &crate::settings::Preferences, cwd: &str) -> Vec<String> {
    if natsu_core::remote::parse_remote_path(cwd).is_some() {
        return Vec::new();
    }
    prefs.hidden_for(cwd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn reply_receipts_from_phones_only_clear_the_matching_session_and_reply(
        cx: &mut gpui::TestAppContext,
    ) {
        let (window, saved, _) = super::super::tests::window(cx);
        let conversation = window
            .update(cx, |shell, _, cx| {
                locked(&shell.store)
                    .unwrap()
                    .record_unread_reply(saved, "latest")
                    .unwrap();
                shell.set_unread_reply(saved, Some("latest".into()), cx);
                let key = shell.mobile_session_id(saved);
                shell.mobile.ids.insert(saved, key.clone());
                key
            })
            .unwrap();
        for (id, expected) in [("old", false), ("latest", true), ("latest", false)] {
            let (request, mut response) = Request::fake(
                "conversation.markRead",
                json!({
                    "conversationId":conversation, "replyId":id
                }),
            );
            window
                .update(cx, |shell, w, cx| {
                    shell.handle_mobile_request(request, w, cx)
                })
                .unwrap();
            cx.run_until_parked();
            assert_eq!(
                response.try_recv().unwrap().unwrap(),
                json!({"changed":expected})
            );
            window
                .update(cx, |shell, _, _| {
                    assert_eq!(shell.unread_replies.contains_key(&saved), id == "old");
                    assert_eq!(
                        locked(&shell.store)
                            .unwrap()
                            .unread_replies()
                            .unwrap()
                            .contains_key(&saved),
                        id == "old"
                    );
                })
                .unwrap();
        }
    }

    #[gpui::test]
    fn mobile_catalog_matches_sidebar_visibility_for_saved_and_open_sessions(
        cx: &mut gpui::TestAppContext,
    ) {
        let (window, saved, blank) = super::super::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                let paths = shell.mobile_projects(cx);
                let ids = |shell: &Shell, cx: &App| {
                    shell
                        .mobile_catalog_sessions(&paths, cx)
                        .into_iter()
                        .map(|entry| entry.id)
                        .collect::<Vec<_>>()
                };
                assert_eq!(
                    ids(shell, cx),
                    vec![saved],
                    "empty tabs must stay out of the phone's history"
                );
                let view = shell.sessions.remove(&saved).unwrap();
                let entries = shell.mobile_catalog_sessions(&paths, cx);
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].id, saved);
                assert!(
                    entries[0].live.is_none(),
                    "history must not need an open desktop view"
                );
                shell.sessions.insert(saved, view.clone());
                shell.sidebar_hidden_sessions.insert(saved);
                assert!(ids(shell, cx).is_empty());
                shell.sidebar_hidden_sessions.remove(&saved);
                view.update(cx, |chat, _| chat.summary.archived = true);
                assert!(ids(shell, cx).is_empty());
                shell.sessions[&blank].update(cx, |chat, _| chat.summary.has_messages = true);
                assert_eq!(
                    ids(shell, cx),
                    vec![blank],
                    "a real conversation with a default title is still history"
                );
            })
            .unwrap();
    }

    const REMOTE: &str = "remote://env/work/app";

    /// The saved session moved to a project on a remote host, and its phone ID.
    fn on_a_host(shell: &mut Shell, id: i64, cx: &mut Context<Shell>) -> String {
        shell.remote = Arc::new(natsu_core::remote::Connections::new(
            std::env::temp_dir().join(format!("natsu-direct-{}", natsu_core::mono::new_id())),
        ));
        shell.workspace.add_project(REMOTE);
        shell.sessions[&id].update(cx, |chat, _| chat.summary.cwd = REMOTE.into());
        shell.session_summaries.get_mut(&id).unwrap().cwd = REMOTE.into();
        shell.mobile_session_id(id)
    }

    fn watch_of(target: Target) -> Watch {
        Watch {
            target,
            tail: 1,
            from: None,
            incremental: false,
            baseline: None,
            follow_up: None,
            saved: None,
            loading: false,
            observed: None,
            _observers: Vec::new(),
        }
    }

    #[gpui::test]
    fn a_saved_watch_follows_the_desktop_opening_and_closing_its_chat(
        cx: &mut gpui::TestAppContext,
    ) {
        let (window, id, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                let view = shell.sessions.remove(&id).unwrap();
                let mut watch = watch_of(Target::Session(id));
                let saved = Arc::new(Saved {
                    id,
                    updated_at: shell.session_summaries[&id].updated_at,
                    settings: Settings::default(),
                    rows: Vec::new(),
                    harness: "codex".into(),
                    cwd: "/fixture".into(),
                    history: None,
                    mono: None,
                    launches: HashMap::new(),
                });
                watch.saved = Some(saved);
                shell.mobile.watches.insert("phone".into(), watch);
                assert!(!shell.observe_mobile_watch("phone", cx));
                shell.session_summaries.get_mut(&id).unwrap().updated_at += 1;
                assert!(shell.observe_mobile_watch("phone", cx));
                assert!(shell.mobile.watches["phone"].saved.is_none());
                assert!(!shell.observe_mobile_watch("phone", cx));
                shell.sessions.insert(id, view);
                assert!(shell.observe_mobile_watch("phone", cx));
                assert_eq!(
                    shell.mobile.watches["phone"].observed,
                    Some(shell.sessions[&id].entity_id())
                );
                assert!(!shell.observe_mobile_watch("phone", cx));
                let view = shell.sessions.remove(&id).unwrap();
                assert!(shell.observe_mobile_watch("phone", cx));
                assert!(shell.mobile.watches["phone"]._observers.is_empty());
                shell.sessions.insert(id, view);
            })
            .unwrap();
    }

    #[test]
    fn a_tail_read_drops_duplicate_messages_and_keeps_control_state() {
        let rows: Vec<_> = (0..45)
            .flat_map(|i| {
                ["user", "assistant"].map(|role| Row {
                    role: role.into(),
                    text: format!("{role} {i}"),
                    first: true,
                    sent_at: None,
                    delivered: false,
                })
            })
            .collect();
        let saved = Saved {
            id: 42,
            updated_at: 12345,
            settings: Settings::default(),
            rows,
            harness: "codex".into(),
            cwd: "/fixture".into(),
            history: None,
            mono: None,
            launches: HashMap::new(),
        };
        let mut snapshot = saved_snapshot(&saved);
        snapshot.busy = true;
        snapshot.run_id = json!("run-42");
        snapshot.follow_up = Some("queue");
        snapshot.approvals = json!([{"instance":"approval"}]);
        snapshot.question = json!({"id":"waiting"});
        let legacy = snapshot.read("chat", None);
        let three = snapshot.read("chat", Some(3));
        assert_eq!(legacy["messages"].as_array().unwrap().len(), 90);
        assert_eq!(legacy["turns"].as_array().unwrap().len(), 30);
        assert_eq!(three["messages"], json!([]));
        assert_eq!(three["older"], true);
        assert_eq!(three["updatedAt"], 12345);
        assert_eq!(three["turns"].as_array().unwrap().len(), 3);
        assert_eq!(three["turns"][0], legacy["turns"][27]);
        assert_eq!(three["followUp"], "queue");
        for key in [
            "id",
            "busy",
            "runId",
            "followUp",
            "usageLimit",
            "question",
            "approvals",
        ] {
            assert_eq!(three[key], legacy[key]);
        }
        assert_eq!(
            snapshot.read("chat", Some(0))["turns"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(snapshot.read("chat", Some(300))["turns"], legacy["turns"]);
    }

    /// Every phone request there is, so that a new one is covered or has to
    /// say here why it needs no check.
    #[gpui::test]
    fn a_chat_from_a_phone_follows_the_access_setting(cx: &mut gpui::TestAppContext) {
        let (window, _, _) = super::super::tests::window(cx);
        cx.update(|cx| cx.set_global(crate::settings::Preferences::default()));
        window
            .update(cx, |shell, _, cx| {
                let cwd = shell.workspace.project.clone();
                assert_eq!(shell.mobile_defaults(&cwd, cx).2, AccessMode::Supervised);
                crate::conversation::set_default_access(AccessMode::Auto, cx);
                assert_eq!(shell.mobile_defaults(&cwd, cx).2, AccessMode::Auto);
            })
            .unwrap();
    }

    #[gpui::test]
    fn no_request_reaches_a_host_that_phones_use_directly(cx: &mut gpui::TestAppContext) {
        const EXEMPT: &[&str] = &[
            // Accounts and Monos are this desktop's own.
            "accounts.usage",
            "mono.document",
            "mono.profile",
            "mono.reset",
            "mono.delete",
            "mono.create",
            "mono.file",
            "mono.saveFile",
            // Only of what the phone itself asked for before.
            "project.fileHighlight",
            "command.status",
        ];
        let (window, id, _) = super::super::tests::window(cx);
        let conversation = window
            .update(cx, |shell, _, cx| on_a_host(shell, id, cx))
            .unwrap();
        for direct in [false, true] {
            for method in natsu_core::mobile::APP_METHODS {
                if EXEMPT.contains(method) || (!direct && *method != "conversation.read") {
                    continue;
                }
                let params = match *method {
                    // Takes nothing but these.
                    "conversation.visualTab" => json!({
                        "conversationId": conversation, "turnId": "t0", "itemId": "r0",
                        "documentId": "d", "revision": "r", "index": 0,
                    }),
                    _ => json!({
                        "conversationId": conversation,
                        "projectId": project_id(REMOTE),
                        "addProject": project_id(REMOTE),
                        "text": "hello",
                        "title": "New title",
                        "decision": "allow",
                        "ref": conversation,
                    }),
                };
                let (request, mut reply) = Request::fake(method, params);
                window
                    .update(cx, |shell, window, cx| {
                        shell.remote.set_direct_phone_access("env", direct);
                        shell.handle_mobile_request(request, window, cx);
                    })
                    .unwrap();
                cx.run_until_parked();
                let reply = reply.try_recv().expect(method);
                if direct {
                    assert_eq!(reply, Err(DIRECT_HOST.into()), "{method}");
                } else {
                    assert!(reply.is_ok(), "{method}: {reply:?}");
                }
            }
        }
    }

    #[gpui::test]
    fn a_notice_names_nothing_until_details_are_on_and_the_phone_asks_where_it_leads(
        cx: &mut gpui::TestAppContext,
    ) {
        let (window, id, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                let mut summary = shell.session_summaries[&id].clone();
                summary.title = "Fix the build".into();
                let conversation = shell.mobile_session_id(id);
                let notice =
                    shell.mobile_notice(&summary, "agentFinished", None, "Done", false, cx);
                assert_eq!(notice.kind, notify::Kind::Finished);
                assert_eq!(notice.details, None);
                assert_eq!(notice.reference, conversation);
                let detailed =
                    shell.mobile_notice(&summary, "agentQuestion", None, "Which?", true, cx);
                assert_eq!(detailed.kind, notify::Kind::Question);
                let details = detailed.details.unwrap();
                assert_eq!(
                    (details.title.as_str(), details.body.as_str()),
                    ("Fix the build", "Which?")
                );
                // Not the project's ID, which is its path.
                assert_eq!(detailed.reference, conversation);

                let mut ask = |reference: &str| {
                    shell
                        .mobile_resolve_notice(&json!({"ref": reference}), cx)
                        .unwrap()
                };
                assert_eq!(
                    ask(&conversation),
                    json!({"projectId": project_id(&summary.cwd), "sessionId": conversation})
                );
                assert_eq!(ask("made-up"), Value::Null);
                assert_eq!(ask("mono:gone"), Value::Null);
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_host_phones_use_directly_leaves_the_catalog_and_open_watches(
        cx: &mut gpui::TestAppContext,
    ) {
        let (window, id, local) = super::super::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                on_a_host(shell, id, cx);
                let shown = |shell: &Shell, cx: &App| {
                    let paths = shell.mobile_projects(cx);
                    let sessions = shell.mobile_catalog_sessions(&paths, cx);
                    (
                        paths.iter().any(|path| path == REMOTE),
                        sessions.iter().any(|entry| entry.id == id),
                    )
                };
                assert_eq!(shown(shell, cx), (true, true));
                for (watch, target) in [("host", id), ("here", local)] {
                    let watch_state = watch_of(Target::Session(target));
                    shell.mobile.watches.insert(watch.into(), watch_state);
                }
                shell.close_blocked_watches(cx);
                assert_eq!(shell.mobile.watches.len(), 2);
                shell.remote.set_direct_phone_access("env", true);
                assert_eq!(shown(shell, cx), (false, false));
                // A frame due next is not sent either.
                shell.push_mobile_watches(cx);
                assert!(!shell.mobile.watches.contains_key("host"));
                assert!(shell.mobile.watches.contains_key("here"));
                assert!(shell.mobile_exposed("/work/natsu"));
                assert!(shell.mobile_exposed("remote://other/work/app"));
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_phone_decides_only_the_approval_it_was_shown(cx: &mut gpui::TestAppContext) {
        let (window, id, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                let conversation = shell.mobile_session_id(id);
                let view = shell.sessions[&id].clone();
                let controls = view.update(cx, |v, cx| v.wait_on_test_approval("1", cx));
                let waiting = |cx: &App| view.read(cx).mobile_approvals()[0].clone();
                let decide = |shell: &mut Shell, instance: &Value, how: &str, cx: &mut Context<Shell>| {
                    shell.mobile_decide_approval(
                        &json!({"conversationId": conversation, "instance": instance, "decision": how}),
                        "Pixel",
                        cx,
                    )
                };
                let first = waiting(cx);
                assert_eq!(first["complete"], true);
                assert!(decide(shell, &first["instance"], "always", cx).is_err());
                assert_eq!(decide(shell, &first["instance"], "allow", cx), Ok(Value::Null));
                use natsu_core::agent::Decision;
                assert!(matches!(controls.recv().unwrap().decision, Decision::Allow));
                match controls.recv().unwrap().decision {
                    Decision::Note(note) => {
                        assert_eq!(note, "Allowed once from Pixel · git status --short")
                    }
                    other => panic!("{other:?}"),
                }
                let again = decide(shell, &first["instance"], "deny", cx).unwrap_err();
                assert_eq!(again, "This request was already allowed from Pixel");

                // A later turn's request under the same provider ID is another.
                let controls = view.update(cx, |v, cx| v.wait_on_test_approval("1", cx));
                assert!(decide(shell, &first["instance"], "allow", cx).is_err());
                assert!(controls.try_recv().is_err());
                let second = waiting(cx)["instance"].clone();
                assert_ne!(first["instance"], second);
                view.update(cx, |v, cx| {
                    assert!(v.decide_notification_request("1", Decision::Deny, cx))
                });
                assert_eq!(
                    decide(shell, &second, "allow", cx).unwrap_err(),
                    "This request was already denied on the desktop"
                );

                // One it cannot show in full can only be denied.
                let controls = view.update(cx, |v, cx| {
                    let controls = v.wait_on_test_approval("2", cx);
                    v.cut_test_approval();
                    controls
                });
                let cut = waiting(cx);
                assert_eq!(cut["complete"], false);
                assert!(cut["detail"].as_str().unwrap().len() <= 16 * 1024);
                assert!(decide(shell, &cut["instance"], "allow", cx).is_err());
                assert!(controls.try_recv().is_err());
                assert_eq!(decide(shell, &cut["instance"], "deny", cx), Ok(Value::Null));
                assert!(matches!(controls.recv().unwrap().decision, Decision::Deny));
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_stop_for_an_earlier_turn_leaves_the_running_one(cx: &mut gpui::TestAppContext) {
        let (window, id, other) = super::super::tests::window(cx);
        window
            .update(cx, |shell, window, cx| {
                let conversation = shell.mobile_session_id(id);
                let old_phone = shell.mobile_session_id(other);
                let view = shell.sessions[&id].clone();
                let unnamed = shell.sessions[&other].clone();
                let mut stop = |conversation: &str, run: Value, cx: &mut Context<Shell>| {
                    let params = json!({"conversationId": conversation, "runId": run});
                    shell
                        .mobile_session_command("session.cancel", &params, window, cx)
                        .unwrap();
                };
                assert_eq!(view.read(cx).mobile_run_id(), None);
                assert_eq!(view.read(cx).mobile_follow_up(cx), None);
                view.update(cx, |v, _| v.busy = true);
                assert!(matches!(
                    view.read(cx).mobile_follow_up(cx),
                    Some("queue" | "steer")
                ));
                let earlier = view.read(cx).mobile_run_id();
                view.update(cx, |v, _| v.submission_generation += 1);
                stop(&conversation, json!(earlier), cx);
                assert!(view.read(cx).busy);
                let running = view.read(cx).mobile_run_id();
                assert_ne!(earlier, running);
                stop(&conversation, json!(running), cx);
                assert!(!view.read(cx).busy);
                // An older phone does not say which turn it means.
                unnamed.update(cx, |v, _| v.busy = true);
                stop(&old_phone, Value::Null, cx);
                assert!(!unnamed.read(cx).busy);
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_repeated_mono_create_returns_the_original_phone_receipt(cx: &mut gpui::TestAppContext) {
        let (window, _, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, window, cx| {
                let (mut request, mut reply) = Request::fake("mono.create", json!({}));
                request.command_id = "phone:create1".into();
                let result = json!({"monoId": "already-created"});
                shell.mobile.receipts.insert(
                    request.command_id.clone(),
                    Receipt::Done(json!(["mono.create", {}]).to_string(), Ok(result.clone())),
                );
                shell.handle_mobile_request(request, window, cx);
                assert_eq!(reply.try_recv().unwrap().unwrap(), result);
                let (status, _) = Request::fake("command.status", json!({"commandId": "create1"}));
                assert_eq!(
                    shell.mobile_command_status(&status).unwrap(),
                    json!({"state":"done", "result":result})
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn command_status_tells_a_command_that_ran_from_one_that_did_not(
        cx: &mut gpui::TestAppContext,
    ) {
        let (window, _, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, _, _| {
                let result = json!({"sessionId": "s"});
                for (id, receipt) in [
                    ("done", Receipt::Done(String::new(), Ok(result.clone()))),
                    ("busy", Receipt::Pending(String::new())),
                ] {
                    shell.mobile.receipts.insert(format!("phone:{id}"), receipt);
                }
                for (id, result) in [
                    ("pushing", None),
                    ("pushed", Some(Ok(json!({"pushed": true})))),
                    ("failed", Some(Err("rejected".into()))),
                ] {
                    let job = GitJob {
                        signature: String::new(),
                        result: Arc::new(Mutex::new(result)),
                    };
                    shell.mobile.git_jobs.insert(format!("phone:{id}"), job);
                }
                let status = |id: &str| {
                    let (request, _reply) =
                        Request::fake("command.status", json!({"commandId": id}));
                    shell.mobile_command_status(&request).unwrap()
                };
                assert_eq!(status("done"), json!({"state": "done", "result": result}));
                assert_eq!(status("busy"), json!({"state": "running"}));
                assert_eq!(status("pushing"), json!({"state": "running"}));
                assert_eq!(status("pushed")["result"]["pushed"], true);
                assert_eq!(status("failed"), json!({"state": "unknown"}));
                assert_eq!(status("never"), json!({"state": "unknown"}));
            })
            .unwrap();
    }

    #[gpui::test]
    fn saved_and_live_usage_tokens_match_and_shell_routes_continuation_controls(
        cx: &mut gpui::TestAppContext,
    ) {
        let (window, id, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.sessions[&id].update(cx, |v, cx| v.load(cx))
            })
            .unwrap();
        cx.run_until_parked();
        let conversation = window
            .update(cx, |shell, _, cx| {
                let conversation = shell.mobile_session_id(id);
                shell.sessions[&id].update(cx, |v, cx| {
                    v.mobile_configure(
                        Some((Kind::Codex, Some("fixture-model".into()))),
                        &HashMap::new(),
                        None,
                        cx,
                    );
                    v.settings.usage_limit = Some(natsu_core::usage::Limit {
                        resets_at: Some(natsu_core::usage::now_ms() + 60_000),
                        resume_at_reset: false,
                    });
                    let token = v.mobile_usage_limit(cx)["token"].clone();
                    v.mobile_resume_usage(&token, Some(true), cx).unwrap();
                });
                conversation
            })
            .unwrap();
        cx.run_until_parked();
        window.update(cx, |shell, window, cx| {
            let store = locked(&shell.store).unwrap();
            let summary = shell.session_summaries[&id].clone();
            let saved = Saved { id, updated_at: summary.updated_at, settings: store.agent_settings(id).unwrap().unwrap(), rows: store.load(id).unwrap().rows, harness: summary.provider, cwd: summary.cwd, history: None, mono: None, launches: HashMap::new() };
            drop(store);
            let from_disk = saved_snapshot(&saved).usage_limit;
            let live = shell.with_live_snapshot(&Target::Session(id), cx, |s| s.usage_limit.clone()).unwrap();
            assert_eq!(from_disk["token"], live["token"]);
            let params = json!({"conversationId":conversation, "token":from_disk["token"], "enabled":false});
            shell.mobile_session_command("session.resumeUsageAtReset", &params, window, cx).unwrap();
            assert!(!shell.sessions[&id].read(cx).settings.usage_limit.as_ref().unwrap().resume_at_reset);
            assert!(shell.mobile_session_command("session.resumeUsageAtReset", &params, window, cx).unwrap_err().contains("changed"));
            shell.sessions[&id].update(cx, |v, _| {
                v.settings.usage_limit.as_mut().unwrap().resets_at = None;
                v.settings.mono = Some(natsu_core::agent::MonoContext { mono: Default::default(), root: "/fixture".into(), executable: "/fixture/binary".into() });
            });
            let token = shell.sessions[&id].read(cx).mobile_usage_limit(cx)["token"].clone();
            let params = json!({"conversationId":conversation, "token":token});
            shell.mobile_session_command("session.resumeUsage", &params, window, cx).unwrap();
            assert!(shell.sessions[&id].read(cx).settings.usage_limit.is_none());
            assert!(shell.mobile_session_command("session.resumeUsage", &params, window, cx).unwrap_err().contains("no longer paused"));
            shell.session_summaries.remove(&id);
            assert!(shell.mobile_session_command("session.resumeUsage", &params, window, cx).unwrap_err().contains("no longer available"));
        }).unwrap();
    }

    #[test]
    fn saved_usage_state_carries_provider_reset_and_recomputes_eligibility() {
        let reset = natsu_core::usage::now_ms() + 7 * 24 * 3_600_000;
        let mut saved = Saved {
            id: 42,
            updated_at: 1337,
            settings: Settings {
                usage_limit: Some(natsu_core::usage::Limit {
                    resets_at: Some(reset),
                    resume_at_reset: true,
                }),
                ..Default::default()
            },
            rows: Vec::new(),
            harness: "codex".into(),
            cwd: "/fixture".into(),
            history: None,
            mono: None,
            launches: HashMap::new(),
        };
        let state = saved_snapshot(&saved).usage_limit;
        assert_eq!(state["resetsAt"], reset);
        assert_eq!(state["canResume"], false);
        assert_eq!(state["resumeAtReset"], true);
        saved.settings.usage_limit.as_mut().unwrap().resets_at =
            Some(natsu_core::usage::now_ms() - 1);
        let state = saved_snapshot(&saved).usage_limit;
        assert_eq!(state["canResume"], true);
        assert_eq!(state["resetLabel"], "Limit has reset");
        saved.cwd = "remote://host/fixture".into();
        let remote = saved_snapshot(&saved).usage_limit;
        assert_eq!(remote["canResume"], false);
        assert_eq!(remote["canAutoResume"], false);
        saved.settings.usage_limit = None;
        assert!(saved_snapshot(&saved).usage_limit.is_null());
    }

    #[test]
    fn model_choices_use_the_same_ids_as_session_cards_and_normalize_back_for_the_cli() {
        let model = natsu_core::catalog::Model {
            alias_target: None,
            id: "claude-opus-5-5".into(),
            name: "Claude Opus 5.5".into(),
            efforts: vec!["high".into()],
            default_effort: Some("high".into()),
            fast: true,
            thinking: false,
            default: true,
            tiers: vec![],
            controls: vec![],
        };
        assert_eq!(
            mobile_catalog::current_model_id(Kind::Claude, None, std::slice::from_ref(&model)),
            "claude:opus-5-5"
        );
        assert_eq!(
            mobile_catalog::current_model_id(
                Kind::Claude,
                Some("opus"),
                std::slice::from_ref(&model)
            ),
            "claude:opus"
        );
        let choice = catalog_model(Kind::Claude, model);
        assert_eq!(choice["id"], "claude:opus-5-5");
        assert_eq!(choice["name"], "Claude Opus 5.5");
        assert_eq!(choice["settings"][0]["value"], "high");
        assert_eq!(
            natsu_core::store::native_model(choice["id"].as_str().unwrap(), "claude").as_deref(),
            Some("claude-opus-5-5")
        );
    }

    #[test]
    fn remote_projects_keep_hidden_providers_in_the_model_sheet() {
        let prefs = crate::settings::Preferences {
            hidden_providers: vec!["claude".into()],
            ..Default::default()
        };
        assert_eq!(hidden_providers(&prefs, "/work/project"), ["claude"]);
        assert!(hidden_providers(&prefs, "remote://env/work/project").is_empty());
    }

    #[test]
    fn a_project_hidden_provider_is_left_out_of_the_model_sheet_for_local_projects() {
        let mut prefs = crate::settings::Preferences {
            hidden_providers: vec!["claude".into()],
            ..Default::default()
        };
        prefs
            .project_providers
            .entry("/work/project".into())
            .or_default()
            .hidden = vec!["codex".into()];
        assert_eq!(
            hidden_providers(&prefs, "/work/project"),
            ["claude", "codex"]
        );
        assert_eq!(hidden_providers(&prefs, "/work/other"), ["claude"]);
        assert!(hidden_providers(&prefs, "remote://env/work/project").is_empty());
    }

    #[test]
    fn an_explicit_phone_provider_without_a_model_uses_its_configured_model() {
        let mut prefs = crate::settings::Preferences {
            default_models: [("claude".into(), "claude-opus-5-5".into())].into(),
            ..Default::default()
        };
        assert_eq!(
            explicit_model(&prefs, "/work/project", Kind::Claude).as_deref(),
            Some("claude-opus-5-5")
        );
        let project = prefs
            .project_providers
            .entry("/work/project".into())
            .or_default();
        project.models = [("claude".into(), "claude-sonnet-5-5".into())].into();
        assert_eq!(
            explicit_model(&prefs, "/work/project", Kind::Claude).as_deref(),
            Some("claude-sonnet-5-5")
        );
        assert_eq!(explicit_model(&prefs, "/work/project", Kind::Codex), None);
    }

    #[test]
    fn an_explicit_phone_provider_that_is_the_default_ignores_the_recent_model() {
        let mut prefs = crate::settings::Preferences {
            recent_models: vec![crate::settings::ModelChoice {
                provider: "claude".into(),
                model: Some("claude-haiku-5-5".into()),
            }],
            ..Default::default()
        };
        let choice = new_chat_choice::resolve(&prefs, "/work/project");
        assert_eq!(choice.kind, Kind::Claude);
        let recent = choice
            .model
            .and_then(|model| natsu_core::store::native_model(&model, "claude"));
        assert_eq!(recent.as_deref(), Some("claude-haiku-5-5"));
        let start = |prefs: &crate::settings::Preferences, chosen, requested: Option<&str>| {
            start_model(
                prefs,
                "/work/project",
                chosen,
                requested.map(Into::into),
                recent.clone(),
            )
        };
        // Omitted: the new-chat default, recent model included.
        assert_eq!(start(&prefs, None, None).as_deref(), recent.as_deref());
        // Explicit without a model: the harness default, not the recent model.
        assert_eq!(start(&prefs, Some(Kind::Claude), None), None);
        prefs
            .default_models
            .insert("claude".into(), "claude-opus-5-5".into());
        assert_eq!(
            start(&prefs, Some(Kind::Claude), None).as_deref(),
            Some("claude-opus-5-5")
        );
        // Explicit with a model: that model.
        assert_eq!(
            start(&prefs, Some(Kind::Claude), Some("claude:sonnet-5-5")).as_deref(),
            Some("claude-sonnet-5-5")
        );
    }

    #[test]
    fn project_ids_match_the_earlier_desktop_encoding() {
        assert_eq!(project_id("/Users/me/My App"), "%2FUsers%2Fme%2FMy%20App");
        assert_eq!(project_id("C:\\code\\é"), "C%3A%5Ccode%5C%C3%A9");
        assert_eq!(project_id("a-b_c.d!~*'()"), "a-b_c.d!~*'()");
    }

    #[test]
    fn older_page_turns_name_their_page_and_window_turns_do_not() {
        assert_eq!(page_turn("p42t7"), Some((42, 7)));
        assert_eq!(page_turn("p-3t0"), Some((-3, 0)));
        // The loaded window's own turns, and anything malformed, are not pages.
        assert_eq!(page_turn("t7"), None);
        assert_eq!(page_turn("p42"), None);
        assert_eq!(page_turn("pxtn"), None);
    }

    #[test]
    fn messages_need_text_or_files_and_settings_drop_malformed_values() {
        assert!(message_text(&json!({"text": "  "})).is_err());
        assert_eq!(message_text(&json!({"text": " hi "})).unwrap(), "hi");
        assert!(message_text(&json!({"text": "", "attachments": [{}]})).is_ok());
        let settings = model_settings(&json!({"modelSettings": {"effort": "high", "bad": 3}}));
        assert_eq!(settings.len(), 1);
        assert_eq!(settings["effort"], "high");
    }
}
