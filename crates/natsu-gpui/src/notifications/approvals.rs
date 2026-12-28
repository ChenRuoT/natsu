//! Pending approval/question cards and request-level announcement bookkeeping.
use crate::theme::*;
use gpui::{Context, EventEmitter, Role, SharedString, Window, div, prelude::*, px};
use natsu_core::agent::Decision;
use natsu_core::i18n::{tr, tr_fmt};
use std::{
    collections::{HashMap, HashSet},
    time::SystemTime,
};

/// The most lines of a request a notice shows. It offers to allow only what
/// fits, because whoever answers here has not seen the chat.
const REQUEST_LINES: usize = 3;
/// The 360px notice without its borders and padding.
const REQUEST_WIDTH: f32 = 330.;
const REQUEST_SIZE: f32 = 12.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum InputKind {
    Approval,
    Question,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingInput {
    pub request_id: String,
    pub kind: InputKind,
    pub label: String,
    /// The question as the notice puts it.
    pub heading: String,
    /// What an approval would allow: the command or file, or as much as is known.
    pub request: String,
    /// Whether `request` is all of it, so that it can be allowed from here.
    pub can_allow: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SessionInputs {
    pub session_id: String,
    pub title: String,
    /// Provider key accepted by `theme::provider_icon`.
    pub provider: String,
    pub harness: String,
    /// Approvals in transcript order, followed by the pending question(s).
    pub pending: Vec<PendingInput>,
    pub inbox_ask: bool,
    pub orchestration_worker: bool,
    /// Active tab, focused pane, and focused composer must all match.
    pub conversation_focused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct InputKey {
    pub session_id: String,
    pub kind: InputKind,
    pub request_id: String,
}
impl SessionInputs {
    fn key(&self, input: &PendingInput) -> InputKey {
        InputKey {
            session_id: self.session_id.clone(),
            kind: input.kind,
            request_id: input.request_id.clone(),
        }
    }
    fn notice(&self) -> Option<&PendingInput> {
        self.pending
            .iter()
            .find(|p| p.kind == InputKind::Question)
            .or_else(|| {
                // The one the chat shows, so Open leads to what the notice says.
                self.pending.iter().find(|p| p.kind == InputKind::Approval)
            })
    }
    fn approvals(&self) -> usize {
        self.pending
            .iter()
            .filter(|p| p.kind == InputKind::Approval)
            .count()
    }
}

pub(crate) enum Action {
    OpenSession {
        session_id: String,
    },
    Decide {
        session_id: String,
        request_id: String,
        decision: Decision,
    },
}

/// Mirrors useInputNotifications: coalesce each update per session, retain
/// unannounced requests, and forget resolved keys. Mark before policy checks.
#[derive(Default)]
pub(crate) struct InputAnnouncements {
    notified: HashSet<InputKey>,
}
impl InputAnnouncements {
    pub(crate) fn reconcile(
        &mut self,
        sessions: &[SessionInputs],
    ) -> Vec<(SessionInputs, PendingInput)> {
        let pending: HashSet<_> = sessions
            .iter()
            .filter(|s| !s.inbox_ask)
            .flat_map(|s| s.pending.iter().map(|p| s.key(p)))
            .collect();
        self.notified.retain(|key| pending.contains(key));
        let mut announcements = Vec::new();
        for session in sessions.iter().filter(|s| !s.inbox_ask) {
            if let Some(input) = session
                .pending
                .iter()
                .find(|p| !self.notified.contains(&session.key(p)))
            {
                self.notified.insert(session.key(input));
                announcements.push((session.clone(), input.clone()));
            }
        }
        announcements
    }
}

#[derive(Default)]
pub(crate) struct ApprovalNotices {
    notices: Vec<(SessionInputs, PendingInput)>,
    occurred: HashMap<InputKey, SystemTime>,
}
impl EventEmitter<Action> for ApprovalNotices {}
impl ApprovalNotices {
    /// Observe pending requests from session events even while the window is
    /// occluded. Policy must retain this first observation until resolution.
    pub(crate) fn track_pending(&mut self, sessions: &[SessionInputs]) {
        let now = SystemTime::now();
        let pending: HashSet<_> = sessions
            .iter()
            .flat_map(|session| session.pending.iter().map(|input| session.key(input)))
            .collect();
        self.occurred.retain(|key, _| pending.contains(key));
        for key in pending {
            self.occurred.entry(key).or_insert(now);
        }
    }
    /// `allows` must apply known-project + agentInput project policy using the
    /// original occurrence timestamp, so resuming cannot revive muted requests.
    pub(crate) fn sync(
        &mut self,
        sessions: &[SessionInputs],
        mut allows: impl FnMut(&SessionInputs, SystemTime) -> bool,
        cx: &mut Context<Self>,
    ) {
        self.track_pending(sessions);
        let previous = std::mem::take(&mut self.notices);
        for session in sessions {
            if session.inbox_ask || session.orchestration_worker || session.conversation_focused {
                continue;
            }
            let Some(input) = session.notice() else {
                continue;
            };
            let key = session.key(input);
            let occurred = *self.occurred.entry(key).or_insert_with(SystemTime::now);
            if allows(session, occurred) {
                self.notices.push((session.clone(), input.clone()));
            }
        }
        // Shell syncs on every render; notifying unchanged notices would
        // dirty the shell again and redraw the window every frame.
        if self.notices != previous {
            cx.notify();
        }
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.notices.is_empty()
    }
}

/// Whether the notice has room for the whole request, as it will be wrapped.
fn fits(request: &str, window: &Window) -> bool {
    let mut style = window.text_style();
    style.font_family = crate::fonts::mono().into();
    window
        .text_system()
        .shape_text(
            request.to_owned().into(),
            px(REQUEST_SIZE),
            &[style.to_run(request.len())],
            Some(px(REQUEST_WIDTH)),
            None,
        )
        .is_ok_and(|lines| {
            let rows: usize = lines
                .iter()
                .map(|line| line.wrap_boundaries().len() + 1)
                .sum();
            rows <= REQUEST_LINES
        })
}

fn answer(
    name: &'static str,
    ix: usize,
    label: &'static str,
    primary: bool,
) -> gpui::Stateful<gpui::Div> {
    let mut ink = pane_fill();
    ink.a = 1.;
    div()
        .id((name, ix))
        .debug_selector(move || format!("{name}-{ix}"))
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .flex_1()
        .rounded_md()
        .px(px(10.))
        .py_1()
        .text_center()
        .text_size(px(11.))
        .map(|d| {
            if primary {
                d.bg(content(1.))
                    .text_color(ink)
                    .hover(|s| s.bg(content(0.8)))
            } else {
                d.bg(content(0.1))
                    .text_color(content(0.7))
                    .hover(|s| s.bg(content(0.2)))
            }
        })
        .child(label)
}

impl Render for ApprovalNotices {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .children(
                self.notices
                    .iter()
                    .enumerate()
                    .map(|(ix, (session, input))| {
                        let open_id = session.session_id.clone();
                        let allow_session = session.session_id.clone();
                        let show_session = session.session_id.clone();
                        let deny_session = session.session_id.clone();
                        let allow_request = input.request_id.clone();
                        let deny_request = input.request_id.clone();
                        let whole = fits(&input.request, window);
                        let can_allow = input.can_allow && whole;
                        let waiting = session.approvals();
                        super::surface::toast_frame()
                            .id(("approval-toast", ix))
                            .role(Role::Status)
                            .child(
                                div()
                                    .id(("approval-toast-open", ix))
                                    .role(Role::Button)
                                    .cursor_pointer()
                                    .px(px(14.))
                                    .py_3()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .hover(|s| s.bg(content(0.05)))
                                    .tab_index(0)
                                    .focus_visible(crate::theme::focus_ring)
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(Action::OpenSession {
                                            session_id: open_id.clone(),
                                        })
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(provider_icon(&session.provider, 16.))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .truncate()
                                                    .text_size(px(13.))
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .child(session.title.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .text_size(px(11.))
                                                    .text_color(gpui::rgb(0xffb900))
                                                    .child(
                                                        icon("circle-alert", 14.)
                                                            .text_color(gpui::rgb(0xffb900)),
                                                    )
                                                    .child(if input.kind == InputKind::Question {
                                                        tr("Question")
                                                    } else {
                                                        tr("Approval")
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap_2()
                                            .text_size(px(12.))
                                            .line_height(px(19.5))
                                            .text_color(content(0.7))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .line_clamp(3)
                                                    .child(input.heading.clone()),
                                            )
                                            .when(
                                                input.kind == InputKind::Approval && waiting > 1,
                                                |d| {
                                                    d.child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .text_color(content(0.45))
                                                            .child(tr_fmt(
                                                                "{current} of {total}",
                                                                &[
                                                                    ("current", &1),
                                                                    ("total", &waiting),
                                                                ],
                                                            )),
                                                    )
                                                },
                                            ),
                                    )
                                    .when(!input.request.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .id(("approval-toast-request", ix))
                                                .debug_selector(move || {
                                                    format!("approval-toast-request-{ix}")
                                                })
                                                .role(Role::Label)
                                                .aria_label(input.request.clone())
                                                .font_family(crate::fonts::mono())
                                                .text_size(px(REQUEST_SIZE))
                                                .line_height(px(18.))
                                                .text_color(content(0.9))
                                                // Never cut what can be allowed here,
                                                // however narrow the window is.
                                                .when(!whole, |d| {
                                                    d.line_clamp(REQUEST_LINES).text_ellipsis()
                                                })
                                                .child(SharedString::from(input.request.clone())),
                                        )
                                    })
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(content(0.4))
                                            .child(session.harness.clone()),
                                    ),
                            )
                            .when(input.kind == InputKind::Approval, |card| {
                                card.child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .border_t_1()
                                        .border_color(content(0.1))
                                        .px(px(14.))
                                        .py(px(10.))
                                        .child(
                                            answer("approval-toast-deny", ix, tr("Deny"), false)
                                                .tab_index(0)
                                                .focus_visible(crate::theme::focus_ring)
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.emit(Action::Decide {
                                                        session_id: deny_session.clone(),
                                                        request_id: deny_request.clone(),
                                                        decision: Decision::Deny,
                                                    })
                                                })),
                                        )
                                        .child(if can_allow {
                                            answer(
                                                "approval-toast-allow",
                                                ix,
                                                tr("Allow once"),
                                                true,
                                            )
                                            .tab_index(0)
                                            .focus_visible(crate::theme::focus_ring)
                                            .on_click(
                                                cx.listener(move |_, _, _, cx| {
                                                    cx.emit(Action::Decide {
                                                        session_id: allow_session.clone(),
                                                        request_id: allow_request.clone(),
                                                        decision: Decision::Allow,
                                                    })
                                                }),
                                            )
                                        } else {
                                            answer("approval-toast-show", ix, tr("Open"), true)
                                                .tab_index(0)
                                                .focus_visible(crate::theme::focus_ring)
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.emit(Action::OpenSession {
                                                        session_id: show_session.clone(),
                                                    })
                                                }))
                                        }),
                                )
                            })
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    fn session(pending: Vec<PendingInput>) -> SessionInputs {
        SessionInputs {
            session_id: "7".into(),
            title: "Tests".into(),
            provider: "claude".into(),
            harness: "Claude Code".into(),
            pending,
            inbox_ask: false,
            orchestration_worker: false,
            conversation_focused: false,
        }
    }
    fn approval(id: &str, request: &str, can_allow: bool) -> PendingInput {
        PendingInput {
            request_id: id.into(),
            kind: InputKind::Approval,
            label: "Allow Bash?".into(),
            heading: "Run a command?".into(),
            request: request.into(),
            can_allow,
        }
    }

    #[gpui::test]
    fn only_a_request_shown_whole_can_be_allowed_from_the_notice(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| ApprovalNotices::default());
        let notices = window.root(cx).unwrap();
        let decided = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = decided.clone();
        cx.update(|cx| {
            cx.subscribe(&notices, move |_, action: &Action, _| {
                seen.borrow_mut().push(match action {
                    Action::OpenSession { session_id } => format!("open {session_id}"),
                    Action::Decide {
                        request_id,
                        decision,
                        ..
                    } => format!("{decision:?} {request_id}"),
                });
            })
            .detach();
        });
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.simulate_resize(gpui::size(px(360.), px(600.)));
        let long = format!("cargo test {}", "--workspace ".repeat(30));
        for (request, complete, allow) in [
            (
                "cargo test --workspace\ndescription: Run the tests",
                true,
                true,
            ),
            // The provider did not say all that it would do.
            ("cargo test --workspace", false, false),
            ("", false, false),
            (long.as_str(), true, false),
            ("echo ok\n\n\n\n\nrm -rf .", true, false),
        ] {
            notices.update(visual, |notices, cx| {
                let pending = vec![approval("a", request, complete)];
                notices.sync(&[session(pending)], |_, _| true, cx);
            });
            visual.run_until_parked();
            assert_eq!(
                visual.debug_bounds("approval-toast-request-0").is_some(),
                !request.is_empty()
            );
            assert_eq!(
                visual.debug_bounds("approval-toast-allow-0").is_some(),
                allow,
                "{request:?}"
            );
            assert_eq!(
                visual.debug_bounds("approval-toast-show-0").is_some(),
                !allow
            );
            let deny = visual.debug_bounds("approval-toast-deny-0").unwrap();
            let other = visual
                .debug_bounds(if allow {
                    "approval-toast-allow-0"
                } else {
                    "approval-toast-show-0"
                })
                .unwrap();
            assert!(deny.right() <= other.left(), "Deny comes first");
            visual.simulate_click(other.center(), Default::default());
            assert_eq!(
                decided.borrow_mut().drain(..).collect::<Vec<_>>(),
                [if allow { "Allow a" } else { "open 7" }]
            );
        }
    }

    #[test]
    fn a_notice_shows_the_request_its_chat_shows() {
        let session = session(vec![approval("a", "ls", true), approval("b", "pwd", true)]);
        assert_eq!(session.notice().unwrap().request_id, "a");
        assert_eq!(session.approvals(), 2);
    }
}
