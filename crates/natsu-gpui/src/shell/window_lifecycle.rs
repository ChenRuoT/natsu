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

impl Shell {
    pub(super) fn unsaved_files(&self, cx: &App) -> bool {
        self.reviews
            .values()
            .any(|pane| pane.read(cx).unsaved_files(cx))
    }
    /// Close to tray's icon and the close request. Runs once, when the
    /// shell first renders into its window.
    pub(super) fn install_window_lifecycle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                if let crate::notifications::updater::Event::ConfirmInstall(reply) = event {
                    this.confirm_exit(ExitRequest::Install(reply.clone()), window, cx);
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
                    if !shell.unsaved_files(cx) && shell.hide_to_tray(window, cx) {
                        return false;
                    }
                    if !shell.detached.is_empty()
                        || shell.unsaved_files(cx)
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
            .filter(|chat| chat.responding() && !chat.summary.cwd.starts_with("remote://"))
            .map(|chat| chat.display_title())
            .collect()
    }

    pub(super) fn terminal_programs(&self, cx: &App) -> Vec<String> {
        let mut names = Vec::new();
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
        let detail = if self.unsaved_files(cx) {
            tr("Running agents and terminals will stop, and unsaved file edits will be lost.")
        } else {
            tr("Running agents and terminals will stop.")
        };
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            tr("Reload Natsu?"),
            Some(detail),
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
        let unsaved = self.unsaved_files(cx);
        let work = self.running_work(cx);
        if !unsaved && work.is_empty() {
            request.resolve(true, cx);
            return;
        }
        let (title, action) = if matches!(request, ExitRequest::Install(_)) {
            (tr("Install the update and quit?"), tr("Install and Quit"))
        } else if unsaved {
            (
                tr("Quit with unsaved file edits?"),
                tr("Quit Without Saving"),
            )
        } else {
            (tr("Quit while work is running?"), tr("Quit"))
        };
        let mut detail = Vec::new();
        if unsaved {
            detail.push(tr("Unsaved file edits will be lost.").to_owned());
        }
        if !work.is_empty() {
            detail.push(tr("The following work will stop:").to_owned());
            for name in work.iter().take(8) {
                detail.push(format!("• {}", name.chars().take(96).collect::<String>()));
            }
            if work.len() > 8 {
                detail.push(tr_fmt("And {count} more", &[("count", &(work.len() - 8))]));
            }
        }
        let mut buttons = vec![
            gpui::PromptButton::cancel(tr("Cancel")),
            gpui::PromptButton::new(action),
        ];
        if let Some(label) = self.tray_label(cx) {
            buttons.push(gpui::PromptButton::new(label));
        }
        self.quit_prompted = true;
        #[cfg(all(windows, not(test)))]
        if self.tray_label(cx).is_some() && !window.is_window_active() {
            tray_window::show(window, cx);
        }
        let answer = window.prompt(
            gpui::PromptLevel::Critical,
            title,
            Some(&detail.join("\n")),
            &buttons,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.quit_prompted = false;
                if answer == Ok(2) {
                    this.hide_to_tray(window, cx);
                }
                request.resolve(answer == Ok(1), cx);
            });
        })
        .detach();
    }
    /// Creates Close to tray's icon while the preference is on and removes it
    /// when it is turned off; otherwise brings its menu to the current
    /// language. Runs at startup and on every preference change.
    #[cfg(all(windows, not(test)))]
    fn sync_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.workspace.preferences.close_to_tray {
            if cx.has_global::<crate::TrayIcon>() {
                drop(cx.remove_global::<crate::TrayIcon>());
            }
            return;
        }
        let labels = crate::tray::TrayLabels::current();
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
                assert!(shell.sessions[&a].read(cx).responding());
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
}
