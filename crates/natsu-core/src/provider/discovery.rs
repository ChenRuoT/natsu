//! Some unrelated programs also install `pi`, `omp`, `fx` or `grok`. As in the
//! legacy binary resolver, verify their CLI contract before marking them installed.
//!
//! Verdicts are cached per path and modification time, so an unrelated `fx`
//! is not asked for `--help` on every scan; an update changes its mtime. Only
//! a definitive answer (help text that does or does not match) is kept until
//! then; a `--help` that timed out or printed nothing (a slow cold start, a
//! transient crash) is only trusted for [`INCONCLUSIVE_TTL`]. A force refresh
//! or invalidation forgets every rejection.
use super::*;
use std::sync::{atomic::AtomicU64, OnceLock};
use std::time::SystemTime;
/// How long a timed-out or empty `--help` keeps a binary unrecognised.
const INCONCLUSIVE_TTL: Duration = Duration::from_secs(30);
#[derive(Clone, Debug, PartialEq, Eq)]
enum Verdict {
    /// The CLI matched the provider's contract (and minimum version, if checked).
    Valid,
    /// The CLI was an older incompatible version (e.g. `dsh < 0.2.1`), with the
    /// raw detected version string when available.
    Outdated(Option<String>),
    /// The help/version text was printed and did not match: a different program.
    Invalid,
    /// Probe timed out or printed nothing; rejected for a short while only.
    Inconclusive(Instant),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CheckOutcome {
    Valid,
    Outdated(Option<String>),
    Invalid,
}

/// Classifies a `--help` / `--version` result (`None` = timed out).
fn verdict_for(kind: Kind, text: Option<&str>, now: Instant) -> Verdict {
    match text {
        Some(text) if text.trim().is_empty() => Verdict::Inconclusive(now),
        Some(text) if kind == Kind::Dsh => {
            let trimmed = text.trim();
            if let Some(version) = super::dsh::parse_version(trimmed) {
                if super::dsh::version_supported(version) {
                    Verdict::Valid
                } else {
                    let first_line = trimmed.lines().next().unwrap_or(trimmed).trim();
                    Verdict::Outdated(Some(first_line.to_owned()))
                }
            } else if super::dsh::is_missing_acp_profile(trimmed) {
                Verdict::Outdated(None)
            } else {
                Verdict::Invalid
            }
        }
        Some(text) if help_matches(kind, &text.to_lowercase()) => Verdict::Valid,
        Some(_) => Verdict::Invalid,
        None => Verdict::Inconclusive(now),
    }
}
/// (kind, path) -> (modification time, verdict).
type IdentityCache = HashMap<(Kind, PathBuf), (Option<SystemTime>, Verdict)>;
static SUBPROCESSES: AtomicU64 = AtomicU64::new(0);
fn identity_cache() -> &'static Mutex<IdentityCache> {
    static CACHE: OnceLock<Mutex<IdentityCache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}
/// `--help` identity checks spawned by this process.
pub(super) fn identity_subprocesses() -> u64 {
    SUBPROCESSES.load(Ordering::Relaxed)
}
/// Forgets rejected and timed-out binaries for one kind (or all), so they are
/// checked again.
pub(super) fn clear_negative_cache(kind: Option<Kind>) {
    identity_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(cached, _), (_, verdict)| {
            *verdict == Verdict::Valid || kind.is_some_and(|kind| kind != *cached)
        });
}
fn cached_identity(kind: Kind, path: &Path, modified: Option<SystemTime>) -> Option<CheckOutcome> {
    let cache = identity_cache().lock().unwrap_or_else(|e| e.into_inner());
    let (at, verdict) = cache.get(&(kind, path.to_path_buf()))?;
    if *at != modified {
        return None;
    }
    match verdict {
        Verdict::Valid => Some(CheckOutcome::Valid),
        Verdict::Outdated(version) => Some(CheckOutcome::Outdated(version.clone())),
        Verdict::Invalid => Some(CheckOutcome::Invalid),
        Verdict::Inconclusive(when) => {
            (when.elapsed() < INCONCLUSIVE_TTL).then_some(CheckOutcome::Invalid)
        }
    }
}
pub(super) fn is_cached_valid(kind: Kind, path: &Path) -> bool {
    let modified = path.metadata().ok().and_then(|m| m.modified().ok());
    cached_identity(kind, path, modified) == Some(CheckOutcome::Valid)
}
pub(super) fn remember_valid(kind: Kind, path: &Path) {
    let modified = path.metadata().ok().and_then(|m| m.modified().ok());
    remember_identity(kind, path, modified, Verdict::Valid);
}
fn remember_identity(kind: Kind, path: &Path, modified: Option<SystemTime>, verdict: Verdict) {
    identity_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert((kind, path.to_path_buf()), (modified, verdict));
}
fn stem_is(path: &Path, name: &str) -> bool {
    path.file_stem().is_some_and(|stem| {
        let stem = stem.to_string_lossy();
        if cfg!(windows) {
            stem.eq_ignore_ascii_case(name)
        } else {
            stem == name
        }
    })
}
/// Pi's npm shim names its package, so it is recognised without running
/// `--help` (which takes several seconds on a cold Node start), as in the
/// Tauri resolver.
fn is_pi_coding_agent(path: &Path) -> bool {
    if stem_is(path, "pi-coding-agent") {
        return true;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file.take(64 * 1024).read_to_end(&mut bytes).is_err() {
        return false;
    }
    mentions_pi_coding_agent(&String::from_utf8_lossy(&bytes))
}
fn mentions_pi_coding_agent(text: &str) -> bool {
    text.contains("pi-coding-agent")
        || text.contains("@earendil-works/pi")
        || text.contains("@mariozechner/pi-coding-agent")
        || text.contains("PI_CODING_AGENT")
}
/// Grok Build 2.x links `~/.local/bin/cursor-agent` (and `agent`) to its own
/// `~/.grok/downloads/agent-host-<version>-<platform>`. `resolved` is what a
/// command finally points to; `$GROK_HOME` may move the folder, not the name.
fn is_grok_build(resolved: &Path) -> bool {
    resolved.components().any(|p| p.as_os_str() == ".grok")
        || resolved
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("agent-host"))
}
#[cfg(test)]
pub(super) fn matches(kind: Kind, path: &Path) -> bool {
    check(kind, path) == CheckOutcome::Valid
}
pub(super) fn check(kind: Kind, path: &Path) -> CheckOutcome {
    if kind == Kind::Cursor {
        // Grok Build is listed as itself, never a second time under the name
        // of the CLI it replaced.
        if is_grok_build(path) || path.canonicalize().is_ok_and(|p| is_grok_build(&p)) {
            return CheckOutcome::Invalid;
        }
        if path.file_stem().is_some_and(|name| name == "agent") {
            // Inspect only one symlink hop, as in the Tauri resolver. Never
            // mistake Grok's unrelated `agent` shim for Cursor.
            return if std::fs::read_link(path).ok().is_some_and(|target| {
                target
                    .to_string_lossy()
                    .to_lowercase()
                    .contains("cursor-agent")
            }) {
                CheckOutcome::Valid
            } else {
                CheckOutcome::Invalid
            };
        }
    }
    if !matches!(
        kind,
        Kind::Pi | Kind::Omp | Kind::Fx | Kind::Grok | Kind::Dsh
    ) {
        return CheckOutcome::Valid;
    }
    let modified = path.metadata().ok().and_then(|m| m.modified().ok());
    if let Some(outcome) = cached_identity(kind, path, modified) {
        return outcome;
    }
    if kind == Kind::Pi && is_pi_coding_agent(path) {
        remember_identity(kind, path, modified, Verdict::Valid);
        return CheckOutcome::Valid;
    }
    SUBPROCESSES.fetch_add(1, Ordering::Relaxed);
    let mut command = Command::new(path);
    let probe_arg = if kind == Kind::Dsh {
        "--version"
    } else {
        "--help"
    };
    command
        .arg(probe_arg)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    super::child_environment(&mut command, &Default::default());
    process::isolate(&mut command);
    // A binary that cannot start is not cached: the next scan tries again.
    let Ok(mut child) = process::spawn(&mut command) else {
        return CheckOutcome::Invalid;
    };
    let _registration = process::register(child.id());
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.take(64 * 1024).read_to_string(&mut text);
        let _ = tx.send(text);
    });
    let timeout = if kind == Kind::Dsh {
        Duration::from_secs(5)
    } else {
        Duration::from_secs(3)
    };
    let text = rx.recv_timeout(timeout).ok();
    process::terminate(&mut child);
    drop(rx);
    let _ = reader.join();
    let verdict = verdict_for(kind, text.as_deref(), Instant::now());
    let outcome = match &verdict {
        Verdict::Valid => CheckOutcome::Valid,
        Verdict::Outdated(version) => CheckOutcome::Outdated(version.clone()),
        Verdict::Invalid | Verdict::Inconclusive(_) => CheckOutcome::Invalid,
    };
    remember_identity(kind, path, modified, verdict);
    outcome
}
fn help_matches(kind: Kind, text: &str) -> bool {
    match kind {
        Kind::Pi | Kind::Omp => text.contains("--mode") && text.contains("rpc"),
        Kind::Fx => {
            text.contains("acp") && (text.contains("fx.sh") || text.contains("coding agent"))
        }
        Kind::Grok => text.contains("agent") && (text.contains("x.ai") || text.contains("grok")),
        _ => true,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grok_build_is_told_from_the_legacy_cursor_agent() {
        for path in [
            "/home/ada/.grok/bin/agent",
            "/home/ada/.grok/downloads/agent-host-0.1.7567-linux-x86_64",
            "/opt/grok-home/downloads/agent-host-0.1.7567-linux-x86_64",
        ] {
            assert!(is_grok_build(Path::new(path)), "{path}");
        }
        for path in [
            "/home/ada/.local/bin/cursor-agent",
            "/home/ada/.local/share/cursor-agent/versions/2026.12.23-045d656/cursor-agent",
        ] {
            assert!(!is_grok_build(Path::new(path)), "{path}");
        }
    }
    #[cfg(unix)]
    #[test]
    fn a_cursor_agent_link_to_grok_build_is_not_the_legacy_cli() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let build = dir.path().join("agent-host-0.1.7567-linux-x86_64");
        let legacy = dir.path().join("versions-cursor-agent");
        std::fs::write(&build, "").unwrap();
        std::fs::write(&legacy, "").unwrap();
        // As the installer does it: cursor-agent -> agent-host -> the build.
        symlink(&build, dir.path().join("agent-host")).unwrap();
        let command = dir.path().join("cursor-agent");
        symlink("agent-host", &command).unwrap();
        assert!(!matches(Kind::Cursor, &command));
        std::fs::remove_file(&command).unwrap();
        symlink(&legacy, &command).unwrap();
        assert!(matches(Kind::Cursor, &command));
    }
    #[test]
    fn rejects_unrelated_binaries_with_the_same_name() {
        assert!(!help_matches(
            Kind::Fx,
            "fx: command-line json processing tool"
        ));
        assert!(help_matches(
            Kind::Fx,
            "fx: coding agent. acp stdio. https://fx.sh"
        ));
        assert!(!help_matches(
            Kind::Pi,
            "pi: print digits of pi --precision"
        ));
        assert!(help_matches(Kind::Pi, "pi --mode rpc"));
        assert!(help_matches(Kind::Grok, "grok build: x.ai agent stdio"));
    }
    #[test]
    fn identity_cache_keeps_both_answers_until_the_binary_changes() {
        let fx = Path::new("identity-cache-test/fx");
        let pi = Path::new("identity-cache-test/pi");
        let then = Some(SystemTime::UNIX_EPOCH);
        let later = then.map(|t| t + Duration::from_secs(1));
        remember_identity(Kind::Fx, fx, then, Verdict::Invalid);
        remember_identity(Kind::Pi, pi, then, Verdict::Valid);
        assert_eq!(
            cached_identity(Kind::Fx, fx, then),
            Some(CheckOutcome::Invalid)
        );
        assert_eq!(
            cached_identity(Kind::Pi, pi, then),
            Some(CheckOutcome::Valid)
        );
        assert_eq!(cached_identity(Kind::Fx, fx, later), None, "updated binary");
        assert_eq!(cached_identity(Kind::Grok, fx, then), None, "other kind");
        clear_negative_cache(Some(Kind::Pi));
        assert_eq!(
            cached_identity(Kind::Fx, fx, then),
            Some(CheckOutcome::Invalid)
        );
        clear_negative_cache(Some(Kind::Fx));
        assert_eq!(cached_identity(Kind::Fx, fx, then), None);
        remember_identity(Kind::Fx, fx, then, Verdict::Invalid);
        clear_negative_cache(None);
        assert_eq!(cached_identity(Kind::Fx, fx, then), None);
        assert_eq!(
            cached_identity(Kind::Pi, pi, then),
            Some(CheckOutcome::Valid)
        );
    }
    #[test]
    fn a_timed_out_help_is_retried_after_a_short_while() {
        let omp = Path::new("identity-timeout-test/omp");
        let then = Some(SystemTime::UNIX_EPOCH);
        remember_identity(Kind::Omp, omp, then, Verdict::Inconclusive(Instant::now()));
        assert_eq!(
            cached_identity(Kind::Omp, omp, then),
            Some(CheckOutcome::Invalid)
        );
        let expired = Instant::now().checked_sub(INCONCLUSIVE_TTL).unwrap();
        remember_identity(Kind::Omp, omp, then, Verdict::Inconclusive(expired));
        assert_eq!(cached_identity(Kind::Omp, omp, then), None);
        remember_identity(Kind::Omp, omp, then, Verdict::Inconclusive(Instant::now()));
        clear_negative_cache(Some(Kind::Omp));
        assert_eq!(cached_identity(Kind::Omp, omp, then), None);
    }
    #[test]
    fn empty_help_output_is_inconclusive_not_a_permanent_rejection() {
        let now = Instant::now();
        // A transient crash prints nothing: only a short rejection.
        for empty in ["", "  \r\n\t"] {
            assert_eq!(
                verdict_for(Kind::Grok, Some(empty), now),
                Verdict::Inconclusive(now)
            );
        }
        assert_eq!(
            verdict_for(Kind::Grok, None, now),
            Verdict::Inconclusive(now)
        );
        assert_eq!(
            verdict_for(Kind::Grok, Some("grep: search files"), now),
            Verdict::Invalid
        );
        assert_eq!(
            verdict_for(Kind::Grok, Some("Grok build: X.AI agent"), now),
            Verdict::Valid
        );
        let grok = Path::new("identity-empty-test/grok");
        let then = Some(SystemTime::UNIX_EPOCH);
        remember_identity(
            Kind::Grok,
            grok,
            then,
            verdict_for(Kind::Grok, Some(""), now),
        );
        assert_eq!(
            cached_identity(Kind::Grok, grok, then),
            Some(CheckOutcome::Invalid)
        );
        let expired = now.checked_sub(INCONCLUSIVE_TTL).unwrap();
        remember_identity(
            Kind::Grok,
            grok,
            then,
            verdict_for(Kind::Grok, Some(""), expired),
        );
        assert_eq!(cached_identity(Kind::Grok, grok, then), None, "retried");
        remember_identity(
            Kind::Grok,
            grok,
            then,
            verdict_for(Kind::Grok, Some(""), now),
        );
        clear_negative_cache(Some(Kind::Grok));
        assert_eq!(cached_identity(Kind::Grok, grok, then), None);
    }
    #[test]
    fn dsh_verdict_checks_minimum_version_and_treats_timeouts_as_inconclusive() {
        let now = Instant::now();
        assert_eq!(
            verdict_for(Kind::Dsh, Some("0.1.0-rc.6\n"), now),
            Verdict::Outdated(Some("0.1.0-rc.6".into()))
        );
        assert_eq!(
            verdict_for(Kind::Dsh, Some("0.2.1-rc.1\n"), now),
            Verdict::Valid
        );
        assert_eq!(
            verdict_for(Kind::Dsh, Some("dsh 0.2.2\n"), now),
            Verdict::Valid
        );
        assert_eq!(
            verdict_for(
                Kind::Dsh,
                Some("Error: dsh: profile \"acp\" does not exist"),
                now
            ),
            Verdict::Outdated(None)
        );
        assert_eq!(
            verdict_for(Kind::Dsh, Some("Distributed Shell version 0.25.10"), now),
            Verdict::Invalid
        );
        assert_eq!(
            verdict_for(Kind::Dsh, None, now),
            Verdict::Inconclusive(now)
        );
        assert_eq!(
            verdict_for(Kind::Dsh, Some("  \n"), now),
            Verdict::Inconclusive(now)
        );
    }
    #[test]
    fn pi_npm_shims_are_recognised_without_running_them() {
        let dir = std::env::temp_dir().join(format!("natsu-pi-shim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shim = dir.join("pi.cmd");
        std::fs::write(
            &shim,
            "@ECHO off\r\n\"%_prog%\" \"%dp0%\\node_modules\\@earendil-works\\pi-coding-agent\\dist\\cli.js\" %*\r\n",
        )
        .unwrap();
        let unrelated = dir.join("pi");
        std::fs::write(&unrelated, "#!/bin/sh\necho 3.14159\n").unwrap();
        let alias = dir.join(if cfg!(windows) {
            "PI-Coding-Agent.cmd"
        } else {
            "pi-coding-agent"
        });
        std::fs::write(&alias, "").unwrap();
        assert!(is_pi_coding_agent(&shim));
        assert!(is_pi_coding_agent(&alias));
        assert!(!is_pi_coding_agent(&unrelated));
        assert!(!is_pi_coding_agent(&dir.join("missing")));
        assert!(matches(Kind::Pi, &shim));
        assert!(mentions_pi_coding_agent(
            "require('@mariozechner/pi-coding-agent')"
        ));
        assert!(mentions_pi_coding_agent("PI_CODING_AGENT=1"));
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn candidate_keys_fold_windows_case_and_separators() {
        let a = candidate_key(Path::new("C:/Users/x/AppData/Roaming/npm/pi.cmd"));
        let b = candidate_key(Path::new("c:\\users\\X\\appdata\\roaming\\npm\\PI.cmd"));
        assert_eq!(a == b, cfg!(windows));
        assert_eq!(
            candidate_key(Path::new("/usr/bin/pi")),
            candidate_key(Path::new("/usr/bin/pi"))
        );
    }
}
