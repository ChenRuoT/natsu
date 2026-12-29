//! Periodic and manual harness update detection. All I/O runs on a worker;
//! installation occurs only when the user chooses Update. Nothing is persisted.
use crate::{
    catalog, cli,
    provider::{self, Kind},
};
use std::{cmp::Ordering, path::PathBuf, time::Duration};

/// Harnesses with a supported npm update feed.
pub const SUPPORTED: [Kind; 4] = [Kind::Claude, Kind::Codex, Kind::OpenCode, Kind::Pi];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub harness: Kind,
    pub installed: String,
    pub latest: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HarnessCheckOutcome {
    UpdateAvailable(Update),
    UpToDate {
        installed: String,
        latest: String,
    },
    NotInstalled,
    CheckFailed {
        reason: String,
        installed: Option<String>,
    },
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HarnessCheck {
    pub harness: Kind,
    pub outcome: HarnessCheckOutcome,
}

pub fn package(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Claude => Some("@anthropic-ai/claude-code"),
        Kind::Codex => Some("@openai/codex"),
        Kind::OpenCode => Some("opencode-ai"),
        Kind::Pi => Some("@earendil-works/pi-coding-agent"),
        _ => None,
    }
}

pub fn parse_version(text: &str) -> Option<String> {
    regex::Regex::new(r"\d+\.\d+\.\d+")
        .ok()?
        .find(text)
        .map(|m| m.as_str().to_owned())
}

pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let parts = |s: &str| {
        s.split('.')
            .map(|n| n.parse::<u64>().unwrap_or(0))
            .take(3)
            .collect::<Vec<_>>()
    };
    parts(a).cmp(&parts(b))
}

fn cwd() -> PathBuf {
    crate::accounts::home().unwrap_or_else(|| PathBuf::from("/"))
}

enum InstalledProbe {
    Installed(String),
    NotInstalled,
    Failed(String),
}

fn probe_installed(kind: Kind) -> InstalledProbe {
    let Some(path) = provider::resolve(kind) else {
        return InstalledProbe::NotInstalled;
    };
    match cli::output(
        &path,
        &["--version".into()],
        &cwd(),
        Duration::from_secs(10),
    ) {
        Ok(output) => match parse_version(&output) {
            Some(version) => InstalledProbe::Installed(version),
            None => InstalledProbe::Failed("CLI returned no version".into()),
        },
        Err(error) => InstalledProbe::Failed(error),
    }
}

fn installed(kind: Kind) -> Result<String, String> {
    match probe_installed(kind) {
        InstalledProbe::Installed(version) => Ok(version),
        InstalledProbe::NotInstalled => Err("CLI could not be resolved".into()),
        InstalledProbe::Failed(error) => Err(error),
    }
}

pub fn latest_version(kind: Kind) -> Result<String, String> {
    let package = package(kind).ok_or("No update feed for harness")?;
    let text = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(10))
        .build()
        .get(&format!("https://registry.npmjs.org/{package}/latest"))
        .set("User-Agent", "Natsu")
        .set("Accept", "application/json")
        .call()
        .map_err(|e| e.to_string())?
        .into_string()
        .map_err(|e| e.to_string())?;
    let body: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    parse_version(body["version"].as_str().unwrap_or(""))
        .ok_or("npm registry returned no version".into())
}

fn evaluate_harness<FInstalled, FLatest>(
    kind: Kind,
    probe_local: FInstalled,
    probe_remote: FLatest,
) -> HarnessCheck
where
    FInstalled: FnOnce(Kind) -> InstalledProbe,
    FLatest: FnOnce(Kind) -> Result<String, String>,
{
    if package(kind).is_none() {
        return HarnessCheck {
            harness: kind,
            outcome: HarnessCheckOutcome::Unsupported,
        };
    }
    let installed = match probe_local(kind) {
        InstalledProbe::Installed(version) => version,
        InstalledProbe::NotInstalled => {
            return HarnessCheck {
                harness: kind,
                outcome: HarnessCheckOutcome::NotInstalled,
            };
        }
        InstalledProbe::Failed(reason) => {
            return HarnessCheck {
                harness: kind,
                outcome: HarnessCheckOutcome::CheckFailed {
                    reason,
                    installed: None,
                },
            };
        }
    };
    let latest = match probe_remote(kind) {
        Ok(version) => version,
        Err(reason) => {
            return HarnessCheck {
                harness: kind,
                outcome: HarnessCheckOutcome::CheckFailed {
                    reason,
                    installed: Some(installed),
                },
            };
        }
    };
    let outcome = if compare_versions(&latest, &installed).is_gt() {
        HarnessCheckOutcome::UpdateAvailable(Update {
            harness: kind,
            installed,
            latest,
        })
    } else {
        HarnessCheckOutcome::UpToDate { installed, latest }
    };
    HarnessCheck {
        harness: kind,
        outcome,
    }
}

/// Checks a single harness for updates without swallowing local or registry errors.
pub fn check_harness(kind: Kind) -> HarnessCheck {
    evaluate_harness(kind, probe_installed, latest_version)
}

/// Concurrently checks all supported, non-hidden harnesses and returns a
/// structured outcome for each one.
pub fn check_updates(hidden: &[String]) -> Vec<HarnessCheck> {
    std::thread::scope(|scope| {
        let jobs = SUPPORTED
            .into_iter()
            .filter(|k| !hidden.iter().any(|id| id == k.id()))
            .map(|harness| (harness, scope.spawn(move || check_harness(harness))))
            .collect::<Vec<_>>();
        jobs.into_iter()
            .map(|(harness, job)| {
                job.join().unwrap_or_else(|_| HarnessCheck {
                    harness,
                    outcome: HarnessCheckOutcome::CheckFailed {
                        installed: None,
                        reason: "Update check worker panicked".into(),
                    },
                })
            })
            .collect()
    })
}

/// Invalidates cached model catalogs and provider availability after an
/// externally observed CLI version change.
pub fn invalidate_external_update(kind: Kind) {
    catalog::invalidate_all(kind);
    provider::invalidate_availability(Some(kind));
}

/// Use exactly the resolved CLI's own updater, then verify its actual version
/// and refresh models before reporting success (exit status alone is insufficient).
pub fn run_update(update: &Update) -> Result<String, String> {
    let args: &[&str] = match update.harness {
        Kind::Claude | Kind::Codex => &["update"],
        Kind::OpenCode => &["upgrade"],
        Kind::Pi => &["update", "--self"],
        _ => return Err("No updater for harness".into()),
    };
    let path = provider::resolve(update.harness).ok_or("CLI could not be resolved")?;
    cli::output(
        &path,
        &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        &cwd(),
        Duration::from_secs(300),
    )
    .map_err(|error| {
        error
            .lines()
            .rfind(|l| !l.trim().is_empty())
            .unwrap_or("Update failed")
            .to_owned()
    })?;
    let version = installed(update.harness).unwrap_or_else(|_| update.installed.clone());
    if compare_versions(&version, &update.latest).is_lt() {
        return Err(format!("Still on {version} after updating."));
    }
    invalidate_external_update(update.harness);
    // Claude reloads its catalog lazily for the account in use. Probing the
    // default account here would start a cold CLI on an account that may not
    // be in use, and that start may refresh (and rotate) its OAuth token.
    if update.harness != Kind::Claude {
        catalog::models(update.harness)?;
    }
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluate_harness_classifies_all_outcomes() {
        let unsupported = evaluate_harness(
            Kind::Cursor,
            |_| unreachable!("unsupported harness should not probe CLI"),
            |_| unreachable!("unsupported harness should not query npm"),
        );
        assert_eq!(
            unsupported,
            HarnessCheck {
                harness: Kind::Cursor,
                outcome: HarnessCheckOutcome::Unsupported,
            }
        );

        let not_installed = evaluate_harness(
            Kind::Claude,
            |_| InstalledProbe::NotInstalled,
            |_| unreachable!("missing CLI should not query npm"),
        );
        assert_eq!(
            not_installed,
            HarnessCheck {
                harness: Kind::Claude,
                outcome: HarnessCheckOutcome::NotInstalled,
            }
        );

        let cli_failed = evaluate_harness(
            Kind::Codex,
            |_| InstalledProbe::Failed("timed out".into()),
            |_| unreachable!("CLI failure should not query npm"),
        );
        assert_eq!(
            cli_failed,
            HarnessCheck {
                harness: Kind::Codex,
                outcome: HarnessCheckOutcome::CheckFailed {
                    installed: None,
                    reason: "timed out".into(),
                },
            }
        );

        let registry_failed = evaluate_harness(
            Kind::OpenCode,
            |_| InstalledProbe::Installed("1.2.0".into()),
            |_| Err("dns lookup failed".into()),
        );
        assert_eq!(
            registry_failed,
            HarnessCheck {
                harness: Kind::OpenCode,
                outcome: HarnessCheckOutcome::CheckFailed {
                    installed: Some("1.2.0".into()),
                    reason: "dns lookup failed".into(),
                },
            }
        );

        let up_to_date = evaluate_harness(
            Kind::Pi,
            |_| InstalledProbe::Installed("1.11.0".into()),
            |_| Ok("1.11.0".into()),
        );
        assert_eq!(
            up_to_date,
            HarnessCheck {
                harness: Kind::Pi,
                outcome: HarnessCheckOutcome::UpToDate {
                    installed: "1.11.0".into(),
                    latest: "1.11.0".into(),
                },
            }
        );

        let available = evaluate_harness(
            Kind::Claude,
            |_| InstalledProbe::Installed("2.1.353".into()),
            |_| Ok("2.1.354".into()),
        );
        assert_eq!(
            available,
            HarnessCheck {
                harness: Kind::Claude,
                outcome: HarnessCheckOutcome::UpdateAvailable(Update {
                    harness: Kind::Claude,
                    installed: "2.1.353".into(),
                    latest: "2.1.354".into(),
                }),
            }
        );
    }

    #[test]
    fn supported_harnesses_match_npm_packages() {
        assert_eq!(
            SUPPORTED,
            [Kind::Claude, Kind::Codex, Kind::OpenCode, Kind::Pi]
        );
        for kind in SUPPORTED {
            assert!(package(kind).is_some());
        }
        assert!(package(Kind::Cursor).is_none());
    }
}
