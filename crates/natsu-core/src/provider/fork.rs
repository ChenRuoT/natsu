//! Native forks use a separate connection. Never rewind or evict the parent.
use super::*;
use rewind::Rpc;
pub fn supports_native_fork(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Claude | Kind::Codex | Kind::Antigravity | Kind::Pi | Kind::Omp | Kind::OpenCode
    )
}
pub struct ForkTarget<'a> {
    pub selected: Option<&'a str>,
    pub prompts: &'a [String],
    pub index: usize,
}
impl ForkTarget<'_> {
    fn exact(&self) -> Result<&str, String> {
        self.selected
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| "No verified native ID for this reply".into())
    }
}
const PREFIX: &str = "natsu-claude-fork:";
pub fn pending_fork(id: &str) -> bool {
    id.starts_with(PREFIX)
}
pub(super) fn claude_binding(id: &str) -> Result<Option<(&str, &str, &str)>, String> {
    let Some(raw) = id.strip_prefix(PREFIX) else {
        return Ok(None);
    };
    let parts = raw.split(':').collect::<Vec<_>>();
    if let [parent, at, child] = parts.as_slice() {
        if parent != child && parts.iter().all(|v| uuid::Uuid::parse_str(v).is_ok()) {
            return Ok(Some((parent, at, child)));
        }
    }
    Err("Invalid pending Claude fork".into())
}
fn turns(rpc: &mut Rpc<'_>, thread: &str) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    let mut cursor = Value::Null;
    let mut seen = std::collections::HashSet::new();
    loop {
        let page=rpc.call("thread/turns/list",json!({"threadId":thread,"sortDirection":"asc","limit":100,"cursor":cursor,"itemsView":"notLoaded"})).map_err(|e|e.message)?;
        out.extend(
            page["data"]
                .as_array()
                .ok_or("Missing turn list")?
                .iter()
                .cloned(),
        );
        cursor = page["nextCursor"].clone();
        if cursor.is_null() {
            return Ok(out);
        }
        if !seen.insert(cursor.clone()) {
            return Err("Repeated provider cursor".into());
        }
    }
}
fn codex(rpc: &mut Rpc<'_>, parent: &str, at: &str) -> Result<String, String> {
    let before = turns(rpc, parent)?;
    let pos = before
        .iter()
        .position(|v| v["id"] == at)
        .ok_or("Unknown Codex turn")?;
    if before[pos]["status"] != "completed" || before.iter().any(|t| t["status"] == "inProgress") {
        return Err("Codex turn not complete".into());
    }
    let reply = rpc
        .call("thread/fork", json!({"threadId":parent,"lastTurnId":at}))
        .map_err(|e| e.message)?;
    let thread = &reply["thread"];
    let id = thread["id"].as_str().ok_or("Missing Codex child ID")?;
    if id == parent
        || thread["forkedFromId"] != parent
        || !turns(rpc, id)?
            .iter()
            .map(|v| &v["id"])
            .eq(before[..=pos].iter().map(|v| &v["id"]))
    {
        return Err("Codex did not confirm the requested boundary".into());
    }
    Ok(id.into())
}
fn active_entries(data: &Value) -> Result<Vec<&Value>, String> {
    let entries = data["entries"]
        .as_array()
        .ok_or("No native session entries")?;
    let by_id = entries
        .iter()
        .filter_map(|e| Some((e["id"].as_str()?, e)))
        .collect::<std::collections::HashMap<_, _>>();
    let mut path = Vec::new();
    let mut leaf = &data["leafId"];
    while !leaf.is_null() {
        let e = *by_id
            .get(leaf.as_str().ok_or("Invalid leaf")?)
            .ok_or("Incomplete session branch")?;
        if path.len() >= entries.len() {
            return Err("Invalid session branch".into());
        }
        path.push(e);
        leaf = &e["parentId"];
    }
    path.reverse();
    Ok(path)
}
fn user_text(msg: &Value) -> String {
    if let Some(s) = msg["content"].as_str() {
        return s.into();
    }
    msg["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["text"].as_str())
        .collect()
}
// Match complete prompts, ignoring only the deterministic introductions added by runtime.rs.
pub(super) fn same_prompt(native: &str, local: &str) -> bool {
    let mut text = native.trim();
    for prefix in [
        "Local workspace tools for this turn are available via ",
        "Optional native visuals are available; API reference: ",
    ] {
        if text == local.trim() {
            return true;
        }
        if text.starts_with(prefix) {
            if let Some((_, rest)) = text.split_once("\n\n") {
                text = rest.trim();
            }
        }
    }
    text == local.trim()
}
fn pi_cut(data: &Value, t: &ForkTarget<'_>, omp: bool) -> Result<(&'static str, Value), String> {
    let path = active_entries(data)?;
    let users = path
        .iter()
        .enumerate()
        .filter(|(_, e)| e["message"]["role"] == "user")
        .collect::<Vec<_>>();
    if users.len() != t.prompts.len()
        || !users
            .iter()
            .zip(t.prompts)
            .all(|((_, e), p)| same_prompt(&user_text(&e["message"]), p))
    {
        return Err("Native prompts differ from this chat".into());
    }
    let next = users.get(t.index + 1);
    let end = next.map_or(path.len(), |(i, _)| *i);
    let last = path[users[t.index].0 + 1..end]
        .iter()
        .rev()
        .find(|e| e["type"] == "message")
        .ok_or("Missing assistant reply")?;
    if last["message"]["role"] != "assistant"
        || matches!(
            last["message"]["stopReason"].as_str(),
            Some("error" | "aborted" | "toolUse")
        )
    {
        return Err("Incomplete native turn".into());
    }
    match (omp, next) {
        (true, None) => Ok(("fork", json!({}))),
        (false, None) => Ok(("clone", json!({}))),
        (true, Some(_)) => Ok(("fork", json!({"entryId":last["id"]}))),
        (false, Some((_, entry))) => Ok(("fork", json!({"entryId":entry["id"]}))),
    }
}
fn pi(
    rpc: &mut Rpc<'_>,
    parent: &str,
    t: &ForkTarget<'_>,
    omp: bool,
) -> Result<String, rewind::RewindError> {
    let state = rpc.call("get_state", json!({}))?;
    if rewind::pi_binding(&state).as_deref() != Some(parent)
        || state["isStreaming"] == true
        || state["isCompacting"] == true
    {
        return Err("Session unavailable or busy".into());
    }
    let entries = rpc.call("get_entries", json!({}))?;
    let (method, args) = pi_cut(&entries, t, omp)?;
    let result = rpc.call(method, args)?;
    if result["cancelled"] != false {
        return Err("Fork not confirmed".into());
    }
    let child = rewind::pi_binding(&rpc.call("get_state", json!({}))?).ok_or("No child ID")?;
    let after = rpc.call("get_entries", json!({}))?;
    pi_cut(
        &after,
        &ForkTarget {
            selected: None,
            prompts: &t.prompts[..=t.index],
            index: t.index,
        },
        omp,
    )?;
    Ok(child)
}
pub fn fork_session(request: Request, target: ForkTarget<'_>) -> Result<String, String> {
    let kind = request.kind;
    let parent = request
        .provider_id
        .as_deref()
        .filter(|s| !s.is_empty() && !pending_fork(s))
        .ok_or("No persisted parent session")?;
    if !supports_native_fork(kind)
        || request.settings.text_only
        || target.index >= target.prompts.len()
    {
        return Err("Native fork unavailable".into());
    }
    if kind == Kind::Claude {
        let binding = format!(
            "{PREFIX}{parent}:{}:{}",
            target.exact()?,
            uuid::Uuid::new_v4()
        );
        claude_binding(&binding)?;
        return Ok(binding);
    }
    if kind == Kind::OpenCode {
        return opencode::fork(&request, target);
    }
    let mut cmd = Command::new(&request.binary);
    child_environment(&mut cmd, &request.settings.environment);
    request.settings.account.apply(kind, &mut cmd)?;
    if kind.is_pi() {
        pi::configure(&mut cmd, &request, false)
    } else {
        cmd.arg(if kind == Kind::Codex {
            "app-server"
        } else {
            "acp"
        });
    }
    cmd.current_dir(&request.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    process::isolate(&mut cmd);
    let mut wire = parked::Wire::spawn(&mut cmd, &request)?;
    let mut rpc = Rpc {
        wire: &mut wire,
        serial: 200,
        fork: true,
        pi: kind.is_pi(),
    };
    let child = if kind.is_pi() {
        pi(&mut rpc, parent, &target, kind == Kind::Omp).map_err(|e| e.message)?
    } else if kind == Kind::Codex {
        rpc.call(
            "initialize",
            json!({"clientInfo":{"name":"natsu_native","version":env!("CARGO_PKG_VERSION")}}),
        )
        .map_err(|e| e.message)?;
        write_json(&mut rpc.wire.stdin, json!({"method":"initialized"}))?;
        codex(&mut rpc, parent, target.exact()?)?
    } else {
        let init = rpc
            .call(
                "initialize",
                json!({"protocolVersion":1,"clientCapabilities":{}}),
            )
            .map_err(|e| e.message)?;
        let cap = &init["agentCapabilities"]["sessionCapabilities"]["fork"];
        if !cap.is_object() && cap != true {
            return Err("Antigravity does not advertise fork".into());
        }
        let mut params = json!({"sessionId":parent,"cwd":request.cwd,"mcpServers":[]});
        if target.index + 1 < target.prompts.len() {
            let version = init["agentInfo"]["version"]
                .as_str()
                .unwrap_or_default()
                .split('.')
                .filter_map(|p| p.parse::<u32>().ok())
                .collect::<Vec<_>>();
            if version.as_slice() < [1, 5, 28].as_slice() {
                return Err("Antigravity message fork not verified".into());
            }
            params["_meta"] = agy_boundary(target.exact()?);
        }
        rpc.call("session/fork", params).map_err(|e| e.message)?["sessionId"]
            .as_str()
            .ok_or("Missing ACP child ID")?
            .to_owned()
    };
    if child.trim().is_empty() || child == parent {
        return Err("Invalid fork session ID".into());
    }
    Ok(child)
}
fn agy_boundary(id: &str) -> Value {
    json!({"jetbrains":{"air":{"fork":{"messageId":id}}}})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fork_pi_and_omp_boundaries() {
        let data = json!({"leafId":"4","entries":[{"type":"message","id":"1","message":{"role":"user","content":"A"}},{"type":"message","id":"2","parentId":"1","message":{"role":"assistant"}},{"type":"message","id":"3","parentId":"2","message":{"role":"user","content":"B"}},{"type":"message","id":"4","parentId":"3","message":{"role":"assistant"}}]});
        let mut t = ForkTarget {
            selected: None,
            prompts: &["A".into(), "B".into()],
            index: 0,
        };
        assert_eq!(pi_cut(&data, &t, false).unwrap().1["entryId"], "3");
        assert_eq!(pi_cut(&data, &t, true).unwrap().1["entryId"], "2");
        t.index = 1;
        assert_eq!(pi_cut(&data, &t, false).unwrap().0, "clone");
        assert_eq!(pi_cut(&data, &t, true).unwrap().1, json!({}));
    }
    #[test]
    fn fork_antigravity_message_boundary() {
        assert_eq!(
            agy_boundary("step-1")
                .pointer("/jetbrains/air/fork/messageId")
                .unwrap(),
            "step-1"
        );
    }
    #[test]
    fn fork_pending_requires_valid_ids() {
        assert!(claude_binding("natsu-claude-fork:p:a:c").is_err());
        assert!(claude_binding("existing").unwrap().is_none());
    }
}
