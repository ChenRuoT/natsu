//! SQLite persistence for Kanban boards and cards.
use super::Store;
use crate::kanban::{
    clamp_max_parallel, KanbanBoard, KanbanCard, KanbanColumn, NewKanbanCard, DEFAULT_MAX_PARALLEL,
};
use rusqlite::{params, Connection, OptionalExtension};

fn now_millis() -> i64 {
    crate::time::now_ms().min(i64::MAX as u64) as i64
}

pub fn ensure_kanban_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS kanban_boards (
           id TEXT PRIMARY KEY,
           project_path TEXT NOT NULL,
           name TEXT NOT NULL,
           auto_run INTEGER NOT NULL DEFAULT 0,
           max_parallel INTEGER NOT NULL DEFAULT 2,
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS kanban_boards_project_idx
           ON kanban_boards (project_path, updated_at DESC, id);
         CREATE TABLE IF NOT EXISTS kanban_cards (
           id TEXT PRIMARY KEY,
           board_id TEXT NOT NULL REFERENCES kanban_boards(id) ON DELETE CASCADE,
           title TEXT NOT NULL,
           prompt TEXT NOT NULL DEFAULT '',
           column_id TEXT NOT NULL DEFAULT 'todo',
           position INTEGER NOT NULL DEFAULT 0,
           session_id TEXT,
           worktree_path TEXT,
           issue_url TEXT,
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS kanban_cards_board_col_idx
           ON kanban_cards (board_id, column_id, position, created_at);
         CREATE INDEX IF NOT EXISTS kanban_cards_session_idx
           ON kanban_cards (session_id);",
    )
}

fn read_board(row: &rusqlite::Row<'_>) -> rusqlite::Result<KanbanBoard> {
    let auto_run: i64 = row.get(3)?;
    let max_parallel: i64 = row.get(4)?;
    Ok(KanbanBoard {
        id: row.get(0)?,
        project_path: row.get(1)?,
        name: row.get(2)?,
        auto_run: auto_run != 0,
        max_parallel: clamp_max_parallel(max_parallel.max(1) as u32),
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn read_card(row: &rusqlite::Row<'_>) -> rusqlite::Result<KanbanCard> {
    let column_id: String = row.get(4)?;
    Ok(KanbanCard {
        id: row.get(0)?,
        board_id: row.get(1)?,
        title: row.get(2)?,
        prompt: row.get(3)?,
        column: KanbanColumn::from_id(&column_id),
        position: row.get(5)?,
        session_id: row.get(6)?,
        worktree_path: row.get(7)?,
        issue_url: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

fn normalize_opt(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

fn normalize_title(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.chars().take(200).collect()
    }
}

impl Store {
    fn ensure_kanban_writable(&self) -> Result<(), String> {
        if self.shared.is_some() {
            self.shared_writable()?;
        }
        ensure_kanban_tables(&self.conn).map_err(|e| e.to_string())
    }

    pub fn list_kanban_boards(
        &self,
        project_path: Option<&str>,
    ) -> Result<Vec<KanbanBoard>, String> {
        if !super::shared::has_table(&self.conn, "kanban_boards")? {
            return Ok(Vec::new());
        }
        let mut boards = Vec::new();
        if let Some(project) = project_path {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, project_path, name, auto_run, max_parallel, created_at, updated_at
                     FROM kanban_boards
                     WHERE project_path = ?1
                     ORDER BY created_at ASC, id ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([project], read_board)
                .map_err(|e| e.to_string())?;
            for row in rows {
                boards.push(row.map_err(|e| e.to_string())?);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, project_path, name, auto_run, max_parallel, created_at, updated_at
                     FROM kanban_boards
                     ORDER BY created_at ASC, id ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt.query_map([], read_board).map_err(|e| e.to_string())?;
            for row in rows {
                boards.push(row.map_err(|e| e.to_string())?);
            }
        }
        Ok(boards)
    }

    pub fn get_kanban_board(&self, board_id: &str) -> Result<Option<KanbanBoard>, String> {
        if !super::shared::has_table(&self.conn, "kanban_boards")? {
            return Ok(None);
        }
        self.conn
            .query_row(
                "SELECT id, project_path, name, auto_run, max_parallel, created_at, updated_at
                 FROM kanban_boards
                 WHERE id = ?1",
                [board_id],
                read_board,
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn ensure_default_kanban_board(&self, project_path: &str) -> Result<KanbanBoard, String> {
        let existing = self.list_kanban_boards(Some(project_path))?;
        if let Some(first) = existing.into_iter().next() {
            return Ok(first);
        }
        let name = std::path::Path::new(project_path)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Board");
        self.create_kanban_board(project_path, name)
    }

    pub fn create_kanban_board(
        &self,
        project_path: &str,
        name: &str,
    ) -> Result<KanbanBoard, String> {
        self.ensure_kanban_writable()?;
        let id = format!("kb-{}", uuid::Uuid::new_v4());
        let name = normalize_title(name, "Board");
        let now = now_millis();
        self.conn
            .execute(
                "INSERT INTO kanban_boards (
                   id, project_path, name, auto_run, max_parallel, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, 0, ?4, ?5, ?5)",
                params![id, project_path, name, DEFAULT_MAX_PARALLEL as i64, now],
            )
            .map_err(|e| e.to_string())?;
        Ok(KanbanBoard {
            id,
            project_path: project_path.to_owned(),
            name,
            auto_run: false,
            max_parallel: DEFAULT_MAX_PARALLEL,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn update_kanban_board_settings(
        &self,
        board_id: &str,
        name: Option<&str>,
        auto_run: Option<bool>,
        max_parallel: Option<u32>,
    ) -> Result<KanbanBoard, String> {
        self.ensure_kanban_writable()?;
        let mut board = self
            .get_kanban_board(board_id)?
            .ok_or_else(|| format!("Board not found: {board_id}"))?;
        if let Some(name) = name {
            board.name = normalize_title(name, &board.name);
        }
        if let Some(auto_run) = auto_run {
            board.auto_run = auto_run;
        }
        if let Some(max_parallel) = max_parallel {
            board.max_parallel = clamp_max_parallel(max_parallel);
        }
        board.updated_at = now_millis();
        self.conn
            .execute(
                "UPDATE kanban_boards
                 SET name = ?1, auto_run = ?2, max_parallel = ?3, updated_at = ?4
                 WHERE id = ?5",
                params![
                    board.name,
                    if board.auto_run { 1i64 } else { 0i64 },
                    board.max_parallel as i64,
                    board.updated_at,
                    board.id
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(board)
    }

    pub fn delete_kanban_board(&self, board_id: &str) -> Result<(), String> {
        self.ensure_kanban_writable()?;
        self.conn
            .execute("DELETE FROM kanban_cards WHERE board_id = ?1", [board_id])
            .map_err(|e| e.to_string())?;
        self.conn
            .execute("DELETE FROM kanban_boards WHERE id = ?1", [board_id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_kanban_cards(&self, board_id: &str) -> Result<Vec<KanbanCard>, String> {
        if !super::shared::has_table(&self.conn, "kanban_cards")? {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, board_id, title, prompt, column_id, position, session_id,
                        worktree_path, issue_url, created_at, updated_at
                 FROM kanban_cards
                 WHERE board_id = ?1
                 ORDER BY position ASC, created_at ASC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([board_id], read_card)
            .map_err(|e| e.to_string())?;
        let mut cards = Vec::new();
        for row in rows {
            cards.push(row.map_err(|e| e.to_string())?);
        }
        Ok(cards)
    }

    pub fn get_kanban_card(&self, card_id: &str) -> Result<Option<KanbanCard>, String> {
        if !super::shared::has_table(&self.conn, "kanban_cards")? {
            return Ok(None);
        }
        self.conn
            .query_row(
                "SELECT id, board_id, title, prompt, column_id, position, session_id,
                        worktree_path, issue_url, created_at, updated_at
                 FROM kanban_cards
                 WHERE id = ?1",
                [card_id],
                read_card,
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn create_kanban_card(&self, input: &NewKanbanCard) -> Result<KanbanCard, String> {
        self.ensure_kanban_writable()?;
        let id = format!("kc-{}", uuid::Uuid::new_v4());
        let title = normalize_title(&input.title, "Untitled task");
        let prompt = input.prompt.replace("\r\n", "\n").replace('\r', "\n");
        let session_id = normalize_opt(input.session_id.as_deref());
        let worktree_path = normalize_opt(input.worktree_path.as_deref());
        let issue_url = normalize_opt(input.issue_url.as_deref());
        let next_pos: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(position) + 1, 0)
                 FROM kanban_cards
                 WHERE board_id = ?1 AND column_id = ?2",
                params![input.board_id, input.column.id()],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        let now = now_millis();
        self.conn
            .execute(
                "INSERT INTO kanban_cards (
                   id, board_id, title, prompt, column_id, position, session_id,
                   worktree_path, issue_url, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                params![
                    id,
                    input.board_id,
                    title,
                    prompt,
                    input.column.id(),
                    next_pos,
                    session_id,
                    worktree_path,
                    issue_url,
                    now
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(KanbanCard {
            id,
            board_id: input.board_id.clone(),
            title,
            prompt,
            column: input.column,
            position: next_pos,
            session_id,
            worktree_path,
            issue_url,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn update_kanban_card(
        &self,
        card_id: &str,
        title: &str,
        prompt: &str,
        worktree_path: Option<&str>,
        issue_url: Option<&str>,
    ) -> Result<KanbanCard, String> {
        self.ensure_kanban_writable()?;
        let mut card = self
            .get_kanban_card(card_id)?
            .ok_or_else(|| format!("Card not found: {card_id}"))?;
        card.title = normalize_title(title, &card.title);
        card.prompt = prompt.replace("\r\n", "\n").replace('\r', "\n");
        card.worktree_path = normalize_opt(worktree_path);
        card.issue_url = normalize_opt(issue_url);
        card.updated_at = now_millis();
        self.conn
            .execute(
                "UPDATE kanban_cards
                 SET title = ?1, prompt = ?2, worktree_path = ?3, issue_url = ?4, updated_at = ?5
                 WHERE id = ?6",
                params![
                    card.title,
                    card.prompt,
                    card.worktree_path,
                    card.issue_url,
                    card.updated_at,
                    card.id
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(card)
    }

    pub fn move_kanban_card(
        &self,
        card_id: &str,
        column: KanbanColumn,
        position: Option<i64>,
    ) -> Result<KanbanCard, String> {
        self.ensure_kanban_writable()?;
        let mut card = self
            .get_kanban_card(card_id)?
            .ok_or_else(|| format!("Card not found: {card_id}"))?;
        let target_pos = match position {
            Some(pos) => pos,
            None if card.column == column => card.position,
            None => self
                .conn
                .query_row(
                    "SELECT COALESCE(MAX(position) + 1, 0)
                     FROM kanban_cards
                     WHERE board_id = ?1 AND column_id = ?2",
                    params![card.board_id, column.id()],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?,
        };
        card.column = column;
        card.position = target_pos;
        card.updated_at = now_millis();
        self.conn
            .execute(
                "UPDATE kanban_cards
                 SET column_id = ?1, position = ?2, updated_at = ?3
                 WHERE id = ?4",
                params![card.column.id(), card.position, card.updated_at, card.id],
            )
            .map_err(|e| e.to_string())?;
        Ok(card)
    }

    pub fn link_kanban_card_session(
        &self,
        card_id: &str,
        session_id: Option<&str>,
        worktree_path: Option<&str>,
    ) -> Result<KanbanCard, String> {
        self.ensure_kanban_writable()?;
        let mut card = self
            .get_kanban_card(card_id)?
            .ok_or_else(|| format!("Card not found: {card_id}"))?;
        card.session_id = normalize_opt(session_id);
        if let Some(worktree) = normalize_opt(worktree_path) {
            card.worktree_path = Some(worktree);
        }
        card.updated_at = now_millis();
        self.conn
            .execute(
                "UPDATE kanban_cards
                 SET session_id = ?1, worktree_path = ?2, updated_at = ?3
                 WHERE id = ?4",
                params![
                    card.session_id,
                    card.worktree_path,
                    card.updated_at,
                    card.id
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(card)
    }

    pub fn delete_kanban_card(&self, card_id: &str) -> Result<(), String> {
        self.ensure_kanban_writable()?;
        self.conn
            .execute("DELETE FROM kanban_cards WHERE id = ?1", [card_id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn find_kanban_cards_by_session(
        &self,
        persisted_session_id: &str,
    ) -> Result<Vec<KanbanCard>, String> {
        if !super::shared::has_table(&self.conn, "kanban_cards")? {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, board_id, title, prompt, column_id, position, session_id,
                        worktree_path, issue_url, created_at, updated_at
                 FROM kanban_cards
                 WHERE session_id = ?1
                 ORDER BY updated_at DESC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([persisted_session_id], read_card)
            .map_err(|e| e.to_string())?;
        let mut cards = Vec::new();
        for row in rows {
            cards.push(row.map_err(|e| e.to_string())?);
        }
        Ok(cards)
    }

    pub fn kanban_card_session(&self, card: &KanbanCard) -> Option<i64> {
        card.session_id
            .as_deref()
            .and_then(|id| self.resolve_existing_session_id(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn board_and_cards_persist_across_reopen() {
        let dir = TempDir::new().unwrap();
        let db = dir.path().join("natsu.db");

        let (board_id, card_id) = {
            let store = Store::open(&db).unwrap();
            let board = store.ensure_default_kanban_board("/work/demo").unwrap();
            assert!(!board.auto_run);
            assert_eq!(board.max_parallel, 2);

            let updated = store
                .update_kanban_board_settings(&board.id, Some("Sprint 1"), Some(true), Some(3))
                .unwrap();
            assert_eq!(updated.name, "Sprint 1");
            assert!(updated.auto_run);
            assert_eq!(updated.max_parallel, 3);

            let session = store.create("claude", "/work/demo").unwrap();
            let persisted = store.persisted_session_id(session.id).unwrap();

            let card = store
                .create_kanban_card(&NewKanbanCard {
                    board_id: board.id.clone(),
                    title: "Fix login bug".into(),
                    prompt: "Investigate and fix login timeout".into(),
                    column: KanbanColumn::Todo,
                    session_id: None,
                    worktree_path: Some("/work/demo-worktrees/fix-login".into()),
                    issue_url: Some("https://github.com/org/repo/issues/42".into()),
                })
                .unwrap();
            store
                .move_kanban_card(&card.id, KanbanColumn::InProgress, None)
                .unwrap();
            store
                .link_kanban_card_session(&card.id, Some(&persisted), None)
                .unwrap();
            (board.id, card.id)
        };

        let reopened = Store::open(&db).unwrap();
        let boards = reopened.list_kanban_boards(Some("/work/demo")).unwrap();
        assert_eq!(boards.len(), 1);
        assert_eq!(boards[0].id, board_id);
        assert_eq!(boards[0].name, "Sprint 1");
        assert!(boards[0].auto_run);
        assert_eq!(boards[0].max_parallel, 3);

        let cards = reopened.list_kanban_cards(&board_id).unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].id, card_id);
        assert_eq!(cards[0].title, "Fix login bug");
        assert_eq!(cards[0].column, KanbanColumn::InProgress);
        assert_eq!(
            cards[0].worktree_path.as_deref(),
            Some("/work/demo-worktrees/fix-login")
        );
        assert_eq!(
            cards[0].issue_url.as_deref(),
            Some("https://github.com/org/repo/issues/42")
        );
        assert!(reopened.kanban_card_session(&cards[0]).is_some());

        let by_session = reopened
            .find_kanban_cards_by_session(cards[0].session_id.as_deref().unwrap())
            .unwrap();
        assert_eq!(by_session.len(), 1);
        assert_eq!(by_session[0].id, card_id);
    }

    #[test]
    fn deleting_board_removes_cards() {
        let dir = TempDir::new().unwrap();
        let store = Store::open(&dir.path().join("natsu.db")).unwrap();
        let board = store.create_kanban_board("/repo", "Temp").unwrap();
        let card = store
            .create_kanban_card(&NewKanbanCard {
                board_id: board.id.clone(),
                title: "Task".into(),
                ..Default::default()
            })
            .unwrap();
        assert!(store.get_kanban_card(&card.id).unwrap().is_some());
        store.delete_kanban_board(&board.id).unwrap();
        assert!(store.get_kanban_board(&board.id).unwrap().is_none());
        assert!(store.get_kanban_card(&card.id).unwrap().is_none());
    }
}
