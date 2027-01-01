//! One dialog for "show a command, run it after confirmation, check the
//! result". Installing an agent uses it, and network setup will (#196).
//!
//! Nothing runs before the person confirms. The command then runs as its own
//! program in a visible terminal, so its questions, output and exit code are
//! real, and the check afterwards decides whether it worked.
use crate::modal::{self, disabled, ghost_button, primary_button};
use crate::terminal::{Terminal, TerminalEvent};
use crate::theme::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, Focusable, Global, Render, Role,
    SharedString, Task, Window, div, prelude::*, px,
};
use natsu_core::i18n::{tr, tr_fmt};
use std::{rc::Rc, sync::Arc};

/// The program to start, or the name of the tool it needs and didn't find.
pub(crate) type Program = Result<(String, Vec<String>), String>;
/// A step offered after the command worked.
pub(crate) type Then = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub(crate) struct Request {
    pub title: SharedString,
    /// What the command installs or sets up, by its own name.
    pub subject: SharedString,
    /// Shown, never translated.
    pub command: &'static str,
    /// The vendor's instructions.
    pub page: &'static str,
    /// Finds the program. Runs off the UI thread before the person may start.
    pub program: Arc<dyn Fn() -> Program + Send + Sync>,
    /// Whether the subject works now. Runs off the UI thread afterwards.
    pub check: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Told once the check succeeded.
    pub succeeded: Rc<dyn Fn(&mut App)>,
    /// The next step to offer then, such as signing in.
    pub next: Option<(SharedString, Then)>,
}

enum Phase {
    Confirm(Option<Program>),
    Running(Entity<Terminal>),
    Checking(Entity<Terminal>),
    Done {
        terminal: Entity<Terminal>,
        works: bool,
        code: Option<i32>,
    },
}

struct Run {
    request: Request,
    phase: Phase,
    previous_focus: Option<FocusHandle>,
    _work: Option<Task<()>>,
    _exit: Option<gpui::Subscription>,
}

pub(crate) struct CommandRun {
    run: Option<Run>,
    focus: FocusHandle,
    close_focus: FocusHandle,
}

struct Shared(Entity<CommandRun>);
impl Global for Shared {}

pub(crate) fn get(cx: &App) -> Option<Entity<CommandRun>> {
    cx.try_global::<Shared>().map(|shared| shared.0.clone())
}
pub(crate) fn install(cx: &mut App) {
    if get(cx).is_none() {
        let view = cx.new(|cx| CommandRun {
            run: None,
            focus: cx.focus_handle(),
            close_focus: cx.focus_handle().tab_stop(true),
        });
        cx.set_global(Shared(view));
    }
}
/// Shows the command and waits for the person to confirm it.
pub(crate) fn open(request: Request, window: &mut Window, cx: &mut App) {
    if let Some(view) = get(cx) {
        view.update(cx, |view, cx| view.open(request, window, cx));
    }
}
/// The dialog's title while its command runs, for the quit prompt.
pub(crate) fn running(cx: &App) -> Option<String> {
    let view = get(cx)?;
    let run = view.read(cx).run.as_ref()?;
    matches!(run.phase, Phase::Running(_)).then(|| run.request.title.to_string())
}

impl CommandRun {
    fn open(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .run
            .as_ref()
            .is_some_and(|run| matches!(run.phase, Phase::Running(_)))
        {
            return;
        }
        let program = request.program.clone();
        let work = cx.background_executor().spawn(async move { program() });
        let work = cx.spawn(async move |this, cx| {
            let program = work.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(run) = &mut this.run
                    && matches!(run.phase, Phase::Confirm(None))
                {
                    run.phase = Phase::Confirm(Some(program));
                    cx.notify();
                }
            });
        });
        self.run = Some(Run {
            request,
            phase: Phase::Confirm(None),
            previous_focus: window.focused(cx),
            _work: Some(work),
            _exit: None,
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = &mut self.run else { return };
        let Phase::Confirm(Some(Ok((program, args)))) = &run.phase else {
            return;
        };
        let (program, args) = (program.clone(), args.clone());
        let home = natsu_core::accounts::home()
            .unwrap_or_else(std::env::temp_dir)
            .to_string_lossy()
            .into_owned();
        let terminal = cx.new(|cx| Terminal::for_command(home, program, args, cx));
        run._exit = Some(cx.subscribe_in(
            &terminal,
            window,
            |this, terminal, _: &TerminalEvent, window, cx| {
                if terminal.read(cx).exited {
                    // Escape reaches the dialog again.
                    window.focus(&this.focus, cx);
                    this.check(cx);
                }
            },
        ));
        window.focus(&terminal.read(cx).focus_handle(cx), cx);
        run.phase = Phase::Running(terminal);
        cx.notify();
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        let Some(run) = &mut self.run else { return };
        let terminal = match &run.phase {
            Phase::Running(terminal) | Phase::Done { terminal, .. } => terminal.clone(),
            Phase::Confirm(_) | Phase::Checking(_) => return,
        };
        run.phase = Phase::Checking(terminal.clone());
        let check = run.request.check.clone();
        let succeeded = run.request.succeeded.clone();
        let work = cx.background_executor().spawn(async move { check() });
        run._work = Some(cx.spawn(async move |this, cx| {
            let works = work.await;
            let _ = this.update(cx, |this, cx| {
                if works {
                    // Its listeners may read this view: tell them afterwards.
                    cx.defer(move |cx| succeeded(cx));
                }
                // The dialog may be closed by now, or show another command.
                if let Some(run) = &mut this.run
                    && matches!(&run.phase, Phase::Checking(checked) if *checked == terminal)
                {
                    let code = terminal.read(cx).exit_code;
                    run.phase = Phase::Done {
                        terminal,
                        works,
                        code,
                    };
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    /// Closes the dialog. A command that still runs ends with its terminal; a
    /// check goes on, so the lists behind the dialog still learn its result.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut run) = self.run.take() {
            if matches!(run.phase, Phase::Checking(_))
                && let Some(work) = run._work.take()
            {
                work.detach();
            }
            if let Some(focus) = run.previous_focus {
                window.focus(&focus, cx);
            }
        }
        cx.notify();
    }

    fn confirm_view(
        &self,
        run: &Run,
        program: &Option<Program>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let command = run.request.command;
        let note = match program {
            Some(Err(tool)) => tr_fmt(
                "This needs {tool}, which was not found. Install it first, then try again.",
                &[("tool", tool)],
            ),
            _ => tr("Natsu runs this command from the vendor in a terminal here, where you can follow it and answer its questions.").into(),
        };
        let ready = matches!(program, Some(Ok(_)));
        let page = run.request.page;
        modal::card().w(px(480.)).child(
            modal::card_body()
                .child(modal::title(run.request.title.clone()))
                .child(modal::body(note).mt(px(6.)))
                .child(
                    div()
                        .mt(px(12.))
                        .p(px(10.))
                        .rounded(px(8.))
                        .bg(content(0.05))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(crate::fonts::mono())
                                .text_size(px(12.))
                                .child(command),
                        )
                        .child(
                            icon_button("command-run-copy", tr("Copy command"), "copy").on_click(
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(command.into()))
                                },
                            ),
                        ),
                )
                .child(
                    modal::actions()
                        .child(
                            ghost_button("command-run-guide", tr("Install guide"))
                                .cursor_pointer()
                                .on_click(move |_, _, cx| cx.open_url(page)),
                        )
                        .child(div().flex_1())
                        .child(self.close_button(tr("Cancel"), cx))
                        .child(
                            disabled(
                                primary_button("command-run-start", tr("Run Command")),
                                !ready,
                            )
                            .debug_selector(|| "command-run-start".into())
                            .when(ready, |d| {
                                d.on_click(
                                    cx.listener(|this, _, window, cx| this.start(window, cx)),
                                )
                            }),
                        ),
                ),
        )
    }

    fn close_button(
        &self,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        ghost_button("command-run-close", label)
            .track_focus(&self.close_focus)
            .tab_index(0)
            .focus_visible(|s| s.border_1().border_color(crate::theme::accent_color()))
            .debug_selector(|| "command-run-close".into())
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
    }

    fn terminal_view(
        &self,
        run: &Run,
        terminal: Entity<Terminal>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let subject = [("subject", &run.request.subject as &dyn std::fmt::Display)];
        let mut actions = modal::actions();
        let note: String = match &run.phase {
            Phase::Done { works: true, .. } => {
                actions = actions.child(self.close_button(tr("Done"), cx));
                if let Some((label, then)) = run.request.next.clone() {
                    actions = actions.child(
                        primary_button("command-run-next", label)
                            .debug_selector(|| "command-run-next".into())
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close(window, cx);
                                let then = then.clone();
                                window.defer(cx, move |window, cx| then(window, cx));
                            })),
                    );
                }
                tr_fmt("{subject} is ready to use.", &subject)
            }
            Phase::Checking(_) | Phase::Done { .. } => {
                let checking = matches!(run.phase, Phase::Checking(_));
                let page = run.request.page;
                actions = actions
                    .child(
                        ghost_button("command-run-guide", tr("Install guide"))
                            .cursor_pointer()
                            .on_click(move |_, _, cx| cx.open_url(page)),
                    )
                    .child(div().flex_1())
                    .child(self.close_button(tr("Close"), cx))
                    .child(
                        disabled(
                            primary_button("command-run-check", tr("Check Again")),
                            checking,
                        )
                        .debug_selector(|| "command-run-check".into())
                        .when(!checking, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| this.check(cx)))
                        }),
                    );
                match &run.phase {
                    Phase::Checking(_) => tr_fmt("Looking for {subject}…", &subject),
                    Phase::Done {
                        code: Some(code), ..
                    } if *code != 0 => tr_fmt(
                        "The command failed with exit code {code}. Nothing else was changed by Natsu.",
                        &[("code", code)],
                    ),
                    _ => tr_fmt(
                        "The command ended, but Natsu can’t find {subject} yet.",
                        &subject,
                    ),
                }
            }
            _ => {
                actions = actions.child(self.close_button(tr("Stop"), cx));
                tr("Running. Click the terminal to answer a question.").into()
            }
        };
        // The overlay wraps the card, so relative sizes have nothing to go by.
        let room = window.viewport_size();
        let width = (room.width * 0.94).min(px(760.));
        let height = (room.height - px(220.)).clamp(px(120.), px(340.));
        modal::card().w(width).child(
            modal::card_body()
                .child(modal::title(run.request.title.clone()))
                .child(
                    modal::body(note)
                        .id("command-run-status")
                        .role(Role::Status)
                        .mt(px(6.)),
                )
                .child(
                    div()
                        .mt(px(12.))
                        .h(height)
                        .rounded(px(8.))
                        .overflow_hidden()
                        .bg(content(0.04))
                        .child(terminal),
                )
                .child(actions),
        )
    }
}

impl Render for CommandRun {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(run) = self.run.as_ref() else {
            return div().into_any_element();
        };
        let busy = matches!(run.phase, Phase::Running(_));
        let card: AnyElement = match &run.phase {
            Phase::Confirm(program) => self.confirm_view(run, program, cx).into_any_element(),
            Phase::Running(terminal) | Phase::Checking(terminal) | Phase::Done { terminal, .. } => {
                self.terminal_view(run, terminal.clone(), window, cx)
                    .into_any_element()
            }
        };
        let view = cx.weak_entity();
        div()
            .id("command-run")
            .debug_selector(|| "command-run".into())
            .role(Role::Dialog)
            .aria_label(run.request.title.clone())
            .absolute()
            .inset_0()
            .track_focus(&self.focus)
            .capture_action(
                cx.listener(|this, _: &crate::terminal::LeaveFocus, window, cx| {
                    // Keep focus inside the command dialog without stopping the command.
                    window.focus(&this.close_focus, cx);
                    cx.stop_propagation();
                }),
            )
            .on_key_down(
                cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    // Only the Stop button ends a command.
                    if event.keystroke.key == "escape" && !busy {
                        this.close(window, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .child(modal::overlay("command-run", card, move |window, cx| {
                // A stray click must not discard output, let alone a command.
                let _ = view.update(cx, |this, cx| {
                    if this
                        .run
                        .as_ref()
                        .is_some_and(|run| matches!(run.phase, Phase::Confirm(_)))
                    {
                        this.close(window, cx)
                    }
                });
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Fixture {
        view: Entity<CommandRun>,
        works: Arc<AtomicBool>,
        succeeded: Rc<Cell<u32>>,
        signed_in: Rc<Cell<u32>>,
    }
    struct Root;
    impl Render for Root {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().relative().children(get(cx))
        }
    }

    fn show(cx: &mut TestAppContext, program: Program) -> (Fixture, &mut VisualTestContext) {
        cx.update(install);
        let works = Arc::new(AtomicBool::new(false));
        let (succeeded, signed_in) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let (_, cx) = cx.add_window_view(|_, _| Root);
        let (check, told, next) = (works.clone(), succeeded.clone(), signed_in.clone());
        cx.update(|window, cx| {
            open(
                Request {
                    title: "Install Example".into(),
                    subject: "Example".into(),
                    command: "example --install",
                    page: "https://example.com",
                    program: Arc::new(move || program.clone()),
                    check: Arc::new(move || check.load(Ordering::Relaxed)),
                    succeeded: Rc::new(move |_| told.set(told.get() + 1)),
                    next: Some((
                        "Sign in…".into(),
                        Rc::new(move |_, _| next.set(next.get() + 1)),
                    )),
                },
                window,
                cx,
            )
        });
        cx.run_until_parked();
        let view = cx.update(|_, cx| get(cx).unwrap());
        (
            Fixture {
                view,
                works,
                succeeded,
                signed_in,
            },
            cx,
        )
    }
    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let at = cx.debug_bounds(selector).expect(selector).center();
        cx.simulate_click(at, gpui::Modifiers::default());
        cx.run_until_parked();
    }
    fn terminal(fixture: &Fixture, cx: &mut VisualTestContext) -> Option<Entity<Terminal>> {
        fixture
            .view
            .read_with(cx, |view, _| match &view.run.as_ref()?.phase {
                Phase::Confirm(_) => None,
                Phase::Running(terminal)
                | Phase::Checking(terminal)
                | Phase::Done { terminal, .. } => Some(terminal.clone()),
            })
    }
    fn ready() -> Program {
        Ok(("example".into(), vec!["--install".into()]))
    }

    #[gpui::test]
    fn terminal_focus_stays_in_command_dialog(cx: &mut TestAppContext) {
        cx.update(crate::terminal::bind);
        let (fixture, cx) = show(cx, ready());
        click(cx, "command-run-start");
        let term = terminal(&fixture, cx).unwrap();
        cx.simulate_keystrokes("f6 shift-f6 ctrl-shift-f6");
        cx.run_until_parked();
        cx.update(|w, cx| {
            assert_eq!(term.read(cx).test_input, b"\x1b[17~\x1b[17;2~");
            assert!(fixture.view.read(cx).close_focus.is_focused(w));
            assert!(matches!(
                fixture.view.read(cx).run.as_ref().unwrap().phase,
                Phase::Running(_)
            ));
        });
    }

    #[gpui::test]
    fn cancelling_or_a_missing_tool_runs_nothing(cx: &mut TestAppContext) {
        let (fixture, cx) = show(cx, ready());
        assert!(terminal(&fixture, cx).is_none(), "it waits for the person");
        click(cx, "command-run-close");
        assert!(fixture.view.read_with(cx, |view, _| view.run.is_none()));

        let (fixture, cx) = show(cx, Err("Node.js".into()));
        click(cx, "command-run-start");
        assert!(terminal(&fixture, cx).is_none(), "the tool is missing");
        cx.simulate_keystrokes("escape");
        assert!(fixture.view.read_with(cx, |view, _| view.run.is_none()));
    }

    #[gpui::test]
    fn a_failure_keeps_the_output_and_a_later_check_can_succeed(cx: &mut TestAppContext) {
        let (fixture, cx) = show(cx, ready());
        click(cx, "command-run-start");
        cx.update(|_, cx| assert_eq!(running(cx).as_deref(), Some("Install Example")));
        // Escape belongs to the command while it runs.
        cx.simulate_keystrokes("escape");
        let shown = terminal(&fixture, cx).expect("runs");
        shown.update(cx, |terminal, cx| terminal.exit_for_test(1, cx));
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(running(cx), None));
        fixture.view.read_with(cx, |view, _| {
            assert!(matches!(
                view.run.as_ref().unwrap().phase,
                Phase::Done {
                    works: false,
                    code: Some(1),
                    ..
                }
            ))
        });
        assert_eq!(terminal(&fixture, cx), Some(shown), "its output stays");
        assert_eq!(fixture.succeeded.get(), 0);
        assert!(cx.debug_bounds("command-run-next").is_none());

        fixture.works.store(true, Ordering::Relaxed);
        click(cx, "command-run-check");
        assert_eq!(fixture.succeeded.get(), 1);
        click(cx, "command-run-next");
        assert_eq!(fixture.signed_in.get(), 1);
        assert!(fixture.view.read_with(cx, |view, _| view.run.is_none()));
    }

    #[gpui::test]
    fn closing_during_the_check_still_reports_its_result(cx: &mut TestAppContext) {
        let (fixture, cx) = show(cx, ready());
        click(cx, "command-run-start");
        let shown = terminal(&fixture, cx).expect("runs");
        fixture.works.store(true, Ordering::Relaxed);
        cx.update(|window, cx| {
            shown.update(cx, |terminal, cx| terminal.exit_for_test(0, cx));
            fixture.view.update(cx, |view, cx| {
                view.check(cx);
                assert!(matches!(
                    view.run.as_ref().unwrap().phase,
                    Phase::Checking(_)
                ));
                view.close(window, cx);
            });
        });
        cx.run_until_parked();
        assert!(fixture.view.read_with(cx, |view, _| view.run.is_none()));
        assert_eq!(fixture.succeeded.get(), 1);
    }
}
