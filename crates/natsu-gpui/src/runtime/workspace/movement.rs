//! A move only binds future work. No file or Git checkout operation runs here.
use super::*;
use natsu_core::store::Store;

pub(crate) fn previous(store: &Store, id: i64) -> Result<Option<Intent>, String> {
    store
        .last_workspace_move(id)?
        .map(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
        .transpose()
}

impl Intent {
    pub(crate) fn destination(&self) -> Option<&str> {
        self.destination
            .as_deref()
            .or_else(|| self.target.as_ref().map(|t| t.path.as_str()))
    }
    pub(crate) fn origin(&self) -> &str {
        &self.cwd
    }

    pub(crate) fn block(&mut self, db: &Database, error: String) -> Result<(), String> {
        self.status = "blocked".into();
        self.failure = Some(error);
        self.save(db, Some("authorized"))
    }

    /// A native return click is a new, one-use decision. Match the saved
    /// checkout and branch, but allow ordinary commits made since departure.
    pub(crate) fn return_request(&self, db: &Database) -> Result<Self, String> {
        let saved = previous(&*locked(db)?, self.session)?.ok_or("Missing workspace history")?;
        if saved.request != self.request || self.status != "moved" {
            return Err("Return action expired".into());
        }
        let current = self.target.as_ref().ok_or("Missing target")?;
        let cwd = self.destination().ok_or("Missing directory")?;
        let (_, settings) = session_settings(db, self.session, &self.project, cwd, current)?;
        let inventory = Inventory::read(Path::new(&self.project))?;
        let source = inventory
            .at(cwd)
            .filter(|t| t.id == current.id)
            .ok_or("Current checkout changed")?;
        let target = inventory
            .at(&self.cwd)
            .filter(|t| t.id == self.source.id && t.branch == self.source.branch)
            .ok_or("Original checkout changed")?;
        let (turn, true, _) = locked(db)?
            .workspace_boundary(self.session)?
            .ok_or("No workspace boundary")?
        else {
            return Err("Turn did not settle".into());
        };
        let mut next = self.clone();
        next.request = natsu_core::mono::new_id();
        next.turn = turn;
        next.started = settings
            .turns
            .values()
            .filter_map(|v| v.started_at)
            .max()
            .unwrap_or(self.started);
        next.create = None;
        next.cwd = cwd.into();
        next.source = source.clone();
        next.target = Some(target.clone());
        next.destination = Some(self.cwd.clone());
        next.authorization = Some("native-choice".into());
        next.status = "authorized".into();
        next.access = settings.access;
        next.account = settings.account.id;
        next.fingerprint = app::fingerprint("return", &json!(target));
        next.save(db, None)?;
        Ok(next)
    }

    pub(crate) fn transfer(
        &self,
        db: &Database,
        control: Option<&ControlHost>,
        cancel: &AtomicBool,
    ) -> Result<u64, String> {
        if self.status != "authorized"
            || self.choice != Choice::Move
            || !matches!(
                self.authorization.as_deref(),
                Some("composer" | "native-choice")
            )
        {
            return Err("Missing user authorization".into());
        }
        require_active(cancel)?;
        let target = self.target.as_ref().ok_or("Missing target checkout")?;
        let cwd = self.destination().ok_or("Missing destination")?;
        let host = control.ok_or("Workspace reservations unavailable")?;
        let (session, settings) =
            session_settings(db, self.session, &self.project, &self.cwd, &self.source)?;
        if !writable(&settings)
            || settings.access != self.access
            || settings.account.id != self.account
            || session.provider != self.provider
            || settings.pending_provider_switch.is_some()
            || settings.handoff.is_some()
            || settings.turns.values().any(|info| {
                info.joined_turn.is_none() && info.started_at.is_some_and(|at| at > self.started)
            })
            || settings.new_worktree
            || settings.worktree_removed
        {
            return Err("Caller, pending provider switch or access mode prevents transfer".into());
        }
        if let Some(cp) = natsu_core::checkpoint::store() {
            cp.exclusive(|s| {
                s.verify_idle(&self.session.to_string(), &self.cwd)?;
                s.verify_idle(&self.session.to_string(), cwd)
            })?;
        }
        let _source = natsu_core::worktree_management::reserve_spawn(Path::new(&self.cwd))?;
        let _target = natsu_core::worktree_management::reserve_spawn(Path::new(cwd))?;
        let inventory = Inventory::read(Path::new(&self.project))?;
        if inventory
            .at(&self.cwd)
            .is_none_or(|t| t.id != self.source.id || t.branch != self.source.branch)
            || inventory.at(cwd) != Some(target)
            || target.id == self.source.id
            || !Path::new(cwd).is_dir()
        {
            return Err("The source or destination checkout changed or disappeared".into());
        }
        let store = locked(db)?;
        let key = store.persisted_session_id(self.session)?;
        let latest = store
            .agent_settings(self.session)?
            .ok_or("Session removed")?;
        if latest.revision != settings.revision
            || latest.access != self.access
            || latest.worktree_cwd != settings.worktree_cwd
            || latest.account.id != self.account
            || !writable(&latest)
            || latest.pending_provider_switch.is_some()
            || latest.handoff.is_some()
            || latest.new_worktree
            || latest.worktree_removed
            || store
                .ownership(self.session)?
                .is_none_or(|o| o.primary.id != self.source.id)
            || !store.sessions()?.iter().any(|s| {
                s.id == self.session
                    && !s.archived
                    && s.cwd == self.project
                    && s.provider == self.provider
                    && s.provider_id == session.provider_id
            })
        {
            return Err("Session changed during transfer".into());
        }
        let revision = host.with_idle_workspace(&key, &self.cwd, cwd, || {
            require_active(cancel)?;
            if inventory.changed() {
                return Err("Checkout metadata changed during transfer".into());
            }
            store.commit_workspace_move(
                self.session,
                &self.request,
                &self.turn,
                &serde_json::to_string(self).map_err(|e| e.to_string())?,
                target,
                cwd,
            )
        })?;
        drop(store);
        if let Some(id) = session.provider_id {
            natsu_core::provider::forget_session(
                natsu_core::provider::Kind::from_id(&self.provider),
                &id,
                &self.account,
                Path::new(&self.cwd),
            );
        }
        Ok(revision)
    }
}
