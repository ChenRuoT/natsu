//! Exercise the real pre-GUI stdio/CLI entry points and authenticated socket.
use natsu_core::workspace_bridge::{KEYS, READS, Server, WRITES};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

#[test]
fn workspace_mcp_stdio_and_cli_share_only_the_turn_listener() {
    let exe = Path::new(env!("CARGO_BIN_EXE_natsu-gpui"));
    let server = Server::start(42, exe).unwrap();
    let env = server.environment.clone();
    assert!(env.keys().all(|k| k.starts_with("NATSU_WORKSPACE_")));
    let rx = server.calls.clone();
    let worker = std::thread::spawn(move || {
        for expected in [READS[0], READS[1]] {
            let call = rx.recv_blocking().unwrap();
            assert_eq!(call.session, 42);
            assert_eq!(call.action, expected);
            call.reply.send(Ok(json!({"verified":true}))).unwrap();
        }
    });
    let mut child = Command::new(exe)
        .arg("workspace-mcp")
        .envs(&env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for frame in [
        json!({"id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}),
        json!({"method":"notifications/initialized"}),
        json!({"id":2,"method":"tools/list"}),
        json!({"id":3,"method":"tools/call","params":{"name":"workspace_context","arguments":{}}}),
        json!({"id":4,"method":"tools/call","params":{"name":"natsu_app","arguments":{}}}),
    ] {
        writeln!(stdin, "{frame}").unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let lines = String::from_utf8(output.stdout).unwrap();
    assert!(!lines.contains(&env[KEYS[1]]));
    let frames: Vec<Value> = lines
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(frames.len(), 4);
    assert_eq!(frames[0]["result"]["serverInfo"]["name"], "natsu_workspace");
    let names: Vec<_> = frames[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, [READS.as_slice(), WRITES.as_slice()].concat());
    assert_eq!(frames[2]["result"]["isError"], false);
    assert_eq!(frames[3]["result"]["isError"], true);
    let cli = |env: &std::collections::HashMap<String, String>| {
        Command::new(exe)
            .args(["workspace", "workspace_list"])
            .envs(env)
            .output()
            .unwrap()
    };
    let result = cli(&env);
    assert!(result.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap()["verified"],
        true
    );
    worker.join().unwrap();
    let mut wrong = env.clone();
    wrong.insert(KEYS[2].into(), "43".into());
    assert!(!cli(&wrong).status.success());
    wrong.insert(KEYS[0].into(), "192.0.2.1:1".into());
    assert!(!cli(&wrong).status.success());
    drop(server);
    assert!(!cli(&env).status.success());
}
