//! The engine side of the native Swarm. `natsu_core::swarm::SwarmEngine` is
//! synchronous and its host may block (a new worktree, a merge), so it runs
//! on its own thread, never on the UI thread. The UI hands it jobs; the host
//! answers from a snapshot of the sessions the UI publishes, and sends the
//! UI what only it can do (start or stop a turn, show a member) as
//! [`UiCommand`]s, in order. Everything the UI reports back (a turn ended, a
//! session changed, a lead's control request) arrives as a later job, so
//! the host never calls back into the engine.
use crate::runtime::{Database, locked};
use natsu_core::{
    agent::Settings,
    control::{ControlHost, ControlRequest, RunKind},
    provider::Kind,
    store::Session,
    swarm::{
        LEAD, LeadControl, MemberState, Prepared, QuestionReply, SessionInfo, SwarmEngine,
        SwarmHost, SwarmMember, SwarmRun, SwarmStatus, Workspace, busy, lead_runtime,
        paths::{
            checkouts_overlap, path_key, paths_outside_scopes, same_checkout, shell_note,
            shell_path,
        },
        read_only, shared_folder,
    },
};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// What the engine thread asks of the UI, delivered in the order sent.
pub(crate) enum UiCommand {
    /// A member's session exists in the store with these settings; show it
    /// before its first turn. `created`: it is new.
    Member {
        id: String,
        summary: Session,
        settings: Box<Settings>,
        created: bool,
    },
    /// Start a turn; report its end with the turn ID.
    Submit {
        id: String,
        turn: String,
        text: String,
    },
    Stop(String),
    Steer {
        id: String,
        text: String,
    },
    Approval {
        id: String,
        request: i64,
        allow: bool,
    },
    Answer {
        id: String,
        request: i64,
        reply: QuestionReply,
    },
    /// A run changed: its card and the lead's sidebar rail follow it.
    /// `handles` are its sessions' handles, by persisted ID.
    Changed {
        run: Box<SwarmRun>,
        handles: Vec<(String, i64)>,
    },
    /// The session's control grant or scratch directory changed.
    Environment(String),
    /// A member's worktree was removed and these sessions detached from it.
    Detached(Vec<(Session, Settings)>),
    /// A card command finished; `Err` is shown on the lead's card.
    Settled {
        lead: i64,
        result: Result<(), String>,
    },
}

/// What both threads see: the sessions the UI publishes and the engine's
/// runs, for the UI's synchronous checks (a lead's prompt, a refused send).
#[derive(Default)]
pub(crate) struct Shared {
    /// By persisted ID.
    pub(crate) sessions: HashMap<String, SessionInfo>,
    /// Persisted IDs of the leads and members the UI knows, by handle.
    pub(crate) ids: HashMap<i64, String>,
    pub(crate) runs: Vec<SwarmRun>,
}

fn lock(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|error| error.into_inner())
}

/// The UI's view of the swarm state, for conversations.
pub(crate) struct SwarmGlobal(pub(crate) Arc<Mutex<Shared>>);
impl gpui::Global for SwarmGlobal {}

type Job = Box<dyn FnOnce(&mut SwarmEngine, &mut NativeHost) + Send>;

/// The engine thread and the control bridge.
pub(crate) struct Runtime {
    jobs: std::sync::mpsc::Sender<Job>,
    pub(crate) shared: Arc<Mutex<Shared>>,
    pub(crate) control: Option<ControlHost>,
}

impl Runtime {
    /// Start the engine thread and the loopback control bridge. A bridge
    /// that cannot start leaves Swarm unable to grant leads control, which
    /// `start` reports; the rest of the app is unaffected.
    pub(crate) fn start(
        store: Database,
        ui: async_channel::Sender<UiCommand>,
    ) -> (Self, Result<(), String>) {
        let (control, requests, bridge) = match ControlHost::start() {
            Ok((control, requests)) => (Some(control), Some(requests), Ok(())),
            Err(error) => (None, None, Err(error)),
        };
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (jobs, queue) = std::sync::mpsc::channel::<Job>();
        let mut host = NativeHost {
            store,
            control: control.clone(),
            shared: shared.clone(),
            ui,
            handles: HashMap::new(),
            harnesses: HashMap::new(),
        };
        let _ = std::thread::Builder::new()
            .name("natsu-swarm".into())
            .spawn(move || {
                let mut engine = SwarmEngine::new();
                while let Ok(job) = queue.recv() {
                    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        job(&mut engine, &mut host)
                    }));
                    if ran.is_err() {
                        eprintln!("A Swarm engine job panicked");
                    }
                    host.mirror(&engine);
                }
            });
        let runtime = Self {
            jobs,
            shared,
            control,
        };
        if let Some(requests) = requests {
            let jobs = runtime.jobs.clone();
            // Lead requests wait on the engine, never on the UI thread.
            let _ = std::thread::Builder::new()
                .name("natsu-swarm-control".into())
                .spawn(move || {
                    while let Ok(request) = requests.recv_blocking() {
                        let job: Job = Box::new(move |engine, host| handle(engine, host, request));
                        if jobs.send(job).is_err() {
                            break;
                        }
                    }
                });
        }
        (runtime, bridge)
    }

    /// Run `job` on the engine thread, after every job queued before it.
    pub(crate) fn run(&self, job: impl FnOnce(&mut SwarmEngine, &mut NativeHost) + Send + 'static) {
        let _ = self.jobs.send(Box::new(job));
    }

    /// What a session's provider process gets from the control bridge.
    pub(crate) fn environment(&self, id: &str) -> HashMap<String, String> {
        self.control
            .as_ref()
            .map(|control| control.environment(id))
            .unwrap_or_default()
    }
}

/// One request from a lead's `natsu swarm` client.
fn handle(engine: &mut SwarmEngine, host: &mut NativeHost, request: ControlRequest) {
    if request.namespace != "swarm" {
        request.respond(Err(
            "The native app only serves Swarm control requests.".into()
        ));
        return;
    }
    if let Err(error) = engine.hydrate(host, &request.session_id) {
        request.respond(Err(error));
        return;
    }
    let result = engine.handle(
        host,
        &request.session_id,
        &request.request_id,
        &request.action,
        &request.input,
    );
    request.respond(result);
}

/// `swarmWorktreeBranchName`: `natsu/swarm-<name>-<token>`.
pub(crate) fn branch_name(name: &str, id: &str) -> String {
    let mut slug = String::new();
    let mut dash = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '-' {
            slug.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash {
            slug.push('-');
            dash = true;
        }
    }
    let slug: String = slug.chars().take(24).collect();
    let token: String = id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(6)
        .collect::<String>()
        .to_lowercase();
    let token = if token.is_empty() {
        format!("{:x}", natsu_core::time::now_ms())
    } else {
        token
    };
    format!(
        "natsu/swarm-{}-{token}",
        if slug.is_empty() { "member" } else { &slug }
    )
}

/// A stable number for a provider's string request ID, as the engine and
/// the lead's client address approvals and questions by number.
pub(crate) fn request_number(id: &str) -> i64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in id.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    // JSON numbers stay exact below 2^53.
    (hash & 0x1f_ffff_ffff_ffff) as i64
}

pub(crate) struct NativeHost {
    store: Database,
    control: Option<ControlHost>,
    shared: Arc<Mutex<Shared>>,
    ui: async_channel::Sender<UiCommand>,
    /// Handles of sessions this host has resolved, by persisted ID.
    handles: HashMap<String, i64>,
    /// Whether each harness's CLI resolved, and when that was checked.
    harnesses: HashMap<String, (bool, Instant)>,
}

impl NativeHost {
    fn send(&self, command: UiCommand) {
        let _ = self.ui.try_send(command);
    }

    /// Tell the lead's card how its command ended.
    pub(crate) fn settle(&self, lead: i64, result: Result<(), String>) {
        self.send(UiCommand::Settled { lead, result });
    }

    /// The store deleted this session: a lead's grant and plan card go with
    /// it, and the engine forgets it as the store did.
    pub(crate) fn forget(&mut self, engine: &mut SwarmEngine, id: &str) {
        let running: Vec<String> = engine
            .runs()
            .iter()
            .filter(|run| run.lead_id == id)
            .flat_map(|run| run.members.iter().filter(|entry| busy(entry)))
            .map(|entry| entry.session_id.clone())
            .collect();
        if engine.runs().iter().any(|run| run.lead_id == id) {
            self.disable_control(id);
        }
        for member in running {
            self.stop(&member);
        }
        engine.forget_session(id);
        if let Ok(store) = locked(&self.store) {
            let _ = store.forget_swarm_card(id);
        }
        self.handles.remove(id);
        lock(&self.shared).sessions.remove(id);
    }

    fn control(&self) -> Result<&ControlHost, String> {
        self.control
            .as_ref()
            .ok_or_else(|| "Natsu could not start its Swarm control service.".to_owned())
    }

    fn handle(&mut self, id: &str) -> Option<i64> {
        if let Some(handle) = self.handles.get(id) {
            return Some(*handle);
        }
        let handle = locked(&self.store).ok()?.team_session(id)?;
        self.handles.insert(id.to_owned(), handle);
        Some(handle)
    }

    /// Keep the UI's copy of the runs in step after a job, including runs
    /// the engine dropped without a change (a deleted lead).
    fn mirror(&self, engine: &SwarmEngine) {
        let mut shared = lock(&self.shared);
        if shared.runs.len() != engine.runs().len()
            || shared.runs.iter().any(|run| engine.run(&run.id).is_none())
        {
            shared.runs = engine.runs().to_vec();
        }
    }

    fn set_busy(&self, id: &str, busy: bool) {
        if let Some(session) = lock(&self.shared).sessions.get_mut(id) {
            session.busy = busy;
        }
    }

    fn checkpoints() -> Result<&'static natsu_core::checkpoint::Store, String> {
        natsu_core::checkpoint::store().ok_or_else(|| "Checkpoints are unavailable.".to_owned())
    }

    /// The member's session in the store, created on its first turn, with
    /// the lead's access mode and its own model and checkout.
    fn member_session(
        &mut self,
        run: &SwarmRun,
        member: &SwarmMember,
        project: &str,
        workspace: &Workspace,
    ) -> Result<(), String> {
        let lead = self.handle(&run.lead_id);
        let store = locked(&self.store)?;
        let (mut summary, created) =
            store.create_team_session(&member.session_id, &member.harness, project)?;
        if summary.provider != member.harness {
            return Err("This member's conversation now uses a different agent.".into());
        }
        let mut settings = store.agent_settings(summary.id)?.unwrap_or_default();
        if let Some(lead) = lead.and_then(|lead| store.agent_settings(lead).ok().flatten()) {
            // The lead's access mode governs its members.
            settings.access = lead.access;
        }
        let checkout = (!same_checkout(project, &workspace.checkout_cwd))
            .then(|| workspace.checkout_cwd.clone());
        if settings.worktree_cwd != checkout {
            // A new checkout starts a new provider conversation.
            settings.worktree_cwd = checkout;
            if !created {
                store.reset_provider_id(summary.id)?;
            }
        }
        settings.worktree_removed = false;
        settings.new_worktree = false;
        settings.plan = false;
        settings.operator = false;
        settings.orchestrator = false;
        if created {
            settings.model = super::catalog::native_model(&member.harness, &member.model);
            if let Some(model_settings) = &member.model_settings {
                settings.model_settings = model_settings
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();
            }
            store.title(summary.id, &member.name)?;
            summary.title = member.name.clone();
        }
        store.save_agent_settings(summary.id, &settings)?;
        drop(store);
        self.handles.insert(member.session_id.clone(), summary.id);
        lock(&self.shared)
            .sessions
            .entry(member.session_id.clone())
            .or_insert_with(|| SessionInfo {
                id: member.session_id.clone(),
                cwd: project.to_owned(),
                worktree_cwd: settings.worktree_cwd.clone(),
                branch: workspace.branch.clone(),
                title: summary.title.clone(),
                harness: member.harness.clone(),
                ..Default::default()
            });
        self.send(UiCommand::Member {
            id: member.session_id.clone(),
            summary,
            settings: Box::new(settings),
            created,
        });
        Ok(())
    }

    /// Remove a member's registered worktree behind the removal journal.
    fn remove_worktree(&mut self, lead_checkout: &str, path: &str) -> Result<(), String> {
        let _reservation = natsu_core::worktree_management::reserve_removal(Path::new(path))?;
        let snapshot = natsu_core::git::snapshot(Path::new(lead_checkout))?;
        let main = snapshot
            .worktrees
            .first()
            .map(|tree| tree.path.clone())
            .ok_or("No main working copy found")?;
        let detached = locked(&self.store)?.begin_worktree_removal(path, &main)?;
        if let Err(error) =
            natsu_core::worktree_management::remove(Path::new(&main), Path::new(path))
        {
            return Err(
                match locked(&self.store)?.finish_worktree_removal(path, true) {
                    Ok(()) => error,
                    Err(restore) => format!(
                        "{error}. Sessions remain detached until recovery on restart: {restore}"
                    ),
                },
            );
        }
        if let Err(error) = locked(&self.store)?.finish_worktree_removal(path, false) {
            eprintln!(
                "Worktree removed; its recovery journal is cleared on the next launch: {error}"
            );
        }
        self.send(UiCommand::Detached(detached));
        Ok(())
    }
}

/// Refuse a merge of changes outside the member's files. `changed` is
/// relative to its checkout; it is checked against both the files the lead
/// gave it (relative) and the scopes they resolved to in its checkout, so a
/// path either reading lets through is still refused.
pub(crate) fn refuse_outside(
    member: &SwarmMember,
    checkout: &str,
    changed: &[String],
    write_scopes: &[String],
) -> Result<(), String> {
    let mut outside = natsu_core::checkpoint::outside_scopes(changed, &member.files);
    let root = checkout.trim_end_matches(['/', '\\']);
    let absolute: Vec<String> = changed
        .iter()
        .map(|path| format!("{root}/{path}"))
        .collect();
    for path in paths_outside_scopes(
        &absolute,
        write_scopes,
        natsu_core::swarm::resolve_write_path,
    ) {
        let relative = path[root.len() + 1..].to_owned();
        if !outside.contains(&relative) {
            outside.push(relative);
        }
    }
    if outside.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} changed files outside its scope: {}",
        member.name,
        outside
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// The files a tool row writes, as the desktop's `write` previews report
/// them (`previewKind` and `extractPath` in
/// `src/integrations/harness/core/preview.ts`): an edit, write, delete or
/// move that is running or finished, not one that failed or was cancelled.
/// Every path it names counts, not only the first. Paths may be relative to
/// the session's checkout; `file://` URIs and Antigravity's `/E:/...` come
/// back as plain paths (`E:/...`).
pub(crate) fn tool_write_paths(row: &str) -> Vec<String> {
    use natsu_core::tool::{ToolCall, ToolState};
    use serde_json::Value;
    let Ok(tool) = serde_json::from_str::<ToolCall>(row) else {
        return Vec::new();
    };
    if matches!(tool.state, ToolState::Failed | ToolState::Cancelled) {
        return Vec::new();
    }
    let input = parse_record(&Value::String(tool.input.clone()));
    let desktop = tool
        .display
        .clone()
        .unwrap_or_else(|| input["__desktop"].clone());
    let title = desktop["title"].as_str().unwrap_or(&tool.name).trim();
    let kind = desktop["kind"]
        .as_str()
        .map(|kind| kind.trim().to_ascii_lowercase())
        .filter(|kind| !kind.is_empty() && kind != "other");
    // A provider's own kind decides; without one, the tool's name, a
    // diff preview or a title such as "Edit file a.rs" does.
    let writes = match kind.as_deref() {
        Some(kind) => matches!(kind, "edit" | "write" | "delete" | "move"),
        None => {
            matches!(
                tool.name.to_ascii_lowercase().as_str(),
                "edit" | "write" | "multiedit" | "notebookedit" | "filechange"
            ) || desktop["preview"]["kind"] == "write"
                || title_verb(title).is_some()
        }
    };
    if !writes {
        return Vec::new();
    }
    let moving = kind.as_deref() == Some("move")
        || ["move", "rename"]
            .iter()
            .any(|verb| starts_with_word(title, verb));
    let mut records = Vec::new();
    input_records(&input, 0, &mut records);
    let mut paths: Vec<String> = Vec::new();
    let add = |paths: &mut Vec<String>, raw: &str| {
        let raw = raw.trim();
        if raw.is_empty()
            || raw.len() > 400
            || raw.contains(['\n', '\r'])
            || raw.starts_with("http://")
            || raw.starts_with("https://")
        {
            return;
        }
        let path = normalize_tool_path(raw);
        if !path.is_empty() && !paths.contains(&path) {
            paths.push(path);
        }
    };
    for field in ["locations", "location"] {
        let items = match &desktop[field] {
            Value::Array(items) => items.iter().collect(),
            Value::Null => Vec::new(),
            item => vec![item],
        };
        for item in items {
            match item {
                Value::String(path) => add(&mut paths, path),
                item => {
                    if let Some(path) = ["path", "filePath", "uri", "file"]
                        .iter()
                        .find_map(|key| item[*key].as_str())
                    {
                        add(&mut paths, path)
                    }
                }
            }
        }
    }
    const PATH_KEYS: &[&str] = &[
        "path",
        "Path",
        "filePath",
        "file_path",
        "notebook_path",
        "notebookPath",
        "targetFile",
        "TargetFile",
        "target_file",
        "relative_workspace_path",
        "relativeWorkspacePath",
        "uri",
        "file",
        "absolutePath",
    ];
    const MOVE_KEYS: &[&str] = &[
        "source",
        "sourcePath",
        "source_path",
        "from",
        "oldPath",
        "old_path",
        "destination",
        "destinationPath",
        "destination_path",
        "to",
        "newPath",
        "new_path",
    ];
    for record in &records {
        let keys = PATH_KEYS.iter().chain(MOVE_KEYS.iter().filter(|_| moving));
        for key in keys {
            if let Some(path) = record[*key].as_str() {
                add(&mut paths, path);
            }
        }
        for path in record["paths"].as_array().into_iter().flatten() {
            if let Some(path) = path.as_str() {
                add(&mut paths, path);
            }
        }
    }
    for value in [&desktop["preview"]["path"], &desktop["paths"]] {
        match value {
            Value::String(path) => add(&mut paths, path),
            Value::Array(items) => items
                .iter()
                .filter_map(Value::as_str)
                .for_each(|path| add(&mut paths, path)),
            _ => {}
        }
    }
    if paths.is_empty()
        && let Some(rest) = title_verb(title)
    {
        let rest = rest.strip_prefix("file ").unwrap_or(rest).trim();
        if rest.contains(['/', '\\', '.']) && !rest.contains(char::is_whitespace) {
            add(&mut paths, rest);
        }
    }
    paths
}

/// What follows an "Edit", "Write", "Delete" or "Update" title, matched as
/// the desktop's `/^(edit|write|delete|update)\b/i`.
fn title_verb(title: &str) -> Option<&str> {
    ["edit", "write", "delete", "update"]
        .iter()
        .find(|verb| starts_with_word(title, verb))
        .map(|verb| title[verb.len()..].trim())
}

fn starts_with_word(text: &str, word: &str) -> bool {
    text.get(..word.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(word))
        && !text[word.len()..]
            .chars()
            .next()
            .is_some_and(|next| next.is_alphanumeric() || next == '_')
}

/// A tool input as a JSON record: parsed when it is JSON text.
fn parse_record(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::String(text) => {
            let text = text.trim();
            if !text.starts_with(['{', '[']) {
                return serde_json::Value::Null;
            }
            serde_json::from_str(text).unwrap_or_default()
        }
        value => value.clone(),
    }
}

/// Every argument record of a tool input, flattening the nested bags ACP
/// agents put under args/input/rawInput (the desktop's `inputRecords`).
fn input_records(value: &serde_json::Value, depth: usize, out: &mut Vec<serde_json::Value>) {
    if depth > 5 {
        return;
    }
    let value = parse_record(value);
    if let Some(items) = value.as_array() {
        for item in items {
            input_records(item, depth + 1, out);
        }
        return;
    }
    if !value.is_object() {
        return;
    }
    for key in [
        "arguments",
        "args",
        "params",
        "input",
        "rawInput",
        "raw_input",
    ] {
        input_records(&value[key], depth + 1, out);
    }
    out.push(value);
}

/// A tool's path as a plain one: `file://` URIs decoded, and `/E:/a`
/// (`file:///E:/a`, Antigravity's paths) as `E:/a` (the desktop's
/// `normalizePath`).
fn normalize_tool_path(path: &str) -> String {
    let plain = match path
        .strip_prefix("file://localhost")
        .or_else(|| path.strip_prefix("file://"))
    {
        Some(rest) => percent_decode(rest),
        None => path.to_owned(),
    };
    let bytes = plain.as_bytes();
    if bytes.len() > 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && matches!(bytes[3], b'/' | b'\\')
    {
        plain[1..].to_owned()
    } else {
        plain
    }
}

/// `%XX` escapes decoded; text that is not valid UTF-8 afterwards stays as
/// it was, as the desktop's `decodeURIComponent` fallback.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let hex = |at: usize| bytes.get(at).and_then(|b| (*b as char).to_digit(16));
        if bytes[index] == b'%'
            && let (Some(high), Some(low)) = (hex(index + 1), hex(index + 2))
        {
            out.push((high * 16 + low) as u8);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

fn registered(
    lead_checkout: &str,
    path: &str,
) -> Result<Option<natsu_core::git::Worktree>, String> {
    Ok(natsu_core::git::worktrees(Path::new(lead_checkout))?
        .into_iter()
        .find(|tree| path_key(&tree.path) == path_key(path)))
}

fn delete_branch(cwd: &str, branch: &str) {
    let mut command = std::process::Command::new("git");
    command
        .args(["branch", "-D", "--", branch])
        .current_dir(cwd);
    natsu_core::process::configure_child(&mut command);
    let _ = command.output();
}

impl SwarmHost for NativeHost {
    fn session(&self, id: &str) -> Option<SessionInfo> {
        lock(&self.shared).sessions.get(id).cloned()
    }

    fn sessions(&self) -> Vec<SessionInfo> {
        lock(&self.shared).sessions.values().cloned().collect()
    }

    fn available(&self, harness: &str, _model: &str) -> bool {
        // `&self`: a fresh answer each call, cached across calls by `prepare`.
        if let Some((found, at)) = self.harnesses.get(harness)
            && at.elapsed() < Duration::from_secs(60)
        {
            return *found;
        }
        Kind::parse(harness).is_some_and(|kind| natsu_core::provider::resolve(kind).is_some())
    }

    fn prepare(&mut self, run: &SwarmRun, member: &SwarmMember) -> Result<Prepared, String> {
        let found = self.available(&member.harness, &member.model);
        self.harnesses
            .insert(member.harness.clone(), (found, Instant::now()));
        let control = self.control()?.clone();
        let project = if run.workspace.project_cwd.is_empty() {
            run.workspace.checkout_cwd.clone()
        } else {
            run.workspace.project_cwd.clone()
        };
        let lead_checkout = run.workspace.checkout_cwd.clone();
        // Read-only members, and every member outside Git, use the lead's folder.
        let shared = read_only(member) || shared_folder(run);
        let workspace = if shared {
            Workspace::identity(&project, &lead_checkout, None)
        } else if let Some(existing) = &member.workspace {
            let tree = registered(&lead_checkout, &existing.checkout_cwd)?
                .ok_or("This member's worktree is missing. Retire it and add a new member.")?;
            Workspace::identity(
                &project,
                &tree.path,
                tree.branch.as_deref().or(existing.branch.as_deref()),
            )
        } else {
            let branch = branch_name(&member.name, &member.session_id);
            let tree = natsu_core::git::create_seeded_worktree(Path::new(&lead_checkout), &branch)?;
            // The baseline every later change in this checkout is measured
            // against. The checkout was just seeded from the lead's (a
            // recovered one only when it still matches it), so a baseline
            // left from an earlier checkout at the same path is stale: a
            // recycled member's branch name, and so its path, repeat.
            Self::checkpoints()?.exclusive(|store| {
                store.worker_forget(&member.session_id)?;
                store.worker_baseline(&member.session_id, &tree.path)
            })?;
            Workspace::identity(&project, &tree.path, tree.branch.as_deref())
        };
        let scratch_dir = control.attach_worker(
            &run.lead_id,
            &member.session_id,
            (!shared).then_some(workspace.checkout_cwd.as_str()),
        )?;
        self.member_session(run, member, &project, &workspace)?;
        self.send(UiCommand::Environment(member.session_id.clone()));
        Ok(Prepared {
            workspace,
            scratch_dir: Some(scratch_dir),
        })
    }

    fn merge(&mut self, run: &SwarmRun, member: &SwarmMember) -> Result<Vec<String>, String> {
        let workspace = member
            .workspace
            .as_ref()
            .filter(|workspace| workspace.kind == "worktree")
            .ok_or("This member has no worktree to merge.")?;
        let lead_checkout = run.workspace.checkout_cwd.as_str();
        if registered(lead_checkout, &workspace.checkout_cwd)?.is_none() {
            return Err("The member's worktree is no longer registered with Git.".into());
        }
        let control = self.control()?;
        control.turn_finished(&member.session_id);
        let _merging = control.acquire_merge_lock(lead_checkout)?;
        let write_scopes = match &member.write_scopes {
            Some(scopes) => scopes.clone(),
            None => self.scopes(&workspace.checkout_cwd, &member.files)?,
        };
        Self::checkpoints()?.exclusive(|store| {
            // The checkout is this member's alone: record all of it,
            // whichever tool or shell command wrote it, and let only its
            // own files through.
            let changed = store.worker_sync(&member.session_id, &workspace.checkout_cwd)?;
            refuse_outside(member, &workspace.checkout_cwd, &changed, &write_scopes)?;
            store
                .worker_apply(&member.session_id, &workspace.checkout_cwd, lead_checkout)
                .map(|applied| applied.files)
        })
    }

    fn discard(
        &mut self,
        run: &SwarmRun,
        member: &SwarmMember,
        only_if_unchanged: bool,
    ) -> Result<bool, String> {
        let Some(workspace) = member
            .workspace
            .as_ref()
            .filter(|workspace| workspace.kind == "worktree")
        else {
            return Ok(true);
        };
        let path = workspace.checkout_cwd.as_str();
        let lead_checkout = run.workspace.checkout_cwd.as_str();
        let exists = match registered(lead_checkout, path) {
            Ok(tree) => tree.is_some(),
            Err(_) if only_if_unchanged => return Ok(false),
            Err(error) => return Err(error),
        };
        if !exists && only_if_unchanged {
            return Ok(false);
        }
        let checkpoints = Self::checkpoints()?;
        if only_if_unchanged {
            // A failed sync leaves the checkout unverifiable, which keeps it.
            let _ = checkpoints.exclusive(|store| store.worker_sync(&member.session_id, path));
            if !checkpoints
                .exclusive(|store| store.worker_cleanup_safe(&member.session_id, path))?
            {
                return Ok(false);
            }
        } else if exists {
            // Re-verify right before removing it; repeating an applied merge
            // is a no-op, so this also finishes a partial one.
            checkpoints
                .exclusive(|store| store.worker_apply(&member.session_id, path, lead_checkout))?;
        }
        if exists {
            self.send(UiCommand::Stop(member.session_id.clone()));
            if let Some(control) = &self.control {
                control.turn_finished(&member.session_id);
            }
            self.remove_worktree(lead_checkout, path)?;
        }
        if let Some(control) = &self.control {
            control.release_worker_checkout(&run.lead_id, &member.session_id);
        }
        if let Some(branch) = &workspace.branch {
            delete_branch(lead_checkout, branch);
        }
        let _ = checkpoints.exclusive(|store| store.worker_forget(&member.session_id));
        Ok(true)
    }

    fn changes(&mut self, _run: &SwarmRun, member: &SwarmMember) -> Result<Vec<String>, String> {
        let workspace = member
            .workspace
            .as_ref()
            .ok_or("This member has no checkout.")?;
        let root = workspace.checkout_cwd.trim_end_matches(['/', '\\']);
        Ok(Self::checkpoints()?
            .exclusive(|store| store.worker_sync(&member.session_id, &workspace.checkout_cwd))?
            .into_iter()
            .map(|path| format!("{root}/{path}"))
            .collect())
    }

    fn submit(&mut self, session_id: &str, turn_id: &str, text: &str) -> Result<(), String> {
        if self.ui.is_closed() {
            return Err("Natsu is closing.".into());
        }
        // Seen as busy at once, so this job cannot start it twice.
        self.set_busy(session_id, true);
        self.send(UiCommand::Submit {
            id: session_id.to_owned(),
            turn: turn_id.to_owned(),
            text: text.to_owned(),
        });
        Ok(())
    }

    fn stop(&mut self, session_id: &str) {
        self.set_busy(session_id, false);
        if let Some(control) = &self.control {
            control.turn_finished(session_id);
        }
        self.send(UiCommand::Stop(session_id.to_owned()));
    }

    fn steer(&mut self, session_id: &str, text: &str) -> Result<(), String> {
        let session = self
            .session(session_id)
            .ok_or("This agent is no longer available")?;
        if !session.busy {
            return Err(
                "This agent is not running a turn; send it a fresh one with message.".into(),
            );
        }
        if !Kind::parse(&session.harness).is_some_and(Kind::can_steer) {
            return Err(format!(
                "{} cannot take guidance mid-turn. Wait for the turn to finish, then use message.",
                session.harness
            ));
        }
        self.send(UiCommand::Steer {
            id: session_id.to_owned(),
            text: text.to_owned(),
        });
        Ok(())
    }

    fn respond_approval(&mut self, session_id: &str, request_id: i64, allow: bool) {
        self.send(UiCommand::Approval {
            id: session_id.to_owned(),
            request: request_id,
            allow,
        });
    }

    fn answer_question(&mut self, session_id: &str, request_id: i64, reply: QuestionReply) {
        self.send(UiCommand::Answer {
            id: session_id.to_owned(),
            request: request_id,
            reply,
        });
    }

    fn save(&mut self, run: &SwarmRun) -> Result<(), String> {
        locked(&self.store)?.save_swarm(&run.id, &run.lead_id, &run.to_json())
    }

    fn list(&mut self, lead_id: &str) -> Result<Vec<SwarmRun>, String> {
        natsu_core::swarm::list_runs(&*locked(&self.store)?, lead_id)
    }

    fn changed(&mut self, run: &SwarmRun) {
        {
            let mut shared = lock(&self.shared);
            match shared.runs.iter_mut().find(|entry| entry.id == run.id) {
                Some(entry) => *entry = run.clone(),
                None => shared.runs.push(run.clone()),
            }
        }
        let handles = std::iter::once(run.lead_id.as_str())
            .chain(run.members.iter().map(|entry| entry.session_id.as_str()))
            .filter_map(|id| Some((id.to_owned(), self.handle(id)?)))
            .collect();
        self.send(UiCommand::Changed {
            run: Box::new(run.clone()),
            handles,
        });
    }

    fn enable_control(
        &mut self,
        lead_id: &str,
        cwd: &str,
        exclusive_lead: bool,
    ) -> Result<String, String> {
        let cli = self
            .control()?
            .enable(lead_id, cwd, RunKind::Swarm, exclusive_lead)?;
        self.send(UiCommand::Environment(lead_id.to_owned()));
        Ok(cli)
    }

    fn disable_control(&mut self, lead_id: &str) {
        if let Some(control) = &self.control {
            control.disable(lead_id);
        }
        self.send(UiCommand::Environment(lead_id.to_owned()));
    }
}

/// The lead's turn text with the swarm's runtime description while it leads
/// an active swarm (the engine's `prompt`, from the UI's copy of the runs).
pub(crate) fn lead_prompt(
    cx: &gpui::App,
    handle: i64,
    harness: &str,
    text: &str,
) -> Option<String> {
    let shared = lock(&cx.try_global::<SwarmGlobal>()?.0);
    let id = shared.ids.get(&handle)?;
    let run = shared
        .runs
        .iter()
        .find(|run| &run.lead_id == id && run.status == SwarmStatus::Active)?;
    let command = format!("{} swarm", shell_path(&run.cli));
    let note = shell_note(&command);
    Some(format!(
        "{text}\n\n{}",
        lead_runtime(
            run,
            &LeadControl {
                command: &command,
                mcp: harness == "codex",
                note: Some(&note),
            }
        )
    ))
}

/// Why the user may not send this session a turn now (the engine's
/// `submission_error` for a user's own turn).
pub(crate) fn submission_error(
    cx: &gpui::App,
    handle: i64,
    checkout: &str,
    read_only: bool,
) -> Option<&'static str> {
    let shared = lock(&cx.try_global::<SwarmGlobal>()?.0);
    let id = shared.ids.get(&handle).map(String::as_str);
    let live_run = |run: &SwarmRun| {
        matches!(run.status, SwarmStatus::Active | SwarmStatus::Paused)
            || run.members.iter().any(busy)
    };
    let runs = || shared.runs.iter().filter(|run| live_run(run));
    if let Some(id) = id
        && runs().any(|run| {
            run.members
                .iter()
                .any(|entry| entry.session_id == id && entry.state != MemberState::Retired)
        })
    {
        return Some(
            "This agent is a Swarm member. Post to it on the Swarm board, or stop the swarm first.",
        );
    }
    if runs().any(|run| {
        run.members.iter().any(|entry| {
            entry.state != MemberState::Retired
                && Some(entry.session_id.as_str()) != id
                && entry.workspace.as_ref().is_some_and(|workspace| {
                    workspace.kind == "worktree"
                        && checkouts_overlap(&workspace.checkout_cwd, checkout)
                })
        })
    }) {
        return Some(
            "This worktree belongs to an active swarm member. Stop or finish the swarm before starting independent work here.",
        );
    }
    if let Some(own) = id.and_then(|id| {
        shared.runs.iter().find(|run| {
            run.lead_id == id && matches!(run.status, SwarmStatus::Active | SwarmStatus::Paused)
        })
    }) {
        if own.status == SwarmStatus::Paused {
            return Some("Resume or stop the swarm before sending the lead another turn.");
        }
        if !same_checkout(&own.workspace.checkout_cwd, checkout) {
            return Some("Return the lead to its checkout or stop the swarm first.");
        }
    }
    if !read_only
        && runs().any(|run| {
            shared_folder(run)
                && Some(run.lead_id.as_str()) != id
                && checkouts_overlap(&run.workspace.checkout_cwd, checkout)
        })
    {
        return Some(
            "This checkout has an active swarm in shared-folder mode. Stop it or switch to Plan mode before starting independent work.",
        );
    }
    None
}

/// What `submission_error` reads of a run: when this changes, other tabs'
/// pre-send notices may have to change with it.
pub(crate) fn notice_key(run: &SwarmRun) -> String {
    serde_json::json!({
        "status": run.status,
        "isolation": run.isolation,
        "lead": run.lead_id,
        "checkout": run.workspace.checkout_cwd,
        "members": run.members.iter().map(|entry| serde_json::json!([
            entry.session_id,
            entry.state,
            entry.workspace.as_ref().map(|workspace| (&workspace.kind, &workspace.checkout_cwd)),
        ])).collect::<Vec<_>>(),
    })
    .to_string()
}

/// Whether a conversation on `checkout` may show a notice about `run`: it
/// works in the lead's checkout or a member's worktree, inside or around it.
pub(crate) fn run_holds_checkout(run: &SwarmRun, checkout: &str) -> bool {
    std::iter::once(run.workspace.checkout_cwd.as_str())
        .chain(
            run.members
                .iter()
                .filter_map(|entry| entry.workspace.as_ref())
                .map(|workspace| workspace.checkout_cwd.as_str()),
        )
        .any(|held| !held.is_empty() && checkouts_overlap(held, checkout))
}

/// The sidebar's view of a run: its members under the lead, as the desktop
/// indexes them (`member_status`).
pub(crate) fn summary(
    run: &SwarmRun,
    handles: &HashMap<String, i64>,
) -> natsu_core::orchestration::Summary {
    natsu_core::orchestration::Summary {
        live: matches!(run.status, SwarmStatus::Active | SwarmStatus::Paused)
            || run.members.iter().any(busy),
        tasks: run
            .members
            .iter()
            .filter(|entry| entry.session_id != run.lead_id && entry.name != LEAD)
            .map(|entry| natsu_core::orchestration::SummaryTask {
                session: handles.get(&entry.session_id).copied(),
                title: entry.name.clone(),
                provider: entry.harness.clone(),
                model: (!entry.model.is_empty()).then(|| entry.model.clone()),
                status: match entry.state {
                    MemberState::Running | MemberState::Merging => "running",
                    MemberState::Stopping => "cancelling",
                    MemberState::Retired => "cancelled",
                    MemberState::Stopped => match entry.stopped_by {
                        Some(natsu_core::swarm::StopKind::Boundary) => "blocked",
                        Some(natsu_core::swarm::StopKind::Failure) => "failed",
                        _ => "interrupted",
                    },
                    MemberState::Idle => "completed",
                }
                .into(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_names_match_the_desktop() {
        assert_eq!(
            branch_name("Front end/UI", "a1-B2c3d4e5"),
            "natsu/swarm-front-end-ui-a1b2c3"
        );
        assert_eq!(branch_name("", "zz"), "natsu/swarm-member-zz");
        assert!(branch_name("x", "").starts_with("natsu/swarm-x-"));
    }

    /// The owner's M4 manual check, at the merge: a writer of `src` whose
    /// checkout changed README.md is refused, whichever way the scope reads.
    #[test]
    fn a_merge_of_an_out_of_scope_readme_edit_is_refused() {
        let root = std::env::temp_dir().join(format!(
            "natsu-swarm-merge-test-{}-{}",
            std::process::id(),
            natsu_core::time::now_ms()
        ));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("README.md"),
            "edited
",
        )
        .unwrap();
        let checkout = root.to_string_lossy().into_owned();
        let member = SwarmMember {
            name: "coder".into(),
            files: vec!["src".into()],
            ..Default::default()
        };
        let scopes = natsu_core::swarm::resolve_scopes(&checkout, &member.files).unwrap();
        let refused = refuse_outside(
            &member,
            &checkout,
            &["src/lib.rs".into(), "README.md".into()],
            &scopes,
        )
        .unwrap_err();
        assert_eq!(refused, "coder changed files outside its scope: README.md");
        assert!(refuse_outside(&member, &checkout, &["src/lib.rs".into()], &scopes).is_ok());
        // Scopes resolved elsewhere (a link, a stale checkout) refuse too.
        let elsewhere = vec![format!("{checkout}/docs")];
        assert!(refuse_outside(&member, &checkout, &["src/lib.rs".into()], &elsewhere).is_err());
        // So do files that name another folder than the scopes.
        let wide = SwarmMember {
            files: vec![".".into()],
            ..member.clone()
        };
        assert!(refuse_outside(&wide, &checkout, &["README.md".into()], &scopes).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn write_tools_name_their_files_unless_they_failed() {
        use natsu_core::tool::{ToolCall, ToolState};
        let row = |name: &str, state: ToolState, input: serde_json::Value| {
            let mut tool = ToolCall::new("t", name);
            tool.state = state;
            tool.input = input.to_string();
            serde_json::to_string(&tool).unwrap()
        };
        let edit =
            serde_json::json!({"file_path": "README.md", "old_string": "a", "new_string": "b"});
        assert_eq!(
            tool_write_paths(&row("Edit", ToolState::Running, edit.clone())),
            ["README.md"]
        );
        assert_eq!(
            tool_write_paths(&row(
                "Write",
                ToolState::Completed,
                serde_json::json!({"file_path": "/repo/src/a.rs", "content": "x"})
            )),
            ["/repo/src/a.rs"]
        );
        assert!(tool_write_paths(&row("Edit", ToolState::Failed, edit.clone())).is_empty());
        assert!(tool_write_paths(&row("Edit", ToolState::Cancelled, edit)).is_empty());
        assert!(
            tool_write_paths(&row(
                "Read",
                ToolState::Completed,
                serde_json::json!({"file_path": "README.md"})
            ))
            .is_empty()
        );
        assert!(tool_write_paths("not json").is_empty());
        // Claude's NotebookEdit names its notebook, not a file_path.
        assert_eq!(
            tool_write_paths(&row(
                "NotebookEdit",
                ToolState::Running,
                serde_json::json!({"notebook_path": "notes/a.ipynb", "new_source": "x"})
            )),
            ["notes/a.ipynb"]
        );
        // Codex's file changes list every file.
        assert_eq!(
            tool_write_paths(&row(
                "fileChange",
                ToolState::Completed,
                serde_json::json!({"paths": ["/repo/a.rs", "/repo/b.rs"]})
            )),
            ["/repo/a.rs", "/repo/b.rs"]
        );
    }

    #[test]
    fn acp_deletes_moves_and_every_location_count_as_writes() {
        use natsu_core::tool::{ToolCall, ToolState};
        let acp = |kind: &str, display: serde_json::Value, input: serde_json::Value| {
            let mut tool = ToolCall::new("t", "Tool");
            tool.state = ToolState::Completed;
            tool.input = input.to_string();
            let mut display = display;
            display["kind"] = kind.into();
            tool.display = Some(display);
            serde_json::to_string(&tool).unwrap()
        };
        let none = serde_json::json!({});
        assert_eq!(
            tool_write_paths(&acp(
                "delete",
                serde_json::json!({"title": "Remove old file", "locations": [{"path": "src/old.rs"}]}),
                none.clone(),
            )),
            ["src/old.rs"]
        );
        assert_eq!(
            tool_write_paths(&acp(
                "move",
                serde_json::json!({"locations": [{"path": "src/a.rs"}, {"path": "docs/a.rs"}]}),
                none.clone(),
            )),
            ["src/a.rs", "docs/a.rs"]
        );
        // A move's input names both ends.
        assert_eq!(
            tool_write_paths(&acp(
                "move",
                serde_json::json!({}),
                serde_json::json!({"source": "src/a.rs", "destination": "README.md"}),
            )),
            ["src/a.rs", "README.md"]
        );
        assert_eq!(
            tool_write_paths(&acp(
                "edit",
                serde_json::json!({"locations": [{"path": "src/a.rs"}, "src/b.rs"]}),
                serde_json::json!({"path": "src/a.rs"}),
            )),
            ["src/a.rs", "src/b.rs"]
        );
        // A provider's read kind is not a write, whatever the title says.
        assert!(
            tool_write_paths(&acp(
                "read",
                serde_json::json!({"title": "Edit a.rs", "locations": [{"path": "a.rs"}]}),
                none.clone(),
            ))
            .is_empty()
        );
        // Desktop history keeps the kind beside the provider's raw input.
        let mut imported = ToolCall::new("t", "Delete");
        imported.state = ToolState::Completed;
        imported.input = serde_json::json!({
            "__desktop": {"kind": "delete", "title": "Delete"},
            "rawInput": {"path": "src/gone.rs"},
        })
        .to_string();
        assert_eq!(
            tool_write_paths(&serde_json::to_string(&imported).unwrap()),
            ["src/gone.rs"]
        );
    }

    #[test]
    fn antigravity_paths_and_file_uris_read_as_plain_windows_paths() {
        use natsu_core::tool::{ToolCall, ToolState};
        let antigravity = |input: serde_json::Value| {
            let mut tool = ToolCall::new("t", "Edit file");
            tool.state = ToolState::Running;
            tool.input = input.to_string();
            tool.display = Some(serde_json::json!({"title": "Edit file", "kind": "edit"}));
            serde_json::to_string(&tool).unwrap()
        };
        assert_eq!(
            tool_write_paths(&antigravity(
                serde_json::json!({"TargetFile": "/E:/repo/src/a.rs", "CodeEdit": "x"})
            )),
            ["E:/repo/src/a.rs"]
        );
        assert_eq!(
            tool_write_paths(&antigravity(
                serde_json::json!({"Path": "file:///E:/repo/My%20Notes/b.md"})
            )),
            ["E:/repo/My Notes/b.md"]
        );
        assert_eq!(normalize_tool_path("file://localhost/E:/a.rs"), "E:/a.rs");
        assert_eq!(normalize_tool_path("file:///home/me/a.rs"), "/home/me/a.rs");
        assert_eq!(normalize_tool_path("/E:\\repo\\a.rs"), "E:\\repo\\a.rs");
        assert_eq!(normalize_tool_path("/repo/a.rs"), "/repo/a.rs");
        assert_eq!(percent_decode("bad%zz%E4%B8%AD"), "bad%zz中");
        // An untitled edit with no arguments still names its file.
        let mut titled = ToolCall::new("t", "Write file src/new.rs");
        titled.input = String::new();
        assert_eq!(
            tool_write_paths(&serde_json::to_string(&titled).unwrap()),
            ["src/new.rs"]
        );
    }

    #[test]
    fn notices_follow_status_and_member_changes_on_the_checkouts_a_run_holds() {
        use natsu_core::swarm::{SwarmRun, SwarmStatus, Workspace};
        let mut run = SwarmRun {
            id: "run".into(),
            lead_id: "lead".into(),
            status: SwarmStatus::Active,
            workspace: Workspace {
                checkout_cwd: "E:/repo".into(),
                kind: "main".into(),
                ..Default::default()
            },
            members: vec![SwarmMember {
                name: "coder".into(),
                session_id: "coder".into(),
                state: MemberState::Running,
                workspace: Some(Workspace {
                    checkout_cwd: "E:/repo-worktrees/coder".into(),
                    kind: "worktree".into(),
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        };
        let started = notice_key(&run);
        assert_eq!(notice_key(&run.clone()), started);
        run.status = SwarmStatus::Paused;
        let paused = notice_key(&run);
        assert_ne!(paused, started);
        run.members[0].state = MemberState::Retired;
        assert_ne!(notice_key(&run), paused);
        assert!(run_holds_checkout(&run, "E:/repo"));
        assert!(run_holds_checkout(&run, "E:\\repo\\src"));
        assert!(run_holds_checkout(&run, "E:/repo-worktrees/coder"));
        assert!(!run_holds_checkout(&run, "E:/elsewhere"));
    }

    #[test]
    fn request_numbers_are_stable_and_json_safe() {
        assert_eq!(request_number("req-1"), request_number("req-1"));
        assert_ne!(request_number("req-1"), request_number("req-2"));
        assert!(request_number("anything") < (1 << 53));
    }
}
