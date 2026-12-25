//! Provider identity is shared by discovery, persistence, pickers and transports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Codex,
    Claude,
    Cursor,
    Grok,
    OpenCode,
    Antigravity,
    Pi,
    Omp,
    Fx,
    Hermes,
    Devin,
    Dsh,
}
impl Kind {
    pub const ALL: [Self; 12] = [
        Self::Claude,
        Self::Codex,
        Self::Cursor,
        Self::Grok,
        Self::OpenCode,
        Self::Pi,
        Self::Omp,
        Self::Fx,
        Self::Hermes,
        Self::Antigravity,
        Self::Devin,
        Self::Dsh,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Cursor => "cursor",
            Self::Grok => "grok",
            Self::OpenCode => "opencode",
            Self::Antigravity => "antigravity",
            Self::Pi => "pi",
            Self::Omp => "omp",
            Self::Fx => "fx",
            Self::Hermes => "hermes",
            Self::Devin => "devin",
            Self::Dsh => "dsh",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            // Cursor's CLI and the Grok CLI became Grok Build 2.x (`grok`). This is
            // the older of the two, which its vendor still ships as `cursor-agent`.
            Self::Cursor => "Grok Build (cursor-agent)",
            Self::Grok => "Grok Build",
            Self::OpenCode => "OpenCode",
            Self::Antigravity => "Antigravity",
            Self::Pi => "Pi",
            Self::Omp => "omp",
            Self::Fx => "fx",
            Self::Hermes => "Hermes Agent",
            Self::Devin => "Devin",
            Self::Dsh => "DeepSeek Harness",
        }
    }
    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.id() == id)
    }
    pub fn from_id(id: &str) -> Self {
        Self::parse(id).unwrap_or(Self::Codex)
    }
    pub fn binary_name(self) -> &'static str {
        match self {
            Self::Cursor => "cursor-agent",
            Self::Antigravity => "agy",
            _ => self.id(),
        }
    }
    pub(super) fn install_dirs(self) -> &'static [&'static str] {
        match self {
            Self::Grok => &[".grok/bin"],
            Self::OpenCode => &[".opencode/bin"],
            Self::Fx => &[".fx/bin"],
            Self::Hermes => &[
                ".hermes/hermes-agent/venv/bin",
                ".hermes/hermes-agent/.venv/bin",
            ],
            _ => &[],
        }
    }
    pub fn is_acp(self) -> bool {
        !matches!(self, Self::Codex | Self::Claude | Self::Pi | Self::Omp)
    }
    pub fn is_pi(self) -> bool {
        matches!(self, Self::Pi | Self::Omp)
    }
    pub fn subscription_usage(self) -> bool {
        matches!(self, Self::Codex | Self::Claude)
    }
    /// Providers with a subscription/plan quota probe implemented in `usage::fetch_for`.
    pub fn quota_probe(self) -> bool {
        matches!(
            self,
            Self::Codex
                | Self::Claude
                | Self::Antigravity
                | Self::OpenCode
                | Self::Devin
                | Self::Pi
        )
    }
    /// The name shown when the binary is missing, matching the React harness map.
    fn install_name(self) -> &'static str {
        match self {
            Self::Codex => "Codex CLI",
            Self::Claude => "Claude Code CLI",
            Self::Cursor => "Grok Build CLI (cursor-agent)",
            Self::Grok => "Grok Build CLI",
            Self::OpenCode => "OpenCode CLI",
            Self::Antigravity => "Antigravity CLI (agy)",
            Self::Pi => "Pi CLI",
            Self::Omp => "omp CLI",
            Self::Fx => "fx CLI",
            Self::Hermes => "Hermes Agent CLI",
            Self::Devin => "Devin CLI",
            Self::Dsh => "DeepSeek Harness CLI (dsh)",
        }
    }
    /// The same "not found" copy React uses. React only checks that a binary
    /// exists, so the hint never mentions signing in.
    pub fn unavailable_hint(self) -> String {
        let name = self.install_name();
        if self == Self::Cursor {
            return format!(
                "{name} not found. Use Grok Build instead, or restart Natsu if cursor-agent is already installed."
            );
        }
        match self.install().and_then(|install| install.command) {
            Some(install) => format!(
                "{name} not found (`{install}`). Install it, or restart Natsu if it is already installed."
            ),
            None => format!(
                "{name} not found. Install it, or restart Natsu if it is already installed."
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Saved sessions store these IDs, and `host/` and the mobile app use the
    /// same ones.
    #[test]
    fn provider_ids_and_install_names_are_stable() {
        let expected = [
            ("claude", "Claude Code CLI"),
            ("codex", "Codex CLI"),
            ("cursor", "Grok Build CLI (cursor-agent)"),
            ("grok", "Grok Build CLI"),
            ("opencode", "OpenCode CLI"),
            ("pi", "Pi CLI"),
            ("omp", "omp CLI"),
            ("fx", "fx CLI"),
            ("hermes", "Hermes Agent CLI"),
            ("antigravity", "Antigravity CLI (agy)"),
            ("devin", "Devin CLI"),
            ("dsh", "DeepSeek Harness CLI (dsh)"),
        ];
        assert_eq!(Kind::ALL.len(), expected.len());
        for (id, name) in expected {
            let kind = Kind::parse(id).unwrap();
            assert_eq!(kind.id(), id);
            assert_eq!(kind.install_name(), name);
        }
        assert_eq!(Kind::parse("unknown"), None);
        assert_eq!(Kind::Cursor.binary_name(), "cursor-agent");
    }
    #[test]
    fn unavailable_hint_names_the_cli_and_its_install_command() {
        assert_eq!(
            Kind::Cursor.unavailable_hint(),
            "Grok Build CLI (cursor-agent) not found. Use Grok Build instead, or restart Natsu if cursor-agent is already installed."
        );
        assert_eq!(
            Kind::Pi.unavailable_hint(),
            "Pi CLI not found (`npm install -g --ignore-scripts @earendil-works/pi-coding-agent`). Install it, or restart Natsu if it is already installed."
        );
        #[cfg(windows)]
        assert_eq!(
            Kind::OpenCode.unavailable_hint(),
            "OpenCode CLI not found. Install it, or restart Natsu if it is already installed."
        );
    }
}
