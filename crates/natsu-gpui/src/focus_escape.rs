//! Shared focus-escape shortcut labels, localized ARIA descriptions, and
//! lightweight visible exit hints for keyboard-capturing surfaces
//! (`CodeEditor` and `Terminal`), satisfying WCAG 2.2 SC 2.1.2 (No Keyboard
//! Trap) and Technique G21.

use crate::{right_panel::stroke, theme::content};
use gpui::{AnyElement, Keystroke, Role, SharedString, div, prelude::*, px};
use natsu_core::i18n::{tr, tr_fmt};

/// Platform-appropriate shortcut label for toggling `CodeEditor` Tab-moves-focus
/// mode (`Ctrl+Shift+M` on macOS to avoid Cocoa's `Ctrl+M` newline binding,
/// `Ctrl+M` on Windows/Linux).
pub(crate) fn tab_moves_focus_shortcut() -> &'static str {
    tab_moves_focus_shortcut_for(cfg!(target_os = "macos"))
}

pub(crate) fn tab_moves_focus_shortcut_for(macos: bool) -> &'static str {
    if macos { "Ctrl+Shift+M" } else { "Ctrl+M" }
}

/// Keybinding string for `ToggleTabMovesFocus` in GPUI's keymap syntax.
pub(crate) fn tab_moves_focus_keybinding() -> &'static str {
    if cfg!(target_os = "macos") {
        "ctrl-shift-m"
    } else {
        "ctrl-m"
    }
}

/// Localized `aria_description` for `CodeEditor`, dynamically reflecting
/// whether Tab currently indents or moves focus.
pub(crate) fn code_editor_aria_description(tab_moves_focus: bool) -> SharedString {
    code_editor_aria_description_for(tab_moves_focus, cfg!(target_os = "macos"))
}

pub(crate) fn code_editor_aria_description_for(tab_moves_focus: bool, macos: bool) -> SharedString {
    let toggle = tab_moves_focus_shortcut_for(macos);
    if tab_moves_focus {
        tr_fmt(
            "Tab moves focus. Press Tab or Shift+Tab to leave the editor, {toggle} to restore Tab indentation, or F6 / Shift+F6 to switch workspace regions.",
            &[("toggle", &toggle)],
        )
        .into()
    } else {
        tr_fmt(
            "Tab indents. Press {toggle} to switch Tab to moving focus, or press F6 / Shift+F6 to switch workspace regions.",
            &[("toggle", &toggle)],
        )
        .into()
    }
}

/// Concise visible status-bar hint for `FileEditor::status_footer`.
pub(crate) fn code_editor_status_hint(tab_moves_focus: bool) -> SharedString {
    let toggle = tab_moves_focus_shortcut();
    if tab_moves_focus {
        tr_fmt("Tab moves focus ({toggle})", &[("toggle", &toggle)]).into()
    } else {
        tr_fmt(
            "{toggle}: Tab moves focus · F6: switch region",
            &[("toggle", &toggle)],
        )
        .into()
    }
}

/// Localized accessible label for an embedded `Terminal`, including its title
/// when present or falling back to `"Terminal"`.
pub(crate) fn terminal_aria_label(title: &str) -> SharedString {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        tr("Terminal").into()
    } else {
        tr_fmt("Terminal: {title}", &[("title", &trimmed)]).into()
    }
}

/// Localized `aria_description` for an embedded `Terminal`.
pub(crate) fn terminal_aria_description() -> SharedString {
    tr("Press F6 or Shift+F6 to move focus out of the terminal.").into()
}

/// Concise visible exit hint displayed when an embedded `Terminal` has focus.
pub(crate) fn terminal_escape_hint() -> SharedString {
    tr("F6 / Shift+F6 to leave terminal").into()
}

/// Lightweight visible footer bar rendered inside terminal host containers
/// while the hosted terminal is focused so keyboard users can see the exit
/// shortcut without hovering.
pub(crate) fn terminal_escape_hint_bar(id: impl Into<gpui::ElementId>) -> AnyElement {
    let hint = terminal_escape_hint();
    div()
        .id(id)
        .debug_selector(|| "terminal-escape-hint".into())
        .role(Role::Note)
        .aria_label(hint.clone())
        .h(px(20.))
        .flex_shrink_0()
        .min_w_0()
        .flex()
        .items_center()
        .justify_end()
        .px_2p5()
        .border_t_1()
        .border_color(stroke())
        .text_size(px(10.))
        .line_height(px(14.))
        .text_color(content(0.45))
        .child(div().min_w_0().truncate().child(hint))
        .into_any_element()
}

/// Returns `true` when `keystroke` is bare `F6` or `Shift+F6` (no `Ctrl`,
/// `Alt`, or `Cmd`/`Super` modifiers), which is reserved by default for
/// workspace region focus escape rather than forwarded to the terminal PTY.
pub(crate) fn is_terminal_focus_escape_keystroke(keystroke: &Keystroke) -> bool {
    keystroke.key.eq_ignore_ascii_case("f6")
        && !keystroke.modifiers.control
        && !keystroke.modifiers.alt
        && !keystroke.modifiers.platform
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Modifiers;
    use natsu_core::i18n::{Locale, set_locale};

    #[test]
    fn platform_shortcut_labels_match_conventions() {
        assert_eq!(tab_moves_focus_shortcut_for(false), "Ctrl+M");
        assert_eq!(tab_moves_focus_shortcut_for(true), "Ctrl+Shift+M");
    }

    #[test]
    fn code_editor_and_terminal_copy_localize_in_english_and_chinese() {
        set_locale(Locale::En);
        let indent_en = code_editor_aria_description_for(false, false);
        assert!(indent_en.contains("Ctrl+M"));
        assert!(indent_en.contains("F6"));

        let focus_en = code_editor_aria_description_for(true, true);
        assert!(focus_en.contains("Ctrl+Shift+M"));
        assert!(focus_en.contains("Tab moves focus"));

        assert_eq!(terminal_aria_label(""), "Terminal");
        assert_eq!(terminal_aria_label("  zsh  "), "Terminal: zsh");
        assert!(terminal_aria_description().contains("F6"));
        assert!(terminal_escape_hint().contains("F6"));

        set_locale(Locale::ZhCn);
        let indent_zh = code_editor_aria_description_for(false, false);
        assert!(indent_zh.contains("Ctrl+M"));
        assert!(indent_zh.contains("工作区区域"));

        let focus_zh = code_editor_aria_description_for(true, true);
        assert!(focus_zh.contains("Ctrl+Shift+M"));
        assert!(focus_zh.contains("移动焦点"));

        assert_eq!(terminal_aria_label(""), "终端");
        assert_eq!(terminal_aria_label("bash"), "终端：bash");
        assert!(terminal_aria_description().contains("移出终端"));
        assert!(terminal_escape_hint().contains("移出终端"));

        set_locale(Locale::En);
    }

    #[test]
    fn terminal_focus_escape_matches_bare_and_shift_f6_only() {
        let key = |k: &str, modifiers: Modifiers| Keystroke {
            modifiers,
            key: k.into(),
            key_char: None,
        };
        assert!(is_terminal_focus_escape_keystroke(&key(
            "f6",
            Modifiers::none()
        )));
        assert!(is_terminal_focus_escape_keystroke(&key(
            "F6",
            Modifiers::shift()
        )));
        assert!(!is_terminal_focus_escape_keystroke(&key(
            "f6",
            Modifiers::control()
        )));
        assert!(!is_terminal_focus_escape_keystroke(&key(
            "f6",
            Modifiers::alt()
        )));
        assert!(!is_terminal_focus_escape_keystroke(&key(
            "f6",
            Modifiers::command()
        )));
        assert!(!is_terminal_focus_escape_keystroke(&key(
            "f5",
            Modifiers::none()
        )));
    }
}
