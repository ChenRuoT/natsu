//! `swarm mcp`: the Swarm lead's actions as one MCP tool over stdio, for
//! harnesses (codex) that call tools rather than shell commands. The provider
//! forwards the two control environment variables directly to this process.
use super::{parse_args_for, send, swarm_help, with_retry_hint, Mode, Parsed, SWARM_ACTIONS};
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};

fn call(args: &Value) -> Result<Value, String> {
    let action = args["action"].as_str().ok_or("Missing action")?;
    if action == "help" {
        return Ok(json!({"ok":true,"help":swarm_help()}));
    }
    let input = args.get("input").cloned().unwrap_or_else(|| json!({}));
    let mut argv = vec![action.to_string(), "--json".into(), input.to_string()];
    if let Some(id) = args.get("requestId") {
        argv.extend([
            "--request-id".into(),
            id.as_str().ok_or("Invalid requestId")?.to_owned(),
        ]);
    }
    let Parsed::Call(action, input, id) = parse_args_for(&argv, Mode::Swarm)? else {
        return Err("Unknown swarm action".into());
    };
    Ok(match send(&action, &input, &id, Mode::Swarm) {
        Ok(value) => with_retry_hint(value, &id),
        Err(err) if err.sent => json!({"ok":false,"error":err.error,"requestId":id}),
        Err(err) => json!({"ok":false,"error":err.error}),
    })
}

fn response(msg: &Value) -> Option<Value> {
    let id = msg.get("id")?;
    let method = msg["method"].as_str().unwrap_or("");
    let result = match method {
        "initialize" => {
            const KNOWN: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
            let version = msg["params"]["protocolVersion"]
                .as_str()
                .filter(|v| KNOWN.contains(v))
                .unwrap_or("2025-06-18");
            json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"natsu_swarm","version":env!("CARGO_PKG_VERSION")}})
        }
        "ping" => json!({}),
        "tools/list" => {
            let actions: Vec<_> = std::iter::once("help").chain(SWARM_ACTIONS).collect();
            json!({"tools":[{"name":"swarm","description":"Act on the Natsu Swarm you lead: read the board, post, add, rescope, merge, steer, stop or retire members, answer their approvals, finish. Call help once for what each action takes.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":actions},"input":{"type":"object","additionalProperties":true},"requestId":{"type":"string"}},"required":["action"],"additionalProperties":false}}]})
        }
        "tools/call" if msg["params"]["name"] == "swarm" => {
            let value = call(&msg["params"]["arguments"])
                .unwrap_or_else(|error| json!({"ok":false,"error":error}));
            json!({"content":[{"type":"text","text":value.to_string()}],"isError":value["ok"]!=true})
        }
        _ => {
            return Some(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method or tool not found"}}),
            )
        }
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

pub(super) fn serve(mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    const LIMIT: u64 = 1_048_576;
    loop {
        let mut line = String::new();
        let size = (&mut input).take(LIMIT + 1).read_line(&mut line)?;
        if size == 0 {
            return Ok(());
        }
        if size as u64 > LIMIT {
            return Err(io::Error::other("Request too large"));
        }
        let reply = match serde_json::from_str(&line) {
            Ok(msg) => response(&msg),
            Err(_) => Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Invalid JSON"}}),
            ),
        };
        if let Some(reply) = reply {
            writeln!(output, "{reply}")?;
            output.flush()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handshake_and_help_only_expose_swarm_actions() {
        assert!(response(&json!({"method":"notifications/initialized"})).is_none());
        let list = response(&json!({"id":1,"method":"tools/list"})).unwrap();
        let tool = &list["result"]["tools"][0];
        assert_eq!(tool["name"], "swarm");
        let actions = tool["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        assert!(
            actions.contains(&json!("respond"))
                && actions.contains(&json!("board"))
                && actions.contains(&json!("scope"))
        );
        assert!(
            !actions.contains(&json!("sessions.send")) && !actions.contains(&json!("delegate"))
        );
        assert!(call(&json!({"action":"help"})).unwrap()["help"]
            .as_str()
            .unwrap()
            .contains("board"));
        assert!(call(&json!({"action":"sessions.send"})).is_err());
        assert!(call(&json!({"action":"delegate"})).is_err());
    }
}
