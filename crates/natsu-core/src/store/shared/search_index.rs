//! Contentless trigram postings and a short-query Bloom filter.
//! Missing or stale sessions always go to the exact transcript verifier.
use super::*;
use std::{
    sync::{Condvar, Mutex},
    time::Duration,
};

/// Same per-message byte cap as `shared_search` so indexed text stays aligned
/// with exact search matching.
const MAX_MESSAGE_BYTES: usize = 2 * 1024 * 1024;

/// Maximum projected searchable plain text indexed per session. Sessions exceeding this limit are not partially
/// indexed (which could cause false negatives); they remain unindexed and fall
/// back safely to exact scanning while keeping WAL writes bounded.
const MAX_SEARCH_INDEX_BYTES: usize = 2 * 1024 * 1024;

/// Maximum sessions committed in a single background backfill transaction.
const BACKFILL_BATCH_SIZE: usize = 4;

/// Soft byte budget per background backfill transaction to keep WAL and write-lock
/// duration small.
const BACKFILL_TX_BYTE_BUDGET: usize = 256 * 1024;

/// Initial delay before background backfill starts so startup I/O stays
/// uncontended.
const BACKFILL_START_DELAY: Duration = Duration::from_secs(2);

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

// Stable on-disk hash. Collisions only admit extra candidates.
const FILTER_BYTES: usize = 512;
fn bits(a: char, b: Option<char>) -> [usize; 3] {
    let key = ((a as u64 + 1) << 21) | b.map_or(0, |c| c as u64 + 1);
    let h = key.wrapping_mul(0x9e3779b97f4a7c15);
    let h = (h ^ (h >> 32)).wrapping_mul(0xbf58476d1ce4e5b9);
    [0, 16, 32].map(|shift| ((h >> shift) as usize) % (FILTER_BYTES * 8))
}
struct Projection {
    body: String,
    filter: [u8; FILTER_BYTES],
}
impl Projection {
    fn new(mut body: String) -> Self {
        // The tokenizer stops at NUL. Queries containing it bypass both filters.
        if body.contains('\0') {
            body = body.replace('\0', " ");
        }
        let mut filter = [0; FILTER_BYTES];
        let mut chars = body.chars().peekable();
        while let Some(ch) = chars.next() {
            for bit in bits(ch, None)
                .into_iter()
                .chain(bits(ch, chars.peek().copied()))
            {
                filter[bit / 8] |= 1 << (bit % 8);
            }
        }
        Self { body, filter }
    }
    fn save(&self, conn: &Connection, id: &str, stamp: i64) -> rusqlite::Result<()> {
        conn.execute("DELETE FROM session_search_text WHERE session_id=?1", [id])?;
        conn.execute(
            "INSERT INTO session_search_text(session_id,updated_at,short_filter) VALUES(?1,?2,?3)",
            params![id, stamp, self.filter.as_slice()],
        )?;
        conn.execute(
            "INSERT INTO session_search_fts(rowid,body) VALUES(?1,?2)",
            params![conn.last_insert_rowid(), self.body],
        )?;
        Ok(())
    }
}
// Without positions each trigram is necessary, never sufficient.
// Bound MATCH complexity for pasted queries and verify against original rows.
fn expression(query: &str) -> String {
    query
        .chars()
        .take(14)
        .collect::<Vec<_>>()
        .windows(3)
        .map(|w| format!("\"{}\"", w.iter().collect::<String>().replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" AND ")
}

#[derive(Default)]
struct State {
    stop: bool,
    running: bool,
    deadline: Option<std::time::Instant>,
}
type Gate = (Mutex<State>, Condvar);
pub(super) struct SearchBackfillHandle {
    path: PathBuf,
    gate: Arc<Gate>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}
impl SearchBackfillHandle {
    pub(super) fn spawn(path: PathBuf) -> Self {
        let handle = Self {
            path,
            gate: Arc::default(),
            thread: Mutex::default(),
        };
        handle.schedule(BACKFILL_START_DELAY);
        handle
    }
    pub(super) fn request(&self) {
        self.schedule(
            Duration::from_millis(BACKFILL_ACTIVE_GRACE_MS as u64) + Duration::from_millis(250),
        );
    }
    fn schedule(&self, delay: Duration) {
        let mut state = self.gate.0.lock().unwrap_or_else(|e| e.into_inner());
        state.deadline = Some(std::time::Instant::now() + delay);
        if state.running {
            return;
        }
        let gate = self.gate.clone();
        let path = self.path.clone();
        let thread = std::thread::Builder::new()
            .name("natsu-search-backfill".into())
            .spawn(move || {
                let mut state = gate.0.lock().unwrap_or_else(|e| e.into_inner());
                while let Some(deadline) = state.deadline {
                    if state.stop {
                        break;
                    }
                    let delay = deadline.saturating_duration_since(std::time::Instant::now());
                    if !delay.is_zero() {
                        state = gate
                            .1
                            .wait_timeout(state, delay)
                            .unwrap_or_else(|e| e.into_inner())
                            .0;
                        continue;
                    }
                    state.deadline = None;
                    drop(state);
                    run_backfill_worker(&path, &gate);
                    state = gate.0.lock().unwrap_or_else(|e| e.into_inner());
                }
                state.running = false;
            })
            .ok();
        state.running = thread.is_some();
        *self.thread.lock().unwrap_or_else(|e| e.into_inner()) = thread;
    }
}
impl Drop for SearchBackfillHandle {
    fn drop(&mut self) {
        self.gate.0.lock().unwrap_or_else(|e| e.into_inner()).stop = true;
        self.gate.1.notify_all();
        if let Some(thread) = self
            .thread
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = thread.join();
        }
    }
}
fn should_stop(gate: &Gate) -> bool {
    let s = gate.0.lock().unwrap_or_else(|e| e.into_inner());
    s.stop || s.deadline.is_some()
}
fn wait_interruptible(gate: &Gate, delay: Duration) -> bool {
    let state = gate.0.lock().unwrap_or_else(|e| e.into_inner());
    let (s, _) = gate
        .1
        .wait_timeout_while(state, delay, |s| !s.stop && s.deadline.is_none())
        .unwrap_or_else(|e| e.into_inner());
    s.stop || s.deadline.is_some()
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
    after: &str,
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
        "(sst.session_id IS NULL OR sst.updated_at IS NOT s.updated_at) AND s.updated_at <= ?2"
    } else {
        "(sst.session_id IS NULL OR sst.updated_at IS NOT s.updated_at)"
    };
    let query = format!(
        "SELECT s.id, s.updated_at, {is_indexed_expr}
         FROM sessions s
         LEFT JOIN session_search_text sst ON sst.session_id = s.id
         WHERE {not_archived}
           AND {has_messages}
           AND {stale_clause} AND s.id > ?3
         ORDER BY s.id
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
        sql(stmt.query_map(params![limit as i64, cutoff, after], map_row))?
            .collect::<rusqlite::Result<Vec<_>>>()
    } else {
        sql(stmt.query_map(params![limit as i64, 0, after], map_row))?
            .collect::<rusqlite::Result<Vec<_>>>()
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

// Track live page deltas under the same writer lock, including reused pages.
// This is a soft stop, not a file quota. Foreground deletes and fragmentation
// can skew the estimate. Never scan dbstat on the interactive path.
fn live_bytes(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT (page_count-freelist_count)*page_size
        FROM pragma_page_count,pragma_freelist_count,pragma_page_size",
        [],
        |r| r.get(0),
    )
}
fn budget_available(conn: &Connection) -> rusqlite::Result<bool> {
    let used: i64 = conn.query_row(
        "SELECT coalesce(max(used_bytes),0) FROM session_search_budget",
        [],
        |r| r.get(0),
    )?;
    Ok(used < (4 << 20).max((live_bytes(conn)? - used) / 4))
}

#[cfg(test)]
pub(super) fn run_test_backfill(path: &Path) {
    run_backfill_worker(path, &Gate::default());
}
fn run_backfill_worker(path: &Path, stop: &Gate) {
    let Ok(conn) = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE) else {
        return;
    };
    if conn.execute_batch("PRAGMA foreign_keys=ON;").is_err() {
        return;
    }
    let _ = wal::bound(&conn);
    let _ = conn.busy_timeout(Duration::from_millis(50));

    let mut wal_path = path.as_os_str().to_os_string();
    wal_path.push("-wal");
    let mut after = String::new();
    let version = || conn.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0));
    let mut busy_retries = 0usize;
    loop {
        if should_stop(stop) {
            return;
        }
        // A pinned reader prevents WAL recycling even with journal_size_limit.
        // Yield until another save/open instead of growing the log indefinitely.
        if std::fs::metadata(&wal_path).is_ok_and(|m| m.len() > 16 << 20)
            && conn
                .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
                    Ok(r.get::<_, i64>(1)? > r.get::<_, i64>(2)?)
                })
                .unwrap_or(true)
        {
            return;
        }
        let cutoff = (crate::time::now_ms().min(i64::MAX as u64) as i64)
            .saturating_sub(BACKFILL_ACTIVE_GRACE_MS);
        let Ok(snapshot) = version() else {
            return;
        };
        let pending =
            match select_pending_sessions(&conn, BACKFILL_BATCH_SIZE, Some(cutoff), &after) {
                Ok(list) => list,
                Err(_) => return,
            };
        if pending.is_empty() || !budget_available(&conn).unwrap_or(false) {
            return;
        }

        // Project outside the write transaction so we never hold a SQLite write
        // lock while parsing JSON or building lowercase text.
        let mut prepared: Vec<(String, i64, Projection)> = Vec::with_capacity(pending.len());
        let mut batch_bytes = 0usize;
        let mut cursor = after.clone();
        for item in pending {
            if should_stop(stop) {
                return;
            }
            let body = load_blocks_for_backfill(&conn, &item.id, item.is_indexed)
                .ok()
                .flatten()
                .and_then(|blocks| project_search_body(&blocks).ok().flatten());
            if !prepared.is_empty()
                && batch_bytes + body.as_ref().map_or(0, String::len) > BACKFILL_TX_BYTE_BUDGET
            {
                break;
            }
            // Never let malformed/oversized histories starve the next batch.
            cursor = item.id.clone();
            if let Some(body) = body {
                batch_bytes += body.len();
                prepared.push((item.id, item.updated_at, Projection::new(body)));
            }
        }
        if should_stop(stop) {
            return;
        }
        if prepared.is_empty() {
            after = cursor;
            if wait_interruptible(stop, BACKFILL_BATCH_PAUSE) {
                return;
            }
            continue;
        }

        // Non-blocking write transaction (mirrors `create_nonblocking_index`):
        // never wait for a foreground writer.
        let _ = conn.busy_timeout(Duration::ZERO);
        let write_result = (|| -> rusqlite::Result<()> {
            conn.execute_batch("BEGIN IMMEDIATE")?;
            // Covers conversions and re-creations at the same timestamp.
            if version()? != snapshot {
                return Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                    None,
                ));
            }
            // Even INSERT OR IGNORE would require a writer on every database open.
            conn.execute(
                "INSERT OR IGNORE INTO session_search_budget VALUES(1,0)",
                [],
            )?;
            let before = live_bytes(&conn)?;
            for (id, stamp, projection) in &prepared {
                projection.save(&conn, id, *stamp)?;
            }
            // FTS5 buffers postings until xSync or xSavepoint. Flush before
            // measuring, without releasing the writer or committing a partial batch.
            conn.execute_batch("SAVEPOINT search_size; RELEASE search_size")?;
            let delta = live_bytes(&conn)? - before;
            conn.execute(
                "UPDATE session_search_budget SET used_bytes=max(0,used_bytes+?1) WHERE id=1",
                [delta],
            )?;
            conn.execute_batch("COMMIT")
        })();
        let _ = conn.busy_timeout(Duration::from_millis(50));

        match write_result {
            Ok(()) => {
                after = cursor;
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
    /// Synchronously backfill up to `limit` missing or stale unarchived
    /// sessions into `session_search_text` / `session_search_fts`. Returns the
    /// number of sessions processed.
    #[cfg(test)]
    pub(super) fn backfill_search_index_batch(&self, limit: usize) -> Result<usize, String> {
        self.shared_writable()?;
        let pending = select_pending_sessions(&self.conn, limit, None, "")?;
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
            if let Some(body) = body {
                sql(Projection::new(body).save(&tx, &item.id, item.updated_at))?;
                count += 1;
            }
        }
        sql(tx.commit())?;
        Ok(count)
    }

    /// Tiered candidate recall using `session_search_fts` (for queries >= 3
    /// Unicode chars), Bloom filter (for queries < 3 Unicode
    /// chars), and an incremental fallback restricted strictly to sessions
    /// whose `session_search_text` row is missing or has a stale `updated_at`.
    pub(super) fn shared_search_candidates_indexed(
        &self,
        query: &str,
        has_mono_blocks: bool,
    ) -> Result<SearchCandidates, String> {
        // A worker may commit between MATCH and the stale-row scan.
        let _snapshot = sql(self.conn.unchecked_transaction())?;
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

        // Do not fetch sessions (including overflow pages) for every hit.
        // The summary loop excludes archives, and stale entries are a superset
        // once the unsynced scan below has supplied their current storage type.
        let mono = is_indexed_expr.replace("s.id", "sst.session_id");
        // 1. Synced sessions via FTS5 trigram (>= 3 chars) or short filter (< 3 chars).
        if use_fts5 {
            let phrase = expression(&query_lower);
            let mut stmt = sql(self.conn.prepare(&format!(
                "SELECT sst.session_id, {mono}
                 FROM session_search_fts f
                 INNER JOIN session_search_text sst ON sst.rowid = f.rowid
                 WHERE session_search_fts MATCH ?1"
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
                "SELECT sst.session_id, {mono},sst.short_filter
                 FROM session_search_text sst"
            )))?;
            let mut chars = query_lower.chars();
            let mask = bits(chars.next().unwrap_or_default(), chars.next());
            let mut rows = sql(stmt.query([]))?;
            while let Some(row) = sql(rows.next())? {
                let data = sql(row.get_ref(2))?.as_blob().unwrap_or_default();
                if query_lower.contains('\0')
                    || data.len() != FILTER_BYTES
                    || mask.iter().all(|&b| data[b / 8] & (1 << (b % 8)) != 0)
                {
                    candidates.insert(sql(row.get(0))?, sql(row.get(1))?);
                }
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
               AND (sst.session_id IS NULL OR sst.updated_at IS NOT s.updated_at)"
        )))?;
        let unsynced: Vec<(String, bool)> = sql(sql(
            unsynced_stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))
        )?
        .collect::<rusqlite::Result<Vec<_>>>())?;

        // Raw JSON may escape Unicode or split the needle across rows.
        candidates.extend(unsynced);

        Ok(SearchCandidates::Filtered(candidates))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_reader_and_unprojectable_rows_do_not_cause_unbounded_backfill() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pinned.db");
        let mut store = Store::open_natsu(&path).unwrap();
        // Drive the production loop directly for deterministic reader ordering.
        drop(store.shared.as_mut().unwrap().search_backfill.take());
        let conn = &store.conn;
        for n in 0..6 {
            let raw = if n < 4 {
                "invalid".to_owned()
            } else if n == 4 {
                json!([{"role":"user","text":"x".repeat(MAX_SEARCH_INDEX_BYTES)},{"role":"assistant","text":"more"}]).to_string()
            } else {
                json!([{"role":"user","text":"searchable"}]).to_string()
            };
            conn.execute("INSERT INTO sessions(id,cwd,harness,model,runtime_mode,title,blocks_json,created_at,updated_at,has_user_message)
              VALUES(?1,'/project','codex','gpt-5','default','seed',?2,1,1,1)",params![n.to_string(),raw]).unwrap();
        }
        let reader = Connection::open(&path).unwrap();
        reader
            .execute_batch("BEGIN; SELECT count(*) FROM sessions")
            .unwrap();
        conn.execute_batch(
            "CREATE TABLE padding(b BLOB); INSERT INTO padding VALUES(zeroblob(17825792))",
        )
        .unwrap();
        let count = || {
            conn.query_row("SELECT count(*) FROM session_search_text", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
        };
        run_backfill_worker(&path, &Gate::default());
        assert_eq!(count(), 0);
        reader.execute_batch("COMMIT").unwrap();
        run_backfill_worker(&path, &Gate::default());
        assert_eq!(count(), 1);
        assert_eq!(
            conn.query_row("SELECT session_id FROM session_search_text", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap(),
            "5"
        );
    }
}
