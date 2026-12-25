//! What to offer for an agent CLI that is not installed: the vendor's own
//! command, run after confirmation, and its instructions. First-launch setup
//! and Settings > Providers share it, so the two never disagree.
use crate::command_run::{self, Request, Then};
use crate::settings::widgets::secondary_button;
use crate::theme::*;
use gpui::{AnyElement, App, Entity, EventEmitter, Global, SharedString, Window, prelude::*};
use natsu_core::accounts::{self, AuthAction};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::provider::{self, Kind};
use std::{rc::Rc, sync::Arc};

/// Tells the pages that list agents that one was installed.
pub(crate) struct Installs;
pub(crate) struct Installed;
impl EventEmitter<Installed> for Installs {}
struct Shared(Entity<Installs>);
impl Global for Shared {}
pub(crate) fn events(cx: &mut App) -> Entity<Installs> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let events = cx.new(|_| Installs);
    cx.set_global(Shared(events.clone()));
    events
}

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

/// Install it here, or open the vendor's instructions.
pub(crate) fn actions(kind: Kind, place: &'static str) -> Vec<AnyElement> {
    let Some(install) = kind.install() else {
        return Vec::new();
    };
    let mut actions = Vec::new();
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
    if install.command.is_some() {
        actions.push(
            secondary_button(
                SharedString::from(format!("{place}-install-{}", kind.id())),
                title(kind),
                false,
                false,
            )
            .debug_selector(move || format!("{place}-install-{}", kind.id()))
            .child(tr("Install…"))
            .on_click(move |_, window, cx| confirm(kind, window, cx))
            .into_any_element(),
        );
    }
    actions
}

fn title(kind: Kind) -> String {
    tr_fmt("Install {provider}", &[("provider", &kind.label())])
}

fn confirm(kind: Kind, window: &mut Window, cx: &mut App) {
    let Some(install) = kind.install() else {
        return;
    };
    let Some(command) = install.command else {
        return;
    };
    let signs_in = accounts::login_arguments(kind, AuthAction::SignIn).is_some();
    command_run::open(
        Request {
            title: title(kind).into(),
            subject: kind.label().into(),
            command,
            page: install.page,
            program: Arc::new(move || install.program().map_err(str::to_owned)),
            check: Arc::new(move || provider::found_after_install(kind)),
            succeeded: Rc::new(|cx| events(cx).update(cx, |_, cx| cx.emit(Installed))),
            next: signs_in.then(|| {
                let sign_in: Then = Rc::new(move |_, cx| {
                    if let Some(center) = crate::accounts::get(cx) {
                        center.update(cx, |center, cx| {
                            center.begin_auth(kind, accounts::DEFAULT, AuthAction::SignIn, None, cx)
                        });
                    }
                });
                (tr("Sign in…").into(), sign_in)
            }),
        },
        window,
        cx,
    );
}
