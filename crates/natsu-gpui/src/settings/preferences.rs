//! App-wide preferences the Settings pages edit. Defaults are the React
//! app's (`settings.ts`, `appearance.ts`, `displayPrefs.ts`, `sounds.ts`).
use natsu_core::provider::Kind;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    // General
    pub sounds: bool,
    pub notifications: bool,
    pub project_notifications: serde_json::Value,
    pub notification_projects: serde_json::Value,
    pub file_tabs: String,
    pub session_tabs: String,
    pub file_word_wrap: bool,
    pub file_view_mode: String,
    pub tab_animations: bool,
    pub notes: bool,
    pub quick_composer: bool,
    /// Global search floats as a command panel instead of opening a page.
    pub search_panel: bool,
    pub working_agents: bool,
    /// `agent`, `on`, or `off`; defaults to `agent`.
    pub keep_awake: String,
    pub close_to_tray: bool,
    /// Running an action shows the terminal it runs in.
    pub action_opens_terminal: bool,
    /// Legacy: the new layout opens the terminal as a right panel tab, not a
    /// dock. Read when `terminal_placement` is unset, and kept in step with it.
    pub terminal_in_panel: bool,
    /// Where terminals open: "bottom" (the dock), "panel" (the right panel's
    /// Terminal tab) or "title" (their own title bar tabs). Empty falls back
    /// to `terminal_in_panel`.
    pub terminal_placement: String,
    /// The shell new Windows terminals start: `cmd`, `pwsh`, or empty for the
    /// usual choice (PowerShell when installed).
    pub terminal_shell: String,
    // Appearance
    /// `system`, `en` or `zh-CN`; `system` follows the desktop app, then the OS.
    pub language: String,
    #[serde(deserialize_with = "crate::window_title::deserialize_mode")]
    pub window_title: String,
    pub theme: String,
    pub wayland_window_decorations: bool,
    pub workspace_theme: String,
    // Retain the legacy inset-only key when reading and saving preferences.
    // Window materials now use the shared opacity and main-pane glass values.
    pub inset_glass: bool,
    pub accent_color: Option<String>,
    pub diff_palette: String,
    pub theme_hue: u32,
    pub theme_saturation: u32,
    // Fresh installs start lighter and more translucent (25, 30%, 15).
    // Preferences saved before that change kept the old defaults, so a saved
    // workspace without these keys reads them, not the new ones.
    #[serde(default = "legacy_dark_lightness")]
    pub theme_dark_lightness: u32,
    #[serde(default = "legacy_sidebar_opacity")]
    pub sidebar_opacity: u32,
    // Retain the saved value for compatibility; native window blur is fixed.
    #[serde(default = "legacy_sidebar_blur")]
    pub sidebar_blur: u32,
    /// The interface font: `system`, `sans` or `serif` (`natsu.uiFont`).
    pub ui_font: String,
    pub body_glass: bool,
    pub chat_background: Option<String>,
    pub chat_background_effect: String,
    pub chat_background_scope: String,
    pub chat_background_empty: u32,
    pub chat_background_session: u32,
    pub collapsed_project_rail: String,
    pub ui_scale: u32,
    pub show_excluded_files: bool,
    // Chat
    pub transcript_layout: String,
    pub anchor_prompts: bool,
    pub paced_reveal: bool,
    /// Tool groups stay closed, even while they run, until clicked open.
    pub collapse_tool_groups: bool,
    /// A finished reply folds its work under "worked for"; off keeps the
    /// text and tool groups inline.
    pub fold_finished_work: bool,
    pub follow_up: String,
    /// Which shortcut sends a chat message: "enter" or "cmd_enter".
    pub composer_send_shortcut: String,
    pub model_controls: String,
    pub autocorrect: bool,
    pub format_on_save: bool,
    pub autosave: bool,
    pub diff_view: String,
    pub composer_mascot: bool,
    /// What fills an empty session: "ink", "games" or "none".
    pub empty_session: String,
    // Providers
    pub show_remaining_usage: bool,
    pub mask_emails: bool,
    pub idle_agents: u32,
    pub claude_hooks: bool,
    /// Experimental: report Natsu instead of `sdk-cli` as Claude's entrypoint.
    pub claude_entrypoint: bool,
    pub binary_paths: HashMap<String, String>,
    pub disabled_skill_paths: Vec<String>,
    pub skill_source_paths: Vec<String>,
    pub default_provider: Option<String>,
    pub default_models: HashMap<String, String>,
    pub hidden_providers: Vec<String>,
    pub project_providers: HashMap<String, ProviderDefaults>,
    pub favorite_models: Vec<ModelChoice>,
    pub recent_models: Vec<ModelChoice>,
    pub model_picker_tab: Option<String>,
    /// The access mode new chats start with; `None` is Supervised.
    pub default_access: Option<String>,
    /// Last explicit effort choice for each provider, shared across projects.
    pub provider_efforts: HashMap<String, String>,
    /// The model for session titles, branch names, commit messages and pull
    /// requests; `None` lets each use its own harness's quick model.
    pub background_model: Option<ModelChoice>,
    /// Tier 1 failover: automatically migrate to another healthy account of the
    /// same provider when a turn hits a usage limit. Opt-in only.
    pub auto_failover_account: bool,
    /// Tier 2 failover: automatically fall back through `fallback_models` when
    /// no same-provider account is available or the provider fails. Opt-in only.
    pub auto_failover_models: bool,
    /// Ordered cross-model fallback chain used when `auto_failover_models` is on.
    pub fallback_models: Vec<ModelChoice>,
    /// Optional per-project account allowlist (`project -> ["provider:account_id"]`)
    /// restricting which accounts Tier-1 auto-failover may switch to.
    pub failover_account_whitelist: HashMap<String, Vec<String>>,
    // Monos
    pub monos: bool,
    pub rail_monos_pinned: bool,
    pub mono_menu_bar_icon: bool,
    // Archive
    pub show_archived: bool,
    // Keybindings: a changed shortcut, or `None` for a disabled one.
    pub keybindings: HashMap<String, Option<String>>,
    // Worktree setup the user allowed, by main checkout.
    pub worktree_hook_trust: HashMap<String, natsu_core::worktree_hooks::HookTrustRecord>,
}

/// THEME_DARK_LIGHTNESS_DEFAULT, SIDEBAR_OPACITY_DEFAULT and
/// SIDEBAR_BLUR_DEFAULT since the first-launch onboarding.
pub(crate) const DARK_LIGHTNESS_DEFAULT: u32 = 25;
pub(crate) const SIDEBAR_OPACITY_DEFAULT: u32 = 30;
pub(crate) const SIDEBAR_BLUR_DEFAULT: u32 = 15;
fn legacy_dark_lightness() -> u32 {
    9
}
fn legacy_sidebar_opacity() -> u32 {
    85
}
fn legacy_sidebar_blur() -> u32 {
    24
}

pub(crate) const UI_SCALE_PERCENTS: [u32; 16] = [
    50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160, 170, 180, 190, 200,
];

impl Default for Preferences {
    fn default() -> Self {
        Self {
            sounds: true,
            notifications: false,
            project_notifications: serde_json::json!({}),
            notification_projects: serde_json::json!([]),
            file_tabs: "pane".into(),
            session_tabs: "new".into(),
            file_word_wrap: true,
            file_view_mode: "preview".into(),
            tab_animations: false,
            notes: true,
            quick_composer: true,
            search_panel: false,
            working_agents: true,
            keep_awake: natsu_core::keep_awake::KeepAwakeMode::Agent.as_str().into(),
            close_to_tray: true,
            action_opens_terminal: true,
            terminal_in_panel: false,
            terminal_placement: String::new(),
            terminal_shell: String::new(),
            language: "system".into(),
            window_title: "project".into(),
            theme: "dark".into(),
            wayland_window_decorations: true,
            workspace_theme: "default".into(),
            inset_glass: true,
            accent_color: None,
            diff_palette: "default".into(),
            theme_hue: 240,
            theme_saturation: 0,
            theme_dark_lightness: DARK_LIGHTNESS_DEFAULT,
            sidebar_opacity: SIDEBAR_OPACITY_DEFAULT,
            sidebar_blur: SIDEBAR_BLUR_DEFAULT,
            ui_font: "system".into(),
            body_glass: true,
            chat_background: None,
            chat_background_effect: "none".into(),
            chat_background_scope: "all".into(),
            chat_background_empty: 24,
            chat_background_session: 24,
            collapsed_project_rail: "compact".into(),
            ui_scale: 100,
            show_excluded_files: false,
            transcript_layout: "chat".into(),
            anchor_prompts: true,
            paced_reveal: true,
            collapse_tool_groups: false,
            fold_finished_work: true,
            follow_up: "steer".into(),
            composer_send_shortcut: "enter".into(),
            model_controls: "menu".into(),
            autocorrect: false,
            format_on_save: true,
            autosave: false,
            diff_view: "editor".into(),
            composer_mascot: true,
            empty_session: "ink".into(),
            show_remaining_usage: false,
            mask_emails: true,
            idle_agents: 3,
            claude_hooks: true,
            claude_entrypoint: false,
            binary_paths: HashMap::new(),
            disabled_skill_paths: Vec::new(),
            skill_source_paths: Vec::new(),
            default_provider: None,
            default_models: HashMap::new(),
            hidden_providers: Vec::new(),
            project_providers: HashMap::new(),
            favorite_models: Vec::new(),
            recent_models: Vec::new(),
            model_picker_tab: None,
            default_access: None,
            provider_efforts: HashMap::new(),
            background_model: None,
            auto_failover_account: false,
            auto_failover_models: false,
            fallback_models: Vec::new(),
            failover_account_whitelist: HashMap::new(),
            monos: true,
            rail_monos_pinned: false,
            mono_menu_bar_icon: true,
            show_archived: false,
            keybindings: HashMap::new(),
            worktree_hook_trust: HashMap::new(),
        }
    }
}

impl Preferences {
    /// "bottom", "panel" or "title".
    pub(crate) fn terminal_placement(&self) -> &str {
        match self.terminal_placement.as_str() {
            placement @ ("bottom" | "panel" | "title") => placement,
            _ if self.terminal_in_panel => "panel",
            _ => "bottom",
        }
    }

    /// The saved default shell, if it is one the `+` menu offers.
    pub(crate) fn terminal_shell(&self) -> Option<&str> {
        match self.terminal_shell.as_str() {
            shell @ ("cmd" | "pwsh") => Some(shell),
            _ => None,
        }
    }

    pub(crate) fn set_terminal_shell(&mut self, shell: &str) {
        self.terminal_shell = shell.to_owned();
    }

    pub(crate) fn set_terminal_placement(&mut self, placement: &str) {
        self.terminal_placement = placement.to_owned();
        self.terminal_in_panel = placement == "panel";
    }

    pub(crate) fn keep_awake_mode(&self) -> natsu_core::keep_awake::KeepAwakeMode {
        natsu_core::keep_awake::KeepAwakeMode::parse(&self.keep_awake)
    }

    pub(crate) fn set_keep_awake_mode(&mut self, mode: natsu_core::keep_awake::KeepAwakeMode) {
        self.keep_awake = mode.as_str().to_owned();
    }

    pub(crate) fn apply_workspace_theme(&mut self, id: String) {
        let color: gpui::Hsla = gpui::rgb(super::palette(&id, false).surface).into();
        self.theme_hue = (color.h * 360.).round() as u32;
        self.theme_saturation = (color.s * 100.).round() as u32;
        self.theme_dark_lightness = ((color.l * 100.).round() as u32).min(30);
        self.workspace_theme = id;
    }

    /// The color settings a project copies when it gets its own theme.
    pub(crate) fn project_theme(&self) -> natsu_core::project_appearance::ProjectTheme {
        natsu_core::project_appearance::ProjectTheme {
            workspace_theme: self.workspace_theme.clone(),
            accent_color: self.accent_color.clone(),
            hue: self.theme_hue,
            saturation: self.theme_saturation,
            dark_lightness: self.theme_dark_lightness,
        }
    }

    pub(crate) fn wayland_decorations(&self, compositor: &str) -> Option<gpui::WindowDecorations> {
        (compositor == "Wayland").then_some(if self.wayland_window_decorations {
            gpui::WindowDecorations::Server
        } else {
            gpui::WindowDecorations::Client
        })
    }

    /// SettingsView's Restore defaults: the Appearance page only.
    pub(crate) fn restore_appearance(&mut self) {
        let d = Self::default();
        self.theme = d.theme;
        self.wayland_window_decorations = d.wayland_window_decorations;
        self.accent_color = d.accent_color;
        self.workspace_theme = d.workspace_theme;
        self.sidebar_opacity = d.sidebar_opacity;
        self.sidebar_blur = d.sidebar_blur;
        self.theme_hue = d.theme_hue;
        self.theme_saturation = d.theme_saturation;
        self.theme_dark_lightness = d.theme_dark_lightness;
        self.body_glass = d.body_glass;
        self.inset_glass = d.inset_glass;
        self.show_excluded_files = d.show_excluded_files;
        self.chat_background_empty = d.chat_background_empty;
        self.chat_background_session = d.chat_background_session;
        self.chat_background_scope = d.chat_background_scope;
        self.diff_palette = d.diff_palette;
        self.chat_background_effect = d.chat_background_effect;
        self.chat_background = d.chat_background;
        self.ui_scale = d.ui_scale;
        self.ui_font = d.ui_font;
        self.collapsed_project_rail = d.collapsed_project_rail;
    }

    /// UI_FONT_OPTIONS: each interface font's value and English label.
    pub(crate) const UI_FONTS: [(&'static str, &'static str); 3] = [
        ("system", "System"),
        ("sans", "Sans serif"),
        ("serif", "Serif"),
    ];

    /// The saved interface font, or `system` for anything unknown.
    pub(crate) fn ui_font(&self) -> &str {
        Self::UI_FONTS
            .iter()
            .map(|(value, _)| *value)
            .find(|value| *value == self.ui_font)
            .unwrap_or("system")
    }

    /// Which shortcut sends a chat message: `"enter"` or `"cmd_enter"`.
    pub(crate) fn composer_send_shortcut(&self) -> &str {
        match self.composer_send_shortcut.as_str() {
            "cmd_enter" => "cmd_enter",
            _ => "enter",
        }
    }

    /// Whether chat composers use `Cmd/Ctrl+Enter` to send and `Enter` for newlines.
    pub(crate) fn composer_uses_secondary_submit(&self) -> bool {
        self.composer_send_shortcut() == "cmd_enter"
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ProviderDefaults {
    pub provider: Option<String>,
    pub models: HashMap<String, String>,
    pub hidden: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ModelChoice {
    pub provider: String,
    pub model: Option<String>,
}

impl gpui::Global for Preferences {}
impl Preferences {
    /// The background model picked in Settings, if any.
    pub(crate) fn background_text_model(&self) -> Option<(Kind, Option<String>)> {
        let choice = self.background_model.as_ref()?;
        Some((Kind::parse(&choice.provider)?, choice.model.clone()))
    }
    /// Optional per-project account allowlist for Tier-1 same-provider auto-failover.
    /// Entries may be formatted as `"provider:account_id"` or `"account_id"`.
    pub(crate) fn failover_allowed_accounts(
        &self,
        project: &str,
        kind: Kind,
    ) -> Option<Vec<String>> {
        let entries = self.failover_account_whitelist.get(project)?;
        if entries.is_empty() {
            return None;
        }
        let prefix = format!("{}:", kind.id());
        let allowed: Vec<String> = entries
            .iter()
            .filter_map(|entry| {
                if let Some(id) = entry.strip_prefix(&prefix) {
                    Some(id.to_owned())
                } else if !entry.contains(':') {
                    Some(entry.clone())
                } else {
                    None
                }
            })
            .collect();
        Some(allowed)
    }
    pub(crate) fn hidden_for(&self, project: &str) -> Vec<String> {
        let mut hidden = self.hidden_providers.clone();
        if let Some(settings) = self.project_providers.get(project) {
            hidden.extend(settings.hidden.clone());
        }
        hidden.sort();
        hidden.dedup();
        hidden
    }
}

#[cfg(test)]
mod appearance_default_tests {
    use super::Preferences;

    #[test]
    fn new_appearance_defaults_apply_only_when_nothing_is_saved() {
        let fresh = Preferences::default();
        assert_eq!(
            (
                fresh.theme_dark_lightness,
                fresh.sidebar_opacity,
                fresh.sidebar_blur
            ),
            (25, 30, 15)
        );
        // Preferences saved before the change kept the old defaults.
        let saved: Preferences = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert_eq!(
            (
                saved.theme_dark_lightness,
                saved.sidebar_opacity,
                saved.sidebar_blur
            ),
            (9, 85, 24)
        );
        // Values the user saved are never replaced.
        let chosen: Preferences = serde_json::from_str(
            r#"{"theme_dark_lightness":12,"sidebar_opacity":60,"sidebar_blur":40}"#,
        )
        .unwrap();
        assert_eq!(
            (
                chosen.theme_dark_lightness,
                chosen.sidebar_opacity,
                chosen.sidebar_blur
            ),
            (12, 60, 40)
        );
        // A fresh install keeps its new defaults after its first save.
        let reopened: Preferences =
            serde_json::from_str(&serde_json::to_string(&fresh).unwrap()).unwrap();
        assert_eq!(reopened, fresh);
        // A saved workspace without preferences starts from the new defaults.
        let workspace = crate::workspace::Workspace::restore(Some("{}"), &[], "/work/app");
        assert_eq!(workspace.preferences.theme_dark_lightness, 25);
        let workspace = crate::workspace::Workspace::restore(
            Some(r#"{"preferences":{"theme":"light"}}"#),
            &[],
            "/work/app",
        );
        assert_eq!(workspace.preferences.sidebar_opacity, 85);
    }

    #[test]
    fn failover_preferences_default_off_and_respect_project_whitelist() {
        use super::{ModelChoice, Preferences};
        use natsu_core::provider::Kind;

        let fresh = Preferences::default();
        assert!(!fresh.auto_failover_account);
        assert!(!fresh.auto_failover_models);
        assert!(fresh.fallback_models.is_empty());

        let legacy: Preferences = serde_json::from_str("{}").unwrap();
        assert!(!legacy.auto_failover_account);
        assert!(!legacy.auto_failover_models);

        let mut configured = Preferences {
            auto_failover_account: true,
            auto_failover_models: true,
            fallback_models: vec![
                ModelChoice {
                    provider: "codex".into(),
                    model: Some("gpt-5.4".into()),
                },
                ModelChoice {
                    provider: "claude".into(),
                    model: None,
                },
            ],
            ..Default::default()
        };
        configured.failover_account_whitelist.insert(
            "/work/app".into(),
            vec!["claude:work".into(), "codex:team".into()],
        );
        let round_trip: Preferences =
            serde_json::from_str(&serde_json::to_string(&configured).unwrap()).unwrap();
        assert_eq!(round_trip.fallback_models, configured.fallback_models);
        assert_eq!(
            round_trip.failover_allowed_accounts("/work/app", Kind::Claude),
            Some(vec!["work".into()])
        );
        assert_eq!(
            round_trip.failover_allowed_accounts("/work/other", Kind::Claude),
            None
        );
    }

    #[test]
    fn interface_font_round_trips_and_restores_to_system() {
        let mut prefs = Preferences::default();
        assert_eq!(prefs.ui_font(), "system");
        for (font, _) in Preferences::UI_FONTS {
            prefs.ui_font = font.into();
            let saved = serde_json::to_string(&prefs).unwrap();
            let restored: Preferences = serde_json::from_str(&saved).unwrap();
            assert_eq!(restored.ui_font(), font);
        }
        prefs.ui_font = "comic".into();
        assert_eq!(prefs.ui_font(), "system", "unknown fonts fall back");
        prefs.ui_font = "serif".into();
        prefs.restore_appearance();
        assert_eq!(prefs.ui_font(), "system");
        let old: Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(old.ui_font(), "system");
    }

    #[test]
    fn composer_send_shortcut_defaults_round_trips_and_normalizes() {
        let mut prefs = Preferences::default();
        assert_eq!(prefs.composer_send_shortcut(), "enter");
        assert!(!prefs.composer_uses_secondary_submit());

        prefs.composer_send_shortcut = "cmd_enter".into();
        let saved = serde_json::to_string(&prefs).unwrap();
        let restored: Preferences = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.composer_send_shortcut(), "cmd_enter");
        assert!(restored.composer_uses_secondary_submit());

        prefs.composer_send_shortcut = "unknown".into();
        assert_eq!(prefs.composer_send_shortcut(), "enter");
        assert!(!prefs.composer_uses_secondary_submit());

        let old: Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(old.composer_send_shortcut(), "enter");
        assert!(!old.composer_uses_secondary_submit());
    }
}

#[cfg(test)]
mod decoration_tests {
    use super::Preferences;

    #[test]
    fn decoration_requests_are_scoped_to_the_wayland_backend() {
        for enabled in [true, false] {
            let prefs = Preferences {
                wayland_window_decorations: enabled,
                ..Default::default()
            };
            for compositor in ["X11", "Headless", ""] {
                assert_eq!(prefs.wayland_decorations(compositor), None);
            }
            assert_eq!(
                prefs.wayland_decorations("Wayland"),
                Some(if enabled {
                    gpui::WindowDecorations::Server
                } else {
                    gpui::WindowDecorations::Client
                })
            );
        }
    }

    #[test]
    fn decorations_default_persist_and_restore() {
        let mut prefs: Preferences = serde_json::from_str("{}").unwrap();
        assert!(prefs.wayland_window_decorations);
        prefs.wayland_window_decorations = false;
        let saved = serde_json::to_string(&prefs).unwrap();
        let mut restored: Preferences = serde_json::from_str(&saved).unwrap();
        assert!(!restored.wayland_window_decorations);
        restored.restore_appearance();
        assert!(restored.wayland_window_decorations);
    }
}
