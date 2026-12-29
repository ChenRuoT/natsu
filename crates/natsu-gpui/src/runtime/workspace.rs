//! Workspace requests are drained synchronously by the owning turn's provider
//! heartbeat. No independent app command dispatcher or provider-selected scope.
use super::{Database, Session, Settings, locked};
use natsu_core::{
    agent::AccessMode,
    app_access as app,
    control::ControlHost,
    files::path_key,
    git::{
        self,
        inventory::{Inventory, Observation, Visit},
    },
    mono::bridge::Call,
    workspace_bridge::{READS, Server, WRITES},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Component, Path},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Choice {
    Temporary,
    Move,
    Linked,
    Dismiss,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Intent {
    pub request: String,
    fingerprint: String,
    session: i64,
    project: String,
    cwd: String,
    source: Observation,
    access: AccessMode,
    provider: String,
    turn: String,
    started: u64,
    pub target: Option<Observation>,
    pub create: Option<String>,
    pub choice: Choice,
    pub status: String,
    pub child: Option<i64>,
    pub authorization: Option<String>,
    #[serde(default)]
    account: String,
    #[serde(default)]
    pub failure: Option<String>,
    #[serde(default)]
    destination: Option<String>,
}

fn token(turn: &str, tree: &Observation) -> String {
    app::fingerprint(turn, &json!(tree))
}
fn describe(turn: &str, tree: &Observation) -> Value {
    json!({"target":token(turn,tree),"identity":tree.id,"path":tree.path,"branch":tree.branch,"head":tree.head,"detached":tree.branch.is_none()})
}

pub(crate) fn load(
    store: &natsu_core::store::Store,
    id: i64,
    request: Option<&str>,
) -> Result<Option<Intent>, String> {
    store
        .workspace_intent(id, request)?
        .map(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
        .transpose()
}

fn session_settings(
    db: &Database,
    id: i64,
    project: &str,
    cwd: &str,
    source: &Observation,
) -> Result<(Session, Settings), String> {
    let s = locked(db)?;
    let session = s
        .sessions()?
        .into_iter()
        .find(|s| s.id == id && !s.archived && s.cwd == project)
        .ok_or("Caller no longer belongs to the project")?;
    let settings = s.agent_settings(id)?.ok_or("Missing caller settings")?;
    if settings.worktree_removed
        || path_key(settings.worktree_cwd.as_deref().unwrap_or(project)) != path_key(cwd)
        || s.ownership(id)?.is_none_or(|o| o.primary.id != source.id)
    {
        return Err("Session checkout changed".into());
    }
    Ok((session, settings))
}
fn writable(s: &Settings) -> bool {
    !s.plan && !s.orchestrator && s.access != AccessMode::ReadOnly
}
fn require_active(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err("Workspace turn stopped".into())
    } else {
        Ok(())
    }
}

impl Intent {
    fn save(&self, db: &Database, previous: Option<&str>) -> Result<(), String> {
        locked(db)?.save_workspace_intent(
            self.session,
            &self.request,
            previous,
            &self.status,
            &serde_json::to_string(self).map_err(|e| e.to_string())?,
        )
    }
    fn result(&self) -> Value {
        json!({
            "requestId": self.request, "status": self.status, "intent": self.choice,
            "checkout": self.target.as_ref().map(|t|describe(&self.turn,t)),
            "create": self.create, "linkedDraft": self.child, "executionChanged": false
        })
    }
    fn apply(
        &mut self,
        db: &Database,
        control: Option<&ControlHost>,
        cancel: &AtomicBool,
        active: bool,
    ) -> Result<(), String> {
        let (session, settings) =
            session_settings(db, self.session, &self.project, &self.cwd, &self.source)?;
        if !writable(&settings)
            || settings.access != self.access
            || session.provider != self.provider
        {
            return Err("Workspace writes disabled".into());
        }
        if !active
            && settings.turns.values().any(|info| {
                info.joined_turn.is_none() && info.started_at.is_some_and(|at| at > self.started)
            })
        {
            return Err("A newer turn has started. Request a fresh workspace decision.".into());
        }
        let inventory = Inventory::read(Path::new(&self.project))?;
        let current = inventory
            .at(&self.cwd)
            .filter(|t| t.id == self.source.id && t.branch == self.source.branch)
            .ok_or("Execution checkout changed")?;
        if let Some(target) = &self.target
            && inventory.at(&target.path) != Some(target)
        {
            return Err("Target is no longer current".into());
        }
        {
            let control = control.ok_or("Workspace reservations unavailable")?;
            let key = locked(db)?.persisted_session_id(self.session)?;
            if !control.workspace_access(
                &key,
                &self.cwd,
                active,
                self.target.as_ref().map(|t| t.path.as_str()),
            )? {
                return Err("Checkout is reserved or restricted".into());
            }
        }
        require_active(cancel)?;
        if let Some(branch) = &self.create {
            if current.head != self.source.head {
                return Err("Creation base changed".into());
            }
            let created = git::create_project_worktree(
                Path::new(&self.cwd),
                branch,
                Some(&self.source.head),
                false,
            )?;
            let fresh = Inventory::read(Path::new(&self.project))?;
            self.target = Some(
                fresh
                    .at(&created.path)
                    .filter(|t| {
                        t.id.repository == self.source.id.repository
                            && t.branch.as_ref() == Some(branch)
                            && t.head == self.source.head
                    })
                    .ok_or("New checkout changed")?
                    .clone(),
            );
        }
        let target = self.target.as_ref().ok_or("No workspace target")?;
        require_active(cancel)?;
        let (caller, live) =
            session_settings(db, self.session, &self.project, &self.cwd, &self.source)?;
        if !writable(&live) || caller.provider != session.provider || live.access != settings.access
        {
            return Err("Caller access changed".into());
        }
        self.status = match self.choice {
            Choice::Temporary => {
                let store = locked(db)?;
                store.record_temporary(self.session, target)?;
                // Native choices can arrive after the turn. Never attach them
                // to a newer prompt merely because it is at the tail.
                if !active {
                    let mut saved = live;
                    if let Some(info) = saved
                        .turns
                        .values_mut()
                        .find(|t| t.started_at == Some(self.started) && t.joined_turn.is_none())
                    {
                        info.checkouts.push(self.visit()?);
                        store.save_agent_settings(self.session, &saved)?;
                    }
                }
                "temporary"
            }
            Choice::Move => "authorized", // Phase 4 owns the idle-boundary transition.
            Choice::Linked => {
                // Only a linked draft. No inherited Operator, Mono, process
                // environment, hidden prompt, or automatically submitted work.
                let mut child = Settings {
                    model: live.model,
                    account: live.account,
                    access: live.access,
                    ..Default::default()
                };
                app::launch_checkout(
                    &json!({"worktreeCwd":target.path}),
                    &self.project,
                    0,
                    &mut child,
                )?;
                if Inventory::read(Path::new(&self.project))?.at(&target.path) != Some(target) {
                    return Err("Target changed before launch".into());
                }
                require_active(cancel)?;
                let mut store = locked(db)?;
                let key = format!("workspace:{}:{}", self.turn, self.request);
                let (created, fresh) = store.create_app_session(
                    self.session,
                    &key,
                    &self.fingerprint,
                    &session.provider,
                    &self.project,
                )?;
                if fresh {
                    let result = (|| {
                        store.configure_agent(created.id, &session.provider, &child)?;
                        store.record_execution(created.id, target, false)?;
                        store.save_started_link(created.id, self.session)
                    })();
                    if let Err(e) = result {
                        let _ = store.delete(created.id);
                        return Err(e);
                    }
                }
                self.child = Some(created.id);
                "linked"
            }
            Choice::Dismiss => return Err("Invalid choice".into()),
        }
        .into();
        Ok(())
    }
    fn visit(&self) -> Result<Visit, String> {
        Ok(Visit {
            tree: self.target.clone().ok_or("Missing target")?,
            tool: Some(format!("workspace:{}", self.request)),
        })
    }
    fn execute(
        &mut self,
        db: &Database,
        control: Option<&ControlHost>,
        cancel: &AtomicBool,
        active: bool,
    ) -> Result<(), String> {
        let result = self.apply(db, control, cancel, active);
        if result.is_err() {
            self.status = "failed".into();
        }
        self.save(db, Some("applying"))?;
        result
    }
    /// Native user path only. The MCP schema deliberately has no decision,
    /// authorization or caller override. Claim the exact displayed request.
    pub(crate) fn decide(
        mut self,
        choice: Choice,
        db: &Database,
        control: Option<&ControlHost>,
    ) -> Result<Self, String> {
        let previous = self.status.clone();
        if choice == Choice::Dismiss {
            self.status = "dismissed".into();
            self.save(db, Some(&previous))?;
            return Ok(self);
        }
        if previous != "pending" && !(previous == "blocked" && choice == Choice::Linked) {
            return Err("Decision expired".into());
        }
        self.choice = choice;
        self.authorization = Some("native-choice".into());
        self.status = "applying".into();
        if previous == "blocked" {
            self.create = None;
        }
        self.save(db, Some(&previous))?;
        self.execute(db, control, &AtomicBool::new(false), false)?;
        Ok(self)
    }
}

pub(crate) fn directive(line: &str) -> Option<String> {
    if line.starts_with("/workspace ") {
        return Some(line.lines().next()?.trim().to_owned());
    }
    let text = line.trim_end_matches(['.', '。']);
    let branch = text
        .strip_prefix("Create ")
        .and_then(|s| s.strip_suffix(" and continue implementing this feature there"))
        .or_else(|| {
            text.strip_prefix("创建工作树 ")
                .and_then(|s| s.strip_suffix(" 并在那里继续开发"))
        })?;
    if branch.is_empty() || branch.contains(char::is_whitespace) {
        return None;
    }
    Some(format!("/workspace create move {branch}"))
}

// The composer accepts one explicit instruction, not a substring of task text.
// Resolve an existing branch to an immutable observation before the model runs.
fn grant(
    line: &str,
    inventory: &Inventory,
) -> Option<(Choice, Option<String>, Option<Observation>)> {
    let parts: Vec<_> = line.split_whitespace().collect();
    let (create, action, name) = match parts.as_slice() {
        ["/workspace", action, name] => (false, *action, *name),
        ["/workspace", "create", action, name] => (true, *action, *name),
        _ => return None,
    };
    let choice = match action {
        "move" => Choice::Move,
        "linked" => Choice::Linked,
        "temporary" => Choice::Temporary,
        _ => return None,
    };
    if create {
        Some((choice, Some(name.into()), None))
    } else {
        let mut matches = inventory
            .checkouts
            .iter()
            .filter(|t| t.branch.as_deref() == Some(name));
        let tree = matches.next()?.clone();
        if matches.next().is_some() {
            return None;
        }
        Some((choice, None, Some(tree)))
    }
}

pub(super) struct Scope {
    pub server: Server,
    id: i64,
    project: String,
    cwd: String,
    source: Observation,
    access: AccessMode,
    provider: String,
    turn: String,
    started: u64,
    write: bool,
    grant: Option<(Choice, Option<String>, Option<Observation>)>,
    control: Option<ControlHost>,
}

impl Scope {
    pub fn start(
        db: &Database,
        session: &Session,
        settings: &Settings,
        source: &Observation,
        control: Option<ControlHost>,
        started: u64,
        exe: &Path,
    ) -> Result<Self, String> {
        let cwd = settings.worktree_cwd.as_deref().unwrap_or(&session.cwd);
        // A worker released while the provider is draining must never be
        // promoted to an ordinary writer within the same turn.
        let write = if let Some(host) = &control {
            let key = locked(db)?.persisted_session_id(session.id)?;
            writable(settings) && host.workspace_access(&key, cwd, true, None)?
        } else {
            false
        };
        let grant = if write
            && !settings.internal_message
            && settings.remote_action.is_none()
            && let Some(line) = settings.workspace_directive.as_deref()
        {
            grant(line, &Inventory::read(Path::new(&session.cwd))?)
        } else {
            None
        };
        let turn = natsu_core::mono::new_id();
        locked(db)?.start_workspace_turn(session.id, &turn)?;
        Ok(Self {
            server: Server::start(session.id, exe)?,
            id: session.id,
            project: session.cwd.clone(),
            cwd: cwd.to_owned(),
            source: source.clone(),
            provider: session.provider.clone(),
            access: settings.access,
            started,
            turn,
            write,
            grant,
            control,
        })
    }

    fn dispatch(
        &mut self,
        call: &Call,
        db: &Database,
        cancel: &AtomicBool,
        visits: &mut Vec<Visit>,
        linked: &mut Vec<i64>,
    ) -> Result<Value, String> {
        require_active(cancel)?;
        if call.session != self.id {
            return Err("Wrong workspace session".into());
        }
        let action = call.action.as_str();
        let input = &call.input;
        let keys: &[&str] = match action {
            "workspace_context" | "workspace_list" => &[],
            "workspace_resolve" => &["target", "path"],
            "workspace_create_and_focus" => &["branch", "intent"],
            a if WRITES.contains(&a) => &["target"],
            _ => return Err("Unknown workspace action".into()),
        };
        if input.as_object().is_none_or(|m| {
            m.iter().any(|(k, v)| {
                !keys.contains(&k.as_str())
                    || v.as_str()
                        .is_none_or(|v| v.len() > 4096 || v.is_empty() || v.contains('\0'))
            })
        }) {
            return Err("Unexpected workspace arguments".into());
        }
        let (session, settings) =
            session_settings(db, self.id, &self.project, &self.cwd, &self.source)?;
        let allowed = if let Some(control) = &self.control {
            let key = locked(db)?.persisted_session_id(self.id)?;
            control.workspace_access(&key, &self.cwd, true, None)?
        } else {
            false
        };
        let write = allowed
            && self.write
            && writable(&settings)
            && self.access == settings.access
            && session.provider == self.provider;
        let inventory = Inventory::read(Path::new(&self.project))?;
        let current = inventory
            .at(&self.cwd)
            .filter(|t| t.id == self.source.id)
            .ok_or("Execution checkout is stale")?;
        require_active(cancel)?;
        if action == "workspace_context" {
            let pending = load(&*locked(db)?, self.id, None)?;
            let mut actions = READS.to_vec();
            if write {
                actions.extend(WRITES)
            }
            return Ok(json!({
                "executionRoot": self.cwd, "project": self.project,
                "checkout": describe(&self.turn,current), "accessMode": self.access.id(),
                "allowedActions": actions, "pending": pending.map(|i|i.result())
            }));
        }
        if action == "workspace_list" {
            return Ok(
                json!({"checkouts":inventory.checkouts.iter().map(|t|describe(&self.turn,t)).collect::<Vec<_>>()}),
            );
        }
        let target = input["target"]
            .as_str()
            .map(|k| {
                inventory
                    .checkouts
                    .iter()
                    .find(|t| token(&self.turn, t) == k)
                    .ok_or("Stale or foreign checkout. Refresh workspace_list.")
            })
            .transpose()?;
        if action == "workspace_resolve" {
            return resolve(
                &inventory,
                &self.turn,
                &self.cwd,
                target,
                input["path"].as_str().ok_or("Missing path")?,
            );
        }
        if !write {
            return Err("This turn only permits workspace reads".into());
        }
        let request = &call.request_id;
        if request.is_empty()
            || request.len() > 96
            || !request
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Err("Invalid request ID".into());
        }
        let fingerprint = app::fingerprint(action, input);
        if let Some(old) = load(&*locked(db)?, self.id, Some(request))? {
            if old.fingerprint != fingerprint || old.turn != self.turn {
                return Err("Request ID already used".into());
            }
            if old
                .target
                .as_ref()
                .is_some_and(|t| inventory.at(&t.path) != Some(t))
            {
                return Err("The checkout recorded for this request is stale".into());
            }
            if old.status == "failed" {
                return Err("Workspace request previously failed".into());
            }
            return Ok(old.result());
        }
        let create = if action == WRITES[3] {
            let branch = input["branch"].as_str().ok_or("Branch required")?;
            if branch.len() > 200
                || branch.starts_with(['-', '.', '/'])
                || branch.contains("..")
                || branch
                    .chars()
                    .any(|c| !c.is_alphanumeric() && !"-_/.".contains(c))
            {
                return Err("Invalid branch".into());
            }
            Some(branch.to_owned())
        } else {
            let other = target.ok_or("Target required")?;
            if other.id == current.id {
                return Err("Already executing in that checkout".into());
            }
            if let Some(control) = &self.control {
                let key = locked(db)?.persisted_session_id(self.id)?;
                if !control.workspace_access(&key, &self.cwd, true, Some(&other.path))? {
                    return Err("Checkout reserved".into());
                }
            }
            None
        };
        let choice = match action {
            "workspace_use_temporarily" => Choice::Temporary,
            "workspace_propose_move" => Choice::Move,
            "workspace_start_linked" => Choice::Linked,
            _ => match input["intent"].as_str() {
                Some("move") => Choice::Move,
                Some("temporary") => Choice::Temporary,
                Some("linked") => Choice::Linked,
                _ => return Err("Invalid create intent".into()),
            },
        };
        let granted = self
            .grant
            .as_ref()
            .is_some_and(|(c, b, t)| *c == choice && *b == create && t.as_ref() == target);
        if granted
            && (current.branch != self.source.branch
                || (create.is_some() && current.head != self.source.head))
        {
            return Err("Execution checkout changed since authorization".into());
        }
        let apply = granted || (choice == Choice::Temporary && create.is_none());
        let mut intent = Intent {
            session: self.id,
            project: self.project.clone(),
            cwd: self.cwd.clone(),
            source: current.clone(),
            provider: self.provider.clone(),
            access: self.access,
            started: self.started,
            turn: self.turn.clone(),
            request: request.clone(),
            fingerprint,
            target: target.cloned(),
            create,
            choice,
            child: None,
            status: if apply { "applying" } else { "pending" }.into(),
            account: settings.account.id.clone(),
            failure: None,
            destination: None,
            authorization: granted.then(|| "composer".into()),
        };
        require_active(cancel)?;
        intent.save(db, None)?;
        if granted {
            self.grant = None;
        }
        if apply {
            intent.execute(db, self.control.as_ref(), cancel, true)?;
            if choice == Choice::Temporary {
                visits.push(intent.visit()?)
            }
            linked.extend(intent.child);
        }
        Ok(intent.result())
    }
    pub fn turn(&self) -> String {
        self.turn.clone()
    }
    pub fn drain(
        &mut self,
        db: &Database,
        cancel: &AtomicBool,
        visits: &mut Vec<Visit>,
        linked: &mut Vec<i64>,
    ) -> bool {
        let mut changed = false;
        for _ in 0..8 {
            let Ok(call) = self.server.calls.try_recv() else {
                break;
            };
            let result = self.dispatch(&call, db, cancel, visits, linked);
            changed |= result.is_ok() && WRITES.contains(&call.action.as_str());
            let _ = call.reply.send(result);
        }
        changed
    }
}

fn resolve(
    inventory: &Inventory,
    turn: &str,
    cwd: &str,
    target: Option<&Observation>,
    raw: &str,
) -> Result<Value, String> {
    let base = target.map_or(cwd, |t| &t.path);
    let link = crate::file_editor::FileContext::new(base).link(raw, None);
    let file = link.single().ok_or("Ambiguous file reference")?;
    let tree = inventory
        .at(&file.path)
        .filter(|t| target.is_none_or(|expected| expected.id == t.id))
        .ok_or("File outside selected checkout")?;
    let path = Path::new(&file.path);
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("Path escapes checkout".into());
    }
    let root = Path::new(&tree.path)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let ancestor = path
        .ancestors()
        .find(|p| p.symlink_metadata().is_ok())
        .ok_or("Unknown path")?;
    if !ancestor.canonicalize().is_ok_and(|p| p.starts_with(root)) {
        return Err("File outside checkout".into());
    }
    Ok(
        json!({"path":file.path,"line":file.location.map(|l|l.0),"column":file.location.map(|l|l.1),"checkout":describe(turn,tree)}),
    )
}

mod movement;
pub(crate) use movement::previous;
#[cfg(test)]
mod tests;
