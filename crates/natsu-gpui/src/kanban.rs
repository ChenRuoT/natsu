//! Four-column GPUI Kanban board linked to agent sessions.
use crate::{
    input::Input,
    runtime::{Database, locked},
    theme::*,
};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, rgb,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::kanban::{
    KanbanBoard, KanbanCard, KanbanColumn, MAX_MAX_PARALLEL, MIN_MAX_PARALLEL, NewKanbanCard,
};
use std::collections::HashMap;

const EMERALD: u32 = 0x34d399;

/// Live status of the GPUI session linked to a Kanban card.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SessionStatus {
    pub session_id: i64,
    pub running: bool,
    pub needs_approval: bool,
    pub done: bool,
    pub activity: Option<String>,
    pub provider: Option<String>,
    pub worktree_cwd: Option<String>,
}

/// Events emitted by [`KanbanBoardView`] to [`crate::shell::Shell`].
pub(crate) enum Event {
    Close,
    OpenSession(i64),
    LaunchCard {
        card_id: String,
        board_id: String,
        focus: bool,
    },
    GatherActiveSessions {
        board_id: String,
    },
    AutoRunChanged {
        board_id: String,
        enabled: bool,
    },
    CardCreated {
        board_id: String,
        column: KanbanColumn,
    },
}

#[derive(Clone)]
struct DragCard {
    card_id: String,
    title: String,
}

impl Render for DragCard {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1p5()
            .rounded_md()
            .bg(floating_fill())
            .border_1()
            .border_color(accent_color().opacity(0.6))
            .text_size(px(12.))
            .text_color(content(0.95))
            .max_w(px(220.))
            .truncate()
            .child(self.title.clone())
    }
}

struct CardEditor {
    editing_id: Option<String>,
    column: KanbanColumn,
    title: Entity<Input>,
    prompt: Entity<Input>,
    worktree_path: Entity<Input>,
    issue_url: Entity<Input>,
    error: Option<SharedString>,
}

pub(crate) struct KanbanBoardView {
    store: Database,
    project_path: String,
    boards: Vec<KanbanBoard>,
    active_board_id: Option<String>,
    cards: Vec<KanbanCard>,
    selected_card: Option<String>,
    session_statuses: HashMap<String, SessionStatus>,
    editor: Option<CardEditor>,
    error: Option<SharedString>,
    focus: FocusHandle,
}

impl EventEmitter<Event> for KanbanBoardView {}

impl Focusable for KanbanBoardView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl KanbanBoardView {
    pub(crate) fn new(store: Database, project_path: String, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            store,
            project_path,
            boards: Vec::new(),
            active_board_id: None,
            cards: Vec::new(),
            selected_card: None,
            session_statuses: HashMap::new(),
            editor: None,
            error: None,
            focus: cx.focus_handle(),
        };
        view.reload(cx);
        view
    }

    pub(crate) fn set_project(&mut self, project_path: String, cx: &mut Context<Self>) {
        if self.project_path == project_path && self.active_board_id.is_some() {
            return;
        }
        self.project_path = project_path;
        self.active_board_id = None;
        self.selected_card = None;
        self.reload(cx);
    }

    pub(crate) fn active_board(&self) -> Option<&KanbanBoard> {
        self.active_board_id
            .as_deref()
            .and_then(|id| self.boards.iter().find(|b| b.id == id))
            .or_else(|| self.boards.first())
    }

    pub(crate) fn active_board_id(&self) -> Option<String> {
        self.active_board().map(|b| b.id.clone())
    }

    pub(crate) fn cards(&self) -> &[KanbanCard] {
        &self.cards
    }

    #[cfg(test)]
    pub(crate) fn select_card(&mut self, card_id: Option<String>, cx: &mut Context<Self>) {
        self.selected_card = card_id;
        cx.notify();
    }

    pub(crate) fn set_session_statuses(
        &mut self,
        statuses: HashMap<String, SessionStatus>,
        cx: &mut Context<Self>,
    ) {
        if self.session_statuses != statuses {
            self.session_statuses = statuses;
            cx.notify();
        }
    }

    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        let result = (|| -> Result<(Vec<KanbanBoard>, String, Vec<KanbanCard>), String> {
            let store = locked(&self.store)?;
            let default_board = store.ensure_default_kanban_board(&self.project_path)?;
            let boards = store.list_kanban_boards(Some(&self.project_path))?;
            let active_id = self
                .active_board_id
                .clone()
                .filter(|id| boards.iter().any(|b| &b.id == id))
                .unwrap_or(default_board.id);
            let cards = store.list_kanban_cards(&active_id)?;
            Ok((boards, active_id, cards))
        })();

        match result {
            Ok((boards, active_id, cards)) => {
                self.boards = boards;
                self.active_board_id = Some(active_id);
                if let Some(selected) = &self.selected_card
                    && !cards.iter().any(|c| &c.id == selected)
                {
                    self.selected_card = None;
                }
                self.cards = cards;
                self.error = None;
            }
            Err(err) => {
                self.error = Some(err.into());
            }
        }
        cx.notify();
    }

    pub(crate) fn move_card(
        &mut self,
        card_id: &str,
        target: KanbanColumn,
        focus_if_launched: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(existing) = self.cards.iter().find(|c| c.id == card_id).cloned() else {
            return;
        };
        if existing.column == target {
            if target == KanbanColumn::InProgress && focus_if_launched {
                cx.emit(Event::LaunchCard {
                    card_id: existing.id,
                    board_id: existing.board_id,
                    focus: true,
                });
            }
            return;
        }
        let updated = match locked(&self.store)
            .and_then(|store| store.move_kanban_card(card_id, target, None))
        {
            Ok(card) => card,
            Err(err) => {
                self.error = Some(err.into());
                cx.notify();
                return;
            }
        };
        let board_id = updated.board_id.clone();
        self.reload(cx);
        self.selected_card = Some(updated.id.clone());
        if target == KanbanColumn::InProgress {
            cx.emit(Event::LaunchCard {
                card_id: updated.id,
                board_id,
                focus: focus_if_launched,
            });
        }
    }

    pub(crate) fn toggle_auto_run(&mut self, cx: &mut Context<Self>) {
        let Some(board) = self.active_board().cloned() else {
            return;
        };
        let next = !board.auto_run;
        match locked(&self.store)
            .and_then(|store| store.update_kanban_board_settings(&board.id, None, Some(next), None))
        {
            Ok(_) => {
                self.reload(cx);
                cx.emit(Event::AutoRunChanged {
                    board_id: board.id,
                    enabled: next,
                });
            }
            Err(err) => {
                self.error = Some(err.into());
                cx.notify();
            }
        }
    }

    pub(crate) fn adjust_max_parallel(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(board) = self.active_board().cloned() else {
            return;
        };
        let next = (board.max_parallel as i32 + delta)
            .clamp(MIN_MAX_PARALLEL as i32, MAX_MAX_PARALLEL as i32) as u32;
        if next == board.max_parallel {
            return;
        }
        match locked(&self.store)
            .and_then(|store| store.update_kanban_board_settings(&board.id, None, None, Some(next)))
        {
            Ok(updated) => {
                self.reload(cx);
                if updated.auto_run {
                    cx.emit(Event::AutoRunChanged {
                        board_id: updated.id,
                        enabled: true,
                    });
                }
            }
            Err(err) => {
                self.error = Some(err.into());
                cx.notify();
            }
        }
    }

    fn delete_card(&mut self, card_id: &str, cx: &mut Context<Self>) {
        if let Err(err) = locked(&self.store).and_then(|store| store.delete_kanban_card(card_id)) {
            self.error = Some(err.into());
            cx.notify();
            return;
        }
        if self.selected_card.as_deref() == Some(card_id) {
            self.selected_card = None;
        }
        self.reload(cx);
    }

    fn open_new_card_editor(
        &mut self,
        column: KanbanColumn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title =
            cx.new(|cx| Input::field(tr("Card title"), tr("Fix login timeout"), content(0.3), cx));
        let prompt = cx.new(|cx| {
            Input::multiline_field(
                tr("Agent prompt"),
                tr("Describe the task for the agent…"),
                cx,
            )
        });
        let worktree_path = cx.new(|cx| {
            Input::field(
                tr("Worktree path (optional)"),
                tr("Leave blank to use project folder"),
                content(0.3),
                cx,
            )
        });
        let issue_url = cx.new(|cx| {
            Input::field(
                tr("Issue URL (optional)"),
                "https://github.com/org/repo/issues/1",
                content(0.3),
                cx,
            )
        });
        window.focus(&title.focus_handle(cx), cx);
        self.editor = Some(CardEditor {
            editing_id: None,
            column,
            title,
            prompt,
            worktree_path,
            issue_url,
            error: None,
        });
        cx.notify();
    }

    fn open_edit_card_editor(
        &mut self,
        card: &KanbanCard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title_text = card.title.clone();
        let prompt_text = card.prompt.clone();
        let worktree_text = card.worktree_path.clone().unwrap_or_default();
        let issue_text = card.issue_url.clone().unwrap_or_default();

        let title = cx.new(|cx| {
            let mut input =
                Input::field(tr("Card title"), tr("Fix login timeout"), content(0.3), cx);
            input.set_text(title_text, cx);
            input
        });
        let prompt = cx.new(|cx| {
            let mut input = Input::multiline_field(
                tr("Agent prompt"),
                tr("Describe the task for the agent…"),
                cx,
            );
            input.set_text(prompt_text, cx);
            input
        });
        let worktree_path = cx.new(|cx| {
            let mut input = Input::field(
                tr("Worktree path (optional)"),
                tr("Leave blank to use project folder"),
                content(0.3),
                cx,
            );
            input.set_text(worktree_text, cx);
            input
        });
        let issue_url = cx.new(|cx| {
            let mut input = Input::field(
                tr("Issue URL (optional)"),
                "https://github.com/org/repo/issues/1",
                content(0.3),
                cx,
            );
            input.set_text(issue_text, cx);
            input
        });
        window.focus(&title.focus_handle(cx), cx);
        self.editor = Some(CardEditor {
            editing_id: Some(card.id.clone()),
            column: card.column,
            title,
            prompt,
            worktree_path,
            issue_url,
            error: None,
        });
        cx.notify();
    }

    fn save_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(board_id) = self.active_board_id() else {
            return;
        };
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let title = editor.title.read(cx).content.trim().to_owned();
        if title.is_empty() {
            if let Some(editor) = self.editor.as_mut() {
                editor.error = Some(tr("Enter a card title").into());
            }
            cx.notify();
            return;
        }
        let prompt = editor.prompt.read(cx).content.to_string();
        let worktree = {
            let raw = editor.worktree_path.read(cx).content.trim().to_owned();
            (!raw.is_empty()).then_some(raw)
        };
        let issue = {
            let raw = editor.issue_url.read(cx).content.trim().to_owned();
            (!raw.is_empty()).then_some(raw)
        };
        let editing_id = editor.editing_id.clone();
        let column = editor.column;

        let saved = if let Some(card_id) = editing_id {
            locked(&self.store).and_then(|store| {
                store.update_kanban_card(
                    &card_id,
                    &title,
                    &prompt,
                    worktree.as_deref(),
                    issue.as_deref(),
                )
            })
        } else {
            locked(&self.store).and_then(|store| {
                store.create_kanban_card(&NewKanbanCard {
                    board_id: board_id.clone(),
                    title,
                    prompt,
                    column,
                    session_id: None,
                    worktree_path: worktree,
                    issue_url: issue,
                })
            })
        };

        match saved {
            Ok(card) => {
                let is_new = self.editor.as_ref().is_some_and(|e| e.editing_id.is_none());
                self.editor = None;
                self.selected_card = Some(card.id.clone());
                self.reload(cx);
                window.focus(&self.focus, cx);
                if is_new {
                    if card.column == KanbanColumn::InProgress {
                        cx.emit(Event::LaunchCard {
                            card_id: card.id,
                            board_id,
                            focus: false,
                        });
                    } else {
                        cx.emit(Event::CardCreated {
                            board_id,
                            column: card.column,
                        });
                    }
                }
            }
            Err(err) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = Some(err.into());
                }
                cx.notify();
            }
        }
    }

    fn cards_in_column(&self, column: KanbanColumn) -> Vec<&KanbanCard> {
        self.cards.iter().filter(|c| c.column == column).collect()
    }

    fn move_selected_column(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(selected_id) = self.selected_card.clone() else {
            return;
        };
        let Some(card) = self.cards.iter().find(|c| c.id == selected_id) else {
            return;
        };
        let target = if delta < 0 {
            card.column.prev()
        } else {
            card.column.next()
        };
        if let Some(target) = target {
            self.move_card(&selected_id, target, false, cx);
        }
    }

    fn navigate_selection(&mut self, vertical: i32, horizontal: i32, cx: &mut Context<Self>) {
        if self.cards.is_empty() {
            return;
        }
        let current = self
            .selected_card
            .as_deref()
            .and_then(|id| self.cards.iter().find(|c| c.id == id));
        let Some(card) = current else {
            self.selected_card = self.cards.first().map(|c| c.id.clone());
            cx.notify();
            return;
        };
        if horizontal != 0 {
            let mut col = card.column;
            while let Some(next_col) = if horizontal < 0 {
                col.prev()
            } else {
                col.next()
            } {
                let col_cards = self.cards_in_column(next_col);
                if let Some(first) = col_cards.first() {
                    self.selected_card = Some(first.id.clone());
                    cx.notify();
                    return;
                }
                col = next_col;
            }
            return;
        }
        if vertical != 0 {
            let col_cards = self.cards_in_column(card.column);
            if let Some(ix) = col_cards.iter().position(|c| c.id == card.id) {
                let next_ix = if vertical < 0 {
                    ix.saturating_sub(1)
                } else {
                    (ix + 1).min(col_cards.len().saturating_sub(1))
                };
                self.selected_card = Some(col_cards[next_ix].id.clone());
                cx.notify();
            }
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.is_some() {
            if event.keystroke.key == "escape" {
                self.editor = None;
                window.focus(&self.focus, cx);
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        let key = event.keystroke.key.as_str();
        let shift = event.keystroke.modifiers.shift;
        match key {
            "[" => {
                self.move_selected_column(-1, cx);
                cx.stop_propagation();
            }
            "]" => {
                self.move_selected_column(1, cx);
                cx.stop_propagation();
            }
            "left" if shift => {
                self.move_selected_column(-1, cx);
                cx.stop_propagation();
            }
            "right" if shift => {
                self.move_selected_column(1, cx);
                cx.stop_propagation();
            }
            "left" => {
                self.navigate_selection(0, -1, cx);
                cx.stop_propagation();
            }
            "right" => {
                self.navigate_selection(0, 1, cx);
                cx.stop_propagation();
            }
            "up" => {
                self.navigate_selection(-1, 0, cx);
                cx.stop_propagation();
            }
            "down" => {
                self.navigate_selection(1, 0, cx);
                cx.stop_propagation();
            }
            "enter" => {
                if let Some(selected_id) = self.selected_card.clone() {
                    if let Some(status) = self.session_statuses.get(&selected_id) {
                        cx.emit(Event::OpenSession(status.session_id));
                    } else if let Some(card) = self.cards.iter().find(|c| c.id == selected_id)
                        && card.column == KanbanColumn::Todo
                    {
                        self.move_card(&selected_id, KanbanColumn::InProgress, true, cx);
                    }
                    cx.stop_propagation();
                }
            }
            "n" if !event.keystroke.modifiers.platform
                && !event.keystroke.modifiers.control
                && !event.keystroke.modifiers.alt =>
            {
                self.open_new_card_editor(KanbanColumn::Todo, window, cx);
                cx.stop_propagation();
            }
            "escape" => {
                if self.selected_card.is_some() {
                    self.selected_card = None;
                    cx.notify();
                } else {
                    cx.emit(Event::Close);
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let board = self.active_board().cloned();
        let board_name = board
            .as_ref()
            .map(|b| b.name.clone())
            .unwrap_or_else(|| tr("Board").to_owned());
        let auto_run = board.as_ref().is_some_and(|b| b.auto_run);
        let max_parallel = board.as_ref().map_or(2, |b| b.max_parallel);
        let board_id = board.as_ref().map(|b| b.id.clone());

        div()
            .id("kanban-header")
            .debug_selector(|| "kanban-header".into())
            .flex_shrink_0()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(content(0.08))
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(icon("kanban", 16.).text_color(accent_color()))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(content(0.95))
                            .truncate()
                            .child(board_name),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(content(0.45))
                            .child(tr_fmt("{count} cards", &[("count", &self.cards.len())])),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    // Auto-run toggle
                    .child(
                        div()
                            .id("kanban-auto-run-toggle")
                            .debug_selector(|| "kanban-auto-run-toggle".into())
                            .cursor_pointer()
                            .h(px(28.))
                            .px_2p5()
                            .rounded_md()
                            .border_1()
                            .border_color(if auto_run {
                                accent_color().opacity(0.6)
                            } else {
                                content(0.12)
                            })
                            .bg(if auto_run {
                                accent_color().opacity(0.16)
                            } else {
                                content(0.04)
                            })
                            .hover(|s| s.bg(content(0.1)))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(px(12.))
                            .text_color(if auto_run {
                                accent_color()
                            } else {
                                content(0.75)
                            })
                            .child(icon("play", 12.))
                            .child(if auto_run {
                                tr("Auto-run: On")
                            } else {
                                tr("Auto-run: Off")
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_auto_run(cx))),
                    )
                    // Max parallel stepper
                    .child(
                        div()
                            .id("kanban-max-parallel")
                            .debug_selector(|| "kanban-max-parallel".into())
                            .h(px(28.))
                            .px_2()
                            .rounded_md()
                            .border_1()
                            .border_color(content(0.1))
                            .bg(content(0.04))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(px(12.))
                            .text_color(content(0.75))
                            .child(tr("Max parallel"))
                            .child(
                                div()
                                    .id("kanban-parallel-dec")
                                    .debug_selector(|| "kanban-parallel-dec".into())
                                    .cursor_pointer()
                                    .size(px(20.))
                                    .rounded_sm()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| s.bg(content(0.1)))
                                    .child(icon("minus", 11.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_max_parallel(-1, cx)
                                    })),
                            )
                            .child(
                                div()
                                    .min_w(px(16.))
                                    .text_center()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(content(0.95))
                                    .child(max_parallel.to_string()),
                            )
                            .child(
                                div()
                                    .id("kanban-parallel-inc")
                                    .debug_selector(|| "kanban-parallel-inc".into())
                                    .cursor_pointer()
                                    .size(px(20.))
                                    .rounded_sm()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| s.bg(content(0.1)))
                                    .child(icon("plus", 11.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_max_parallel(1, cx)
                                    })),
                            ),
                    )
                    // Gather active sessions button
                    .when_some(board_id, |d, board_id| {
                        d.child(
                            div()
                                .id("kanban-gather-sessions")
                                .debug_selector(|| "kanban-gather-sessions".into())
                                .cursor_pointer()
                                .h(px(28.))
                                .px_2p5()
                                .rounded_md()
                                .border_1()
                                .border_color(content(0.12))
                                .bg(content(0.05))
                                .hover(|s| s.bg(content(0.1)))
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_size(px(12.))
                                .text_color(content(0.85))
                                .child(icon("message-multiple", 13.))
                                .child(tr("Gather active sessions"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(Event::GatherActiveSessions {
                                        board_id: board_id.clone(),
                                    });
                                })),
                        )
                    })
                    // New card button
                    .child(
                        div()
                            .id("kanban-new-card")
                            .debug_selector(|| "kanban-new-card".into())
                            .cursor_pointer()
                            .h(px(28.))
                            .px_2p5()
                            .rounded_md()
                            .bg(accent_color())
                            .hover(|s| s.opacity(0.9))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(px(12.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(0x0b0f14))
                            .child(icon("plus", 12.).text_color(rgb(0x0b0f14)))
                            .child(tr("New card"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_card_editor(KanbanColumn::Todo, window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_column(&self, column: KanbanColumn, cx: &mut Context<Self>) -> AnyElement {
        let cards: Vec<KanbanCard> = self
            .cards
            .iter()
            .filter(|c| c.column == column)
            .cloned()
            .collect();
        let count = cards.len();
        let col_id = column.id();

        div()
            .id(SharedString::from(format!("kanban-column-{col_id}")))
            .debug_selector(move || format!("kanban-column-{col_id}"))
            .flex_1()
            .min_w(px(220.))
            .h_full()
            .min_h_0()
            .rounded_lg()
            .bg(content(0.03))
            .border_1()
            .border_color(content(0.07))
            .drag_over::<DragCard>(|s, _, _, _| {
                s.border_color(accent_color().opacity(0.7))
                    .bg(accent_color().opacity(0.06))
            })
            .on_drop(cx.listener(move |this, dragged: &DragCard, _, cx| {
                this.move_card(&dragged.card_id, column, false, cx);
            }))
            .flex()
            .flex_col()
            .overflow_hidden()
            // Column header
            .child(
                div()
                    .flex_shrink_0()
                    .px_3()
                    .py_2p5()
                    .border_b_1()
                    .border_color(content(0.06))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(7.)).rounded_full().bg(match column {
                                KanbanColumn::Todo => content(0.35),
                                KanbanColumn::InProgress => accent_color(),
                                KanbanColumn::Review => warning_ink(),
                                KanbanColumn::Done => rgb(EMERALD).into(),
                            }))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(content(0.9))
                                    .child(tr(column.label())),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py(px(1.))
                                    .rounded_full()
                                    .bg(content(0.08))
                                    .text_size(px(11.))
                                    .text_color(content(0.6))
                                    .child(count.to_string()),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("kanban-add-{col_id}")))
                            .cursor_pointer()
                            .size(px(22.))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(content(0.5))
                            .hover(|s| s.bg(content(0.1)).text_color(content(0.95)))
                            .child(icon("plus", 12.))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_new_card_editor(column, window, cx)
                            })),
                    ),
            )
            // Card list
            .child(
                div()
                    .id(SharedString::from(format!("kanban-cards-{col_id}")))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(cards.is_empty(), |d| {
                        d.child(
                            div()
                                .py_6()
                                .px_3()
                                .text_center()
                                .text_size(px(11.5))
                                .text_color(content(0.35))
                                .child(tr("Drop a card here")),
                        )
                    })
                    .children(cards.into_iter().map(|card| self.render_card(card, cx))),
            )
            .into_any_element()
    }

    fn render_card(&self, card: KanbanCard, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.selected_card.as_deref() == Some(card.id.as_str());
        let status = self.session_statuses.get(&card.id).cloned();
        let blocked = status.as_ref().is_some_and(|s| s.needs_approval);
        let running = status.as_ref().is_some_and(|s| s.running);
        let done = status.as_ref().is_some_and(|s| s.done);
        let linked_session = status.as_ref().map(|s| s.session_id);
        let card_id = card.id.clone();
        let card_id_for_sel = card.id.clone();
        let card_id_for_del = card.id.clone();
        let card_for_edit = card.clone();
        let prev_col = card.column.prev();
        let next_col = card.column.next();
        let drag_payload = DragCard {
            card_id: card.id.clone(),
            title: card.title.clone(),
        };

        let prompt_preview = {
            let trimmed = card.prompt.trim();
            if trimmed.is_empty() {
                None
            } else {
                let first_line = trimmed.lines().next().unwrap_or(trimmed);
                Some(first_line.chars().take(120).collect::<String>())
            }
        };

        let worktree_label = card
            .worktree_path
            .as_deref()
            .or_else(|| status.as_ref().and_then(|s| s.worktree_cwd.as_deref()))
            .and_then(|path| {
                std::path::Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_string)
            });

        div()
            .id(SharedString::from(format!("kanban-card-{}", card.id)))
            .debug_selector({
                let id = card.id.clone();
                move || format!("kanban-card-{id}")
            })
            .group("kanban-card")
            .cursor_pointer()
            .p_2p5()
            .rounded_md()
            .bg(if blocked {
                warning_ink().opacity(0.1)
            } else if selected {
                accent_color().opacity(0.1)
            } else {
                pane_fill()
            })
            .border_1()
            .border_color(if blocked {
                warning_ink().opacity(0.75)
            } else if selected {
                accent_color().opacity(0.7)
            } else {
                content(0.09)
            })
            .hover(|s| s.border_color(content(0.22)))
            .on_drag(drag_payload, |payload, _, _, cx| {
                cx.new(|_| payload.clone())
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selected_card = Some(card_id_for_sel.clone());
                window.focus(&this.focus, cx);
                cx.notify();
            }))
            .flex()
            .flex_col()
            .gap_1p5()
            // Top row: title + quick actions
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap_1p5()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(content(0.95))
                            .child(card.title.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .when_some(prev_col, |d, prev| {
                                let id = card_id.clone();
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("kanban-prev-{id}")))
                                        .debug_selector({
                                            let id = id.clone();
                                            move || format!("kanban-prev-{id}")
                                        })
                                        .size(px(20.))
                                        .rounded_sm()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(content(0.5))
                                        .hover(|s| s.bg(content(0.1)).text_color(content(0.95)))
                                        .child(icon("chevron-left", 11.))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.move_card(&id, prev, false, cx);
                                        })),
                                )
                            })
                            .when_some(next_col, |d, next| {
                                let id = card_id.clone();
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("kanban-next-{id}")))
                                        .debug_selector({
                                            let id = id.clone();
                                            move || format!("kanban-next-{id}")
                                        })
                                        .size(px(20.))
                                        .rounded_sm()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(content(0.5))
                                        .hover(|s| s.bg(content(0.1)).text_color(content(0.95)))
                                        .child(icon("chevron-right", 11.))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.move_card(&id, next, false, cx);
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("kanban-edit-{}", card.id)))
                                    .size(px(20.))
                                    .rounded_sm()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(content(0.45))
                                    .hover(|s| s.bg(content(0.1)).text_color(content(0.95)))
                                    .child(icon("pencil", 11.))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.open_edit_card_editor(&card_for_edit, window, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("kanban-delete-{}", card.id)))
                                    .size(px(20.))
                                    .rounded_sm()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(content(0.45))
                                    .hover(|s| s.bg(content(0.1)).text_color(content(0.95)))
                                    .child(icon("trash", 11.))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.delete_card(&card_id_for_del, cx);
                                    })),
                            ),
                    ),
            )
            // Prompt preview
            .when_some(prompt_preview, |d, snippet| {
                d.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(content(0.55))
                        .truncate()
                        .child(snippet),
                )
            })
            // Metadata / live status row
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_1p5()
                    .mt_0p5()
                    // Live status badge
                    .when(blocked, |d| {
                        let id = card.id.clone();
                        d.child(
                            div()
                                .debug_selector(move || format!("kanban-card-blocked-{id}"))
                                .px_1p5()
                                .py(px(2.))
                                .rounded_sm()
                                .bg(warning_ink().opacity(0.2))
                                .text_size(px(10.5))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(warning_ink())
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(icon("alert-circle", 11.).text_color(warning_ink()))
                                .child(tr("Needs approval")),
                        )
                    })
                    .when(!blocked && running, |d| {
                        let id = card.id.clone();
                        let activity = status
                            .as_ref()
                            .and_then(|s| s.activity.clone())
                            .unwrap_or_else(|| tr("Working").to_owned());
                        d.child(
                            div()
                                .debug_selector(move || format!("kanban-card-running-{id}"))
                                .px_1p5()
                                .py(px(2.))
                                .rounded_sm()
                                .bg(accent_color().opacity(0.16))
                                .text_size(px(10.5))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(accent_color())
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(div().size(px(6.)).rounded_full().bg(accent_color()))
                                .child(activity),
                        )
                    })
                    .when(!blocked && !running && done, |d| {
                        d.child(
                            div()
                                .px_1p5()
                                .py(px(2.))
                                .rounded_sm()
                                .bg(rgb(EMERALD).opacity(0.16))
                                .text_size(px(10.5))
                                .text_color(rgb(EMERALD))
                                .child(tr("Done")),
                        )
                    })
                    // Worktree chip
                    .when_some(worktree_label, |d, wt| {
                        d.child(
                            div()
                                .px_1p5()
                                .py(px(2.))
                                .rounded_sm()
                                .bg(content(0.06))
                                .text_size(px(10.5))
                                .text_color(content(0.6))
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(icon("git-branch", 10.))
                                .child(wt),
                        )
                    })
                    // Issue link chip
                    .when_some(card.issue_url.clone(), |d, url| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("kanban-issue-{}", card.id)))
                                .px_1p5()
                                .py(px(2.))
                                .rounded_sm()
                                .bg(content(0.06))
                                .hover(|s| s.bg(content(0.12)))
                                .text_size(px(10.5))
                                .text_color(content(0.65))
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(icon("external-link", 10.))
                                .child(tr("Issue"))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    cx.open_url(url.trim());
                                }),
                        )
                    })
                    // One-click open session button
                    .when_some(linked_session, |d, sid| {
                        let id = card.id.clone();
                        d.child(
                            div()
                                .id(SharedString::from(format!("kanban-open-session-{id}")))
                                .debug_selector({
                                    let id = id.clone();
                                    move || format!("kanban-open-session-{id}")
                                })
                                .ml_auto()
                                .px_1p5()
                                .py(px(2.))
                                .rounded_sm()
                                .bg(content(0.08))
                                .hover(|s| s.bg(accent_color().opacity(0.22)))
                                .text_size(px(10.5))
                                .text_color(content(0.85))
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(icon("chat", 10.))
                                .child(tr("Open session"))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(Event::OpenSession(sid));
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_editor_modal(&self, editor: &CardEditor, cx: &mut Context<Self>) -> AnyElement {
        let heading = if editor.editing_id.is_some() {
            tr("Edit card")
        } else {
            tr("New card")
        };

        div()
            .id("kanban-editor-backdrop")
            .absolute()
            .inset_0()
            .bg(black(0.45))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("kanban-editor-modal")
                    .debug_selector(|| "kanban-editor-modal".into())
                    .w(px(460.))
                    .max_w(px(520.))
                    .rounded_lg()
                    .bg(floating_fill())
                    .border_1()
                    .border_color(content(0.14))
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(content(0.95))
                                    .child(heading),
                            )
                            .child(
                                icon_button("kanban-editor-close", tr("Close"), "close").on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.editor = None;
                                        window.focus(&this.focus, cx);
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(content(0.6))
                                    .child(tr("Title")),
                            )
                            .child(
                                div()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded_md()
                                    .bg(content(0.05))
                                    .border_1()
                                    .border_color(content(0.12))
                                    .child(editor.title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(content(0.6))
                                    .child(tr("Prompt")),
                            )
                            .child(
                                div()
                                    .px_2p5()
                                    .py_1p5()
                                    .min_h(px(90.))
                                    .rounded_md()
                                    .bg(content(0.05))
                                    .border_1()
                                    .border_color(content(0.12))
                                    .child(editor.prompt.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(content(0.6))
                                    .child(tr("Worktree path")),
                            )
                            .child(
                                div()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded_md()
                                    .bg(content(0.05))
                                    .border_1()
                                    .border_color(content(0.12))
                                    .child(editor.worktree_path.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(content(0.6))
                                    .child(tr("Issue URL")),
                            )
                            .child(
                                div()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded_md()
                                    .bg(content(0.05))
                                    .border_1()
                                    .border_color(content(0.12))
                                    .child(editor.issue_url.clone()),
                            ),
                    )
                    .when_some(editor.error.clone(), |d, err| {
                        d.child(
                            div()
                                .text_size(px(12.))
                                .text_color(warning_ink())
                                .child(err),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .mt_1()
                            .child(
                                div()
                                    .id("kanban-editor-cancel")
                                    .cursor_pointer()
                                    .h(px(30.))
                                    .px_3()
                                    .rounded_md()
                                    .bg(content(0.07))
                                    .hover(|s| s.bg(content(0.12)))
                                    .flex()
                                    .items_center()
                                    .text_size(px(12.))
                                    .text_color(content(0.85))
                                    .child(tr("Cancel"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.editor = None;
                                        window.focus(&this.focus, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("kanban-editor-save")
                                    .debug_selector(|| "kanban-editor-save".into())
                                    .cursor_pointer()
                                    .h(px(30.))
                                    .px_3()
                                    .rounded_md()
                                    .bg(accent_color())
                                    .hover(|s| s.opacity(0.9))
                                    .flex()
                                    .items_center()
                                    .text_size(px(12.))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(0x0b0f14))
                                    .child(tr("Save"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_editor(window, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for KanbanBoardView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("kanban-board-root")
            .debug_selector(|| "kanban-board-root".into())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::handle_key_down))
            .size_full()
            .min_h_0()
            .min_w_0()
            .relative()
            .flex()
            .flex_col()
            .bg(body_fill())
            .child(self.render_header(cx))
            .when_some(self.error.clone(), |d, err| {
                d.child(
                    div()
                        .px_4()
                        .py_2()
                        .bg(warning_ink().opacity(0.12))
                        .text_size(px(12.))
                        .text_color(warning_ink())
                        .child(err),
                )
            })
            .child(
                div()
                    .id("kanban-columns")
                    .debug_selector(|| "kanban-columns".into())
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .p_3()
                    .flex()
                    .gap_3()
                    .overflow_x_scroll()
                    .children(
                        KanbanColumn::ALL
                            .into_iter()
                            .map(|col| self.render_column(col, cx)),
                    ),
            )
            .when_some(self.editor.as_ref(), |d, editor| {
                d.child(self.render_editor_modal(editor, cx))
            })
    }
}
