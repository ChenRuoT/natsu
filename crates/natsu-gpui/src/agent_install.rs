//! What to show for an agent CLI that is not installed: the vendor's own
//! command and instructions. First-launch setup and Settings > Providers share
//! it, so the two never disagree.
use crate::settings::widgets::secondary_button;
use crate::theme::*;
use gpui::{AnyElement, ClipboardItem, SharedString, prelude::*};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::provider::Kind;

/// The command and what it needs, or why there is none to show.
pub(crate) fn description(kind: Kind) -> SharedString {
    let Some(install) = kind.install() else {
        return tr("Replaced by Grok Build. An existing installation keeps working.").into();
    };
    match install.command {
        Some(command) => tr_fmt(
            "{command} · needs {tool}",
            &[("command", &command), ("tool", &install.needs)],
        )
        .into(),
        None => tr("Its vendor has no install command for this system. Follow the install guide.")
            .into(),
    }
}

/// Copy the command, and open the vendor's instructions.
pub(crate) fn actions(kind: Kind, place: &'static str) -> Vec<AnyElement> {
    let Some(install) = kind.install() else {
        return Vec::new();
    };
    let mut actions = Vec::new();
    if let Some(command) = install.command {
        actions.push(
            secondary_button(
                SharedString::from(format!("{place}-copy-install-{}", kind.id())),
                tr_fmt(
                    "Copy {provider}’s install command",
                    &[("provider", &kind.label())],
                ),
                false,
                false,
            )
            .debug_selector(move || format!("{place}-copy-install-{}", kind.id()))
            .child(icon("copy", 12.))
            .child(tr("Copy command"))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(command.into()))
            })
            .into_any_element(),
        );
    }
    actions.push(
        secondary_button(
            SharedString::from(format!("{place}-install-guide-{}", kind.id())),
            tr_fmt(
                "Open {provider}’s install guide",
                &[("provider", &kind.label())],
            ),
            false,
            false,
        )
        .child(icon("external-link", 12.))
        .child(tr("Install guide"))
        .on_click(move |_, _, cx| cx.open_url(install.page))
        .into_any_element(),
    );
    actions
}
