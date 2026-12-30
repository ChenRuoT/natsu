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
//! A lead's provider process gets [`ENDPOINT_ENV`], [`TOKEN_ENV`] and
//! [`CLI_ENV`] (see [`server::ControlHost::environment`]); nothing else may
//! hold them. Every provider child goes through [`configure_child`].
use serde_json::json;
use std::collections::HashMap;

pub mod client;
pub mod mcp;
pub mod server;

pub use server::{
    ControlHost, ControlRequest, MergeGuard, ProtectedCheckout, ProtectedCheckoutRole, RunKind,
};

pub const ENDPOINT_ENV: &str = "NATSU_CONTROL_ENDPOINT";
pub const TOKEN_ENV: &str = "NATSU_CONTROL_TOKEN";
/// The executable a lead's client runs (`CLI swarm ACTION`, `CLI swarm mcp`).
pub const CLI_ENV: &str = "NATSU_CONTROL_CLI";
/// The two variables a lead's client needs to reach the bridge.
pub const GRANT_KEYS: [&str; 2] = [ENDPOINT_ENV, TOKEN_ENV];
/// Every variable the bridge may set on a child, so a child that has no
/// grant can have inherited ones removed.
pub const ENV_KEYS: [&str; 3] = [ENDPOINT_ENV, TOKEN_ENV, CLI_ENV];
/// The MCP server name Codex mounts for a Swarm lead.
pub const SWARM_MCP_SERVER: &str = "natsu_swarm";

/// Whether `environment` holds a lead's control grant.
pub fn granted(environment: &HashMap<String, String>) -> bool {
    GRANT_KEYS
        .iter()
        .all(|key| environment.get(*key).is_some_and(|value| !value.is_empty()))
}

/// Apply a provider child's session environment, as the desktop's
/// `configure_child` does: control variables inherited from the app (or the
/// registry) are removed first, and only a complete grant in `environment`
/// (a lead's, from [`ControlHost::environment`]) puts them back.
pub fn configure_child(command: &mut std::process::Command, environment: &HashMap<String, String>) {
    for key in ENV_KEYS
        .into_iter()
        .chain(crate::workspace_bridge::KEYS)
        .chain(["NATSU_APP_ENDPOINT", "NATSU_APP_SESSION", "NATSU_APP_TOKEN"])
    {
        command.env_remove(key);
    }
    let lead = granted(environment);
    command.envs(
        environment
            .iter()
            .filter(|(key, _)| lead || !ENV_KEYS.contains(&key.as_str())),
    );
}

/// The `-c` overrides that mount `natsu_swarm` in Codex for a Swarm lead.
/// `cli` is the executable the run records (`SwarmEngine::control`); it runs
/// `CLI swarm mcp` with the two grant variables forwarded.
pub fn codex_swarm_args(cli: &str) -> Vec<String> {
    let mut args = Vec::new();
    for (key, value) in [
        ("command", json!(cli)),
        ("args", json!(["swarm", "mcp"])),
        ("env_vars", json!(GRANT_KEYS)),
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

/// Mount `natsu_swarm` on a Codex command when `environment` holds a lead's
/// grant and its [`CLI_ENV`].
pub fn configure_codex(command: &mut std::process::Command, environment: &HashMap<String, String>) {
    let cli = environment.get(CLI_ENV).filter(|cli| !cli.is_empty());
    if let Some(cli) = cli.filter(|_| granted(environment)) {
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
        configure_codex(&mut empty, &HashMap::new());
        assert_eq!(empty.get_args().count(), 0);
        let mut environment = HashMap::from([
            (ENDPOINT_ENV.to_owned(), "127.0.0.1:1".to_owned()),
            (TOKEN_ENV.to_owned(), "t".to_owned()),
        ]);
        let mut no_cli = std::process::Command::new("codex");
        configure_codex(&mut no_cli, &environment);
        assert_eq!(no_cli.get_args().count(), 0);
        environment.insert(CLI_ENV.to_owned(), "natsu".to_owned());
        let mut granted = std::process::Command::new("codex");
        configure_codex(&mut granted, &environment);
        assert_eq!(granted.get_args().count(), 8);
    }

    pub(crate) fn env_of(command: &std::process::Command, key: &str) -> Option<Option<String>> {
        command
            .get_envs()
            .find(|(name, _)| *name == std::ffi::OsStr::new(key))
            .map(|(_, value)| value.map(|v| v.to_string_lossy().into_owned()))
    }

    #[test]
    fn children_without_a_grant_lose_inherited_control_variables() {
        // A member's map: its scratch TMP, plus a stale half grant.
        let member = HashMap::from([
            ("TMP".to_owned(), "/scratch".to_owned()),
            (TOKEN_ENV.to_owned(), "stale".to_owned()),
        ]);
        let mut command = std::process::Command::new("claude");
        command
            .env(ENDPOINT_ENV, "inherited")
            .env(CLI_ENV, "inherited");
        configure_child(&mut command, &member);
        for key in ENV_KEYS {
            assert_eq!(env_of(&command, key), Some(None), "{key} must be removed");
        }
        assert_eq!(env_of(&command, "TMP"), Some(Some("/scratch".into())));

        let lead = HashMap::from([
            (ENDPOINT_ENV.to_owned(), "127.0.0.1:9".to_owned()),
            (TOKEN_ENV.to_owned(), "token".to_owned()),
            (CLI_ENV.to_owned(), "natsu".to_owned()),
        ]);
        let mut command = std::process::Command::new("claude");
        configure_child(&mut command, &lead);
        assert_eq!(env_of(&command, TOKEN_ENV), Some(Some("token".into())));
        assert_eq!(env_of(&command, CLI_ENV), Some(Some("natsu".into())));
    }
}
