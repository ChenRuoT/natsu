//! Keeps `natsu.db-wal` from staying at its largest size (#248). SQLite reuses
//! the file once every reader has moved on, but never shrinks it by itself.
use super::*;

/// What the file is cut back to when SQLite starts it over. Tests use a small
/// limit so they need not write hundreds of megabytes.
const LIMIT: u64 = if cfg!(test) { 256 << 10 } else { 64 << 20 };
/// A file this large means SQLite could not start it over for many saves.
const REPORT: u64 = LIMIT * 4;

/// Only the writer starts the WAL over, so only it needs the limit. This costs
/// no checkpoint of its own: a startup one could wait on another reader.
pub(super) fn bound(conn: &Connection) -> Result<(), String> {
    sql(conn.pragma_update(None, "journal_size_limit", LIMIT as i64))
}

impl Store {
    /// A log line when the WAL has outgrown its limit, and again each time it
    /// doubles. It says whether a reader is what keeps it from shrinking.
    pub fn wal_report(&self) -> Option<String> {
        let shared = self.shared.as_ref()?;
        let mut file = self.path.clone().into_os_string();
        file.push("-wal");
        let size = std::fs::metadata(file).ok()?.len();
        if size < REPORT {
            shared.wal_reported.set(0);
            return None;
        }
        if size < shared.wal_reported.get().saturating_mul(2) {
            return None;
        }
        shared.wal_reported.set(size);
        // Passive never waits for a reader or another writer.
        let state = self
            .conn
            .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
                Ok((row.get::<_, i64>(1)?, row.get::<_, i64>(2)?))
            });
        let mb = size >> 20;
        Some(match state {
            Ok((frames, copied)) if copied < frames => format!(
                "natsu.db-wal is {mb} MB: a reader or another connection holds {} of {frames} frames",
                frames - copied
            ),
            Ok((frames, _)) => {
                format!("natsu.db-wal is {mb} MB: all {frames} frames are copied, so it can shrink")
            }
            Err(error) => format!("natsu.db-wal is {mb} MB and its checkpoint failed: {error}"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wal_shrinks_once_a_blocking_reader_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("natsu.db");
        let mut store = Store::open_natsu(&path).unwrap();
        let id = store.create("codex", "/project").unwrap().id;
        // Changing one column rewrites the whole row, so the small writes that
        // let the WAL start over go to a chat without a long history.
        let small = store.create("codex", "/project").unwrap().id;
        let size = || {
            std::fs::metadata(dir.path().join("natsu.db-wal"))
                .unwrap()
                .len()
        };
        assert_eq!(store.wal_report(), None);

        let reader = Connection::open(&path).unwrap();
        reader
            .execute_batch("BEGIN; SELECT count(*) FROM sessions;")
            .unwrap();
        for save in 0..8 {
            let text = save.to_string().repeat(1 << 20);
            store
                .write_rows(
                    id,
                    0,
                    &[Row {
                        role: "assistant".into(),
                        text,
                        first: true,
                        sent_at: None,
                        delivered: false,
                    }],
                )
                .unwrap();
        }
        let grown = size();
        assert!(grown > 8 << 20, "the WAL only reached {grown} bytes");
        let report = store.wal_report().unwrap();
        assert!(report.contains("a reader"), "{report}");
        assert_eq!(store.wal_report(), None, "the same size is reported once");

        reader.execute_batch("COMMIT").unwrap();
        for title in ["One", "Two", "Three"] {
            store.shared_title(small, title).unwrap();
        }
        let left = size();
        assert!(left <= LIMIT, "{left} bytes are left of {grown}");
        assert_eq!(store.wal_report(), None);
    }
}
