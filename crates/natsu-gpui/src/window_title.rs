//! Shared OS window title formatting and debounced synchronization across all
//! GPUI desktop surfaces (`Shell`, `Detached`, `Floating`, and `QuickComposer`).
//!
//! Titles put the most specific context first and end with the application name
//! (`APP_NAME`), joined by `" — "`, matching WCAG 2.2 SC 2.4.2 (Page Titled)
//! and Technique G88 so screen readers and narrow taskbars announce the active
//! context before any truncation.
use gpui::{Window, WindowId};
use natsu_core::app_update::APP_NAME;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use natsu_core::i18n::tr;

pub(crate) fn deserialize_mode<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value: serde_json::Value = serde::Deserialize::deserialize(d)?;
    Ok(match value.as_str() {
        Some("full") => "full",
        Some("type") => "type",
        _ => "project",
    }
    .into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Full,
    Project,
    Type,
}

impl Mode {
    pub(crate) fn current(cx: &gpui::App) -> Self {
        match cx
            .try_global::<crate::settings::Preferences>()
            .map(|p| p.window_title.as_str())
        {
            Some("full") => Self::Full,
            Some("type") => Self::Type,
            _ => Self::Project,
        }
    }

    pub(crate) fn session(self, cwd: &str, name: impl FnOnce() -> String) -> String {
        self.with_project(tr("Session"), cwd, name)
    }

    pub(crate) fn quick(self, cwd: &str) -> String {
        self.with_project(tr("Quick Composer"), cwd, || tr("Quick Composer").into())
    }

    fn with_project(self, kind: &str, cwd: &str, name: impl FnOnce() -> String) -> String {
        if self == Self::Type {
            return format_title(&[kind]);
        }
        // Remote and restored paths can use the other platform's separators.
        let project = cwd
            .trim()
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default();
        let project = if matches!(project, "." | "..") || project.ends_with(':') {
            ""
        } else {
            project
        };
        match self {
            Self::Full => format_title(&[&name(), project]),
            _ if project.trim().is_empty() => format_title(&[kind]),
            _ => format_title(&[project]),
        }
    }
}

pub(crate) const SEPARATOR: &str = " — ";
const MAX_SEGMENT_CHARS: usize = 80;

static LAST_SYNCED_TITLES: LazyLock<Mutex<HashMap<WindowId, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn sanitize_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_SEGMENT_CHARS {
        return collapsed;
    }
    let truncated: String = collapsed.chars().take(MAX_SEGMENT_CHARS - 1).collect();
    format!("{}…", truncated.trim_end())
}

/// Formats descriptive window title segments followed by [`APP_NAME`].
///
/// Empty or whitespace-only segments are dropped, newlines and control
/// characters are collapsed into single spaces, overly long segments are
/// safely truncated with an ellipsis, and trailing duplicates of [`APP_NAME`]
/// are deduplicated.
pub(crate) fn format_title(segments: &[&str]) -> String {
    let mut parts: Vec<String> = segments
        .iter()
        .map(|segment| sanitize_segment(segment))
        .filter(|segment| !segment.is_empty())
        .collect();
    while parts.last().is_some_and(|last| last == APP_NAME) {
        parts.pop();
    }
    parts.push(APP_NAME.to_owned());
    parts.join(SEPARATOR)
}

/// Updates the OS window title only when it differs from the current title,
/// avoiding redundant platform calls during animation frames or streaming.
///
/// Returns `true` when `window.set_window_title` was invoked.
pub(crate) fn sync_window_title(window: &mut Window, title: &str) -> bool {
    let window_id = window.window_handle().window_id();
    let current = window.window_title();
    let mut cache = LAST_SYNCED_TITLES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let cached_matches = cache.get(&window_id).is_some_and(|last| last == title);
    let platform_matches = current == title;
    // Windows and Linux GPUI backends do not implement PlatformWindow::get_title
    // and return an empty string; the per-window cache prevents redundant calls
    // on every frame there as well.
    if cached_matches && (platform_matches || current.is_empty()) {
        return false;
    }
    let updated = if !platform_matches {
        window.set_window_title(title);
        true
    } else {
        false
    };
    cache.insert(window_id, title.to_owned());
    updated
}

#[cfg(test)]
pub(crate) fn synced_title(window: &Window) -> Option<String> {
    let platform = window.window_title();
    if !platform.is_empty() {
        return Some(platform);
    }
    let window_id = window.window_handle().window_id();
    LAST_SYNCED_TITLES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&window_id)
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use natsu_core::i18n::{Locale, locale, set_locale};

    struct LocaleGuard(Locale);

    impl LocaleGuard {
        fn set(next: Locale) -> Self {
            let prev = locale();
            set_locale(next);
            Self(prev)
        }
    }

    impl Drop for LocaleGuard {
        fn drop(&mut self) {
            set_locale(self.0);
        }
    }

    #[test]
    fn window_title_migrates_and_round_trips_preferences() {
        use crate::settings::Preferences;
        for json in [
            r#"{"sounds":false}"#,
            r#"{"sounds":false,"window_title":"unknown"}"#,
            r#"{"sounds":false,"window_title":null}"#,
        ] {
            let prefs: Preferences = serde_json::from_str(json).unwrap();
            assert_eq!(prefs.window_title, "project");
            assert!(!prefs.sounds);
        }
        for mode in ["full", "project", "type"] {
            let prefs = Preferences {
                window_title: mode.into(),
                ..Default::default()
            };
            let saved = serde_json::to_string(&prefs).unwrap();
            assert_eq!(
                serde_json::from_str::<Preferences>(&saved)
                    .unwrap()
                    .window_title,
                mode
            );
        }
    }

    #[test]
    fn window_title_redacts_before_formatting() {
        let secret = || panic!("private name requested");
        assert_eq!(
            Mode::Project.session(r"C:\private\demo", secret),
            "demo — Natsu"
        );
        assert_eq!(Mode::Project.session("", secret), "Session — Natsu");
        assert_eq!(
            Mode::Type.session("/private/demo", secret),
            "Session — Natsu"
        );
        assert_eq!(
            Mode::Full.session("/private/demo", || "Chat".into()),
            "Chat — demo — Natsu"
        );
        assert_eq!(
            Mode::Full.quick("/private/demo"),
            "Quick Composer — demo — Natsu"
        );
        assert_eq!(Mode::Type.quick("/private/demo"), "Quick Composer — Natsu");
        assert_eq!(Mode::Project.quick(""), "Quick Composer — Natsu");
        let _guard = LocaleGuard::set(Locale::ZhCn);
        assert_eq!(Mode::Type.session("demo", secret), "会话 — Natsu");
    }

    #[test]
    fn format_title_joins_non_empty_segments_with_app_name() {
        assert_eq!(
            format_title(&["Fix login bug", "natsu"]),
            "Fix login bug — natsu — Natsu"
        );
        assert_eq!(
            format_title(&["General", "Settings"]),
            "General — Settings — Natsu"
        );
        assert_eq!(format_title(&["Inbox"]), "Inbox — Natsu");
    }

    #[test]
    fn format_title_filters_empty_and_whitespace_segments() {
        assert_eq!(format_title(&[]), "Natsu");
        assert_eq!(format_title(&["", "   ", "\t\n\r"]), "Natsu");
        assert_eq!(
            format_title(&["", "  Project Alpha  ", ""]),
            "Project Alpha — Natsu"
        );
        assert_eq!(
            format_title(&["Chat title", "   ", "Project"]),
            "Chat title — Project — Natsu"
        );
    }

    #[test]
    fn format_title_collapses_newlines_and_control_characters() {
        assert_eq!(
            format_title(&["Line one\nLine two\r\n\tLine three\x00!", "my\nrepo"]),
            "Line one Line two Line three ! — my repo — Natsu"
        );
    }

    #[test]
    fn format_title_truncates_overlong_ascii_and_cjk_segments() {
        let long_ascii = "a".repeat(120);
        let formatted_ascii = format_title(&[&long_ascii, "repo"]);
        let first_ascii = formatted_ascii.split(SEPARATOR).next().unwrap();
        assert_eq!(first_ascii.chars().count(), MAX_SEGMENT_CHARS);
        assert!(first_ascii.ends_with('…'));
        assert!(formatted_ascii.ends_with(" — repo — Natsu"));

        let long_cjk = "测试超长会话标题内容".repeat(15);
        let formatted_cjk = format_title(&[&long_cjk]);
        let first_cjk = formatted_cjk.split(SEPARATOR).next().unwrap();
        assert_eq!(first_cjk.chars().count(), MAX_SEGMENT_CHARS);
        assert!(first_cjk.ends_with('…'));
        assert!(formatted_cjk.ends_with(" — Natsu"));
    }

    #[test]
    fn format_title_deduplicates_trailing_app_name() {
        assert_eq!(format_title(&["Natsu"]), "Natsu");
        assert_eq!(format_title(&["  Natsu  ", "Natsu"]), "Natsu");
        assert_eq!(format_title(&["Settings", "Natsu"]), "Settings — Natsu");
        assert_eq!(
            format_title(&["Fix bug", "natsu"]),
            "Fix bug — natsu — Natsu"
        );
    }

    #[test]
    fn format_title_respects_en_and_zh_cn_localization() {
        let _guard = LocaleGuard::set(Locale::En);
        assert_eq!(
            format_title(&[tr("Appearance"), tr("Setup")]),
            "Appearance — Setup — Natsu"
        );
        assert_eq!(
            format_title(&[tr("General"), tr("Settings")]),
            "General — Settings — Natsu"
        );
        assert_eq!(format_title(&[tr("Search")]), "Search — Natsu");
        assert_eq!(format_title(&[tr("Inbox")]), "Inbox — Natsu");
        assert_eq!(format_title(&["Nova", tr("Monos")]), "Nova — Monos — Natsu");
        assert_eq!(
            format_title(&[tr("Quick Composer"), "natsu"]),
            "Quick Composer — natsu — Natsu"
        );

        set_locale(Locale::ZhCn);
        assert_eq!(
            format_title(&[tr("Appearance"), tr("Setup")]),
            "外观 — 初始化设置 — Natsu"
        );
        assert_eq!(
            format_title(&[tr("General"), tr("Settings")]),
            "通用 — 设置 — Natsu"
        );
        assert_eq!(format_title(&[tr("Search")]), "搜索 — Natsu");
        assert_eq!(format_title(&[tr("Inbox")]), "收件箱 — Natsu");
        assert_eq!(format_title(&["Nova", tr("Monos")]), "Nova — Mono — Natsu");
        assert_eq!(
            format_title(&[tr("Quick Composer"), "natsu"]),
            "快速输入框 — natsu — Natsu"
        );
    }

    #[gpui::test]
    fn sync_window_title_updates_and_debounces_matching_title(cx: &mut gpui::TestAppContext) {
        let handle = cx.open_window(gpui::size(gpui::px(800.), gpui::px(600.)), |window, _| {
            assert!(sync_window_title(window, &format_title(&["Inbox"])));
            gpui::EmptyView
        });

        handle
            .update(cx, |_, window, _| {
                assert_eq!(synced_title(window).as_deref(), Some("Inbox — Natsu"));
                // Repeated sync with the same title is a no-op.
                assert!(!sync_window_title(window, "Inbox — Natsu"));
                assert_eq!(synced_title(window).as_deref(), Some("Inbox — Natsu"));
                // Sync with a new title updates the window.
                assert!(sync_window_title(
                    window,
                    &format_title(&["General", "Settings"])
                ));
                assert_eq!(
                    synced_title(window).as_deref(),
                    Some("General — Settings — Natsu")
                );
            })
            .unwrap();
    }
}
