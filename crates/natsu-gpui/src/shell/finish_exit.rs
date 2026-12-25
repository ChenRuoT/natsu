//! "Quit When Finished": the window goes away at once, and the process, with
//! its agents and the phone server, stays until their turns have ended. Then
//! Natsu quits, or installs the update that was waiting for them.
//!
//! It waits for chats, not for terminals or commands an agent left running,
//! which may never end. While the window is open it asks instead of closing it.
use super::*;
use crate::notifications::delivery::{self, Target};
use crate::notifications::platform;
use std::time::Duration;

const TICK: Duration = Duration::from_secs(5);
/// How long nothing may run before Natsu leaves. It covers the gaps between
/// the turns of a Swarm, and leaves time to answer from the phone.
const QUIET: Duration = Duration::from_secs(60);

pub(super) struct FinishExit {
    /// The updater waiting to be told to install. `None` just quits.
    install: Option<async_channel::Sender<bool>>,
    left: usize,
    quiet: Duration,
    /// The person opened the window again, so ask before it disappears.
    returned: bool,
    pub(super) leaving: bool,
    _tick: gpui::Task<()>,
}

impl Shell {
    /// Titles of this machine's chats with work that will end by itself.
    pub(super) fn unfinished_chats(&self, cx: &App) -> Vec<String> {
        self.notification_chats(cx)
            .iter()
            .map(|view| view.read(cx))
            .filter(|chat| chat.unfinished() && !chat.summary.cwd.starts_with("remote://"))
            .map(|chat| chat.display_title())
            .collect()
    }

    /// Hides the window and leaves once the running chats are done.
    pub(super) fn exit_when_finished(
        &mut self,
        install: Option<async_channel::Sender<bool>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if install.is_some() {
            self.notification_state
                .updater
                .update(cx, |updater, cx| updater.wait_for_work(cx));
        }
        let left = self.work_left(cx);
        if let Some(exit) = &mut self.finish_exit {
            // Quitting again keeps an update that already waits.
            if install.is_some() {
                exit.install = install;
            }
        } else {
            let tick = cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    if this
                        .update_in(cx, |this, window, cx| this.check_finished(window, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            });
            self.finish_exit = Some(FinishExit {
                install,
                left,
                quiet: Duration::ZERO,
                returned: false,
                leaving: false,
                _tick: tick,
            });
        }
        self.hold_schedules(true, cx);
        self.refresh_tray(window, cx);
        self.hide_until_finished(window, cx);
        cx.notify();
    }

    /// Natsu keeps running, and an update that waited stays available.
    pub(super) fn keep_running(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(exit) = self.finish_exit.take() else {
            return;
        };
        if let Some(reply) = exit.install {
            let _ = reply.try_send(false);
        }
        self.hold_schedules(false, cx);
        // Without Close to tray the icon goes away, so the window must be back.
        #[cfg(all(windows, not(test)))]
        if !self.workspace.preferences.close_to_tray {
            tray_window::show(window, cx);
        }
        self.refresh_tray(window, cx);
        cx.notify();
    }

    /// An update that could not install leaves Natsu running: bring it back,
    /// since its error shows in the window.
    pub(super) fn finish_exit_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.finish_exit.as_ref().is_some_and(|exit| exit.leaving) {
            return;
        }
        self.keep_running(window, cx);
        #[cfg(all(windows, not(test)))]
        tray_window::show(window, cx);
        #[cfg(not(all(windows, not(test))))]
        {
            window.activate_window();
            cx.activate(true);
        }
    }

    /// Closing the window while Natsu waits puts it away again.
    pub(super) fn close_until_finished(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.finish_exit.is_none() || self.unsaved_files(cx) {
            return false;
        }
        self.hide_until_finished(window, cx);
        true
    }

    pub(super) fn finish_exit_window_activated(&mut self) {
        if let Some(exit) = &mut self.finish_exit {
            exit.returned = true;
        }
    }

    fn hide_until_finished(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(exit) = &mut self.finish_exit {
            exit.returned = false;
        }
        #[cfg(all(target_os = "macos", not(test)))]
        {
            // The Dock icon brings every window back.
            let _ = window;
            cx.hide();
        }
        #[cfg(all(not(target_os = "macos"), not(test)))]
        {
            for chat in &self.detached {
                let _ = chat.update(cx, |_, window, _| window.minimize_window());
            }
            #[cfg(windows)]
            if cx.has_global::<crate::TrayIcon>() && tray_window::hide() {
                return;
            }
            window.minimize_window();
        }
        #[cfg(test)]
        let _ = (window, cx);
    }

    fn refresh_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(all(windows, not(test)))]
        self.sync_tray(window, cx);
        #[cfg(not(all(windows, not(test))))]
        let _ = (window, cx);
    }

    /// Scheduled work would keep Natsu from ever finishing. It is left
    /// unclaimed, so the next launch runs what is still within its grace.
    fn hold_schedules(&mut self, hold: bool, cx: &mut Context<Self>) {
        if let Some(monos) = self.monos.clone() {
            monos.update(cx, |monos, _| monos.hold_schedule = hold);
        }
    }

    fn work_left(&self, cx: &App) -> usize {
        self.unfinished_chats(cx).len() + self.automation_state.starting()
    }

    fn check_finished(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let left = self.work_left(cx);
        let unsaved = self.unsaved_files(cx);
        let open = cx.active_window();
        let here = open.is_some_and(|open| {
            open == window.window_handle() || self.detached.iter().any(|chat| open == **chat)
        });
        let prompted = self.quit_prompted;
        let Some(exit) = &mut self.finish_exit else {
            return;
        };
        if exit.leaving {
            return;
        }
        exit.returned |= here;
        if exit.left != left {
            exit.left = left;
            self.refresh_tray(window, cx);
            cx.notify();
        }
        let Some(exit) = &mut self.finish_exit else {
            return;
        };
        if left > 0 {
            exit.quiet = Duration::ZERO;
            return;
        }
        exit.quiet += TICK;
        // Another window in use, such as Quick Composer, may be about to
        // start something: look again.
        if exit.quiet < QUIET || exit.returned || unsaved || prompted || open.is_some() {
            return;
        }
        self.leave_now(window, cx);
    }

    /// Quits, or lets the waiting update install, which then quits.
    fn leave_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(exit) = &mut self.finish_exit else {
            return;
        };
        exit.leaving = true;
        if let Some(reply) = exit.install.take() {
            if reply.try_send(true).is_err() {
                self.finish_exit_failed(window, cx);
            }
            return;
        }
        let told = self.finished_notification().map(platform::show);
        let told = cx.background_executor().spawn(async move {
            // The notification is lost if the process ends first.
            if let Some(told) = told {
                let _ = told.recv_timeout(Duration::from_secs(3));
            }
        });
        cx.spawn(async move |_, cx| {
            told.await;
            cx.update(|cx| {
                // Quitting ends every child process, tests' own included.
                if !cfg!(test) {
                    crate::quit(cx)
                }
            });
        })
        .detach();
    }

    fn finished_notification(&self) -> Option<platform::Notification> {
        let prefs = &self.workspace.preferences;
        delivery::should_notify(
            prefs.notifications,
            self.notification_state.permission,
            self.window_active,
            true,
        )
        .then(|| platform::Notification {
            tag: Target::RunningWork.tag(0),
            subtitle: tr("Natsu has quit").into(),
            body: tr("All tasks are done.").into(),
            sound: prefs.sounds,
        })
    }

    /// The tray menu's line about what Natsu waits for.
    #[cfg_attr(any(not(windows), test), allow(dead_code))]
    pub(super) fn finish_exit_status(&self) -> Option<String> {
        let exit = self.finish_exit.as_ref()?;
        let installs = self.finish_exit_installs();
        Some(match (exit.left, installs) {
            (0, false) => tr("All tasks are done. Natsu quits soon.").into(),
            (0, true) => tr("All tasks are done. The update installs soon.").into(),
            (1, false) => tr("Natsu quits when 1 task finishes").into(),
            (1, true) => tr("The update installs when 1 task finishes").into(),
            (left, false) => tr_fmt("Natsu quits when {count} tasks finish", &[("count", &left)]),
            (left, true) => tr_fmt(
                "The update installs when {count} tasks finish",
                &[("count", &left)],
            ),
        })
    }

    fn finish_exit_installs(&self) -> bool {
        self.finish_exit
            .as_ref()
            .is_some_and(|exit| exit.install.is_some())
    }

    /// Shown while the window is open: what Natsu waits for, or, once
    /// everything is done, whether to leave.
    pub(super) fn finish_exit_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::settings::widgets::{primary_button, secondary_button};
        let exit = self.finish_exit.as_ref().filter(|exit| !exit.leaving)?;
        let done = exit.left == 0;
        let installs = self.finish_exit_installs();
        let title: SharedString = match (done, installs) {
            (true, false) => tr("All tasks are done. Quit Natsu?").into(),
            (true, true) => tr("All tasks are done. Install the update?").into(),
            (false, _) => self.finish_exit_status()?.into(),
        };
        let leave = if installs {
            tr("Install Now")
        } else {
            tr("Quit Now")
        };
        Some(
            crate::notifications::surface::glass_frame()
                .id("finish-exit")
                .debug_selector(|| "finish-exit".into())
                .role(gpui::Role::Status)
                .aria_label(title.clone())
                .child(
                    div()
                        .relative()
                        .p(px(12.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(
                            div()
                                .mt(px(4.))
                                .text_size(px(12.))
                                .text_color(content(0.6))
                                .child(tr(
                                    "Automations and habits continue the next time Natsu opens.",
                                )),
                        )
                        .child(
                            div()
                                .mt(px(12.))
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    secondary_button(
                                        "finish-exit-stay",
                                        tr("Keep Natsu Running"),
                                        false,
                                        false,
                                    )
                                    .debug_selector(|| "finish-exit-stay".into())
                                    .child(tr("Keep Natsu Running"))
                                    .on_click(cx.listener(
                                        |this, _, window, cx| this.keep_running(window, cx),
                                    )),
                                )
                                .when(done, |d| {
                                    d.child(
                                        primary_button("finish-exit-leave", leave, false)
                                            .debug_selector(|| "finish-exit-leave".into())
                                            .child(leave)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                if this.unsaved_files(cx) || this.work_left(cx) > 0
                                                {
                                                    this.request_quit(window, cx)
                                                } else {
                                                    this.leave_now(window, cx)
                                                }
                                            })),
                                    )
                                }),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    fn advance(cx: &mut TestAppContext, time: Duration) {
        cx.executor().advance_clock(time);
        cx.run_until_parked();
    }

    /// A window with a running turn, put away with the first answer of the
    /// quit prompt.
    fn waiting(cx: &mut TestAppContext) -> (gpui::WindowHandle<Shell>, i64) {
        let (window, a, _) = crate::shell::tests::window(cx);
        cx.run_until_parked();
        window
            .update(cx, |shell, window, cx| {
                shell.sessions[&a].update(cx, |chat, _| chat.busy = true);
                shell.request_quit(window, cx);
            })
            .unwrap();
        cx.simulate_prompt_answer("Quit When Finished");
        cx.run_until_parked();
        VisualTestContext::from_window(window.into(), cx).deactivate_window();
        window
            .update(cx, |shell, _, _| {
                let exit = shell.finish_exit.as_mut().expect("waits");
                assert_eq!(exit.left, 1);
                exit.returned = false;
            })
            .unwrap();
        (window, a)
    }

    fn set_busy(window: gpui::WindowHandle<Shell>, id: i64, busy: bool, cx: &mut TestAppContext) {
        window
            .update(cx, |shell, _, cx| {
                shell.sessions[&id].update(cx, |chat, _| chat.busy = busy)
            })
            .unwrap();
    }

    fn leaving(window: gpui::WindowHandle<Shell>, cx: &mut TestAppContext) -> bool {
        window
            .update(cx, |shell, _, _| {
                shell.finish_exit.as_ref().is_some_and(|exit| exit.leaving)
            })
            .unwrap()
    }

    #[gpui::test]
    fn natsu_leaves_after_a_quiet_minute_and_a_new_turn_starts_it_over(cx: &mut TestAppContext) {
        let (window, a) = waiting(cx);
        advance(cx, 3 * QUIET);
        assert!(!leaving(window, cx), "the turn is still running");
        set_busy(window, a, false, cx);
        advance(cx, QUIET - 2 * TICK);
        assert!(!leaving(window, cx));
        // A message from the phone.
        set_busy(window, a, true, cx);
        advance(cx, 2 * TICK);
        set_busy(window, a, false, cx);
        advance(cx, QUIET - 2 * TICK);
        assert!(!leaving(window, cx), "the quiet time started over");
        advance(cx, 3 * TICK);
        assert!(leaving(window, cx));
    }

    #[gpui::test]
    fn an_open_window_is_asked_and_can_keep_natsu_running(cx: &mut TestAppContext) {
        let (window, a) = waiting(cx);
        window
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        set_busy(window, a, false, cx);
        // Not the clock: an active window draws every frame of those minutes.
        for _ in 0..20 {
            window
                .update(cx, |shell, window, cx| shell.check_finished(window, cx))
                .unwrap();
        }
        assert!(!leaving(window, cx));
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("finish-exit-leave").is_some());
        let stay = visual.debug_bounds("finish-exit-stay").unwrap();
        visual.simulate_click(stay.center(), Default::default());
        window
            .update(cx, |shell, _, _| assert!(shell.finish_exit.is_none()))
            .unwrap();
    }

    #[gpui::test]
    fn a_waiting_update_installs_when_finished_or_stays_available(cx: &mut TestAppContext) {
        let (window, a, _) = crate::shell::tests::window(cx);
        cx.run_until_parked();
        for install in [true, false] {
            set_busy(window, a, true, cx);
            let (tx, rx) = async_channel::bounded(1);
            window
                .update(cx, |shell, _, cx| {
                    shell.notification_state.updater.update(cx, |_, cx| {
                        cx.emit(crate::notifications::updater::Event::ConfirmInstall(tx));
                    });
                })
                .unwrap();
            cx.run_until_parked();
            cx.simulate_prompt_answer("Install When Finished");
            cx.run_until_parked();
            assert!(rx.is_empty(), "the updater waits");
            window
                .update(cx, |shell, window, cx| {
                    if install {
                        shell.sessions[&a].update(cx, |chat, _| chat.busy = false);
                        shell.leave_now(window, cx);
                    } else {
                        shell.keep_running(window, cx);
                    }
                })
                .unwrap();
            assert_eq!(rx.try_recv(), Ok(install));
            // A failed install leaves Natsu running.
            window
                .update(cx, |shell, window, cx| shell.finish_exit_failed(window, cx))
                .unwrap();
            window
                .update(cx, |shell, _, _| assert!(shell.finish_exit.is_none()))
                .unwrap();
        }
    }
}
