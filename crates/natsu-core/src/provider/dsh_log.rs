//! dsh pins its sandbox at session creation. ACP exposes neither that setting
//! nor model usage, but the local v4 journal records both.
use super::{AccessMode, Request, Settings, TurnMetrics};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub(super) fn mode(settings: &Settings) -> &'static str {
    if settings.plan || settings.access == AccessMode::ReadOnly {
        "read-only"
    } else if settings.access == AccessMode::FullAccess {
        "danger-full-access"
    } else {
        "workspace-write"
    }
}

// Some Windows installations set a literal DSH_HOME in their launcher.
// Do not execute or expand shell expressions to discover it.
fn home(request: &Request) -> Option<PathBuf> {
    let binary = &request.binary;
    if matches!(
        binary.extension().and_then(|ext| ext.to_str()),
        Some("cmd" | "bat")
    ) {
        let mut text = String::new();
        if let Ok(file) = std::fs::File::open(binary) {
            let _ = file.take(65536).read_to_string(&mut text);
            for line in text.lines() {
                let line = line.trim().trim_start_matches('@');
                if let Some((key, value)) = line.split_once('=') {
                    let path = PathBuf::from(value.trim_end_matches('"'));
                    if key.replace('"', "").eq_ignore_ascii_case("set DSH_HOME")
                        && path.is_absolute()
                    {
                        return Some(path);
                    }
                }
            }
        }
    }
    let mut child = std::process::Command::new(binary);
    super::child_environment(&mut child, &request.settings.environment);
    let configured = child
        .get_envs()
        .find(|(key, _)| *key == "DSH_HOME")
        .and_then(|(_, value)| value.map(PathBuf::from));
    configured
        .or_else(|| std::env::var_os("DSH_HOME").map(PathBuf::from))
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| request.cwd.join(path))
        .or_else(|| crate::accounts::home().map(|p| p.join(".dsh")))
}

pub(super) struct Cursor {
    path: PathBuf,
    offset: u64,
}

fn locate(root: &Path, id: &str) -> Option<PathBuf> {
    // The cwd key is opaque and differs between platforms.
    root.join("sessions")
        .read_dir()
        .ok()?
        .flatten()
        .map(|dir| dir.path().join(id).join("session.v4.jsonl.zstd"))
        .find(|p| p.is_file())
}

fn rows(file: std::fs::File, limit: u64) -> Option<impl Iterator<Item = Option<Value>>> {
    let mut decoder = zstd::Decoder::new(file).ok()?;
    decoder.window_log_max(26).ok()?;
    Some(
        BufReader::new(decoder.take(limit))
            .lines()
            .map(|line| serde_json::from_str(&line.ok()?).ok()),
    )
}

fn open_cursor(request: &Request, id: &str) -> Option<(Cursor, Option<String>)> {
    uuid::Uuid::parse_str(id).ok()?;
    let path = locate(&home(request)?, id)?;
    let file = std::fs::File::open(&path).ok()?;
    let offset = file.metadata().ok()?.len();
    let saved = rows(file, 65536)?
        .take(5)
        .flatten()
        .find(|row| row["type"] == "sandbox/mode")
        .and_then(|row| row["data"]["mode"].as_str().map(str::to_owned));
    Some((Cursor { path, offset }, saved))
}

pub(super) fn begin(request: &Request, id: &str) -> Result<Option<Cursor>, String> {
    let (cursor, saved) = open_cursor(request, id).unzip();
    let desired = mode(&request.settings);
    // Never assume a resumed full-access session was restricted by a new env.
    let resumed = request.provider_id.as_deref() == Some(id);
    match saved.flatten().as_deref() {
        Some("read-only") => {}
        Some("workspace-write") if desired != "read-only" => {}
        None if !resumed => {}
        _ if desired == "danger-full-access" => {}
        _ => return Err("Cannot confirm the requested restrictions for this saved dsh session. Start a new chat to restrict access.".into()),
    }
    Ok(cursor)
}

impl Cursor {
    pub(super) fn finish(self) -> Option<(TurnMetrics, Option<String>)> {
        // Each append is a fresh zstd frame. Never attribute an earlier turn
        // when a prompt fails, the file is replaced or a write is incomplete.
        let mut file = std::fs::File::open(self.path).ok()?;
        file.seek(SeekFrom::Start(self.offset)).ok()?;
        summarize(rows(file, 64 << 20)?)
    }
}

fn summarize(rows: impl Iterator<Item = Option<Value>>) -> Option<(TurnMetrics, Option<String>)> {
    let mut turn = None;
    let mut metrics = TurnMetrics::default();
    let mut model = None;
    for row in rows {
        let row = row?;
        let data = &row["data"];
        match row["type"].as_str()? {
            "turn/start" => {
                if turn.is_some() {
                    return None;
                }
                turn = Some(data["turn"].as_u64()?);
            }
            "turn/end" if turn.is_some() && data["turn"].as_u64() == turn => {
                let total = metrics
                    .input_tokens
                    .checked_add(metrics.cache_read_tokens)?
                    .checked_add(metrics.cache_write_tokens)?;
                metrics.cache_hit_percent = if total > 0 {
                    Some(100. * metrics.cache_read_tokens as f64 / total as f64)
                } else {
                    None
                };
                return metrics.reported().then_some((metrics, model));
            }
            "assistant/message" if turn.is_some() && data["turn"].as_u64() == turn => {
                let usage = &data["usage"];
                if usage.is_null() {
                    continue;
                }
                let output = usage["outputTokens"].as_u64()?;
                metrics.output_tokens = metrics.output_tokens.checked_add(output)?;
                metrics.input_tokens = metrics
                    .input_tokens
                    .checked_add(usage["inputTokens"].as_u64()?)?;
                metrics.cache_read_tokens = metrics
                    .cache_read_tokens
                    .checked_add(usage["cacheReadTokens"].as_u64().unwrap_or(0))?;
                metrics.cache_write_tokens = metrics
                    .cache_write_tokens
                    .checked_add(usage["cacheWriteTokens"].as_u64().unwrap_or(0))?;
                if let Some(name) = data["message"]["source"]["model"].as_str() {
                    model = Some(name.to_owned());
                }
                if let Some(ms) = duration(&data["stream"])
                    .filter(|ms| *ms >= TurnMetrics::SHORTEST_TIMED_MS && output > 0)
                {
                    metrics.timed_output_tokens += output;
                    metrics.timed_output_ms = metrics.timed_output_ms.checked_add(ms)?;
                }
            }
            _ => {}
        }
    }
    None
}

fn duration(stream: &Value) -> Option<u64> {
    let chunks = stream.as_array()?;
    let start = chunks
        .iter()
        .find(|s| s["chunk"]["type"] == "block-start")?["time"]
        .as_u64()?;
    let end = chunks
        .iter()
        .rev()
        .find(|s| s["chunk"]["type"] == "finish")?["time"]
        .as_u64()?;
    end.checked_sub(start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn append(path: &Path, events: &[Value]) {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        let mut frame = zstd::Encoder::new(&mut file, 1).unwrap();
        for event in events {
            writeln!(frame, "{event}").unwrap();
        }
        frame.finish().unwrap();
    }

    #[test]
    fn dsh_reads_only_new_complete_frames_and_checks_pinned_permissions() {
        let temp = tempfile::tempdir().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let dir = temp.path().join("sessions/key").join(&id);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.v4.jsonl.zstd");
        let mut request = Request {
            binary: temp.path().join("dsh.cmd"),
            kind: super::super::Kind::Dsh,
            cwd: temp.path().into(),
            prompt: String::new(),
            provider_id: Some(id.clone()),
            model: None,
            settings: Default::default(),
        };
        std::fs::write(
            &request.binary,
            format!("@set \"DSH_HOME={}\"", temp.path().display()),
        )
        .unwrap();
        request.settings.access = AccessMode::Supervised;
        assert!(begin(&request, &id).is_err());
        append(
            &path,
            &[
                json!({"type":"session"}),
                json!({"type":"sandbox/mode","data":{"mode":"danger-full-access"}}),
            ],
        );
        request.settings.access = AccessMode::FullAccess;
        request.settings.plan = true;
        assert!(begin(&request, &id).is_err());
        request.settings.plan = false;
        let start = json!({"type":"turn/start","data":{"turn":2}});
        let message = |at: u64| {
            json!({"type":"assistant/message","data":{
                "turn":2,
                "usage":{"inputTokens":2,"outputTokens":50,"cacheReadTokens":6,"cacheWriteTokens":2},
                "message":{"source":{"model":"flash"}},
                "stream":[{"time":at,"chunk":{"type":"block-start"}},{"time":at+400,"chunk":{"type":"finish"}}]
            }})
        };
        let end = json!({"type":"turn/end","data":{"turn":2}});
        append(&path, &[start.clone(), message(1), end.clone()]);
        let mut protocol = super::super::Protocol::new(request.clone());
        let mut out = Vec::new();
        protocol.acp_start(&mut out).unwrap();
        let prompt = loop {
            let sent: Value = serde_json::from_slice(&std::mem::take(&mut out)).unwrap();
            if sent["method"] == "session/prompt" {
                break sent["id"].clone();
            }
            protocol
                .frame(
                    json!({"id":sent["id"],"result":{
                        "agentCapabilities":{"sessionCapabilities":{"resume":{}}},
                        "sessionId":id
                    }}),
                    &mut out,
                )
                .unwrap();
        };
        append(&path, &[start, message(2000)]);
        append(&path, &[message(12000), end]);
        let events = protocol
            .frame(
                json!({"id":prompt,"result":{"stopReason":"end_turn"}}),
                &mut out,
            )
            .unwrap();
        use super::super::Event;
        assert!(events.contains(&Event::Model("flash".into())));
        let metrics = events
            .iter()
            .find_map(|event| match event {
                Event::Metrics(m) => Some(m),
                _ => None,
            })
            .unwrap();
        assert_eq!(metrics.input_tokens, 4);
        assert_eq!(metrics.cache_hit_percent, Some(60.));
        assert_eq!(metrics.timed_output_tokens, 100);
        assert_eq!(metrics.timed_output_ms, 800);
        let cursor = begin(&request, &id).unwrap().unwrap();
        append(&path, &[json!({"type":"turn/start","data":{"turn":3}})]);
        assert!(cursor.finish().is_none());
    }
}
