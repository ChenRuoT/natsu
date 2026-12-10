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
        paths::{checkouts_overlap, path_key, same_checkout, shell_note, shell_path},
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
            // against; taking it again for the same checkout keeps the first.
            Self::checkpoints()?
                .exclusive(|store| store.worker_baseline(&member.session_id, &tree.path))?;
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
        Self::checkpoints()?.exclusive(|store| {
            // The checkout is this member's alone: record all of it,
            // whichever tool or shell command wrote it, and let only its
            // own files through.
            let changed = store.worker_sync(&member.session_id, &workspace.checkout_cwd)?;
            let outside = natsu_core::checkpoint::outside_scopes(&changed, &member.files);
            if !outside.is_empty() {
                return Err(format!(
                    "{} changed files outside its scope: {}",
                    member.name,
                    outside
                        .iter()
                        .take(8)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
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

    #[test]
    fn request_numbers_are_stable_and_json_safe() {
        assert_eq!(request_number("req-1"), request_number("req-1"));
        assert_ne!(request_number("req-1"), request_number("req-2"));
        assert!(request_number("anything") < (1 << 53));
    }
}
