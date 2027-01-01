//! The lease survives a closed pane and a desktop restart. A missing PID is
//! deliberately not evidence of exit (crash between CreateProcess and UPDATE).
use super::{Session, Store};
use crate::{
    accounts::Profile,
    provider::{self, Kind},
};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Read},
    path::Path,
};

fn init(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS terminal_control(
        session TEXT PRIMARY KEY, provider TEXT NOT NULL, thread TEXT NOT NULL,
        binding TEXT NOT NULL, pid INTEGER, UNIQUE(provider,thread));
        CREATE TABLE IF NOT EXISTS terminal_returns(
            session TEXT NOT NULL, provider TEXT NOT NULL, thread TEXT NOT NULL,
            PRIMARY KEY(session,provider,thread));",
    )
    .map_err(|e| e.to_string())
}

pub struct Binding {
    key: String,
    path: std::path::PathBuf,
    writer_lock: Option<std::path::PathBuf>,
    kind: Kind,
    id: String,
}

impl Binding {
    // Recent Codex versions also hold an OS lock while writing. An old
    // lock file by itself is not evidence of a live process. Never create,
    // truncate or remove a provider-owned file to test it.
    fn check_writer(&self) -> Result<Option<std::fs::File>, String> {
        let Some(path) = &self.writer_lock else {
            return Ok(None);
        };
        let file = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        file.try_lock()
            .map_err(|_| "Cannot verify release of the Codex thread writer")?;
        Ok(Some(file))
    }
    pub fn checkpoint(&self) -> Result<String, String> {
        let _writer = self.check_writer()?;
        let mut file = std::fs::File::open(&self.path).map_err(|e| e.to_string())?;
        let mut hash = Sha256::new();
        let length = std::io::copy(&mut file, &mut hash).map_err(|e| e.to_string())?;
        Ok(format!("{}:{length}:{:x}", self.key, hash.finalize()))
    }
    /// A read-only view, never replayed as prompts. Either show all supported
    /// text in this interval or explicitly report that the preview failed.
    fn preview(&self, checkpoint: &str) -> Result<String, String> {
        let unavailable = "Terminal history changed or is unsupported. No messages imported. Review the CLI transcript.";
        let mut parts = checkpoint.split(':');
        if parts.next() != Some(&self.key) {
            return Err(unavailable.into());
        }
        let length = parts
            .next()
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or(unavailable)?;
        let mut file = std::fs::File::open(&self.path).map_err(|e| e.to_string())?;
        let mut hash = Sha256::new();
        let count =
            std::io::copy(&mut file.by_ref().take(length), &mut hash).map_err(|e| e.to_string())?;
        if count != length || parts.next() != Some(format!("{:x}", hash.finalize()).as_str()) {
            return Err(unavailable.into());
        }
        let mut delta = String::new();
        file.take(1024 * 1024 + 1)
            .read_to_string(&mut delta)
            .map_err(|e| e.to_string())?;
        if delta.len() > 1024 * 1024 || (!delta.is_empty() && !delta.ends_with('\n')) {
            return Err(unavailable.into());
        }
        let mut rows = Vec::new();
        for line in delta.lines() {
            let v: serde_json::Value = serde_json::from_str(line).map_err(|_| unavailable)?;
            if self.kind == Kind::Codex {
                // The rollout also writes response_item messages for model
                // context, including environment blocks marked as user input.
                // Only event_msg represents what was shown in the TUI.
                if v["type"] == "session_meta" || v["payload"]["type"] == "thread_rolled_back" {
                    return Err(unavailable.into());
                }
                if v["type"] != "event_msg" {
                    continue;
                }
                let role = match v["payload"]["type"].as_str() {
                    Some("user_message") => "user",
                    Some("agent_message") => "assistant",
                    _ => continue,
                };
                let text = v["payload"]["message"].as_str().ok_or(unavailable)?;
                rows.push(format!("{role} · {text}"));
                continue;
            }
            if (v["type"] != "user" && v["type"] != "assistant") || v["isMeta"] == true {
                continue;
            }
            if v["sessionId"] != self.id || v["isSidechain"] == true {
                return Err(unavailable.into());
            }
            let message = &v["message"];
            let Some(role @ ("user" | "assistant")) = message["role"].as_str() else {
                return Err(unavailable.into());
            };
            let content = &message["content"];
            let text = if let Some(text) = content.as_str() {
                text.to_owned()
            } else {
                content
                    .as_array()
                    .ok_or(unavailable)?
                    .iter()
                    .filter(|part| {
                        matches!(
                            part["type"].as_str(),
                            Some("text" | "input_text" | "output_text")
                        )
                    })
                    .map(|part| part["text"].as_str().ok_or(unavailable))
                    .collect::<Result<Vec<_>, _>>()?
                    .join("\n")
            };
            if !text.is_empty() {
                rows.push(format!("{role} · {text}"));
            }
        }
        if rows.is_empty() && !delta.is_empty() {
            return Err(
                "No displayable terminal messages found. Review the CLI transcript.".into(),
            );
        }
        Ok(rows.join("\n\n"))
    }
}

pub fn binding(session: &Session, profile: &Profile, cwd: &str) -> Result<Binding, String> {
    let (kind, id) =
        provider::check_terminal_handoff_eligibility(session).map_err(|e| e.to_string())?;
    let home = profile.home(kind)?;
    let path = crate::accounts::terminal_log(&home, kind, &id)?;
    if path.extension().is_none_or(|ext| ext != "jsonl") || path.is_symlink() {
        return Err("Expected an uncompressed local transcript".into());
    }
    let dir = Path::new(cwd).canonicalize().map_err(|e| e.to_string())?;
    let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
    let mut verified = false;
    for line in BufReader::new(file.take(8 * 1024 * 1024)).lines() {
        let line = line.map_err(|e| e.to_string())?;
        let record: serde_json::Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
        let (thread, location) = if kind == Kind::Codex {
            if record["type"] != "session_meta" {
                continue;
            }
            (&record["payload"]["id"], &record["payload"]["cwd"])
        } else {
            (&record["sessionId"], &record["cwd"])
        };
        if thread != &id || location.is_null() {
            continue;
        }
        verified = location
            .as_str()
            .and_then(|s| Path::new(s).canonicalize().ok())
            .as_ref()
            == Some(&dir);
        break;
    }
    if !verified {
        return Err("Cannot verify transcript session ID and working directory".into());
    }
    let identity = profile.identity(kind).map(|i| (i.email, i.organization));
    let writer_lock =
        (kind == Kind::Codex).then(|| home.join("thread-writer-locks").join(format!("{id}.lock")));
    let bytes = serde_json::to_vec(&(
        kind.id(),
        &id,
        &profile.id,
        identity,
        home,
        dir,
        &path,
        session.cwd.as_str(),
    ))
    .map_err(|e| e.to_string())?;
    Ok(Binding {
        writer_lock,
        key: format!("{:x}", Sha256::digest(bytes)),
        path,
        kind,
        id,
    })
}

#[cfg(windows)]
fn exited(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GetLastError, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };
    // Access denied, wait failure or PID reuse must leave the lease held.
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return GetLastError() == ERROR_INVALID_PARAMETER;
        }
        let done = WaitForSingleObject(handle, 0) == WAIT_OBJECT_0;
        CloseHandle(handle);
        done
    }
}
#[cfg(unix)]
fn exited(pid: u32) -> bool {
    // Signal zero only checks existence and permissions.
    pid <= i32::MAX as u32
        && unsafe { libc::kill(pid as i32, 0) } == -1
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

impl Store {
    pub(super) fn require_terminal_release(&self, key: &str) -> Result<(), String> {
        if !super::shared::has_table(&self.conn, "terminal_control")? {
            return Ok(());
        }
        let held: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM terminal_control WHERE session=?1)",
                [key],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if held {
            return Err("Return to Natsu before deleting this session or its worktree".into());
        }
        Ok(())
    }
    pub fn terminal_returned(&self, s: &Session) -> Result<bool, String> {
        if s.id < 0
            || s.provider_id.is_none()
            || !super::shared::has_table(&self.conn, "terminal_returns")?
        {
            return Ok(false);
        }
        self.conn.query_row("SELECT EXISTS(SELECT 1 FROM terminal_returns WHERE session=?1 AND provider=?2 AND thread=?3)",
            params![self.persisted_session_id(s.id)?,s.provider,s.provider_id],|r|r.get(0)).map_err(|e|e.to_string())
    }
    pub fn terminal_owned(&self, s: &Session) -> Result<bool, String> {
        if s.id < 0 || !super::shared::has_table(&self.conn, "terminal_control")? {
            return Ok(false);
        }
        self.conn.query_row("SELECT EXISTS(SELECT 1 FROM terminal_control WHERE session=?1 OR (provider=?2 AND thread=?3))",
            params![self.persisted_session_id(s.id)?,s.provider,s.provider_id],|r|r.get(0)).map_err(|e|e.to_string())
    }
    pub fn claim_terminal(&self, s: &Session, binding: &str) -> Result<(), String> {
        // Opening legacy databases must not change their schema.
        init(&self.conn)?;
        // Two local chats bound to the same native ID cannot be independently
        // reserved with the per-chat runtime lock.
        let sql = if self.shared.is_some() {
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE harness=?1 AND provider_session_id=?2 AND id<>?3)"
        } else {
            "SELECT EXISTS(SELECT 1 FROM native_sessions WHERE provider=?1 AND provider_id=?2 AND id<>?3)"
        };
        let alias: bool = self
            .conn
            .query_row(
                sql,
                params![s.provider, s.provider_id, self.persisted_session_id(s.id)?],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if alias {
            return Err("Multiple chats reference this provider session".into());
        }
        self.conn
            .execute(
                "INSERT INTO terminal_control(session,provider,thread,binding) VALUES(?1,?2,?3,?4)",
                params![
                    self.persisted_session_id(s.id)?,
                    s.provider,
                    s.provider_id,
                    binding
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn record_terminal_start(&self, id: i64, pid: Option<u32>) -> Result<(), String> {
        let key = self.persisted_session_id(id)?;
        let changed = match pid {
            Some(pid) if pid > 1 => self.conn.execute(
                "UPDATE terminal_control SET pid=?2 WHERE session=?1 AND pid IS NULL",
                params![key, pid],
            ),
            Some(_) => return Err("Cannot verify terminal PID".into()),
            None => self.conn.execute(
                "DELETE FROM terminal_control WHERE session=?1 AND pid IS NULL",
                [key],
            ),
        }
        .map_err(|e| e.to_string())?;
        if changed != 1 {
            return Err("Terminal reservation changed".into());
        }
        Ok(())
    }
    pub fn return_to_natsu(
        &self,
        s: &Session,
        binding: &Binding,
    ) -> Result<Result<String, String>, String> {
        let checkpoint: String = self
            .conn
            .query_row(
                "SELECT binding FROM terminal_control WHERE session=?1",
                [self.persisted_session_id(s.id)?],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if checkpoint.split(':').next() != Some(&binding.key) {
            return Err("Terminal account, session or directory changed".into());
        }
        let _writer = binding.check_writer()?;
        self.release_terminal(s, &checkpoint)?;
        Ok(binding.preview(&checkpoint))
    }
    fn release_terminal(&self, s: &Session, binding: &str) -> Result<(), String> {
        let key = self.persisted_session_id(s.id)?;
        let pid:Option<u32>=self.conn.query_row("SELECT pid FROM terminal_control WHERE session=?1 AND provider=?2 AND thread=?3 AND binding=?4",
            params![key,s.provider,s.provider_id,binding],|r|r.get(0)).optional().map_err(|e|e.to_string())?
            .ok_or("Terminal account, session or directory changed")?;
        let pid = pid.ok_or("Terminal start was interrupted. Cannot verify process exit.")?;
        if !exited(pid) {
            return Err("Exit the CLI before returning to Natsu".into());
        }
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT OR IGNORE INTO terminal_returns(session,provider,thread) VALUES(?1,?2,?3)",
            params![key, s.provider, s.provider_id],
        )
        .map_err(|e| e.to_string())?;
        let changed = tx
            .execute(
                "DELETE FROM terminal_control WHERE session=?1 AND pid=?2",
                params![key, pid],
            )
            .map_err(|e| e.to_string())?;
        if changed != 1 {
            return Err("Terminal reservation changed".into());
        }
        tx.commit().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_control_reopens_fails_closed_and_releases_once() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.db");
        let mut db = Store::open_natsu(&path).unwrap();
        let mut s = db.create("codex", tmp.path().to_str().unwrap()).unwrap();
        s.provider_id = Some("synthetic-id".into());
        db.provider_id(s.id, "synthetic-id").unwrap();
        db.claim_terminal(&s, "profile").unwrap();
        assert!(db.delete(s.id).is_err());
        assert!(db.detach_worktree(&s.cwd, "other").is_err());
        assert!(db.release_terminal(&s, "profile").is_err());
        assert!(db
            .require_terminal_release(&db.persisted_session_id(s.id).unwrap())
            .is_err());
        db.record_terminal_start(s.id, None).unwrap();
        assert!(!db.terminal_owned(&s).unwrap());
        db.claim_terminal(&s, "profile").unwrap();
        let mut alias = db.create("codex", &s.cwd).unwrap();
        alias.provider_id = s.provider_id.clone();
        assert!(db.terminal_owned(&alias).unwrap());
        assert!(db.claim_terminal(&alias, "profile").is_err());
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "terminal_control_child", "--ignored"])
            .spawn()
            .unwrap();
        db.record_terminal_start(s.id, Some(child.id())).unwrap();
        assert!(db.record_terminal_start(s.id, None).is_err());
        child.wait().unwrap();
        drop(db);
        let db = Store::open_natsu(&path).unwrap();
        let _ = db.sessions().unwrap();
        assert!(db.terminal_owned(&s).unwrap());
        assert!(db.release_terminal(&s, "wrong account").is_err());
        assert!(db.release_terminal(&alias, "profile").is_err());
        db.release_terminal(&s, "profile").unwrap();
        assert!(db.terminal_returned(&s).unwrap());
        db.provider_id(alias.id, "synthetic-id").unwrap();
        assert!(db.claim_terminal(&s, "profile").is_err());
        db.reset_provider_id(alias.id).unwrap();
        assert!(db.release_terminal(&s, "profile").is_err());
        db.claim_terminal(&s, "profile").unwrap();
        db.record_terminal_start(s.id, Some(std::process::id()))
            .unwrap();
        assert!(db.release_terminal(&s, "profile").is_err());
    }

    #[test]
    fn terminal_control_requires_exact_native_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = Profile::new("synthetic", tmp.path());
        let db = Store::open(Path::new(":memory:")).unwrap();
        for kind in [Kind::Claude, Kind::Codex] {
            let mut s = db.create(kind.id(), tmp.path().to_str().unwrap()).unwrap();
            s.provider_id = Some("test-id".into());
            let home = profile.home(kind).unwrap();
            let log = home.join(if kind == Kind::Claude {
                "projects/fake/test-id.jsonl"
            } else {
                "sessions/2026/rollout-test-id.jsonl"
            });
            std::fs::create_dir_all(log.parent().unwrap()).unwrap();
            assert!(binding(&s, &profile, &s.cwd).is_err());
            let line = if kind == Kind::Claude {
                serde_json::json!({"sessionId":"test-id","cwd":s.cwd})
            } else {
                serde_json::json!({"type":"session_meta","payload":{"id":"test-id","cwd":s.cwd}})
            };
            std::fs::write(&log, format!("{line}\n")).unwrap();
            let link = binding(&s, &profile, &s.cwd).unwrap();
            if let Some(lock) = &link.writer_lock {
                std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
                let owner = std::fs::File::create(lock).unwrap();
                owner.try_lock().unwrap();
                assert!(link.checkpoint().is_err());
                drop(owner);
            }
            let checkpoint = link.checkpoint().unwrap();
            let message = serde_json::json!({"role":"assistant","content":[{"type":"text","text":"only new text"}]});
            let record = if kind == Kind::Claude {
                serde_json::json!({"sessionId":"test-id","type":"assistant","message":message})
            } else {
                serde_json::json!({"type":"event_msg","payload":{"type":"agent_message","message":"only new text"}})
            };
            let context = if kind == Kind::Codex {
                let injected = serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"environment"}]}});
                let duplicate = serde_json::json!({"type":"response_item","payload":message});
                format!("{injected}\n{duplicate}\n")
            } else {
                String::new()
            };
            std::fs::write(&log, format!("{line}\n{context}{record}\n")).unwrap();
            assert_eq!(
                link.preview(&checkpoint).unwrap(),
                "assistant · only new text"
            );
            std::fs::write(&log, format!("{line}\n{{")).unwrap();
            assert!(link.preview(&checkpoint).is_err());
            assert!(binding(&s, &profile, home.to_str().unwrap()).is_err());
            std::fs::write(&log, line.to_string().replace("test-id", "other")).unwrap();
            assert!(binding(&s, &profile, &s.cwd).is_err());
        }
    }
}
