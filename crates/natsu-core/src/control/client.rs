//! `natsu-gpui swarm ACTION [--json JSON | --input FILE|-] [--request-id ID]`:
//! the command a Swarm lead runs. It runs before any GUI starts, sends one
//! request to the bridge named in the environment and prints one JSON line.
use super::{ENDPOINT_ENV, TOKEN_ENV};
use crate::swarm::SWARM_ACTIONS;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const SWARM_USAGE: &str = r#"Natsu Swarm — act on the swarm you lead.

Usage: {exe} swarm ACTION [--json JSON | --input FILE|-] [--request-id ID]

Your members are agents with their own sessions; the board is how the swarm
talks. Everything a member says at the end of a turn is a post. A post reaches
the members it names with @name (or @all), plus anyone who watches its author,
and wakes them; a post that names nobody wakes no one and waits for their next
turn.
A post that names @lead reaches you. You are woken when one does, when Natsu
has something to tell you (a member stopped, an approval waits, the budget is
spent), and when the swarm goes quiet with posts you have not read.

Actions, with the JSON object each one takes:
  board    {"after":0}
           Members (state, checkout, contextPercent when reported, pending
           approvals or questions), the posts after #after, the harness/model
           IDs you may add, and preferences (if configured). The whole board
           is also a Markdown file whose path every turn shows.
  post     {"to":["parser","all"],"text":"...","quiet":false}
           Post as the lead. It wakes the members it reaches unless quiet;
           a member Natsu or you stopped wakes again only when your post
           names it.
  add      {"name":"tests","role":"One line","brief":"First post",
            "harness":"<id>","model":"<id>","modelSettings":{"reasoning":"high"},
            "files":["tests"],"watches":["parser"],"wake":true}
           A new member. "files" is its write scope relative to the checkout
           ([] for read-only); no two members write the same file. A writer
           gets its own checkout; a read-only member reads yours.
  scope    {"member":"parser","files":["src/lexer.ts"]}
           Change an idle member's write scope ([] for read-only). Refused
           while the member is busy, holds unmerged changes, or overlaps
           another live member's files.
  merge    {"member":"parser","force":false}
           Bring a member's checkout into yours and recycle clean idle
           checkouts of other writers so their next turn starts up to date.
           Refused while someone who watches it has not finished a turn since
           its latest post, unless force is true.
  steer    {"member":"parser","text":"..."}
           Redirect a member during its turn. Between turns, post instead.
  stop     {"member":"parser"}   End a member's current turn.
  retire   {"member":"parser"}   Remove a member. Unmerged changes stay in
           its checkout, which the result names.
  respond  {"member":"parser","requestId":7,"decision":"allow"|"deny"}
  answer   {"member":"parser","requestId":9,"answers":{"<id>":["<option>"]}}
           Members never prompt the user. Approvals and questions they hit
           show as needsInput on the board, and wait for you.
  finish   {}
           End the swarm, once no member is in a turn and every writer's
           checkout is merged or unchanged.

Only you merge, and only into your own checkout. The user set how many
members run at once and the turn budget (member turns and your wakes); you
see both on the status line each turn starts with.

Output is one JSON line: {"ok":true,"result":...} or {"ok":false,"error":"..."}.
Input must be a JSON object; unknown fields are rejected. --json takes it
inline, --input FILE reads a file, --input - reads stdin. Every call has a
request ID applied at most once: after an uncertain result, retry the same
call with --request-id ID.

Natsu sets NATSU_CONTROL_ENDPOINT and NATSU_CONTROL_TOKEN for your process
only. They are already in your environment; never print them.
"#;

/// Quote for the shell the lead actually runs commands in, only when the
/// path needs it. A leading slash means a POSIX shell, where a backslash
/// escapes rather than separates and so is never safe bare.
fn quoted(value: &str) -> String {
    if !value.starts_with('/') {
        return if value.contains([' ', '\t', '"']) {
            format!("\"{}\"", value.replace('"', ""))
        } else {
            value.into()
        };
    }
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._/-:".contains(c))
    {
        value.into()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}

fn exe() -> String {
    std::env::current_exe()
        .map(|path| quoted(&path.to_string_lossy()))
        .unwrap_or_else(|_| "natsu-gpui".into())
}

/// The `swarm --help` text, naming this executable.
pub fn swarm_help() -> String {
    SWARM_USAGE.replace("{exe}", &exe())
}

#[derive(Debug, PartialEq)]
pub enum Parsed {
    Help,
    /// action, input object, request ID.
    Call(String, Value, String),
}

fn read_capped(mut source: impl Read) -> Result<String, String> {
    let mut raw = String::new();
    source
        .by_ref()
        .take(super::server::MAX_REQUEST as u64 + 1)
        .read_to_string(&mut raw)
        .map_err(|error| error.to_string())?;
    if raw.len() > super::server::MAX_REQUEST {
        return Err("Input exceeds 256 KiB".into());
    }
    Ok(raw)
}

/// Parse `ACTION [--json JSON | --input FILE|-] [--request-id ID]`.
pub fn parse_args(args: &[String]) -> Result<Parsed, String> {
    let is_help = |value: &str| matches!(value, "help" | "--help" | "-h");
    let Some(action) = args.first() else {
        return Ok(Parsed::Help);
    };
    if is_help(action) {
        return Ok(Parsed::Help);
    }
    if !SWARM_ACTIONS.contains(&action.as_str()) {
        return Err(format!(
            "Unknown action: {action}. Use one of: {}. Run swarm --help.",
            SWARM_ACTIONS.join(", ")
        ));
    }
    let mut input = None;
    let mut request_id = uuid::Uuid::new_v4().to_string();
    let mut index = 1;
    while index < args.len() {
        let flag = &args[index];
        if is_help(flag) {
            return Ok(Parsed::Help);
        }
        if !flag.starts_with("--") {
            return Err(format!(
                "Unexpected argument: {flag}. Pass the JSON object as --json '<JSON>'."
            ));
        }
        let value = args.get(index + 1).ok_or_else(|| {
            format!("Missing value for {flag}. Run swarm --help for the argument list.")
        })?;
        match flag.as_str() {
            "--request-id" => request_id = value.clone(),
            "--json" | "--input" => {
                if input.is_some() {
                    return Err("Supply only one input".into());
                }
                let raw = if flag == "--json" {
                    if value.len() > super::server::MAX_REQUEST {
                        return Err("Input exceeds 256 KiB".into());
                    }
                    value.clone()
                } else if value == "-" {
                    read_capped(std::io::stdin())?
                } else {
                    read_capped(std::fs::File::open(value).map_err(|error| error.to_string())?)?
                };
                let parsed: Value = serde_json::from_str(&raw).map_err(|error| {
                    format!("Invalid JSON: {error}. Pass one JSON object, e.g. --json '{{\"member\":\"...\"}}'.")
                })?;
                if !parsed.is_object() {
                    return Err("Input must be a JSON object".into());
                }
                input = Some(parsed);
            }
            _ => {
                return Err(format!(
                    "Unknown option: {flag}. Supported: --json, --input, --request-id."
                ))
            }
        }
        index += 2;
    }
    if request_id.is_empty() || request_id.len() > 128 {
        return Err("Invalid request ID".into());
    }
    Ok(Parsed::Call(
        action.clone(),
        input.unwrap_or_else(|| json!({})),
        request_id,
    ))
}

/// Why a call failed, and whether it may have reached Natsu.
#[derive(Debug)]
pub struct Failure {
    pub error: String,
    /// The request was already on the wire, so the run may have applied it.
    pub sent: bool,
}

fn unsent(error: impl Into<String>) -> Failure {
    Failure {
        error: error.into(),
        sent: false,
    }
}

fn sent(error: impl Into<String>) -> Failure {
    Failure {
        error: error.into(),
        sent: true,
    }
}

/// Send one swarm request with the credentials in the environment.
pub fn send(action: &str, input: &Value, request_id: &str) -> Result<Value, Failure> {
    let endpoint = std::env::var(ENDPOINT_ENV).map_err(|_| {
        unsent("No Natsu connection. Start the Swarm from its card in Natsu first.")
    })?;
    let token = std::env::var(TOKEN_ENV)
        .map_err(|_| unsent("No Natsu session credential. Start the agent from Natsu."))?;
    send_to(&endpoint, &token, "swarm", action, input, request_id)
}

/// Send one request to a bridge at `endpoint` (loopback only).
pub fn send_to(
    endpoint: &str,
    token: &str,
    namespace: &str,
    action: &str,
    input: &Value,
    request_id: &str,
) -> Result<Value, Failure> {
    let address: SocketAddr = endpoint
        .parse()
        .map_err(|_| unsent("Invalid Natsu endpoint"))?;
    if !address.ip().is_loopback() {
        return Err(unsent("Natsu control only connects to localhost"));
    }
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(3)).map_err(|error| {
        unsent(format!(
            "Cannot connect to Natsu at {address}: {error}. The app may have restarted, or this agent's sandbox may be blocking localhost."
        ))
    })?;
    stream
        .set_read_timeout(Some(Duration::from_secs(40)))
        .map_err(|error| unsent(error.to_string()))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| unsent(error.to_string()))?;
    writeln!(
        stream,
        "{}",
        json!({"token": token, "action": action, "input": input, "requestId": request_id, "namespace": namespace})
    )
    .map_err(|error| sent(error.to_string()))?;
    const MAX_RESPONSE: u64 = 2_000_000;
    let mut line = String::new();
    BufReader::new(stream)
        .take(MAX_RESPONSE + 1)
        .read_line(&mut line)
        .map_err(|error| sent(format!("No reply from Natsu: {error}")))?;
    if line.len() as u64 > MAX_RESPONSE {
        return Err(sent("Natsu response is too large"));
    }
    serde_json::from_str(&line).map_err(|_| sent("Natsu returned an invalid response"))
}

/// Name the request ID in a failed answer so a retry cannot apply twice.
pub fn with_retry_hint(mut value: Value, request_id: &str) -> Value {
    if value.get("retryable").and_then(Value::as_bool) == Some(false) {
        return value;
    }
    if let Some(object) = value.as_object_mut() {
        object
            .entry("requestId")
            .or_insert_with(|| json!(request_id));
        object
            .entry("retryWith")
            .or_insert_with(|| json!(format!("--request-id {request_id}")));
    }
    value
}

/// One call's printed line and exit code.
pub fn call(args: &[String]) -> (String, i32) {
    let (action, input, request_id) = match parse_args(args) {
        Ok(Parsed::Help) => return (swarm_help(), 0),
        Ok(Parsed::Call(action, input, request_id)) => (action, input, request_id),
        Err(error) => return (json!({"ok": false, "error": error}).to_string(), 1),
    };
    match send(&action, &input, &request_id) {
        Ok(value) if value.get("ok").and_then(Value::as_bool) == Some(true) => {
            (value.to_string(), 0)
        }
        Ok(value) => (with_retry_hint(value, &request_id).to_string(), 1),
        Err(Failure { error, sent }) => {
            // The call may have reached the run even though its answer was
            // lost. Hand back the request ID so a retry cannot duplicate it.
            let mut response = json!({"ok": false, "error": error});
            if sent {
                response["requestId"] = json!(request_id);
                response["retryWith"] = json!(format!("--request-id {request_id}"));
            }
            (response.to_string(), 1)
        }
    }
}

/// `natsu-gpui swarm ...`: prints one line and returns the exit code.
/// `swarm mcp` serves the same actions over MCP stdio for a Codex lead.
pub fn run_swarm(args: &[String]) -> i32 {
    if args.first().map(String::as_str) == Some("mcp") {
        let stdin = std::io::stdin();
        return match super::mcp::serve(stdin.lock(), std::io::stdout()) {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("{error}");
                1
            }
        };
    }
    let (line, code) = call(args);
    println!("{line}");
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parses_every_action_and_explains_malformed_invocations() {
        for action in SWARM_ACTIONS {
            assert!(swarm_help().contains(action), "help omits {action}");
            assert!(matches!(
                parse_args(&args(&[action, "--json", "{}"])),
                Ok(Parsed::Call(_, _, _))
            ));
        }
        assert!(!swarm_help().contains("{exe}"));
        assert_eq!(parse_args(&[]), Ok(Parsed::Help));
        assert_eq!(parse_args(&args(&["post", "--help"])), Ok(Parsed::Help));
        assert!(parse_args(&args(&["delegate"]))
            .unwrap_err()
            .starts_with("Unknown action: delegate"));
        assert!(parse_args(&args(&["post", "text"]))
            .unwrap_err()
            .starts_with("Unexpected argument"));
        assert!(parse_args(&args(&["post", "--json"]))
            .unwrap_err()
            .starts_with("Missing value"));
        assert_eq!(
            parse_args(&args(&["post", "--json", "[]"])).unwrap_err(),
            "Input must be a JSON object"
        );
        assert_eq!(
            parse_args(&args(&["post", "--json", "{}", "--input", "-"])).unwrap_err(),
            "Supply only one input"
        );
        assert_eq!(
            parse_args(&args(&["post", "--request-id", ""])).unwrap_err(),
            "Invalid request ID"
        );
        assert_eq!(
            parse_args(&args(&[
                "post",
                "--json",
                r#"{"to":"a"}"#,
                "--request-id",
                "r1"
            ])),
            Ok(Parsed::Call("post".into(), json!({"to": "a"}), "r1".into()))
        );
    }

    #[test]
    fn quotes_the_executable_only_when_the_shell_needs_it() {
        assert_eq!(
            quoted(r"C:\Natsu\natsu-gpui.exe"),
            r"C:\Natsu\natsu-gpui.exe"
        );
        assert_eq!(
            quoted(r"C:\Program Files\Natsu\natsu-gpui.exe"),
            r#""C:\Program Files\Natsu\natsu-gpui.exe""#
        );
        assert_eq!(quoted("/usr/bin/natsu-gpui"), "/usr/bin/natsu-gpui");
        assert_eq!(quoted("/Apps/Na tsu/x"), "'/Apps/Na tsu/x'");
    }

    #[test]
    fn refuses_remote_endpoints_and_marks_sent_failures_for_retry() {
        let refused = send_to("10.0.0.1:1", "t", "swarm", "board", &json!({}), "r").unwrap_err();
        assert!(!refused.sent);
        assert_eq!(refused.error, "Natsu control only connects to localhost");
        let hinted = with_retry_hint(json!({"ok": false, "error": "x"}), "r9");
        assert_eq!(hinted["retryWith"], "--request-id r9");
        let final_answer = with_retry_hint(json!({"ok": false, "retryable": false}), "r9");
        assert!(final_answer.get("retryWith").is_none());
    }
}
