//! Platform shell selection, independent of the terminal renderer.

#[cfg(windows)]
pub(super) fn default_shell(search_path: &str, requested: Option<&str>) -> (String, Vec<String>) {
    if let Some(chosen) = requested_windows_shell(
        requested,
        std::env::var("COMSPEC").ok().as_deref(),
        |program| resolve_windows_shell(program, search_path),
    ) {
        return chosen;
    }
    windows_shell(
        std::env::var("SHELL").ok().as_deref(),
        std::env::var("COMSPEC").ok().as_deref(),
        |program| resolve_windows_shell(program, search_path),
    )
}

/// The shell the user picked on the dock's `+` menu, `cmd` or `pwsh`; None
/// when nothing was picked or the pick cannot be found, so the usual choice
/// applies.
#[cfg(windows)]
fn requested_windows_shell(
    requested: Option<&str>,
    comspec: Option<&str>,
    resolve: impl Fn(&str) -> Option<String>,
) -> Option<(String, Vec<String>)> {
    let shell = match requested? {
        "cmd" => comspec.and_then(&resolve).or_else(|| resolve("cmd.exe")),
        "pwsh" => resolve("pwsh.exe").or_else(|| resolve("powershell.exe")),
        _ => None,
    }?;
    let args = windows_shell_args(&shell);
    Some((shell, args))
}

#[cfg(windows)]
fn windows_shell_args(shell: &str) -> Vec<String> {
    let stem = std::path::Path::new(shell)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match stem.as_str() {
        "pwsh" | "powershell" => vec!["-NoLogo".into()],
        "bash" | "sh" | "zsh" | "fish" => vec!["-l".into()],
        _ => Vec::new(),
    }
}

#[cfg(windows)]
fn windows_shell(
    preferred: Option<&str>,
    comspec: Option<&str>,
    resolve: impl Fn(&str) -> Option<String>,
) -> (String, Vec<String>) {
    // Honor SHELL only if it resolves to a native executable. Git/MSYS can
    // otherwise supply a Unix path such as /bin/bash that Windows cannot run.
    let shell = preferred
        .and_then(&resolve)
        .or_else(|| resolve("pwsh.exe"))
        .or_else(|| resolve("powershell.exe"))
        .or_else(|| comspec.and_then(&resolve))
        .or_else(|| resolve("cmd.exe"))
        .unwrap_or_else(|| "cmd.exe".into());
    let args = windows_shell_args(&shell);
    (shell, args)
}

#[cfg(windows)]
fn resolve_windows_shell(program: &str, search_path: &str) -> Option<String> {
    use std::path::PathBuf;

    let program = program.trim().trim_matches('"');
    if program.is_empty() {
        return None;
    }
    let mut executable = PathBuf::from(program);
    if executable.extension().is_none() {
        executable.set_extension("exe");
    }
    if !executable.extension()?.eq_ignore_ascii_case("exe") {
        return None;
    }
    let mut candidates = Vec::new();
    if executable.is_absolute() {
        candidates.push(executable);
    } else if executable.components().count() == 1 {
        candidates.extend(std::env::split_paths(search_path).map(|dir| dir.join(&executable)));
        // GUI launches can inherit a PATH that lacks PowerShell's install dir.
        match program.to_ascii_lowercase().as_str() {
            "pwsh" | "pwsh.exe" => {
                if let Some(root) = std::env::var_os("ProgramFiles") {
                    candidates.push(PathBuf::from(root).join("PowerShell/7/pwsh.exe"));
                }
            }
            "powershell" | "powershell.exe" | "cmd" | "cmd.exe" => {
                if let Some(root) = std::env::var_os("SystemRoot") {
                    let system = PathBuf::from(root).join("System32");
                    candidates.push(if program.to_ascii_lowercase().starts_with("powershell") {
                        system.join("WindowsPowerShell/v1.0/powershell.exe")
                    } else {
                        system.join("cmd.exe")
                    });
                }
            }
            _ => {}
        }
    }
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .map(|path| path.to_string_lossy().into_owned())
}

pub(super) fn pty_program(program: &str) -> String {
    // Alacritty escapes arguments on Windows, but inserts the program verbatim
    // into CreateProcessW's command line. PowerShell 7 lives under Program Files.
    #[cfg(windows)]
    return format!("\"{program}\"");
    #[cfg(not(windows))]
    program.to_owned()
}

#[cfg(not(windows))]
pub(super) fn default_shell(_search_path: &str, _requested: Option<&str>) -> (String, Vec<String>) {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                "/bin/zsh".into()
            } else {
                "/bin/bash".into()
            }
        });
    let stem = std::path::Path::new(&shell)
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let args = match stem {
        "zsh" | "bash" | "sh" | "fish" => vec!["-l".to_owned()],
        _ => Vec::new(),
    };
    (shell, args)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn select(preferred: Option<&str>, available: &[&str]) -> (String, Vec<String>) {
        windows_shell(preferred, Some("custom-cmd.exe"), |program| {
            available.contains(&program).then(|| program.to_owned())
        })
    }

    #[test]
    fn windows_prefers_powershell_7_then_windows_powershell_then_cmd() {
        assert_eq!(
            select(None, &["pwsh.exe", "powershell.exe", "custom-cmd.exe"]),
            ("pwsh.exe".into(), vec!["-NoLogo".into()])
        );
        assert_eq!(
            select(None, &["powershell.exe", "custom-cmd.exe"]),
            ("powershell.exe".into(), vec!["-NoLogo".into()])
        );
        assert_eq!(
            select(None, &["custom-cmd.exe"]),
            ("custom-cmd.exe".into(), vec![])
        );
        assert_eq!(select(None, &["cmd.exe"]), ("cmd.exe".into(), vec![]));
        assert_eq!(select(None, &[]), ("cmd.exe".into(), vec![]));
    }

    #[test]
    fn windows_honors_a_resolvable_user_shell() {
        assert_eq!(
            select(Some("bash.exe"), &["bash.exe", "pwsh.exe"]),
            ("bash.exe".into(), vec!["-l".into()])
        );
        assert_eq!(
            select(Some("cmd.exe"), &["cmd.exe", "pwsh.exe"]),
            ("cmd.exe".into(), vec![])
        );
    }

    #[test]
    fn windows_ignores_missing_or_unix_shells() {
        for preferred in [
            None,
            Some(""),
            Some(" "),
            Some("/bin/bash"),
            Some("missing.exe"),
        ] {
            assert_eq!(
                select(preferred, &["pwsh.exe"]),
                ("pwsh.exe".into(), vec!["-NoLogo".into()])
            );
        }
        assert!(resolve_windows_shell("/bin/bash", "").is_none());
        assert!(resolve_windows_shell("missing.exe", "").is_none());
        assert!(resolve_windows_shell("script.cmd", "").is_none());
        assert!(resolve_windows_shell("", "").is_none());
    }

    #[test]
    fn windows_uses_terminal_path_and_preserves_candidate_order() {
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };

        let root = std::env::temp_dir().join(format!(
            "natsu-shell-path-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let system = root.join("system");
        let scoop = root.join("scoop/shims");
        let later = root.join("later");
        for dir in [&system, &scoop, &later] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(system.join("powershell.exe"), []).unwrap();
        fs::write(scoop.join("pwsh.exe"), []).unwrap();
        fs::write(later.join("pwsh.exe"), []).unwrap();
        let search_path = std::env::join_paths([&system, &scoop, &later]).unwrap();
        let search_path = search_path.to_str().unwrap();

        // PowerShell 7 in the terminal-only Scoop path wins over both Windows
        // PowerShell earlier in PATH and another pwsh later in PATH.
        let selected = windows_shell(None, None, |program| {
            resolve_windows_shell(program, search_path)
        });
        let resolved = resolve_windows_shell("pwsh.exe", search_path);
        fs::remove_dir_all(&root).unwrap();
        let expected = scoop.join("pwsh.exe").to_string_lossy().into_owned();
        assert_eq!(resolved, Some(expected.clone()));
        assert_eq!(selected, (expected, vec!["-NoLogo".into()]));
    }

    #[test]
    fn windows_quotes_executable_paths_for_conpty() {
        assert_eq!(
            pty_program(r"C:\Program Files\PowerShell\7\pwsh.exe"),
            r#""C:\Program Files\PowerShell\7\pwsh.exe""#
        );
    }

    #[test]
    fn a_picked_shell_wins_and_an_unknown_one_falls_back() {
        let resolve = |program: &str| match program {
            "pwsh.exe" => Some(r"C:\PS7\pwsh.exe".to_string()),
            "cmd.exe" => Some(r"C:\Windows\System32\cmd.exe".to_string()),
            _ => None,
        };
        let (shell, args) = requested_windows_shell(Some("pwsh"), None, resolve).unwrap();
        assert_eq!(shell, r"C:\PS7\pwsh.exe");
        assert_eq!(args, vec!["-NoLogo"]);
        let (shell, args) = requested_windows_shell(Some("cmd"), None, resolve).unwrap();
        assert!(shell.ends_with("cmd.exe") && args.is_empty());
        assert!(requested_windows_shell(Some("fish"), None, resolve).is_none());
        assert!(requested_windows_shell(None, None, resolve).is_none());
        // Without pwsh on this machine the pick is unavailable, not an error.
        assert!(requested_windows_shell(Some("pwsh"), None, |_| None).is_none());
    }

    #[test]
    fn windows_default_shell_runs_a_command() {
        use std::os::windows::process::CommandExt;
        let (shell, args) =
            windows_shell(None, std::env::var("COMSPEC").ok().as_deref(), |program| {
                resolve_windows_shell(program, &std::env::var("PATH").unwrap_or_default())
            });
        let powershell = std::path::Path::new(&shell)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase();
        let command_args = if matches!(powershell.as_str(), "pwsh" | "powershell") {
            vec!["-NoProfile", "-Command", "Write-Output natsu-terminal-ok"]
        } else {
            vec!["/D", "/C", "echo natsu-terminal-ok"]
        };
        let output = std::process::Command::new(shell)
            .args(args)
            .args(command_args)
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .output()
            .expect("the selected Windows shell must start");
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("natsu-terminal-ok"));
    }
}
