//! A chat stored block by block (a Mono, or a long chat; see `index`) is read
//! the way the desktop app paged Monos: the newest turns first, older turns
//! only on request. Row indices count from a sticky window
//! start, so saves, turn receipts and edits never read or rewrite older blocks.
use super::*;

/// Turns in the first window and in each older page, as desktop pages them.
pub const PAGE_TURNS: usize = 10;

/// Rows strictly before a window or an earlier page, oldest first.
#[derive(Debug, Default, Clone)]
pub struct HistoryPage {
    pub rows: Vec<Row>,
    /// Turn receipts keyed by row offset within `rows`.
    pub turns: HashMap<usize, crate::agent::TurnInfo>,
    /// The cursor for the page before this one, if any older blocks remain.
    pub before: Option<i64>,
}

/// Where an indexed chat's rows are numbered from.
#[derive(Clone, Debug, Default)]
pub(super) struct Window {
    pub(super) from: i64,
    pub(super) older: Older,
}

/// What the turns before a window decide about the whole chat. They never
/// change while the window stays put, so they are read once.
#[derive(Clone, Debug, Default)]
pub(super) struct Older {
    pub(super) operator: bool,
    /// Editable user messages.
    pub(super) users: usize,
    /// The provider's turn of the last of them.
    pub(super) last_turn: Option<String>,
}

impl Store {
    pub(super) fn shared_indexed(&self, original: &str) -> Result<bool, String> {
        Ok(has_table(&self.conn, "mono_transcripts")?
            && sql(self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM mono_transcripts WHERE session_id=?1)",
                [original],
                |row| row.get::<_, bool>(0),
            ))?)
    }
    /// The first block sequence of an indexed chat's window, chosen once per
    /// store so that every row index handed out for it shares one origin.
    /// None for a history stored as one blob, which is always read whole.
    /// Every path that numbers rows asks here first, so a long blob is indexed
    /// here, before any of its rows has a number.
    pub(super) fn shared_window(&self, id: i64, original: &str) -> Result<Option<i64>, String> {
        if !self.shared_indexed(original)? && !self.shared_index_long(id, original)? {
            return Ok(None);
        }
        let windows = &self.shared.as_ref().unwrap().windows;
        if let Some(window) = windows.borrow().get(&id) {
            return Ok(Some(window.from));
        }
        let from = if has_table(&self.conn, "mono_turns")? {
            sql(self
                .conn
                .query_row(
                    "SELECT seq FROM mono_turns WHERE session_id=?1 ORDER BY seq DESC LIMIT 1 OFFSET ?2",
                    params![original, PAGE_TURNS as i64 - 1],
                    |row| row.get::<_, i64>(0),
                )
                .optional())?
            .unwrap_or(0)
        } else {
            0
        };
        // A follow-up save replaces drafts in the loaded window. Include any
        // older unsent draft so reopening a long session cannot hide or duplicate it.
        let from = if from > 0 {
            sql(self.conn.query_row(
                "SELECT coalesce(min(seq),?2) FROM mono_blocks WHERE session_id=?1 AND is_user=1 AND is_draft=1 AND seq<?2",
                params![original,from], |row| row.get::<_,i64>(0),
            ))?
        } else {
            from
        };
        let older = self.shared_read_older(original, from)?;
        windows.borrow_mut().insert(id, Window { from, older });
        Ok(Some(from))
    }
    /// What precedes an indexed chat's window; None for one stored as a blob.
    pub(super) fn shared_older(&self, id: i64) -> Result<Option<Older>, String> {
        let original = self.persisted_session_id(id)?;
        if self.shared_window(id, &original)?.is_none() {
            return Ok(None);
        }
        let windows = self.shared.as_ref().unwrap().windows.borrow();
        Ok(windows.get(&id).map(|window| window.older.clone()))
    }
    fn shared_read_older(&self, original: &str, from: i64) -> Result<Older, String> {
        let mut older = Older::default();
        if from <= 1 {
            return Ok(older);
        }
        let mut query = sql(self.conn.prepare(
            "SELECT block_json FROM mono_blocks WHERE session_id=?1 AND seq<?2 AND is_user=1 ORDER BY seq",
        ))?;
        let mut records = sql(query.query(params![original, from]))?;
        while let Some(record) = sql(records.next())? {
            let block: Value = parse(&sql(record.get::<_, String>(0))?)?;
            older.operator |= grants_operator(&block);
            if block["internal"] != true && block["draft"] != true {
                older.users += 1;
                older.last_turn = block["providerTurnId"].as_str().map(str::to_owned);
            }
        }
        Ok(older)
    }
    pub(super) fn shared_indexed_blocks_with_meta(
        &self,
        original: &str,
        from: i64,
        before: i64,
    ) -> Result<Vec<LoadedIndexedBlock>, String> {
        let mut query = sql(self.conn.prepare(
            "SELECT seq, block_json FROM mono_blocks WHERE session_id=?1 AND seq>=?2 AND seq<?3 ORDER BY seq",
        ))?;
        let mut records = sql(query.query(params![original, from, before]))?;
        let mut result = Vec::new();
        while let Some(record) = sql(records.next())? {
            let seq: i64 = sql(record.get(0))?;
            let value = parse_block_json(&sql(record.get::<_, String>(1))?)?;
            let block_id = value["id"].as_str().unwrap_or("").to_owned();
            result.push(LoadedIndexedBlock {
                seq,
                block_id,
                value,
            });
        }
        Ok(result)
    }
    pub(super) fn shared_indexed_blocks(
        &self,
        original: &str,
        from: i64,
        before: i64,
    ) -> Result<Vec<Value>, String> {
        Ok(self
            .shared_indexed_blocks_with_meta(original, from, before)?
            .into_iter()
            .map(|entry| entry.value)
            .collect())
    }
    /// Every block, numbered from the first. Only whole-history readers such as
    /// search use this; row indices it implies are not the window's.
    pub(in crate::store) fn shared_all_blocks(&self, id: i64) -> Result<Vec<Value>, String> {
        let original = self.persisted_session_id(id)?;
        if self.shared_indexed(&original)? {
            self.shared_indexed_blocks(&original, 0, i64::MAX)
        } else {
            self.shared_blob_blocks(&original)
        }
    }
    /// The cursor for the page before the window, if anything precedes it.
    pub(crate) fn shared_history_before(&self, id: i64) -> Result<Option<i64>, String> {
        let original = self.persisted_session_id(id)?;
        let Some(from) = self.shared_window(id, &original)? else {
            return Ok(None);
        };
        let older = sql(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM mono_blocks WHERE session_id=?1 AND seq<?2)",
            params![original, from],
            |row| row.get::<_, bool>(0),
        ))?;
        Ok(older.then_some(from))
    }
    /// The turns before `before`: one page, or with `all` everything older.
    /// Pages are read-only. Their rows precede the window and have no index in
    /// it, so nothing here records a revision or moves the window.
    pub(crate) fn shared_load_before(
        &self,
        id: i64,
        before: i64,
        all: bool,
    ) -> Result<HistoryPage, String> {
        let original = self.persisted_session_id(id)?;
        if !self.shared_indexed(&original)? {
            return Ok(HistoryPage::default());
        }
        let mut start = 0;
        let mut more = false;
        if !all && has_table(&self.conn, "mono_turns")? {
            let mut query = sql(self.conn.prepare(
                "SELECT seq FROM mono_turns WHERE session_id=?1 AND seq<?2 ORDER BY seq DESC LIMIT ?3",
            ))?;
            let starts = sql(sql(query
                .query_map(params![original, before, PAGE_TURNS as i64 + 1], |row| {
                    row.get::<_, i64>(0)
                }))?
            .collect::<rusqlite::Result<Vec<_>>>())?;
            if starts.len() > PAGE_TURNS {
                start = starts[PAGE_TURNS - 1];
                more = true;
            }
        }
        let blocks = self.shared_indexed_blocks(&original, start, before)?;
        Ok(HistoryPage {
            rows: blocks::project(&blocks)?,
            turns: project_turns(&blocks)?,
            before: more.then_some(start),
        })
    }
    /// Whether any block of the whole history, not only the window, records
    /// this accepted message.
    pub(super) fn shared_delivered(&self, id: i64, message: &str) -> Result<bool, String> {
        let original = self.persisted_session_id(id)?;
        if !self.shared_indexed(&original)? {
            return Ok(self
                .shared_blob_blocks(&original)?
                .iter()
                .any(|b| b["appRequestId"].as_str() == Some(message)));
        }
        sql(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM mono_blocks WHERE session_id=?1 AND is_user=1
             AND json_extract(block_json,'$.appRequestId')=?2)",
            params![original, message],
            |row| row.get::<_, bool>(0),
        ))
    }
}
