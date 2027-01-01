//! After a merge from the Inbox: offer to delete the local worktree the pull
//! request came from, naming everything that would be lost with it.
use super::*;
use gpui::{AnyElement, FontWeight, Role, SharedString, Stateful, Window, div, prelude::*, rgb};
use natsu_core::i18n::tr_fmt;
use natsu_core::merged_worktree::{Cleanup, Confirmed, Refused};

/// What the user confirmed, exactly as the dialog showed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub shown: Cleanup,
    pub confirmed: Confirmed,
    /// Archive the sessions of the deleted worktree.
    pub archive: bool,
}

pub(super) struct Dialog {
    shown: Cleanup,
    reference: String,
    confirmed: Confirmed,
    running: bool,
    error: Option<String>,
    /// One per [`Stop`], for Tab and Return.
    focus: [FocusHandle; 5],
    /// Dialog root focus handle for `modal::dialog_shell_base`.
    dialog_focus: FocusHandle,
    /// Take the focus on the next frame.
    opened: bool,
}

/// The places Tab goes to, in order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    Changes,
    Commits,
    Keep,
    Delete,
    Archive,
}

impl Dialog {
    pub(super) fn new(shown: Cleanup, reference: String, cx: &mut App) -> Self {
        Self {
            shown,
            reference,
            confirmed: Confirmed::default(),
            running: false,
            error: None,
            focus: std::array::from_fn(|_| cx.focus_handle()),
            dialog_focus: cx.focus_handle(),
            opened: true,
        }
    }

    /// Every loss that needs an answer has one, and Git allows it.
    fn can_delete(&self) -> bool {
        !self.running
            && self.shown.locked.is_none()
            && (self.shown.changes.is_empty() || self.confirmed.changes)
            && (self.shown.commits.is_empty() || self.confirmed.commits)
    }

    fn stops(&self) -> Vec<Stop> {
        let asks = self.shown.locked.is_none();
        [
            (Stop::Changes, asks && !self.shown.changes.is_empty()),
            (Stop::Commits, asks && !self.shown.commits.is_empty()),
            (Stop::Keep, true),
            (Stop::Delete, self.can_delete()),
            (Stop::Archive, self.can_delete()),
        ]
        .into_iter()
        .filter_map(|(stop, there)| there.then_some(stop))
        .collect()
    }

    fn step(&self, back: bool, window: &mut Window, cx: &mut App) {
        let stops = self.stops();
        let at = stops
            .iter()
            .position(|stop| self.focus[*stop as usize].is_focused(window));
        let next = match (at, back) {
            (Some(at), false) => (at + 1) % stops.len(),
            (Some(at), true) => (at + stops.len() - 1) % stops.len(),
            (None, _) => stops
                .iter()
                .position(|stop| *stop == Stop::Keep)
                .unwrap_or(0),
        };
        window.focus(&self.focus[stops[next] as usize], cx);
    }
}

/// A heading and every line below it. Long lists scroll, they are not cut.
fn list(id: &'static str, title: impl Into<SharedString>, lines: &[String]) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(12.))
                .line_height(px(17.))
                .child(title.into()),
        )
        .child(
            div()
                .id(id)
                .debug_selector(move || id.into())
                .max_h(px(96.))
                .overflow_y_scroll()
                .rounded(px(6.))
                .bg(content(0.05))
                .px(px(8.))
                .py(px(5.))
                .text_size(px(11.))
                .font_family(crate::fonts::mono())
                .text_color(content(0.8))
                .child(SharedString::from(lines.join("\n"))),
        )
}

impl Inbox {
    /// A merge from here is done. Look for its worktree without holding
    /// anything up; without one, nothing is shown.
    pub(super) fn offer_cleanup(&mut self, item: Item, cx: &mut Context<Self>) {
        let service = self.service.clone();
        let reference = item.reference();
        let work = cx
            .background_executor()
            .spawn(async move { service.merged_worktree(&item) });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                match found {
                    Ok(Some(shown)) if this.cleanup.is_none() => {
                        this.cleanup = Some(Dialog::new(shown, reference, cx));
                    }
                    Ok(_) => return,
                    Err(error) => {
                        this.action_notice = Some(tr_fmt(
                            "Couldn't look for the merged worktree: {error}",
                            &[("error", &error)],
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn keep_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cleanup.as_ref().is_some_and(|c| !c.running) {
            self.cleanup = None;
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn delete_worktree(&mut self, archive: bool, cx: &mut Context<Self>) {
        let Some(dialog) = self.cleanup.as_mut().filter(|c| c.can_delete()) else {
            return;
        };
        dialog.running = true;
        dialog.error = None;
        cx.emit(Event::CleanUpWorktree(Box::new(Request {
            shown: dialog.shown.clone(),
            confirmed: dialog.confirmed,
            archive,
        })));
        cx.notify();
    }

    /// `Ok(Some(error))` when only the branch could not be deleted.
    pub(crate) fn finish_cleanup(
        &mut self,
        result: Result<Option<String>, Refused>,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &mut self.cleanup else {
            return;
        };
        dialog.running = false;
        let notice = match result {
            Ok(None) => tr("Worktree and branch deleted.").into(),
            Ok(Some(error)) => tr_fmt(
                "The worktree was deleted, but its branch was kept: {error}",
                &[("error", &error)],
            ),
            Err(Refused::Changed(None)) => {
                tr("Nothing was deleted: the worktree is gone or has another branch now.").into()
            }
            Err(refused) => {
                dialog.error = Some(match refused {
                    Refused::Changed(now) => {
                        if let Some(now) = now {
                            dialog.shown = *now;
                        }
                        dialog.confirmed = Confirmed::default();
                        tr("Nothing was deleted, because the worktree changed in the meantime. Check it again.").into()
                    }
                    Refused::Git(error) => error,
                    // The buttons are off in both cases.
                    Refused::Locked | Refused::Unconfirmed => tr("Nothing was deleted.").into(),
                });
                cx.notify();
                return;
            }
        };
        self.cleanup = None;
        self.action_notice = Some(notice);
        cx.notify();
    }

    pub(super) fn cleanup_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.cleanup.as_mut()?;
        if std::mem::take(&mut dialog.opened) {
            window.focus(&dialog.focus[Stop::Keep as usize], cx);
        }
        let dialog = self.cleanup.as_ref()?;
        let shown = &dialog.shown;
        let can_delete = dialog.can_delete();
        let focus = |stop: Stop, button: Stateful<gpui::Div>| {
            button
                .track_focus(&dialog.focus[stop as usize])
                .border_2()
                .border_color(gpui::transparent_black())
                .focus(|s| s.border_color(content(0.8)))
        };
        type ToggleFn = std::rc::Rc<dyn Fn(bool, &mut Window, &mut App)>;
        let confirm =
            |stop: Stop, id: &'static str, label: String, on: bool, on_toggle: ToggleFn| {
                focus(
                    stop,
                    crate::a11y::a11y_checkbox(
                        id,
                        SharedString::from(label.clone()),
                        on,
                        move |next, window, cx| on_toggle(next, window, cx),
                    )
                    .debug_selector(move || id.into())
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .hover(|s| s.bg(content(0.06)))
                    .child(
                        div()
                            .size(px(14.))
                            .flex_shrink_0()
                            .rounded(px(3.))
                            .border_1()
                            .border_color(content(0.35))
                            .when(on, |d| d.child(icon("check", 12.))),
                    )
                    .child(div().flex_1().min_w_0().child(label)),
                )
            };
        let warning = || {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(warning_ink().opacity(0.35))
        };
        let locked = shown.locked.as_ref().map(|reason| {
            warning().child(
                div()
                    .debug_selector(|| "merged-worktree-locked".into())
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .child(if reason.is_empty() {
                        tr("This worktree is locked, so it can't be deleted. Unlock it with “git worktree unlock” first.").to_owned()
                    } else {
                        tr_fmt(
                            "This worktree is locked, so it can't be deleted: {reason}. Unlock it with “git worktree unlock” first.",
                            &[("reason", reason)],
                        )
                    }),
            )
        });
        let asks = shown.locked.is_none();
        let commits = (!shown.commits.is_empty()).then(|| {
            warning()
                .child(list(
                    "merged-worktree-commits",
                    if shown.commits.len() == 1 {
                        tr("One commit was not in the pull request. It may exist only on this computer.")
                            .to_owned()
                    } else {
                        tr_fmt(
                            "{count} commits were not in the pull request. They may exist only on this computer.",
                            &[("count", &shown.commits.len())],
                        )
                    },
                    &shown.commits,
                ))
                .when(asks, |d| {
                    let entity = cx.weak_entity();
                    d.child(confirm(
                        Stop::Commits,
                        "merged-worktree-drop-commits",
                        tr("Delete these commits permanently").into(),
                        dialog.confirmed.commits,
                        std::rc::Rc::new(move |next, _, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                if let Some(c) = this.cleanup.as_mut().filter(|c| !c.running) {
                                    c.confirmed.commits = next;
                                    cx.notify();
                                }
                            });
                        }),
                    ))
                })
        });
        let changes = (!shown.changes.is_empty()).then(|| {
            warning()
                .child(list(
                    "merged-worktree-changes",
                    tr("Uncommitted changes and untracked files"),
                    &shown.changes,
                ))
                .when(asks, |d| {
                    let entity = cx.weak_entity();
                    d.child(confirm(
                        Stop::Changes,
                        "merged-worktree-drop-changes",
                        tr("Discard these changes and files").into(),
                        dialog.confirmed.changes,
                        std::rc::Rc::new(move |next, _, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                if let Some(c) = this.cleanup.as_mut().filter(|c| !c.running) {
                                    c.confirmed.changes = next;
                                    cx.notify();
                                }
                            });
                        }),
                    ))
                })
        });
        let ignored = (!shown.ignored.is_empty()).then(|| {
            list(
                "merged-worktree-ignored",
                tr("Files Git ignores are deleted too. Copy out any you still need."),
                &shown.ignored,
            )
        });
        let actions = crate::modal::actions()
            .flex_wrap()
            .child(
                focus(
                    Stop::Keep,
                    crate::modal::disabled(
                        crate::modal::ghost_button("merged-worktree-keep", tr("Keep worktree")),
                        dialog.running,
                    ),
                )
                .debug_selector(|| "merged-worktree-keep".into())
                .on_click(cx.listener(|this, _, window, cx| this.keep_worktree(window, cx))),
            )
            .child(
                focus(
                    Stop::Delete,
                    crate::modal::disabled(
                        crate::modal::danger_ghost_button(
                            "merged-worktree-delete",
                            tr("Delete worktree and branch"),
                        ),
                        !can_delete,
                    ),
                )
                .debug_selector(|| "merged-worktree-delete".into())
                .on_click(cx.listener(|this, _, _, cx| this.delete_worktree(false, cx))),
            )
            .child(
                focus(
                    Stop::Archive,
                    crate::modal::disabled(
                        crate::modal::danger_button(
                            "merged-worktree-archive",
                            if dialog.running {
                                tr("Deleting…")
                            } else {
                                tr("Delete and archive its sessions")
                            },
                        ),
                        !can_delete,
                    ),
                )
                .debug_selector(|| "merged-worktree-archive".into())
                .on_click(cx.listener(|this, _, _, cx| this.delete_worktree(true, cx))),
            );
        let card = crate::modal::card().w(px(540.)).child(
            crate::modal::card_body()
                .child(crate::modal::title(tr("Delete the merged worktree?")))
                .child(
                    div()
                        .id("merged-worktree-details")
                        .mt(px(6.))
                        .max_h(px(420.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(crate::modal::body(tr_fmt(
                            "{pr} is merged. This deletes its worktree and the local branch “{branch}”. Its sessions are kept.",
                            &[("pr", &dialog.reference), ("branch", &shown.branch)],
                        )))
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(0.65))
                                .child(shown.path.clone()),
                        )
                        .children(locked)
                        .children(commits)
                        .children(changes)
                        .children(ignored),
                )
                .children(dialog.error.clone().map(|error| {
                    div()
                        .id("merged-worktree-error")
                        .role(Role::Alert)
                        .mt(px(8.))
                        .text_size(px(12.))
                        .text_color(rgb(0xf87171))
                        .child(error)
                }))
                .child(actions),
        );
        let weak = cx.weak_entity();
        Some(
            crate::modal::dialog_shell_base(
                "merged-worktree-dialog",
                tr("Delete the merged worktree?"),
                &dialog.dialog_focus,
            )
            .debug_selector(|| "merged-worktree-dialog".into())
            .key_context("Prompt")
            .size_full()
            .on_action(
                cx.listener(|this, _: &crate::shell::DismissMenu, window, cx| {
                    cx.stop_propagation();
                    this.keep_worktree(window, cx);
                }),
            )
            // The workspace binds Tab too, and would move the focus behind
            // the dialog.
            .on_action(
                cx.listener(|this, _: &crate::shell::FocusNext, window, cx| {
                    cx.stop_propagation();
                    this.step_cleanup(false, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::shell::FocusPrevious, window, cx| {
                    cx.stop_propagation();
                    this.step_cleanup(true, window, cx);
                }),
            )
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => this.keep_worktree(window, cx),
                    "tab" => this.step_cleanup(event.keystroke.modifiers.shift, window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(crate::modal::overlay(
                "merged-worktree",
                card,
                move |window, cx| {
                    let _ = weak.update(cx, |this, cx| this.keep_worktree(window, cx));
                },
            ))
            .into_any_element(),
        )
    }

    fn step_cleanup(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = &self.cleanup {
            dialog.step(back, window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
