use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tauri::State;

use crate::harness::{exec_output, resolve_antigravity_cli, HarnessHost};

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum AntigravityUsage {
    Ok { groups: Vec<QuotaGroup> },
    CliUnavailable,
    SignInRequired,
    TimedOut,
    Unavailable,
    Error,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaGroup {
    name: String,
    buckets: Vec<QuotaBucket>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaBucket {
    id: String,
    name: String,
    window: Option<String>,
    remaining_fraction: f64,
    reset_time: Option<String>,
}

#[tauri::command]
pub async fn fetch_antigravity_usage(
    host: State<'_, HarnessHost>,
) -> Result<AntigravityUsage, String> {
    let path = host.runtime_binary_path("antigravity");
    tauri::async_runtime::spawn_blocking(move || fetch_usage(path.as_deref()))
        .await
        .map_err(|_| "Could not query Antigravity quota.".into())
}

fn fetch_usage(configured: Option<&str>) -> AntigravityUsage {
    let Ok(path) = resolve_antigravity_cli(configured) else {
        return AntigravityUsage::CliUnavailable;
    };
    // Make the one-shot command deterministic even if the user normally sends
    // slash-prefixed text to the model in headless mode. The override is in-memory.
    let args = [
        "-p",
        "/usage",
        "--output-format",
        "json",
        "--settings",
        r#"{"disableSlashCommands":false}"#,
        "--print-timeout",
        "10s",
    ]
    .map(str::to_owned);
    match exec_output(
        &path.to_string_lossy(),
        &args,
        crate::dirs_home().as_deref(),
        Duration::from_secs(15),
    ) {
        Ok(output) => parse_usage(output.status.success(), &output.stdout, &output.stderr),
        Err(error) if error.ends_with(" timed out") => AntigravityUsage::TimedOut,
        Err(_) => AntigravityUsage::Error,
    }
}

fn parse_usage(success: bool, stdout: &[u8], stderr: &[u8]) -> AntigravityUsage {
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
            return AntigravityUsage::SignInRequired;
        }
        return if !success || response["status"] == "ERROR" {
            AntigravityUsage::Error
        } else {
            AntigravityUsage::Unavailable
        };
    }

    let command = &response["command"];
    if command["name"] != "usage" {
        return AntigravityUsage::Unavailable;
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
                    (0.0..=1.0)
                        .contains(&remaining_fraction)
                        .then_some(QuotaBucket {
                            id: text_field(bucket, "id")?,
                            name: text_field(bucket, "name")?,
                            window: text_field(bucket, "window"),
                            remaining_fraction,
                            reset_time: text_field(bucket, "reset_time"),
                        })
                })
                .collect();
            (!buckets.is_empty()).then_some(QuotaGroup { name, buckets })
        })
        .collect();
    if groups.is_empty() {
        AntigravityUsage::Unavailable
    } else {
        AntigravityUsage::Ok { groups }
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

    #[test]
    fn reads_groups_and_preserves_an_exhausted_window() {
        let stdout = br#"{
          "status":"SUCCESS", "usage":{"total_tokens":0}, "command":{"name":"usage","data":{"groups":[
            {"name":"Gemini", "buckets":[
              {"id":"short","name":"5-hour quota","window":"five_hour","remaining_fraction":0,"reset_time":"2026-12-02T13:00:00Z"},
              {"id":"weekly","name":"Weekly quota","window":"weekly","remaining_fraction":0.8},
              {"id":"unknown","name":"Future quota","remaining_fraction":null}
            ]},
            {"name":"Other models","buckets":[{"id":"other","name":"Weekly quota","remaining_fraction":1}]}
          ]}}
        }"#;
        let AntigravityUsage::Ok { groups } = parse_usage(true, stdout, b"") else {
            panic!("expected protocol quota report");
        };
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].buckets.len(), 2);
        assert_eq!(groups[0].buckets[0].remaining_fraction, 0.0);
        assert_eq!(
            groups[0].buckets[0].reset_time.as_deref(),
            Some("2026-12-02T13:00:00Z")
        );
        assert_eq!(groups[0].buckets[1].remaining_fraction, 0.8);
    }

    #[test]
    fn distinguishes_sign_in_failures_from_unknown_or_empty_reports() {
        assert_eq!(
            parse_usage(false, b"", b"Authentication required"),
            AntigravityUsage::SignInRequired
        );
        assert_eq!(
            parse_usage(
                true,
                br#"{"status":"SUCCESS","usage":{"total_tokens":0}}"#,
                b""
            ),
            AntigravityUsage::Unavailable
        );
        assert_eq!(
            parse_usage(
                true,
                br#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[]}}}"#,
                b""
            ),
            AntigravityUsage::Unavailable
        );
        assert_eq!(
            parse_usage(false, b"", b"unexpected failure"),
            AntigravityUsage::Error
        );
    }
}
