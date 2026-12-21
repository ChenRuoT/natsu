//! Antigravity quota, ported from src-tauri/src/antigravity_usage.rs and the
//! desktop's parseAntigravityUsage. The official CLI reports it
//! (`agy -p /usage --output-format json`) and owns the sign-in; Natsu never
//! reads its credentials.
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::Value;

use super::{FetchError, Snapshot, Window};
use crate::provider::Kind;

/// The messages the footer shows; it translates these exact texts.
pub const CLI_UNAVAILABLE: &str = "Install or update the Antigravity CLI, then refresh.";
pub const SIGN_IN_REQUIRED: &str = "Run agy acp --login in your terminal, then refresh.";
pub const TIMED_OUT: &str =
    "Quota check timed out. Check your sign-in with agy acp --login and try again.";
pub const UNAVAILABLE: &str = "The CLI did not report quota for this account.";
pub const ERROR: &str = "Could not check Antigravity quota. Try refreshing.";

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_OUTPUT: u64 = 1_048_576;

#[derive(Debug, PartialEq)]
enum Outcome {
    Ok(Vec<Group>),
    CliUnavailable,
    SignInRequired,
    TimedOut,
    Unavailable,
    Error,
}

#[derive(Debug, PartialEq)]
struct Group {
    name: String,
    buckets: Vec<Bucket>,
}

#[derive(Debug, PartialEq)]
struct Bucket {
    id: String,
    name: String,
    window: Option<String>,
    remaining_fraction: f64,
    reset_time: Option<String>,
}

pub(super) fn fetch() -> Result<Snapshot, FetchError> {
    snapshot(run(), super::now_ms())
}

fn snapshot(outcome: Outcome, now: i64) -> Result<Snapshot, FetchError> {
    match outcome {
        Outcome::Ok(groups) => {
            let windows = windows(&groups);
            let detail_groups = window_groups(&groups);
            // Only daily or unnamed buckets: nothing the footer can show.
            if windows.is_empty() && detail_groups.is_empty() {
                return Err(FetchError::failed(UNAVAILABLE));
            }
            Ok(Snapshot {
                windows,
                groups: detail_groups,
                updated_at: now,
                ..Default::default()
            })
        }
        Outcome::CliUnavailable => Err(FetchError::unavailable(CLI_UNAVAILABLE)),
        Outcome::SignInRequired => Err(FetchError::unavailable(SIGN_IN_REQUIRED)),
        Outcome::TimedOut => Err(FetchError::failed(TIMED_OUT)),
        Outcome::Unavailable => Err(FetchError::failed(UNAVAILABLE)),
        Outcome::Error => Err(FetchError::failed(ERROR)),
    }
}

/// The footer's two windows: the most used five-hour and weekly buckets
/// across every model group, as the desktop footer picks them.
fn windows(groups: &[Group]) -> Vec<Window> {
    let tightest = |minutes: u64| {
        groups
            .iter()
            .flat_map(|group| &group.buckets)
            .filter(|bucket| window_minutes(bucket.window.as_deref()) == Some(minutes))
            .map(|bucket| Window {
                used_percent: ((1.0 - bucket.remaining_fraction) * 10_000.0).round() / 100.0,
                minutes,
                resets_at: bucket
                    .reset_time
                    .as_deref()
                    .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                    .map(|at| at.timestamp_millis()),
            })
            .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
    };
    [300, 10_080].into_iter().filter_map(tightest).collect()
}

/// Preserve per-model-family quota buckets for the Plan limits monitor page.
fn window_groups(groups: &[Group]) -> Vec<super::WindowGroup> {
    groups
        .iter()
        .filter_map(|group| {
            let items: Vec<super::WindowGroupItem> = group
                .buckets
                .iter()
                .filter_map(|bucket| {
                    let minutes = window_minutes(bucket.window.as_deref())?;
                    let used_percent =
                        ((1.0 - bucket.remaining_fraction) * 10_000.0).round() / 100.0;
                    Some(super::WindowGroupItem {
                        id: bucket.id.clone(),
                        label: (!bucket.name.trim().is_empty()).then(|| bucket.name.clone()),
                        window: Window {
                            used_percent: used_percent.clamp(0.0, 100.0),
                            minutes,
                            resets_at: bucket
                                .reset_time
                                .as_deref()
                                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                                .map(|at| at.timestamp_millis()),
                        },
                    })
                })
                .collect();
            (!items.is_empty()).then(|| super::WindowGroup {
                name: group.name.clone(),
                windows: items,
            })
        })
        .collect()
}

fn window_minutes(window: Option<&str>) -> Option<u64> {
    match window? {
        "weekly" => Some(10_080),
        w if w == "five_hour"
            || w.eq_ignore_ascii_case("5h")
            || w.eq_ignore_ascii_case("5-hour") =>
        {
            Some(300)
        }
        _ => None,
    }
}

fn run() -> Outcome {
    let Some(binary) = crate::provider::resolve(Kind::Antigravity) else {
        return Outcome::CliUnavailable;
    };
    // A configured override path is returned unchecked.
    if binary.components().count() > 1 && !binary.is_file() {
        return Outcome::CliUnavailable;
    }
    let mut command = Command::new(binary);
    crate::scm::shell::apply_gui_env(&mut command);
    // Make the one-shot command deterministic even if the user normally sends
    // slash-prefixed text to the model in headless mode. The override is
    // in-memory.
    command
        .args([
            "-p",
            "/usage",
            "--output-format",
            "json",
            "--settings",
            r#"{"disableSlashCommands":false}"#,
            "--print-timeout",
            "10s",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(home) = crate::accounts::home() {
        command.current_dir(home);
    }
    crate::process::isolate(&mut command);
    // The agy 1.6.0 background updater can open a console during quota checks.
    #[cfg(windows)]
    command.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    // The probe runs in the home folder, never in a worktree, so it must not
    // collide with a worktree being removed somewhere below it.
    let mut child = match crate::process::spawn_outside_worktrees(&mut command) {
        Ok(child) => child,
        // A configured binary that is not there is a missing CLI.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Outcome::CliUnavailable;
        }
        Err(_) => return Outcome::Error,
    };
    let _registration = crate::process::register(child.id());
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(pipe) = pipe {
                let _ = pipe.take(MAX_OUTPUT).read_to_end(&mut bytes);
            }
            let _ = tx.send(bytes);
        });
        rx
    };
    // The readers are never joined: a helper the CLI left running may hold
    // its pipes open.
    let stdout = read(child.stdout.take().map(|p| Box::new(p) as _));
    let stderr = read(child.stderr.take().map(|p| Box::new(p) as _));
    let deadline = std::time::Instant::now() + TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => break None,
            Err(_) => {
                crate::process::terminate(&mut child);
                return Outcome::Error;
            }
        }
    };
    let Some(status) = status else {
        crate::process::terminate(&mut child);
        return Outcome::TimedOut;
    };
    let wait = Duration::from_secs(2);
    let (out, err) = (
        stdout.recv_timeout(wait).unwrap_or_default(),
        stderr.recv_timeout(wait).unwrap_or_default(),
    );
    parse(status.success(), &out, &err)
}

fn parse(success: bool, stdout: &[u8], stderr: &[u8]) -> Outcome {
    let response: Value = serde_json::from_slice(stdout).unwrap_or(Value::Null);
    if !success || response["status"] != "SUCCESS" {
        let diagnostic = String::from_utf8_lossy(stderr).to_ascii_lowercase();
        let report = response["error"]
            .as_str()
            .unwrap_or("")
            .to_ascii_lowercase();
        if [diagnostic, report].iter().any(|text| {
            [
                "authentication required",
                "not logged in",
                "not signed in",
                "sign in to continue",
            ]
            .iter()
            .any(|marker| text.contains(marker))
        }) {
            return Outcome::SignInRequired;
        }
        return if !success || response["status"] == "ERROR" {
            Outcome::Error
        } else {
            Outcome::Unavailable
        };
    }
    let command = &response["command"];
    if command["name"] != "usage" {
        return Outcome::Unavailable;
    }
    let groups: Vec<_> = command["data"]["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|group| {
            let name = text_field(group, "name")?;
            let buckets: Vec<_> = group["buckets"]
                .as_array()?
                .iter()
                .filter_map(|bucket| {
                    let remaining_fraction = bucket["remaining_fraction"].as_f64()?;
                    (0.0..=1.0).contains(&remaining_fraction).then_some(Bucket {
                        id: text_field(bucket, "id")?,
                        name: text_field(bucket, "name")?,
                        window: text_field(bucket, "window"),
                        remaining_fraction,
                        reset_time: text_field(bucket, "reset_time"),
                    })
                })
                .collect();
            (!buckets.is_empty()).then_some(Group { name, buckets })
        })
        .collect();
    if groups.is_empty() {
        Outcome::Unavailable
    } else {
        Outcome::Ok(groups)
    }
}

fn text_field(value: &Value, key: &str) -> Option<String> {
    value[key]
        .as_str()
        .map(str::trim)
        .filter(|field| !field.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &[u8] = br#"{
      "status":"SUCCESS", "usage":{"total_tokens":0}, "command":{"name":"usage","data":{"groups":[
        {"name":"Gemini", "buckets":[
          {"id":"short","name":"5-hour quota","window":"five_hour","remaining_fraction":0,"reset_time":"2026-12-02T13:00:00Z"},
          {"id":"weekly","name":"Weekly quota","window":"weekly","remaining_fraction":0.8},
          {"id":"unknown","name":"Future quota","remaining_fraction":null}
        ]},
        {"name":"Other models","buckets":[
          {"id":"other","name":"Weekly quota","window":"weekly","remaining_fraction":0.35},
          {"id":"daily","name":"Daily quota","window":"daily","remaining_fraction":0.1}
        ]}
      ]}}
    }"#;

    #[test]
    fn reads_groups_and_preserves_an_exhausted_window() {
        let Outcome::Ok(groups) = parse(true, REPORT, b"") else {
            panic!("expected a quota report");
        };
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].buckets.len(), 2);
        assert_eq!(groups[0].buckets[0].remaining_fraction, 0.0);
        assert_eq!(
            groups[0].buckets[0].reset_time.as_deref(),
            Some("2026-12-02T13:00:00Z")
        );
        assert_eq!(groups[0].buckets[0].id, "short");
        assert_eq!(groups[0].buckets[0].name, "5-hour quota");
        assert_eq!(groups[1].name, "Other models");
    }

    #[test]
    fn the_footer_shows_the_tightest_five_hour_and_weekly_buckets() {
        let snapshot = snapshot(parse(true, REPORT, b""), 7).unwrap();
        assert_eq!(snapshot.updated_at, 7);
        assert_eq!(
            snapshot.windows,
            [
                Window {
                    used_percent: 100.0,
                    minutes: 300,
                    resets_at: Some(1_796_216_400_000),
                },
                Window {
                    used_percent: 65.0,
                    minutes: 10_080,
                    resets_at: None,
                },
            ]
        );
        assert_eq!(snapshot.windows[1].label(), "wk");
    }

    #[test]
    fn a_report_without_five_hour_or_weekly_buckets_is_unavailable() {
        let daily = br#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
          {"name":"Gemini","buckets":[
            {"id":"d","name":"Daily quota","window":"daily","remaining_fraction":0.5},
            {"id":"n","name":"Unnamed","remaining_fraction":0.5}
          ]}
        ]}}}"#;
        assert!(matches!(parse(true, daily, b""), Outcome::Ok(_)));
        let error = snapshot(parse(true, daily, b""), 0).unwrap_err();
        assert!(!error.unavailable);
        assert_eq!(error.message, UNAVAILABLE);
    }

    #[test]
    fn distinguishes_sign_in_failures_from_unknown_or_empty_reports() {
        assert_eq!(
            parse(false, b"", b"Authentication required"),
            Outcome::SignInRequired
        );
        assert_eq!(
            parse(true, br#"{"status":"ERROR","error":"Not signed in"}"#, b""),
            Outcome::SignInRequired
        );
        assert_eq!(
            parse(
                true,
                br#"{"status":"SUCCESS","usage":{"total_tokens":0}}"#,
                b""
            ),
            Outcome::Unavailable
        );
        assert_eq!(
            parse(
                true,
                br#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[]}}}"#,
                b""
            ),
            Outcome::Unavailable
        );
        assert_eq!(parse(false, b"", b"unexpected failure"), Outcome::Error);
    }

    #[test]
    fn each_outcome_maps_to_its_footer_message() {
        let error = |outcome| snapshot(outcome, 0).unwrap_err();
        let sign_in = error(Outcome::SignInRequired);
        assert!(sign_in.unavailable);
        assert_eq!(sign_in.message, SIGN_IN_REQUIRED);
        assert!(error(Outcome::CliUnavailable).unavailable);
        for (outcome, message) in [
            (Outcome::TimedOut, TIMED_OUT),
            (Outcome::Unavailable, UNAVAILABLE),
            (Outcome::Error, ERROR),
        ] {
            let error = error(outcome);
            assert!(!error.unavailable);
            assert_eq!(error.message, message);
        }
    }
}
