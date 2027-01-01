use natsu_core::agent::{Approval, Control, Settings};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::{
    provider::{self, Event, Kind, Request},
    store::{Session, Store},
    transcript::{Row, Transcript},
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
pub(crate) mod contributions;
#[cfg(all(test, unix))]
mod follow_up_tests;
mod handoff;
#[cfg(all(test, unix))]
mod handoff_tests;
mod persistence;
pub(crate) mod remote;
mod visual_discovery;
#[cfg(all(test, unix))]
mod visual_tests;
pub(crate) mod workspace;
use persistence::PendingSave;
pub(crate) type Database = Arc<Mutex<Store>>;
pub(crate) type StopReasonSlot = Arc<Mutex<Option<natsu_core::agent::StopReason>>>;
pub(crate) struct TurnInput {
    pub(crate) summary: Session,
    pub(crate) prompt: String,
    pub(crate) settings: Settings,
    pub(crate) control: Option<natsu_core::control::ControlHost>,
}

// Owned by the provider job, including its final checkpoint. Stopping the
// UI does not release a checkout while the provider is still draining.
struct CheckoutTurn {
    control: natsu_core::control::ControlHost,
    session: String,
}

impl Drop for CheckoutTurn {
    fn drop(&mut self) {
        self.control.turn_finished(&self.session);
    }
}

mod ownership;

pub(crate) struct Update {
    pub(crate) reply: Option<(usize, String)>,
    pub(crate) linked_drafts: Vec<i64>,
    pub(crate) checkout_visits: Option<Vec<natsu_core::git::inventory::Visit>>,
    pub(crate) worktree_cwd: Option<String>,
    pub(crate) commands: Option<Vec<provider::NativeCommand>>,
    pub(crate) provider_turn_id: Option<String>,
    pub(crate) turn_ready: bool,
    pub(crate) follow_up_delivered: Vec<String>,
    pub(crate) rejected_stops: Vec<u64>,
    pub(crate) follow_up_errors: Vec<(String, String)>,
    pub(crate) delivered: Option<String>,
    pub(crate) start: usize,
    pub(crate) rows: Vec<Row>,
    pub(crate) provider_id: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) config_model: Option<String>,
    pub(crate) config_settings: Option<std::collections::HashMap<String, String>>,
    /// A title the host changed since the last update; never written back.
    pub(crate) title: Option<String>,
    pub(crate) context: Option<natsu_core::context::Usage>,
    pub(crate) metrics: Option<natsu_core::agent::TurnMetrics>,
    pub(crate) usage_limit: Option<natsu_core::usage::Limit>,
    /// The tasks a yielded turn still waits on, when that changed.
    pub(crate) background: Option<Vec<provider::BackgroundTask>>,
    /// Whether the provider yielded its answer while keeping the turn open.
    pub(crate) yielded: Option<bool>,
    pub(crate) approvals: Vec<Approval>,
    pub(crate) approvals_resolved: Vec<String>,
    /// Those of them another device decided on the host: whether it allowed
    /// the request, and its name.
    pub(crate) approvals_decided: Vec<(String, bool, String)>,
    pub(crate) questions: Vec<natsu_core::agent::Question>,
    pub(crate) questions_resolved: Vec<String>,
    pub(crate) handoff: Option<Option<natsu_core::agent::Handoff>>,
    pub(crate) status: String,
    pub(crate) finished: bool,
}
fn publish(
    tx: &async_channel::Sender<Update>,
    cancel: &AtomicBool,
    mut update: Update,
) -> Result<(), String> {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Stopped".into());
        }
        match tx.try_send(update) {
            Ok(()) => return Ok(()),
            Err(async_channel::TrySendError::Closed(_)) => return Err(tr("Window closed").into()),
            Err(async_channel::TrySendError::Full(value)) => update = value,
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}
pub(crate) fn locked(store: &Database) -> Result<std::sync::MutexGuard<'_, Store>, String> {
    store
        .lock()
        .map_err(|_| tr("Native session store unavailable").into())
}

#[cfg(test)]
pub(crate) fn run_turn(
    input: TurnInput,
    controls: std::sync::mpsc::Receiver<Control>,
    store: Database,
    cancel: Arc<AtomicBool>,
    tx: async_channel::Sender<Update>,
) {
    run_turn_with_stop_reason(
        input,
        controls,
        store,
        cancel,
        Arc::new(Mutex::new(None)),
        tx,
    );
}

pub(crate) fn run_turn_with_stop_reason(
    input: TurnInput,
    controls: std::sync::mpsc::Receiver<Control>,
    store: Database,
    cancel: Arc<AtomicBool>,
    stop_reason: StopReasonSlot,
    tx: async_channel::Sender<Update>,
) {
    if input.summary.cwd.starts_with("remote://") {
        remote::run(
            input.summary,
            input.prompt,
            input.settings,
            controls,
            store,
            cancel,
            tx,
        );
        return;
    }
    #[cfg(test)]
    if input.settings.automatic_resume.is_some() {
        return run_turn_using(input, controls, store, cancel, tx, |_| {
            std::env::current_exe().ok()
        });
    }
    run_turn_using_with_stop_reason(
        input,
        controls,
        store,
        cancel,
        stop_reason,
        tx,
        provider::resolve,
    );
}

#[cfg(test)]
fn run_turn_using(
    input: TurnInput,
    controls: std::sync::mpsc::Receiver<Control>,
    store: Database,
    cancel: Arc<AtomicBool>,
    tx: async_channel::Sender<Update>,
    resolve_binary: impl FnOnce(Kind) -> Option<std::path::PathBuf>,
) {
    run_turn_using_with_stop_reason(
        input,
        controls,
        store,
        cancel,
        Arc::new(Mutex::new(None)),
        tx,
        resolve_binary,
    );
}

/// Formats currently protected Swarm checkouts as a per-turn boundary guard
/// injected into Mono prompts outside the fingerprinted static context.
pub(crate) fn format_protected_checkouts(
    protected: &[natsu_core::control::ProtectedCheckout],
) -> String {
    if protected.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "<swarm_protected_checkouts>\nThe following directories are currently controlled by active or paused Swarms. Do not create, modify, or delete files, or run Git mutating commands inside these directories; read-only inspection is allowed:\n",
    );
    for item in protected {
        let role = match item.role {
            natsu_core::control::ProtectedCheckoutRole::SharedLead => "shared-folder",
            natsu_core::control::ProtectedCheckoutRole::WorkerWorktree => "member worktree",
        };
        match item
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(title) => out.push_str(&format!("- {title} ({role}): {}\n", item.cwd)),
            None => out.push_str(&format!("- ({role}): {}\n", item.cwd)),
        }
    }
    out.push_str("</swarm_protected_checkouts>");
    out
}

// Covers all windows sharing this store, including an unopened sidebar parent.
static FORK_LOCKS: std::sync::LazyLock<Mutex<std::collections::HashSet<(usize, i64)>>> =
    std::sync::LazyLock::new(Default::default);
pub(crate) struct ForkLock((usize, i64));
impl ForkLock {
    pub(crate) fn acquire(db: &Database, id: i64) -> Result<Self, String> {
        let key = (Arc::as_ptr(db) as usize, id);
        if !FORK_LOCKS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key)
        {
            return Err("Session is already running or forking".into());
        }
        Ok(Self(key))
    }
}
impl Drop for ForkLock {
    fn drop(&mut self) {
        FORK_LOCKS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}
fn run_turn_using_with_stop_reason(
    input: TurnInput,
    controls: std::sync::mpsc::Receiver<Control>,
    store: Database,
    cancel: Arc<AtomicBool>,
    stop_reason: StopReasonSlot,
    tx: async_channel::Sender<Update>,
    resolve_binary: impl FnOnce(Kind) -> Option<std::path::PathBuf>,
) {
    let TurnInput {
        summary,
        prompt,
        mut settings,
        control,
    } = input;
    if settings.account.root.is_none() && settings.account.id != natsu_core::accounts::DEFAULT {
        settings.account.root = locked(&store)
            .ok()
            .and_then(|s| s.data_dir().map(std::path::Path::to_path_buf));
    }
    let project_turn = settings.mono.is_none();
    let source_account = settings.account.id.clone();
    let account = settings.account.clone();
    let user_request = prompt.clone();
    let mut transcript = Transcript::default();
    let mut history_loaded = false;
    let shared = locked(&store)
        .map(|s| s.uses_natsu_schema())
        .unwrap_or(false);
    let mut pending = PendingSave::new(shared, std::time::Instant::now());
    pending.own_context(&summary.provider, &source_account);
    let mut initial_delivery = None;
    let mut accepted_messages = Vec::new();
    let mut provider_id = summary.provider_id.clone();
    let mut turn_start = 0;
    let mut turn_receipt: Option<(usize, natsu_core::agent::TurnInfo)> = None;
    let mut mono_fingerprint = None;
    let mut visual_introduction = None;
    // A closed handoff card must stay closed when this message never arrives.
    let mut prepared_handoff = settings.handoff.clone().filter(|handoff| handoff.dismissed);
    let mut handoff_accepted = false;
    // SessionReview's recorded turn: its project and id, once the baseline is taken.
    let mut checkpoint: Option<(String, String)> = None;
    let mut workspace_turn = None;
    let mut can_move = true;
    let mut outstanding = std::collections::HashSet::new();
    let mut background_running = false;
    let mut created_worktree = None;
    let mut context = locked(&store)
        .ok()
        .and_then(|s| s.context_usage(summary.id).ok().flatten())
        .unwrap_or_default();
    let mut usage_limit = None;
    let retry_limit = settings.automatic_resume.take();
    let grant = retry_limit.as_ref().and(settings.usage_grant.clone());
    let mut dispatched = false;
    let mut checkout = None;
    let read_only = settings.plan || settings.access == natsu_core::agent::AccessMode::ReadOnly;
    let ambient = settings.mono.is_some();
    let reserve_checkout = |cwd: &str| -> Result<Option<CheckoutTurn>, String> {
        let Some(control) = &control else {
            return Ok(None);
        };
        // Native handles are hashes when using the shared desktop database.
        // Compare the same persisted IDs that hold lead and worker grants.
        let session = locked(&store)?.persisted_session_id(summary.id)?;
        control.authorize_turn_with_scope(&session, cwd, read_only, ambient)?;
        Ok(Some(CheckoutTurn {
            control: control.clone(),
            session,
        }))
    };
    let mut activity = ownership::Activity::default();
    let mut resolve = Some(resolve_binary);
    let mut checked_binary = None;
    let reservation = ForkLock::acquire(&store, summary.id);
    let result = (|| {
        reservation.as_ref().map_err(Clone::clone)?;
        if settings.fork_origin.is_some()
            && provider_id.is_none()
            && settings.pending_provider_switch.is_none()
        {
            return Err(
                "Native fork binding is missing. Cannot continue from copied history.".into(),
            );
        }
        if let Some(reason) = locked(&store)?.edit_recovery_reason(summary.id)? {
            return Err(reason);
        }
        if settings.worktree_removed {
            return Err(tr("Select a branch or worktree to continue this conversation.").into());
        }
        if settings.account.id != natsu_core::accounts::DEFAULT
            && !locked(&store)?
                .provider_accounts()?
                .exists(Kind::from_id(&summary.provider), &settings.account.id)
        {
            return Err(tr(
                "This provider account was removed. Choose another account to continue.",
            )
            .into());
        }
        let creating_worktree = settings.new_worktree && settings.worktree_cwd.is_none();
        if !creating_worktree {
            checkout = reserve_checkout(settings.worktree_cwd.as_deref().unwrap_or(&summary.cwd))?;
        }
        if !creating_worktree {
            activity.observe(
                &store,
                summary.id,
                &summary.cwd,
                settings.worktree_cwd.as_deref().unwrap_or(&summary.cwd),
            )?;
        }
        if grant.is_some() {
            let kind = Kind::parse(&summary.provider).ok_or("Unknown provider")?;
            checked_binary = Some(
                resolve.take().unwrap()(kind).ok_or_else(|| kind.unavailable_hint().to_string())?,
            );
        }
        transcript = locked(&store)?.load(summary.id)?;
        if let Some(g) = &grant {
            let db = locked(&store)?;
            let saved = db
                .agent_settings(summary.id)?
                .ok_or("Missing authorization")?;
            if saved.usage_grant.as_ref() != Some(g)
                || saved.usage_limit != retry_limit
                || saved.account.id != g.account
                || saved.model != g.model
                || saved.worktree_removed
                || saved.worktree_cwd.as_deref().unwrap_or(&summary.cwd) != g.cwd
                || !std::path::Path::new(&g.cwd).is_dir()
                || g.prompt != natsu_core::usage::ResumeGrant::prompt_key(&transcript.rows)
                || db
                    .setting(&format!("usage-resume:{}:{}", summary.id, g.id))?
                    .is_some()
            {
                return Err("Automatic resume no longer matches the saved turn".into());
            }
        }
        history_loaded = true;
        turn_start = transcript.rows.len();
        settings.operator_enabled |= settings.operator;
        let mut persisted = settings.clone();
        persisted.handoff = None;
        if grant.is_some() {
            persisted.usage_limit = retry_limit.clone();
        }
        // These modes belong to this turn, not the next composer draft.
        persisted.plan = false;
        persisted.operator = false;
        persisted.orchestrator = false;
        let start = transcript.begin(if settings.internal_message {
            "mono-system"
        } else {
            "user"
        });
        if let Some(at) = settings
            .turn_model
            .as_ref()
            .and_then(|turn| turn.started_at)
        {
            transcript.rows[start].sent_at = Some(at);
        }
        if settings.mono.is_some()
            && let Some(at) = settings.mono_sent_at
        {
            transcript.rows[start].sent_at = Some(at);
        }
        let started_at = transcript.rows[start].sent_at;
        transcript.append(&prompt);
        transcript.attach_files(&settings.attachments);
        // Show the working receipt while connecting, before the first token.
        transcript.begin("assistant");
        // Keep the already painted prompt in the failure replay even if saving
        // the turn's configuration fails before its first transcript write.
        locked(&store)?.configure_agent(summary.id, &summary.provider, &persisted)?;
        locked(&store)?.write_rows_with_message(
            summary.id,
            start,
            &transcript.rows[start..],
            settings.mono_message_id.as_deref(),
        )?;
        let mut info = settings
            .turn_model
            .clone()
            .unwrap_or_else(|| natsu_core::agent::TurnInfo {
                provider: summary.provider.clone(),
                model_id: settings.model.clone(),
                ..Default::default()
            });
        info.started_at = info.started_at.or(started_at);
        info.execution_cwd = (!creating_worktree).then(|| {
            settings
                .worktree_cwd
                .clone()
                .unwrap_or_else(|| summary.cwd.clone())
        });
        // The receipt's key follows all continuation rows of the prompt.
        let turn = transcript
            .rows
            .iter()
            .rposition(Row::is_prompt)
            .map_or(0, |at| at + 1);
        if !creating_worktree {
            activity.begin(&store, summary.id, start != 0)?;
        }
        info.checkouts.clone_from(&activity.visits);
        persistence::save_turn_receipt(&store, summary.id, turn, info.clone())?;
        turn_receipt = Some((turn, info));
        initial_delivery = settings.mono_message_id.clone();
        publish(
            &tx,
            &cancel,
            Update {
                reply: None,
                linked_drafts: vec![],
                checkout_visits: Some(activity.visits.clone()),
                worktree_cwd: None,
                commands: None,
                provider_turn_id: None,
                turn_ready: false,
                follow_up_delivered: Vec::new(),
                rejected_stops: Vec::new(),
                follow_up_errors: Vec::new(),
                delivered: settings.mono_message_id.clone(),
                start,
                rows: transcript.rows[start..].to_vec(),
                provider_id: None,
                model: None,
                config_model: None,
                config_settings: None,
                title: None,
                context: None,
                metrics: None,
                usage_limit: None,
                background: None,
                yielded: None,
                approvals: Vec::new(),
                approvals_resolved: Vec::new(),
                approvals_decided: Vec::new(),
                questions: Vec::new(),
                questions_resolved: Vec::new(),
                handoff: None,
                status: if creating_worktree {
                    "Creating worktree…"
                } else if settings.pending_provider_switch.is_some() {
                    "Preparing handoff…"
                } else {
                    "Connecting…"
                }
                .into(),
                finished: false,
            },
        )?;
        if creating_worktree {
            let path = natsu_core::git::create_worktree(
                std::path::Path::new(&summary.cwd),
                settings.worktree_base.as_deref().unwrap_or("HEAD"),
                summary.id,
            )?;
            let cwd = path.to_string_lossy().into_owned();
            created_worktree = Some(cwd.clone());
            settings.worktree_cwd = Some(cwd.clone());
            settings.new_worktree = false;
            {
                let store = locked(&store)?;
                let mut persisted = store.agent_settings(summary.id)?.unwrap_or_default();
                persisted.worktree_cwd = Some(cwd.clone());
                persisted.new_worktree = false;
                store.save_agent_settings(summary.id, &persisted)?;
            }
            checkout = reserve_checkout(&cwd)?;
            activity.observe(&store, summary.id, &summary.cwd, &cwd)?;
            activity.begin(&store, summary.id, start != 0)?;
            if let Some((turn, info)) = &mut turn_receipt {
                info.checkouts.clone_from(&activity.visits);
                info.execution_cwd = Some(cwd.clone());
                persistence::save_turn_receipt(&store, summary.id, *turn, info.clone())?;
            }
            publish(
                &tx,
                &cancel,
                Update {
                    reply: None,
                    linked_drafts: vec![],
                    checkout_visits: Some(activity.visits.clone()),
                    worktree_cwd: Some(cwd),
                    commands: None,
                    provider_turn_id: None,
                    turn_ready: false,
                    follow_up_delivered: Vec::new(),
                    rejected_stops: Vec::new(),
                    follow_up_errors: Vec::new(),
                    delivered: None,
                    start: transcript.rows.len(),
                    rows: Vec::new(),
                    provider_id: None,
                    model: None,
                    config_model: None,
                    config_settings: None,
                    title: None,
                    context: None,
                    metrics: None,
                    usage_limit: None,
                    background: None,
                    yielded: None,
                    approvals: Vec::new(),
                    approvals_resolved: Vec::new(),
                    approvals_decided: Vec::new(),
                    questions: Vec::new(),
                    questions_resolved: Vec::new(),
                    handoff: None,
                    status: "Connecting…".into(),
                    finished: false,
                },
            )?;
        }
        if let Some(source) = settings.pending_provider_switch.take() {
            // The turn's first step.
            let mut transfer =
                natsu_core::tool::ToolCall::new("provider-handoff", natsu_core::tool::HANDOFF);
            let from = if source.model_label.is_empty() {
                Kind::from_id(&source.from).label()
            } else {
                source.model_label.as_str()
            };
            transfer.input = serde_json::json!({ "from": from }).to_string();
            let transfer_row = transcript.begin("tool");
            transcript.rows[transfer_row].text =
                serde_json::to_string(&transfer).map_err(|e| e.to_string())?;
            pending.changed(transfer_row);
            publish(
                &tx,
                &cancel,
                Update {
                    reply: None,
                    linked_drafts: vec![],
                    checkout_visits: None,
                    worktree_cwd: None,
                    commands: None,
                    provider_turn_id: None,
                    turn_ready: false,
                    follow_up_delivered: Vec::new(),
                    rejected_stops: Vec::new(),
                    follow_up_errors: Vec::new(),
                    delivered: None,
                    start: transfer_row,
                    rows: transcript.rows[transfer_row..].to_vec(),
                    provider_id: None,
                    model: None,
                    config_model: None,
                    config_settings: None,
                    title: None,
                    context: None,
                    metrics: None,
                    usage_limit: None,
                    background: None,
                    yielded: None,
                    approvals: Vec::new(),
                    approvals_resolved: Vec::new(),
                    approvals_decided: Vec::new(),
                    questions: Vec::new(),
                    questions_resolved: Vec::new(),
                    handoff: None,
                    status: "Preparing handoff…".into(),
                    finished: false,
                },
            )?;
            let source_cwd = settings.worktree_cwd.as_deref().unwrap_or(&summary.cwd);
            handoff::forget_source(&source, source_cwd);
            // The card above the composer showed what this message carries, so
            // send exactly that, or nothing if the user closed it.
            let prepared = settings
                .handoff
                .clone()
                .unwrap_or_else(|| natsu_core::agent::Handoff {
                    from: source.from.clone(),
                    brief: natsu_core::response::handoff(&transcript.rows[..turn_start]),
                    reason: source.reason,
                    ..Default::default()
                });
            transfer.state = if cancel.load(Ordering::Relaxed) {
                natsu_core::tool::ToolState::Cancelled
            } else {
                natsu_core::tool::ToolState::Completed
            };
            transcript.rows[transfer_row].text =
                serde_json::to_string(&transfer).map_err(|e| e.to_string())?;
            pending.changed(transfer_row);
            settings.handoff = Some(prepared.clone());
            prepared_handoff = Some(prepared.clone());
            provider_id = None;
            {
                let store = locked(&store)?;
                store.reset_provider_id(summary.id)?;
                let mut persisted = store.agent_settings(summary.id)?.unwrap_or_default();
                persisted.pending_provider_switch = None;
                persisted.handoff = Some(prepared.clone());
                store.save_agent_settings(summary.id, &persisted)?;
            }
            publish(
                &tx,
                &cancel,
                Update {
                    reply: None,
                    linked_drafts: vec![],
                    checkout_visits: None,
                    worktree_cwd: None,
                    commands: None,
                    provider_turn_id: None,
                    turn_ready: false,
                    follow_up_delivered: Vec::new(),
                    rejected_stops: Vec::new(),
                    follow_up_errors: Vec::new(),
                    delivered: None,
                    start: transfer_row,
                    rows: transcript.rows[transfer_row..].to_vec(),
                    provider_id: None,
                    model: None,
                    config_model: None,
                    config_settings: None,
                    title: None,
                    context: None,
                    metrics: None,
                    usage_limit: None,
                    background: None,
                    yielded: None,
                    approvals: Vec::new(),
                    approvals_resolved: Vec::new(),
                    approvals_decided: Vec::new(),
                    questions: Vec::new(),
                    questions_resolved: Vec::new(),
                    handoff: Some(Some(prepared)),
                    status: "Connecting…".into(),
                    finished: false,
                },
            )?;
        }
        let kind = Kind::parse(&summary.provider).ok_or_else(|| {
            tr_fmt(
                "Unknown provider: {provider}",
                &[("provider", &summary.provider)],
            )
        })?;
        let binary = checked_binary
            .or_else(|| resolve.take().and_then(|f| f(kind)))
            .ok_or_else(|| {
                format!(
                    "{} Set NATSU_{}_BINARY to choose a different path.",
                    kind.unavailable_hint(),
                    kind.id().to_uppercase()
                )
            })?;
        // These providers parse slash arguments themselves. App context before
        // the command would turn it into an ordinary message instead.
        let prompt = settings.prepared_prompt.take().unwrap_or(prompt);
        let moved = if provider_id.is_none()
            && settings.mono.is_none()
            && !settings.text_only
            && let Some(source) = activity.visits.first()
        {
            workspace::previous(&*locked(&store)?, summary.id)?
                .filter(|m| m.target.as_ref().is_some_and(|t| t.id == source.tree.id))
        } else {
            None
        };
        let raw_native_command = moved.is_none()
            && settings.workspace_directive.is_none()
            && matches!(kind, Kind::Omp | Kind::Devin)
            && provider::native_prompt(kind, &prompt)
                .trim_start()
                .starts_with('/');
        let prompt = if raw_native_command {
            prompt
        } else if let Some(mono) = &settings.mono {
            let files = natsu_core::mono::load_files(&mono.root, &mono.mono)?;
            let rotated = provider_id.is_some() && context.ratio().is_some_and(|r| r >= 0.8);
            if rotated {
                provider_id = None;
                locked(&store)?.reset_provider_id(summary.id)?;
            }
            let receipt = locked(&store)?.setting(&format!("mono-context:{}", summary.id))?;
            let rules = natsu_core::mono::files::content_hash(&natsu_core::mono::instructions(
                &mono.mono,
                &mono.executable,
            ));
            let held_rules = receipt
                .as_deref()
                .and_then(|r| serde_json::from_str::<serde_json::Value>(r).ok())
                .and_then(|r| r["rules"].as_str().map(str::to_owned));
            let added = natsu_core::mono::context(
                &mono.mono,
                &files,
                &mono.executable,
                natsu_core::mono::rules_in_system(
                    kind,
                    provider_id.is_some(),
                    held_rules.as_deref(),
                    &rules,
                ),
            );
            let fingerprint = natsu_core::mono::files::content_hash(&added);
            mono_fingerprint = Some((fingerprint.clone(), rules.clone()));
            let expected =
                serde_json::json!({"provider":provider_id,"hash":fingerprint,"rules":rules})
                    .to_string();
            let intro = if provider_id.is_none() || receipt.as_deref() != Some(&expected) {
                added
            } else {
                String::new()
            };
            let dismissed = settings.handoff.as_ref().is_some_and(|h| h.dismissed);
            let brief = if provider_id.is_none() && turn_start > 0 && !dismissed {
                natsu_core::mono::rotation_brief(&transcript.rows[..turn_start])
            } else {
                String::new()
            };
            let prompt = handoff::with_earlier_work(prompt, settings.handoff.as_ref(), &[]);
            // Outside the hashed context, so the clock and live swarm checkouts never resend it.
            let now = chrono::Local::now().format("%A %-d %B %Y, %H:%M");
            let protected = control
                .as_ref()
                .map(natsu_core::control::ControlHost::protected_checkouts)
                .unwrap_or_default();
            let swarm_guard = format_protected_checkouts(&protected);
            if swarm_guard.is_empty() {
                format!("{intro}\n\n{brief}\n\n<local_time>{now}</local_time>\n{prompt}")
            } else {
                format!(
                    "{intro}\n\n{brief}\n\n<local_time>{now}</local_time>\n{swarm_guard}\n{prompt}"
                )
            }
        } else {
            let earlier = if provider_id.is_none() {
                &transcript.rows[..turn_start]
            } else {
                &[]
            };
            let prompt = handoff::with_earlier_work(prompt, settings.handoff.as_ref(), earlier);
            if let Some(moved) = moved {
                format!(
                    "Workspace handoff. The user moved this conversation from {:?} to {:?}. Start a fresh context in the destination. Previous file references remain in their original checkouts. No files were copied. Check the current Git state before continuing.\n\n{prompt}",
                    moved.origin(),
                    moved.destination().unwrap_or_default()
                )
            } else {
                prompt
            }
        };
        let cwd = settings.worktree_cwd.as_deref().unwrap_or(&summary.cwd);
        if settings.mono.is_none()
            && cwd != "~"
            && let Some(cp_store) = natsu_core::checkpoint::store()
        {
            let id = natsu_core::checkpoint::new_turn_id();
            let session = summary.id.to_string();
            // Capture errors are persisted and shown in the review.
            can_move &= cp_store
                .exclusive(|cp_store| {
                    // An interrupted turn continues with this session's edit evidence.
                    cp_store.capture(
                        &session,
                        cwd,
                        &edited_paths(&transcript.rows[..turn_start], &settings.turns, None),
                    )?;
                    cp_store.begin_turn(&session, cwd, &id)
                })
                .is_ok();
            if let Some((turn, info)) = &mut turn_receipt {
                info.checkpoint_turn_id = Some(id.clone());
                let _ = persistence::save_turn_receipt(&store, summary.id, *turn, info.clone());
            }
            checkpoint = Some((cwd.to_owned(), id));
        }
        let mut prompt = provider::prepare_prompt(kind, &prompt, cwd, &settings.attachments)?;
        if !raw_native_command && prompt.contains("@note:") {
            let notes = locked(&store)?.notes()?;
            for note in notes {
                let token = format!("@note:{}", note.id);
                if prompt
                    .lines()
                    .filter(|line| !line.trim_start().starts_with('>'))
                    .flat_map(str::split_whitespace)
                    .any(|word| word.trim_end_matches([',', '.', ';']) == token)
                {
                    prompt = format!(
                        "Referenced note: {}\n<note>\n{}\n</note>\n\n{prompt}",
                        note.title,
                        natsu_core::response::limit(&note.body, 64_000)
                    );
                }
            }
        }
        if !raw_native_command && settings.orchestrator {
            prompt = format!(
                "{}\n\nUser request:\n{prompt}",
                natsu_core::orchestration::INSTRUCTIONS
            );
        }
        if !raw_native_command && settings.operator_enabled {
            let cli = std::env::current_exe().map_err(|e| e.to_string())?;
            let command = natsu_core::swarm::paths::shell_path(&cli.to_string_lossy());
            let shell_note = natsu_core::swarm::paths::shell_note(&command);
            prompt = format!(
                "You have Natsu app access for this project during this turn. Use the CLI: {command} app ACTION --json JSON.{shell_note} Supported actions: models.list {{}}, sessions.list {{}}, sessions.read {{sessionId}}, sessions.start {{prompt,harness?,model?,title?,draft?,reveal?}}, sessions.send/draft {{sessionId,prompt}}, sessions.stop {{sessionId}}, folders.list {{}}, folders.move {{sessionId,folderId?,newFolderName?}}, notes.list {{}}, notes.read {{id}}, notes.write {{id?,title,body}}, worktrees.list {{}}. Scope is this thread's project. App credentials are in the environment; never print them. Respect the user’s request and selected access policy.\n\n{prompt}"
            );
        }
        // Every foreground session receives an independent visual capability.
        // This happens after configuration was persisted, and Settings' env is
        // transport-only, so credentials never enter saved conversation settings.
        let visual_bridge = if !settings.text_only && !raw_native_command {
            Some(natsu_core::visual_bridge::Server::start(summary.id)?)
        } else {
            None
        };
        if let Some(visual_bridge) = &visual_bridge {
            let executable = std::env::current_exe().map_err(|e| e.to_string())?;
            settings
                .environment
                .extend(visual_bridge.environment(&executable));
            visual_introduction = visual_discovery::Discovery::prepare(
                &*locked(&store)?,
                summary.id,
                kind,
                &settings.account.id,
                provider_id.as_deref(),
                &executable,
            )?;
            if let Some(discovery) = &visual_introduction {
                prompt = discovery.prepend(prompt);
            }
        }
        // Inject after saving settings. This endpoint, receiver and token
        // are unique to this provider run, even when a conversation resumes.
        let mut workspace = None;
        if settings.mono.is_none() && !settings.operator_enabled {
            settings.environment.retain(|k, _| {
                !matches!(
                    k.as_str(),
                    "NATSU_APP_ENDPOINT" | "NATSU_APP_SESSION" | "NATSU_APP_TOKEN"
                )
            });
        }
        if visual_bridge.is_some()
            && settings.mono.is_none()
            && let Some(source) = activity.visits.first()
        {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let scope = workspace::Scope::start(
                &store,
                &summary,
                &settings,
                &source.tree,
                control.clone(),
                started_at.unwrap_or_default(),
                &exe,
            )?;
            settings
                .environment
                .extend(scope.server.environment.clone());
            if let Some(directive) = settings.workspace_directive.as_ref() {
                prompt = format!(
                    "Native workspace directive: {directive}. Use workspace_context and the matching workspace tool. A pending or authorized move does not switch directories in this turn.\n\n{prompt}"
                );
            }
            if matches!(
                kind,
                Kind::Pi | Kind::Omp | Kind::OpenCode | Kind::Dsh | Kind::Fx | Kind::Grok
            ) {
                let cli = natsu_core::swarm::paths::shell_path(&exe.to_string_lossy());
                let note = natsu_core::swarm::paths::shell_note(&cli);
                prompt = format!(
                    "Local workspace tools for this turn are available via {cli} workspace help. Use {cli} workspace workspace_context first.{note} Never print capability variables. Workspace proposals do not change this session's execution directory.\n\n{prompt}"
                );
            }
            workspace_turn = Some(scope.turn());
            workspace = Some(scope);
        }
        let request = Request {
            kind,
            binary,
            cwd: settings
                .worktree_cwd
                .as_deref()
                .unwrap_or(&summary.cwd)
                .into(),
            prompt,
            provider_id: provider_id.clone(),
            model: settings.model.clone(),
            settings,
        };
        let mut tool_rows = std::collections::HashMap::new();
        // The running-work list attributes the provider and its tools to this session.
        if let Some(g) = &grant {
            // Space actual dispatches, including simultaneous history restores.
            static NEXT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
            let mut next = NEXT.lock().map_err(|_| "Resume scheduler unavailable")?;
            if let Some(at) = *next {
                std::thread::sleep(at.saturating_duration_since(std::time::Instant::now()));
            }
            if cancel.load(Ordering::Relaxed) {
                return Err("Stopped".into());
            }
            locked(&store)?.claim_usage_resume(summary.id, g)?;
            dispatched = true;
            *next = Some(std::time::Instant::now() + Duration::from_secs(3));
            #[cfg(test)]
            return Err("Offline test reached automatic dispatch".into());
        }
        let result = natsu_core::process::owned_by(summary.id, || {
            provider::run_with_controls(request, cancel.clone(), Some(controls), |events| {
                // Cancellation freezes the transcript, even while the native
                // provider drains its interrupt acknowledgement.
                if cancel.load(Ordering::Relaxed) {
                    return Err("Stopped".into());
                }
                let publications = visual_bridge
                    .as_ref()
                    .map(|bridge| bridge.drain())
                    .unwrap_or_default();
                let mut linked_drafts = Vec::new();
                let workspace_changed = workspace.as_mut().is_some_and(|scope| {
                    scope.drain(&store, &cancel, &mut activity.visits, &mut linked_drafts)
                });
                if events.is_empty() && publications.is_empty() && !workspace_changed {
                    return Ok(());
                }
                let mut start = transcript.rows.len();
                let mut status = "Streaming…".to_string();
                let mut changed_id = None;
                let mut model = None;
                let mut config_model = None;
                let mut config_settings = None;
                let mut context_changed = false;
                let mut metrics = None;
                let mut background = None;
                let mut yielded = None;
                let mut approvals = Vec::new();
                let mut approvals_resolved = Vec::new();
                let mut questions = Vec::new();
                let mut questions_resolved = Vec::new();
                let mut handoff = None;
                let mut turn_ready = false;
                let mut follow_up_delivered = Vec::new();
                let mut rejected_stops = Vec::new();
                let mut follow_up_errors = Vec::new();
                let mut refresh_checkouts = workspace_changed;
                let mut boundary = false;
                let mut commands = None;
                let mut provider_turn_id = None;
                for event in events {
                    match event {
                        Event::Commands(discovered) => commands = Some(discovered),
                        Event::TurnId(id) => {
                            if let Some((_, info)) = &mut turn_receipt {
                                info.provider_turn_id = Some(id.clone());
                            }
                            provider_turn_id = Some(id);
                        }
                        Event::Ready => {
                            turn_ready = true;
                            boundary = true;
                            if prepared_handoff.is_some() && !handoff_accepted {
                                handoff_accepted = true;
                                handoff = Some(None);
                                let store = locked(&store)?;
                                let mut persisted =
                                    store.agent_settings(summary.id)?.unwrap_or_default();
                                persisted.handoff = None;
                                store.save_agent_settings(summary.id, &persisted)?;
                            }
                        }
                        Event::FollowUp(message) => {
                            let at = transcript.begin("user");
                            transcript.rows[at].sent_at =
                                message.sent_at.or(transcript.rows[at].sent_at);
                            start = start.min(at);
                            transcript.append(&message.text);
                            transcript.attach_files(&message.attachments);
                            // Paint the working receipt with the accepted steer,
                            // even when the provider has no new output yet.
                            transcript.begin("assistant");
                            let turn = transcript
                                .rows
                                .iter()
                                .rposition(Row::is_prompt)
                                .map_or(0, |at| at + 1);
                            pending.accept(
                                &store,
                                summary.id,
                                at,
                                &transcript,
                                &message.id,
                                std::time::Instant::now(),
                            )?;
                            if let Some((root_turn, root)) = &turn_receipt {
                                // A steer keeps its send time and model identity,
                                // while timing/metrics belong to the original run.
                                let steer = natsu_core::agent::TurnInfo {
                                    checkouts: activity.visits.clone(),
                                    joined_turn: Some(*root_turn),
                                    execution_cwd: root.execution_cwd.clone(),
                                    provider: root.provider.clone(),
                                    model: root.model.clone(),
                                    model_id: root.model_id.clone(),
                                    provider_turn_id: root.provider_turn_id.clone(),
                                    ..Default::default()
                                };
                                persistence::save_turn_receipt(&store, summary.id, turn, steer)?;
                            }
                            accepted_messages.push(message.id.clone());
                            follow_up_delivered.push(message.id);
                        }
                        Event::FollowUpFailed { id, error } => follow_up_errors.push((id, error)),
                        Event::BeginAssistant => {
                            if transcript
                                .rows
                                .last()
                                .is_none_or(|r| r.role != "assistant" || !r.text.is_empty())
                            {
                                let at = transcript.begin("assistant");
                                start = start.min(at);
                                pending.changed(at);
                            }
                        }
                        Event::Text(text) => {
                            if transcript.rows.last().is_none_or(|r| r.role != "assistant") {
                                start = start.min(transcript.begin("assistant"));
                            }
                            let at = transcript.append(&text);
                            start = start.min(at);
                            pending.changed(at);
                        }
                        Event::Reasoning(text) => {
                            if text.is_empty() {
                                continue;
                            }
                            if transcript.rows.last().is_none_or(|r| r.role != "reasoning") {
                                start = start.min(transcript.begin("reasoning"));
                            }
                            let at = transcript.append(&text);
                            start = start.min(at);
                            pending.changed(at);
                        }
                        Event::Tool(tool) => {
                            refresh_checkouts |= activity.tool(&store, summary.id, &tool)?;
                            if tool.is_compaction() {
                                status = if tool.state == natsu_core::tool::ToolState::Running {
                                    "Compacting context…"
                                } else {
                                    "Working…"
                                }
                                .into();
                            }
                            let ix = *tool_rows
                                .entry(tool.id.clone())
                                .or_insert_with(|| transcript.begin("tool"));
                            transcript.rows[ix].text =
                                serde_json::to_string(&tool).map_err(|e| e.to_string())?;
                            start = start.min(ix);
                            pending.changed(ix);
                            contributions::record(&store, summary.id, &summary.cwd, &tool);
                        }
                        Event::SessionId(id) => {
                            if provider_id.as_ref() != Some(&id) {
                                let store = locked(&store)?;
                                let mut settings =
                                    store.agent_settings(summary.id)?.unwrap_or_default();
                                if let Some(pending) = settings.pending_provider_switch.as_mut()
                                    && pending.from == summary.provider
                                    && pending.account.id == source_account
                                {
                                    pending.provider_id = Some(id.clone());
                                    store.save_agent_settings(summary.id, &settings)?;
                                } else if settings.account.id == source_account
                                    && store.sessions()?.iter().any(|session| {
                                        session.id == summary.id
                                            && session.provider == summary.provider
                                    })
                                {
                                    store.provider_id(summary.id, &id)?;
                                }
                                provider_id = Some(id.clone());
                                changed_id = Some(id);
                            }
                        }
                        Event::Model(id) => {
                            if let Some((_, info)) = &mut turn_receipt {
                                info.report_model(&id);
                            }
                            model = Some(id);
                        }
                        Event::ConfigChanged {
                            model: changed_model,
                            model_settings,
                        } => {
                            let store = locked(&store)?;
                            let mut settings =
                                store.agent_settings(summary.id)?.unwrap_or_default();
                            if let Some(pending) = settings.pending_provider_switch.as_mut()
                                && pending.from == summary.provider
                                && pending.account.id == source_account
                            {
                                if let Some(id) = &changed_model {
                                    pending.model = Some(id.clone());
                                }
                                pending.model_settings.extend(model_settings.clone());
                            } else if settings.account.id == source_account
                                && store.sessions()?.iter().any(|session| {
                                    session.id == summary.id && session.provider == summary.provider
                                })
                            {
                                if let Some(id) = &changed_model {
                                    settings.model = Some(id.clone());
                                }
                                settings.model_settings.extend(model_settings.clone());
                            }
                            store.save_agent_settings(summary.id, &settings)?;
                            if changed_model.is_some() {
                                model = changed_model.clone();
                                config_model = changed_model;
                            }
                            config_settings
                                .get_or_insert_with(std::collections::HashMap::new)
                                .extend(model_settings);
                        }
                        Event::Interjection {
                            text,
                            custom_type,
                            severity,
                        } => {
                            let note = natsu_core::transcript::Interjection {
                                text,
                                custom_type,
                                severity,
                            };
                            let at = transcript.begin("interjection");
                            transcript
                                .append(&serde_json::to_string(&note).map_err(|e| e.to_string())?);
                            start = start.min(at);
                            pending.changed(at);
                            boundary = true;
                        }
                        Event::Metrics(reading) => {
                            if let Some((_, info)) = &mut turn_receipt {
                                info.metrics = Some(reading);
                            }
                            metrics = Some(reading);
                        }
                        Event::Subagents(used) => {
                            if let Some((_, info)) = &mut turn_receipt {
                                info.subagents = used;
                            }
                        }
                        Event::Context { used, window } => {
                            context.merge(used, window);
                            context_changed = true;
                            pending.context_changed();
                        }
                        Event::Approval(approval) => {
                            outstanding.insert((true, approval.id.clone()));
                            status = "Waiting for approval".into();
                            approvals.push(approval);
                            boundary = true;
                        }
                        Event::ApprovalResolved(id) => {
                            outstanding.remove(&(true, id.clone()));
                            approvals_resolved.push(id);
                            boundary = true;
                        }
                        Event::Question(question) => {
                            outstanding.insert((false, question.id.clone()));
                            status = "Waiting for your answer".into();
                            questions.push(question);
                            boundary = true;
                        }
                        Event::QuestionResolved(id) => {
                            outstanding.remove(&(false, id.clone()));
                            questions_resolved.push(id);
                            boundary = true;
                        }
                        Event::Status(text) => status = text,
                        Event::TaskStopRejected(ticket) => rejected_stops.push(ticket),
                        Event::Background(tasks) => {
                            background_running = !tasks.is_empty();
                            background = Some(tasks)
                        }
                        Event::Yielded(waiting) => {
                            yielded = Some(waiting);
                            if waiting {
                                let turn = transcript
                                    .rows
                                    .iter()
                                    .rposition(Row::is_prompt)
                                    .map_or(0, |prompt| prompt + 1);
                                if let Some(at) = (turn..transcript.rows.len())
                                    .rev()
                                    .find(|&i| transcript.rows[i].first)
                                    && transcript.rows[at].role == "assistant"
                                    && transcript.rows[at..]
                                        .iter()
                                        .any(|r| !r.text.trim().is_empty())
                                {
                                    transcript.rows[at].delivered = true;
                                    start = start.min(at);
                                    pending.changed(at);
                                    boundary = true;
                                }
                            }
                        }
                        Event::UsageLimited(limit) => usage_limit = Some(limit),
                        Event::Done => {
                            yielded = Some(false);
                            status = "Ready".into();
                            boundary = true;
                        }
                    }
                }
                for publication in &publications {
                    let document =
                        serde_json::to_string(&publication.document).map_err(|e| e.to_string())?;
                    let at = transcript.begin("visual");
                    transcript.append(&document);
                    start = start.min(at);
                    pending.changed(at);
                    boundary = true;
                }
                let now = std::time::Instant::now();
                let publication_result = (|| {
                    let new_visit = turn_receipt
                        .as_ref()
                        .is_some_and(|(_, info)| info.checkouts.len() != activity.visits.len());
                    if pending.due(boundary || new_visit, now) {
                        pending.flush(&store, summary.id, &transcript, &context, now)?;
                    }
                    if new_visit && let Some((turn, info)) = &mut turn_receipt {
                        info.checkouts.clone_from(&activity.visits);
                        persistence::save_turn_receipt(&store, summary.id, *turn, info.clone())?;
                    }
                    publish(
                        &tx,
                        &cancel,
                        Update {
                            reply: None,
                            linked_drafts,
                            checkout_visits: refresh_checkouts.then(|| activity.visits.clone()),
                            worktree_cwd: None,
                            commands,
                            provider_turn_id,
                            turn_ready,
                            follow_up_delivered,
                            rejected_stops,
                            follow_up_errors,
                            delivered: None,
                            start,
                            rows: transcript.rows[start..].to_vec(),
                            provider_id: changed_id,
                            model,
                            config_model,
                            config_settings,
                            title: None,
                            context: context_changed.then_some(context),
                            metrics,
                            usage_limit: None,
                            background,
                            yielded,
                            approvals,
                            approvals_resolved,
                            approvals_decided: Vec::new(),
                            questions,
                            questions_resolved,
                            handoff,
                            status,
                            finished: false,
                        },
                    )
                })();
                // A tool succeeds only after both durable storage and the live
                // transcript update have accepted the visual.
                for publication in publications {
                    let result = publication_result.as_ref().map(|_| {
                        serde_json::json!({"id":publication.document.id,"title":publication.document.title,"saved":true})
                    }).map_err(Clone::clone);
                    let _ = publication.reply.send(result);
                }
                publication_result
            })
        });
        drop(workspace);
        if result.is_ok()
            && let Some((fingerprint, rules)) = &mono_fingerprint
        {
            locked(&store)?.save_setting(
                &format!("mono-context:{}", summary.id),
                &serde_json::json!({"provider":provider_id,"hash":fingerprint,"rules":rules})
                    .to_string(),
            )?;
        }
        if result.is_ok()
            && !cancel.load(Ordering::Relaxed)
            && let Some(discovery) = &visual_introduction
        {
            discovery.remember(&*locked(&store)?, provider_id.as_deref())?;
        }
        result
    })();
    let cancelled =
        cancel.load(Ordering::Relaxed) || result.as_ref().is_err_and(|error| error == "Stopped");
    let handoff = prepared_handoff.map(|mut ready| {
        if handoff_accepted {
            None
        } else {
            // This accepted user message never reached the incoming provider.
            // Carry it with the ready packet when the user continues later.
            if !user_request.trim().is_empty() && !ready.dismissed {
                ready
                    .brief
                    .push_str("\n\nAfter the switch, before this message, the user also sent:\n\n");
                ready.brief.push_str(&user_request);
            }
            Some(ready)
        }
    });
    let handoff_save = if let Some(ready) = &handoff {
        locked(&store).and_then(|store| {
            let mut persisted = store.agent_settings(summary.id)?.unwrap_or_default();
            persisted.pending_provider_switch = None;
            persisted.handoff = ready.clone();
            store.save_agent_settings(summary.id, &persisted)
        })
    } else {
        Ok(())
    };
    // A storage error or cancelled publish can leave this turn's latest rows
    // unseen by the UI. Replay the turn on failure before sending an error or
    // settled tools; starting after those missing rows would abort in patch().
    let mut final_start = if result.is_err() {
        turn_start
    } else {
        transcript.rows.len()
    };
    for (ix, row) in transcript.rows.iter_mut().enumerate().skip(turn_start) {
        if row.role != "tool" {
            continue;
        }
        if let Ok(mut tool) = serde_json::from_str::<natsu_core::tool::ToolCall>(&row.text)
            && tool.state == natsu_core::tool::ToolState::Running
        {
            can_move = false;
            tool.state = if cancelled {
                natsu_core::tool::ToolState::Cancelled
            } else {
                natsu_core::tool::ToolState::Failed
            };
            if tool.output.is_empty() {
                tool.output = if cancelled {
                    "Cancelled".into()
                } else {
                    result.as_ref().err().cloned().unwrap_or_else(|| {
                        "No completion result was received before the turn ended.".into()
                    })
                };
            }
            row.text = serde_json::to_string(&tool).unwrap();
            final_start = final_start.min(ix);
        }
    }
    if let Some((cwd, id)) = &checkpoint
        && let Some(store) = natsu_core::checkpoint::store()
    {
        // The provider has exited, so this snapshot is the turn's settled result.
        let session = summary.id.to_string();
        can_move &= store
            .exclusive(|store| {
                store.capture(
                    &session,
                    cwd,
                    &edited_paths(
                        &transcript.rows[turn_start..],
                        &Default::default(),
                        Some(cwd),
                    ),
                )?;
                store.finish_turn(&session, cwd, id)
            })
            .is_ok();
    }
    can_move &= result.is_ok() && !cancelled && outstanding.is_empty() && !background_running;
    let can_reply = history_loaded && result.is_ok() && !cancelled && project_turn;
    let (start, rows, mut status) = if !history_loaded {
        // A rejected preflight has no row baseline. Writing an error at row 0
        // would replace a real conversation's first saved message.
        (
            0,
            Vec::new(),
            if cancelled {
                "Ready".into()
            } else {
                result
                    .err()
                    .unwrap_or_else(|| tr("Conversation was not loaded").into())
            },
        )
    } else if let Err(error) = result
        && !cancelled
    {
        let start = final_start.min(transcript.begin("error"));
        transcript.append(&error);
        pending.changed(start);
        let error = match pending.flush(
            &store,
            summary.id,
            &transcript,
            &context,
            std::time::Instant::now(),
        ) {
            Ok(()) => error,
            Err(storage) => tr_fmt(
                "{error} · Saving failed: {storage}",
                &[("error", &error), ("storage", &storage)],
            ),
        };
        (start, transcript.rows[start..].to_vec(), error)
    } else {
        if final_start < transcript.rows.len() {
            pending.changed(final_start);
        }
        let status = pending
            .flush(
                &store,
                summary.id,
                &transcript,
                &context,
                std::time::Instant::now(),
            )
            .map(|_| "Ready".into())
            .unwrap_or_else(|error| tr_fmt("Saving failed: {error}", &[("error", &error)]));
        (final_start, transcript.rows[final_start..].to_vec(), status)
    };
    // Settle provenance in storage before notifying the view, including when
    // its window has closed or the provider was cancelled.
    let mut reply = None;
    let mut settled_metrics = None;
    if let Some((turn, mut info)) = turn_receipt {
        info.checkouts.clone_from(&activity.visits);
        let completed = natsu_core::time::now_ms();
        info.duration_ms = info.started_at.map_or(0, |at| completed.saturating_sub(at));
        info.duration_known = true;
        info.completed_at = info.started_at.map(|_| completed);
        info.stopped = cancelled;
        info.stop_reason = if cancelled {
            stop_reason.lock().ok().and_then(|guard| *guard)
        } else {
            None
        };
        // Claude's stream leaves its subagents out; their logs are complete by now.
        if info.provider == Kind::Claude.id()
            && let (Some(at), Some(session)) = (info.started_at, &provider_id)
            && let Ok(home) = account.home(Kind::Claude)
        {
            info.subagents = natsu_core::usage::subagents::claude(&home, session, at);
        }
        if info.provider == Kind::Antigravity.id()
            && let (Some(metrics), Some(session)) = (&mut info.metrics, &provider_id)
        {
            natsu_core::store::time_last_antigravity_turn(session, metrics);
            settled_metrics = Some(*metrics);
        }
        if can_reply && status == "Ready" {
            reply = settled_reply_turn(&transcript.rows, turn_start)
                .map(|key| (key, natsu_core::mono::new_id()));
        }
        if let Err(error) =
            persistence::save_turn_with_reply(&store, summary.id, turn, info, reply.as_ref())
        {
            reply = None;
            status = tr_fmt(
                "{status} · Saving turn metadata failed: {error}",
                &[("status", &status), ("error", &error)],
            );
        }
    }
    if let Err(error) = handoff_save {
        status = tr_fmt(
            "{status} · Saving handoff failed: {error}",
            &[("status", &status), ("error", &error)],
        );
    }
    if can_move
        && status == "Ready"
        && !cancel.load(Ordering::Acquire)
        && let Some(turn) = workspace_turn
        && let Err(error) = locked(&store).and_then(|s| s.settle_workspace_turn(summary.id, &turn))
    {
        status = error;
    }
    drop(checkout);
    // Final status must still arrive after cancellation. Dropping a window closes
    // the receiver, so the worker never keeps a closed viewport alive.
    let _ = tx.send_blocking(Update {
        reply,
        linked_drafts: vec![],
        checkout_visits: Some(activity.visits.clone()),
        // A stop can make the UI skip intermediate updates. Keep the created
        // checkout in the final receipt so the next Send cannot create it twice.
        worktree_cwd: created_worktree,
        commands: None,
        provider_turn_id: None,
        turn_ready: false,
        follow_up_delivered: accepted_messages,
        rejected_stops: Vec::new(),
        follow_up_errors: Vec::new(),
        delivered: initial_delivery,
        start,
        rows,
        provider_id,
        model: None,
        config_model: None,
        config_settings: None,
        title: None,
        context: None,
        metrics: settled_metrics,
        usage_limit: if !dispatched && retry_limit.is_some() {
            retry_limit
        } else if cancelled {
            None
        } else {
            usage_limit
        },
        background: None,
        yielded: Some(false),
        approvals: Vec::new(),
        approvals_resolved: Vec::new(),
        approvals_decided: Vec::new(),
        questions: Vec::new(),
        questions_resolved: Vec::new(),
        handoff,
        status,
        finished: true,
    });
}

/// The transcript's turn key follows all rows of the last delivered prompt.
/// No user, tool, empty streaming placeholder or earlier reply can create a badge.
fn settled_reply_turn(rows: &[Row], start: usize) -> Option<usize> {
    let rows = rows.get(start..)?;
    let key = rows.iter().rposition(Row::is_prompt)? + 1;
    rows[key..]
        .iter()
        .any(|row| row.role == "assistant" && !row.text.trim().is_empty())
        .then_some(start + key)
}

/// checkpointEdits.ts's sessionEditPaths: files named by successful edit tools.
pub(crate) fn edited_paths(
    rows: &[Row],
    turns: &std::collections::HashMap<usize, natsu_core::agent::TurnInfo>,
    live: Option<&str>,
) -> Vec<String> {
    let mut paths = Vec::new();
    let mut cwd = live;
    for (ix, row) in rows.iter().enumerate() {
        if row.is_prompt() {
            cwd = live.or_else(|| {
                turns
                    .get(&(ix + 1))
                    .and_then(|t| t.execution_cwd.as_deref())
            });
        }
        if row.role != "tool" {
            continue;
        }
        let Ok(tool) = serde_json::from_str::<natsu_core::tool::ToolCall>(&row.text) else {
            continue;
        };
        if tool.state != natsu_core::tool::ToolState::Completed {
            continue;
        }
        let shown = tool.presentation();
        if matches!(
            shown.action.as_str(),
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit"
        ) {
            let input = serde_json::from_str::<serde_json::Value>(&tool.input).unwrap_or_default();
            let many = input["paths"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|path| path.as_str());
            let desktop = tool.display.as_ref().unwrap_or(&input["__desktop"]);
            let desktop_paths = desktop["paths"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|path| path.as_str());
            let op = crate::file_editor::FileContext::new(cwd.unwrap_or(""))
                .operation(&shown.directories);
            for path in shown
                .file_path
                .as_deref()
                .into_iter()
                .chain(many)
                .chain(desktop_paths)
            {
                // Keep checkpoint and session Git filtering scoped to their
                // own checkout. Never rebase another checkout's edit into it.
                let link = op.link(path, None);
                if let Some(target) = link.single() {
                    if !paths.contains(&target.path) {
                        paths.push(target.path.clone());
                    }
                } else if link.choices.is_empty()
                    && cwd.is_none()
                    && shown.directories.is_empty()
                    && !path.is_empty()
                    && !paths.iter().any(|p| p == path)
                {
                    // Older transcripts have only session-relative file names.
                    paths.push(path.to_owned());
                }
            }
        }
    }
    paths
}

fn shlex_quote(text: &str) -> String {
    format!(
        "\"{}\"",
        text.replace('\\', "\\\\")
            .replace('\"', "\\\"")
            .replace('$', "\\$")
            .replace('`', "\\`")
    )
}

#[cfg(test)]
mod edited_paths_tests {
    use super::*;
    use natsu_core::tool::{ToolCall, ToolState};
    use serde_json::json;

    #[test]
    fn fork_reservation_releases_and_is_scoped_to_parent() {
        let db = Arc::new(Mutex::new(
            Store::open(std::path::Path::new(":memory:")).unwrap(),
        ));
        let guard = ForkLock::acquire(&db, 1).unwrap();
        assert!(ForkLock::acquire(&db, 1).is_err());
        assert!(ForkLock::acquire(&db, 2).is_ok());
        drop(guard);
        assert!(ForkLock::acquire(&db, 1).is_ok());
    }
    #[test]
    fn successful_edits_keep_real_paths_across_the_whole_session() {
        let row = |name: &str, state, input: serde_json::Value| {
            let mut tool = ToolCall::new("tool", name);
            tool.state = state;
            tool.input = input.to_string();
            Row {
                role: "tool".into(),
                text: serde_json::to_string(&tool).unwrap(),
                first: true,
                sent_at: None,
                delivered: false,
            }
        };
        let rows = vec![
            row(
                "Edit",
                ToolState::Completed,
                json!({"file_path":"/repo/a.rs", "cwd":"/repo"}),
            ),
            row(
                "Read",
                ToolState::Completed,
                json!({"file_path":"/repo/read.rs"}),
            ),
            row(
                "Write",
                ToolState::Failed,
                json!({"file_path":"/repo/failed.rs"}),
            ),
            row(
                "Edit",
                ToolState::Running,
                json!({"file_path":"/repo/running.rs"}),
            ),
            Row {
                role: "user".into(),
                text: "A plain question".into(),
                first: true,
                sent_at: None,
                delivered: false,
            },
            row(
                "fileChange",
                ToolState::Completed,
                json!({"path":"/repo/a.rs", "paths":["/repo/a.rs", "relative.rs"]}),
            ),
        ];
        let paths = edited_paths(&rows, &Default::default(), None);
        assert_eq!(
            paths
                .iter()
                .map(|p| p.replace('\\', "/"))
                .collect::<Vec<_>>(),
            ["/repo/a.rs", "relative.rs"]
        );
        let mut rows = rows;
        rows.push(row(
            "Edit",
            ToolState::Completed,
            json!({"file_path":"relative.rs","workdir":"/other"}),
        ));
        let paths = edited_paths(&rows, &Default::default(), Some("/repo"));
        assert_eq!(
            paths
                .iter()
                .map(|p| p.replace('\\', "/"))
                .collect::<Vec<_>>(),
            ["/repo/a.rs", "/repo/relative.rs", "/other/relative.rs"]
        );
    }
}
