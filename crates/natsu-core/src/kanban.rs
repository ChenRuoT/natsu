//! Kanban board domain types and pure auto-run scheduling rules.
use serde::{Deserialize, Serialize};

pub const DEFAULT_MAX_PARALLEL: u32 = 2;
pub const MIN_MAX_PARALLEL: u32 = 1;
pub const MAX_MAX_PARALLEL: u32 = 16;

/// The four workflow columns on a Kanban board.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KanbanColumn {
    #[default]
    Todo,
    InProgress,
    Review,
    Done,
}

impl KanbanColumn {
    pub const ALL: [Self; 4] = [Self::Todo, Self::InProgress, Self::Review, Self::Done];

    pub fn id(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::InProgress => "in_progress",
            Self::Review => "review",
            Self::Done => "done",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id {
            "in_progress" => Self::InProgress,
            "review" => Self::Review,
            "done" => Self::Done,
            _ => Self::Todo,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Todo => "To do",
            Self::InProgress => "In progress",
            Self::Review => "Review",
            Self::Done => "Done",
        }
    }

    pub fn prev(self) -> Option<Self> {
        match self {
            Self::Todo => None,
            Self::InProgress => Some(Self::Todo),
            Self::Review => Some(Self::InProgress),
            Self::Done => Some(Self::Review),
        }
    }

    pub fn next(self) -> Option<Self> {
        match self {
            Self::Todo => Some(Self::InProgress),
            Self::InProgress => Some(Self::Review),
            Self::Review => Some(Self::Done),
            Self::Done => None,
        }
    }
}

pub fn clamp_max_parallel(value: u32) -> u32 {
    value.clamp(MIN_MAX_PARALLEL, MAX_MAX_PARALLEL)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KanbanBoard {
    pub id: String,
    pub project_path: String,
    pub name: String,
    pub auto_run: bool,
    pub max_parallel: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KanbanCard {
    pub id: String,
    pub board_id: String,
    pub title: String,
    pub prompt: String,
    pub column: KanbanColumn,
    pub position: i64,
    pub session_id: Option<String>,
    pub worktree_path: Option<String>,
    pub issue_url: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl KanbanCard {
    /// Prompt text sent to the agent when launching this card.
    pub fn effective_prompt(&self) -> String {
        let prompt = self.prompt.trim();
        if !prompt.is_empty() {
            prompt.to_owned()
        } else {
            self.title.trim().to_owned()
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct NewKanbanCard {
    pub board_id: String,
    pub title: String,
    pub prompt: String,
    pub column: KanbanColumn,
    pub session_id: Option<String>,
    pub worktree_path: Option<String>,
    pub issue_url: Option<String>,
}

/// Selects queued `To do` card IDs that Auto-run can launch right now without
/// exceeding `board.max_parallel`.
///
/// `active_in_progress` should include both persisted `InProgress` cards on this
/// board and any cards currently being spawned. Cards already linked to a
/// session are skipped so Auto-run never spawns duplicate sessions.
pub fn select_auto_run_candidates(
    board: &KanbanBoard,
    cards: &[KanbanCard],
    active_in_progress: usize,
) -> Vec<String> {
    if !board.auto_run {
        return Vec::new();
    }
    let cap = clamp_max_parallel(board.max_parallel) as usize;
    let slots = cap.saturating_sub(active_in_progress);
    if slots == 0 {
        return Vec::new();
    }
    let mut queued: Vec<&KanbanCard> = cards
        .iter()
        .filter(|card| {
            card.board_id == board.id
                && card.column == KanbanColumn::Todo
                && card.session_id.is_none()
        })
        .collect();
    queued.sort_by_key(|card| (card.position, card.created_at, card.id.as_str()));
    queued
        .into_iter()
        .take(slots)
        .map(|card| card.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_board(auto_run: bool, max_parallel: u32) -> KanbanBoard {
        KanbanBoard {
            id: "board-1".into(),
            project_path: "/repo".into(),
            name: "Main".into(),
            auto_run,
            max_parallel,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn sample_card(id: &str, col: KanbanColumn, pos: i64, session: Option<&str>) -> KanbanCard {
        KanbanCard {
            id: id.into(),
            board_id: "board-1".into(),
            title: id.into(),
            prompt: format!("Work on {id}"),
            column: col,
            position: pos,
            session_id: session.map(str::to_string),
            worktree_path: None,
            issue_url: None,
            created_at: pos,
            updated_at: pos,
        }
    }

    #[test]
    fn column_navigation_steps_across_four_columns() {
        assert_eq!(KanbanColumn::Todo.prev(), None);
        assert_eq!(KanbanColumn::Todo.next(), Some(KanbanColumn::InProgress));
        assert_eq!(KanbanColumn::InProgress.prev(), Some(KanbanColumn::Todo));
        assert_eq!(KanbanColumn::InProgress.next(), Some(KanbanColumn::Review));
        assert_eq!(KanbanColumn::Review.prev(), Some(KanbanColumn::InProgress));
        assert_eq!(KanbanColumn::Review.next(), Some(KanbanColumn::Done));
        assert_eq!(KanbanColumn::Done.prev(), Some(KanbanColumn::Review));
        assert_eq!(KanbanColumn::Done.next(), None);
    }

    #[test]
    fn auto_run_respects_toggle_cap_order_and_existing_sessions() {
        let cards = vec![
            sample_card("c3", KanbanColumn::Todo, 3, None),
            sample_card("c1", KanbanColumn::Todo, 1, None),
            sample_card("c2", KanbanColumn::Todo, 2, Some("sess-existing")),
            sample_card("c4", KanbanColumn::Todo, 4, None),
            sample_card("active", KanbanColumn::InProgress, 0, Some("sess-1")),
        ];
        assert!(select_auto_run_candidates(&sample_board(false, 2), &cards, 0).is_empty());
        assert_eq!(
            select_auto_run_candidates(&sample_board(true, 2), &cards, 0),
            vec!["c1".to_string(), "c3".to_string()]
        );
        assert_eq!(
            select_auto_run_candidates(&sample_board(true, 2), &cards, 1),
            vec!["c1".to_string()]
        );
        assert!(select_auto_run_candidates(&sample_board(true, 2), &cards, 2).is_empty());
    }
}
