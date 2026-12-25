//! How to install each CLI, as its vendor documents it. Natsu shows these and
//! never bundles or downloads a CLI itself.
use super::Kind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Install {
    /// The documented one-line installer for this system. `None` when the
    /// vendor has none here, so the person follows `page` instead.
    pub command: Option<&'static str>,
    /// What the command runs with, by product name.
    pub needs: &'static str,
    /// The vendor's own instructions.
    pub page: &'static str,
}

const NODE: &str = "Node.js";

impl Install {
    /// The program that runs `command` in the shell it is written for, or the
    /// name of the missing tool. Blocking: it searches PATH.
    pub fn program(&self) -> Result<(String, Vec<String>), &'static str> {
        self.program_with(cfg!(windows), |name| {
            crate::scm::resolve_gui_binary(name).map(|path| path.to_string_lossy().into_owned())
        })
    }
    fn program_with(
        &self,
        windows: bool,
        find: impl Fn(&str) -> Option<String>,
    ) -> Result<(String, Vec<String>), &'static str> {
        let command = self.command.unwrap_or_default();
        if self.needs == NODE {
            find("npm").ok_or(NODE)?;
        }
        let (shell, args): (_, &[&str]) = if !windows {
            if self.needs == "curl" {
                find("curl").ok_or("curl")?;
            }
            // With pipefail, a download that fails is not a success of the
            // shell it was piped into.
            (find("bash").ok_or("bash")?, &["-o", "pipefail", "-c"])
        } else if self.needs == NODE {
            // PowerShell would pick npm.ps1, which its default policy blocks.
            (find("cmd").ok_or("cmd.exe")?, &["/d", "/s", "/c"])
        } else {
            let shell = find("pwsh").or_else(|| find("powershell"));
            let args = &["-NoLogo", "-NoProfile", "-Command"];
            (shell.ok_or("PowerShell")?, args)
        };
        let args = args.iter().copied().chain([command]).map(str::to_owned);
        Ok((shell, args.collect()))
    }
}

impl Kind {
    /// `None` for a CLI its vendor has replaced: an existing installation
    /// keeps working, but nobody should start with it.
    pub fn install(self) -> Option<Install> {
        self.install_on(cfg!(windows))
    }
    fn install_on(self, windows: bool) -> Option<Install> {
        // `irm … | iex` is PowerShell only; cmd.exe and Git Bash cannot run it.
        let script = |unix, powershell: Option<&'static str>, page| Install {
            command: if windows { powershell } else { Some(unix) },
            needs: if windows { "PowerShell" } else { "curl" },
            page,
        };
        let npm = |command, page| Install {
            command: Some(command),
            needs: NODE,
            page,
        };
        Some(match self {
            Self::Claude => script(
                "curl -fsSL https://claude.ai/install.sh | bash",
                Some("irm https://claude.ai/install.ps1 | iex"),
                "https://code.claude.com/docs/en/setup",
            ),
            Self::Codex => script(
                "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
                Some("irm https://chatgpt.com/codex/install.ps1 | iex"),
                "https://github.com/openai/codex",
            ),
            Self::Cursor => return None,
            Self::Grok => script(
                "curl -fsSL https://x.ai/cli/unified/install.sh | bash",
                Some("irm https://x.ai/cli/unified/install.ps1 | iex"),
                "https://docs.grok.com/build/overview",
            ),
            // Its Windows builds are zip files only.
            Self::OpenCode => script(
                "curl -fsSL https://opencode.ai/v2/install | bash",
                None,
                "https://opencode.ai/docs/",
            ),
            Self::Pi => npm(
                "npm install -g --ignore-scripts @earendil-works/pi-coding-agent",
                "https://pi.dev/",
            ),
            Self::Omp => script(
                "curl -fsSL https://omp.sh/install | sh",
                Some("irm https://omp.sh/install.ps1 | iex"),
                "https://omp.sh",
            ),
            Self::Fx => script(
                "curl -fsSL https://fx.sh/setup.sh | bash",
                None,
                "https://fx.sh",
            ),
            Self::Hermes => script(
                "curl -fsSL https://hermesagent.com/install.sh | bash",
                Some("iex (irm https://hermesagent.com/install.ps1)"),
                "https://hermes-agent.nousresearch.com/docs/getting-started/installation",
            ),
            Self::Antigravity => script(
                "curl -fsSL https://antigravity.google/cli/install.sh | bash",
                Some("irm https://antigravity.google/cli/install.ps1 | iex"),
                "https://antigravity.google/docs/cli/install",
            ),
            Self::Devin => script(
                "curl -fsSL https://cli.devin.ai/install.sh | bash",
                Some("irm https://static.devin.ai/cli/setup.ps1 | iex"),
                "https://docs.devin.ai/cli",
            ),
            Self::Dsh => npm(
                "npm install -g @deepseek-ai/dsh",
                "https://github.com/deepseek-ai/deepseek-harness",
            ),
        })
    }
}

/// Looks for a CLI whose installer just ended, with the PATH a new login shell
/// would get, and shares the answer with the model pickers. Blocking.
pub fn found_after_install(kind: Kind) -> bool {
    crate::scm::forget_login_path();
    crate::catalog::invalidate(kind, &Default::default());
    super::refresh_availability_kind(kind, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_run_in_the_shell_they_are_written_for() {
        let all = |name: &str| Some(format!("/bin/{name}"));
        let run = |kind: Kind, windows, find: &dyn Fn(&str) -> Option<String>| {
            kind.install_on(windows)
                .unwrap()
                .program_with(windows, find)
        };
        let (shell, args) = run(Kind::Claude, true, &all).unwrap();
        assert_eq!(shell, "/bin/pwsh");
        assert_eq!(
            args.last().unwrap(),
            "irm https://claude.ai/install.ps1 | iex"
        );
        let old = |name: &str| (name != "pwsh").then(|| name.to_owned());
        assert_eq!(run(Kind::Claude, true, &old).unwrap().0, "powershell");
        assert_eq!(run(Kind::Pi, true, &all).unwrap().0, "/bin/cmd");
        let (shell, args) = run(Kind::Grok, false, &all).unwrap();
        assert_eq!(shell, "/bin/bash");
        assert_eq!(args[..3], ["-o", "pipefail", "-c"]);

        let nothing = |_: &str| None;
        for windows in [false, true] {
            assert_eq!(run(Kind::Dsh, windows, &nothing), Err(NODE));
        }
        assert_eq!(run(Kind::Claude, true, &nothing), Err("PowerShell"));
        assert_eq!(run(Kind::Claude, false, &nothing), Err("curl"));
    }

    #[test]
    fn commands_match_the_shell_they_are_shown_for() {
        for kind in Kind::ALL {
            for windows in [false, true] {
                let Some(install) = kind.install_on(windows) else {
                    assert_eq!(kind, Kind::Cursor);
                    continue;
                };
                assert!(install.page.starts_with("https://"), "{kind:?}");
                let Some(command) = install.command else {
                    assert!(windows, "{kind:?} needs a command outside Windows");
                    continue;
                };
                let needs = if command.starts_with("npm ") {
                    NODE
                } else if command.contains("irm https://") {
                    "PowerShell"
                } else {
                    assert!(command.starts_with("curl -fsSL https://"), "{command}");
                    "curl"
                };
                assert_eq!(install.needs, needs, "{command}");
                assert!(
                    !(windows && needs == "curl"),
                    "{kind:?} shows a Unix command on Windows"
                );
                assert!(!command.contains("sudo"), "{command}");
            }
        }
    }
}
