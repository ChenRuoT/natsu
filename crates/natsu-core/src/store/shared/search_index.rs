//! SQLite FTS5 `trigram` full-text search index and non-blocking incremental
//! backfill for the shared desktop database.
//!
//! `session_search_text` stores the Unicode-lowercased searchable plain text
//! projected from each session's transcript (the same roles and message-joining
//! semantics as `shared_search` and `crate::search::message_hit`). An
//! external-content FTS5 `trigram` virtual table (`session_search_fts`) mirrors
//! it via SQLite triggers.
//!
//! Correctness relies on comparing `session_search_text.updated_at` against
//! `sessions.updated_at`: any session that has not been backfilled yet, was
//! modified by an external process, is actively streaming on the `mono_blocks`
//! fast path, or exceeded the per-session index byte cap is routed through the
//! exact fallback path so no hit is ever missed.
use super::*;
use std::{
    sync::{Condvar, Mutex},
    time::Duration,
};

/// Same per-message byte cap as `shared_search` so indexed text stays aligned
/// with exact search matching.
const MAX_MESSAGE_BYTES: usize = 2 * 1024 * 1024;

/// Maximum projected searchable plain text stored per session in
/// `session_search_text`. Sessions exceeding this limit are not partially
/// indexed (which could cause false negatives); they remain unindexed and fall
/// back safely to exact scanning while keeping WAL writes bounded.
const MAX_SEARCH_INDEX_BYTES: usize = 8 * 1024 * 1024;

/// Maximum sessions committed in a single background backfill transaction.
const BACKFILL_BATCH_SIZE: usize = 4;

/// Soft byte budget per background backfill transaction to keep WAL and write-lock
/// duration small.
const BACKFILL_TX_BYTE_BUDGET: usize = 256 * 1024;

/// Initial delay before background backfill starts so startup I/O stays
/// uncontended.
const BACKFILL_START_DELAY: Duration = Duration::from_millis(250);

/// Pause between background backfill batches.
const BACKFILL_BATCH_PAUSE: Duration = Duration::from_millis(25);

/// Backoff when another connection holds the SQLite write lock.
const BACKFILL_BUSY_BACKOFF: Duration = Duration::from_millis(100);

/// Skip recently-modified sessions (missing or stale) in the background worker
/// so newly created or actively streaming chats keep their `PRAGMA data_version`
/// fast path, `< 200 KB` WAL budget, and lock-free foreground writes.
const BACKFILL_ACTIVE_GRACE_MS: i64 = 5_000;

/// Maximum consecutive `SQLITE_BUSY` retries before the background worker
/// yields until the next launch.
const BACKFILL_MAX_BUSY_RETRIES: usize = 8;

/// Project a session's full transcript blocks into Unicode-lowercased
/// searchable plain text. Returns `Ok(None)` if the session exceeds
/// [`MAX_SEARCH_INDEX_BYTES`].
pub(super) fn project_search_body(blocks: &[Value]) -> Result<Option<String>, String> {
    let rows = blocks::project(blocks)?;
    let mut out = String::new();
    let mut ix = 0;
    while ix < rows.len() {
        let from = ix;
        let mut text = String::new();
        loop {
            let body = &rows[ix].text;
            let mut end = body.len().min(MAX_MESSAGE_BYTES.saturating_sub(text.len()));
            while !body.is_char_boundary(end) {
                end -= 1;
            }
            text.push_str(&body[..end]);
            ix += 1;
            if ix == rows.len() || rows[ix].first {
                break;
            }
        }
        if let Some(searchable) = crate::search::searchable_text(&rows[from].role, &text) {
            let lowered = searchable.to_lowercase();
            let extra = lowered.len() + usize::from(!out.is_empty());
            if out.len().saturating_add(extra) > MAX_SEARCH_INDEX_BYTES {
                return Ok(None);
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&lowered);
        }
    }
    Ok(Some(out))
}

/// Escape a Unicode-lowercased query into an FTS5 `trigram` literal phrase.
/// Wrapping in double quotes with `""` escaping guarantees special characters
/// (`%`, `_`, `*`, `:`, `-`, `\`, `"`, `OR`, `AND`, `NOT`) are matched
/// literally rather than parsed as FTS5 syntax.
pub(super) fn fts5_trigram_phrase(query_lower: &str) -> String {
    let mut out = String::with_capacity(query_lower.len() + 2);
    out.push('"');
    for ch in query_lower.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

fn upsert_search_body(
    conn: &Connection,
    session_id: &str,
    updated_at: i64,
    body: Option<&str>,
) -> Result<(), String> {
    match body {
        Some(body) => {
            sql(conn.execute(
                "INSERT INTO session_search_text(session_id, updated_at, body)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(session_id) DO UPDATE SET
                     updated_at = excluded.updated_at,
                     body = excluded.body",
                params![session_id, updated_at, body],
            ))?;
        }
        None => {
            sql(conn.execute(
                "DELETE FROM session_search_text WHERE session_id = ?1",
                [session_id],
            ))?;
        }
    }
    Ok(())
}

/// Lifecycle handle for the background search-index backfill thread. Dropping
/// `Store` signals cancellation immediately and joins the thread so no open
/// SQLite handle outlives the store.
pub(super) struct SearchBackfillHandle {
    stop: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SearchBackfillHandle {
    pub(super) fn spawn(path: PathBuf) -> Self {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_stop = stop.clone();
        let thread = std::thread::Builder::new()
            .name("natsu-search-backfill".into())
            .spawn(move || run_backfill_worker(&path, &worker_stop))
            .ok();
        Self { stop, thread }
    }
}

impl Drop for SearchBackfillHandle {
    fn drop(&mut self) {
        {
            let (lock, cvar) = &*self.stop;
            let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
            *stopped = true;
            cvar.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn should_stop(stop: &(Mutex<bool>, Condvar)) -> bool {
    *stop.0.lock().unwrap_or_else(|e| e.into_inner())
}

fn wait_interruptible(stop: &(Mutex<bool>, Condvar), duration: Duration) -> bool {
    let (lock, cvar) = stop;
    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if *guard {
        return true;
    }
    let (guard, _) = cvar
        .wait_timeout(guard, duration)
        .unwrap_or_else(|e| e.into_inner());
    *guard
}

fn is_busy_error(err: &rusqlite::Error) -> bool {
    matches!(
        err.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

struct PendingSession {
    id: String,
    updated_at: i64,
    is_indexed: bool,
}

fn select_pending_sessions(
    conn: &Connection,
    limit: usize,
    active_cutoff_ms: Option<i64>,
) -> Result<Vec<PendingSession>, String> {
    if !has_table(conn, "session_search_text")? || !has_table(conn, "session_search_fts")? {
        return Ok(Vec::new());
    }
    let columns: HashSet<String> =
        sql(sql(conn.prepare("PRAGMA table_info(sessions)"))?
            .query_map([], |r| r.get::<_, String>(1)))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| e.to_string())?;
    let not_archived = if columns.contains("archived") {
        "s.archived = 0"
    } else {
        "1 = 1"
    };
    let has_mono = has_table(conn, "mono_transcripts")? && has_table(conn, "mono_blocks")?;
    let has_messages = if columns.contains("has_user_message") {
        "s.has_user_message != 0"
    } else if has_mono {
        "(s.blocks_json != '[]' OR EXISTS(SELECT 1 FROM mono_transcripts mt WHERE mt.session_id = s.id))"
    } else {
        "s.blocks_json != '[]'"
    };
    let is_indexed_expr = if has_mono {
        "EXISTS(SELECT 1 FROM mono_transcripts mt WHERE mt.session_id = s.id)"
    } else {
        "0"
    };
    let stale_clause = if active_cutoff_ms.is_some() {
        "(sst.session_id IS NULL OR sst.updated_at != s.updated_at) AND s.updated_at <= ?2"
    } else {
        "(sst.session_id IS NULL OR sst.updated_at != s.updated_at)"
    };
    let query = format!(
        "SELECT s.id, s.updated_at, {is_indexed_expr}
         FROM sessions s
         LEFT JOIN session_search_text sst ON sst.session_id = s.id
         WHERE {not_archived}
           AND {has_messages}
           AND {stale_clause}
         ORDER BY s.updated_at DESC, s.id
         LIMIT ?1"
    );
    let mut stmt = sql(conn.prepare(&query))?;
    let map_row = |row: &rusqlite::Row<'_>| {
        Ok(PendingSession {
            id: row.get(0)?,
            updated_at: row.get(1)?,
            is_indexed: row.get(2)?,
        })
    };
    let rows = if let Some(cutoff) = active_cutoff_ms {
        sql(stmt.query_map(params![limit as i64, cutoff], map_row))?
            .collect::<rusqlite::Result<Vec<_>>>()
    } else {
        sql(stmt.query_map(params![limit as i64], map_row))?.collect::<rusqlite::Result<Vec<_>>>()
    };
    sql(rows)
}

fn load_blocks_for_backfill(
    conn: &Connection,
    session_id: &str,
    is_indexed: bool,
) -> Result<Option<Vec<Value>>, String> {
    if is_indexed {
        let mut stmt = sql(conn
            .prepare("SELECT block_json FROM mono_blocks WHERE session_id = ?1 ORDER BY seq ASC"))?;
        let mut blocks = Vec::new();
        let rows = sql(stmt.query_map([session_id], |row| row.get::<_, String>(0)))?;
        for row in rows {
            let raw = sql(row)?;
            let Ok(value) = serde_json::from_str::<Value>(&raw) else {
                return Ok(None);
            };
            blocks.push(value);
        }
        Ok(Some(blocks))
    } else {
        let raw: Option<String> = sql(conn
            .query_row(
                "SELECT blocks_json FROM sessions WHERE id = ?1",
                [session_id],
                |row| row.get(0),
            )
            .optional())?;
        let Some(raw) = raw else {
            return Ok(None);
        };
        let Ok(blocks) = serde_json::from_str::<Vec<Value>>(&raw) else {
            return Ok(None);
        };
        Ok(Some(blocks))
    }
}

fn run_backfill_worker(path: &Path, stop: &(Mutex<bool>, Condvar)) {
    if wait_interruptible(stop, BACKFILL_START_DELAY) {
        return;
    }
    let Ok(conn) = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE) else {
        return;
    };
    if conn.execute_batch("PRAGMA foreign_keys=ON;").is_err() {
        return;
    }
    let _ = wal::bound(&conn);
    let _ = conn.busy_timeout(Duration::from_millis(50));

    let mut busy_retries = 0usize;
    loop {
        if should_stop(stop) {
            return;
        }
        let cutoff = (crate::time::now_ms().min(i64::MAX as u64) as i64)
            .saturating_sub(BACKFILL_ACTIVE_GRACE_MS);
        let pending = match select_pending_sessions(&conn, BACKFILL_BATCH_SIZE, Some(cutoff)) {
            Ok(list) => list,
            Err(_) => return,
        };
        if pending.is_empty() {
            return;
        }

        // Project outside the write transaction so we never hold a SQLite write
        // lock while parsing JSON or building lowercase text.
        let mut prepared: Vec<(String, i64, Option<String>)> = Vec::with_capacity(pending.len());
        let mut batch_bytes = 0usize;
        for item in pending {
            if should_stop(stop) {
                return;
            }
            let Ok(Some(blocks)) = load_blocks_for_backfill(&conn, &item.id, item.is_indexed)
            else {
                continue;
            };
            let Ok(body) = project_search_body(&blocks) else {
                continue;
            };
            let body_bytes = body.as_ref().map_or(0, String::len);
            if !prepared.is_empty()
                && batch_bytes.saturating_add(body_bytes) > BACKFILL_TX_BYTE_BUDGET
            {
                break;
            }
            batch_bytes = batch_bytes.saturating_add(body_bytes);
            prepared.push((item.id, item.updated_at, body));
        }
        if prepared.is_empty() {
            return;
        }

        // Non-blocking write transaction (mirrors `create_nonblocking_index`):
        // never wait for a foreground writer.
        let _ = conn.busy_timeout(Duration::ZERO);
        let write_result = (|| -> rusqlite::Result<()> {
            conn.execute_batch("BEGIN IMMEDIATE")?;
            for (session_id, expected_updated_at, body) in &prepared {
                // Re-check that the session was not modified or deleted while
                // we were projecting outside the transaction.
                let current_updated: Option<i64> = conn
                    .query_row(
                        "SELECT updated_at FROM sessions WHERE id = ?1",
                        [session_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if current_updated != Some(*expected_updated_at) {
                    continue;
                }
                match body.as_deref() {
                    Some(text) => {
                        conn.execute(
                            "INSERT INTO session_search_text(session_id, updated_at, body)
                             VALUES (?1, ?2, ?3)
                             ON CONFLICT(session_id) DO UPDATE SET
                                 updated_at = excluded.updated_at,
                                 body = excluded.body",
                            params![session_id, expected_updated_at, text],
                        )?;
                    }
                    None => {
                        conn.execute(
                            "DELETE FROM session_search_text WHERE session_id = ?1",
                            [session_id],
                        )?;
                    }
                }
            }
            conn.execute_batch("COMMIT")
        })();
        let _ = conn.busy_timeout(Duration::from_millis(50));

        match write_result {
            Ok(()) => {
                busy_retries = 0;
                if wait_interruptible(stop, BACKFILL_BATCH_PAUSE) {
                    return;
                }
            }
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK");
                if is_busy_error(&err) && busy_retries < BACKFILL_MAX_BUSY_RETRIES {
                    busy_retries += 1;
                    if wait_interruptible(stop, BACKFILL_BUSY_BACKOFF) {
                        return;
                    }
                } else {
                    return;
                }
            }
        }
    }
}

impl Store {
    /// Synchronously upsert `session_search_text` for `original` from its full
    /// `blocks` slice inside the caller's active transaction (or standalone).
    pub(super) fn sync_search_index_from_blocks(
        &self,
        original: &str,
        blocks: &[Value],
    ) -> Result<(), String> {
        if !has_table(&self.conn, "session_search_text")? {
            return Ok(());
        }
        let updated_at: Option<i64> = sql(self
            .conn
            .query_row(
                "SELECT updated_at FROM sessions WHERE id = ?1",
                [original],
                |row| row.get(0),
            )
            .optional())?;
        let Some(updated_at) = updated_at else {
            return Ok(());
        };
        let body = project_search_body(blocks)?;
        upsert_search_body(&self.conn, original, updated_at, body.as_deref())
    }

    /// Align `session_search_text.updated_at` with `sessions.updated_at` after
    /// `updated_at` is patched later in the same transaction. Does not touch
    /// `body`, so the `AFTER UPDATE OF body` trigger does not rewrite FTS5.
    pub(super) fn refresh_search_index_timestamp(&self, original: &str) -> Result<(), String> {
        if !has_table(&self.conn, "session_search_text")? {
            return Ok(());
        }
        sql(self.conn.execute(
            "UPDATE session_search_text
             SET updated_at = (SELECT updated_at FROM sessions WHERE id = ?1)
             WHERE session_id = ?1
               AND EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
            [original],
        ))?;
        Ok(())
    }

    /// Synchronously backfill up to `limit` missing or stale unarchived
    /// sessions into `session_search_text` / `session_search_fts`. Returns the
    /// number of sessions processed.
    #[cfg(test)]
    pub(super) fn backfill_search_index_batch(&self, limit: usize) -> Result<usize, String> {
        self.shared_writable()?;
        let pending = select_pending_sessions(&self.conn, limit, None)?;
        if pending.is_empty() {
            return Ok(0);
        }
        let tx = sql(self.conn.unchecked_transaction())?;
        let mut count = 0usize;
        for item in pending {
            let Some(blocks) = load_blocks_for_backfill(&tx, &item.id, item.is_indexed)? else {
                continue;
            };
            let body = project_search_body(&blocks)?;
            upsert_search_body(&tx, &item.id, item.updated_at, body.as_deref())?;
            count += 1;
        }
        sql(tx.commit())?;
        Ok(count)
    }

    /// Tiered candidate recall using `session_search_fts` (for queries >= 3
    /// Unicode chars), `session_search_text` `instr` (for queries < 3 Unicode
    /// chars), and an incremental fallback restricted strictly to sessions
    /// whose `session_search_text` row is missing or has a stale `updated_at`.
    pub(super) fn shared_search_candidates_indexed(
        &self,
        query: &str,
        has_mono_blocks: bool,
    ) -> Result<SearchCandidates, String> {
        let shared = self.shared.as_ref().unwrap();
        let not_archived = if shared.has_column("archived") {
            "s.archived = 0"
        } else {
            "1 = 1"
        };
        let has_user = shared.has_column("has_user_message");
        let has_synced_messages = if has_user {
            " AND s.has_user_message != 0"
        } else if has_mono_blocks {
            " AND (s.blocks_json != '[]' OR EXISTS(SELECT 1 FROM mono_transcripts mt WHERE mt.session_id = s.id))"
        } else {
            " AND s.blocks_json != '[]'"
        };
        let cover_index = if has_user && self.shared_has_index("sessions_cwd_cover_idx")? {
            " INDEXED BY sessions_cwd_cover_idx"
        } else {
            ""
        };
        let sync_index = if self.shared_has_index("session_search_text_sync_idx")? {
            " INDEXED BY session_search_text_sync_idx"
        } else {
            ""
        };
        let is_indexed_expr = if has_mono_blocks {
            "EXISTS(SELECT 1 FROM mono_transcripts mt WHERE mt.session_id = s.id)"
        } else {
            "0"
        };

        let query_lower = query.to_lowercase();
        let use_fts5 = query_lower.chars().count() >= 3 && !query_lower.contains('\0');

        let mut candidates = HashMap::new();

        // 1. Synced sessions via FTS5 trigram (>= 3 chars) or compact body scan (< 3 chars).
        if use_fts5 {
            let phrase = fts5_trigram_phrase(&query_lower);
            let mut stmt = sql(self.conn.prepare(&format!(
                "SELECT s.id, {is_indexed_expr}
                 FROM session_search_fts f
                 INNER JOIN session_search_text sst ON sst.rowid = f.rowid
                 INNER JOIN sessions s ON s.id = sst.session_id
                 WHERE f.body MATCH ?1
                   AND sst.updated_at = s.updated_at
                   AND {not_archived}{has_synced_messages}"
            )))?;
            let rows = sql(stmt.query_map([&phrase], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
            }))?;
            for row in rows {
                let (id, is_indexed) = sql(row)?;
                candidates.insert(id, is_indexed);
            }
        } else {
            let mut stmt = sql(self.conn.prepare(&format!(
                "SELECT s.id, {is_indexed_expr}
                 FROM session_search_text sst
                 INNER JOIN sessions s ON s.id = sst.session_id
                 WHERE sst.updated_at = s.updated_at
                   AND {not_archived}{has_synced_messages}
                   AND instr(sst.body, ?1) > 0"
            )))?;
            let rows = sql(stmt.query_map([&query_lower], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
            }))?;
            for row in rows {
                let (id, is_indexed) = sql(row)?;
                candidates.insert(id, is_indexed);
            }
        }

        // 2. Incremental fallback restricted strictly to unsynced/stale sessions.
        //    Query unsynced session IDs first using covering indexes (`sessions_cwd_cover_idx`
        //    and `session_search_text_sync_idx`) so SQLite never pushes
        //    `instr(LOWER(s.blocks_json), ?)` ahead of the `LEFT JOIN`.
        let mut unsynced_stmt = sql(self.conn.prepare(&format!(
            "SELECT s.id, {is_indexed_expr}
             FROM sessions s{cover_index}
             LEFT JOIN session_search_text sst{sync_index} ON sst.session_id = s.id
             WHERE {not_archived}{has_synced_messages}
               AND (sst.session_id IS NULL OR sst.updated_at != s.updated_at)"
        )))?;
        let unsynced: Vec<(String, bool)> = sql(sql(
            unsynced_stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))
        )?
        .collect::<rusqlite::Result<Vec<_>>>())?;

        if !unsynced.is_empty() {
            if let Some(token) = search_prefilter_token(query) {
                let mut blob_stmt = sql(self.conn.prepare(
                    "SELECT 1 FROM sessions WHERE id = ?1 AND instr(LOWER(blocks_json), ?2) > 0",
                ))?;
                let mut mono_stmt = if has_mono_blocks {
                    Some(sql(self.conn.prepare(
                        "SELECT 1 FROM mono_blocks
                         WHERE session_id = ?1
                           AND (instr(LOWER(block_json), ?2) > 0 OR instr(search_text, ?3) > 0)
                         LIMIT 1",
                    ))?)
                } else {
                    None
                };
                for (id, is_indexed) in unsynced {
                    let matched = if is_indexed {
                        mono_stmt.as_mut().is_some_and(|stmt| {
                            stmt.query_row(params![&id, &token, &query_lower], |_| Ok(()))
                                .optional()
                                .ok()
                                .flatten()
                                .is_some()
                        })
                    } else {
                        sql(blob_stmt
                            .query_row(params![&id, &token], |_| Ok(()))
                            .optional())?
                        .is_some()
                    };
                    if matched {
                        candidates.insert(id, is_indexed);
                    }
                }
            } else {
                // Pure non-ASCII query: only unsynced/stale sessions need full decoding.
                for (id, is_indexed) in unsynced {
                    candidates.insert(id, is_indexed);
                }
            }
        }

        Ok(SearchCandidates::Filtered(candidates))
    }
}
