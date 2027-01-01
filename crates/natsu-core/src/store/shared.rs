//! A view adapter over the desktop schema: no imported sessions, replacement IDs,
//! persistent native_* tables, or history conversion on open.
mod accounts;
pub(super) mod blocks;
mod edit;
#[cfg(test)]
mod history_cost;
mod index;
mod search_index;
mod settings;
#[cfg(test)]
mod tests;
mod wal;
mod window;
use window::Window;
pub use window::{HistoryPage, PAGE_TURNS};

use super::{Reminder, Session, Store};
use crate::{
    agent::Settings,
    context::Usage,
    transcript::{Row, Transcript},
};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

/// Only the UI handle and configuration exist until a message or explicit
/// draft is written. The composer itself stays in the live Conversation.
struct NewChat {
    summary: Session,
    settings: Option<Settings>,
}

pub(super) enum SessionIndex {
    All,
    WithoutTeamMembers,
    WorkspacePreview,
}

pub(super) struct Shared {
    new_chats: RefCell<HashMap<i64, NewChat>>,
    columns: HashSet<String>,
    ids: RefCell<HashMap<i64, String>>,
    extras: RefCell<BTreeMap<String, String>>,
    extras_db: Option<Connection>,
    snapshots: RefCell<HashMap<i64, HistoryRevision>>,
    pub(super) contribution_starts: RefCell<HashMap<i64, (u64, Vec<i64>)>>,
    /// Where each block-indexed chat's row numbering starts.
    windows: RefCell<HashMap<i64, Window>>,
    /// Compact per-block metadata for indexed windows, guarded by SQLite
    /// `PRAGMA data_version` and connection change counts. Never stores JSON
    /// payloads, preserving the single-block streaming memory bound.
    indexed_windows: RefCell<HashMap<i64, Arc<IndexedWindowState>>>,
    /// Chats whose rows this store may have numbered from their first block.
    /// Indexing one of these must keep that numbering.
    numbered: RefCell<HashSet<i64>>,
    queues: RefCell<HashMap<i64, String>>,
    account_source: RefCell<Option<crate::accounts::Book>>,
    preferences: std::sync::Arc<crate::desktop_preferences::DesktopPreferences>,
    read_only: bool,
    /// The WAL size last reported while it keeps growing, in bytes.
    wal_reported: Cell<u64>,
    /// Background non-blocking backfill for `session_search_text` / `session_search_fts`.
    search_backfill: Option<search_index::SearchBackfillHandle>,
}

impl Shared {
    pub(super) fn has_column(&self, name: &str) -> bool {
        self.columns.contains(name)
    }
    pub(super) fn is_read_only(&self) -> bool {
        self.read_only
    }
    #[cfg(test)]
    pub(super) fn extras_db(&self) -> Option<&Connection> {
        self.extras_db.as_ref()
    }
}

/// Reading or converting a chat inside a transaction updates what this store
/// remembers about its blocks. If the transaction does not commit, that memory
/// describes data that was never saved, and every later save would be refused
/// as an edit from another window. So it is put back unless `keep` is called.
pub(super) struct ChatCacheRollback<'a> {
    shared: &'a Shared,
    windows: HashMap<i64, Window>,
    indexed_windows: HashMap<i64, Arc<IndexedWindowState>>,
    numbered: HashSet<i64>,
    committed: bool,
}
impl<'a> ChatCacheRollback<'a> {
    pub(super) fn new(shared: &'a Shared) -> Self {
        Self {
            shared,
            windows: shared.windows.borrow().clone(),
            indexed_windows: shared.indexed_windows.borrow().clone(),
            numbered: shared.numbered.borrow().clone(),
            committed: false,
        }
    }
    /// The transaction committed.
    pub(super) fn keep(mut self) {
        self.committed = true;
    }
}
impl Drop for ChatCacheRollback<'_> {
    fn drop(&mut self) {
        if !self.committed {
            self.shared
                .windows
                .replace(std::mem::take(&mut self.windows));
            self.shared
                .indexed_windows
                .replace(std::mem::take(&mut self.indexed_windows));
            self.shared
                .numbered
                .replace(std::mem::take(&mut self.numbered));
        }
    }
}

/// A revision guard, rather than another owned copy of every rich source block.
/// Keep this small guard even when a view releases its history: pending writes
/// must still refuse a source edit made by another window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HistoryRevision([u8; 32]);
impl HistoryRevision {
    fn of(blocks: &[Value]) -> Self {
        let mut hash = Self::start(blocks.len());
        for block in blocks {
            Self::push(&mut hash, block);
        }
        Self(hash.finalize().into())
    }
    fn start(len: usize) -> Sha256 {
        let mut hash = Sha256::new();
        hash.update((len as u64).to_le_bytes());
        hash
    }
    fn push(hash: &mut Sha256, block: &Value) {
        fn size(hash: &mut Sha256, len: usize) {
            hash.update((len as u64).to_le_bytes());
        }
        fn value(hash: &mut Sha256, item: &Value) {
            match item {
                Value::Null => hash.update([0]),
                Value::Bool(boolean) => hash.update([1, u8::from(*boolean)]),
                Value::Number(number) => {
                    hash.update([2]);
                    // serde_json treats floating negative zero as equal to
                    // positive zero, while retaining its distinction from an integer.
                    let number = if number.is_f64() && number.as_f64() == Some(0.0) {
                        "0.0".into()
                    } else {
                        number.to_string()
                    };
                    size(hash, number.len());
                    hash.update(number.as_bytes());
                }
                Value::String(text) => {
                    hash.update([3]);
                    size(hash, text.len());
                    hash.update(text.as_bytes());
                }
                Value::Array(values) => {
                    hash.update([4]);
                    size(hash, values.len());
                    for item in values {
                        value(hash, item);
                    }
                }
                Value::Object(fields) => {
                    hash.update([5]);
                    size(hash, fields.len());
                    // Be canonical even if another crate enables preserve_order.
                    let mut fields: Vec<_> = fields.iter().collect();
                    fields.sort_unstable_by(|a, b| a.0.cmp(b.0));
                    for (key, item) in fields {
                        size(hash, key.len());
                        hash.update(key.as_bytes());
                        value(hash, item);
                    }
                }
            }
        }
        value(hash, block);
    }
    fn matches(&self, blocks: &[Value]) -> bool {
        *self == Self::of(blocks)
    }
    fn block_hash(block: &Value) -> [u8; 32] {
        let mut hash = Sha256::new();
        Self::push(&mut hash, block);
        hash.finalize().into()
    }
}

pub(super) struct LoadedIndexedBlock {
    pub(super) seq: i64,
    pub(super) block_id: String,
    pub(super) value: Value,
}

#[derive(Clone, Debug)]
pub(super) struct IndexedBlockMeta {
    pub(super) seq: i64,
    pub(super) block_id: String,
    pub(super) row_start: usize,
    pub(super) row_len: usize,
    pub(super) hash: [u8; 32],
    pub(super) is_user: bool,
    pub(super) is_draft: bool,
    pub(super) is_handoff: bool,
}

impl IndexedBlockMeta {
    fn from_block(
        seq: i64,
        block_id: String,
        row_start: usize,
        block: &Value,
    ) -> Result<Self, String> {
        let row_len = blocks::project_block(block)?.len();
        Ok(Self {
            seq,
            block_id,
            row_start,
            row_len,
            hash: HistoryRevision::block_hash(block),
            is_user: block["role"] == "user",
            is_draft: block["draft"] == true,
            is_handoff: block["role"] == "handoff",
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct IndexedWindowState {
    pub(super) from: i64,
    pub(super) data_version: i64,
    pub(super) total_changes: u64,
    pub(super) blocks: Vec<IndexedBlockMeta>,
}

impl IndexedWindowState {
    fn total_rows(&self) -> usize {
        self.blocks
            .last()
            .map_or(0, |last| last.row_start + last.row_len)
    }

    fn matches_blocks(&self, blocks: &[Value]) -> bool {
        self.blocks.len() == blocks.len()
            && self
                .blocks
                .iter()
                .zip(blocks)
                .all(|(meta, block)| meta.hash == HistoryRevision::block_hash(block))
    }

    pub(super) fn from_blocks_with_seqs(
        from: i64,
        data_version: i64,
        total_changes: u64,
        blocks: &[Value],
        seqs: &[i64],
    ) -> Result<Self, String> {
        let mut entries = Vec::with_capacity(blocks.len());
        let mut row_start = 0;
        for (block, &seq) in blocks.iter().zip(seqs) {
            let block_id = block["id"].as_str().unwrap_or("").to_owned();
            let meta = IndexedBlockMeta::from_block(seq, block_id, row_start, block)?;
            row_start += meta.row_len;
            entries.push(meta);
        }
        Ok(Self {
            from,
            data_version,
            total_changes,
            blocks: entries,
        })
    }

    fn from_loaded(
        from: i64,
        data_version: i64,
        total_changes: u64,
        loaded: &[LoadedIndexedBlock],
    ) -> Result<Self, String> {
        let mut entries = Vec::with_capacity(loaded.len());
        let mut row_start = 0;
        for entry in loaded {
            let meta = IndexedBlockMeta::from_block(
                entry.seq,
                entry.block_id.clone(),
                row_start,
                &entry.value,
            )?;
            row_start += meta.row_len;
            entries.push(meta);
        }
        Ok(Self {
            from,
            data_version,
            total_changes,
            blocks: entries,
        })
    }

    fn tail_index(&self, start: usize, delta: &[Row], message_id: Option<&str>) -> usize {
        if self.blocks.is_empty() {
            return 0;
        }
        let total_rows = self.total_rows();
        let mut tail_ix = if start == total_rows {
            let mut ix = self.blocks.len() - 1;
            if !delta.is_empty() && !delta[0].first {
                while ix > 0 && self.blocks[ix].row_len == 0 {
                    ix -= 1;
                }
            }
            ix
        } else {
            let mut ix = self
                .blocks
                .partition_point(|b| b.row_start + b.row_len <= start);
            if ix >= self.blocks.len() {
                ix = self.blocks.len() - 1;
            }
            if !delta.is_empty() && !delta[0].first && ix > 0 && self.blocks[ix].row_start == start
            {
                if let Some(prev) = self.blocks[..ix].iter().rposition(|b| b.row_len > 0) {
                    ix = prev;
                }
            }
            ix
        };
        if let Some(message) = message_id {
            if let Some(draft_ix) = self.blocks[..tail_ix]
                .iter()
                .position(|b| b.is_draft && b.block_id == message)
            {
                tail_ix = draft_ix;
            }
            let tail_has_prompt = self.blocks[tail_ix..]
                .iter()
                .any(|b| b.is_user && !b.is_draft)
                || delta.iter().any(|r| r.role == "user");
            if !tail_has_prompt {
                if let Some(prompt_ix) = self.blocks[..tail_ix]
                    .iter()
                    .rposition(|b| b.is_user && !b.is_draft)
                {
                    tail_ix = prompt_ix;
                }
            }
        }
        tail_ix
    }
}

fn sql<T>(result: rusqlite::Result<T>) -> Result<T, String> {
    result.map_err(|e| e.to_string())
}
fn parse<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, String> {
    serde_json::from_str(raw).map_err(|e| e.to_string())
}
pub(super) fn parse_block_json(raw: &str) -> Result<Value, String> {
    #[cfg(test)]
    BLOCK_JSON_PARSES.with(|count| count.set(count.get() + 1));
    parse(raw)
}
/// Desktop app CLI requests name children `app-<caller>-<request>`.
/// Both parts can contain hyphens, so the longest existing caller wins.
pub(super) fn started_caller<'a>(id: &'a str, ids: &HashSet<String>) -> Option<&'a str> {
    let rest = id.strip_prefix("app-")?;
    rest.match_indices('-')
        .rev()
        .map(|(index, _)| &rest[..index])
        .find(|candidate| ids.contains(*candidate))
}
pub(super) fn encode<T: serde::Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value).map_err(|e| e.to_string())
}
pub(crate) fn handle(id: &str) -> i64 {
    let bytes = Sha256::digest(id.as_bytes());
    (i64::from_le_bytes(bytes[..8].try_into().unwrap()) & ((1_i64 << 53) - 1)).max(1)
}
pub(super) fn has_table(conn: &Connection, table: &str) -> Result<bool, String> {
    sql(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |r| r.get(0),
    ))
}
/// Extracts the longest ASCII substring safe to match case-insensitively
/// against raw JSON using SQLite `instr(LOWER(...), ?)`.
///
/// Non-ASCII characters (which SQLite `LOWER()` does not fold and JSON may
/// escape as `\uXXXX`), JSON-escaped characters (`"` and `\`), and ASCII
/// control bytes split the query. Returning `None` triggers a full candidate
/// scan so no valid match is ever dropped.
fn search_prefilter_token(query: &str) -> Option<String> {
    query
        .split(|c: char| !c.is_ascii() || c < ' ' || c == '\x7f' || c == '"' || c == '\\')
        .filter(|part| !part.is_empty())
        .max_by_key(|part| part.len())
        .map(str::to_ascii_lowercase)
}
enum SearchCandidates {
    /// Session IDs matching the SQLite pre-filter, mapped to whether they are
    /// indexed in `mono_blocks` (`true`) or stored in `sessions.blocks_json` (`false`).
    Filtered(HashMap<String, bool>),
    /// Safe fallback when no ASCII pre-filter token can be derived from the query.
    All { indexed: HashSet<String> },
}
/// Clock slack between a prompt's send time and its run's start.
const START_SLACK_MS: u64 = 1_000;
/// A prompt's run start. No run starts before its prompt was sent: an earlier
/// start was copied from another turn and marks a steer, not a new turn.
fn turn_start(block: &Value) -> Option<u64> {
    block["startedAt"].as_u64().filter(|at| {
        block["sentAt"]
            .as_u64()
            .is_none_or(|sent| at.saturating_add(START_SLACK_MS) >= sent)
    })
}
/// A sent message that gave this chat access to Natsu's own tools.
fn grants_operator(block: &Value) -> bool {
    block["role"] == "user"
        && block["draft"] != true
        && block["internal"] != true
        && (block["natsu"] == true
            || block["monocode"] == true
            || ["mono", "natsu", "monocode"].into_iter().any(|command| {
                crate::composer::consume_command(
                    block["text"].as_str().unwrap_or_default(),
                    command,
                )
                .is_some()
            }))
}
/// Turn keys are row offsets, including invisible document/card metadata rows.
/// Never substitute the session's current model for missing historical provenance.
pub(super) fn project_turns(
    blocks: &[Value],
) -> Result<HashMap<usize, crate::agent::TurnInfo>, String> {
    let mut turns = HashMap::new();
    let mut offset = 0;
    let mut root_turn = None;
    for block in blocks {
        let rows = blocks::project(std::slice::from_ref(block))?;
        if let Some(prompt) = rows.iter().rposition(Row::is_prompt) {
            let model = &block["turnModel"];
            let duration = block["durationMs"].as_u64();
            let started_at = turn_start(block);
            let turn = offset + prompt + 1;
            if started_at.is_some() {
                root_turn = Some(turn);
            }
            let joined_turn =
                (block["role"] == "user" && block["sentAt"].is_number() && started_at.is_none())
                    .then_some(root_turn)
                    .flatten();
            let metrics = block
                .get("turnMetrics")
                .filter(|value| value.is_object())
                .and_then(|value| serde_json::from_value(value.clone()).ok());
            let subagents: Vec<_> = block["subagentMetrics"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|used| {
                    Some(crate::agent::SubagentUsage {
                        model: used["model"].as_str().map(str::to_owned),
                        metrics: serde_json::from_value(used.clone()).ok()?,
                    })
                })
                .collect();
            if model.is_object()
                || duration.is_some()
                || started_at.is_some()
                || metrics.is_some()
                || !subagents.is_empty()
                || block["providerTurnId"].is_string()
                || block["executionCwd"].is_string()
                || block["checkpointTurnId"].is_string()
                || block["nativeReplyId"].is_string()
                || joined_turn.is_some()
            {
                turns.insert(
                    offset + prompt + 1,
                    crate::agent::TurnInfo {
                        joined_turn,
                        checkouts: serde_json::from_value(block["checkoutVisits"].clone())
                            .unwrap_or_default(),
                        execution_cwd: block["executionCwd"].as_str().map(str::to_owned),
                        provider_turn_id: block["providerTurnId"].as_str().map(str::to_owned),
                        request_id: block["appRequestId"].as_str().map(str::to_owned),
                        checkpoint_turn_id: block["checkpointTurnId"].as_str().map(str::to_owned),
                        reply_id: block["nativeReplyId"].as_str().map(str::to_owned),
                        provider: model["harness"].as_str().unwrap_or("").into(),
                        model: model["name"].as_str().unwrap_or("").into(),
                        model_id: model["id"].as_str().map(str::to_owned),
                        resolved_model: model["resolvedId"].as_str().map(str::to_owned),
                        duration_ms: duration.unwrap_or(0),
                        duration_known: duration.is_some(),
                        started_at,
                        completed_at: started_at
                            .and_then(|at| at.checked_add(duration.unwrap_or(0))),
                        metrics,
                        subagents,
                        stopped: block["nativeStopped"] == true,
                        stop_reason: block.get("nativeStopReason").and_then(|value| {
                            serde_json::from_value::<crate::agent::StopReason>(value.clone()).ok()
                        }),
                    },
                );
            }
        }
        offset += rows.len();
    }
    Ok(turns)
}

impl Store {
    /// Open the same sessions, notes and reminders as the desktop app. Only a
    /// brand-new file gets the full schema; an existing one is never migrated
    /// and only gains the team tables the desktop app restores on every open.
    pub fn open_natsu(path: &Path) -> Result<Self, String> {
        Self::open_shared(path, false, None)
    }
    pub fn read_natsu(path: &Path) -> Result<Self, String> {
        Self::open_shared(path, true, None)
    }
    #[cfg(test)]
    pub(crate) fn read_natsu_with_preferences_for_test(
        path: &Path,
        preferences: std::sync::Arc<crate::desktop_preferences::DesktopPreferences>,
    ) -> Result<Self, String> {
        Self::open_shared(path, true, Some(preferences))
    }
    #[cfg(test)]
    pub(crate) fn open_natsu_with_preferences_for_test(
        path: &Path,
        preferences: std::sync::Arc<crate::desktop_preferences::DesktopPreferences>,
    ) -> Result<Self, String> {
        Self::open_shared(path, false, Some(preferences))
    }
    fn open_shared(
        path: &Path,
        read_only: bool,
        preferences: Option<std::sync::Arc<crate::desktop_preferences::DesktopPreferences>>,
    ) -> Result<Self, String> {
        let memory = path == Path::new(":memory:");
        let exists = !memory && path.exists();
        if !read_only && !exists {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let flags = if read_only {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
        };
        let conn = sql(Connection::open_with_flags(path, flags))?;
        sql(conn.busy_timeout(std::time::Duration::from_secs(5)))?;
        sql(conn.execute_batch("PRAGMA foreign_keys=ON;"))?;
        if !read_only {
            wal::bound(&conn)?;
        }
        if !exists && !read_only {
            sql(conn.execute_batch("PRAGMA journal_mode=WAL;"))?;
            let tx = sql(conn.unchecked_transaction())?;
            sql(tx.execute_batch(include_str!("shared_schema.sql")))?;
            sql(tx.commit())?;
        }
        let columns = sql(sql(conn.prepare("PRAGMA table_info(sessions)"))?
            .query_map([], |r| r.get::<_, String>(1)))?
        .collect::<rusqlite::Result<HashSet<_>>>()
        .map_err(|e| e.to_string())?;
        for required in [
            "id",
            "cwd",
            "harness",
            "model",
            "model_settings",
            "runtime_mode",
            "title",
            "provider_session_id",
            "blocks_json",
            "created_at",
            "updated_at",
        ] {
            if !columns.contains(required) {
                return Err(format!(
                    "Unsupported Natsu database: missing sessions.{required}. No schema changes were made."
                ));
            }
        }
        if !read_only {
            // The tables the desktop app restores on every open, so Swarm and
            // the team sidebar work on a file only GPUI has opened since.
            super::teams::ensure_shared_schema(&conn, &columns)?;
            super::terminal_control::init(&conn)?;
        }
        let search_backfill = (!read_only
            && !memory
            && has_table(&conn, "session_search_text")?
            && has_table(&conn, "session_search_fts")?)
        .then(|| search_index::SearchBackfillHandle::spawn(path.to_path_buf()));
        let (extras, extras_db) = settings::open(path, read_only)?;
        let store = Self {
            conn,
            path: path.into(),
            shared: Some(Shared {
                new_chats: RefCell::default(),
                columns,
                ids: RefCell::new(HashMap::new()),
                extras: RefCell::new(extras),
                extras_db,
                snapshots: RefCell::new(HashMap::new()),
                contribution_starts: RefCell::default(),
                windows: RefCell::new(HashMap::new()),
                indexed_windows: RefCell::new(HashMap::new()),
                numbered: RefCell::default(),
                queues: RefCell::new(HashMap::new()),
                account_source: RefCell::new(None),
                preferences: preferences.unwrap_or_else(|| {
                    std::sync::Arc::new(
                        path.parent()
                            .filter(|_| !memory)
                            .map(crate::desktop_preferences::DesktopPreferences::load)
                            .unwrap_or_default(),
                    )
                }),
                read_only,
                wal_reported: Cell::new(0),
                search_backfill,
            }),
        };
        // Register only identities here. No blocks_json is read at startup.
        let mut query = sql(store.conn.prepare("SELECT id FROM sessions"))?;
        for id in sql(query.query_map([], |r| r.get::<_, String>(0)))? {
            store.shared_register(&sql(id)?)?;
        }
        drop(query);
        // A removal a crash interrupted, here or in the desktop app.
        if let Err(error) = store.reconcile_worktree_removals() {
            eprintln!("Worktree removal recovery will retry on the next launch: {error}");
        }
        Ok(store)
    }
    pub fn uses_natsu_schema(&self) -> bool {
        self.shared.is_some()
    }
    /// Where native-only tables live: the sidecar beside a desktop database,
    /// which the desktop schema never sees, or a prototype database itself.
    pub(super) fn native_db(&self) -> Option<&Connection> {
        match &self.shared {
            Some(shared) => shared.extras_db.as_ref(),
            None => Some(&self.conn),
        }
    }
    /// A read-only snapshot of desktop preferences, shared by this store's
    /// consumers. Reopening the store refreshes it without per-message WebKit I/O.
    pub fn desktop_preferences(&self) -> Option<&crate::desktop_preferences::DesktopPreferences> {
        self.shared
            .as_ref()
            .map(|shared| shared.preferences.as_ref())
    }

    pub(super) fn shared_search_reader(&self) -> Result<Self, String> {
        Self::open_shared(
            &self.path,
            true,
            self.shared
                .as_ref()
                .map(|shared| shared.preferences.clone()),
        )
    }

    /// Resolve only a persisted identity; unlike CLI handle parsing this never
    /// treats a stale numeric-looking desktop ID as an existing session.
    pub fn resolve_existing_session_id(&self, id: &str) -> Option<i64> {
        if self.shared.is_some() {
            let exists = self
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1)",
                    [id],
                    |r| r.get::<_, bool>(0),
                )
                .ok()?;
            return exists.then(|| self.shared_register(id).ok()).flatten();
        }
        let id = id.parse::<i64>().ok()?;
        self.sessions()
            .ok()?
            .iter()
            .any(|s| s.id == id)
            .then_some(id)
    }
    /// UI handles are stable hashes; the database always retains its original IDs.
    pub fn persisted_session_id(&self, id: i64) -> Result<String, String> {
        if id < 0 {
            if let Some(remote) = self.remote_session(id)? {
                return Ok(format!(
                    "remote:{}:{}",
                    remote.project.environment_id,
                    remote.session_id.unwrap_or_else(|| id.to_string())
                ));
            }
        }
        if let Some(shared) = &self.shared {
            shared
                .ids
                .borrow()
                .get(&id)
                .cloned()
                .ok_or_else(|| "Session no longer exists".into())
        } else {
            Ok(id.to_string())
        }
    }
    pub fn resolve_session_id(&self, id: &str) -> Result<i64, String> {
        if let Some(shared) = &self.shared {
            if let Some((key, _)) = shared
                .ids
                .borrow()
                .iter()
                .find(|(_, value)| value.as_str() == id)
            {
                return Ok(*key);
            }
            if sql(self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1)",
                [id],
                |r| r.get::<_, bool>(0),
            ))? {
                return self.shared_register(id);
            }
        }
        id.parse::<i64>().map_err(|_| "Unknown session ID".into())
    }
    pub(super) fn shared_register(&self, id: &str) -> Result<i64, String> {
        let key = handle(id);
        let mut ids = self.shared.as_ref().unwrap().ids.borrow_mut();
        if ids.get(&key).is_some_and(|existing| existing != id) {
            return Err("Session identity collision; the database has not been modified".into());
        }
        ids.insert(key, id.into());
        Ok(key)
    }
    pub(super) fn shared_writable(&self) -> Result<(), String> {
        if self.shared.as_ref().unwrap().read_only {
            Err("This Natsu store is read-only".into())
        } else {
            Ok(())
        }
    }
    pub(super) fn shared_field(&self, name: &str, fallback: &str) -> String {
        if self.shared.as_ref().unwrap().columns.contains(name) {
            name.into()
        } else {
            fallback.into()
        }
    }
    pub(super) fn shared_has_column(&self, name: &str) -> bool {
        self.shared
            .as_ref()
            .is_some_and(|shared| shared.columns.contains(name))
    }
    pub(super) fn shared_has_index(&self, name: &str) -> Result<bool, String> {
        sql(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name=?1)",
            [name],
            |r| r.get::<_, bool>(0),
        ))
    }
    pub(super) fn shared_patch(&self, id: i64, fields: &[(&str, Value)]) -> Result<(), String> {
        self.shared_writable()?;
        let id = self.persisted_session_id(id)?;
        let fields: Vec<_> = fields
            .iter()
            .filter(|(name, _)| self.shared.as_ref().unwrap().columns.contains(*name))
            .collect();
        if fields.is_empty() {
            return Ok(());
        }
        let updates = fields
            .iter()
            .enumerate()
            .map(|(ix, (name, _))| format!("{name}=?{}", ix + 2))
            .collect::<Vec<_>>()
            .join(",");
        let mut values = vec![rusqlite::types::Value::Text(id)];
        values.extend(fields.iter().map(|(_, v)| match v {
            Value::Null => rusqlite::types::Value::Null,
            Value::Bool(v) => rusqlite::types::Value::Integer(i64::from(*v)),
            Value::Number(v) => rusqlite::types::Value::Integer(v.as_i64().unwrap_or(i64::MAX)),
            Value::String(v) => rusqlite::types::Value::Text(v.clone()),
            v => rusqlite::types::Value::Text(v.to_string()),
        }));
        sql(self.conn.execute(
            &format!("UPDATE sessions SET {updates} WHERE id=?1"),
            rusqlite::params_from_iter(values),
        ))?;
        if fields
            .iter()
            .any(|(name, value)| *name == "archived" && value == false)
        {
            self.schedule_search();
        }
        Ok(())
    }
    pub(crate) fn shared_extra_setting(&self, key: &str) -> Option<String> {
        self.shared
            .as_ref()
            .and_then(|shared| shared.extras.borrow().get(key).cloned())
    }
    pub(super) fn shared_setting(&self, key: &str) -> Result<Option<String>, String> {
        if let Some((id, message)) = key
            .strip_prefix("mono-delivered:")
            .and_then(|v| v.split_once(':'))
        {
            if let Ok(id) = id.parse::<i64>() {
                if self.shared_delivered(id, message)? {
                    return Ok(Some("1".into()));
                }
            }
        }
        Ok(self
            .shared
            .as_ref()
            .unwrap()
            .extras
            .borrow()
            .get(key)
            .cloned())
    }
    pub(super) fn shared_save_setting(&self, key: &str, value: &str) -> Result<(), String> {
        self.shared_writable()?;
        let shared = self.shared.as_ref().unwrap();
        if shared
            .extras
            .borrow()
            .get(key)
            .is_some_and(|old| old == value)
        {
            return Ok(());
        }
        if let Some(conn) = &shared.extras_db {
            sql(conn.execute(
                "INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![key, value],
            ))?;
        }
        // Publish only committed values. A failed save must remain retryable.
        shared.extras.borrow_mut().insert(key.into(), value.into());
        Ok(())
    }
    pub(super) fn shared_save_settings_batch(
        &self,
        entries: &[(String, String)],
    ) -> Result<(), String> {
        self.shared_writable()?;
        let shared = self.shared.as_ref().unwrap();
        let pending: Vec<(&str, &str)> = {
            let extras = shared.extras.borrow();
            entries
                .iter()
                .filter(|(key, value)| extras.get(key.as_str()).is_none_or(|old| old != value))
                .map(|(key, value)| (key.as_str(), value.as_str()))
                .collect()
        };
        if pending.is_empty() {
            return Ok(());
        }
        if let Some(conn) = &shared.extras_db {
            let tx = sql(rusqlite::Transaction::new_unchecked(
                conn,
                rusqlite::TransactionBehavior::Immediate,
            ))?;
            {
                let mut stmt = sql(tx.prepare(
                    "INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                ))?;
                for &(key, value) in &pending {
                    sql(stmt.execute(params![key, value]))?;
                }
            }
            sql(tx.commit())?;
        }
        // Publish only committed values. A failed save must remain retryable.
        let mut extras = shared.extras.borrow_mut();
        for (key, value) in pending {
            extras.insert(key.into(), value.into());
        }
        Ok(())
    }
    /// Every listable session, team members included: the native shell keeps
    /// Orchestrator workers and swarm members on their lead's rail itself, and
    /// must still be able to open them after a restart.
    pub(super) fn shared_sessions(&self) -> Result<Vec<Session>, String> {
        self.shared_session_index(SessionIndex::All)
    }
    pub(super) fn shared_session_index(&self, index: SessionIndex) -> Result<Vec<Session>, String> {
        let hide_team_members = matches!(index, SessionIndex::WithoutTeamMembers);
        let legacy_history = match index {
            // Never inspect a blob for a preview. Assume history when the
            // database lacks the flag, so old sessions aren't treated as drafts.
            SessionIndex::WorkspacePreview => "1",
            _ => "CASE WHEN blocks_json!='[]' THEN 1 ELSE 0 END",
        };
        let columns = [
            "id",
            "title",
            "harness",
            "cwd",
            "provider_session_id",
            "updated_at",
        ]
        .into_iter()
        .map(str::to_string)
        .chain(
            [
                ("has_user_message", legacy_history),
                ("archived", "0"),
                ("pinned", "0"),
                ("linked_work_item_json", "NULL"),
                ("sidebar_hidden", "0"),
            ]
            .into_iter()
            .map(|(name, default)| self.shared_field(name, default)),
        )
        .collect::<Vec<_>>()
        .join(",");
        let index = if sql(self.conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='sessions_cwd_cover_idx')",[],|r|r.get::<_,bool>(0)))? {
            " INDEXED BY sessions_cwd_cover_idx"
        } else { "" };
        let mut filters = vec!["1=1".to_string()];
        if self.shared.as_ref().unwrap().columns.contains("inbox_ask") {
            filters.push("id NOT IN (SELECT id FROM sessions WHERE inbox_ask IS NOT NULL)".into());
        }
        // Team members never recover hidden launches: the desktop list omits
        // them, so their launches stay out of both sidebars.
        let mut team = HashSet::new();
        if has_table(&self.conn, "orchestration_workers")? {
            if hide_team_members {
                filters.push("id NOT IN (SELECT session_id FROM orchestration_workers)".into());
            } else {
                let mut query = sql(self
                    .conn
                    .prepare("SELECT session_id FROM orchestration_workers"))?;
                team = sql(query.query_map([], |r| r.get::<_, String>(0)))?
                    .collect::<rusqlite::Result<_>>()
                    .map_err(|e| e.to_string())?;
            }
        }
        let mut query = sql(self.conn.prepare(&format!(
            "SELECT {columns} FROM sessions{index} WHERE {} ORDER BY updated_at DESC,id",
            filters.join(" AND ")
        )))?;
        let mut rows = sql(query.query([]))?;
        let mut result = Vec::new();
        let mut hidden = HashSet::new();
        let mut originals = HashMap::new();
        while let Some(row) = sql(rows.next())? {
            let original: String = sql(row.get(0))?;
            let id = self.shared_register(&original)?;
            if sql(row.get::<_, bool>(10))? {
                hidden.insert(id);
            }
            originals.insert(id, original);
            result.push(Session {
                id,
                title: sql(row.get(1))?,
                provider: sql(row.get(2))?,
                cwd: sql(row.get(3))?,
                provider_id: sql(row.get(4))?,
                updated_at: sql(row.get::<_, i64>(5))?.max(0) as u64,
                has_messages: sql(row.get(6))?,
                archived: sql(row.get(7))?,
                pinned: sql(row.get(8))?,
                work_item: sql(row.get::<_, Option<String>>(9))?.and_then(|raw| parse(&raw).ok()),
            });
        }
        // Keep the source sidebar's compatibility exception for hidden
        // /operator launches. A Mono's own hidden conversation cannot be a
        // listed caller. The UI also checks project/worktree and Mono scope.
        let shown: HashMap<_, _> = result
            .iter()
            .filter(|s| {
                !hidden.contains(&s.id) && s.has_messages && !team.contains(&originals[&s.id])
            })
            .map(|s| (originals[&s.id].clone(), s.cwd.clone()))
            .collect();
        let shown_ids = shown.keys().cloned().collect();
        result.retain(|s| {
            !hidden.contains(&s.id)
                || started_caller(&originals[&s.id], &shown_ids)
                    .is_some_and(|caller| shown[caller] == s.cwd)
        });
        Ok(result)
    }
    pub(super) fn shared_create(&self, provider: &str, cwd: &str) -> Result<Session, String> {
        self.shared_create_named(provider, cwd, &crate::accounts::request_id())
            .map(|(session, _)| session)
    }
    pub(super) fn shared_create_named(
        &self,
        provider: &str,
        cwd: &str,
        original: &str,
    ) -> Result<(Session, bool), String> {
        self.shared_writable()?;
        let label = crate::provider::Kind::parse(provider)
            .ok_or_else(|| format!("Unknown provider: {provider}"))?
            .label();
        let id = self.shared_register(original)?;
        let exists: bool = sql(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1)",
            [original],
            |row| row.get(0),
        ))?;
        if exists {
            let existing = self
                .shared_sessions()?
                .into_iter()
                .find(|s| s.id == id)
                .ok_or("The session created by this request was removed")?;
            if existing.provider != provider
                || crate::files::path_key(&existing.cwd) != crate::files::path_key(cwd)
            {
                return Err("Request ID was already used for another session".into());
            }
            return Ok((existing, false));
        }
        let summary = Self::blank_chat(id, provider, label, cwd);
        self.insert_chat(&summary)?;
        Ok((summary, true))
    }

    fn blank_chat(id: i64, provider: &str, label: &str, cwd: &str) -> Session {
        Session {
            id,
            title: format!("New {label} session"),
            provider: provider.into(),
            cwd: cwd.into(),
            provider_id: None,
            has_messages: false,
            updated_at: crate::time::now_ms(),
            archived: false,
            pinned: false,
            work_item: None,
        }
    }

    fn insert_chat(&self, chat: &Session) -> Result<(), String> {
        let original = self.persisted_session_id(chat.id)?;
        let now = crate::time::now_ms().min(i64::MAX as u64) as i64;
        sql(self.conn.execute("INSERT INTO sessions(id,cwd,harness,model,model_settings,runtime_mode,title,blocks_json,created_at,updated_at)
            VALUES(?1,?2,?3,?4,'{}','supervised',?5,'[]',?6,?6)",
            params![original,chat.cwd,chat.provider,format!("{}:default",chat.provider),chat.title,now]))?;
        Ok(())
    }

    /// Reserve a stable tab handle without adding a blank chat to desktop history.
    /// Remote sessions have their own host/outbox lifecycle.
    pub fn new_chat(&self, provider: &str, cwd: &str) -> Result<Session, String> {
        let Some(shared) = &self.shared else {
            return self.create(provider, cwd);
        };
        if cwd.starts_with("remote://") {
            return self.create(provider, cwd);
        }
        self.shared_writable()?;
        let label = crate::provider::Kind::parse(provider)
            .ok_or_else(|| format!("Unknown provider: {provider}"))?
            .label();
        let id = self.shared_register(&crate::accounts::request_id())?;
        let summary = Self::blank_chat(id, provider, label, cwd);
        shared.new_chats.borrow_mut().insert(
            id,
            NewChat {
                summary: summary.clone(),
                settings: None,
            },
        );
        Ok(summary)
    }

    fn new_chats(&self) -> &RefCell<HashMap<i64, NewChat>> {
        &self.shared.as_ref().unwrap().new_chats
    }

    /// Run inside the first transcript/queue transaction. Leave the reservation
    /// intact until commit so a failed write can be retried under the same ID.
    fn insert_new_chat(&self, id: i64) -> Result<(), String> {
        let chats = self.new_chats().borrow();
        if let Some(chat) = chats.get(&id) {
            self.insert_chat(&chat.summary)?;
        }
        Ok(())
    }

    fn commit_chat_write(&self, id: i64, tx: rusqlite::Transaction<'_>) -> Result<(), String> {
        if let Some(settings) = self
            .new_chats()
            .borrow()
            .get(&id)
            .and_then(|chat| chat.settings.as_ref())
        {
            self.shared_save_agent_preferences(id, settings)?;
        }
        sql(tx.commit())?;
        #[cfg(test)]
        after_commit();
        self.new_chats().borrow_mut().remove(&id);
        Ok(())
    }

    pub(super) fn shared_title(&self, id: i64, title: &str) -> Result<(), String> {
        if let Some(chat) = self.new_chats().borrow_mut().get_mut(&id) {
            chat.summary.title = title.into();
            return Ok(());
        }
        self.shared_patch(id, &[("title", json!(title))])
    }

    pub(super) fn shared_agent(&self, id: i64) -> Result<Option<Settings>, String> {
        self.shared_agent_with_blocks(id, None)
    }
    fn shared_agent_with_blocks(
        &self,
        id: i64,
        blocks: Option<&mut Vec<Value>>,
    ) -> Result<Option<Settings>, String> {
        if let Some(chat) = self.new_chats().borrow().get(&id) {
            return Ok(chat.settings.clone());
        }
        let fields = ["harness", "model", "model_settings", "runtime_mode"]
            .into_iter()
            .map(str::to_owned)
            .chain(
                ["worktree_cwd", "worktree_removed", "provider_account_id"]
                    .into_iter()
                    .map(|name| self.shared_field(name, "NULL")),
            )
            .chain([
                "cwd".to_owned(),
                "provider_session_id".to_owned(),
                self.shared_field(
                    "has_user_message",
                    "CASE WHEN blocks_json!='[]' THEN 1 ELSE 0 END",
                ),
            ])
            .collect::<Vec<_>>()
            .join(",");
        let raw = sql(self
            .conn
            .query_row(
                &format!("SELECT {fields} FROM sessions WHERE id=?1"),
                [self.persisted_session_id(id)?],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<bool>>(5)?,
                        r.get::<_, Option<String>>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, Option<String>>(8)?,
                        r.get::<_, bool>(9)?,
                    ))
                },
            )
            .optional())?;
        let Some((
            provider,
            model,
            controls,
            access,
            cwd,
            removed,
            account,
            project,
            provider_id,
            has_messages,
        )) = raw
        else {
            return Ok(None);
        };
        let mut controls: HashMap<String, String> = parse(&controls)?;
        let mut settings: Settings = self
            .shared_setting(&format!("agent:{id}"))?
            .map(|raw| parse(&raw))
            .transpose()?
            .unwrap_or_default();
        let older = self.shared_older(id)?;
        if older.is_some() {
            // These count from a window an earlier launch chose. The blocks
            // hold every receipt, numbered from this one.
            settings.turns.clear();
        }
        settings.model = super::monocode_import::native_model(&model, &provider);
        // A prior native launch may have created an untouched default blank.
        // Seed only that blank, never a saved or resumed conversation's model.
        let default_controls = controls.iter().all(|(key, value)| {
            (key == "fast" && value == "false") || (key == "serviceTier" && value == "default")
        });
        if settings.model.is_none()
            && default_controls
            && settings.revision == 0
            && !has_messages
            && provider_id.is_none()
        {
            if let Some(defaults) = self
                .desktop_preferences()
                .and_then(|preferences| preferences.session_defaults(&provider, &project))
            {
                settings.model = defaults.model;
                controls = defaults.model_settings;
            }
        }
        settings.access = crate::agent::AccessMode::from_id(&access);
        settings.effort = [
            "effort",
            "reasoning",
            "reasoningEffort",
            "reasoning_effort",
            "variant",
        ]
        .into_iter()
        .find_map(|key| controls.get(key).cloned());
        settings.fast = controls.get("fast").is_some_and(|v| v == "true");
        settings.service_tier = controls.get("serviceTier").cloned();
        settings.thinking = controls.get("thinking").and_then(|s| s.parse().ok());
        settings.model_settings = controls;
        // A move commits to the main DB before the next composer save.
        // Older sidecar revisions cannot restore the former binding.
        if let Some((_, _, revision)) = self.workspace_boundary(id)? {
            if settings.revision < revision {
                settings.usage_grant = None;
                if let Some(limit) = settings.usage_limit.as_mut() {
                    limit.resume_at_reset = false;
                }
            }
            settings.revision = settings.revision.max(revision);
        }
        settings.worktree_cwd = cwd;
        settings.worktree_removed = removed.unwrap_or(false);
        settings.account.id = account.unwrap_or_else(|| crate::accounts::DEFAULT.into());
        // Desktop blocks are authoritative. Native-only legacy metadata remains
        // available, but cannot override a saved desktop turn's identity/time.
        let mut owned_blocks;
        let blocks: &mut Vec<Value> = match blocks {
            Some(blocks) => blocks,
            None => {
                owned_blocks = self.shared_blocks(id)?;
                &mut owned_blocks
            }
        };
        // Turns an earlier build saved without agy's usage. A remote session's
        // conversation file is on the other machine.
        if provider == "antigravity" {
            if let Some(conversation) = provider_id.as_deref() {
                if self.remote_session(id).ok().flatten().is_none() {
                    super::antigravity_turns::backfill(blocks, conversation);
                }
            }
        }
        settings.operator_enabled |=
            older.is_some_and(|older| older.operator) || blocks.iter().any(grants_operator);
        for (turn, source) in project_turns(blocks)? {
            let info = settings.turns.entry(turn).or_default();
            if !source.checkouts.is_empty() {
                info.checkouts = source.checkouts;
            }
            if source.execution_cwd.is_some() {
                info.execution_cwd = source.execution_cwd;
            }
            if !source.provider.is_empty() {
                info.provider = source.provider;
            }
            if !source.model.is_empty() {
                info.model = source.model;
            }
            if source.model_id.is_some() {
                info.model_id = source.model_id;
            }
            if source.resolved_model.is_some() {
                info.resolved_model = source.resolved_model;
            }
            if source.provider_turn_id.is_some() {
                info.provider_turn_id = source.provider_turn_id;
            }
            if source.reply_id.is_some() {
                info.reply_id = source.reply_id;
            }
            if source.joined_turn.is_some() {
                info.joined_turn = source.joined_turn;
            }
            if source.duration_known {
                info.duration_ms = source.duration_ms;
                info.duration_known = true;
            }
            if source.started_at.is_some() {
                info.started_at = source.started_at;
                info.completed_at = source.completed_at;
            }
            if source.metrics.is_some() {
                info.metrics = source.metrics;
            }
            if !source.subagents.is_empty() {
                info.subagents = source.subagents;
            }
        }
        Ok(Some(settings))
    }
    pub(super) fn shared_save_agent(&self, id: i64, settings: &Settings) -> Result<(), String> {
        if let Some(chat) = self.new_chats().borrow_mut().get_mut(&id) {
            chat.settings = Some(settings.clone());
            return Ok(());
        }
        self.shared_save_turns(id, &settings.turns)?;
        self.shared_save_agent_preferences(id, settings)
    }
    /// Preference-only updates for validated operations which already preserve
    /// their source transcript inside a surrounding transaction (rewind and
    /// worktree cleanup). These must not re-save or re-index turn receipts.
    pub(super) fn shared_save_agent_preferences(
        &self,
        id: i64,
        settings: &Settings,
    ) -> Result<(), String> {
        let current = self.shared_agent(id)?.unwrap_or_default();
        self.shared_save_agent_preferences_with_controls(id, settings, current.model_settings)
    }
    fn shared_save_agent_preferences_with_controls(
        &self,
        id: i64,
        settings: &Settings,
        mut controls: HashMap<String, String>,
    ) -> Result<(), String> {
        controls.extend(settings.model_settings.clone());
        let effort_key = [
            "effort",
            "reasoning",
            "reasoningEffort",
            "reasoning_effort",
            "variant",
        ]
        .into_iter()
        .find(|key| controls.contains_key(*key))
        .unwrap_or("effort");
        if let Some(effort) = &settings.effort {
            controls.insert(effort_key.into(), effort.clone());
        } else {
            controls.remove(effort_key);
        }
        controls.insert("fast".into(), settings.fast.to_string());
        if let Some(tier) = &settings.service_tier {
            controls.insert("serviceTier".into(), tier.clone());
        }
        if let Some(thinking) = settings.thinking {
            controls.insert("thinking".into(), thinking.to_string());
        }
        let mut fields = vec![
            ("model_settings", json!(encode(&controls)?)),
            ("runtime_mode", json!(settings.access.id())),
            ("worktree_cwd", json!(settings.worktree_cwd)),
            ("worktree_removed", json!(settings.worktree_removed)),
            ("provider_account_id", json!(settings.account.id)),
        ];
        let (provider, saved_model): (String, String) = sql(self.conn.query_row(
            "SELECT harness,model FROM sessions WHERE id=?1",
            [self.persisted_session_id(id)?],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ))?;
        if settings.model != super::monocode_import::native_model(&saved_model, &provider) {
            let model = settings.model.as_deref().unwrap_or("default");
            let model = if provider == "claude" {
                model.strip_prefix("claude-").unwrap_or(model)
            } else {
                model
            };
            fields.push(("model", json!(format!("{provider}:{model}"))));
        }
        self.shared_patch(id, &fields)?;
        self.shared_save_setting(&format!("agent:{id}"), &encode(settings)?)
    }
    /// Add native turn receipts to their original desktop prompt objects.
    /// Unknown rich fields and existing provenance are retained verbatim.
    fn shared_save_turns(
        &self,
        id: i64,
        turns: &HashMap<usize, crate::agent::TurnInfo>,
    ) -> Result<(), String> {
        if turns.is_empty() {
            return Ok(());
        }
        self.shared_writable()?;
        let shared = self.shared.as_ref().unwrap();
        let cache = ChatCacheRollback::new(shared);
        let tx = self.shared_immediate_tx()?;
        let mut blocks = self.shared_blocks(id)?;
        if !self.shared_revision_matches(id, &blocks) {
            return Err("This conversation changed in another window. Reopen it before saving; its data was preserved.".into());
        }
        let changed = self.shared_apply_turns(id, &mut blocks, turns)?;
        if changed {
            self.shared_store_blocks(id, &blocks)?;
        }
        sql(tx.commit())?;
        cache.keep();
        if changed {
            shared
                .snapshots
                .borrow_mut()
                .insert(id, HistoryRevision::of(&blocks));
            shared.indexed_windows.borrow_mut().remove(&id);
        }
        Ok(())
    }
    /// Fill in what each prompt's block lacks of its turn's receipt.
    fn shared_apply_turns(
        &self,
        id: i64,
        blocks: &mut [Value],
        turns: &HashMap<usize, crate::agent::TurnInfo>,
    ) -> Result<bool, String> {
        let (session_provider, session_model): (String, String) = sql(self.conn.query_row(
            "SELECT harness,model FROM sessions WHERE id=?1",
            [self.persisted_session_id(id)?],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ))?;
        let mut offset = 0;
        let mut changed = false;
        for block in blocks {
            let rows = blocks::project(std::slice::from_ref(block))?;
            let turn = rows
                .iter()
                .rposition(Row::is_prompt)
                .map(|prompt| offset + prompt + 1);
            offset += rows.len();
            let Some(info) = turn.and_then(|turn| turns.get(&turn)) else {
                continue;
            };
            let mut fields = Vec::new();
            if !info.provider.is_empty() && (!info.model.is_empty() || info.model_id.is_some()) {
                let mut model = json!({"harness":info.provider});
                if !info.model.is_empty() {
                    model["name"] = json!(info.model);
                }
                if let Some(id) = &info.model_id {
                    model["id"] = json!(if info.provider == session_provider
                        && super::monocode_import::native_model(&session_model, &session_provider)
                            .as_ref()
                            == Some(id)
                    {
                        session_model.clone()
                    } else if id.starts_with(&format!("{}:", info.provider)) {
                        id.clone()
                    } else {
                        format!("{}:{id}", info.provider)
                    });
                }
                if let Some(id) = &info.resolved_model {
                    let prefix = format!("{}:", info.provider);
                    let id = id.strip_prefix(&prefix).unwrap_or(id);
                    model["resolvedId"] = json!(format!("{prefix}{id}"));
                }
                fields.push(("turnModel", model));
            }
            if !info.checkouts.is_empty() {
                fields.push(("checkoutVisits", json!(info.checkouts)));
            }
            if let Some(cwd) = &info.execution_cwd {
                fields.push(("executionCwd", json!(cwd)));
            }
            if info.has_duration() {
                fields.push(("durationMs", json!(info.duration_ms)));
            }
            if let Some(id) = &info.provider_turn_id {
                fields.push(("providerTurnId", json!(id)));
            }
            if let Some(id) = &info.checkpoint_turn_id {
                fields.push(("checkpointTurnId", json!(id)));
            }
            if let Some(id) = &info.reply_id {
                fields.push(("nativeReplyId", json!(id)));
            }
            // Native stops leave no transcript block, unlike Tauri's "Stopped"
            // notice, so the receipt carries them for completion reports.
            if info.stopped {
                fields.push(("nativeStopped", json!(true)));
                if let Some(reason) = info.stop_reason {
                    fields.push(("nativeStopReason", json!(reason.id())));
                }
            }
            if let Some(at) = info.started_at {
                // A native root prompt is written with its send time before
                // its turn receipt arrives; the desktop schema calls it startedAt.
                // A message sent after that start is a steer, never its root.
                if block["id"]
                    .as_str()
                    .is_some_and(|id| id.starts_with("gpui-"))
                    && block["startedAt"].is_null()
                    && block["sentAt"]
                        .as_u64()
                        .is_none_or(|sent| at.saturating_add(START_SLACK_MS) >= sent)
                {
                    block["startedAt"] = json!(at);
                    if block["sentAt"].as_u64() == Some(at) {
                        block.as_object_mut().unwrap().remove("sentAt");
                    }
                    changed = true;
                }
            }
            if let Some(metrics) = info.metrics.filter(|metrics| metrics.reported()) {
                let mut value = json!({"inputTokens":metrics.input_tokens,
                    "outputTokens":metrics.output_tokens,"cacheReadTokens":metrics.cache_read_tokens,
                    "cacheWriteTokens":metrics.cache_write_tokens,"cacheHitPercent":metrics.cache_hit_percent});
                if let Some(wait) = metrics.first_token_ms {
                    value["firstTokenMs"] = json!(wait);
                }
                if metrics.output_speed().is_some() {
                    value["timedOutputTokens"] = json!(metrics.timed_output_tokens);
                    value["timedOutputMs"] = json!(metrics.timed_output_ms);
                }
                fields.push(("turnMetrics", value));
            }
            let subagents: Vec<Value> = info
                .subagents
                .iter()
                .filter(|used| used.metrics.reported())
                .map(|used| {
                    let own = info.resolved_model.as_ref().or(info.model_id.as_ref());
                    let prefix = format!("{}:", info.provider);
                    let model = used.model.as_ref().or(own).map(|id| {
                        let id = id.strip_prefix(&prefix).unwrap_or(id);
                        format!("{prefix}{id}")
                    });
                    json!({"model":model,"inputTokens":used.metrics.input_tokens,
                        "outputTokens":used.metrics.output_tokens,
                        "cacheReadTokens":used.metrics.cache_read_tokens,
                        "cacheWriteTokens":used.metrics.cache_write_tokens})
                })
                .collect();
            if !subagents.is_empty() {
                fields.push(("subagentMetrics", json!(subagents)));
            }
            for (key, value) in fields {
                if block[key].is_null() {
                    block[key] = value;
                    changed = true;
                } else if key == "checkoutVisits" {
                    // The execution visit is saved before the provider starts.
                    // Later tool calls and native decisions can only append to
                    // that same root. A stale composer save must not erase them.
                    if let (Some(saved), Some(incoming)) =
                        (block[key].as_array_mut(), value.as_array())
                    {
                        if !saved.is_empty() && saved.first() == incoming.first() {
                            for visit in incoming.iter().skip(1) {
                                if visit["tool"].is_string() && !saved.contains(visit) {
                                    saved.push(visit.clone());
                                    changed = true;
                                }
                            }
                        }
                    }
                } else if matches!(key, "turnModel" | "turnMetrics") {
                    if let (Some(saved), Some(incoming)) =
                        (block[key].as_object_mut(), value.as_object())
                    {
                        for (name, value) in incoming {
                            // Of the metrics only the timing can arrive later.
                            let late = key == "turnModel" || name.starts_with("timedOutput");
                            if late && !saved.contains_key(name) {
                                saved.insert(name.clone(), value.clone());
                                changed = true;
                            }
                        }
                    }
                }
            }
        }
        Ok(changed)
    }
    pub(super) fn shared_context(&self, id: i64) -> Result<Option<Usage>, String> {
        if self.new_chats().borrow().contains_key(&id) {
            return Ok(None);
        }
        let fields = format!(
            "{},{}",
            self.shared_field("context_used", "NULL"),
            self.shared_field("context_window", "NULL")
        );
        let (used, window) = sql(self.conn.query_row(
            &format!("SELECT {fields} FROM sessions WHERE id=?1"),
            [self.persisted_session_id(id)?],
            |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?)),
        ))?;
        Ok(used.filter(|u| *u >= 0).map(|used| Usage {
            used: used as u64,
            window: window.filter(|w| *w > 0).map(|w| w as u64),
        }))
    }
    fn shared_blob_blocks(&self, original: &str) -> Result<Vec<Value>, String> {
        let raw: String = sql(self.conn.query_row(
            "SELECT blocks_json FROM sessions WHERE id=?1",
            [original],
            |r| r.get(0),
        ))?;
        #[cfg(test)]
        BLOB_DECODES.with(|count| count.set(count.get() + 1));
        parse(&raw)
    }
    pub(super) fn shared_data_version(&self) -> Result<i64, String> {
        sql(self
            .conn
            .query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0)))
    }
    fn shared_revision_matches(&self, id: i64, blocks: &[Value]) -> bool {
        let shared = self.shared.as_ref().unwrap();
        if let Some(state) = shared.indexed_windows.borrow().get(&id) {
            if shared
                .windows
                .borrow()
                .get(&id)
                .is_some_and(|w| w.from == state.from)
            {
                return state.matches_blocks(blocks);
            }
        }
        shared
            .snapshots
            .borrow()
            .get(&id)
            .is_none_or(|old| old.matches(blocks))
    }
    /// A commit of our own leaves `data_version` as the transaction read it, so
    /// chats that were current before the write still are. Never read it again
    /// for this: another connection may have committed since, unseen.
    fn shared_advance_cached_versions(
        &self,
        written_id: i64,
        data_version: i64,
        before_changes: u64,
        after_changes: u64,
    ) {
        let shared = self.shared.as_ref().unwrap();
        let mut states = shared.indexed_windows.borrow_mut();
        for (&other_id, other) in states.iter_mut() {
            if other_id != written_id
                && other.data_version == data_version
                && other.total_changes == before_changes
            {
                Arc::make_mut(other).total_changes = after_changes;
            }
        }
    }
    /// The blocks whose rows this store numbers: an indexed Mono's window, or
    /// the whole history of one stored as a blob.
    pub(super) fn shared_blocks(&self, id: i64) -> Result<Vec<Value>, String> {
        let original = self.persisted_session_id(id)?;
        if let Some(from) = self.shared_window(id, &original)? {
            let data_version = self.shared_data_version()?;
            let total_changes = self.conn.total_changes();
            let loaded = self.shared_indexed_blocks_with_meta(&original, from, i64::MAX)?;
            let shared = self.shared.as_ref().unwrap();
            let should_cache = !shared.indexed_windows.borrow().contains_key(&id);
            if should_cache {
                let values: Vec<Value> = loaded.iter().map(|e| e.value.clone()).collect();
                let matches_snapshot = shared
                    .snapshots
                    .borrow()
                    .get(&id)
                    .is_some_and(|old| old.matches(&values));
                // Without a loaded revision there is nothing to guard yet.
                if matches_snapshot {
                    if let Ok(state) =
                        IndexedWindowState::from_loaded(from, data_version, total_changes, &loaded)
                    {
                        shared
                            .indexed_windows
                            .borrow_mut()
                            .insert(id, Arc::new(state));
                    }
                }
                return Ok(values);
            }
            Ok(loaded.into_iter().map(|entry| entry.value).collect())
        } else {
            self.shared_blob_blocks(&original)
        }
    }
    pub(super) fn shared_load_session(&self, id: i64) -> Result<super::LoadedSession, String> {
        if self.new_chats().borrow().contains_key(&id) {
            return Ok(super::LoadedSession {
                transcript: Transcript::default(),
                settings: self.shared_agent(id),
                context: self.context_usage(id).ok().flatten(),
                follow_ups: self.finish_follow_ups(id, Default::default())?,
                history_before: None,
            });
        }
        let original = self.persisted_session_id(id)?;
        if self.shared_window(id, &original)?.is_some() {
            // Preserve single-block streaming projection for indexed Monos.
            let follow_ups = self.finish_follow_ups(id, self.shared_follow_ups(id)?)?;
            let transcript = self.shared_load(id)?;
            return Ok(super::LoadedSession {
                transcript,
                settings: self.shared_agent(id),
                context: self.context_usage(id).ok().flatten(),
                follow_ups,
                history_before: self.shared_history_before(id).ok().flatten(),
            });
        }
        let mut blocks = self.shared_blob_blocks(&original)?;
        let rows = blocks::project(&blocks)?;
        self.shared
            .as_ref()
            .unwrap()
            .snapshots
            .borrow_mut()
            .insert(id, HistoryRevision::of(&blocks));
        // Compute follow-up draft placement before any antigravity backfill mutation.
        let follow_ups = self.finish_follow_ups_with_blocks(
            id,
            self.shared_follow_ups_with_blocks(id, Some(&blocks))?,
            Some(&blocks),
        )?;
        let settings = self.shared_agent_with_blocks(id, Some(&mut blocks));
        drop(blocks);
        let context = self.context_usage(id).ok().flatten();
        Ok(super::LoadedSession {
            transcript: Transcript { rows },
            settings,
            context,
            follow_ups,
            history_before: None,
        })
    }
    pub(super) fn shared_load_history_with_turns(
        &self,
        id: i64,
    ) -> Result<super::LoadedHistory, String> {
        if self.new_chats().borrow().contains_key(&id) {
            return Ok((
                Transcript::default(),
                self.shared_agent(id)?.unwrap_or_default().turns,
                None,
            ));
        }
        let original = self.persisted_session_id(id)?;
        if self.shared_window(id, &original)?.is_some() {
            return Ok((
                self.shared_load(id)?,
                self.shared_agent(id)?.unwrap_or_default().turns,
                self.shared_history_before(id)?,
            ));
        }
        let mut blocks = self.shared_blob_blocks(&original)?;
        let rows = blocks::project(&blocks)?;
        self.shared
            .as_ref()
            .unwrap()
            .snapshots
            .borrow_mut()
            .insert(id, HistoryRevision::of(&blocks));
        let turns = self
            .shared_agent_with_blocks(id, Some(&mut blocks))?
            .unwrap_or_default()
            .turns;
        drop(blocks);
        Ok((Transcript { rows }, turns, None))
    }
    pub(super) fn shared_load(&self, id: i64) -> Result<Transcript, String> {
        if self.new_chats().borrow().contains_key(&id) {
            return Ok(Transcript::default());
        }
        let original = self.persisted_session_id(id)?;
        if let Some(from) = self.shared_window(id, &original)? {
            // Project one source block at a time. A long Mono must not retain
            // a second complete JSON history alongside its display rows.
            // The scalar count and the rows share one SQLite read snapshot.
            let data_version = self.shared_data_version()?;
            let total_changes = self.conn.total_changes();
            let mut query = sql(self.conn.prepare(
                "SELECT seq,block_json,(SELECT count(*) FROM mono_blocks WHERE session_id=?1 AND seq>=?2)
                 FROM mono_blocks WHERE session_id=?1 AND seq>=?2 ORDER BY seq",
            ))?;
            let mut records = sql(query.query(params![original, from]))?;
            let mut rows = Vec::new();
            let mut meta_blocks = Vec::new();
            let mut digest = HistoryRevision::start(0);
            let mut first = true;
            let mut row_start = 0;
            while let Some(record) = sql(records.next())? {
                if first {
                    let count = sql(record.get::<_, i64>(2))? as usize;
                    digest = HistoryRevision::start(count);
                    meta_blocks.reserve(count);
                    first = false;
                }
                let seq: i64 = sql(record.get(0))?;
                let raw: String = sql(record.get(1))?;
                let block: Value = parse_block_json(&raw)?;
                let block_id = block["id"].as_str().unwrap_or("").to_owned();
                HistoryRevision::push(&mut digest, &block);
                let projected = blocks::project_block(&block)?;
                let row_len = projected.len();
                meta_blocks.push(IndexedBlockMeta {
                    seq,
                    block_id,
                    row_start,
                    row_len,
                    hash: HistoryRevision::block_hash(&block),
                    is_user: block["role"] == "user",
                    is_draft: block["draft"] == true,
                    is_handoff: block["role"] == "handoff",
                });
                row_start += row_len;
                rows.extend(projected);
            }
            let shared = self.shared.as_ref().unwrap();
            shared
                .snapshots
                .borrow_mut()
                .insert(id, HistoryRevision(digest.finalize().into()));
            shared.indexed_windows.borrow_mut().insert(
                id,
                Arc::new(IndexedWindowState {
                    from,
                    data_version,
                    total_changes,
                    blocks: meta_blocks,
                }),
            );
            return Ok(Transcript { rows });
        }
        let blocks = self.shared_blocks(id)?;
        let rows = blocks::project(&blocks)?;
        self.shared
            .as_ref()
            .unwrap()
            .snapshots
            .borrow_mut()
            .insert(id, HistoryRevision::of(&blocks));
        Ok(Transcript { rows })
    }
    pub(super) fn shared_record_snapshot(&self, id: i64, blocks: &[Value]) {
        if let Some(shared) = &self.shared {
            shared
                .snapshots
                .borrow_mut()
                .insert(id, HistoryRevision::of(blocks));
            shared.indexed_windows.borrow_mut().remove(&id);
        }
    }
    /// Runs inside the caller's transaction. The caller refreshes what this
    /// store remembers about the chat, once that transaction commits.
    pub(super) fn shared_store_blocks(&self, id: i64, blocks: &[Value]) -> Result<(), String> {
        let original = self.persisted_session_id(id)?;
        let (has_user, draft) = if let Some(from) = self.shared_window(id, &original)? {
            self.shared_store_indexed_blocks(&original, from, blocks)?;
            self.shared_indexed_user_flags(&original)?
        } else {
            let raw = encode(&blocks)?;
            if raw.len() < index::LONG || !self.shared_index_grown(id, &original, blocks)? {
                self.shared_patch(id, &[("blocks_json", json!(raw))])?;
            }
            (
                blocks.iter().any(|b| b["role"] == "user"),
                blocks
                    .iter()
                    .any(|b| b["role"] == "user" && b["draft"] == true),
            )
        };
        self.shared_patch(
            id,
            &[
                ("has_user_message", json!(has_user)),
                ("is_draft", json!(draft)),
            ],
        )?;
        self.schedule_search();
        Ok(())
    }
    fn shared_indexed_user_flags(&self, original: &str) -> Result<(bool, bool), String> {
        // Blocks before the window count too, and were never read.
        sql(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM mono_blocks WHERE session_id=?1 AND is_user=1),
             EXISTS(SELECT 1 FROM mono_blocks WHERE session_id=?1 AND is_user=1 AND is_draft=1)",
            [original],
            |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
        ))
    }
    /// Replace the window's blocks, from sequence `from` on. Earlier blocks are
    /// outside every row index this store handed out, so they stay untouched.
    fn shared_store_indexed_blocks(
        &self,
        original: &str,
        from: i64,
        blocks: &[Value],
    ) -> Result<Vec<i64>, String> {
        let loaded = self.shared_indexed_blocks_with_meta(original, from, i64::MAX)?;
        let max_seq = sql(self.conn.query_row(
            "SELECT coalesce(max(seq),0) FROM mono_blocks WHERE session_id=?1",
            [original],
            |row| row.get::<_, i64>(0),
        ))?;
        self.shared_store_indexed_tail(original, from, loaded, blocks, true, false, max_seq)
    }
    /// Single-pass tail-scoped upsert into `mono_blocks` and `mono_turns` using
    /// already-loaded tail entries, avoiding a second SELECT/parse pass and only
    /// touching `mono_turns` for newly inserted or changed blocks.
    #[allow(clippy::too_many_arguments)]
    fn shared_store_indexed_tail(
        &self,
        original: &str,
        from_seq: i64,
        loaded: Vec<LoadedIndexedBlock>,
        blocks: &[Value],
        is_window_start: bool,
        prev_was_handoff: bool,
        max_seq: i64,
    ) -> Result<Vec<i64>, String> {
        let mut old = HashMap::with_capacity(loaded.len());
        let first = from_seq.max(1);
        let mut max_seq = max_seq.max(first - 1);
        for entry in loaded {
            old.insert(entry.block_id, (entry.seq, entry.value));
        }
        let retained: HashSet<_> = blocks.iter().filter_map(|b| b["id"].as_str()).collect();
        if retained.len() != blocks.len() {
            return Err("Indexed conversation contains missing or duplicate block IDs".into());
        }
        let mut previous = 0;
        let mut appended = false;
        let mut resequence = false;
        for block in blocks {
            if let Some((seq, _)) = old.get(block["id"].as_str().unwrap()) {
                if appended || *seq <= previous {
                    resequence = true;
                }
                previous = *seq;
            } else {
                appended = true;
            }
        }
        if resequence {
            // An explicit insertion/reorder changes turn positions. Payloads
            // and block identities survive, in one enclosing transaction.
            sql(self.conn.execute(
                "DELETE FROM mono_turns WHERE session_id=?1 AND seq>=?2",
                params![original, from_seq],
            ))?;
            sql(self.conn.execute(
                "DELETE FROM mono_blocks WHERE session_id=?1 AND seq>=?2",
                params![original, from_seq],
            ))?;
            old.clear();
            max_seq = first - 1;
        } else {
            for (id, (seq, _)) in &old {
                if !retained.contains(id.as_str()) {
                    sql(self.conn.execute(
                        "DELETE FROM mono_turns WHERE session_id=?1 AND seq=?2",
                        params![original, seq],
                    ))?;
                    sql(self.conn.execute(
                        "DELETE FROM mono_blocks WHERE session_id=?1 AND block_id=?2",
                        params![original, id],
                    ))?;
                }
            }
        }
        let mut after_handoff = prev_was_handoff;
        let mut prev_changed = false;
        let mut seqs = Vec::with_capacity(blocks.len());
        for (ix, block) in blocks.iter().enumerate() {
            let id = block["id"].as_str().unwrap();
            let (seq, changed) = match old.get(id) {
                Some((seq, old)) => (*seq, old != block),
                None => {
                    max_seq += 1;
                    (max_seq, true)
                }
            };
            if changed {
                // Nothing reads search_text since the Tauri app; a copy of the
                // text there would only double what a save writes.
                sql(self.conn.execute("INSERT INTO mono_blocks(session_id,seq,block_id,block_json,search_text,is_user,is_draft)
                    VALUES(?1,?2,?3,?4,'',?5,?6) ON CONFLICT(session_id,seq) DO UPDATE SET block_json=excluded.block_json,
                    search_text=excluded.search_text,is_user=excluded.is_user,is_draft=excluded.is_draft",
                    params![original,seq,id,encode(block)?,block["role"]=="user",block["draft"]==true]))?;
            }
            if (changed || resequence || prev_changed)
                && ((is_window_start && ix == 0)
                    || after_handoff
                    || (block["role"] == "user" && block["internal"] != true)
                    || block.get("monoHabit").is_some())
            {
                sql(self.conn.execute(
                    "INSERT OR IGNORE INTO mono_turns(session_id,seq) VALUES(?1,?2)",
                    params![original, seq],
                ))?;
            }
            prev_changed = changed;
            after_handoff = block["role"] == "handoff";
            seqs.push(seq);
        }
        if self.shared.as_ref().unwrap().search_backfill.is_some() {
            sql(self.conn.execute("UPDATE session_search_text SET updated_at=NULL WHERE session_id=?1 AND updated_at IS NOT NULL",[original]))?;
            self.schedule_search();
        }
        Ok(seqs)
    }
    fn schedule_search(&self) {
        if let Some(worker) = &self.shared.as_ref().unwrap().search_backfill {
            worker.request();
        }
    }
    pub(super) fn shared_immediate_tx(&self) -> Result<rusqlite::Transaction<'_>, String> {
        sql(rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        ))
    }
    pub(super) fn shared_write_rows(
        &self,
        id: i64,
        start: usize,
        rows: &[Row],
        message_id: Option<&str>,
    ) -> Result<(), String> {
        self.shared_writable()?;
        let tx = self.shared_immediate_tx()?;
        let before_changes = self.conn.total_changes();
        self.insert_new_chat(id)?;
        let original = self.persisted_session_id(id)?;
        let data_version = self.shared_data_version()?;

        let fast_plan = {
            let shared = self.shared.as_ref().unwrap();
            let windows = shared.windows.borrow();
            let states = shared.indexed_windows.borrow();
            states.get(&id).and_then(|state| {
                let window_matches = windows.get(&id).is_some_and(|w| w.from == state.from);
                if window_matches
                    && state.data_version == data_version
                    && state.total_changes == before_changes
                {
                    let total_rows = state.total_rows();
                    let tail_ix = state.tail_index(start, rows, message_id);
                    let tail_seq = state
                        .blocks
                        .get(tail_ix)
                        .map_or(state.from.max(1), |b| b.seq);
                    let tail_row_offset = state.blocks.get(tail_ix).map_or(0, |b| b.row_start);
                    let prev_was_handoff = tail_ix > 0 && state.blocks[tail_ix - 1].is_handoff;
                    let max_seq = state.blocks.last().map_or(state.from.max(1) - 1, |b| b.seq);
                    Some((
                        total_rows,
                        tail_ix,
                        tail_seq,
                        tail_row_offset,
                        prev_was_handoff,
                        max_seq,
                    ))
                } else {
                    None
                }
            })
        };

        if let Some((total_rows, tail_ix, tail_seq, tail_row_offset, prev_was_handoff, max_seq)) =
            fast_plan
        {
            if start > total_rows {
                return Err(
                    "Transcript changed; refusing to overwrite a different conversation revision"
                        .into(),
                );
            }
            let loaded = self.shared_indexed_blocks_with_meta(&original, tail_seq, i64::MAX)?;
            let tail_values: Vec<Value> = loaded.iter().map(|e| e.value.clone()).collect();
            let mut next_tail = blocks::merge_tail(&tail_values, tail_row_offset, start, rows)?;
            if let Some(message) = message_id {
                if let Some(prompt) = next_tail
                    .iter_mut()
                    .rev()
                    .find(|b| b["role"] == "user" && b["draft"] != true)
                {
                    prompt["appRequestId"] = json!(message);
                }
                next_tail.retain(|b| !(b["draft"] == true && b["id"].as_str() == Some(message)));
            }
            let stored_seqs = self.shared_store_indexed_tail(
                &original,
                tail_seq,
                loaded,
                &next_tail,
                tail_ix == 0,
                prev_was_handoff,
                max_seq,
            )?;
            let (has_user, draft) = self.shared_indexed_user_flags(&original)?;
            self.shared_patch(
                id,
                &[
                    ("has_user_message", json!(has_user)),
                    ("is_draft", json!(draft)),
                ],
            )?;
            let next_queue = self.shared_finish_write_metadata(id, &original, rows, message_id)?;
            let mut new_tail_meta = Vec::with_capacity(next_tail.len());
            let mut row_start = tail_row_offset;
            for (block, seq) in next_tail.iter().zip(stored_seqs) {
                let block_id = block["id"].as_str().unwrap_or("").to_owned();
                let meta = IndexedBlockMeta::from_block(seq, block_id, row_start, block)?;
                row_start += meta.row_len;
                new_tail_meta.push(meta);
            }
            self.commit_chat_write(id, tx)?;
            // Saved: nothing below may fail, or read the database again.
            let after_changes = self.conn.total_changes();
            let shared = self.shared.as_ref().unwrap();
            if let Some(queue) = next_queue {
                shared.queues.borrow_mut().insert(id, queue);
            }
            if let Some(state) = shared.indexed_windows.borrow_mut().get_mut(&id) {
                let state = Arc::make_mut(state);
                state.blocks.truncate(tail_ix);
                state.blocks.extend(new_tail_meta);
                state.total_changes = after_changes;
            }
            self.shared_advance_cached_versions(id, data_version, before_changes, after_changes);
            return Ok(());
        }

        // Fallback / blob path: read full window (single pass if indexed) and
        // verify revision before merging.
        let shared = self.shared.as_ref().unwrap();
        let cache = ChatCacheRollback::new(shared);
        let indexed_from = self.shared_window(id, &original)?;
        let (loaded_indexed, current) = if let Some(from) = indexed_from {
            let loaded = self.shared_indexed_blocks_with_meta(&original, from, i64::MAX)?;
            let values: Vec<Value> = loaded.iter().map(|e| e.value.clone()).collect();
            (Some(loaded), values)
        } else {
            (None, self.shared_blob_blocks(&original)?)
        };
        if !self.shared_revision_matches(id, &current) {
            return Err("This conversation changed in another window. Reopen it before saving; its data was preserved.".into());
        }
        let mut next = blocks::merge(&current, start, rows)?;
        if let Some(message) = message_id {
            if let Some(prompt) = next
                .iter_mut()
                .rev()
                .find(|b| b["role"] == "user" && b["draft"] != true)
            {
                prompt["appRequestId"] = json!(message);
            }
            next.retain(|b| !(b["draft"] == true && b["id"].as_str() == Some(message)));
        }
        let stored_seqs = if let (Some(from), Some(loaded)) = (indexed_from, loaded_indexed) {
            let max_seq = sql(self.conn.query_row(
                "SELECT coalesce(max(seq),0) FROM mono_blocks WHERE session_id=?1",
                [&original],
                |row| row.get::<_, i64>(0),
            ))?;
            let seqs = self
                .shared_store_indexed_tail(&original, from, loaded, &next, true, false, max_seq)?;
            let (has_user, draft) = self.shared_indexed_user_flags(&original)?;
            self.shared_patch(
                id,
                &[
                    ("has_user_message", json!(has_user)),
                    ("is_draft", json!(draft)),
                ],
            )?;
            Some((from, seqs))
        } else {
            self.shared_store_blocks(id, &next)?;
            // Growing past the limit just moved the blob into rows, numbered
            // from its first block.
            self.shared_indexed(&original)?
                .then(|| (0, (1..=next.len() as i64).collect()))
        };
        let state = stored_seqs
            .map(|(from, seqs): (i64, Vec<i64>)| {
                IndexedWindowState::from_blocks_with_seqs(
                    from,
                    data_version,
                    before_changes,
                    &next,
                    &seqs,
                )
            })
            .transpose()?;
        let next_queue = self.shared_finish_write_metadata(id, &original, rows, message_id)?;
        self.commit_chat_write(id, tx)?;
        // Saved: nothing below may fail, or read the database again.
        cache.keep();
        let after_changes = self.conn.total_changes();
        if let Some(queue) = next_queue {
            shared.queues.borrow_mut().insert(id, queue);
        }
        shared
            .snapshots
            .borrow_mut()
            .insert(id, HistoryRevision::of(&next));
        if let Some(mut state) = state {
            state.total_changes = after_changes;
            shared
                .indexed_windows
                .borrow_mut()
                .insert(id, Arc::new(state));
        }
        self.shared_advance_cached_versions(id, data_version, before_changes, after_changes);
        // The source appRequestId is the durable, transactional receipt.
        Ok(())
    }
    fn shared_finish_write_metadata(
        &self,
        id: i64,
        original: &str,
        rows: &[Row],
        message_id: Option<&str>,
    ) -> Result<Option<String>, String> {
        let mut next_queue = None;
        if let Some(message) = message_id {
            let field = self.shared_field("queued_messages_json", "'[]'");
            let raw: String = sql(self.conn.query_row(
                &format!("SELECT {field} FROM sessions WHERE id=?1"),
                [original],
                |r| r.get(0),
            ))?;
            let mut queued: Vec<Value> = parse(&raw)?;
            queued.retain(|m| m["id"].as_str() != Some(message));
            let encoded = encode(&queued)?;
            self.shared_patch(id, &[("queued_messages_json", json!(encoded))])?;
            next_queue = Some(encoded);
        }
        if !rows.is_empty() {
            self.shared_patch(id, &[("updated_at", json!(crate::time::now_ms()))])?;
        }
        Ok(next_queue)
    }
    pub(super) fn shared_reset_provider_id_if(
        &self,
        id: i64,
        expected: Option<&str>,
    ) -> Result<(), String> {
        self.shared_writable()?;
        sql(self.conn.execute("UPDATE sessions SET provider_session_id=NULL WHERE id=?1 AND provider_session_id IS ?2",
            params![self.persisted_session_id(id)?,expected]))?;
        Ok(())
    }
    pub(super) fn shared_change_provider(&self, id: i64, provider: &str) -> Result<(), String> {
        if let Some(chat) = self.new_chats().borrow_mut().get_mut(&id) {
            chat.summary.provider = provider.into();
            return Ok(());
        }
        self.shared_writable()?;
        sql(self.conn.execute(
            "UPDATE sessions SET harness=?2,provider_session_id=NULL WHERE id=?1 AND harness<>?2",
            params![self.persisted_session_id(id)?, provider],
        ))?;
        Ok(())
    }
    pub(super) fn shared_replace_title(
        &self,
        id: i64,
        expected: &str,
        title: &str,
    ) -> Result<bool, String> {
        if let Some(chat) = self.new_chats().borrow_mut().get_mut(&id) {
            if chat.summary.title != expected {
                return Ok(false);
            }
            chat.summary.title = title.into();
            return Ok(true);
        }
        self.shared_writable()?;
        sql(self.conn.execute(
            "UPDATE sessions SET title=?3 WHERE id=?1 AND title=?2",
            params![self.persisted_session_id(id)?, expected, title],
        ))
        .map(|n| n == 1)
    }
    pub(super) fn shared_worktrees(&self) -> Result<HashMap<i64, Option<String>>, String> {
        let mut query = sql(self.conn.prepare(&format!(
            "SELECT id,{} FROM sessions",
            self.shared_field("worktree_cwd", "NULL")
        )))?;
        let mut out = HashMap::new();
        for row in sql(query.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        }))? {
            let (id, path) = sql(row)?;
            out.insert(self.shared_register(&id)?, path);
        }
        Ok(out)
    }
    pub(super) fn shared_armed_usage_resumes(
        &self,
    ) -> Result<Vec<super::ArmedUsageResume>, String> {
        let mut out = Vec::new();
        let account_field = self.shared_field("provider_account_id", "NULL");
        let sql_text = format!("SELECT harness, model, {account_field} FROM sessions WHERE id=?1");
        let mut stmt = sql(self.conn.prepare(&sql_text))?;
        for (id, raw) in self.shared_settings_with_prefix("agent:")? {
            if id < 0 || !raw.contains("resume_at_reset") {
                continue;
            }
            let Ok(parsed) = serde_json::from_str::<super::ArmedUsageSettings>(&raw) else {
                continue;
            };
            let Some(limit) = parsed.usage_limit.filter(|limit| limit.resume_at_reset) else {
                continue;
            };
            if self.remote_session(id)?.is_some() {
                continue;
            }
            let Ok(persisted_id) = self.persisted_session_id(id) else {
                continue;
            };
            let Some((provider, raw_model, account_id)) = sql(stmt
                .query_row([persisted_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                })
                .optional())?
            else {
                continue;
            };
            let mut account = parsed.account;
            if let Some(account_id) = account_id.filter(|id| !id.is_empty()) {
                account.id = account_id;
            }
            let model =
                super::monocode_import::native_model(&raw_model, &provider).or(parsed.model);
            out.push(super::ArmedUsageResume {
                session_id: id,
                provider,
                account,
                model,
                resets_at: limit.resets_at,
            });
        }
        out.sort_unstable_by_key(|item| (item.resets_at.unwrap_or(i64::MAX), item.session_id));
        Ok(out)
    }
    pub(super) fn shared_started_links(
        &self,
        include_hidden: bool,
    ) -> Result<HashMap<i64, i64>, String> {
        let mut query = sql(self.conn.prepare(&format!(
            "SELECT id,{} FROM sessions",
            self.shared_field("sidebar_hidden", "0")
        )))?;
        let rows: Vec<(String, bool)> = sql(query.query_map([], |r| Ok((r.get(0)?, r.get(1)?))))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| e.to_string())?;
        let ids = rows.iter().map(|(id, _)| id.clone()).collect();
        let shown = rows
            .iter()
            .filter(|(_, hidden)| !hidden)
            .map(|(id, _)| id.clone())
            .collect();
        rows.iter()
            .filter_map(|(id, hidden)| {
                started_caller(
                    id,
                    if *hidden && !include_hidden {
                        &shown
                    } else {
                        &ids
                    },
                )
                .map(|caller| (id, caller))
            })
            .map(|(id, caller)| Ok((self.shared_register(id)?, self.shared_register(caller)?)))
            .collect()
    }
    pub(super) fn shared_pins(&self, ids: &[i64], pinned: bool) -> Result<(), String> {
        let tx = sql(self.conn.unchecked_transaction())?;
        for id in ids {
            self.shared_patch(*id, &[("pinned", json!(pinned))])?;
        }
        sql(tx.commit())
    }
    pub(super) fn shared_settings_with_prefix(
        &self,
        prefix: &str,
    ) -> Result<Vec<(i64, String)>, String> {
        Ok(self
            .shared
            .as_ref()
            .unwrap()
            .extras
            .borrow()
            .iter()
            .filter_map(|(key, value)| {
                Some((key.strip_prefix(prefix)?.parse().ok()?, value.clone()))
            })
            .collect())
    }
    pub(super) fn shared_drafts(&self) -> Result<HashSet<i64>, String> {
        let mut query = sql(self.conn.prepare(&format!(
            "SELECT id FROM sessions WHERE {}!=0",
            self.shared_field("is_draft", "0")
        )))?;
        let mut out = HashSet::new();
        for id in sql(query.query_map([], |r| r.get::<_, String>(0)))? {
            out.insert(self.shared_register(&sql(id)?)?);
        }
        Ok(out)
    }
    pub(super) fn shared_groups(&self, cwd: &str) -> Result<crate::session_groups::Groups, String> {
        if let Some(raw) = self.shared_setting(&format!("groups:{cwd}"))? {
            return parse(&raw);
        }
        Ok(self
            .desktop_preferences()
            .and_then(|preferences| {
                preferences.groups(cwd, |id| self.resolve_existing_session_id(id))
            })
            .unwrap_or_default())
    }
    pub(super) fn shared_ui_state(&self) -> Result<Option<String>, String> {
        let saved = self.shared_setting("workspace")?;
        let mut workspace = saved.as_deref().map(parse::<Value>).transpose()?;
        if has_table(&self.conn, "workspace_snapshot")? {
            let raw: Option<String> = sql(self
                .conn
                .query_row(
                    "SELECT snapshot_json FROM workspace_snapshot WHERE id=1",
                    [],
                    |r| r.get(0),
                )
                .optional())?;
            if let Some(raw) = raw {
                let snapshot: Value = parse(&raw)?;
                if workspace.is_none() {
                    workspace = Some(
                        crate::desktop_preferences::DesktopPreferences::workspace_snapshot(
                            &snapshot,
                            |id| self.resolve_existing_session_id(id),
                        ),
                    );
                } else if let Some(saved) = workspace.as_mut().and_then(Value::as_object_mut) {
                    // Preserve the source snapshot alongside native layouts;
                    // unsupported panes can be recovered without rewriting it.
                    saved
                        .entry("desktop_workspace_snapshot")
                        .or_insert(snapshot);
                }
            }
        }
        let mut merged = workspace.clone().unwrap_or_else(|| json!({}));
        if let Some(preferences) = self.desktop_preferences() {
            preferences.apply_workspace(&mut merged);
        }
        if merged.as_object().is_some_and(|object| !object.is_empty()) {
            Ok(Some(merged.to_string()))
        } else {
            Ok(workspace.map(|value| value.to_string()))
        }
    }
    pub(super) fn shared_reminders(&self) -> Result<Vec<Reminder>, String> {
        if !has_table(&self.conn, "session_reminders")? {
            return Ok(Vec::new());
        }
        let mut query = sql(self.conn.prepare(
            "SELECT session_id,due_at,fired_at FROM session_reminders ORDER BY due_at,session_id",
        ))?;
        let mut out = Vec::new();
        for row in sql(query.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<i64>>(2)?,
            ))
        }))? {
            let (id, due, fired) = sql(row)?;
            out.push(Reminder {
                session_id: self.shared_register(&id)?,
                due_at: due.max(0) as u64,
                fired_at: fired.map(|at| at.max(0) as u64),
            });
        }
        Ok(out)
    }
    pub(super) fn shared_set_reminders(&self, ids: &[i64], due: u64) -> Result<(), String> {
        self.shared_writable()?;
        let tx = sql(self.conn.unchecked_transaction())?;
        for id in ids {
            sql(self.conn.execute(
                "INSERT INTO session_reminders(session_id,due_at,fired_at) VALUES(?1,?2,NULL)
                ON CONFLICT(session_id) DO UPDATE SET due_at=excluded.due_at,fired_at=NULL",
                params![
                    self.persisted_session_id(*id)?,
                    due.min(i64::MAX as u64) as i64
                ],
            ))?;
        }
        sql(tx.commit())
    }
    pub(super) fn shared_snooze_reminder_if(
        &self,
        id: i64,
        expected_due: u64,
        new_due: u64,
    ) -> Result<bool, String> {
        self.shared_writable()?;
        sql(self.conn.execute("UPDATE session_reminders SET due_at=?3,fired_at=NULL WHERE session_id=?1 AND due_at=?2",
            params![self.persisted_session_id(id)?, expected_due.min(i64::MAX as u64) as i64, new_due.min(i64::MAX as u64) as i64])).map(|changed|changed==1)
    }
    pub(super) fn shared_clear_reminders(
        &self,
        ids: &[i64],
        expected: Option<u64>,
    ) -> Result<(), String> {
        self.shared_writable()?;
        for id in ids {
            sql(self.conn.execute(
                "DELETE FROM session_reminders WHERE session_id=?1 AND (?2 IS NULL OR due_at=?2)",
                params![
                    self.persisted_session_id(*id)?,
                    expected.map(|at| at.min(i64::MAX as u64) as i64)
                ],
            ))?;
        }
        Ok(())
    }
    pub(super) fn shared_fire_reminders(
        &self,
        due: &[Reminder],
        now: u64,
    ) -> Result<Vec<Reminder>, String> {
        self.shared_writable()?;
        let tx = sql(self.conn.unchecked_transaction())?;
        let mut fired = Vec::new();
        for reminder in due {
            let changed=sql(self.conn.execute("UPDATE session_reminders SET fired_at=?2 WHERE session_id=?1 AND fired_at IS NULL AND due_at=?3",
                params![self.persisted_session_id(reminder.session_id)?, now.min(i64::MAX as u64) as i64, reminder.due_at.min(i64::MAX as u64) as i64]))?;
            if changed == 1 {
                fired.push(reminder.clone());
            }
        }
        sql(tx.commit())?;
        Ok(fired)
    }
    pub(super) fn shared_delete(&self, id: i64) -> Result<(), String> {
        self.shared_writable()?;
        let original = self.persisted_session_id(id)?;
        let shared = self.shared.as_ref().unwrap();
        let cache = ChatCacheRollback::new(shared);
        let tx = self.shared_immediate_tx()?;
        for (table, column) in [
            ("session_search_text", "session_id"),
            ("session_reminders", "session_id"),
            ("mono_blocks", "session_id"),
            ("mono_turns", "session_id"),
            ("mono_transcripts", "session_id"),
            ("in_flight_sessions", "session_id"),
        ] {
            if has_table(&self.conn, table)? {
                sql(self.conn.execute(
                    &format!("DELETE FROM {table} WHERE {column}=?1"),
                    [&original],
                ))?;
            }
        }
        // Deleting a lead rewrites its workers' transcripts. A worker loaded
        // in step with the database keeps a current revision guard, so its
        // next save is not refused as an edit from another window.
        let mut in_step = Vec::new();
        let mut touched_workers = Vec::new();
        for worker in self.transcript_workers(&original)? {
            let Some(handle) = self.resolve_existing_session_id(&worker) else {
                continue;
            };
            touched_workers.push(handle);
            let guarded = shared.indexed_windows.borrow().contains_key(&handle)
                || shared.snapshots.borrow().contains_key(&handle);
            if guarded
                && self
                    .shared_blocks(handle)
                    .is_ok_and(|blocks| self.shared_revision_matches(handle, &blocks))
            {
                in_step.push(handle);
            }
        }
        super::teams::forget_session(&self.conn, &original)?;
        let mut guards = Vec::new();
        for handle in in_step {
            guards.push((handle, HistoryRevision::of(&self.shared_blocks(handle)?)));
        }
        sql(self
            .conn
            .execute("DELETE FROM sessions WHERE id=?1", [original]))?;
        sql(tx.commit())?;
        cache.keep();
        shared.snapshots.borrow_mut().extend(guards);
        shared.snapshots.borrow_mut().remove(&id);
        shared.windows.borrow_mut().remove(&id);
        {
            let mut indexed = shared.indexed_windows.borrow_mut();
            indexed.remove(&id);
            for handle in touched_workers {
                indexed.remove(&handle);
            }
        }
        shared.numbered.borrow_mut().remove(&id);
        shared.queues.borrow_mut().remove(&id);
        shared.new_chats.borrow_mut().remove(&id);
        shared.ids.borrow_mut().remove(&id);
        self.shared_forget_settings(id)
    }
    /// The per-session sidecar keys `delete_rows` removes in a native store.
    fn shared_forget_settings(&self, id: i64) -> Result<(), String> {
        let shared = self.shared.as_ref().unwrap();
        let keys = [
            "agent",
            "context",
            "follow-up",
            "started-by",
            "orchestration",
            "inbox-ask",
            "automation",
            "unread-reply",
        ]
        .map(|name| format!("{name}:{id}"));
        let delivered = format!("mono-delivered:{id}:");
        if let Some(conn) = &shared.extras_db {
            let tx = sql(conn.unchecked_transaction())?;
            for key in &keys {
                sql(tx.execute("DELETE FROM settings WHERE key=?1", [key]))?;
            }
            sql(tx.execute(
                "DELETE FROM settings WHERE substr(key,1,length(?1))=?1",
                [&delivered],
            ))?;
            sql(tx.commit())?;
        }
        shared
            .extras
            .borrow_mut()
            .retain(|key, _| !keys.contains(key) && !key.starts_with(&delivered));
        Ok(())
    }
    pub(super) fn shared_worktree_removal_candidates(
        &self,
        path: &str,
    ) -> Result<Vec<super::WorktreeRemovalCandidate>, String> {
        let shared = self.shared.as_ref().unwrap();
        let worktree_removed_filter = if shared.has_column("worktree_removed") {
            "COALESCE(worktree_removed, 0) = 0"
        } else {
            "1 = 1"
        };
        let inbox_filter = if shared.has_column("inbox_ask") {
            " AND id NOT IN (SELECT id FROM sessions WHERE inbox_ask IS NOT NULL)"
        } else {
            ""
        };
        let has_cover = [
            "has_user_message",
            "archived",
            "pinned",
            "linked_work_item_json",
            "worktree_cwd",
            "worktree_removed",
        ]
        .into_iter()
        .all(|col| shared.has_column(col))
            && sql(self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='sessions_cwd_cover_idx')",
                [],
                |r| r.get::<_, bool>(0),
            ))?;

        let mut candidates = Vec::new();
        if has_cover {
            let mut stmt = sql(self.conn.prepare(&format!(
                "SELECT cwd, worktree_cwd, id, title, harness, provider_session_id,
                    updated_at, has_user_message, archived, pinned, linked_work_item_json
                 FROM sessions INDEXED BY sessions_cwd_cover_idx
                 WHERE {worktree_removed_filter}{inbox_filter}
                 ORDER BY updated_at DESC, id"
            )))?;
            let mut rows = sql(stmt.query([]))?;
            while let Some(row) = sql(rows.next())? {
                let cwd: String = sql(row.get(0))?;
                let worktree_cwd: Option<String> = sql(row.get(1))?;
                let execution = super::removal_execution_path(worktree_cwd.as_deref(), &cwd);
                if !crate::files::is_equal_or_inside(execution, path) {
                    continue;
                }
                let original: String = sql(row.get(2))?;
                let id = self.shared_register(&original)?;
                candidates.push(super::WorktreeRemovalCandidate {
                    session: Session {
                        id,
                        title: sql(row.get(3))?,
                        provider: sql(row.get(4))?,
                        cwd,
                        provider_id: sql(row.get(5))?,
                        updated_at: sql(row.get::<_, i64>(6))?.max(0) as u64,
                        has_messages: sql(row.get(7))?,
                        archived: sql(row.get(8))?,
                        pinned: sql(row.get(9))?,
                        work_item: sql(row.get::<_, Option<String>>(10))?
                            .and_then(|raw| parse(&raw).ok()),
                    },
                    persisted_id: Some(original),
                    in_memory_new_chat: false,
                    native_settings_raw: None,
                });
            }
        } else {
            let worktree_cwd_field = self.shared_field("worktree_cwd", "NULL");
            let mut stmt = sql(self.conn.prepare(&format!(
                "SELECT id, cwd, {worktree_cwd_field}
                 FROM sessions
                 WHERE {worktree_removed_filter}{inbox_filter}
                 ORDER BY updated_at DESC, id"
            )))?;
            let mut matched_ids = Vec::new();
            let mut rows = sql(stmt.query([]))?;
            while let Some(row) = sql(rows.next())? {
                let cwd: String = sql(row.get(1))?;
                let worktree_cwd: Option<String> = sql(row.get(2))?;
                let execution = super::removal_execution_path(worktree_cwd.as_deref(), &cwd);
                if !crate::files::is_equal_or_inside(execution, path) {
                    continue;
                }
                matched_ids.push(sql(row.get::<_, String>(0))?);
            }
            drop(rows);
            drop(stmt);

            if !matched_ids.is_empty() {
                let columns = [
                    "title",
                    "harness",
                    "cwd",
                    "provider_session_id",
                    "updated_at",
                ]
                .into_iter()
                .map(str::to_string)
                .chain(
                    [
                        (
                            "has_user_message",
                            "CASE WHEN blocks_json!='[]' THEN 1 ELSE 0 END",
                        ),
                        ("archived", "0"),
                        ("pinned", "0"),
                        ("linked_work_item_json", "NULL"),
                    ]
                    .into_iter()
                    .map(|(name, default)| self.shared_field(name, default)),
                )
                .collect::<Vec<_>>()
                .join(",");
                let mut detail_stmt = sql(self
                    .conn
                    .prepare(&format!("SELECT {columns} FROM sessions WHERE id=?1")))?;
                for original in matched_ids {
                    let row = sql(detail_stmt
                        .query_row([&original], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, Option<String>>(3)?,
                                r.get::<_, i64>(4)?,
                                r.get::<_, bool>(5)?,
                                r.get::<_, bool>(6)?,
                                r.get::<_, bool>(7)?,
                                r.get::<_, Option<String>>(8)?,
                            ))
                        })
                        .optional())?;
                    if let Some((
                        title,
                        provider,
                        cwd,
                        provider_id,
                        updated_at,
                        has_messages,
                        archived,
                        pinned,
                        work_item_raw,
                    )) = row
                    {
                        let id = self.shared_register(&original)?;
                        candidates.push(super::WorktreeRemovalCandidate {
                            session: Session {
                                id,
                                title,
                                provider,
                                cwd,
                                provider_id,
                                updated_at: updated_at.max(0) as u64,
                                has_messages,
                                archived,
                                pinned,
                                work_item: work_item_raw.and_then(|raw| parse(&raw).ok()),
                            },
                            persisted_id: Some(original),
                            in_memory_new_chat: false,
                            native_settings_raw: None,
                        });
                    }
                }
            }
        }

        // Unpersisted blank chats live only in memory until their first message or draft.
        let mut memory_candidates = Vec::new();
        for chat in self.new_chats().borrow().values() {
            if chat
                .settings
                .as_ref()
                .is_some_and(|settings| settings.worktree_removed)
            {
                continue;
            }
            let worktree_cwd = chat
                .settings
                .as_ref()
                .and_then(|settings| settings.worktree_cwd.as_deref());
            let execution = super::removal_execution_path(worktree_cwd, &chat.summary.cwd);
            if crate::files::is_equal_or_inside(execution, path) {
                memory_candidates.push(super::WorktreeRemovalCandidate {
                    session: chat.summary.clone(),
                    persisted_id: None,
                    in_memory_new_chat: true,
                    native_settings_raw: None,
                });
            }
        }
        memory_candidates.sort_by_key(|c| (std::cmp::Reverse(c.session.updated_at), c.session.id));
        candidates.extend(memory_candidates);
        Ok(candidates)
    }

    pub(super) fn shared_detach_worktree_candidates(
        &self,
        candidates: Vec<super::WorktreeRemovalCandidate>,
        path: &str,
        main: &str,
    ) -> Result<Vec<(Session, Settings)>, String> {
        // A savepoint, so `begin_worktree_removal` can journal and detach in
        // one transaction, as the desktop app's `prepare_removal` does.
        self.atomically(|| {
            let in_flight = has_table(&self.conn, "in_flight_sessions")?;
            let mut out = Vec::new();
            let mut new_chat_ids = Vec::new();
            for candidate in candidates {
                if candidate.in_memory_new_chat {
                    new_chat_ids.push(candidate.session.id);
                    continue;
                }
                let mut session = candidate.session;
                let mut settings = self.shared_agent(session.id)?.unwrap_or_default();
                // Already detached by an earlier removal at this path (the
                // desktop app's `WHERE worktree_removed = 0`).
                if settings.worktree_removed {
                    continue;
                }
                let execution = super::removal_execution(&settings, &session);
                if !crate::files::is_equal_or_inside(execution, path) {
                    continue;
                }
                let current_controls = settings.model_settings.clone();
                settings.worktree_cwd = Some(execution.into());
                settings.worktree_removed = true;
                settings.revision += 1;
                settings.new_worktree = false;
                settings.worktree_base = None;
                if crate::files::is_equal_or_inside(&session.cwd, path) {
                    session.cwd = main.into();
                }
                session.provider_id = None;
                // Everything the desktop app clears when it detaches.
                self.shared_patch(
                    session.id,
                    &[
                        ("cwd", json!(session.cwd)),
                        ("provider_session_id", Value::Null),
                        ("branch", Value::Null),
                        ("context_used", Value::Null),
                        ("context_window", Value::Null),
                    ],
                )?;
                self.shared_save_agent_preferences_with_controls(
                    session.id,
                    &settings,
                    current_controls,
                )?;
                if in_flight {
                    let persisted_id = match candidate.persisted_id {
                        Some(id) => id,
                        None => self.persisted_session_id(session.id)?,
                    };
                    sql(self.conn.execute(
                        "DELETE FROM in_flight_sessions WHERE session_id = ?1",
                        [persisted_id],
                    ))?;
                }
                out.push((session, settings));
            }
            if !new_chat_ids.is_empty() {
                let mut chats = self.new_chats().borrow_mut();
                for id in new_chat_ids {
                    let Some(chat) = chats.get_mut(&id) else {
                        continue;
                    };
                    let mut settings = chat.settings.clone().unwrap_or_default();
                    if settings.worktree_removed {
                        continue;
                    }
                    let execution = super::removal_execution(&settings, &chat.summary);
                    if !crate::files::is_equal_or_inside(execution, path) {
                        continue;
                    }
                    settings.worktree_cwd = Some(execution.into());
                    settings.worktree_removed = true;
                    settings.revision += 1;
                    settings.new_worktree = false;
                    settings.worktree_base = None;
                    if crate::files::is_equal_or_inside(&chat.summary.cwd, path) {
                        chat.summary.cwd = main.into();
                    }
                    chat.summary.provider_id = None;
                    chat.settings = Some(settings.clone());
                    out.push((chat.summary.clone(), settings));
                }
            }
            Ok(out)
        })
    }
    fn shared_search_candidates(
        &self,
        query: &str,
        has_mono_blocks: bool,
    ) -> Result<SearchCandidates, String> {
        if has_table(&self.conn, "session_search_budget")?
            && has_table(&self.conn, "session_search_text")?
            && has_table(&self.conn, "session_search_fts")?
        {
            return self.shared_search_candidates_indexed(query, has_mono_blocks);
        }
        let Some(token) = search_prefilter_token(query) else {
            let mut indexed = HashSet::new();
            if has_mono_blocks {
                let mut stmt = sql(self.conn.prepare("SELECT session_id FROM mono_transcripts"))?;
                let rows = sql(stmt.query_map([], |r| r.get::<_, String>(0)))?;
                for row in rows {
                    indexed.insert(sql(row)?);
                }
            }
            return Ok(SearchCandidates::All { indexed });
        };

        let shared = self.shared.as_ref().unwrap();
        let not_archived = if shared.has_column("archived") {
            "s.archived = 0"
        } else {
            "1 = 1"
        };
        let has_user = shared.has_column("has_user_message");
        let has_blob_messages = if has_user {
            "s.has_user_message != 0"
        } else {
            "s.blocks_json != '[]'"
        };

        let mut candidates = HashMap::new();
        if has_mono_blocks {
            let query_lower = query.to_lowercase();
            let has_indexed_messages = if has_user {
                " AND s.has_user_message != 0"
            } else {
                ""
            };
            let mut stmt = sql(self.conn.prepare(&format!(
                "SELECT s.id, 0 FROM sessions s \
                 WHERE {not_archived} AND {has_blob_messages} \
                   AND s.id NOT IN (SELECT session_id FROM mono_transcripts) \
                   AND instr(LOWER(s.blocks_json), ?1) > 0 \
                 UNION ALL \
                 SELECT mt.session_id, 1 \
                 FROM mono_transcripts mt \
                 INNER JOIN sessions s ON s.id = mt.session_id \
                 WHERE {not_archived}{has_indexed_messages} \
                   AND EXISTS ( \
                     SELECT 1 FROM mono_blocks mb \
                     WHERE mb.session_id = mt.session_id \
                       AND (instr(LOWER(mb.block_json), ?1) > 0 OR instr(mb.search_text, ?2) > 0) \
                   )"
            )))?;
            let rows = sql(stmt.query_map(params![&token, &query_lower], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
            }))?;
            for row in rows {
                let (id, is_indexed) = sql(row)?;
                candidates.insert(id, is_indexed);
            }
        } else {
            let mut stmt = sql(self.conn.prepare(&format!(
                "SELECT s.id FROM sessions s \
                 WHERE {not_archived} AND {has_blob_messages} \
                   AND instr(LOWER(s.blocks_json), ?1) > 0"
            )))?;
            let rows = sql(stmt.query_map([&token], |r| r.get::<_, String>(0)))?;
            for row in rows {
                candidates.insert(sql(row)?, false);
            }
        }
        Ok(SearchCandidates::Filtered(candidates))
    }
    pub(super) fn shared_search(
        &self,
        query: &str,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<(Vec<crate::search::Hit>, bool), String> {
        use std::sync::atomic::Ordering;
        if query.trim().is_empty() || cancel.load(Ordering::Acquire) {
            return Ok((Vec::new(), false));
        }
        let flag = cancel.clone();
        sql(self
            .conn
            .progress_handler(2000, Some(move || flag.load(Ordering::Acquire))))?;
        let result = (|| {
            // Search lists chats, so team members stay out as in the desktop app.
            let summaries = self.shared_session_index(SessionIndex::WithoutTeamMembers)?;
            let mut hits = Vec::new();
            let mut truncated = false;
            if summaries.iter().any(|s| !s.archived && s.has_messages) {
                if cancel.load(Ordering::Acquire) {
                    return Ok((Vec::new(), false));
                }
                let has_mono_blocks = has_table(&self.conn, "mono_transcripts")?
                    && has_table(&self.conn, "mono_blocks")?;
                let candidates = self.shared_search_candidates(query, has_mono_blocks)?;
                'sessions: for summary in summaries.iter().filter(|s| !s.archived && s.has_messages)
                {
                    if cancel.load(Ordering::Acquire) {
                        return Ok((Vec::new(), false));
                    }
                    let original = self.persisted_session_id(summary.id)?;
                    let is_indexed = match &candidates {
                        SearchCandidates::Filtered(map) => match map.get(&original) {
                            Some(&is_indexed) => is_indexed,
                            None => continue,
                        },
                        SearchCandidates::All { indexed } => indexed.contains(&original),
                    };
                    let blocks = if is_indexed {
                        self.shared_indexed_blocks(&original, 0, i64::MAX)?
                    } else {
                        self.shared_blob_blocks(&original)?
                    };
                    let rows = blocks::project(&blocks)?;
                    let mut ix = 0;
                    while ix < rows.len() {
                        if cancel.load(Ordering::Acquire) {
                            return Ok((Vec::new(), false));
                        }
                        let from = ix;
                        let mut text = String::new();
                        loop {
                            let body = &rows[ix].text;
                            let mut end = body
                                .len()
                                .min((2 * 1024 * 1024usize).saturating_sub(text.len()));
                            while !body.is_char_boundary(end) {
                                end -= 1;
                            }
                            text.push_str(&body[..end]);
                            truncated |= end < body.len();
                            ix += 1;
                            if ix == rows.len() || rows[ix].first {
                                break;
                            }
                            if cancel.load(Ordering::Acquire) {
                                return Ok((Vec::new(), false));
                            }
                        }
                        if let Some(hit) = crate::search::message_hit(
                            summary,
                            from,
                            &rows[from].role,
                            &text,
                            query,
                            false,
                        ) {
                            hits.push(hit);
                        }
                        if hits.len() >= 400 {
                            truncated = true;
                            break 'sessions;
                        }
                    }
                }
            }
            hits.extend(crate::search::titles(&summaries, query));
            Ok((hits, truncated))
        })();
        sql(self.conn.progress_handler(0, None::<fn() -> bool>))?;
        if cancel.load(Ordering::Acquire) {
            Ok((Vec::new(), false))
        } else {
            result
        }
    }
    pub(crate) fn shared_follow_ups(&self, id: i64) -> Result<crate::follow_up::State, String> {
        self.shared_follow_ups_with_blocks(id, None)
    }
    fn shared_follow_ups_with_blocks(
        &self,
        id: i64,
        blocks: Option<&[Value]>,
    ) -> Result<crate::follow_up::State, String> {
        if self.new_chats().borrow().contains_key(&id) {
            return Ok(Default::default());
        }
        let fields = format!(
            "{},{}",
            self.shared_field("queued_messages_json", "'[]'"),
            self.shared_field("queue_status", "NULL")
        );
        let (raw, status) = sql(self.conn.query_row(
            &format!("SELECT {fields} FROM sessions WHERE id=?1"),
            [self.persisted_session_id(id)?],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
        ))?;
        let mut state: crate::follow_up::State = self
            .shared_setting(&format!("follow-up:{id}"))?
            .map(|raw| parse(&raw))
            .transpose()?
            .unwrap_or_default();
        self.shared
            .as_ref()
            .unwrap()
            .queues
            .borrow_mut()
            .insert(id, raw.clone());
        state.messages = parse::<Vec<Value>>(&raw)?.iter().map(follow_up).collect();
        let owned_blocks;
        let blocks: &[Value] = match blocks {
            Some(blocks) => blocks,
            None => {
                owned_blocks = self.shared_blocks(id)?;
                &owned_blocks
            }
        };
        state.draft = None;
        state.older_drafts.clear();
        let (mut start, mut rows) = (0, 0);
        for (at, block) in blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b["draft"] == true)
        {
            rows += blocks::project(&blocks[start..at])?.len();
            start = at + 1;
            let mut draft = follow_up(block);
            draft.at = rows;
            state.push_draft(draft);
        }
        state.paused = status.as_deref() == Some("paused") || !state.messages.is_empty();
        Ok(state)
    }
    pub(crate) fn shared_save_follow_ups(
        &self,
        id: i64,
        state: &crate::follow_up::State,
    ) -> Result<(), String> {
        self.shared_writable()?;
        let previous: crate::follow_up::State = self
            .shared_setting(&format!("follow-up:{id}"))?
            .map(|raw| parse(&raw))
            .transpose()?
            .unwrap_or_default();
        if previous.revision > state.revision {
            return Ok(());
        }
        let shared = self.shared.as_ref().unwrap();
        let cache = ChatCacheRollback::new(shared);
        let tx = self.shared_immediate_tx()?;
        self.insert_new_chat(id)?;
        let fields = self.shared_field("queued_messages_json", "'[]'");
        let raw: String = sql(self.conn.query_row(
            &format!("SELECT {fields} FROM sessions WHERE id=?1"),
            [self.persisted_session_id(id)?],
            |r| r.get(0),
        ))?;
        if self
            .shared
            .as_ref()
            .unwrap()
            .queues
            .borrow()
            .get(&id)
            .is_some_and(|expected| expected != &raw)
        {
            return Err("The message queue changed in another window. Reopen it before saving; its data was preserved.".into());
        }
        let old: Vec<Value> = parse(&raw)?;
        let messages = state
            .messages
            .iter()
            .map(|m| {
                let mut value = old
                    .iter()
                    .find(|v| v["id"].as_str() == Some(&m.id))
                    .cloned()
                    .unwrap_or(json!({}));
                update_follow_up(&mut value, m);
                value
            })
            .collect::<Vec<_>>();
        self.shared_patch(
            id,
            &[
                ("queued_messages_json", json!(encode(&messages)?)),
                (
                    "queue_status",
                    json!(if state.paused { "paused" } else { "active" }),
                ),
            ],
        )?;
        let mut blocks = self.shared_blocks(id)?;
        if !self.shared_revision_matches(id, &blocks) {
            return Err("This conversation changed in another window. Reopen it before saving; its data was preserved.".into());
        }

        let mut old_drafts = HashMap::new();
        blocks.retain(|b| {
            if b["draft"] == true {
                old_drafts.insert(b["id"].as_str().unwrap_or_default().to_owned(), b.clone());
                false
            } else {
                true
            }
        });
        let (mut at, mut row) = (0, 0);
        for draft in state.drafts() {
            while at < blocks.len() && row < draft.at {
                row += blocks::project(std::slice::from_ref(&blocks[at]))?.len();
                at += 1;
            }
            let mut value = old_drafts
                .remove(&draft.id)
                .unwrap_or_else(|| json!({"id":draft.id,"role":"user","draft":true}));
            update_follow_up(&mut value, draft);
            blocks.insert(at, value);
            at += 1;
        }
        self.shared_store_blocks(id, &blocks)?;
        self.commit_chat_write(id, tx)?;
        cache.keep();
        shared
            .snapshots
            .borrow_mut()
            .insert(id, HistoryRevision::of(&blocks));
        shared.indexed_windows.borrow_mut().remove(&id);
        shared.queues.borrow_mut().insert(id, encode(&messages)?);
        self.shared_save_setting(&format!("follow-up:{id}"), &encode(state)?)
    }
}

fn follow_up(value: &Value) -> crate::follow_up::Message {
    crate::follow_up::Message {
        id: value["id"].as_str().unwrap_or("").into(),
        text: value["text"].as_str().unwrap_or("").into(),
        prepared_prompt: value["preparedPrompt"].as_str().map(str::to_owned),
        attachments: value["attachments"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a["path"].as_str())
            .map(PathBuf::from)
            .collect(),
        mode: value["intent"].as_str().map(str::to_owned),
        error: value["error"].as_str().map(str::to_owned),
        ..Default::default()
    }
}
fn update_follow_up(value: &mut Value, message: &crate::follow_up::Message) {
    value["id"] = json!(message.id);
    value["text"] = json!(message.text);
    value["preparedPrompt"] = json!(message.prepared_prompt);
    if let Some(mode) = &message.mode {
        value["intent"] = json!(mode);
    }
    if let Some(error) = &message.error {
        value["error"] = json!(error);
    }
    if value["attachments"].is_null() {
        value["attachments"]=json!(message.attachments.iter().map(|p|json!({"id":p.to_string_lossy(),"path":p,"name":p.file_name().unwrap_or_default().to_string_lossy(),
            "mimeType":"application/octet-stream","kind":"file","size":std::fs::metadata(p).map(|m|m.len()).unwrap_or(0)})).collect::<Vec<_>>());
    }
}

#[cfg(test)]
thread_local! {
    static BLOB_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static BLOCK_JSON_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static AFTER_COMMIT: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

/// Run `action` right after the next chat write commits, as another process
/// that was waiting for the database would.
#[cfg(test)]
pub(super) fn after_next_commit(action: impl FnOnce() + 'static) {
    AFTER_COMMIT.with(|slot| *slot.borrow_mut() = Some(Box::new(action)));
}

#[cfg(test)]
fn after_commit() {
    if let Some(action) = AFTER_COMMIT.with(|slot| slot.borrow_mut().take()) {
        action();
    }
}

#[cfg(test)]
pub(super) fn reset_block_json_parses() {
    BLOCK_JSON_PARSES.with(|count| count.set(0));
}

#[cfg(test)]
pub(super) fn block_json_parses() -> usize {
    BLOCK_JSON_PARSES.with(std::cell::Cell::get)
}

#[cfg(test)]
mod load_decode_tests {
    use super::*;

    fn reset_blob_decodes() {
        BLOB_DECODES.with(|count| count.set(0));
    }
    fn blob_decodes() -> usize {
        BLOB_DECODES.with(std::cell::Cell::get)
    }

    #[test]
    fn load_session_and_reload_decode_single_blob_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let store = Store::open_natsu(&path).unwrap();
        let session = store.create("claude", "/repo").unwrap();
        let blocks = json!([
            {
                "id": "u1",
                "role": "user",
                "text": "/natsu inspect repo",
                "appRequestId": "delivered-1",
                "startedAt": 1000,
                "durationMs": 42,
                "turnModel": { "harness": "claude", "id": "sonnet" }
            },
            {
                "id": "a1",
                "role": "assistant",
                "text": "Done"
            },
            {
                "id": "u2",
                "role": "user",
                "text": "draft follow-up",
                "draft": true
            }
        ]);
        let queued = json!([
            { "id": "delivered-1", "text": "already sent" },
            { "id": "pending-1", "text": "still waiting" }
        ]);
        store
            .conn
            .execute(
                "UPDATE sessions SET blocks_json=?2, queued_messages_json=?3, has_user_message=1 WHERE id=?1",
                params![
                    store.persisted_session_id(session.id).unwrap(),
                    blocks.to_string(),
                    queued.to_string(),
                ],
            )
            .unwrap();

        let expected_transcript = store.load(session.id).unwrap();
        let expected_settings = store.agent_settings(session.id).unwrap().unwrap();
        let expected_follow_ups = store.follow_ups(session.id).unwrap();

        reset_blob_decodes();
        let loaded = store.load_session(session.id).unwrap();
        assert_eq!(blob_decodes(), 1);
        assert_eq!(loaded.transcript.rows.len(), expected_transcript.rows.len());
        let settings = loaded.settings.unwrap().unwrap();
        assert_eq!(
            settings.operator_enabled,
            expected_settings.operator_enabled
        );
        assert!(settings.operator_enabled);
        assert_eq!(settings.turns.len(), expected_settings.turns.len());
        assert_eq!(
            loaded
                .follow_ups
                .messages
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            vec!["pending-1"]
        );
        assert_eq!(
            loaded.follow_ups.messages.len(),
            expected_follow_ups.messages.len()
        );
        assert_eq!(
            loaded
                .follow_ups
                .draft
                .as_ref()
                .map(|d| (&d.id, &d.text, d.at)),
            expected_follow_ups
                .draft
                .as_ref()
                .map(|d| (&d.id, &d.text, d.at))
        );
        assert_eq!(loaded.history_before, None);

        reset_blob_decodes();
        let (reloaded, turns, before) = store.load_history_with_turns(session.id).unwrap();
        assert_eq!(blob_decodes(), 1);
        assert_eq!(reloaded.rows.len(), expected_transcript.rows.len());
        assert_eq!(turns.len(), expected_settings.turns.len());
        assert_eq!(before, None);
    }
}
