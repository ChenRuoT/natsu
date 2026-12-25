//! GUI-launch environment for git and gh, ported from src-tauri harness.rs.
#[cfg(not(windows))]
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(not(windows))]
use std::sync::Mutex;
#[cfg(not(windows))]
use std::{process::Stdio, sync::mpsc, time::Duration};

#[cfg(not(windows))]
const LOGIN_SHELL_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(not(windows))]
static LOGIN_SHELL_ENV: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

pub(crate) fn dirs_home() -> Option<String> {
    #[cfg(windows)]
    let keys = ["USERPROFILE", "HOME"];
    #[cfg(not(windows))]
    let keys = ["HOME", "USERPROFILE"];
    for key in keys {
        if let Some(home) = std::env::var_os(key) {
            let home = home.to_string_lossy().into_owned();
            if !home.is_empty() {
                return Some(home);
            }
        }
    }
    match (std::env::var("HOMEDRIVE"), std::env::var("HOMEPATH")) {
        (Ok(drive), Ok(path)) if !drive.is_empty() && !path.is_empty() => {
            Some(format!("{drive}{path}"))
        }
        _ => passwd_identity().map(|id| id.home),
    }
}

pub(crate) fn expand_home(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path.to_path_buf();
    };
    if text == "~" {
        return dirs_home()
            .map(PathBuf::from)
            .unwrap_or_else(|| path.to_path_buf());
    }
    let rest = text.strip_prefix("~/").or_else(|| {
        if cfg!(windows) {
            text.strip_prefix("~\\")
        } else {
            None
        }
    });
    if let Some(rest) = rest {
        if let Some(home) = dirs_home() {
            return PathBuf::from(home).join(rest);
        }
    }
    path.to_path_buf()
}

pub(crate) fn path_to_js(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    }
}

struct PasswdIdentity {
    home: String,
    user: String,
    shell: String,
}

fn passwd_identity() -> Option<PasswdIdentity> {
    #[cfg(unix)]
    {
        let uid = unsafe { libc::getuid() };
        let mut buf = vec![0u8; 4096];
        let mut pwd = unsafe { std::mem::zeroed::<libc::passwd>() };
        let mut result = std::ptr::null_mut::<libc::passwd>();
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                &mut pwd,
                buf.as_mut_ptr() as *mut libc::c_char,
                buf.len(),
                &mut result,
            )
        };
        if rc != 0 || result.is_null() {
            return None;
        }
        unsafe {
            let user = std::ffi::CStr::from_ptr(pwd.pw_name)
                .to_string_lossy()
                .into_owned();
            let home = std::ffi::CStr::from_ptr(pwd.pw_dir)
                .to_string_lossy()
                .into_owned();
            let shell = std::ffi::CStr::from_ptr(pwd.pw_shell)
                .to_string_lossy()
                .into_owned();
            if user.is_empty() || home.is_empty() {
                return None;
            }
            Some(PasswdIdentity { home, user, shell })
        }
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Resolve `name` the way a terminal would, then fall back to common install
/// dirs. Finder-launched apps inherit launchd's bare PATH.
pub(crate) fn resolve_gui_binary(name: &str) -> Option<PathBuf> {
    which_in_path(&gui_search_path(), name)
}

pub(crate) fn forget_login_path() {
    #[cfg(not(windows))]
    if let Ok(mut cache) = LOGIN_SHELL_ENV.lock() {
        *cache = None;
    }
}

pub(crate) fn gui_search_path() -> String {
    // On Windows our inherited PATH leads: it is what the launching terminal
    // or Explorer really runs (an fnm or nvm shell's node included). The
    // registry's PATH follows and adds only what was installed since we
    // started.
    #[cfg(windows)]
    {
        gui_search_path_from(std::env::var("PATH").ok(), dirs_home(), login_shell_path())
    }
    #[cfg(not(windows))]
    {
        gui_search_path_from(login_shell_path(), dirs_home(), std::env::var("PATH").ok())
    }
}

/// `gui_search_path` without ever starting the login shell: its PATH is used
/// only when something already read it.
pub(crate) fn cached_gui_search_path() -> String {
    // Windows has no shell to wait on.
    #[cfg(windows)]
    {
        gui_search_path()
    }
    #[cfg(not(windows))]
    gui_search_path_from(
        peek_login_shell_path(&LOGIN_SHELL_ENV),
        dirs_home(),
        std::env::var("PATH").ok(),
    )
}

fn gui_search_path_from(
    login_path: Option<String>,
    home: Option<String>,
    existing: Option<String>,
) -> String {
    let mut parts: Vec<PathBuf> = Vec::new();
    // Login-shell PATH first, inherited PATH next, fixed dirs last.
    if let Some(path) = login_path {
        parts.extend(std::env::split_paths(&path));
    }
    if let Some(existing) = existing {
        parts.extend(std::env::split_paths(&existing));
    }
    if let Some(home) = home {
        for dir in [
            ".local/bin",
            ".cargo/bin",
            ".claude/local",
            ".local/share/claude",
            ".opencode/bin",
            ".grok/bin",
            ".npm-global/bin",
            ".bun/bin",
            "AppData/Roaming/npm",
            "AppData/Local/Yarn/bin",
            "scoop/shims",
        ] {
            parts.push(format!("{home}/{dir}").into());
        }
    }
    for dir in [
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
        "/snap/bin",
    ] {
        parts.push(dir.into());
    }
    #[cfg(windows)]
    {
        parts.push(r"C:\Program Files\Git\cmd".into());
        parts.push(r"C:\Program Files\nodejs".into());
    }
    // On Windows the inherited PATH and the registry's are usually the same
    // list, so joining them doubles it. cmd.exe stops finding commands once
    // PATH passes ~8 KB, which breaks every npm `.cmd` shim (its `node` goes
    // missing). Only the first copy of a directory can ever match, so dropping
    // the rest changes no lookup.
    dedupe_search_path(&mut parts);
    std::env::join_paths(parts)
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn dedupe_search_path(parts: &mut Vec<PathBuf>) {
    let mut seen = std::collections::HashSet::new();
    parts.retain(|part| {
        let raw = part.to_string_lossy();
        let key = if cfg!(windows) {
            raw.replace('/', "\\")
                .trim_end_matches('\\')
                .to_ascii_lowercase()
        } else {
            let trimmed = raw.trim_end_matches('/');
            if trimmed.is_empty() && !raw.is_empty() {
                "/".to_string()
            } else {
                trimmed.to_string()
            }
        };
        !key.is_empty() && seen.insert(key)
    });
}

/// Login-shell PATH, HOME/USER/SHELL from passwd, and a UTF-8 locale.
pub(crate) fn apply_gui_env(cmd: &mut Command) {
    cmd.env("PATH", gui_search_path());
    #[cfg(windows)]
    forward_registry_keys(cmd);
    if let Some(id) = passwd_identity() {
        if std::env::var_os("HOME").is_none() {
            cmd.env("HOME", &id.home);
        }
        if std::env::var_os("USER").is_none() {
            cmd.env("USER", &id.user);
            cmd.env("LOGNAME", &id.user);
        }
        if std::env::var_os("SHELL").is_none() && !id.shell.is_empty() {
            cmd.env("SHELL", &id.shell);
        }
    } else if let Some(home) = dirs_home() {
        cmd.env("HOME", &home);
        if std::env::var_os("USERPROFILE").is_none() {
            cmd.env("USERPROFILE", &home);
        }
        if std::env::var_os("USER").is_none() {
            if let Ok(username) = std::env::var("USERNAME") {
                cmd.env("USER", username);
            }
        }
    }
    if std::env::var_os("LANG").is_none() && std::env::var_os("LC_ALL").is_none() {
        cmd.env("LANG", "en_US.UTF-8");
    }
}

fn which_in_path(path: &str, name: &str) -> Option<PathBuf> {
    std::env::split_paths(std::ffi::OsStr::new(path)).find_map(|dir| {
        if dir.as_os_str().is_empty() {
            return None;
        }
        existing_binary(dir.join(name))
    })
}

fn existing_binary(path: PathBuf) -> Option<PathBuf> {
    #[cfg(windows)]
    if path.extension().is_none() {
        for ext in ["exe", "cmd", "bat", "com"] {
            let candidate = path.with_extension(ext);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    is_executable_file(&path).then_some(path)
}

fn is_executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ["exe", "cmd", "bat", "com"]
                        .iter()
                        .any(|allowed| ext.eq_ignore_ascii_case(allowed))
                })
    }
}

/// Variables a provider reads from the user's environment that a `setx` after
/// Natsu started would otherwise hide from it.
#[cfg(windows)]
const FORWARDED_KEYS: [&str; 7] = [
    "AI_GATEWAY_API_KEY",
    "FX_AI_GATEWAY_API_KEY",
    "VERCEL_OIDC_TOKEN",
    "XAI_API_KEY",
    "GROK_CODE_XAI_API_KEY",
    "DEEPSEEK_API_KEY",
    "DSH_HOME",
];

/// Hand a child the registry's value for each key our own environment lacks.
#[cfg(windows)]
fn forward_registry_keys(cmd: &mut Command) {
    for key in FORWARDED_KEYS {
        if std::env::var_os(key).is_some_and(|value| !value.is_empty()) {
            continue;
        }
        if let Some(value) = registry_env(key) {
            cmd.env(key, value);
        }
    }
}

/// An environment variable as a process started now would get it: the user's
/// value first, a system one otherwise. Read on every call, which takes
/// microseconds, so a CLI installed or a key set after Natsu started counts.
#[cfg(windows)]
fn registry_env(name: &str) -> Option<String> {
    use crate::windows_registry as registry;
    if name.eq_ignore_ascii_case("PATH") {
        // Windows builds PATH as the system part, then the user's.
        let parts: Vec<String> = [
            registry::machine_environment("Path"),
            registry::user_environment("Path"),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!parts.is_empty()).then(|| parts.join(";"))
    } else {
        registry::user_environment(name).or_else(|| registry::machine_environment(name))
    }
}

fn login_shell_path() -> Option<String> {
    #[cfg(windows)]
    {
        registry_env("PATH")
    }
    #[cfg(not(windows))]
    login_shell_path_cached()
}

#[cfg(not(windows))]
fn login_shell_path_cached() -> Option<String> {
    let mut cache = LOGIN_SHELL_ENV.lock().ok()?;
    if cache.is_none() {
        *cache = Some(load_login_shell_env());
    }
    cache
        .as_ref()
        .and_then(|map| map.get("PATH").cloned())
        .filter(|value| !value.is_empty())
}

/// `try_lock`, not `lock`: the read holds the lock while the shell runs.
#[cfg(not(windows))]
fn peek_login_shell_path(cache: &Mutex<Option<HashMap<String, String>>>) -> Option<String> {
    let cache = cache.try_lock().ok()?;
    cache
        .as_ref()?
        .get("PATH")
        .cloned()
        .filter(|value| !value.is_empty())
}

#[cfg(not(windows))]
fn load_login_shell_env() -> HashMap<String, String> {
    load_unix_login_shell_env()
}

/// `-lic`, not `-lc`: zsh reads `.zshrc` only for interactive shells, and
/// version managers initialize from there.
#[cfg(not(windows))]
fn load_unix_login_shell_env() -> HashMap<String, String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| {
        if cfg!(target_os = "macos") {
            "/bin/zsh".into()
        } else {
            "/bin/bash".into()
        }
    });
    let mut cmd = Command::new(&shell);
    cmd.args(["-lic", "printenv"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::process::isolate(&mut cmd);
    let Ok(child) = cmd.spawn() else {
        return HashMap::new();
    };
    let pid = child.id();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let output = match rx.recv_timeout(LOGIN_SHELL_TIMEOUT) {
        Ok(Ok(output)) => output,
        _ => {
            #[cfg(unix)]
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
            return HashMap::new();
        }
    };
    let mut map = HashMap::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key == "PATH" && !value.is_empty() {
            map.insert(key.to_string(), value.to_string());
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gui_search_path_puts_login_path_ahead_of_fallbacks() {
        let path = gui_search_path_from(
            Some("/login/bin".into()),
            Some("/home/me".into()),
            Some("/inherited/bin".into()),
        );
        let parts: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert_eq!(parts[0], PathBuf::from("/login/bin"));
        assert_eq!(parts[1], PathBuf::from("/inherited/bin"));
        assert!(parts.contains(&PathBuf::from("/home/me/.local/bin")));
        assert!(parts.contains(&PathBuf::from("/opt/homebrew/bin")));
    }

    #[test]
    fn search_path_keeps_the_first_copy_of_each_directory() {
        let join = |dirs: &[&str]| {
            std::env::join_paths(dirs.iter().map(PathBuf::from))
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        let login = join(&["/one", "/two", "/one/"]);
        let inherited = join(&["/two", "/three", "/one"]);
        let path = gui_search_path_from(Some(login), None, Some(inherited));
        let parts: Vec<PathBuf> = std::env::split_paths(&path).collect();
        let position = |dir: &str| parts.iter().position(|part| part == Path::new(dir));
        assert_eq!(parts.iter().filter(|p| **p == Path::new("/one")).count(), 1);
        assert_eq!(parts.iter().filter(|p| **p == Path::new("/two")).count(), 1);
        assert!(position("/one") < position("/two"));
        assert!(position("/two") < position("/three"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_path_comes_from_the_registry_and_is_not_doubled() {
        let fresh = registry_env("PATH").expect("a registry PATH");
        assert!(fresh.to_ascii_lowercase().contains(r"\system32"), "{fresh}");
        let path = gui_search_path();
        let dirs: Vec<String> = std::env::split_paths(&path)
            .map(|dir| dir.to_string_lossy().to_ascii_lowercase())
            .collect();
        let unique: std::collections::HashSet<_> = dirs.iter().collect();
        assert_eq!(dirs.len(), unique.len(), "a directory appears twice");
        assert!(dirs.iter().any(|dir| dir.ends_with(r"\system32")));
    }

    #[cfg(unix)]
    #[test]
    fn preserves_unix_backslash_filenames() {
        assert_eq!(path_to_js(Path::new(r"/tmp/a\b.txt")), r"/tmp/a\b.txt");
        assert_eq!(
            expand_home(Path::new(r"~\literal")),
            PathBuf::from(r"~\literal")
        );
    }
}
