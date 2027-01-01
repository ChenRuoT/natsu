//! UI batches stay responsive while the shared JSON transcript is saved at a
//! bounded cadence. Delivery receipts and settled turns always flush immediately.
use super::*;
use std::time::Instant;

// Match the desktop's routine-save window. Accepted messages and settled turns
// still commit immediately, independently of this streaming debounce.
const SHARED_SAVE_INTERVAL: Duration = Duration::from_millis(650);

pub(super) struct PendingSave {
    from: Option<usize>,
    context_dirty: bool,
    last_flush: Instant,
    interval: Duration,
    context_owner: Option<(String, String)>,
}

impl PendingSave {
    pub(super) fn new(shared: bool, now: Instant) -> Self {
        Self {
            from: None,
            context_dirty: false,
            last_flush: now,
            interval: if shared {
                SHARED_SAVE_INTERVAL
            } else {
                Duration::ZERO
            },
            context_owner: None,
        }
    }

    pub(super) fn own_context(&mut self, provider: &str, account: &str) {
        self.context_owner = Some((provider.into(), account.into()));
    }

    pub(super) fn changed(&mut self, row: usize) {
        self.from = Some(self.from.map_or(row, |old| old.min(row)));
    }

    pub(super) fn context_changed(&mut self) {
        self.context_dirty = true;
    }

    pub(super) fn due(&self, boundary: bool, now: Instant) -> bool {
        (self.from.is_some() || self.context_dirty)
            && (boundary || now.saturating_duration_since(self.last_flush) >= self.interval)
    }

    pub(super) fn flush(
        &mut self,
        store: &Database,
        session: i64,
        transcript: &Transcript,
        context: &natsu_core::context::Usage,
        now: Instant,
    ) -> Result<(), String> {
        if self.from.is_none() && !self.context_dirty {
            return Ok(());
        }
        let mut store = locked(store)?;
        if let Some(from) = self.from {
            store.write_rows(session, from, &transcript.rows[from..])?;
            if let Some(report) = store.wal_report() {
                log::warn!("{report}");
            }
        }
        if self.context_dirty {
            let selected = if let Some((provider, account)) = &self.context_owner {
                store
                    .agent_settings(session)?
                    .is_some_and(|settings| settings.account.id == *account)
                    && store
                        .sessions()?
                        .iter()
                        .any(|current| current.id == session && current.provider == *provider)
            } else {
                true
            };
            if selected {
                store.save_context_usage(session, context)?;
            }
        }
        // Keep pending changes after a failed write so final cleanup retries.
        self.from = None;
        self.context_dirty = false;
        self.last_flush = now;
        Ok(())
    }

    pub(super) fn accept(
        &mut self,
        store: &Database,
        session: i64,
        from: usize,
        transcript: &Transcript,
        message: &str,
        now: Instant,
    ) -> Result<(), String> {
        let from = self.from.map_or(from, |old| old.min(from));
        locked(store)?.write_rows_with_message(
            session,
            from,
            &transcript.rows[from..],
            Some(message),
        )?;
        self.from = None;
        self.last_flush = now;
        Ok(())
    }
}

pub(super) fn save_turn_receipt(
    store: &Database,
    session: i64,
    turn: usize,
    info: natsu_core::agent::TurnInfo,
) -> Result<(), String> {
    save_turn_with_reply(store, session, turn, info, None)
}

pub(super) fn save_turn_with_reply(
    store: &Database,
    session: i64,
    turn: usize,
    info: natsu_core::agent::TurnInfo,
    reply: Option<&(usize, String)>,
) -> Result<(), String> {
    let store = locked(store)?;
    // The picker/composer may have changed during the run. Update only its
    // immutable turn receipts, using the latest settings revision.
    let mut settings = store.agent_settings(session)?.unwrap_or_default();
    settings.turns.insert(turn, info);
    if let Some((key, id)) = reply {
        // A delivered steer may put the final answer under a later prompt.
        settings.turns.entry(*key).or_default().reply_id = Some(id.clone());
    }
    store.save_agent_settings(session, &settings)?;
    if let Some((_, id)) = reply {
        store.record_unread_reply(session, id)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use natsu_core::follow_up::{Message, State};

    fn conversation() -> (Database, i64, Transcript) {
        let mut store = Store::open_natsu(std::path::Path::new(":memory:")).unwrap();
        let session = store.create("codex", "/project").unwrap();
        let mut transcript = Transcript::default();
        transcript.begin("user");
        transcript.append("Prompt");
        transcript.begin("assistant");
        store.write_rows(session.id, 0, &transcript.rows).unwrap();
        (Arc::new(Mutex::new(store)), session.id, transcript)
    }

    #[test]
    fn token_batches_coalesce_but_final_stop_flush_preserves_all_pending_rows() {
        let (store, id, mut transcript) = conversation();
        let now = Instant::now();
        let mut pending = PendingSave::new(true, now);
        for text in ["One ", "two ", "three"] {
            pending.changed(transcript.append(text));
        }
        assert!(!pending.due(false, now + Duration::from_millis(200)));
        assert!(!pending.due(false, now + Duration::from_millis(600)));
        assert!(pending.due(true, now + Duration::from_millis(200)));
        assert!(pending.due(false, now + SHARED_SAVE_INTERVAL));
        assert!(
            locked(&store).unwrap().load(id).unwrap().rows[1]
                .text
                .is_empty()
        );
        let stopped = transcript.begin("error");
        transcript.append("Stopped");
        pending.changed(stopped);
        pending
            .flush(&store, id, &transcript, &Default::default(), now)
            .unwrap();
        assert_eq!(
            locked(&store).unwrap().load(id).unwrap().rows,
            transcript.rows
        );
        assert!(!pending.due(true, now));
    }

    #[test]
    fn accepted_queue_message_flushes_prior_tokens_and_its_receipt_atomically() {
        let (store, id, mut transcript) = conversation();
        locked(&store)
            .unwrap()
            .save_follow_ups(
                id,
                &State {
                    revision: 1,
                    messages: vec![Message {
                        id: "queued".into(),
                        text: "Next".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            )
            .unwrap();
        let now = Instant::now();
        let mut pending = PendingSave::new(true, now);
        pending.changed(transcript.append("Still streaming"));
        let from = transcript.begin("user");
        transcript.append("Next");
        pending
            .accept(&store, id, from, &transcript, "queued", now)
            .unwrap();
        let store = locked(&store).unwrap();
        assert_eq!(store.load(id).unwrap().rows, transcript.rows);
        assert!(store.follow_ups(id).unwrap().messages.is_empty());
        assert_eq!(
            store
                .setting(&format!("mono-delivered:{id}:queued"))
                .unwrap(),
            Some("1".into())
        );
    }

    #[test]
    fn legacy_row_store_keeps_incremental_save_behavior() {
        let now = Instant::now();
        let mut pending = PendingSave::new(false, now);
        pending.changed(0);
        assert!(pending.due(false, now));
    }

    #[test]
    fn reply_receipts_ignore_history_empty_placeholders_and_tools_and_survive_reload() {
        let (store, id, mut transcript) = conversation();
        assert_eq!(super::super::settled_reply_turn(&transcript.rows, 0), None);
        transcript.append("Settled reply");
        assert_eq!(
            super::super::settled_reply_turn(&transcript.rows, 0),
            Some(1)
        );
        locked(&store)
            .unwrap()
            .write_rows(id, 0, &transcript.rows)
            .unwrap();
        save_turn_with_reply(
            &store,
            id,
            1,
            Default::default(),
            Some(&(1, "reply".into())),
        )
        .unwrap();
        let before = transcript.rows.len();
        transcript.begin("user");
        transcript.append("Again");
        transcript.begin("tool");
        transcript.append("Read");
        assert_eq!(
            super::super::settled_reply_turn(&transcript.rows, before),
            None
        );
        let db = locked(&store).unwrap();
        assert_eq!(db.unread_replies().unwrap()[&id], "reply");
        assert_eq!(
            db.load_history_with_turns(id).unwrap().1[&1]
                .reply_id
                .as_deref(),
            Some("reply")
        );
    }

    #[test]
    fn settled_turn_receipt_persists_without_a_view_and_keeps_newer_picker_settings() {
        let (store, id, transcript) = conversation();
        let mut settings = locked(&store).unwrap().agent_settings(id).unwrap().unwrap();
        settings.revision = 42;
        settings.model = Some("next-turn-model".into());
        locked(&store)
            .unwrap()
            .save_agent_settings(id, &settings)
            .unwrap();
        let started_at = transcript.rows[0].sent_at.unwrap();
        save_turn_receipt(
            &store,
            id,
            1,
            natsu_core::agent::TurnInfo {
                provider: "codex".into(),
                model: "Turn Model".into(),
                model_id: Some("turn-model".into()),
                provider_turn_id: Some("turn-id".into()),
                started_at: Some(started_at),
                duration_ms: 9000,
                duration_known: true,
                completed_at: Some(started_at + 9000),
                metrics: Some(natsu_core::agent::TurnMetrics {
                    output_tokens: 5,
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .unwrap();
        let store = locked(&store).unwrap();
        let saved = store.agent_settings(id).unwrap().unwrap();
        assert_eq!(saved.revision, 42);
        assert_eq!(saved.model.as_deref(), Some("next-turn-model"));
        assert_eq!(saved.turns[&1].model, "Turn Model");
        assert_eq!(saved.turns[&1].duration_ms, 9000);
        assert_eq!(saved.turns[&1].provider_turn_id.as_deref(), Some("turn-id"));
        assert_eq!(store.load(id).unwrap().rows, transcript.rows);
    }

    #[test]
    fn cancelled_initial_delivery_replays_accepted_rows_in_the_final_update() {
        let (store, id, history) = conversation();
        let mut summary = locked(&store).unwrap().sessions().unwrap().pop().unwrap();
        // Even a regression in cancellation must never launch a real provider.
        summary.provider = "invalid-test-provider".into();
        let (tx, rx) = async_channel::bounded(8);
        let (_control, controls) = std::sync::mpsc::channel();
        let (control, _requests) = natsu_core::control::ControlHost::start().unwrap();
        let cwd = std::env::temp_dir().to_string_lossy().into_owned();
        run_turn(
            TurnInput {
                summary,
                prompt: "Accepted before stopping".into(),
                settings: Settings {
                    worktree_cwd: Some(cwd.clone()),
                    ..Default::default()
                },
                control: Some(control.clone()),
            },
            controls,
            store.clone(),
            Arc::new(AtomicBool::new(true)),
            tx,
        );
        assert!(control.acquire_merge_lock(&cwd).is_ok());
        let result = rx.try_recv().unwrap();
        assert!(result.finished);
        assert_eq!(result.status, "Ready");
        assert_eq!(result.start, history.rows.len());
        assert_eq!(result.rows.len(), 2);
        assert_eq!(result.rows[0].text, "Accepted before stopping");
        assert_eq!(result.rows[1].role, "assistant");
        let mut visible = history.rows;
        visible.extend(result.rows);
        assert_eq!(visible, locked(&store).unwrap().load(id).unwrap().rows);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn checkout_turn_protects_the_actual_worktree_and_releases_on_provider_failure() {
        let (control, _requests) = natsu_core::control::ControlHost::start().unwrap();
        let cwd = std::env::temp_dir().to_string_lossy().into_owned();
        for (plan, access, writer) in [
            (false, natsu_core::agent::AccessMode::FullAccess, true),
            (true, natsu_core::agent::AccessMode::FullAccess, false),
            (false, natsu_core::agent::AccessMode::ReadOnly, false),
        ] {
            let (store, id, _) = conversation();
            let summary = locked(&store).unwrap().sessions().unwrap().pop().unwrap();
            let (tx, rx) = async_channel::bounded(8);
            let (_sender, controls) = std::sync::mpsc::channel();
            let mut resolved = false;
            run_turn_using(
                TurnInput {
                    summary,
                    prompt: "Check my changes".into(),
                    settings: Settings {
                        worktree_cwd: Some(cwd.clone()),
                        access,
                        plan,
                        ..Default::default()
                    },
                    control: Some(control.clone()),
                },
                controls,
                store.clone(),
                Arc::new(AtomicBool::new(false)),
                tx,
                |_| {
                    resolved = true;
                    let session = locked(&store).unwrap().persisted_session_id(id).unwrap();
                    // The same session cannot replace its own reservation while it drains.
                    assert!(control.authorize_turn(&session, &cwd, true).is_err());
                    assert_eq!(control.acquire_merge_lock(&cwd).is_err(), writer);
                    None
                },
            );
            assert!(resolved);
            assert!(
                std::iter::from_fn(|| rx.try_recv().ok())
                    .last()
                    .unwrap()
                    .finished
            );
            assert!(control.acquire_merge_lock(&cwd).is_ok());
        }
    }

    #[test]
    fn merge_in_progress_refuses_a_writer_before_accepting_the_message() {
        let (control, _requests) = natsu_core::control::ControlHost::start().unwrap();
        let cwd = std::env::temp_dir().to_string_lossy().into_owned();
        let _merge = control.acquire_merge_lock(&cwd).unwrap();
        let (store, id, history) = conversation();
        let summary = locked(&store).unwrap().sessions().unwrap().pop().unwrap();
        let (tx, rx) = async_channel::bounded(8);
        let (_sender, controls) = std::sync::mpsc::channel();
        run_turn_using(
            TurnInput {
                summary,
                prompt: "Pending write".into(),
                settings: Settings {
                    worktree_cwd: Some(cwd),
                    access: natsu_core::agent::AccessMode::FullAccess,
                    ..Default::default()
                },
                control: Some(control),
            },
            controls,
            store.clone(),
            Arc::new(AtomicBool::new(false)),
            tx,
            |_| panic!("A refused turn must never resolve or start a provider"),
        );
        let update = rx.try_recv().unwrap();
        assert!(update.finished && update.rows.is_empty());
        assert!(
            update.status.contains("merge into this checkout"),
            "{}",
            update.status
        );
        assert_eq!(locked(&store).unwrap().load(id).unwrap().rows, history.rows);
    }

    #[test]
    fn rejected_preflight_preserves_existing_history_without_a_provider_launch() {
        let (store, id, transcript) = conversation();
        let summary = locked(&store).unwrap().sessions().unwrap().pop().unwrap();
        let (tx, rx) = async_channel::bounded(2);
        let (_control, controls) = std::sync::mpsc::channel();
        run_turn(
            TurnInput {
                summary,
                prompt: "Unsent".into(),
                settings: Settings {
                    worktree_removed: true,
                    mono_message_id: Some("not-accepted".into()),
                    ..Default::default()
                },
                control: None,
            },
            controls,
            store.clone(),
            Arc::new(AtomicBool::new(false)),
            tx,
        );
        let result = rx.try_recv().unwrap();
        assert!(result.finished);
        assert!(result.status.contains("worktree"));
        assert!(result.rows.is_empty());
        assert!(
            result.delivered.is_none(),
            "Rejected messages must stay queued"
        );
        assert_eq!(
            locked(&store).unwrap().load(id).unwrap().rows,
            transcript.rows
        );
    }

    #[test]
    fn worktree_creation_follows_message_acceptance_and_reports_the_checkout_in_the_final_update() {
        let root = std::env::temp_dir().join(format!(
            "natsu-optimistic-worktree-{}",
            natsu_core::mono::new_id()
        ));
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        for args in [
            vec!["init", "-q"],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-qm",
                "Initial",
            ],
        ] {
            let result = std::process::Command::new("git")
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let mut summary = store.create("codex", repo.to_str().unwrap()).unwrap();
        summary.provider = "invalid-test-provider".into();
        let id = summary.id;
        let store = Arc::new(Mutex::new(store));
        let (tx, rx) = async_channel::bounded(8);
        let (_control, controls) = std::sync::mpsc::channel();
        // A merge into the original project must not block an independent new checkout.
        let (control, _requests) = natsu_core::control::ControlHost::start().unwrap();
        let _merge = control.acquire_merge_lock(&summary.cwd).unwrap();
        run_turn(
            TurnInput {
                summary,
                prompt: "Create the checkout".into(),
                settings: Settings {
                    new_worktree: true,
                    ..Default::default()
                },
                control: Some(control),
            },
            controls,
            store.clone(),
            Arc::new(AtomicBool::new(false)),
            tx,
        );
        let first = rx.try_recv().unwrap();
        assert!(!first.finished);
        assert_eq!(first.status, "Creating worktree…");
        assert_eq!(first.rows[0].text, "Create the checkout");
        assert!(first.worktree_cwd.is_none());
        let created = rx.try_recv().unwrap();
        let cwd = created.worktree_cwd.unwrap();
        assert!(std::path::Path::new(&cwd).is_dir());
        let finished = rx.try_recv().unwrap();
        assert!(finished.finished);
        assert_eq!(finished.worktree_cwd.as_deref(), Some(cwd.as_str()));
        let store = locked(&store).unwrap();
        let settings = store.agent_settings(id).unwrap().unwrap();
        assert!(!settings.new_worktree);
        assert_eq!(settings.worktree_cwd.as_deref(), Some(cwd.as_str()));
        assert_eq!(
            settings.turns[&1].execution_cwd.as_deref(),
            Some(cwd.as_str())
        );
        let rows = store.load(id).unwrap().rows;
        assert_eq!(
            rows.iter()
                .filter(|row| row.first && row.is_prompt())
                .count(),
            1
        );
        assert_eq!(rows[0].text, "Create the checkout");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mono_ambient_turn_succeeds_under_shared_swarm_and_formats_protected_checkouts() {
        let home =
            std::env::temp_dir().join(format!("natsu-mono-swarm-{}", natsu_core::mono::new_id()));
        let project = home.join("project");
        let second_project = home.join("second");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&second_project).unwrap();
        let home_cwd = home.to_string_lossy().into_owned();
        let project_cwd = project.to_string_lossy().into_owned();
        let second_cwd = second_project.to_string_lossy().into_owned();

        let (control, _requests) = natsu_core::control::ControlHost::start().unwrap();
        control
            .enable_with_label(
                "swarm-lead",
                &project_cwd,
                natsu_core::control::RunKind::Swarm,
                true,
                Some("Refactor UI"),
            )
            .unwrap();

        let protected = control.protected_checkouts();
        let guard_block = format_protected_checkouts(&protected);
        assert!(guard_block.contains("<swarm_protected_checkouts>"));
        assert!(guard_block.contains("Refactor UI"));
        assert!(guard_block.contains(&project_cwd));
        assert!(guard_block.contains("</swarm_protected_checkouts>"));
        assert!(format_protected_checkouts(&[]).is_empty());

        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let summary = store.create("claude", &home_cwd).unwrap();
        let store = Arc::new(Mutex::new(store));
        let (tx, rx) = async_channel::bounded(8);
        let (_sender, controls) = std::sync::mpsc::channel();
        let mut resolved = false;
        let mono_root = home.join(".mono");
        std::fs::create_dir_all(&mono_root).unwrap();
        let mono = natsu_core::mono::Mono {
            id: "mono-1".into(),
            name: "Natsu".into(),
            ..Default::default()
        };
        run_turn_using(
            TurnInput {
                summary,
                prompt: "How is the swarm doing?".into(),
                settings: Settings {
                    access: natsu_core::agent::AccessMode::FullAccess,
                    mono: Some(natsu_core::agent::MonoContext {
                        mono,
                        root: mono_root,
                        executable: std::env::current_exe().unwrap(),
                    }),
                    ..Default::default()
                },
                control: Some(control.clone()),
            },
            controls,
            store.clone(),
            Arc::new(AtomicBool::new(false)),
            tx,
            |_| {
                resolved = true;
                // While Mono is actively running in home, it must not block
                // starting a new shared-folder Swarm or merging in a project under home.
                control
                    .enable_with_label(
                        "swarm-lead-2",
                        &second_cwd,
                        natsu_core::control::RunKind::Swarm,
                        true,
                        Some("Second Swarm"),
                    )
                    .unwrap();
                let _merge = control.acquire_merge_lock(&project_cwd).unwrap();
                None
            },
        );
        assert!(
            resolved,
            "Mono turn should pass ambient checkout authorization"
        );
        assert!(
            std::iter::from_fn(|| rx.try_recv().ok())
                .last()
                .unwrap()
                .finished
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}
