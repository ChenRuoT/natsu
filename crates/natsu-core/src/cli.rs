//! Bounded CLI invocations for Settings management. Call only from workers.
use crate::provider::Kind;
use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{OnceLock, RwLock},
    time::{Duration, Instant},
};
fn paths() -> &'static RwLock<HashMap<String, String>> {
    static PATHS: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
    PATHS.get_or_init(Default::default)
}
fn effective_path(map: &HashMap<String, String>, kind: Kind) -> Option<&str> {
    map.get(kind.id())
        .map(String::as_str)
        .filter(|p| !p.trim().is_empty())
}
pub fn initialize(overrides: &HashMap<String, String>) {
    let changed: Vec<Kind> = {
        let mut guard = paths().write().unwrap_or_else(|e| e.into_inner());
        let changed: Vec<Kind> = Kind::ALL
            .into_iter()
            .filter(|&kind| effective_path(&guard, kind) != effective_path(overrides, kind))
            .collect();
        if !changed.is_empty() {
            *guard = overrides.clone();
        }
        changed
    };
    for kind in changed {
        crate::catalog::invalidate_all(kind);
        crate::provider::invalidate_availability(Some(kind));
    }
}
pub fn configured(kind: Kind) -> Option<PathBuf> {
    paths()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(kind.id())
        .filter(|p| !p.trim().is_empty())
        .map(PathBuf::from)
}
pub fn output(
    binary: &Path,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
) -> Result<String, String> {
    capture_output(binary, args, cwd, timeout).map(|(stdout, _)| stdout)
}

pub(crate) fn capture_output(
    binary: &Path,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
) -> Result<(String, String), String> {
    let mut command = Command::new(binary);
    crate::scm::shell::apply_gui_env(&mut command);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::process::isolate(&mut command);
    let mut child = crate::process::spawn(&mut command).map_err(|e| e.to_string())?;
    let _registration = crate::process::register(child.id());
    let read = |mut pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut result = Vec::new();
            let mut chunk = [0; 4096];
            while let Ok(n) = pipe.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                result.extend_from_slice(&chunk[..n]);
                if result.len() > 65536 {
                    result.drain(..result.len() - 65536);
                }
            }
            String::from_utf8_lossy(&result).trim().to_owned()
        })
    };
    let stdout = read(Box::new(child.stdout.take().unwrap()));
    let stderr = read(Box::new(child.stderr.take().unwrap()));
    let deadline = Instant::now() + timeout;
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Err(e) => break Err(e.to_string()),
            Ok(None) if Instant::now() >= deadline => break Err("CLI command timed out".into()),
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
        }
    };
    crate::process::terminate(&mut child);
    let out = stdout.join().unwrap_or_default();
    let err = stderr.join().unwrap_or_default();
    if result?.success() {
        Ok((out, err))
    } else {
        Err(format!("{err} {out}").trim().to_owned())
    }
}
#[derive(Clone, Debug)]
pub struct Inspection {
    pub path: PathBuf,
    pub version: String,
}
pub(crate) fn require_antigravity_acp(binary: &Path, cwd: &Path) -> Result<(), String> {
    if binary
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().starts_with("agy_acp_server"))
    {
        return Err(
            "Set the Antigravity binary path to the official `agy` CLI or clear the override."
                .into(),
        );
    }
    let args = ["acp".into(), "--help".into()];
    if capture_output(binary, &args, cwd, Duration::from_secs(5)).is_ok_and(|(stdout, stderr)| {
        let help = (stdout + &stderr).to_ascii_lowercase();
        help.contains(" acp [flags]") && help.contains("stdio")
    }) {
        return Ok(());
    }
    Err("Update the Antigravity CLI to a version that supports `agy acp`.".into())
}

pub fn inspect(kind: Kind, path: Option<&str>) -> Result<Inspection, String> {
    if kind == Kind::Dsh {
        crate::provider::dsh::clear_versions();
        let path = match path {
            Some(p) if !p.trim().is_empty() => PathBuf::from(p),
            Some(_) => crate::provider::resolve_auto_detailed(kind)
                .map_err(|e| e.unwrap_or_else(|| kind.unavailable_hint()))?,
            None => crate::provider::resolve_for_launch(kind)?,
        };
        let version = crate::provider::dsh::require_version(&path)?;
        return Ok(Inspection { path, version });
    }
    let path = match path.filter(|s| !s.trim().is_empty()) {
        Some(p) => {
            let p = PathBuf::from(p);
            if !p.is_absolute() {
                return Err("Enter an absolute path to the CLI executable.".into());
            }
            p
        }
        None => crate::provider::resolve_auto(kind).ok_or("CLI could not be resolved")?,
    };
    if !path.is_file() {
        return Err("CLI executable does not exist.".into());
    }
    let cwd = crate::scm::shell::dirs_home()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    if kind == Kind::Antigravity {
        require_antigravity_acp(&path, &cwd)?;
    }
    let version = output(&path, &["--version".into()], &cwd, Duration::from_secs(10))?;
    if kind == Kind::Codex
        && !regex::Regex::new(r"^codex-cli\s+\d+\.\d+\.\d+")
            .unwrap()
            .is_match(&version)
    {
        return Err("Codex CLI returned an invalid version.".into());
    }
    if kind == Kind::OpenCode {
        let v = regex::Regex::new(r"(?:^|\s)v?(\d+)\.(\d+)\.(\d+)").unwrap();
        let c = v
            .captures(&version)
            .ok_or("OpenCode CLI returned an invalid version.")?;
        let major = c[1].parse::<u32>().unwrap_or(0);
        let minor = c[2].parse::<u32>().unwrap_or(0);
        let patch = c[3].parse::<u32>().unwrap_or(0);
        if (major, minor, patch) < (1, 14, 19) {
            return Err(format!(
                "OpenCode v{major}.{minor}.{patch} is too old. Upgrade to v1.14.19 or newer."
            ));
        }
    }
    Ok(Inspection { path, version })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    fn test_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(Default::default)
    }

    struct PathReset {
        previous: HashMap<String, String>,
        _guard: MutexGuard<'static, ()>,
    }

    impl PathReset {
        fn new() -> Self {
            let guard = test_lock().lock().unwrap_or_else(|e| e.into_inner());
            let previous = paths().read().unwrap_or_else(|e| e.into_inner()).clone();
            paths().write().unwrap_or_else(|e| e.into_inner()).clear();
            Self {
                previous,
                _guard: guard,
            }
        }
    }

    impl Drop for PathReset {
        fn drop(&mut self) {
            *paths().write().unwrap_or_else(|e| e.into_inner()) = self.previous.clone();
        }
    }

    #[cfg(unix)]
    #[test]
    fn validates_executable_and_provider_version_before_saving() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("CLI with spaces");
        std::fs::write(&path, "#!/bin/sh\nprintf 'codex-cli 1.2.3\\n'\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            inspect(Kind::Codex, path.to_str()).unwrap().version,
            "codex-cli 1.2.3"
        );
        assert!(inspect(Kind::Codex, Some("relative/path"))
            .unwrap_err()
            .contains("absolute"));
        std::fs::write(&path, "#!/bin/sh\nprintf '1.10.3\\n'\n").unwrap();
        assert!(inspect(Kind::OpenCode, path.to_str())
            .unwrap_err()
            .contains("1.14.19"));
        assert!(inspect(Kind::Codex, path.to_str())
            .unwrap_err()
            .contains("invalid version"));

        std::fs::write(&path, "#!/bin/sh\nprintf '0.1.0-rc.6\\n'\n").unwrap();
        let dsh_old = inspect(Kind::Dsh, path.to_str()).unwrap_err();
        assert!(dsh_old.contains("0.1.0-rc.6"), "{dsh_old}");
        assert!(dsh_old.contains("0.2.1"), "{dsh_old}");
        assert!(
            dsh_old.contains("npm install -g @deepseek-ai/dsh@latest"),
            "{dsh_old}"
        );
        let prelaunch_err = crate::provider::dsh::require_version(&path).unwrap_err();
        assert!(prelaunch_err.contains("0.1.0-rc.6"), "{prelaunch_err}");
        assert!(prelaunch_err.contains("0.2.1"), "{prelaunch_err}");

        std::fs::write(&path, "#!/bin/sh\nprintf '0.2.1\\n'\n").unwrap();
        assert_eq!(inspect(Kind::Dsh, path.to_str()).unwrap().version, "0.2.1");
        assert!(crate::provider::dsh::require_version(&path).is_ok());
    }

    #[test]
    fn dsh_manual_path_never_falls_back() {
        let _reset = PathReset::new();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chosen dsh.cmd");
        let chosen = path.to_str().unwrap();
        initialize(&HashMap::from([("dsh".into(), chosen.into())]));
        let check = || {
            assert!(crate::provider::resolve(Kind::Dsh).is_none());
            for error in [
                inspect(Kind::Dsh, Some(chosen)).unwrap_err(),
                inspect(Kind::Dsh, None).unwrap_err(),
                crate::provider::resolve_for_launch(Kind::Dsh).unwrap_err(),
                crate::provider::catalog_for(Kind::Dsh, Default::default()).unwrap_err(),
            ] {
                assert!(error.contains(chosen) && error.contains("0.2.1"), "{error}");
            }
        };
        check();
        for (output, status) in [("0.1.0", 0), ("Node.js v22.0.0", 0), ("", 0), ("0.3.0", 1)] {
            #[cfg(windows)]
            std::fs::write(
                &path,
                format!("@echo off\r\necho({output}\r\nexit /b {status}\r\n"),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::write(
                    &path,
                    format!("#!/bin/sh\necho '{output}'\nexit {status}\n"),
                )
                .unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            check();
        }
    }

    #[test]
    fn initialize_hot_reloads_clears_and_ignores_blank_paths() {
        let _reset = PathReset::new();
        assert_eq!(configured(Kind::Codex), None);

        let first = HashMap::from([(Kind::Codex.id().to_owned(), "/first/codex".to_owned())]);
        initialize(&first);
        assert_eq!(configured(Kind::Codex), Some(PathBuf::from("/first/codex")));

        let second = HashMap::from([
            (Kind::Codex.id().to_owned(), "/second/codex".to_owned()),
            (Kind::Claude.id().to_owned(), "   \t ".to_owned()),
        ]);
        initialize(&second);
        assert_eq!(
            configured(Kind::Codex),
            Some(PathBuf::from("/second/codex"))
        );
        assert_eq!(configured(Kind::Claude), None);

        initialize(&HashMap::new());
        assert_eq!(configured(Kind::Codex), None);
    }

    #[test]
    fn initialize_invalidates_availability_only_for_changed_providers() {
        let _reset = PathReset::new();

        let initial = HashMap::from([(Kind::Codex.id().to_owned(), "/v1/codex".to_owned())]);
        initialize(&initial);
        crate::provider::record_availability([(Kind::Codex, true), (Kind::Claude, true)]);
        let before = crate::provider::cached_availability().unwrap();
        assert_eq!(before.known(Kind::Codex), Some(true));
        assert_eq!(before.known(Kind::Claude), Some(true));
        let epoch_before = before.epoch();
        let version = |kind| crate::catalog::cached_for(kind, &Default::default()).version;
        let codex = version(Kind::Codex);
        let claude = version(Kind::Claude);

        // Identical effective paths (including whitespace-only entries) must not invalidate.
        let same_effective = HashMap::from([
            (Kind::Codex.id().to_owned(), "/v1/codex".to_owned()),
            (Kind::Claude.id().to_owned(), "   ".to_owned()),
        ]);
        initialize(&same_effective);
        assert_eq!(version(Kind::Codex), codex);
        let unchanged = crate::provider::cached_availability().unwrap();
        assert_eq!(unchanged.known(Kind::Codex), Some(true));
        assert_eq!(unchanged.known(Kind::Claude), Some(true));
        assert_eq!(unchanged.epoch(), epoch_before);

        // Changing Codex invalidates only Codex, leaving Claude cached.
        let updated = HashMap::from([(Kind::Codex.id().to_owned(), "/v2/codex".to_owned())]);
        initialize(&updated);
        let changed = version(Kind::Codex);
        assert_ne!(changed, codex);
        let after_update = crate::provider::cached_availability().unwrap();
        assert_eq!(after_update.known(Kind::Codex), None);
        assert_eq!(after_update.known(Kind::Claude), Some(true));
        assert!(after_update.epoch() > epoch_before);

        // Clearing Codex back to auto-detection invalidates only Codex.
        crate::provider::record_availability([(Kind::Codex, true)]);
        assert_eq!(
            crate::provider::cached_availability()
                .unwrap()
                .known(Kind::Codex),
            Some(true)
        );
        initialize(&HashMap::new());
        assert_eq!(configured(Kind::Codex), None);
        assert_ne!(version(Kind::Codex), changed);
        assert_eq!(version(Kind::Claude), claude);
        let after_clear = crate::provider::cached_availability().unwrap();
        assert_eq!(after_clear.known(Kind::Codex), None);
        assert_eq!(after_clear.known(Kind::Claude), Some(true));
    }
}
