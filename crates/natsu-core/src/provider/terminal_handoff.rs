//! Resolve a GPUI chat session into a native CLI resume command for the
//! integrated terminal.
use super::{resolve, Kind};
use crate::accounts::{claude_entrypoint, Profile, DEFAULT as DEFAULT_ACCOUNT};
use crate::store::Session;
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;

/// Resolved command, arguments, and provider account environment for continuing
/// a chat session inside an integrated terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalLaunch {
    pub kind: Kind,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub provider_id: String,
}

/// Reason why a chat session cannot currently be continued in the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalHandoffUnavailable {
    RemoteSession,
    MissingProviderSession,
    UnsupportedProvider(String),
    InvalidProviderId,
    BinaryNotFound(Kind),
    AccountError(String),
}

impl fmt::Display for TerminalHandoffUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RemoteSession => write!(f, "CLI resume is unavailable for remote sessions"),
            Self::MissingProviderSession => {
                write!(f, "Send a message first to start a resumable CLI session")
            }
            Self::UnsupportedProvider(provider) => match Kind::parse(provider) {
                Some(kind) => write!(f, "{} does not support CLI resume", kind.label()),
                None => write!(f, "CLI resume is not supported for this provider"),
            },
            Self::InvalidProviderId => write!(f, "Invalid provider session ID"),
            Self::BinaryNotFound(kind) => write!(f, "{}", kind.unavailable_hint()),
            Self::AccountError(error) => write!(f, "{error}"),
        }
    }
}

/// Providers that support one-way native CLI resume handoff from GPUI chats.
pub fn supports_terminal_handoff(kind: Kind) -> bool {
    matches!(kind, Kind::Claude | Kind::Codex)
}

/// Validates a provider session/thread ID before passing it as a CLI argument.
/// Matches `accounts/transfer`'s character allowlist and rejects leading `-` so
/// an ID can never be interpreted as a CLI option flag.
pub fn validate_provider_session_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 128
        || id.starts_with('-')
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("Invalid provider session ID".into());
    }
    Ok(())
}

/// Checks whether `session` is eligible for CLI terminal handoff without
/// probing the filesystem for binaries.
pub fn check_terminal_handoff_eligibility(
    session: &Session,
) -> Result<(Kind, String), TerminalHandoffUnavailable> {
    if session.cwd.starts_with("remote://") {
        return Err(TerminalHandoffUnavailable::RemoteSession);
    }
    let Some(kind) = Kind::parse(&session.provider) else {
        return Err(TerminalHandoffUnavailable::UnsupportedProvider(
            session.provider.clone(),
        ));
    };
    if !supports_terminal_handoff(kind) {
        return Err(TerminalHandoffUnavailable::UnsupportedProvider(
            session.provider.clone(),
        ));
    }
    let Some(provider_id) = session
        .provider_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
    else {
        return Err(TerminalHandoffUnavailable::MissingProviderSession);
    };
    validate_provider_session_id(provider_id)
        .map_err(|_| TerminalHandoffUnavailable::InvalidProviderId)?;
    Ok((kind, provider_id.to_owned()))
}

/// Resolves the provider binary, resume arguments, and account environment for
/// continuing `session` in a terminal.
pub fn resolve_terminal_handoff(
    session: &Session,
    profile: &Profile,
) -> Result<TerminalLaunch, TerminalHandoffUnavailable> {
    resolve_terminal_handoff_with(session, profile, resolve)
}

/// Same as [`resolve_terminal_handoff`] with an injectable binary resolver for
/// deterministic testing.
pub fn resolve_terminal_handoff_with(
    session: &Session,
    profile: &Profile,
    resolver: impl FnOnce(Kind) -> Option<PathBuf>,
) -> Result<TerminalLaunch, TerminalHandoffUnavailable> {
    let (kind, provider_id) = check_terminal_handoff_eligibility(session)?;
    let program = resolver(kind).ok_or(TerminalHandoffUnavailable::BinaryNotFound(kind))?;
    let args = match kind {
        Kind::Claude => vec!["--resume".into(), provider_id.clone()],
        // A shared app-server can keep the writer alive past the PTY.
        // Older CLIs must reject the flag rather than silently sharing it.
        Kind::Codex => vec!["resume".into(), "--no-daemon".into(), provider_id.clone()],
        _ => {
            return Err(TerminalHandoffUnavailable::UnsupportedProvider(
                session.provider.clone(),
            ))
        }
    };
    let env = account_env(kind, profile)?;
    Ok(TerminalLaunch {
        kind,
        program,
        args,
        env,
        provider_id,
    })
}

fn account_env(
    kind: Kind,
    profile: &Profile,
) -> Result<HashMap<String, String>, TerminalHandoffUnavailable> {
    let mut env = HashMap::new();
    let home = profile
        .home(kind)
        .map_err(TerminalHandoffUnavailable::AccountError)?;
    let home_str = home
        .to_str()
        .ok_or_else(|| TerminalHandoffUnavailable::AccountError("Invalid account path".into()))?
        .to_owned();
    // Alacritty merges with the process environment. Mask inherited bridge
    // tokens and nested harness markers in this PTY only.
    for (key, _) in std::env::vars_os() {
        let key = key.to_string_lossy().to_ascii_uppercase();
        if key.starts_with("NATSU_")
            || key.starts_with("MONOCODE_")
            || matches!(
                key.as_str(),
                "CLAUDECODE" | "CODEX_THREAD_ID" | "CLAUDE_CODE_SESSION_ID"
            )
        {
            env.insert(key, String::new());
        }
    }
    let custom_profile = profile.id != DEFAULT_ACCOUNT;
    if custom_profile {
        for key in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
        ] {
            env.insert(key.into(), String::new());
        }
    }
    match kind {
        Kind::Claude => {
            env.insert("CLAUDE_CONFIG_DIR".into(), home_str.clone());
            if custom_profile {
                env.insert("CLAUDE_SECURESTORAGE_CONFIG_DIR".into(), home_str);
            }
            if claude_entrypoint() {
                env.insert("CLAUDE_CODE_ENTRYPOINT".into(), "natsu".into());
            }
        }
        Kind::Codex => {
            env.insert("CODEX_HOME".into(), home_str);
        }
        _ => {}
    }
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn sample_session(provider: &str, cwd: &str, provider_id: Option<&str>) -> Session {
        Session {
            id: 7,
            title: "Fix auth flow".into(),
            provider: provider.into(),
            cwd: cwd.into(),
            provider_id: provider_id.map(str::to_owned),
            has_messages: provider_id.is_some(),
            updated_at: 0,
            archived: false,
            pinned: false,
            work_item: None,
        }
    }

    #[test]
    fn builds_claude_resume_command_with_custom_account_env() {
        let session = sample_session("claude", "/work/app", Some("sess_1234-abcd"));
        let profile = Profile::new("work", Path::new("/data/natsu"));
        let launch = resolve_terminal_handoff_with(&session, &profile, |kind| {
            assert_eq!(kind, Kind::Claude);
            Some(PathBuf::from("/usr/local/bin/claude"))
        })
        .unwrap();

        assert_eq!(launch.kind, Kind::Claude);
        assert_eq!(launch.program, PathBuf::from("/usr/local/bin/claude"));
        assert_eq!(launch.args, vec!["--resume", "sess_1234-abcd"]);
        assert_eq!(launch.provider_id, "sess_1234-abcd");
        let expected_home = PathBuf::from("/data/natsu")
            .join("provider-accounts")
            .join("claude")
            .join("work")
            .to_string_lossy()
            .into_owned();
        assert_eq!(launch.env.get("CLAUDE_CONFIG_DIR"), Some(&expected_home));
        assert_eq!(
            launch.env.get("CLAUDE_SECURESTORAGE_CONFIG_DIR"),
            Some(&expected_home)
        );
    }

    #[test]
    fn builds_codex_resume_command_with_custom_account_env() {
        let session = sample_session("codex", "/work/app", Some("0195c1b2-7b5e-7a10-a001"));
        let profile = Profile::new("personal", Path::new("/data/natsu"));
        let launch = resolve_terminal_handoff_with(&session, &profile, |kind| {
            assert_eq!(kind, Kind::Codex);
            Some(PathBuf::from("/opt/homebrew/bin/codex"))
        })
        .unwrap();

        assert_eq!(launch.kind, Kind::Codex);
        assert_eq!(launch.program, PathBuf::from("/opt/homebrew/bin/codex"));
        assert_eq!(
            launch.args,
            vec!["resume", "--no-daemon", "0195c1b2-7b5e-7a10-a001"]
        );
        assert_eq!(launch.provider_id, "0195c1b2-7b5e-7a10-a001");
        let expected_home = PathBuf::from("/data/natsu")
            .join("provider-accounts")
            .join("codex")
            .join("personal")
            .to_string_lossy()
            .into_owned();
        assert_eq!(launch.env.get("CODEX_HOME"), Some(&expected_home));
        assert!(!launch.env.contains_key("CLAUDE_CONFIG_DIR"));
    }

    #[test]
    fn default_account_profile_populates_provider_home_env() {
        let session = sample_session("codex", "/work/app", Some("thr_abc123"));
        let profile = Profile::default();
        let expected_home = profile
            .home(Kind::Codex)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let launch = resolve_terminal_handoff_with(&session, &profile, |_| {
            Some(PathBuf::from("/usr/bin/codex"))
        })
        .unwrap();
        assert_eq!(launch.env.get("CODEX_HOME"), Some(&expected_home));
    }

    #[test]
    fn rejects_remote_sessions_missing_ids_and_unsupported_providers() {
        let remote = sample_session("claude", "remote://host/work/app", Some("abc-123"));
        assert_eq!(
            check_terminal_handoff_eligibility(&remote),
            Err(TerminalHandoffUnavailable::RemoteSession)
        );

        let empty = sample_session("claude", "/work/app", None);
        assert_eq!(
            check_terminal_handoff_eligibility(&empty),
            Err(TerminalHandoffUnavailable::MissingProviderSession)
        );

        let blank = sample_session("codex", "/work/app", Some("   "));
        assert_eq!(
            check_terminal_handoff_eligibility(&blank),
            Err(TerminalHandoffUnavailable::MissingProviderSession)
        );

        let unsupported = sample_session("opencode", "/work/app", Some("abc-123"));
        assert_eq!(
            check_terminal_handoff_eligibility(&unsupported),
            Err(TerminalHandoffUnavailable::UnsupportedProvider(
                "opencode".into()
            ))
        );
    }

    #[test]
    fn rejects_shell_metacharacters_and_flag_like_provider_ids() {
        for bad in [
            "-e",
            "--dangerously-skip-permissions",
            "abc; rm -rf /",
            "abc && whoami",
            "../secret",
            "id with spaces",
            &"a".repeat(129),
        ] {
            let session = sample_session("claude", "/work/app", Some(bad));
            assert_eq!(
                check_terminal_handoff_eligibility(&session),
                Err(TerminalHandoffUnavailable::InvalidProviderId),
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn reports_missing_binary_without_falling_back() {
        let session = sample_session("claude", "/work/app", Some("valid_id"));
        let profile = Profile::default();
        assert_eq!(
            resolve_terminal_handoff_with(&session, &profile, |_| None),
            Err(TerminalHandoffUnavailable::BinaryNotFound(Kind::Claude))
        );
    }
}
