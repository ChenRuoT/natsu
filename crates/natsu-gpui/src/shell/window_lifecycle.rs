//! The workspace window's lifecycle: closing (or hiding to the tray),
//! quitting, reloading and coming back for another launch.
use super::*;

/// Hides and shows the workspace window for Close to tray. GPUI on Windows
/// can minimize a window but not hide it, so this calls Win32 directly.
#[cfg(all(windows, not(test)))]
pub(super) mod tray_window {
    use gpui::{App, Window};
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::{
            EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongW,
            GetWindowThreadProcessId, IsIconic, SW_HIDE, SW_RESTORE, SW_SHOW, ShowWindow,
            ShowWindowAsync, WS_EX_TOOLWINDOW,
        },
    };
    use windows_sys::core::BOOL;

    /// The workspace window's handle. GPUI's `Window` hands out no native
    /// handle here (raw-window-handle is a macOS-only dependency), so this
    /// finds this process's one top-level GPUI window that is not a tool
    /// window: Quick Composer, other popups and GPUI's message window are.
    fn workspace_window() -> Option<HWND> {
        unsafe extern "system" fn collect(hwnd: HWND, found: LPARAM) -> BOOL {
            // SAFETY: `found` is the `Vec` passed to `EnumWindows` below,
            // which calls this synchronously on the same thread.
            let found = unsafe { &mut *(found as *mut Vec<usize>) };
            if is_workspace(hwnd) {
                found.push(hwnd as usize);
            }
            1
        }
        let mut found = Vec::<usize>::new();
        unsafe { EnumWindows(Some(collect), &mut found as *mut Vec<usize> as LPARAM) };
        match found[..] {
            [only] => Some(only as HWND),
            _ => None,
        }
    }

    fn is_workspace(hwnd: HWND) -> bool {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut process) };
        if process != std::process::id() {
            return false;
        }
        let mut class = [0u16; 32];
        let length = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
        let class = String::from_utf16_lossy(&class[..length.max(0) as usize]);
        let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        class == "Zed::Window"
            && ex_style & WS_EX_TOOLWINDOW == 0
            && unsafe { GetWindow(hwnd, GW_OWNER) }.is_null()
    }

    /// Takes the window off the screen and the taskbar; its agents keep
    /// running. Posted, since this runs inside GPUI's close handling. False
    /// when the window can't be found, so the caller closes it as usual.
    pub(in crate::shell) fn hide() -> bool {
        workspace_window().is_some_and(|hwnd| unsafe { ShowWindowAsync(hwnd, SW_HIDE) } != 0)
    }

    /// Puts the hidden window back, restores it if minimized and focuses it.
    pub(in crate::shell) fn show(window: &Window, cx: &App) {
        let hwnd = workspace_window().map(|hwnd| hwnd as usize);
        window
            .spawn(cx, async move |cx| {
                // Outside any GPUI update: showing sends the window messages
                // synchronously, and their handlers update the app.
                if let Some(hwnd) = hwnd {
                    let hwnd = hwnd as HWND;
                    // SW_SHOW leaves a minimized window minimized.
                    let command = if unsafe { IsIconic(hwnd) } != 0 {
                        SW_RESTORE
                    } else {
                        SW_SHOW
                    };
                    unsafe { ShowWindow(hwnd, command) };
                }
                let _ = cx.update(|window, cx| {
                    window.activate_window();
                    cx.activate(true);
                });
            })
            .detach();
    }
}

enum ExitRequest {
    Quit,
    Install(async_channel::Sender<bool>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// Leave once the running chats are done.
    Wait,
    Exit,
    Hide,
    Cancel,
}

impl ExitRequest {
    fn resolve(self, confirmed: bool, cx: &mut App) {
        match self {
            Self::Quit if confirmed => crate::quit(cx),
            Self::Quit => {}
            Self::Install(reply) => {
                let _ = reply.try_send(confirmed);
            }
        }
    }
}

/// Queued diff comments are kept in memory only.
fn unsent_comments(cx: &App) -> Option<String> {
    match crate::diff_view::unsent(cx) {
        0 => None,
        1 => Some(tr("1 diff comment that was not sent will be lost.").into()),
        count => Some(tr_fmt(
            "{count} diff comments that were not sent will be lost.",
            &[("count", &count)],
        )),
    }
}

impl Shell {
    pub(super) fn unsaved_files(&self, cx: &App) -> bool {
        self.reviews
            .values()
            .any(|pane| pane.read(cx).unsaved_files(cx))
    }
    /// What only the person can save or send: Natsu never leaves with it on
    /// its own, and asks before quitting.
    pub(super) fn unsaved_work(&self, cx: &App) -> bool {
        self.unsaved_files(cx) || crate::diff_view::unsent(cx) > 0
    }
    /// Close to tray's icon and the close request. Runs once, when the
    /// shell first renders into its window.
    pub(super) fn install_window_lifecycle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.observations
            .push(cx.observe_global_in::<crate::settings::Preferences>(
                window,
                |this, window, cx| {
                    crate::window_title::sync_window_title(window, &this.current_window_title(cx));
                },
            ));
        // Close to tray's icon follows the preference and the language.
        #[cfg(all(windows, not(test)))]
        {
            // After this frame: creating the icon starts a thread and waits for it.
            cx.defer_in(window, |this, window, cx| this.sync_tray(window, cx));
            self.observations.push(
                cx.observe_global_in::<crate::settings::Preferences>(window, |this, window, cx| {
                    this.sync_tray(window, cx)
                }),
            );
        }
        self.observations.push(cx.subscribe_in(
            &self.notification_state.updater,
            window,
            |this, _, event: &crate::notifications::updater::Event, window, cx| {
                use crate::notifications::updater::Event;
                match event {
                    Event::ConfirmInstall(reply) => {
                        this.confirm_exit(ExitRequest::Install(reply.clone()), window, cx)
                    }
                    Event::Error(_) => this.finish_exit_failed(window, cx),
                    Event::Changed | Event::PeriodicTick => {}
                }
            },
        ));
        let shell = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            shell
                .update(cx, |shell, cx| {
                    shell.save_window_state(window, cx);
                    if shell.quit_prompted {
                        return false;
                    }
                    if shell.close_until_finished(window, cx) {
                        return false;
                    }
                    if !shell.unsaved_files(cx) && shell.hide_to_tray(window, cx) {
                        return false;
                    }
                    if !shell.detached.is_empty()
                        || shell.unsaved_work(cx)
                        || !shell.running_work(cx).is_empty()
                    {
                        shell.request_quit(window, cx);
                        false
                    } else {
                        true
                    }
                })
                .unwrap_or(true)
        });
    }

    // Hiding is safe only when there is a working way to restore the window.
    fn tray_label(&self, _cx: &App) -> Option<&'static str> {
        if !self.workspace.preferences.close_to_tray {
            return None;
        }
        #[cfg(all(windows, not(test)))]
        if _cx.has_global::<crate::TrayIcon>() {
            return Some(tr("Keep running in the tray"));
        }
        #[cfg(all(target_os = "macos", not(test)))]
        if self.workspace.preferences.mono_menu_bar_icon
            && self
                .monos
                .as_ref()
                .is_some_and(|m| m.read(_cx).has_status_icon())
        {
            return Some(tr("Keep running in the menu bar"));
        }
        None
    }

    fn hide_to_tray(&self, _window: &Window, cx: &App) -> bool {
        if self.tray_label(cx).is_none() {
            return false;
        }
        #[cfg(all(windows, not(test)))]
        {
            tray_window::hide()
        }
        #[cfg(all(target_os = "macos", not(test)))]
        {
            crate::traffic_lights::hide(_window);
            true
        }
        #[cfg(any(test, not(any(windows, target_os = "macos"))))]
        {
            false
        }
    }

    /// Also covers turns between process launches and foreground terminal jobs.
    pub(super) fn has_background_work(&self, cx: &App) -> bool {
        !self.running_work(cx).is_empty()
    }

    fn running_work(&self, cx: &App) -> Vec<String> {
        let mut names = self.responding_chats(cx);
        names.extend(self.terminal_programs(cx));
        names
    }

    /// Titles of the chats with a turn running on this machine.
    pub(super) fn responding_chats(&self, cx: &App) -> Vec<String> {
        self.notification_chats(cx)
            .iter()
            .map(|view| view.read(cx))
            .filter(|chat| chat.busy && !chat.summary.cwd.starts_with("remote://"))
            .map(|chat| chat.display_title())
            .collect()
    }

    pub(super) fn terminal_programs(&self, cx: &App) -> Vec<String> {
        // An installer runs in its dialog's terminal.
        let mut names: Vec<String> = crate::command_run::running(cx).into_iter().collect();
        let mut seen = HashSet::new();
        for terminal in self
            .terminals
            .values()
            .flatten()
            .chain(self.terminal_pane_views.values())
        {
            if !seen.insert(terminal.entity_id()) {
                continue;
            }
            let terminal = terminal.read(cx);
            if !terminal.exited
                && let Some(process) = &terminal.foreground
            {
                names.push(format!("{} — {}", process, project_name(&terminal.cwd)));
            }
        }
        names
    }

    /// The native stand-in for the web app's Reload: restart the process.
    /// Unlike a webview reload this stops running agents and terminals, so it
    /// always asks first.
    pub(super) fn request_reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quit_prompted {
            return;
        }
        self.quit_prompted = true;
        let mut detail = if self.unsaved_files(cx) {
            tr("Running agents and terminals will stop, and unsaved file edits will be lost.")
        } else {
            tr("Running agents and terminals will stop.")
        }
        .to_owned();
        if let Some(comments) = unsent_comments(cx) {
            detail = format!("{detail}\n{comments}");
        }
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            tr("Reload Natsu?"),
            Some(&detail),
            &crate::modal::confirm_buttons(tr("Reload")),
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.quit_prompted = false;
                if matches!(answer, Ok(0)) {
                    crate::restart(cx);
                }
            });
        })
        .detach();
    }
    pub(crate) fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_exit(ExitRequest::Quit, window, cx);
    }

    fn confirm_exit(&mut self, request: ExitRequest, window: &mut Window, cx: &mut Context<Self>) {
        if self.quit_prompted {
            request.resolve(false, cx);
            return;
        }
        let unsaved_files = self.unsaved_files(cx);
        let comments = unsent_comments(cx);
        let unsaved = unsaved_files || comments.is_some();
        let mut work = self.running_work(cx);
        // Unsaved edits need the person, so Natsu can't leave by itself.
        let unfinished = if unsaved {
            Vec::new()
        } else {
            self.unfinished_chats(cx)
        };
        let can_wait = !unfinished.is_empty();
        if !unsaved && work.is_empty() && !can_wait {
            request.resolve(true, cx);
            return;
        }
        let (title, action) = if matches!(request, ExitRequest::Install(_)) {
            (tr("Install the update and quit?"), tr("Install and Quit"))
        } else if unsaved_files {
            (
                tr("Quit with unsaved file edits?"),
                tr("Quit Without Saving"),
            )
        } else if comments.is_some() {
            (
                tr("Quit with unsent diff comments?"),
                tr("Quit Without Sending"),
            )
        } else {
            (tr("Quit while work is running?"), tr("Quit"))
        };
        let mut detail = Vec::new();
        if unsaved_files {
            detail.push(tr("Unsaved file edits will be lost.").to_owned());
        }
        detail.extend(comments);
        let mut list = |title: &str, names: &[String]| {
            if names.is_empty() {
                return;
            }
            detail.push(title.to_owned());
            for name in names.iter().take(8) {
                detail.push(format!("• {}", name.chars().take(96).collect::<String>()));
            }
            if names.len() > 8 {
                detail.push(tr_fmt("And {count} more", &[("count", &(names.len() - 8))]));
            }
        };
        let mut choices = Vec::new();
        if can_wait {
            work.retain(|name| !unfinished.contains(name));
            list(tr("Still working:"), &unfinished);
            list(tr("Won’t be waited for, and will stop:"), &work);
            // The first answer is the default: Return never stops a turn.
            let (wait, now) = if matches!(request, ExitRequest::Install(_)) {
                (tr("Install When Finished"), tr("Install Now"))
            } else {
                (tr("Quit When Finished"), tr("Quit Now"))
            };
            choices.push((gpui::PromptButton::new(wait), Answer::Wait));
            choices.push((gpui::PromptButton::new(now), Answer::Exit));
        } else {
            list(tr("The following work will stop:"), &work);
            choices.push((gpui::PromptButton::new(action), Answer::Exit));
            // Closing the window does the same, so the answers above skip it.
            if let Some(label) = self.tray_label(cx) {
                choices.push((gpui::PromptButton::new(label), Answer::Hide));
            }
        }
        choices.push((gpui::PromptButton::cancel(tr("Cancel")), Answer::Cancel));
        let (buttons, answers): (Vec<_>, Vec<_>) = choices.into_iter().unzip();
        self.quit_prompted = true;
        #[cfg(all(windows, not(test)))]
        if cx.has_global::<crate::TrayIcon>() && !window.is_window_active() {
            tray_window::show(window, cx);
        }
        let answer = window.prompt(
            if can_wait {
                gpui::PromptLevel::Warning
            } else {
                gpui::PromptLevel::Critical
            },
            title,
            Some(&detail.join("\n")),
            &buttons,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.quit_prompted = false;
                let answer = answer.ok().and_then(|ix| answers.get(ix).copied());
                match (answer, request) {
                    (Some(Answer::Wait), request) => {
                        let install = match request {
                            ExitRequest::Install(reply) => Some(reply),
                            ExitRequest::Quit => None,
                        };
                        this.exit_when_finished(install, window, cx);
                    }
                    (Some(Answer::Exit), request) => request.resolve(true, cx),
                    (answer, request) => {
                        if answer == Some(Answer::Hide) {
                            this.hide_to_tray(window, cx);
                        }
                        request.resolve(false, cx);
                    }
                }
            });
        })
        .detach();
    }
    /// Creates Close to tray's icon while the preference is on and removes it
    /// when it is turned off; otherwise brings its menu to the current
    /// language. Runs at startup and on every preference change.
    #[cfg(all(windows, not(test)))]
    pub(super) fn sync_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.workspace.preferences.close_to_tray && self.finish_exit.is_none() {
            if cx.has_global::<crate::TrayIcon>() {
                drop(cx.remove_global::<crate::TrayIcon>());
            }
            return;
        }
        let labels = crate::tray::TrayLabels::current(self.finish_exit_status());
        if let Some(icon) = cx.try_global::<crate::TrayIcon>() {
            icon.tray.set_labels(labels);
            return;
        }
        match crate::tray::new(labels) {
            Ok((tray, events)) => {
                let task = cx.spawn_in(window, async move |this, cx| {
                    while let Ok(event) = events.recv().await {
                        let handled = this
                            .update_in(cx, |this, window, cx| this.tray_event(event, window, cx));
                        if handled.is_err() {
                            break;
                        }
                    }
                });
                cx.set_global(crate::TrayIcon {
                    tray,
                    _events: task,
                });
            }
            Err(error) => eprintln!("Cannot show the tray icon: {error}"),
        }
    }
    #[cfg(all(windows, not(test)))]
    fn tray_event(
        &mut self,
        event: crate::tray::TrayEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            crate::tray::TrayEvent::Show => tray_window::show(window, cx),
            // Like the global shortcut: the composer opens over other apps
            // and the workspace window stays where it is.
            crate::tray::TrayEvent::QuickComposer => self.show_quick_composer(window, cx),
            crate::tray::TrayEvent::KeepRunning => self.keep_running(window, cx),
            // Its label is Quit Now while Natsu waits, so it doesn't ask again.
            crate::tray::TrayEvent::Quit
                if self.finish_exit.is_some() && !self.unsaved_work(cx) =>
            {
                crate::quit(cx)
            }
            crate::tray::TrayEvent::Quit => self.request_quit(window, cx),
        }
    }
    /// Another launch of the app handed over its arguments: bring the window
    /// back (from the tray on Windows) and open the folder it was given.
    pub(crate) fn open_launch(
        &mut self,
        cwd: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // First-launch setup owns the project list until it ends.
        if let Some(path) = cwd.filter(|_| self.onboarding.is_none()) {
            self.workspace.add_project(&path);
            self.select_project(path, window, cx);
        }
        // On Windows the window may be hidden in the tray: show it first,
        // outside this update, then activate it (tray_window::show does both).
        #[cfg(all(windows, not(test)))]
        tray_window::show(window, cx);
        #[cfg(not(all(windows, not(test))))]
        {
            window.activate_window();
            cx.activate(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn terminal_programs_are_counted_once_and_ignore_closed_shells(cx: &mut TestAppContext) {
        let (window, _, _) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, _, cx| {
                let terminal = cx.new(|cx| Terminal::new("C:/test/work".into(), cx));
                terminal.update(cx, |t, _| {
                    t.foreground = Some("compiler".into());
                    t.exited = false;
                });
                shell
                    .terminals
                    .insert("work".into(), vec![terminal.clone()]);
                shell.terminal_pane_views.insert(999, terminal.clone());
                assert_eq!(shell.terminal_programs(cx), vec!["compiler — work"]);
                assert!(shell.has_background_work(cx));
                terminal.update(cx, |t, _| t.exited = true);
                assert!(shell.terminal_programs(cx).is_empty());
            })
            .unwrap();
    }

    #[gpui::test]
    fn quit_and_install_warn_for_background_work_and_cancel_safely(cx: &mut TestAppContext) {
        let (window, a, _) = crate::shell::tests::window(cx);
        cx.run_until_parked();
        window
            .update(cx, |shell, window, cx| {
                shell.sessions[&a].update(cx, |chat, _| {
                    chat.summary.title = "Review database migration".into();
                    chat.yielded = true;
                    chat.busy = true;
                });
                shell.request_quit(window, cx);
                shell.request_quit(window, cx);
            })
            .unwrap();
        assert!(
            cx.pending_prompt()
                .unwrap()
                .1
                .contains("Review database migration")
        );
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert!(!cx.has_pending_prompt());
        let (tx, rx) = async_channel::bounded(1);
        window
            .update(cx, |shell, _, cx| {
                assert!(!shell.sessions[&a].read(cx).responding());
                assert!(!shell.responding_chats(cx).is_empty());
                shell.notification_state.updater.update(cx, |_, cx| {
                    cx.emit(crate::notifications::updater::Event::ConfirmInstall(tx));
                });
            })
            .unwrap();
        cx.run_until_parked();
        assert!(cx.pending_prompt().unwrap().0.contains("update"));
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(rx.try_recv(), Ok(false));
        let (tx, rx) = async_channel::bounded(1);
        window
            .update(cx, |shell, window, cx| {
                shell.sessions[&a].update(cx, |chat, _| chat.busy = false);
                shell.confirm_exit(ExitRequest::Install(tx), window, cx);
            })
            .unwrap();
        assert_eq!(rx.try_recv(), Ok(true));
        assert!(!cx.has_pending_prompt());
    }

    #[gpui::test]
    fn quitting_asks_about_unsent_diff_comments(cx: &mut TestAppContext) {
        let (window, _, _) = crate::shell::tests::window(cx);
        cx.run_until_parked();
        let view = cx.new(crate::diff_view::DiffView::new);
        view.update(cx, |view, cx| {
            let unified = natsu_core::diff::build_unified_file("old\n", "new\n", 3);
            view.set_files(
                vec![crate::diff_view::DiffFile {
                    id: "a.rs".into(),
                    path: "a.rs".into(),
                    label: "a.rs".into(),
                    binary: false,
                    too_large: false,
                    empty_message: None,
                    additions: unified.additions,
                    deletions: unified.deletions,
                    blocks: std::sync::Arc::new(unified.blocks),
                    can_stage: false,
                    can_discard: false,
                    can_stage_hunk: false,
                }],
                cx,
            );
            view.queue_for_test("not sent yet");
        });
        window
            .update(cx, |shell, window, cx| {
                assert!(!shell.unsaved_files(cx) && shell.unsaved_work(cx));
                shell.request_quit(window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let (title, detail) = cx.pending_prompt().unwrap();
        assert_eq!(title, "Quit with unsent diff comments?");
        assert!(detail.contains("1 diff comment that was not sent will be lost."));
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.queued_for_test(), ["not sent yet"]);
        });
    }
}
