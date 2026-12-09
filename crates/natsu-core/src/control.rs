//! Local control for team leads, ported from the desktop's `control.rs`,
//! `control_cli.rs` and `control_cli/swarm_stdio.rs`.
//!
//! - [`server`]: the authenticated loopback bridge (`127.0.0.1:0`, bearer
//!   tokens) that hands a lead's requests to the app, plus the checkout
//!   reservations that keep members, leads and merges apart.
//! - [`client`]: `natsu-gpui swarm ACTION [--json JSON | --input FILE|-]
//!   [--request-id ID]`, the command a lead runs.
//! - [`mcp`]: `natsu-gpui swarm mcp`, the same actions as one MCP tool over
//!   stdio for Codex leads.
//!
//! A lead's provider process gets [`ENDPOINT_ENV`] and [`TOKEN_ENV`] (see
//! [`server::ControlHost::environment`]); nothing else may hold them.
use serde_json::json;
use std::collections::HashMap;

pub mod client;
pub mod mcp;
pub mod server;

pub use server::{ControlHost, ControlRequest, MergeGuard, RunKind};

pub const ENDPOINT_ENV: &str = "NATSU_CONTROL_ENDPOINT";
pub const TOKEN_ENV: &str = "NATSU_CONTROL_TOKEN";
/// Every variable the bridge may set on a child, so a child that has no
/// grant can have inherited ones removed.
pub const ENV_KEYS: [&str; 2] = [ENDPOINT_ENV, TOKEN_ENV];
/// The MCP server name Codex mounts for a Swarm lead.
pub const SWARM_MCP_SERVER: &str = "natsu_swarm";

/// Whether `environment` holds a lead's control grant.
pub fn granted(environment: &HashMap<String, String>) -> bool {
    ENV_KEYS
        .iter()
        .all(|key| environment.get(*key).is_some_and(|value| !value.is_empty()))
}

/// The `-c` overrides that mount `natsu_swarm` in Codex for a Swarm lead.
/// `cli` is the executable the run records (`SwarmEngine::control`); it runs
/// `CLI swarm mcp` with the two control variables forwarded.
pub fn codex_swarm_args(cli: &str) -> Vec<String> {
    let mut args = Vec::new();
    for (key, value) in [
        ("command", json!(cli)),
        ("args", json!(["swarm", "mcp"])),
        ("env_vars", json!(ENV_KEYS)),
        // Every call is checked against the lead's own grant; without this
        // Codex's auto-review spends a model call approving each one.
        ("default_tools_approval_mode", json!("approve")),
    ] {
        // JSON strings and arrays are valid TOML literals for these values.
        args.push("-c".to_owned());
        args.push(format!("mcp_servers.{SWARM_MCP_SERVER}.{key}={value}"));
    }
    args
}

/// Mount `natsu_swarm` on a Codex command when the lead holds a grant.
pub fn configure_codex(
    command: &mut std::process::Command,
    cli: Option<&str>,
    environment: &HashMap<String, String>,
) {
    if let Some(cli) = cli.filter(|cli| !cli.is_empty() && granted(environment)) {
        command.args(codex_swarm_args(cli));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_mounts_the_swarm_server_only_with_a_grant() {
        let args = codex_swarm_args(r"C:\Program Files\Natsu\natsu-gpui.exe");
        assert_eq!(args.len(), 8);
        assert_eq!(
            args[1],
            r#"mcp_servers.natsu_swarm.command="C:\\Program Files\\Natsu\\natsu-gpui.exe""#
        );
        assert_eq!(args[3], r#"mcp_servers.natsu_swarm.args=["swarm","mcp"]"#);
        assert_eq!(
            args[5],
            r#"mcp_servers.natsu_swarm.env_vars=["NATSU_CONTROL_ENDPOINT","NATSU_CONTROL_TOKEN"]"#
        );

        let mut empty = std::process::Command::new("codex");
        configure_codex(&mut empty, Some("natsu"), &HashMap::new());
        assert_eq!(empty.get_args().count(), 0);
        let environment = HashMap::from([
            (ENDPOINT_ENV.to_owned(), "127.0.0.1:1".to_owned()),
            (TOKEN_ENV.to_owned(), "t".to_owned()),
        ]);
        let mut granted = std::process::Command::new("codex");
        configure_codex(&mut granted, Some("natsu"), &environment);
        assert_eq!(granted.get_args().count(), 8);
    }
}
