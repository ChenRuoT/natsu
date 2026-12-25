//! Whether this machine is on a tailnet, the private network that lets a
//! phone reach it away from home. Natsu detects it and points to its setup;
//! it never signs in, changes its settings or looks at its other devices.
//! `host/mobile-network.ts` does the same for a remote host.
use crate::provider::Install;
use serde_json::Value;
use std::{path::PathBuf, time::Duration};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tailscale {
    Missing,
    Stopped,
    SignedOut,
    /// Connected, with the address phones on the same tailnet can dial.
    Running {
        address: Option<String>,
    },
}

pub const PAGE: &str = "https://tailscale.com/download";
/// The vendor's commands for Linux: to install, then to start and sign in.
pub const LINUX_INSTALL: &str = "curl -fsSL https://tailscale.com/install.sh | sh";
pub const LINUX_CONNECT: &str = "sudo tailscale up";

/// How Tailscale is installed here. Only Linux has a documented command; on
/// Windows and macOS the person downloads the installer from `page`.
pub fn install() -> Install {
    Install {
        command: cfg!(target_os = "linux").then_some(LINUX_INSTALL),
        needs: "curl",
        page: PAGE,
    }
}

/// How to start Tailscale and sign in, where no app of its own does it. The
/// command prints a link to sign in with.
pub fn connect() -> Option<Install> {
    cfg!(target_os = "linux").then_some(Install {
        command: Some(LINUX_CONNECT),
        needs: "tailscale",
        page: "https://tailscale.com/docs/install/linux",
    })
}

/// Where the vendor's installers put the CLI when it is not on PATH.
fn known_places() -> &'static [&'static str] {
    if cfg!(windows) {
        &[r"C:\Program Files\Tailscale\tailscale.exe"]
    } else if cfg!(target_os = "macos") {
        &[
            "/usr/local/bin/tailscale",
            "/opt/homebrew/bin/tailscale",
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        ]
    } else {
        &["/usr/bin/tailscale", "/usr/sbin/tailscale"]
    }
}

/// Asks the Tailscale CLI. Blocking, for up to five seconds.
pub fn detect() -> Tailscale {
    let known = known_places()
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file());
    let Some(cli) = known.or_else(|| crate::scm::resolve_gui_binary("tailscale")) else {
        return Tailscale::Missing;
    };
    let args = ["status", "--json", "--peers=false"].map(str::to_owned);
    let folder = std::env::temp_dir();
    read_output(crate::cli::output(
        &cli,
        &args,
        &folder,
        Duration::from_secs(5),
    ))
}

/// Signed out or stopped, it may print its state and still fail, with a
/// message before the JSON.
fn read_output(output: Result<String, String>) -> Tailscale {
    let text = output.unwrap_or_else(|failure| failure);
    let status = text
        .find('{')
        .and_then(|start| {
            serde_json::Deserializer::from_str(&text[start..])
                .into_iter::<Value>()
                .next()
        })
        .and_then(Result::ok)
        .unwrap_or_default();
    read(&status)
}

/// Reads `tailscale status --json`: only this machine.
fn read(status: &Value) -> Tailscale {
    match status["BackendState"].as_str() {
        Some("NeedsLogin" | "NeedsMachineAuth") => Tailscale::SignedOut,
        Some("Running") => {
            let addresses: Vec<&str> = status["Self"]["TailscaleIPs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let address = addresses
                .iter()
                .find(|address| !address.contains(':'))
                .or(addresses.first());
            Tailscale::Running {
                address: address.map(|address| (*address).to_owned()),
            }
        }
        _ => Tailscale::Stopped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_this_machines_state_from_the_status() {
        let running = r#"{"BackendState":"Running","Self":{"TailscaleIPs":["fd7a:115c:a1e0::1","100.101.102.103"]}}"#;
        assert_eq!(
            read_output(Ok(running.into())),
            Tailscale::Running {
                address: Some("100.101.102.103".into())
            }
        );
        assert_eq!(
            read_output(Ok(r#"{"BackendState":"Running"}"#.into())),
            Tailscale::Running { address: None }
        );
        for state in ["NeedsLogin", "NeedsMachineAuth"] {
            // A failed command's message comes before its output.
            let failed = format!("Logged out. {{\"BackendState\":\"{state}\"}}");
            assert_eq!(read_output(Err(failed)), Tailscale::SignedOut);
        }
        for text in [r#"{"BackendState":"Stopped"}"#, "", "not running {"] {
            assert_eq!(read_output(Err(text.into())), Tailscale::Stopped, "{text}");
        }
    }

    #[test]
    fn only_linux_runs_a_command() {
        assert_eq!(install().command.is_some(), cfg!(target_os = "linux"));
        assert_eq!(connect().is_some(), cfg!(target_os = "linux"));
    }
}
