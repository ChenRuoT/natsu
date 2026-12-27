use super::{now_ms, parse_claude, timestamp, FetchError, Snapshot, Window};
use serde_json::Value;
use std::{
    io::Read,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::Duration,
};

/// A default-account login the OAuth usage endpoint cannot read: what
/// `claude auth status` reports instead of a claude.ai browser login.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeAuth {
    /// `claude setup-token` / `CLAUDE_CODE_OAUTH_TOKEN`. Plan usage arrives
    /// only on the CLI's own stream.
    OauthToken,
    ApiKey,
    ApiKeyHelper,
    ThirdParty,
    /// Signed in some other way the CLI did not name.
    External,
}
impl ClaudeAuth {
    /// English source text; callers translate it with `tr`.
    pub fn label(self) -> &'static str {
        match self {
            Self::OauthToken => "Signed in with Claude token",
            Self::ApiKey => "Using API key",
            Self::ApiKeyHelper => "Using API key helper",
            Self::ThirdParty => "Using third-party provider",
            Self::External => "Signed in through Claude CLI",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AuthStatus {
    SignedOut,
    ClaudeAi,
    Other(ClaudeAuth),
}

/// `claude auth status` JSON; None when it is not a status at all (an older
/// CLI may still have readable browser-login credentials).
fn parse_auth_status(stdout: &str) -> Option<AuthStatus> {
    let status: Value = serde_json::from_str(stdout.trim()).ok()?;
    match status["loggedIn"].as_bool()? {
        false => Some(AuthStatus::SignedOut),
        true => Some(match status["authMethod"].as_str() {
            Some("claude.ai") => AuthStatus::ClaudeAi,
            Some("oauth_token") => AuthStatus::Other(ClaudeAuth::OauthToken),
            Some("api_key") => AuthStatus::Other(ClaudeAuth::ApiKey),
            Some("api_key_helper") => AuthStatus::Other(ClaudeAuth::ApiKeyHelper),
            Some("third_party") => AuthStatus::Other(ClaudeAuth::ThirdParty),
            _ => AuthStatus::Other(ClaudeAuth::External),
        }),
    }
}

/// The default account's effective login, as Tauri's defaultClaudeAuthMethod.
/// An isolated account always signs in through the browser into its own
/// config directory, so it is never probed.
fn default_auth_status(profile: &crate::accounts::Profile) -> Option<AuthStatus> {
    if profile.id != crate::accounts::DEFAULT {
        return None;
    }
    let stdout = crate::accounts::login::cli_output(
        crate::provider::Kind::Claude,
        &["auth", "status"],
        profile,
    )
    .ok()?;
    parse_auth_status(&stdout)
}

pub(super) fn fetch_for(profile: &crate::accounts::Profile) -> Result<Snapshot, FetchError> {
    let default = profile.id == crate::accounts::DEFAULT;
    let status = default_auth_status(profile);
    note_probe(default, status);
    match status {
        Some(AuthStatus::SignedOut) => {
            return Err(FetchError::unavailable(
                "Sign in with claude auth login, then refresh usage.",
            ))
        }
        Some(AuthStatus::Other(auth)) => {
            let (windows, updated_at) = if auth == ClaudeAuth::OauthToken {
                token_windows(now_ms())
            } else {
                Default::default()
            };
            return Ok(Snapshot {
                windows,
                updated_at: if updated_at > 0 { updated_at } else { now_ms() },
                claude_auth: Some(auth),
                ..Default::default()
            });
        }
        Some(AuthStatus::ClaudeAi) | None => {}
    }
    let config = profile
        .directory(crate::provider::Kind::Claude)
        .map_err(FetchError::failed)?
        .or_else(config_dir);
    let credentials = credentials(config).ok_or_else(|| missing_credentials(default, status))?;
    let oauth = credentials.get("claudeAiOauth").unwrap_or(&credentials);
    let token = oauth["accessToken"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| FetchError::unavailable("Claude is not signed in."))?;
    let expiry = oauth["expiresAt"]
        .as_i64()
        .or_else(|| oauth["expiresAt"].as_str()?.parse::<i64>().ok());
    // The CLI owns its rotating refresh token. Never refresh or write it here.
    let expired = || expired_error(oauth);
    if expiry.is_some_and(|at| at <= now_ms()) {
        return Err(expired());
    }
    let response = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(10))
        .build()
        .get("https://api.anthropic.com/api/oauth/usage")
        .set("Authorization", &format!("Bearer {token}"))
        .set("anthropic-beta", "oauth-2025-04-20")
        .set("User-Agent", "claude-code/2.1.0")
        .call()
        .map_err(|error| match error {
            ureq::Error::Status(401, _) => expired(),
            ureq::Error::Status(403, _) => {
                FetchError::unavailable("Claude usage is unavailable for this account.")
            }
            ureq::Error::Status(status, _) => {
                FetchError::failed(format!("Claude usage request failed ({status})."))
            }
            _ => FetchError::failed("Could not reach Claude usage. Try refreshing again."),
        })?;
    let mut body = String::new();
    response
        .into_reader()
        .take(1024 * 1024)
        .read_to_string(&mut body)
        .map_err(|_| FetchError::failed("Could not read Claude usage response."))?;
    let value = serde_json::from_str(&body)
        .map_err(|_| FetchError::failed("Claude usage response was not JSON."))?;
    parse_claude(&value)
}

/// Why a quota query gave no reading. English source text, as `ClaudeAuth`.
pub mod query {
    pub const NOT_TOKEN: &str = "Claude is no longer signed in with a token.";
    pub const LOGIN_UNKNOWN: &str = "Could not check how Claude is signed in.";
    pub const TIMED_OUT: &str = "Claude did not answer in time.";
    pub const NO_FIGURES: &str = "Claude answered without quota figures.";
    pub const ALL: [&str; 4] = [NOT_TOKEN, LOGIN_UNKNOWN, TIMED_OUT, NO_FIGURES];
}

/// Read a token login's plan windows by sending the shortest message the CLI
/// can: they come only with a reply. It spends a little of the plan and may
/// start a 5-hour window, so only call this when the user has agreed to it.
/// The caller keeps the result with `record_stream_windows`.
pub fn query_token_windows(profile: &crate::accounts::Profile) -> Result<Vec<Window>, String> {
    use crate::accounts::login;
    // The login may have changed since it was shown; another one is not asked.
    match default_auth_status(profile) {
        Some(AuthStatus::Other(ClaudeAuth::OauthToken)) => {}
        Some(_) => return Err(query::NOT_TOKEN.into()),
        None => return Err(query::LOGIN_UNKNOWN.into()),
    }
    // Away from any project, so no CLAUDE.md joins the message.
    let cwd = crate::provider::harness_scratch_dir()?;
    let output = login::cli_output_in(
        crate::provider::Kind::Claude,
        QUERY_ARGS,
        profile,
        Some(&cwd),
        Duration::from_secs(60),
    )
    .map_err(|error| match error.as_str() {
        login::TIMED_OUT => query::TIMED_OUT.into(),
        _ => error,
    })?;
    parse_query(&output)
}

/// User settings stay on because they may hold the token or a proxy.
const QUERY_ARGS: &[&str] = &[
    "--print",
    "hi",
    "--verbose",
    "--output-format",
    "stream-json",
    "--model",
    "haiku",
    "--system-prompt",
    "Reply: ok",
    "--tools",
    "",
    "--max-turns",
    "1",
    "--no-session-persistence",
    "--disable-slash-commands",
    "--strict-mcp-config",
    "--mcp-config",
    "{\"mcpServers\":{}}",
    "--setting-sources",
    "user",
    "--settings",
    "{\"disableAllHooks\":true}",
];

/// The windows a query's stream-json output reported. A refused turn (a used
/// up window, say) still reports them, so its error counts only without any.
fn parse_query(output: &str) -> Result<Vec<Window>, String> {
    let mut windows: Vec<Window> = Vec::new();
    let mut error = None;
    for frame in output
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
    {
        match frame["type"].as_str() {
            Some("rate_limit_event") => {
                for window in stream_windows(&frame) {
                    if windows
                        .iter()
                        .any(|old| protects_limit(old, &window, now_ms()))
                    {
                        continue;
                    }
                    windows.retain(|w| w.minutes != window.minutes);
                    windows.push(window);
                }
            }
            Some("result") if frame["is_error"] == true => {
                error = frame["result"]
                    .as_str()
                    .map(crate::accounts::login::safe_detail)
                    .filter(|detail| !detail.is_empty());
            }
            _ => {}
        }
    }
    if windows.is_empty() {
        return Err(error.unwrap_or_else(|| query::NO_FIGURES.into()));
    }
    Ok(windows)
}

/// Follow the default account's probed login. An unknown probe says nothing
/// about it, so the streamed windows and token-login state stay as they were.
fn note_probe(default: bool, status: Option<AuthStatus>) {
    if default && status.is_some() {
        token_login(status == Some(AuthStatus::Other(ClaudeAuth::OauthToken)));
    }
}

/// No readable credentials. The default account's CLI may still be signed in
/// (somewhere Natsu cannot read, or the status probe failed), so that is a
/// failed result that keeps the last usage, as rateLimitsFetch.ts; only an
/// isolated account is plainly signed out.
fn missing_credentials(default: bool, status: Option<AuthStatus>) -> FetchError {
    match (default, status) {
        (true, Some(AuthStatus::ClaudeAi)) => FetchError::failed("Claude usage unavailable"),
        (true, _) => FetchError::failed("Claude CLI status unknown"),
        (false, _) => {
            FetchError::unavailable("Sign in with claude auth login, then refresh usage.")
        }
    }
}

/// Plan windows the default CLI streamed (`rate_limit_event`), kept only
/// while its login is a token the usage endpoint cannot read.
#[derive(Default)]
struct TokenWindows {
    session: Option<Window>,
    weekly: Option<Window>,
    updated_at: i64,
    /// The last probe found some other login: drop what streams in.
    other_login: bool,
}
fn token_state() -> std::sync::MutexGuard<'static, TokenWindows> {
    static STATE: OnceLock<Mutex<TokenWindows>> = OnceLock::new();
    STATE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}
fn token_login(token: bool) {
    let mut state = token_state();
    if !token {
        *state = TokenWindows::default();
    }
    state.other_login = !token;
}

/// The session (5h) and weekly windows of a `rate_limit_event`, from
/// `rate_limit_info.unifiedWindows` or the event's own `rateLimitType`, as
/// claudeUsageWindows in claudeProtocol.ts. Utilization is a fraction.
pub fn stream_windows(event: &Value) -> Vec<Window> {
    let info = &event["rate_limit_info"];
    let unified = &info["unifiedWindows"];
    [("five_hour", 300), ("seven_day", 10_080)]
        .into_iter()
        .filter_map(|(kind, minutes)| {
            // Claude can refuse a turn without reporting utilization. The
            // explicit 5h refusal outranks a lagging unified reading.
            if minutes == 300 && info["rateLimitType"] == kind {
                if let Some(limit) = super::Limit::from_claude_info(info) {
                    return Some(Window {
                        used_percent: 100.,
                        minutes,
                        resets_at: limit
                            .resets_at
                            .or_else(|| timestamp(&unified[kind]["resetsAt"])),
                    });
                }
            }
            let window = if unified[kind].is_object() {
                &unified[kind]
            } else if info["rateLimitType"] == kind {
                info
            } else {
                return None;
            };
            let fraction = window["utilization"]
                .as_f64()
                .filter(|n| n.is_finite() && (0. ..=1.).contains(n))?;
            Some(Window {
                used_percent: fraction * 100.,
                minutes,
                resets_at: timestamp(&window["resetsAt"]),
            })
        })
        .collect()
}

// A late query must not reopen or extend an exhausted 5h window.
fn protects_limit(old: &Window, incoming: &Window, now: i64) -> bool {
    old.minutes == 300
        && incoming.minutes == 300
        && old.used_percent == 100.
        && old.resets_at.is_some_and(|reset| reset > now)
}

/// Keep the windows a top-level default-account Claude turn streamed.
pub fn record_stream_windows(windows: Vec<Window>, now: i64) {
    if windows.is_empty() {
        return;
    }
    let mut state = token_state();
    if state.other_login {
        return;
    }
    let mut changed = false;
    for window in windows {
        if window.minutes == 300 {
            if state
                .session
                .as_ref()
                .is_some_and(|old| protects_limit(old, &window, now))
            {
                continue;
            }
            state.session = Some(window);
        } else {
            state.weekly = Some(window);
        }
        changed = true;
    }
    if changed {
        state.updated_at = now;
    }
}

/// Start from the last saved reading, until the CLI streams a newer one.
/// A login that is known not to be a token takes none.
pub fn restore_token_windows(windows: Vec<Window>, recorded_at: i64) {
    if token_state().updated_at == 0 {
        record_stream_windows(windows, recorded_at);
    }
}

/// The streamed windows still running, and when they arrived (0 if never).
/// A window whose reset time has passed is dropped.
pub fn token_windows(now: i64) -> (Vec<Window>, i64) {
    let mut guard = token_state();
    let state = &mut *guard;
    for slot in [&mut state.session, &mut state.weekly] {
        if slot
            .as_ref()
            .is_some_and(|w| w.resets_at.is_some_and(|at| at <= now))
        {
            *slot = None;
        }
    }
    let windows = [state.session.clone(), state.weekly.clone()]
        .into_iter()
        .flatten()
        .collect();
    (windows, state.updated_at)
}

/// Tests that touch the process-wide token windows take this first.
#[cfg(test)]
pub(crate) static TOKEN_TEST_LOCK: Mutex<()> = Mutex::new(());
#[cfg(test)]
pub(crate) fn token_login_for_test(token: bool) {
    token_login(token);
}

/// Forget streamed windows, e.g. after the default account signs in again.
pub fn clear_token_windows() {
    let mut state = token_state();
    let other_login = state.other_login;
    *state = TokenWindows {
        other_login,
        ..Default::default()
    };
}

/// The access token lasts about 8 hours. While a refresh token is present the
/// CLI renews it on its next run, so that is not a sign-out: a failed (not
/// unavailable) result keeps the last usage and hides the sign-in panel.
fn expired_error(oauth: &Value) -> FetchError {
    if oauth["refreshToken"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty())
    {
        FetchError::failed("Claude usage updates after your next Claude message.")
    } else {
        FetchError::unavailable("Claude sign-in expired. Run claude auth login, then refresh.")
    }
}

fn config_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}
fn credentials(config: Option<PathBuf>) -> Option<Value> {
    // On macOS the CLI keeps its login in Keychain only. An item that is there
    // but blank (the CLI clears it when a refresh fails) means signed out; an
    // old .credentials.json must not stand in for it, or the footer would
    // promise a renewal with a long-dead refresh token and hide Sign in.
    #[cfg(target_os = "macos")]
    {
        if let Some(raw) = keychain(config.as_deref()) {
            return credential_blob(&raw);
        }
    }
    let dir = config.or_else(|| crate::accounts::home().map(|home| home.join(".claude")))?;
    let raw = std::fs::read_to_string(dir.join(".credentials.json")).ok()?;
    credential_blob(&raw)
}
fn credential_blob(raw: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(raw.trim()).ok()?;
    value.get("claudeAiOauth").unwrap_or(&value)["accessToken"]
        .as_str()
        .filter(|s| !s.trim().is_empty())?;
    Some(value)
}

#[cfg(target_os = "macos")]
pub(crate) fn delete_keychain(config: &std::path::Path) -> Result<(), String> {
    use crate::process;
    use std::{
        process::{Command, Stdio},
        time::Instant,
    };
    let service = keychain_service(Some(config));
    let mut command = Command::new("/usr/bin/security");
    command
        .args(["delete-generic-password", "-s", &service])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    process::isolate(&mut command);
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let _registration = process::register(child.id());
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() || status.code() == Some(44) => break Ok(()),
            Ok(Some(_)) => {
                break Err("Could not remove the account's Claude Keychain credentials".into());
            }
            Err(e) => break Err(e.to_string()),
            Ok(None) if Instant::now() >= deadline => {
                break Err("Removing Claude credentials timed out".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    process::terminate(&mut child);
    result
}

#[cfg(target_os = "macos")]
fn keychain_service(config: Option<&std::path::Path>) -> String {
    use sha2::{Digest, Sha256};
    use unicode_normalization::UnicodeNormalization;
    config
        .map(|dir| {
            let selector: String = dir.to_string_lossy().nfc().collect();
            let digest = format!("{:x}", Sha256::digest(selector.as_bytes()));
            format!("Claude Code-credentials-{}", &digest[..8])
        })
        .unwrap_or_else(|| "Claude Code-credentials".into())
}

#[cfg(target_os = "macos")]
/// The raw Keychain secret, or None when there is no item (or it cannot be read).
fn keychain(config: Option<&std::path::Path>) -> Option<String> {
    use crate::process;
    use std::{
        process::{Command, Stdio},
        sync::mpsc,
        thread,
        time::Instant,
    };

    let service = keychain_service(config);
    let mut command = Command::new("/usr/bin/security");
    command
        .args(["find-generic-password", "-s", &service, "-w"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    process::isolate(&mut command);
    let mut child = command.spawn().ok()?;
    let _registration = process::register(child.id());
    let output = child.stdout.take()?;
    // Drain concurrently: waiting before reading can fill the pipe and hang.
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = thread::spawn(move || {
        let mut body = String::new();
        let result = output.take(1024 * 1024).read_to_string(&mut body);
        let _ = tx.send(result.ok().map(|_| body));
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                break rx
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .ok()
                    .flatten();
            }
            Ok(Some(_)) | Err(_) => break None,
            Ok(None) if Instant::now() >= deadline => break None,
            Ok(None) => thread::sleep(Duration::from_millis(20)),
        }
    };
    process::terminate(&mut child);
    drop(rx);
    let _ = reader.join();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn auth_status_maps_every_login_method() {
        let status = |method: &str| {
            parse_auth_status(&format!(r#"{{"loggedIn":true,"authMethod":"{method}"}}"#))
        };
        assert_eq!(status("claude.ai"), Some(AuthStatus::ClaudeAi));
        for (method, auth, label) in [
            (
                "oauth_token",
                ClaudeAuth::OauthToken,
                "Signed in with Claude token",
            ),
            ("api_key", ClaudeAuth::ApiKey, "Using API key"),
            (
                "api_key_helper",
                ClaudeAuth::ApiKeyHelper,
                "Using API key helper",
            ),
            (
                "third_party",
                ClaudeAuth::ThirdParty,
                "Using third-party provider",
            ),
            (
                "bedrock-sso",
                ClaudeAuth::External,
                "Signed in through Claude CLI",
            ),
        ] {
            assert_eq!(status(method), Some(AuthStatus::Other(auth)));
            assert_eq!(auth.label(), label);
        }
        assert_eq!(
            parse_auth_status(r#"{"loggedIn":true}"#),
            Some(AuthStatus::Other(ClaudeAuth::External))
        );
        assert_eq!(
            parse_auth_status("{\"loggedIn\":false,\"authMethod\":\"none\"}\n"),
            Some(AuthStatus::SignedOut)
        );
        assert_eq!(parse_auth_status("Logged in as someone"), None);
        assert_eq!(parse_auth_status(r#"{"authMethod":"api_key"}"#), None);
        assert_eq!(
            serde_json::to_value(ClaudeAuth::ApiKeyHelper).unwrap(),
            "api_key_helper"
        );
    }
    #[test]
    fn stream_windows_read_unified_and_typed_events() {
        let windows = stream_windows(&serde_json::json!({"type":"rate_limit_event",
            "rate_limit_info":{"status":"allowed","rateLimitType":"five_hour","utilization":0.9,
            "unifiedWindows":{"five_hour":{"utilization":0.25,"resetsAt":1800000000},
                "seven_day":{"utilization":0.5,"resetsAt":"2026-10-18T12:30:00Z"}}}}));
        assert_eq!(
            windows,
            vec![
                Window {
                    used_percent: 25.,
                    minutes: 300,
                    resets_at: Some(1_800_000_000_000)
                },
                Window {
                    used_percent: 50.,
                    minutes: 10_080,
                    resets_at: Some(1_792_326_600_000)
                },
            ]
        );
        let typed = stream_windows(&serde_json::json!({"rate_limit_info":
            {"status":"allowed","rateLimitType":"seven_day","utilization":0}}));
        assert_eq!(typed.len(), 1);
        assert_eq!((typed[0].minutes, typed[0].used_percent), (10_080, 0.));
        for utilization in [
            serde_json::json!(1.5),
            serde_json::json!(-0.1),
            serde_json::json!("0.2"),
        ] {
            assert!(stream_windows(&serde_json::json!({"rate_limit_info":
                {"rateLimitType":"five_hour","utilization":utilization}}))
            .is_empty());
        }
        assert!(
            stream_windows(&serde_json::json!({"rate_limit_info":{"status":"rejected"}}))
                .is_empty()
        );
    }
    #[test]
    fn rejected_five_hour_without_utilization_survives_a_late_query_until_reset() {
        let _lock = TOKEN_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        token_login(false);
        token_login(true);
        // Sanitized Claude Code refusal, 2026-12-27 17:47 Hong Kong.
        let event = serde_json::json!({"type":"rate_limit_event","rate_limit_info":{
            "status":"rejected","resetsAt":1798365000,"rateLimitType":"five_hour",
            "overageStatus":"rejected","overageDisabledReason":"org_level_disabled",
            "isUsingOverage":false
        }});
        let reset = 1_798_365_000_000;
        let old = Window {
            minutes: 300,
            used_percent: 68.,
            resets_at: Some(reset),
        };
        let week = Window {
            minutes: 10_080,
            used_percent: 81.,
            resets_at: Some(1_798_376_400_000),
        };
        record_stream_windows(vec![old.clone(), week.clone()], reset - 325_000);
        let rejected = stream_windows(&event);
        assert_eq!(
            rejected,
            vec![Window {
                used_percent: 100.,
                ..old.clone()
            }]
        );
        let query = format!(
            r#"{event}
{{"type":"result","is_error":true,"result":"You've hit your 5-hour limit"}}"#
        );
        assert_eq!(parse_query(&query).unwrap(), rejected);
        record_stream_windows(rejected, reset - 169_000);
        record_stream_windows(vec![old], reset - 100_000);
        let (windows, at) = token_windows(reset - 1);
        assert_eq!(at, reset - 169_000);
        assert_eq!(windows[0].used_percent, 100.);
        assert_eq!(windows[1], week);
        assert_eq!(token_windows(reset).0, vec![week]);
        let next = Window {
            minutes: 300,
            used_percent: 1.,
            resets_at: Some(reset + 18_000_000),
        };
        record_stream_windows(vec![next.clone()], reset + 1);
        assert_eq!(token_windows(reset + 1).0[0], next);
        token_login(false);

        let mut overage = event;
        overage["rate_limit_info"]["isUsingOverage"] = Value::Bool(true);
        assert!(stream_windows(&overage).is_empty());
    }
    #[test]
    fn token_windows_follow_the_login_and_drop_passed_resets() {
        let _lock = TOKEN_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let window = |minutes, resets_at| Window {
            used_percent: 10.,
            minutes,
            resets_at,
        };
        token_login(true);
        record_stream_windows(
            vec![window(300, Some(1_000)), window(10_080, Some(9_000))],
            500,
        );
        record_stream_windows(vec![window(300, Some(2_000))], 600);
        let (windows, at) = token_windows(1_500);
        assert_eq!(at, 600);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].resets_at, Some(2_000));
        assert_eq!(token_windows(2_000).0, vec![window(10_080, Some(9_000))]);
        clear_token_windows();
        assert!(token_windows(0).0.is_empty());
        token_login(false);
        record_stream_windows(vec![window(300, None)], 700);
        assert_eq!(token_windows(0), (Vec::new(), 0));
        token_login(true);
        record_stream_windows(vec![window(300, None)], 800);
        assert_eq!(token_windows(0).1, 800);
        token_login(false);
    }
    #[test]
    fn a_query_reads_the_windows_or_says_why_not() {
        let event = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","unifiedWindows":{"five_hour":{"utilization":0.45,"resetsAt":1798014600},"seven_day":{"utilization":0.41,"resetsAt":1798376400}}}}"#;
        let ok = r#"{"type":"result","is_error":false,"result":"ok"}"#;
        let refused =
            r#"{"type":"result","is_error":true,"result":"Not logged in · Please run /login"}"#;
        let windows = parse_query(&format!("warning: not json\n{event}\r\n{ok}\n")).unwrap();
        assert_eq!(
            windows
                .iter()
                .map(|w| (w.minutes, w.used_percent.round(), w.resets_at))
                .collect::<Vec<_>>(),
            [
                (300, 45., Some(1_798_014_600_000)),
                (10_080, 41., Some(1_798_376_400_000))
            ]
        );
        // A repeated event replaces the first; an error does not hide it.
        let twice = format!("{event}\n{}\n{refused}", event.replace("0.45", "1.0"));
        let windows = parse_query(&twice).unwrap();
        assert_eq!(windows.len(), 2);
        assert!(windows
            .iter()
            .any(|w| w.minutes == 300 && w.used_percent == 100.));
        assert_eq!(
            parse_query(refused).unwrap_err(),
            "Not logged in · Please run /login"
        );
        assert_eq!(parse_query(ok).unwrap_err(), query::NO_FIGURES);
        assert_eq!(parse_query("").unwrap_err(), query::NO_FIGURES);
    }
    #[test]
    fn a_saved_reading_is_restored_only_before_a_newer_one() {
        let _lock = TOKEN_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let window = |used_percent| Window {
            used_percent,
            minutes: 300,
            resets_at: Some(5_000),
        };
        token_login(false);
        restore_token_windows(vec![window(10.)], 400);
        assert_eq!(token_windows(0), (Vec::new(), 0));
        token_login(true);
        restore_token_windows(vec![window(10.)], 400);
        assert_eq!(token_windows(0), (vec![window(10.)], 400));
        record_stream_windows(vec![window(20.)], 500);
        restore_token_windows(vec![window(10.)], 600);
        assert_eq!(token_windows(0), (vec![window(20.)], 500));
        token_login(false);
    }
    #[test]
    fn an_unknown_default_probe_keeps_token_windows_and_fails_softly() {
        let _lock = TOKEN_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let window = Window {
            used_percent: 40.,
            minutes: 300,
            resets_at: None,
        };
        token_login(true);
        record_stream_windows(vec![window.clone()], 900);
        note_probe(true, None);
        note_probe(false, Some(AuthStatus::SignedOut));
        assert_eq!(token_windows(0), (vec![window.clone()], 900));
        // Still a token login: what streams in next is kept.
        record_stream_windows(vec![window.clone()], 950);
        assert_eq!(token_windows(0).1, 950);
        let error = missing_credentials(true, None);
        assert!(!error.unavailable);
        assert_eq!(error.message, "Claude CLI status unknown");
        let error = missing_credentials(true, Some(AuthStatus::ClaudeAi));
        assert!(!error.unavailable);
        assert_eq!(error.message, "Claude usage unavailable");
        assert!(missing_credentials(false, None).unavailable);
        // A known non-token login still clears them.
        note_probe(true, Some(AuthStatus::ClaudeAi));
        assert_eq!(token_windows(0), (Vec::new(), 0));
        token_login(false);
    }
    #[test]
    fn an_expired_access_token_with_a_refresh_token_is_not_a_sign_out() {
        let renewable = serde_json::json!({"accessToken":"a","refreshToken":"r","expiresAt":1});
        assert!(!expired_error(&renewable).unavailable);
        // Claude Code blanks both tokens when a refresh fails.
        let wiped = serde_json::json!({"accessToken":"","refreshToken":"","expiresAt":0});
        assert!(expired_error(&wiped).unavailable);
        assert!(expired_error(&serde_json::json!({"accessToken":"a"})).unavailable);
    }
    #[test]
    fn accepts_nested_and_legacy_credentials_without_logging_secrets() {
        assert!(
            credential_blob(r#"{"claudeAiOauth":{"accessToken":"test","expiresAt":123}}"#)
                .is_some()
        );
        assert!(credential_blob(r#"{"accessToken":"test"}"#).is_some());
        assert!(credential_blob(r#"{"accessToken":" "}"#).is_none());
        assert!(credential_blob("invalid").is_none());
    }
}
