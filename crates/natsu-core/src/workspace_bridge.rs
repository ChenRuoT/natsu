//! Turn-local workspace transport. Shares only loopback framing with the
//! app bridge. The receiver belongs exclusively to the running provider turn.
use crate::mono::bridge;
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path, process::Command};
type Env = HashMap<String, String>;
pub const KEYS: [&str; 4] = [
    "NATSU_WORKSPACE_ENDPOINT",
    "NATSU_WORKSPACE_TOKEN",
    "NATSU_WORKSPACE_SESSION",
    "NATSU_WORKSPACE_EXECUTABLE",
];
pub const NAME: &str = "natsu_workspace";
pub const READS: [&str; 3] = ["workspace_context", "workspace_list", "workspace_resolve"];
pub const WRITES: [&str; 4] = [
    "workspace_use_temporarily",
    "workspace_propose_move",
    "workspace_start_linked",
    "workspace_create_and_focus",
];

pub struct Server {
    _listener: bridge::Server,
    pub calls: async_channel::Receiver<bridge::Call>,
    pub environment: Env,
}
impl Server {
    pub fn start(session: i64, exe: &Path) -> Result<Self, String> {
        let (listener, calls) = bridge::Server::start()?;
        let mut environment: Env = listener
            .environment(session)
            .into_iter()
            .map(|(k, v)| (k.replace("NATSU_APP_", "NATSU_WORKSPACE_"), v))
            .collect();
        environment.insert(KEYS[3].into(), exe.to_string_lossy().into_owned());
        Ok(Self {
            _listener: listener,
            calls,
            environment,
        })
    }
}
fn configured(env: &Env) -> bool {
    KEYS.iter()
        .all(|k| env.get(*k).is_some_and(|v| !v.is_empty()))
}
pub fn server(env: &Env) -> Option<Value> {
    configured(env).then(|| json!({"type":"stdio","command":env[KEYS[3]],"args":["workspace-mcp"]}))
}
pub fn acp(env: &Env) -> Option<Value> {
    let mut value = server(env)?;
    value.as_object_mut()?.remove("type");
    value["name"] = NAME.into();
    value["env"] = KEYS
        .iter()
        .map(|k| json!({"name":k,"value":env[*k]}))
        .collect::<Vec<_>>()
        .into();
    Some(value)
}
pub fn codex(command: &mut Command, env: &Env) {
    if configured(env) {
        for (k, v) in [
            ("command", json!(env[KEYS[3]])),
            ("args", json!(["workspace-mcp"])),
            ("env_vars", json!(KEYS)),
        ] {
            command.args(["-c", &format!("mcp_servers.{NAME}.{k}={v}")]);
        }
    }
}

pub fn definitions() -> Vec<Value> {
    let target = json!({"type":"string","description":"Exact target token from workspace_list of this turn, never a branch or path"});
    let request = json!({"type":"string","maxLength":96,"description":"Unique request ID. Reuse with identical arguments for retries."});
    let mut tools = vec![];
    let mut add = |name: &str, desc: &str, props: Value, required: &[&str]| {
        tools.push(json!({"name":name,"description":desc,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false},"annotations":{"readOnlyHint":READS.contains(&name),"openWorldHint":false}}))
    };
    add(
        READS[0],
        "Read the current execution checkout, cwd, permissions and pending intent.",
        json!({}),
        &[],
    );
    add(
        READS[1],
        "List verified local checkouts of this project and fresh target tokens.",
        json!({}),
        &[],
    );
    add(READS[2],"Resolve a file reference including line and column, without reading contents. Defaults to the turn cwd.",json!({"path":{"type":"string"},"target":target}),&["path"]);
    for (name,description) in [
        (WRITES[0],"Record temporary activity only. Use the returned directory explicitly. Never moves the session."),
        (WRITES[1],"Propose moving this session. Only a matching user grant or native user decision authorizes a future handoff. Does not change cwd."),
        (WRITES[2],"Request a linked session draft in the target. Does not run a provider or change this session.")
    ]{
        add(name,description,json!({"target":target,"requestId":request}),&["target","requestId"]);
    }
    add(WRITES[3],"Request a new branch and checkout from the execution HEAD with one explicit focus intent. Creation needs user authorization.",json!({"branch":{"type":"string"},"intent":{"enum":["temporary","move","linked"],"type":"string"},"requestId":request}),&["branch","intent","requestId"]);
    tools
}

fn environment() -> Env {
    KEYS.iter()
        .filter_map(|key| Some((key.to_string(), std::env::var(key).ok()?)))
        .collect()
}
pub fn call(env: &Env, name: &str, mut input: Value) -> Result<Value, String> {
    if !configured(env) {
        return Err("No active workspace capability".into());
    }
    let read = READS.contains(&name);
    if !read && !WRITES.contains(&name) {
        return Err("Unknown workspace action".into());
    }
    let request = if read {
        "read".into()
    } else {
        input
            .as_object_mut()
            .and_then(|m| m.remove("requestId"))
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or("requestId required")?
    };
    let result = bridge::exchange(
        env[KEYS[0]]
            .parse()
            .map_err(|_| "Invalid workspace endpoint")?,
        env[KEYS[1]].clone(),
        env[KEYS[2]].parse().map_err(|_| "Invalid session")?,
        name.into(),
        input,
        request,
    )?;
    if result["ok"] == true {
        Ok(result["result"].clone())
    } else {
        Err(result["error"]
            .as_str()
            .unwrap_or("Workspace request failed")
            .into())
    }
}
pub fn client(args: &[String]) -> Result<Value, String> {
    match args {
        [] => Ok(json!(definitions())),
        [cmd] if cmd == "help" => Ok(json!(definitions())),
        [name] => call(&environment(), name, json!({})),
        [name, flag, input] if flag == "--json" => call(
            &environment(),
            name,
            serde_json::from_str(input).map_err(|e| e.to_string())?,
        ),
        _ => Err("Usage: workspace [help | workspace_ACTION [--json JSON]]".into()),
    }
}
fn response(req: Value, env: &Env) -> Option<Value> {
    let id = req.get("id")?;
    let params = &req["params"];
    let result = match req["method"].as_str()? {
        "initialize" => {
            json!({"protocolVersion":params["protocolVersion"].as_str().unwrap_or("2024-11-05"),"capabilities":{"tools":{}},"serverInfo":{"name":NAME,"version":env!("CARGO_PKG_VERSION")}})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":definitions()}),
        "tools/call" => {
            let result = call(
                env,
                params["name"].as_str().unwrap_or(""),
                params.get("arguments").cloned().unwrap_or(json!({})),
            );
            let error = result.is_err();
            let text = result.map(|v| v.to_string()).unwrap_or_else(|e| e);
            json!({"isError":error,"content":[{"type":"text","text":text}]})
        }
        _ => {
            return Some(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
            )
        }
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
pub fn mcp_stdio() -> Result<(), String> {
    let env = environment();
    bridge::stdio(|req| response(req, &env))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_mcp_ephemeral_configuration_separates_turns_and_never_puts_tokens_in_argv() {
        let exe = Path::new("C:/Program Files/Natsu/natsu.exe");
        let a = Server::start(3, exe).unwrap();
        let b = Server::start(3, exe).unwrap();
        assert_ne!(a.environment[KEYS[1]], b.environment[KEYS[1]]);
        assert!(server(&Env::new()).is_none());
        assert_eq!(server(&a.environment).unwrap()["args"][0], "workspace-mcp");
        assert_eq!(
            acp(&a.environment).unwrap()["env"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        let mut cmd = Command::new("codex");
        codex(&mut cmd, &a.environment);
        let args = format!("{:?}", cmd.get_args());
        assert!(args.contains("mcp_servers.natsu_workspace"));
        assert!(!args.contains(&a.environment[KEYS[1]]));
        assert!(!args.contains("natsu_app"));
        let mut child = Command::new("other");
        crate::control::configure_child(&mut child, &Env::new());
        for key in KEYS {
            assert!(child.get_envs().any(|(k, v)| k == key && v.is_none()));
        }
    }
}
