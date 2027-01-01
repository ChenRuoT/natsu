//! Derive focus guidance from the installed keymap, including user overrides.
use gpui::{Action, App, SharedString};
use natsu_core::i18n::{tr, tr_fmt};

fn shortcut(action: &dyn Action, cx: &App) -> Option<String> {
    let bindings = cx.key_bindings();
    let map = bindings.borrow();
    let binding = map.bindings_for_action(action).next_back()?;
    Some(crate::settings::shortcut_label(
        &binding.keystrokes().first()?.unparse(),
    ))
}

/// Keybinding string for `ToggleTabMovesFocus` in GPUI's keymap syntax.
pub(crate) fn tab_moves_focus_keybinding() -> &'static str {
    if cfg!(target_os = "macos") {
        "ctrl-shift-m"
    } else {
        "ctrl-m"
    }
}

pub(crate) fn code_editor_aria_description(tab_moves_focus: bool, cx: &App) -> SharedString {
    let Some(toggle) = shortcut(&crate::input::ToggleTabMovesFocus, cx) else {
        return disabled_status(tab_moves_focus);
    };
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
pub(crate) fn code_editor_status_hint(tab_moves_focus: bool, cx: &App) -> SharedString {
    let Some(toggle) = shortcut(&crate::input::ToggleTabMovesFocus, cx) else {
        return disabled_status(tab_moves_focus);
    };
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

fn disabled_status(moves: bool) -> SharedString {
    if moves {
        tr("Tab moves focus · F6: switch region")
    } else {
        tr("Tab indents · F6: switch region")
    }
    .into()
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

pub(crate) fn terminal_hint(cx: &App) -> Option<SharedString> {
    shortcut(&crate::terminal::LeaveFocus, cx).map(|key| {
        tr_fmt(
            "Press {key} to move focus out of the terminal.",
            &[("key", &key)],
        )
        .into()
    })
}
