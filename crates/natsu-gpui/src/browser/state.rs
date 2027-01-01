//! Per-worktree browser state, URL policy, viewport presets, and picked DOM element metadata.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Quick-access local dev server presets shown on the empty browser landing page.
pub(crate) const LOCALHOST_PRESETS: [&str; 4] = [
    "http://localhost:3000",
    "http://localhost:5173",
    "http://localhost:8080",
    "http://127.0.0.1:4173",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ViewportPreset {
    #[default]
    Responsive,
    Desktop,
    Tablet,
    Mobile,
}

impl ViewportPreset {
    pub(crate) const ALL: [Self; 4] = [Self::Responsive, Self::Desktop, Self::Tablet, Self::Mobile];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Responsive => natsu_core::i18n::tr("Fit"),
            Self::Desktop => natsu_core::i18n::tr("Desktop"),
            Self::Tablet => natsu_core::i18n::tr("Tablet"),
            Self::Mobile => natsu_core::i18n::tr("Mobile"),
        }
    }

    /// Fixed CSS viewport dimensions `(width, height)`, or `None` for responsive full-pane sizing.
    pub(crate) fn dimensions(self) -> Option<(f32, f32)> {
        match self {
            Self::Responsive => None,
            Self::Desktop => Some((1440., 900.)),
            Self::Tablet => Some((768., 1024.)),
            Self::Mobile => Some((390., 844.)),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct BrowserTabState {
    pub id: String,
    pub url: String,
    pub title: String,
}

impl BrowserTabState {
    pub(crate) fn new(id: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            url: url.into(),
            title: String::new(),
        }
    }

    pub(crate) fn display_title(&self) -> String {
        let title = self.title.trim();
        if !title.is_empty() {
            return title.to_owned();
        }
        let url = self.url.trim();
        if url.is_empty() {
            return natsu_core::i18n::tr("New Tab").to_owned();
        }
        url.strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .unwrap_or(url)
            .trim_end_matches('/')
            .to_owned()
    }
}

/// Persisted browser pane state scoped to a single Git worktree path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct WorktreeBrowserState {
    pub tabs: Vec<BrowserTabState>,
    pub active: usize,
    pub viewport: ViewportPreset,
    /// When enabled, uses an ephemeral (non-persistent) website data store so
    /// cookies and storage never persist or leak across worktrees/repositories.
    pub ephemeral: bool,
}

impl Default for WorktreeBrowserState {
    fn default() -> Self {
        Self {
            tabs: vec![BrowserTabState::new("tab-1", "")],
            active: 0,
            viewport: ViewportPreset::Responsive,
            ephemeral: false,
        }
    }
}

impl WorktreeBrowserState {
    pub(crate) fn ensure_non_empty(&mut self) {
        if self.tabs.is_empty() {
            self.tabs.push(BrowserTabState::new("tab-1", ""));
            self.active = 0;
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
    }

    pub(crate) fn active_tab(&self) -> Option<&BrowserTabState> {
        self.tabs.get(self.active)
    }

    pub(crate) fn active_tab_mut(&mut self) -> &mut BrowserTabState {
        self.ensure_non_empty();
        &mut self.tabs[self.active]
    }

    pub(crate) fn add_tab(&mut self, url: String) -> usize {
        let next_num = self
            .tabs
            .iter()
            .filter_map(|t| t.id.strip_prefix("tab-")?.parse::<usize>().ok())
            .max()
            .unwrap_or(self.tabs.len())
            + 1;
        let id = format!("tab-{next_num}");
        self.tabs.push(BrowserTabState::new(id, url));
        self.active = self.tabs.len() - 1;
        self.active
    }

    pub(crate) fn close_tab(&mut self, ix: usize) -> Option<String> {
        if ix >= self.tabs.len() {
            return None;
        }
        let removed = self.tabs.remove(ix);
        if self.tabs.is_empty() {
            self.tabs.push(BrowserTabState::new("tab-1", ""));
            self.active = 0;
        } else if self.active >= self.tabs.len() || (self.active > ix && self.active > 0) {
            self.active = self.active.saturating_sub(1).min(self.tabs.len() - 1);
        }
        Some(removed.id)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ElementBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PickedElement {
    pub id: String,
    pub url: String,
    pub tag: String,
    pub selector: String,
    pub text: String,
    pub bbox: ElementBounds,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub screenshot_path: Option<PathBuf>,
}

impl PickedElement {
    /// Short label for the composer context chip, e.g. `<button> #submit`.
    pub(crate) fn chip_label(&self) -> String {
        let tag = self.tag.trim();
        let selector = self.selector.trim();
        if selector.is_empty() {
            if tag.is_empty() {
                "element".to_owned()
            } else {
                format!("<{tag}>")
            }
        } else if tag.is_empty() || selector.starts_with(tag) {
            selector.to_owned()
        } else {
            format!("<{tag}> {selector}")
        }
    }

    /// Formats a single picked element as structured context for an agent prompt.
    pub(crate) fn format_for_prompt(&self, index: usize) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "[DOM Element #{index}] <{tag}> `{selector}`",
            tag = if self.tag.is_empty() {
                "element"
            } else {
                self.tag.as_str()
            },
            selector = self.selector
        ));
        if !self.url.trim().is_empty() {
            lines.push(format!("URL: {}", self.url.trim()));
        }
        lines.push(format!(
            "Bounding box: x={:.0}, y={:.0}, width={:.0}, height={:.0}",
            self.bbox.x, self.bbox.y, self.bbox.width, self.bbox.height
        ));
        let excerpt = self.text.trim();
        if !excerpt.is_empty() {
            lines.push(format!("Text: \"{}\"", excerpt.replace('"', "\\\"")));
        }
        if let Some(note) = self
            .note
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
        {
            lines.push(format!("Note: {note}"));
        }
        lines.join("\n")
    }
}

/// Formats one or more staged DOM elements into a structured prompt context block.
pub(crate) fn format_picked_elements_for_prompt(elements: &[PickedElement]) -> String {
    if elements.is_empty() {
        return String::new();
    }
    let body = elements
        .iter()
        .enumerate()
        .map(|(ix, el)| el.format_for_prompt(ix + 1))
        .collect::<Vec<_>>()
        .join("\n\n");
    format!("Referenced DOM elements from embedded browser:\n\n{body}")
}

/// Combines user prompt text with formatted DOM element references for the agent payload.
pub(crate) fn attach_elements_to_prompt(prompt: &str, elements: &[PickedElement]) -> String {
    let context = format_picked_elements_for_prompt(elements);
    if context.is_empty() {
        return prompt.to_owned();
    }
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        context
    } else {
        format!("{trimmed}\n\n{context}")
    }
}

/// Normalizes and validates a user-entered browser URL.
///
/// Permits `http://` and `https://` URLs (including localhost and IPv4/IPv6 loopback)
/// and auto-prefixes bare hostnames (`localhost:3000` -> `http://localhost:3000`,
/// `example.com` -> `https://example.com`). Rejects unsafe schemes like `file://`,
/// `javascript:`, or `data:`.
pub(crate) fn normalize_browser_url(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a URL to open");
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("URL cannot contain spaces");
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        if extract_host(&lower).is_none() {
            return Err("Invalid URL host");
        }
        return Ok(trimmed.to_owned());
    }
    if let Some(colon) = trimmed.find(':') {
        let before = &trimmed[..colon];
        let after = &trimmed[colon + 1..];
        let is_port = after.split(['/', '?', '#']).next().is_some_and(|segment| {
            !segment.is_empty() && segment.chars().all(|c| c.is_ascii_digit())
        });
        if !is_port && !before.starts_with('[') {
            return Err("Only http:// and https:// URLs are supported");
        }
    }
    let candidate_http = format!("http://{trimmed}");
    if is_localhost_url(&candidate_http) {
        return Ok(candidate_http);
    }
    let candidate_https = format!("https://{trimmed}");
    if extract_host(&candidate_https.to_ascii_lowercase()).is_some() {
        Ok(candidate_https)
    } else {
        Err("Invalid URL")
    }
}

/// Returns true if a navigation target URL is permitted inside the embedded browser pane.
///
/// Unlike the static Mono HTML sandbox (`monos/html.rs`), the browser pane explicitly
/// permits `http://`, `https://`, and `about:blank` navigation.
pub(crate) fn is_allowed_navigation_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("about:blank")
}

/// Returns true if `url` is an `http://` or `https://` localhost/loopback URL
/// suitable for opening directly inside the active worktree's Browser tab.
pub(crate) fn is_localhost_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return false;
    }
    let Some(host) = extract_host(&lower) else {
        return false;
    };
    host == "localhost"
        || host.ends_with(".localhost")
        || host == "127.0.0.1"
        || host == "0.0.0.0"
        || host == "[::1]"
        || host == "::1"
}

fn extract_host(lower_url: &str) -> Option<&str> {
    let rest = lower_url
        .strip_prefix("http://")
        .or_else(|| lower_url.strip_prefix("https://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    if host_port.is_empty() {
        return None;
    }
    if host_port.starts_with('[') {
        let end = host_port.find(']')?;
        Some(&host_port[..=end])
    } else {
        let host = host_port.split(':').next()?;
        (!host.is_empty()).then_some(host)
    }
}

/// Computes a stable, filesystem-safe hash key for a worktree path so per-worktree
/// browser storage directories remain isolated.
pub(crate) fn worktree_storage_key(worktree: &str) -> String {
    // 64-bit FNV-1a hash is deterministic across platforms and Rust versions.
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in worktree.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("wt-{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_localhost_and_http_https_urls() {
        assert_eq!(
            normalize_browser_url("http://localhost:3000").unwrap(),
            "http://localhost:3000"
        );
        assert_eq!(
            normalize_browser_url("localhost:5173/dashboard").unwrap(),
            "http://localhost:5173/dashboard"
        );
        assert_eq!(
            normalize_browser_url("127.0.0.1:8080").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            normalize_browser_url("[::1]:3000").unwrap(),
            "http://[::1]:3000"
        );
        assert_eq!(
            normalize_browser_url("example.com/docs").unwrap(),
            "https://example.com/docs"
        );
        assert!(normalize_browser_url("file:///etc/passwd").is_err());
        assert!(normalize_browser_url("javascript:alert(1)").is_err());
        assert!(normalize_browser_url("data:text/html,hi").is_err());
        assert!(normalize_browser_url("   ").is_err());
    }

    #[test]
    fn detects_localhost_urls_only() {
        assert!(is_localhost_url("http://localhost:3000"));
        assert!(is_localhost_url("https://localhost:8443/app"));
        assert!(is_localhost_url("http://127.0.0.1:5173"));
        assert!(is_localhost_url("http://0.0.0.0:8000"));
        assert!(is_localhost_url("http://[::1]:3000/test"));
        assert!(is_localhost_url("http://api.localhost:4000"));
        assert!(!is_localhost_url("https://github.com/ChenRuoT/natsu"));
        assert!(!is_localhost_url("file:///localhost/index.html"));
        assert!(!is_localhost_url("http://notlocalhost.com:3000"));
    }

    #[test]
    fn navigation_policy_permits_http_https_and_blank() {
        assert!(is_allowed_navigation_url("http://localhost:3000"));
        assert!(is_allowed_navigation_url("https://example.com"));
        assert!(is_allowed_navigation_url("about:blank"));
        assert!(!is_allowed_navigation_url("file:///tmp/a.html"));
        assert!(!is_allowed_navigation_url("javascript:void(0)"));
    }

    #[test]
    fn formats_picked_elements_for_prompt_payload() {
        let element = PickedElement {
            id: "el-1".into(),
            url: "http://localhost:3000/settings".into(),
            tag: "button".into(),
            selector: "button.save-btn".into(),
            text: "Save changes".into(),
            bbox: ElementBounds {
                x: 120.0,
                y: 440.0,
                width: 96.0,
                height: 36.0,
            },
            note: Some("Needs 8px more horizontal padding".into()),
            screenshot_path: None,
        };
        assert_eq!(element.chip_label(), "button.save-btn");
        let payload = attach_elements_to_prompt("Fix alignment", &[element]);
        assert!(payload.starts_with("Fix alignment\n\nReferenced DOM elements"));
        assert!(payload.contains("<button> `button.save-btn`"));
        assert!(payload.contains("URL: http://localhost:3000/settings"));
        assert!(payload.contains("Bounding box: x=120, y=440, width=96, height=36"));
        assert!(payload.contains("Text: \"Save changes\""));
        assert!(payload.contains("Note: Needs 8px more horizontal padding"));
    }

    #[test]
    fn worktree_tabs_add_and_close_preserve_valid_active_index() {
        let mut state = WorktreeBrowserState::default();
        assert_eq!(state.tabs.len(), 1);
        state.active_tab_mut().url = "http://localhost:3000".into();
        let ix = state.add_tab("http://localhost:5173".into());
        assert_eq!(ix, 1);
        assert_eq!(state.active_tab().unwrap().url, "http://localhost:5173");
        state.close_tab(1);
        assert_eq!(state.tabs.len(), 1);
        assert_eq!(state.active, 0);
        assert_eq!(state.active_tab().unwrap().url, "http://localhost:3000");
    }

    #[test]
    fn worktree_storage_keys_differ_across_worktrees() {
        assert_ne!(
            worktree_storage_key("/repo/wt-feature-a"),
            worktree_storage_key("/repo/wt-feature-b")
        );
    }
}
