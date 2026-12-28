//! Shell orchestration for the Kanban board: session launching, turn-completion
//! transitions, approval-blocked highlights, Auto-run scheduling, and session gathering.
use super::*;
use crate::kanban::{Event as KanbanEvent, KanbanBoardView, SessionStatus};
use natsu_core::kanban::{KanbanColumn, NewKanbanCard, select_auto_run_candidates};
use std::collections::{HashMap, HashSet};

impl Shell {
    pub(super) fn open_board(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_app_view(window, cx);
        self.ensure_kanban(window, cx);
        if let Some(kanban) = &self.kanban {
            let project = self.workspace.project.clone();
            kanban.update(cx, |board, cx| {
                board.set_project(project, cx);
                board.reload(cx);
            });
        }
        self.sync_kanban_statuses(cx);
        self.show_app_view(app_views::AppView::Board, window, cx);
    }

    pub(super) fn ensure_kanban(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.kanban.is_none() {
            let project = self.workspace.project.clone();
            let view = cx.new(|cx| KanbanBoardView::new(self.store.clone(), project, cx));
            self.app_view_events.push(cx.subscribe_in(
                &view,
                window,
                |this, _, event: &KanbanEvent, window, cx| match event {
                    KanbanEvent::Close => this.close_app_view(window, cx),
                    KanbanEvent::OpenSession(id) => this.open(*id, window, cx),
                    KanbanEvent::LaunchCard {
                        card_id,
                        board_id,
                        focus,
                    } => this.kanban_launch_card(
                        card_id.clone(),
                        board_id.clone(),
                        *focus,
                        Some(window),
                        cx,
                    ),
                    KanbanEvent::GatherActiveSessions { board_id } => {
                        this.kanban_gather_active_sessions(board_id.clone(), cx);
                    }
                    KanbanEvent::AutoRunChanged { board_id, enabled } => {
                        if *enabled {
                            this.kanban_schedule_auto_run(Some(board_id.clone()), cx);
                        }
                    }
                    KanbanEvent::CardCreated { board_id, column } => {
                        if *column == KanbanColumn::Todo {
                            this.kanban_schedule_auto_run(Some(board_id.clone()), cx);
                        }
                    }
                },
            ));
            self.kanban = Some(view);
        }
    }

    pub(super) fn sync_kanban_statuses(&mut self, cx: &mut Context<Self>) {
        let Some(kanban) = self.kanban.clone() else {
            return;
        };
        let cards = kanban.read(cx).cards().to_vec();
        let mut statuses = HashMap::new();
        let Ok(store) = locked(&self.store) else {
            return;
        };
        for card in &cards {
            let Some(session_id) = store.kanban_card_session(card) else {
                continue;
            };
            if let Some(view) = self.sessions.get(&session_id) {
                let session = view.read(cx);
                let running = session.responding();
                let needs_approval = session.needs_approval();
                let done =
                    !session.busy && self.unseen_finished.get(&session_id) == Some(&Outcome::Done);
                let (tool, _, _) = session.transcript.read(cx).live_turn(&session.summary.cwd);
                statuses.insert(
                    card.id.clone(),
                    SessionStatus {
                        session_id,
                        running,
                        needs_approval,
                        done,
                        activity: tool,
                        provider: Some(session.summary.provider.clone()),
                        worktree_cwd: session.settings.worktree_cwd.clone(),
                    },
                );
            } else if let Some(summary) = self.session_summaries.get(&session_id) {
                statuses.insert(
                    card.id.clone(),
                    SessionStatus {
                        session_id,
                        running: false,
                        needs_approval: false,
                        done: self.unseen_finished.get(&session_id) == Some(&Outcome::Done),
                        activity: None,
                        provider: Some(summary.provider.clone()),
                        worktree_cwd: self.session_worktrees.get(&session_id).cloned().flatten(),
                    },
                );
            }
        }
        drop(store);
        kanban.update(cx, |board, cx| board.set_session_statuses(statuses, cx));
    }

    /// Spawns or focuses the GPUI session linked to `card_id` when moved into
    /// `In progress`. Never spawns a duplicate session if the card already
    /// links to an existing session or is currently launching.
    pub(super) fn kanban_launch_card(
        &mut self,
        card_id: String,
        board_id: String,
        focus: bool,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if self.kanban_launching.contains(&card_id) {
            return;
        }
        let (card, existing_session, board_project) = {
            let Ok(store) = locked(&self.store) else {
                return;
            };
            let Ok(Some(card)) = store.get_kanban_card(&card_id) else {
                return;
            };
            let existing = store.kanban_card_session(&card).filter(|sid| {
                self.sessions.contains_key(sid) || self.session_summaries.contains_key(sid)
            });
            let board_project = store
                .get_kanban_board(&board_id)
                .ok()
                .flatten()
                .map(|b| b.project_path)
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| self.workspace.project.clone());
            (card, existing, board_project)
        };

        // Guardrail: never spawn a duplicate session for a card already linked to an active session.
        if let Some(session_id) = existing_session {
            if focus && let Some(window) = window {
                self.open(session_id, window, cx);
            }
            self.sync_kanban_statuses(cx);
            return;
        }

        let cwd = card
            .worktree_path
            .as_deref()
            .filter(|p| !p.is_empty() && std::path::Path::new(p).is_dir())
            .map(str::to_string)
            .unwrap_or(board_project);
        let prompt = card.effective_prompt();
        let title = card.title.clone();
        let worktree_cwd = card.worktree_path.clone();

        let choice = self.new_chat_choice(&cwd);
        let kind = choice.kind;
        let settings = natsu_core::agent::Settings {
            model: choice.model,
            effort: crate::conversation::preferred_effort(kind.id(), cx),
            access: self
                .workspace
                .preferences
                .default_access
                .as_deref()
                .map(natsu_core::agent::AccessMode::from_id)
                .unwrap_or_default(),
            account: crate::accounts::get(cx)
                .map(|accounts| accounts.read(cx).selected(kind, &cwd))
                .unwrap_or_default(),
            worktree_cwd: worktree_cwd.clone(),
            ..Default::default()
        };

        self.kanban_launching.insert(card_id.clone());
        let store = self.store.clone();
        let card_id_bg = card_id.clone();
        let work = cx.background_executor().spawn(async move {
            let store = locked(&store)?;
            let mut summary = store.create(kind.id(), &cwd)?;
            if !title.trim().is_empty() {
                summary.title = title.clone();
                store.title(summary.id, &title)?;
            }
            store.save_agent_settings(summary.id, &settings)?;
            let persisted = store.persisted_session_id(summary.id)?;
            store.move_kanban_card(&card_id_bg, KanbanColumn::InProgress, None)?;
            store.link_kanban_card_session(
                &card_id_bg,
                Some(&persisted),
                worktree_cwd.as_deref(),
            )?;
            Ok::<_, String>((summary, settings, prompt))
        });

        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.kanban_launching.remove(&card_id);
                match result {
                    Ok((summary, settings, prompt)) => {
                        let id = summary.id;
                        this.add(summary, cx);
                        this.kanban_running_sessions.insert(id);
                        if !prompt.is_empty() {
                            this.sessions[&id]
                                .update(cx, |view, cx| view.quick_submit(prompt, settings, cx));
                        }
                        if focus {
                            this.open(id, window, cx);
                        }
                        if let Some(kanban) = &this.kanban {
                            kanban.update(cx, |board, cx| board.reload(cx));
                        }
                        this.sync_kanban_statuses(cx);
                        this.persist(cx);
                    }
                    Err(error) => {
                        this.error = Some(error);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Reacts to session turn start, approval-needed, and turn completion events.
    pub(super) fn kanban_session_changed(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(view) = self.sessions.get(&id) else {
            return;
        };
        let session = view.read(cx);
        let responding = session.responding();
        let busy = session.busy;

        if responding {
            self.kanban_running_sessions.insert(id);
        } else if busy {
            // Explicit cancellation in progress: do not auto-move to Review.
            self.kanban_running_sessions.remove(&id);
        } else if self.kanban_running_sessions.remove(&id) {
            // Turn completed! Move any linked InProgress card(s) to Review.
            let mut moved_boards = HashSet::new();
            if let Ok(store) = locked(&self.store)
                && let Ok(persisted) = store.persisted_session_id(id)
                && let Ok(cards) = store.find_kanban_cards_by_session(&persisted)
            {
                for card in cards {
                    if card.column == KanbanColumn::InProgress
                        && store
                            .move_kanban_card(&card.id, KanbanColumn::Review, None)
                            .is_ok()
                    {
                        moved_boards.insert(card.board_id);
                    }
                }
            }
            if !moved_boards.is_empty() {
                if let Some(kanban) = &self.kanban {
                    kanban.update(cx, |board, cx| board.reload(cx));
                }
                for board_id in moved_boards {
                    self.kanban_schedule_auto_run(Some(board_id), cx);
                }
            }
        }

        if self.kanban.is_some() {
            self.sync_kanban_statuses(cx);
        }
    }

    /// Launches queued `To do` cards up to the board's `max_parallel` limit
    /// whenever Auto-run is enabled.
    pub(super) fn kanban_schedule_auto_run(
        &mut self,
        board_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let plans: Vec<(String, Vec<String>)> = {
            let Ok(store) = locked(&self.store) else {
                return;
            };
            let boards = if let Some(id) = board_id {
                store
                    .get_kanban_board(&id)
                    .ok()
                    .flatten()
                    .into_iter()
                    .collect()
            } else {
                store.list_kanban_boards(None).unwrap_or_default()
            };
            boards
                .into_iter()
                .filter(|b| b.auto_run)
                .filter_map(|board| {
                    let cards = store.list_kanban_cards(&board.id).ok()?;
                    let in_progress_count = cards
                        .iter()
                        .filter(|c| c.column == KanbanColumn::InProgress)
                        .count();
                    let launching_todo_count = cards
                        .iter()
                        .filter(|c| {
                            c.column == KanbanColumn::Todo && self.kanban_launching.contains(&c.id)
                        })
                        .count();
                    let filtered_cards: Vec<_> = cards
                        .into_iter()
                        .filter(|c| !self.kanban_launching.contains(&c.id))
                        .collect();
                    let candidates = select_auto_run_candidates(
                        &board,
                        &filtered_cards,
                        in_progress_count + launching_todo_count,
                    );
                    (!candidates.is_empty()).then_some((board.id, candidates))
                })
                .collect()
        };

        for (board_id, card_ids) in plans {
            for card_id in card_ids {
                self.kanban_launch_card(card_id, board_id.clone(), false, None, cx);
            }
        }
    }

    /// Links already-running or open GPUI sessions onto the board as `In progress`
    /// cards without restarting them or sending new prompts.
    pub(super) fn kanban_gather_active_sessions(
        &mut self,
        board_id: String,
        cx: &mut Context<Self>,
    ) {
        let mut active_ids: Vec<i64> = Vec::new();
        for &id in &self.workspace.tabs {
            if !active_ids.contains(&id) {
                active_ids.push(id);
            }
        }
        for (&id, view) in &self.sessions {
            if view.read(cx).responding() && !active_ids.contains(&id) {
                active_ids.push(id);
            }
        }

        let mut gathered_running = Vec::new();
        {
            let Ok(store) = locked(&self.store) else {
                return;
            };
            let existing_cards = store.list_kanban_cards(&board_id).unwrap_or_default();
            let linked_sessions: HashSet<i64> = existing_cards
                .iter()
                .filter_map(|c| store.kanban_card_session(c))
                .collect();

            for id in active_ids {
                if self.orchestration_worker(id) || linked_sessions.contains(&id) {
                    continue;
                }
                let Some(view) = self.sessions.get(&id) else {
                    continue;
                };
                let session = view.read(cx);
                if session.summary.archived {
                    continue;
                }
                let Ok(persisted) = store.persisted_session_id(id) else {
                    continue;
                };
                let title = session.display_title();
                let worktree_path = session.settings.worktree_cwd.clone();
                if store
                    .create_kanban_card(&NewKanbanCard {
                        board_id: board_id.clone(),
                        title,
                        prompt: String::new(),
                        column: KanbanColumn::InProgress,
                        session_id: Some(persisted),
                        worktree_path,
                        issue_url: session.summary.work_item.as_ref().map(|w| w.url.clone()),
                    })
                    .is_ok()
                    && session.responding()
                {
                    gathered_running.push(id);
                }
            }
        }

        for id in gathered_running {
            self.kanban_running_sessions.insert(id);
        }
        if let Some(kanban) = &self.kanban {
            kanban.update(cx, |board, cx| board.reload(cx));
        }
        self.sync_kanban_statuses(cx);
    }

    /// Creates a `To do` Kanban card imported from a GPUI Inbox issue/PR.
    pub(super) fn add_inbox_item_to_board(
        &mut self,
        item: natsu_core::inbox::Item,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        let project = if item.project_path.is_empty() {
            self.workspace.project.clone()
        } else {
            item.project_path.clone()
        };
        let board_id = {
            let Ok(store) = locked(&self.store) else {
                return;
            };
            let Ok(board) = store.ensure_default_kanban_board(&project) else {
                return;
            };
            let title = format!("{} · {}", item.reference(), item.title);
            if let Err(err) = store.create_kanban_card(&NewKanbanCard {
                board_id: board.id.clone(),
                title,
                prompt,
                column: KanbanColumn::Todo,
                session_id: None,
                worktree_path: None,
                issue_url: (!item.url.is_empty()).then_some(item.url),
            }) {
                self.error = Some(err);
                cx.notify();
                return;
            }
            board.id
        };
        if let Some(kanban) = &self.kanban {
            kanban.update(cx, |board, cx| board.reload(cx));
            self.sync_kanban_statuses(cx);
        }
        self.kanban_schedule_auto_run(Some(board_id), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use natsu_core::kanban::{KanbanColumn, NewKanbanCard};

    #[gpui::test]
    fn kanban_board_launches_once_tracks_approval_and_moves_to_review_on_turn_end(
        cx: &mut TestAppContext,
    ) {
        let (window, existing_session, initial_session) = crate::shell::tests::window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);

        let (board_id, card_id, approval_card_id) = window
            .update(visual, |shell, w, cx| {
                shell.open_board(w, cx);
                let kanban = shell.kanban.clone().expect("kanban view created");
                let board_id = kanban.read(cx).active_board_id().expect("default board");
                let store = locked(&shell.store).unwrap();
                let card = store
                    .create_kanban_card(&NewKanbanCard {
                        board_id: board_id.clone(),
                        title: "Fix cache race".into(),
                        prompt: "Reproduce and fix the cache race".into(),
                        column: KanbanColumn::Todo,
                        ..Default::default()
                    })
                    .unwrap();
                let persisted_existing = store.persisted_session_id(existing_session).unwrap();
                let approval_card = store
                    .create_kanban_card(&NewKanbanCard {
                        board_id: board_id.clone(),
                        title: "Needs review".into(),
                        prompt: "Run migration".into(),
                        column: KanbanColumn::InProgress,
                        session_id: Some(persisted_existing),
                        ..Default::default()
                    })
                    .unwrap();
                drop(store);
                kanban.update(cx, |b, cx| b.reload(cx));
                (board_id, card.id, approval_card.id)
            })
            .unwrap();
        visual.run_until_parked();

        // Moving the card into In progress spawns a linked session, sends its prompt,
        // and when that turn finishes, automatically transitions the card to Review.
        window
            .update(visual, |shell, _, cx| {
                let kanban = shell.kanban.clone().unwrap();
                kanban.update(cx, |b, cx| {
                    b.move_card(&card_id, KanbanColumn::InProgress, false, cx);
                });
            })
            .unwrap();
        visual.run_until_parked();

        window
            .read_with(visual, |shell, _| {
                let store = locked(&shell.store).unwrap();
                let card = store.get_kanban_card(&card_id).unwrap().unwrap();
                let sid = store
                    .kanban_card_session(&card)
                    .expect("card linked to spawned session");
                assert_ne!(sid, initial_session);
                assert_ne!(sid, existing_session);
                assert!(matches!(
                    card.column,
                    KanbanColumn::InProgress | KanbanColumn::Review
                ));
            })
            .unwrap();

        // Calling launch again must NOT spawn a duplicate session.
        let session_count_before = window
            .read_with(visual, |shell, _| shell.sessions.len())
            .unwrap();
        window
            .update(visual, |shell, w, cx| {
                shell.kanban_launch_card(card_id.clone(), board_id.clone(), false, Some(w), cx);
            })
            .unwrap();
        visual.run_until_parked();
        window
            .read_with(visual, |shell, _| {
                assert_eq!(shell.sessions.len(), session_count_before);
            })
            .unwrap();

        // Simulate running + approval-needed on the linked InProgress card.
        window
            .update(visual, |shell, _, cx| {
                shell.sessions[&existing_session].update(cx, |session, cx| {
                    session.busy = true;
                    session.push_test_approval("req-1", "Approve bash command?", cx);
                    cx.emit(crate::conversation::SessionChanged);
                });
            })
            .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        assert!(
            visual
                .debug_bounds(Box::leak(
                    format!("kanban-card-blocked-{approval_card_id}").into_boxed_str()
                ))
                .is_some(),
            "blocked card should show approval highlight badge"
        );

        // Simulate turn completion -> card automatically moves from In progress to Review.
        window
            .update(visual, |shell, _, cx| {
                shell.sessions[&existing_session].update(cx, |session, cx| {
                    session.busy = false;
                    cx.emit(crate::conversation::SessionChanged);
                });
            })
            .unwrap();
        visual.run_until_parked();

        window
            .read_with(visual, |shell, _| {
                let card = locked(&shell.store)
                    .unwrap()
                    .get_kanban_card(&approval_card_id)
                    .unwrap()
                    .unwrap();
                assert_eq!(card.column, KanbanColumn::Review);
            })
            .unwrap();
    }

    #[gpui::test]
    fn keyboard_column_moves_shift_selected_card_across_columns(cx: &mut TestAppContext) {
        let (window, existing_session, _) = crate::shell::tests::window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);

        let card_id = window
            .update(visual, |shell, w, cx| {
                shell.open_board(w, cx);
                let kanban = shell.kanban.clone().unwrap();
                let board_id = kanban.read(cx).active_board_id().unwrap();
                let store = locked(&shell.store).unwrap();
                let persisted = store.persisted_session_id(existing_session).unwrap();
                let card = store
                    .create_kanban_card(&NewKanbanCard {
                        board_id,
                        title: "Keyboard card".into(),
                        prompt: "Move me with keys".into(),
                        column: KanbanColumn::Todo,
                        session_id: Some(persisted),
                        ..Default::default()
                    })
                    .unwrap();
                drop(store);
                kanban.update(cx, |b, cx| {
                    b.reload(cx);
                    b.select_card(Some(card.id.clone()), cx);
                });
                card.id
            })
            .unwrap();
        visual.run_until_parked();

        // Press `]` to move from To do -> In progress, then Review, then `[` back to In progress.
        visual.simulate_keystrokes("]");
        visual.run_until_parked();
        window
            .read_with(visual, |shell, _| {
                assert_eq!(
                    locked(&shell.store)
                        .unwrap()
                        .get_kanban_card(&card_id)
                        .unwrap()
                        .unwrap()
                        .column,
                    KanbanColumn::InProgress
                );
            })
            .unwrap();

        visual.simulate_keystrokes("]");
        visual.run_until_parked();
        window
            .read_with(visual, |shell, _| {
                assert_eq!(
                    locked(&shell.store)
                        .unwrap()
                        .get_kanban_card(&card_id)
                        .unwrap()
                        .unwrap()
                        .column,
                    KanbanColumn::Review
                );
            })
            .unwrap();

        visual.simulate_keystrokes("[");
        visual.run_until_parked();
        window
            .read_with(visual, |shell, _| {
                assert_eq!(
                    locked(&shell.store)
                        .unwrap()
                        .get_kanban_card(&card_id)
                        .unwrap()
                        .unwrap()
                        .column,
                    KanbanColumn::InProgress
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn auto_run_respects_concurrency_cap_and_pauses_when_toggled_off(cx: &mut TestAppContext) {
        let (window, s1, s2) = crate::shell::tests::window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);

        let (board_id, active1, queued1, queued2) = window
            .update(visual, |shell, w, cx| {
                shell.open_board(w, cx);
                let kanban = shell.kanban.clone().unwrap();
                let board_id = kanban.read(cx).active_board_id().unwrap();
                let store = locked(&shell.store).unwrap();
                store
                    .update_kanban_board_settings(&board_id, None, Some(false), Some(2))
                    .unwrap();
                let p1 = store.persisted_session_id(s1).unwrap();
                let p2 = store.persisted_session_id(s2).unwrap();
                // Two cards already occupy the 2 In progress slots.
                let active1 = store
                    .create_kanban_card(&NewKanbanCard {
                        board_id: board_id.clone(),
                        title: "Running 1".into(),
                        column: KanbanColumn::InProgress,
                        session_id: Some(p1),
                        ..Default::default()
                    })
                    .unwrap()
                    .id;
                let _active2 = store
                    .create_kanban_card(&NewKanbanCard {
                        board_id: board_id.clone(),
                        title: "Running 2".into(),
                        column: KanbanColumn::InProgress,
                        session_id: Some(p2),
                        ..Default::default()
                    })
                    .unwrap()
                    .id;
                let queued1 = store
                    .create_kanban_card(&NewKanbanCard {
                        board_id: board_id.clone(),
                        title: "Queued 1".into(),
                        prompt: "Do queued 1".into(),
                        column: KanbanColumn::Todo,
                        ..Default::default()
                    })
                    .unwrap()
                    .id;
                let queued2 = store
                    .create_kanban_card(&NewKanbanCard {
                        board_id: board_id.clone(),
                        title: "Queued 2".into(),
                        prompt: "Do queued 2".into(),
                        column: KanbanColumn::Todo,
                        ..Default::default()
                    })
                    .unwrap()
                    .id;
                drop(store);
                shell.sessions[&s1].update(cx, |s, _| s.busy = true);
                shell.sessions[&s2].update(cx, |s, _| s.busy = true);
                shell.kanban_running_sessions.insert(s1);
                shell.kanban_running_sessions.insert(s2);
                kanban.update(cx, |b, cx| b.reload(cx));
                (board_id, active1, queued1, queued2)
            })
            .unwrap();
        visual.run_until_parked();

        // Enable Auto-run with max_parallel = 2 while 2 slots are full -> neither queued card starts.
        window
            .update(visual, |shell, _, cx| {
                let kanban = shell.kanban.clone().unwrap();
                kanban.update(cx, |b, cx| b.toggle_auto_run(cx));
            })
            .unwrap();
        visual.run_until_parked();

        window
            .read_with(visual, |shell, _| {
                let store = locked(&shell.store).unwrap();
                assert_eq!(
                    store.get_kanban_card(&queued1).unwrap().unwrap().column,
                    KanbanColumn::Todo
                );
                assert_eq!(
                    store.get_kanban_card(&queued2).unwrap().unwrap().column,
                    KanbanColumn::Todo
                );
            })
            .unwrap();

        // Toggle Auto-run OFF, then finish s1 -> active1 moves to Review, and queued cards stay paused in To do.
        window
            .update(visual, |shell, _, cx| {
                let kanban = shell.kanban.clone().unwrap();
                kanban.update(cx, |b, cx| b.toggle_auto_run(cx));
                shell.sessions[&s1].update(cx, |session, cx| {
                    session.busy = false;
                    cx.emit(crate::conversation::SessionChanged);
                });
            })
            .unwrap();
        visual.run_until_parked();

        window
            .read_with(visual, |shell, _| {
                let store = locked(&shell.store).unwrap();
                assert_eq!(
                    store.get_kanban_card(&active1).unwrap().unwrap().column,
                    KanbanColumn::Review
                );
                assert_eq!(
                    store.get_kanban_card(&queued1).unwrap().unwrap().column,
                    KanbanColumn::Todo
                );
                assert_eq!(
                    store.get_kanban_card(&queued2).unwrap().unwrap().column,
                    KanbanColumn::Todo
                );
                assert!(!store.get_kanban_board(&board_id).unwrap().unwrap().auto_run);
            })
            .unwrap();

        // Re-enable Auto-run with 1 free slot (active2 still running) -> queued1 launches and gets a session!
        window
            .update(visual, |shell, _, cx| {
                let kanban = shell.kanban.clone().unwrap();
                kanban.update(cx, |b, cx| b.toggle_auto_run(cx));
            })
            .unwrap();
        visual.run_until_parked();

        window
            .read_with(visual, |shell, _| {
                let store = locked(&shell.store).unwrap();
                let q1 = store.get_kanban_card(&queued1).unwrap().unwrap();
                assert!(store.kanban_card_session(&q1).is_some());
                assert_ne!(q1.column, KanbanColumn::Todo);
            })
            .unwrap();
    }

    #[gpui::test]
    fn gather_active_sessions_links_without_restarting_or_duplicating(cx: &mut TestAppContext) {
        let (window, first_session, second_session) = crate::shell::tests::window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);

        let board_id = window
            .update(visual, |shell, w, cx| {
                shell.open_board(w, cx);
                let kanban = shell.kanban.clone().unwrap();
                let board_id = kanban.read(cx).active_board_id().unwrap();
                let before = shell.sessions.len();
                shell.kanban_gather_active_sessions(board_id.clone(), cx);
                assert_eq!(shell.sessions.len(), before);
                // Gathering a second time does not duplicate cards.
                shell.kanban_gather_active_sessions(board_id.clone(), cx);
                board_id
            })
            .unwrap();
        visual.run_until_parked();

        window
            .read_with(visual, |shell, _| {
                let store = locked(&shell.store).unwrap();
                let cards = store.list_kanban_cards(&board_id).unwrap();
                assert_eq!(cards.len(), 2);
                assert!(cards.iter().all(|c| c.column == KanbanColumn::InProgress));
                let linked: HashSet<i64> = cards
                    .iter()
                    .filter_map(|c| store.kanban_card_session(c))
                    .collect();
                assert!(linked.contains(&first_session));
                assert!(linked.contains(&second_session));
            })
            .unwrap();
    }
}
