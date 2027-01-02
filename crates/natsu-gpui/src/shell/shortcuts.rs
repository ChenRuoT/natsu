//! Workspace fallback for orphaned GPUI focus and embedded AppKit previews.
//! Normal focused inputs keep the keymap's context ordering. Resolve from the
//! live keymap, including user overrides, rather than maintaining another list
//! of physical shortcuts.
use super::*;
use gpui::{Action, KeyContext, Keystroke, WeakEntity};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
mod macos;

#[derive(Default)]
struct Forwarding {
    native: Cell<bool>,
    is_repeat: Cell<bool>,
    handled: Cell<bool>,
    chord_deadline: Cell<Option<Instant>>,
}
pub(super) struct Shortcuts {
    _keys: Subscription,
    #[cfg(target_os = "macos")]
    _native: Option<macos::NativeKeys>,
}

fn workspace_action(action: &dyn Action) -> bool {
    let name = action.name();
    (name.starts_with("workspace::")
        && !matches!(
            name,
            "workspace::FocusNext" | "workspace::FocusPrevious" | "workspace::DismissMenu"
        ))
        || name == "application::Quit"
}

/// Keymap owns precedence, disabled bindings, physical-key matching and chords.
fn candidates(keys: &[Keystroke], cx: &App) -> Vec<KeyBinding> {
    let context = KeyContext::parse("Workspace").expect("static workspace key context");
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let contexts = [context];
    let (complete, _) = keymap.bindings_for_input(keys, &contexts);
    complete
        .into_iter()
        .chain(keymap.possible_next_bindings_for_input(keys, &contexts))
        .filter(|binding| workspace_action(binding.action()))
        .collect()
}

pub(super) fn install(owner: WeakEntity<Shell>, window: &Window, cx: &mut App) -> Shortcuts {
    let window_id = window.window_handle().window_id();
    let forwarding = Rc::new(Forwarding::default());
    #[cfg(target_os = "macos")]
    let native = macos::NativeKeys::new(window, forwarding.clone());
    let pending = RefCell::new(Vec::<Keystroke>::new());
    let keys = cx.intercept_keystrokes(move |event, window, cx| {
        if window.window_handle().window_id() != window_id {
            return;
        }
        let Some(owner) = owner.upgrade() else {
            return;
        };
        let root = owner.read(cx).focus.clone();
        let native = forwarding.native.get();
        let now = Instant::now();
        if forwarding
            .chord_deadline
            .get()
            .is_some_and(|until| now >= until)
        {
            pending.borrow_mut().clear();
            forwarding.chord_deadline.set(None);
        }
        if !native && root.contains_focused(window, cx) && pending.borrow().is_empty() {
            return;
        }
        // Modifier release observations are not strokes in a shortcut chord.
        if matches!(
            event.keystroke.key.as_str(),
            "control" | "platform" | "alt" | "shift" | "function"
        ) {
            return;
        }
        let mut sequence = pending.borrow_mut();
        sequence.push(event.keystroke.clone());
        let mut matches = candidates(&sequence, cx);
        if matches.is_empty() && sequence.len() > 1 {
            sequence.clear();
            sequence.push(event.keystroke.clone());
            matches = candidates(&sequence, cx);
        }
        let action = matches
            .iter()
            .find(|binding| binding.match_keystrokes(sequence.as_slice()) == Some(false))
            .map(|binding| binding.action().boxed_clone());
        let partial = action.is_none() && !matches.is_empty();
        if !partial {
            sequence.clear();
        }
        drop(sequence);
        forwarding
            .chord_deadline
            .set(partial.then(|| now + Duration::from_secs(1)));
        if let Some(action) = action {
            if native && action.name() == "application::Quit" {
                if !forwarding.is_repeat.get() {
                    owner.update(cx, |shell, cx| shell.handle_quit_shortcut(true, window, cx));
                }
                forwarding.handled.set(true);
                cx.stop_propagation();
                return;
            }
            if !native && !root.contains_focused(window, cx) {
                // Repair lost GPUI focus without disturbing an embedded native
                // view's selection or its first-responder ownership.
                owner.update(cx, |shell, cx| shell.focus_workspace(window, cx));
            }
            root.dispatch_action(action.as_ref(), window, cx);
            forwarding.handled.set(true);
            cx.stop_propagation();
        } else if partial {
            forwarding.handled.set(true);
            cx.stop_propagation();
        } else if native {
            // The monitor re-delivers the original event to AppKit. Prevent
            // the stale GPUI input from processing Copy, typing, IME, etc.
            cx.stop_propagation();
        }
    });
    Shortcuts {
        _keys: keys,
        #[cfg(target_os = "macos")]
        _native: native,
    }
}

/// The workspace's keys, after TitleBar/App's `tabCommand` and the settings
/// keybinding table: tabs, history, sessions, projects and the sidebar.
pub(crate) fn bind_keys(cx: &mut App) {
    crate::conversation::bind_find(cx);
    session_groups::bind(cx);
    session_folders::bind(cx);
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    // Scoped to the shell, so the focused composer, menus and pickers outrank
    // these: GPUI ranks an unscoped binding above every context.
    let context = Some("Workspace");
    cx.bind_keys([
        KeyBinding::new(&format!("{modifier}-n"), NewCodex, context),
        KeyBinding::new(&format!("{modifier}-t"), NewCodex, context),
        KeyBinding::new(&format!("{modifier}-shift-n"), NewClaude, context),
        KeyBinding::new(&format!("{modifier}-o"), OpenProject, context),
        KeyBinding::new(&format!("{modifier}-p"), GoToFile, context),
        KeyBinding::new(&format!("{modifier}-shift-p"), OpenCommandPalette, context),
        KeyBinding::new(&format!("{modifier}-,"), OpenSettings, context),
        KeyBinding::new(&format!("{modifier}-w"), CloseTab, context),
        KeyBinding::new(&format!("{modifier}-shift-w"), CloseAllTabs, context),
        KeyBinding::new(&format!("{modifier}-shift-t"), ReopenClosedTab, context),
        KeyBinding::new(
            &format!("{modifier}-shift-a"),
            ArchiveSession,
            Some("Session > (Composer || TranscriptSelection) && !CodeEditor && !Completion && !PopoverMenu && !Prompt"),
        ),
        KeyBinding::new(&format!("{modifier}-["), VisitBack, context),
        KeyBinding::new(&format!("{modifier}-]"), VisitForward, context),
        KeyBinding::new("escape", DismissMenu, context),
        KeyBinding::new(&format!("{modifier}-b"), ToggleSidebar, context),
        KeyBinding::new(&format!("{modifier}-k"), FocusSearch, context),
        KeyBinding::new(&format!("{modifier}-shift-f"), SearchFiles, context),
        KeyBinding::new(&format!("{modifier}-alt-t"), CloseOtherTabs, context),
        KeyBinding::new(&format!("{modifier}-shift-]"), NextTab, context),
        KeyBinding::new(&format!("{modifier}-}}"), NextTab, context),
        KeyBinding::new(&format!("{modifier}-shift-["), PreviousTab, context),
        KeyBinding::new(&format!("{modifier}-{{"), PreviousTab, context),
        KeyBinding::new(&format!("{modifier}-1"), ActivateTab(0), context),
        KeyBinding::new(&format!("{modifier}-2"), ActivateTab(1), context),
        KeyBinding::new(&format!("{modifier}-3"), ActivateTab(2), context),
        KeyBinding::new(&format!("{modifier}-4"), ActivateTab(3), context),
        KeyBinding::new(&format!("{modifier}-5"), ActivateTab(4), context),
        KeyBinding::new(&format!("{modifier}-6"), ActivateTab(5), context),
        KeyBinding::new(&format!("{modifier}-7"), ActivateTab(6), context),
        KeyBinding::new(&format!("{modifier}-8"), ActivateTab(7), context),
        KeyBinding::new(&format!("{modifier}-9"), ActivateTab(-1), context),
        KeyBinding::new(&format!("{modifier}-shift-up"), PreviousSession, context),
        KeyBinding::new(&format!("{modifier}-shift-down"), NextSession, context),
        KeyBinding::new(&format!("{modifier}-up"), PreviousSessionInTab, context),
        KeyBinding::new(&format!("{modifier}-down"), NextSessionInTab, context),
        KeyBinding::new(&format!("{modifier}-shift-left"), PreviousProject, context),
        KeyBinding::new(&format!("{modifier}-shift-right"), NextProject, context),
        KeyBinding::new(&format!("{modifier}-alt-shift-left"), MoveProjectBack, context),
        KeyBinding::new(&format!("{modifier}-alt-shift-right"), MoveProjectForward, context),
        KeyBinding::new(&format!("{modifier}-."), SwitchModel, context),
        KeyBinding::new(&format!("{modifier}-shift-b"), ToggleRightPanel, context),
        KeyBinding::new(&format!("{modifier}-d"), SplitRight, context),
        KeyBinding::new(&format!("{modifier}-j"), ToggleTerminal, context),
        KeyBinding::new(&format!("{modifier}-shift-j"), SplitTerminal, context),
        KeyBinding::new(&format!("{modifier}-`"), NewTerminal, context),
        // Switch between the original two-sidebar layout and the new layout.
        KeyBinding::new(&format!("{modifier}-shift-l"), ToggleLayout, context),
        // Switch the Focused layout between its rounded and boxy workspace.
        KeyBinding::new(&format!("{modifier}-alt-l"), ToggleWorkspaceStyle, context),
        KeyBinding::new(&format!("{modifier}-shift-d"), SplitDown, context),
        KeyBinding::new(&format!("{modifier}-="), ZoomIn, context),
        KeyBinding::new(&format!("{modifier}-+"), ZoomIn, context),
        KeyBinding::new(&format!("{modifier}--"), ZoomOut, context),
        KeyBinding::new(&format!("{modifier}-0"), ResetZoom, context),
        KeyBinding::new(&format!("{modifier}-shift-r"), Reload, context),
        KeyBinding::new(&format!("{modifier}-alt-left"), FocusPaneLeft, context),
        KeyBinding::new(&format!("{modifier}-alt-right"), FocusPaneRight, context),
        KeyBinding::new(&format!("{modifier}-alt-up"), FocusPaneUp, context),
        KeyBinding::new(&format!("{modifier}-alt-down"), FocusPaneDown, context),
        KeyBinding::new("f6", FocusNextRegion, context),
        KeyBinding::new("shift-f6", FocusPreviousRegion, context),
        KeyBinding::new(&format!("{modifier}-alt-m"), FocusMainContent, context),
        KeyBinding::new("ctrl-tab", NextTab, context),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, context),
        KeyBinding::new("tab", FocusNext, context),
        KeyBinding::new("shift-tab", FocusPrevious, context),
    ]);
    #[cfg(target_os = "macos")]
    cx.bind_keys([KeyBinding::new("cmd-l", FocusPrompt, context)]);
}

impl Shell {
    /// Routes the workspace actions the keymap and menus dispatch.
    pub(super) fn workspace_actions(
        root: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        root.on_action(
            cx.listener(|this, _: &crate::MenuQuit, window, cx| this.request_quit(window, cx)),
        )
        .on_action(cx.listener(|this, _: &crate::Quit, window, cx| {
            this.handle_quit_shortcut(false, window, cx)
        }))
        .on_action(
            cx.listener(|this, _: &GoToFile, window, cx| this.open_quick_open(false, window, cx)),
        )
        .on_action(cx.listener(|this, _: &OpenCommandPalette, window, cx| {
            this.open_quick_open(true, window, cx)
        }))
        .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
            this.open_settings(crate::settings::Section::General, window, cx)
        }))
        .on_action(cx.listener(|this, _: &OpenInbox, window, cx| this.open_inbox(window, cx)))
        .on_action(cx.listener(|this, _: &OpenNotes, window, cx| this.open_notes(window, cx)))
        .on_action(cx.listener(|this, _: &CheckForUpdates, _, cx| {
            this.notification_state
                .updater
                .update(cx, |updater, cx| updater.check(true, cx));
        }))
        .on_action(|_: &MinimizeWindow, window, _| window.minimize_window())
        .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.step_ui_scale(1, cx)))
        .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.step_ui_scale(-1, cx)))
        .on_action(cx.listener(|this, _: &ResetZoom, _, cx| this.step_ui_scale(0, cx)))
        .on_action(cx.listener(|this, _: &Reload, window, cx| this.request_reload(window, cx)))
        .on_action(cx.listener(|this, _: &SidebarAppearance, window, cx| {
            this.open_settings(crate::settings::Section::Appearance, window, cx)
        }))
        .on_action(|_: &About, window, cx| {
            let detail = tr_fmt(
                "Version {version}",
                &[("version", &crate::notifications::updater::version())],
            );
            drop(window.prompt(
                gpui::PromptLevel::Info,
                "Natsu",
                Some(&detail),
                &[tr("OK")],
                cx,
            ));
        })
        .on_action(|_: &ZoomWindow, window, _| window.zoom_window())
        .on_action(
            cx.listener(|this, _: &session_groups::RenameSidebarItem, window, cx| {
                this.rename_sidebar_item(window, cx)
            }),
        )
        .on_action(cx.listener(|this, _: &NewCodex, window, cx| {
            // ⌘T in the focused dock opens another terminal there.
            if this.dock_focused(window, cx).is_some() {
                this.new_terminal(window, cx);
            } else {
                this.new_chat(window, cx);
            }
        }))
        .on_action(
            cx.listener(|this, _: &crate::file_editor::ToggleAutosave, _, cx| {
                this.workspace.preferences.autosave = !this.workspace.preferences.autosave;
                this.apply_preferences(cx);
                this.persist(cx);
                cx.notify();
            }),
        )
        .on_action(cx.listener(|this, _: &NewClaude, _, cx| this.create(Kind::Claude, cx)))
        .on_action(cx.listener(|this, _: &OpenProject, _, cx| this.open_project(cx)))
        .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
            // A pinned tab stays put: ⌘W only closes what sits inside
            // it, a dock terminal, a review file or one pane of a split.
            let pinned = this.active_title_tab(cx).filter(|tab| this.tab_pinned(tab));
            if pinned
                .as_ref()
                .is_some_and(|tab| !matches!(tab, TitleTab::Session(_)))
            {
                return;
            }
            if let Some(view) = this.active_app_view.filter(|_| this.settings.is_none()) {
                if this.workspace.classic_layout {
                    this.close_app_view(window, cx);
                } else {
                    this.close_title_tabs(&[TitleTab::App(view)], None, window, cx);
                }
                return;
            }
            if this.search_page() {
                this.close_search_tab(window, cx);
                return;
            }
            if this.app_search.is_some() {
                this.close_app_search(window, cx);
                return;
            }
            if let Some(TitleTab::Mono { id, .. }) = this.active_title_tab(cx) {
                this.close_mono_tab(&id, window, cx);
                return;
            }
            // ⌘W in the focused dock closes its terminal.
            if let Some(ix) = this.dock_focused(window, cx) {
                this.close_terminal(ix, window, cx);
                return;
            }
            // A focused review closes its tab first, as a focused file pane does.
            if this.review_focused
                && let Some(review) = this.active_review(cx)
            {
                review.update(cx, |r, cx| r.close_active(cx));
                return;
            }
            if let Some(id) = this.workspace.active {
                if pinned.is_some()
                    && !this
                        .workspace
                        .tab_of(id)
                        .is_some_and(|tab| this.workspace.layout(tab).is_split())
                {
                    return;
                }
                // Close Pane (⌘W) in a split; the whole tab otherwise.
                this.close_pane(id, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle(1, window, cx)))
        .on_action(cx.listener(|this, _: &PreviousTab, window, cx| this.cycle(-1, window, cx)))
        .on_action(cx.listener(|this, _: &VisitBack, window, cx| this.visit(-1, window, cx)))
        .on_action(cx.listener(|this, _: &VisitForward, window, cx| this.visit(1, window, cx)))
        .on_action(cx.listener(|this, _: &CloseAllTabs, window, cx| {
            // An empty strip can still have a new-tab request in flight.
            this.navigation_revision += 1;
            // Pins survive the bulk closes, as in the tab menu.
            this.close_title_tabs(&this.strip_tabs(cx), None, window, cx);
            if !this.mono_active(cx) {
                this.ensure_project_session(window, cx);
            }
        }))
        .on_action(
            cx.listener(|this, _: &CloseOtherTabs, window, cx| this.close_other_tabs(window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &ReopenClosedTab, window, cx| this.reopen_closed_tab(window, cx)),
        )
        .on_action(cx.listener(|this, action: &ActivateTab, window, cx| {
            this.activate_tab(action.0, window, cx)
        }))
        .on_action(cx.listener(|this, _: &PreviousSession, window, cx| {
            this.step_session(-1, false, window, cx)
        }))
        .on_action(
            cx.listener(|this, _: &NextSession, window, cx| {
                this.step_session(1, false, window, cx)
            }),
        )
        .on_action(cx.listener(|this, _: &PreviousSessionInTab, window, cx| {
            this.step_session(-1, true, window, cx)
        }))
        .on_action(cx.listener(|this, _: &NextSessionInTab, window, cx| {
            this.step_session(1, true, window, cx)
        }))
        .on_action(
            cx.listener(|this, _: &PreviousProject, window, cx| this.step_project(-1, window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &NextProject, window, cx| this.step_project(1, window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &MoveProjectBack, _, cx| this.move_current_project(-1, cx)),
        )
        .on_action(
            cx.listener(|this, _: &MoveProjectForward, _, cx| this.move_current_project(1, cx)),
        )
        .on_action(cx.listener(|this, _: &SwitchModel, window, cx| {
            if let Some(view) = this.workspace.active.and_then(|id| this.sessions.get(&id)) {
                view.update(cx, |v, cx| v.toggle_recent_models(window, cx));
            }
        }))
        .on_action(cx.listener(|this, _: &DismissMenu, window, cx| {
            if this.cancel_project_rail_drag(cx) || this.cancel_space_drag(cx) {
                return;
            }
            if this.cancel_classic_sidebar_tab(cx) {
                return;
            }
            if this.remote_project_picker.is_some() {
                this.close_remote_project(window, cx);
                return;
            }
            if this.quick_open.is_some() {
                this.close_quick_open(window, cx);
                return;
            }
            if this.app_search.is_some() {
                this.close_app_search(window, cx);
                return;
            }
            if this.link_dialog.is_some() {
                this.close_link_dialog(window, cx);
                return;
            }
            if this.action_dialog.is_some() {
                this.close_action_dialog(window, cx);
                return;
            }
            if let Some(settings) = this.settings.clone() {
                if !settings.update(cx, |s, cx| s.dismiss_transient(window, cx)) {
                    this.close_settings(window, cx);
                }
                return;
            }
            if let Some(monos) = this.monos.clone()
                && monos.update(cx, |m, cx| m.dismiss_settings(window, cx))
            {
                return;
            }
            if this.app_view_open() {
                this.close_app_view(window, cx);
                return;
            }
            if this.session_preview.is_some() {
                this.close_preview(cx);
                return;
            }
            if this.peek_open() && this.menu.is_none() {
                this.set_peek(false, cx);
                return;
            }
            if this.menu.is_none()
                && this.right_panel_shown(cx)
                && !this.mono_active(cx)
                && let Some(panel) = &this.right_panel
                && panel.read(cx).tab() == crate::right_panel::RightTab::Files
            {
                let explorer = panel.read(cx).explorer.clone();
                if explorer.update(cx, |explorer, cx| explorer.close_search(window, cx)) {
                    cx.stop_propagation();
                    return;
                }
            }
            // `Session: Stop` when no menu is open to close.
            if this.menu.is_none()
                && let Some(view) = this.workspace.active.and_then(|id| this.sessions.get(&id))
            {
                view.update(cx, |v, cx| {
                    v.stop_if_responding(natsu_core::agent::StopReason::Escape, cx)
                });
            }
            this.close_menu(cx);
            this.tab_drag = None;
            this.folder_drag = None;
            this.cancel_pane_drag(cx);
            this.pane_sash = None;
            this.invalidate_chrome(cx);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| {
            this.toggle_primary_sidebar(window, cx)
        }))
        .on_action(cx.listener(|this, _: &ToggleRightPanel, window, cx| {
            if this.workspace.classic_layout {
                this.toggle_sidebar(window, cx)
            } else {
                this.toggle_right_panel(window, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &SearchFiles, window, cx| {
            if this.app_view_open() || this.settings.is_some() || this.mono_active(cx) {
                return;
            }
            this.close_app_search(window, cx);
            this.ensure_right_panel(window, cx);
            if this.workspace.classic_layout {
                this.select_classic_sidebar_tab(
                    classic_sidebar::ClassicSidebarTab::Files,
                    window,
                    cx,
                );
                let explorer = this.right_panel.as_ref().unwrap().read(cx).explorer.clone();
                explorer.update(cx, |explorer, cx| explorer.open_search(window, cx));
                return;
            }
            this.set_right_panel_open(true, window, cx);
            if let Some(panel) = &this.right_panel {
                let explorer = panel.read(cx).explorer.clone();
                panel.update(cx, |panel, cx| {
                    panel.select(crate::right_panel::RightTab::Files, cx)
                });
                explorer.update(cx, |explorer, cx| explorer.open_search(window, cx));
            }
        }))
        .on_action(cx.listener(|this, _: &FocusSearch, window, cx| this.focus_search(window, cx)))
        .on_action(cx.listener(|this, _: &FocusPrompt, window, cx| this.focus_prompt(window, cx)))
        .on_action(cx.listener(|this, _: &ToggleTerminal, window, cx| {
            // Title bar terminals open a new tab each time.
            if this.terminal_in_title() {
                this.new_title_terminal(window, cx)
            } else {
                this.toggle_terminal(window, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &NewTerminal, window, cx| this.new_terminal(window, cx)))
        .on_action(cx.listener(|this, _: &SplitTerminal, window, cx| {
            // Title bar terminals split beside the focused pane; the dock
            // and panel placements have no pane to split, so add a tab.
            if this.terminal_in_title() {
                this.split_title_terminal(window, cx)
            } else {
                this.new_terminal(window, cx)
            }
        }))
        .on_action(cx.listener(|this, _: &ToggleLayout, _, cx| this.toggle_layout(cx)))
        .on_action(
            cx.listener(|this, _: &ToggleWorkspaceStyle, _, cx| this.toggle_workspace_style(cx)),
        )
        .on_action(
            cx.listener(|this, _: &SplitRight, _, cx| this.split_session(SplitDir::Right, cx)),
        )
        .on_action(cx.listener(|this, _: &SplitDown, _, cx| this.split_session(SplitDir::Down, cx)))
        .on_action(cx.listener(|this, _: &FocusPaneLeft, window, cx| {
            this.focus_neighbor(Edge::Left, window, cx)
        }))
        .on_action(cx.listener(|this, _: &FocusPaneRight, window, cx| {
            this.focus_neighbor(Edge::Right, window, cx)
        }))
        .on_action(cx.listener(|this, _: &FocusPaneUp, window, cx| {
            this.focus_neighbor(Edge::Top, window, cx)
        }))
        .on_action(cx.listener(|this, _: &FocusPaneDown, window, cx| {
            this.focus_neighbor(Edge::Bottom, window, cx)
        }))
        .on_action(
            cx.listener(|this, _: &crate::terminal::LeaveFocus, window, cx| {
                // Avoid cycling into a second terminal (e.g. split pane + dock).
                if this.dock_focused(window, cx).is_some() && !this.active_is_terminal_pane() {
                    this.focus_main_content(window, cx);
                } else if this.visible_regions(cx).contains(&WorkspaceRegion::Sidebar) {
                    window.focus(&this.sidebar_focus, cx);
                } else {
                    window.focus(&this.titlebar_focus, cx);
                }
            }),
        )
        .on_action(
            cx.listener(|this, _: &FocusNextRegion, window, cx| this.cycle_region(1, window, cx)),
        )
        .on_action(cx.listener(|this, _: &FocusPreviousRegion, window, cx| {
            this.cycle_region(-1, window, cx)
        }))
        .on_action(
            cx.listener(|this, _: &FocusMainContent, window, cx| {
                this.focus_main_content(window, cx)
            }),
        )
        .on_action(|_: &FocusNext, window, cx| window.focus_next(cx))
        .on_action(|_: &FocusPrevious, window, cx| window.focus_prev(cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    #[gpui::test]
    fn escape_dismisses_only_the_prompt_before_reaching_the_workspace(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::input::bind(cx);
            super::bind_keys(cx);
            cx.set_prompt_builder(crate::modal::prompt_builder);
            cx.set_reduce_motion(true);
        });
        let (window, id, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.open(id, w, cx);
                shell.sessions[&id].update(cx, |chat, cx| {
                    chat.busy = true;
                    chat.push_test_approval("test", "Review", cx);
                });
            })
            .unwrap();
        cx.run_until_parked();

        for notes in [false, true] {
            let mut answer = window
                .update(cx, |shell, w, cx| {
                    if notes {
                        shell.open_notes(w, cx);
                    }
                    w.prompt(
                        gpui::PromptLevel::Critical,
                        "Delete?",
                        None,
                        &[
                            gpui::PromptButton::cancel("取消"),
                            gpui::PromptButton::new("删除"),
                        ],
                        cx,
                    )
                })
                .unwrap();
            cx.run_until_parked();
            cx.simulate_keystrokes(window.into(), "escape");
            cx.run_until_parked();
            assert_eq!(answer.try_recv(), Ok(Some(0)));
            window
                .update(cx, |shell, w, cx| {
                    assert!(!w.has_active_prompt());
                    assert_eq!(shell.app_view_open(), notes);
                    let chat = shell.sessions[&id].read(cx);
                    assert!(chat.busy && chat.needs_approval() && !chat.summary.archived);
                })
                .unwrap();
        }
        // With no sheet, Escape still closes the underlying Notes page.
        cx.simulate_keystrokes(window.into(), "escape");
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| {
                assert!(!shell.app_view_open());
                assert!(shell.sessions[&id].read(cx).busy);
            })
            .unwrap();
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn command_l_focuses_the_active_session_prompt(cx: &mut TestAppContext) {
        use gpui::Focusable;

        cx.update(|cx| {
            crate::input::bind(cx);
            super::super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, first_session, second_session) = super::super::tests::window(cx);
        for session_id in [first_session, second_session] {
            for orphaned_focus in [false, true] {
                let source_focus = window
                    .update(cx, |shell, window, cx| {
                        shell.open(session_id, window, cx);
                        let source_focus = if orphaned_focus {
                            cx.focus_handle()
                        } else {
                            shell.sidebar_focus.clone()
                        };
                        window.focus(&source_focus, cx);
                        source_focus
                    })
                    .unwrap();
                cx.refresh().unwrap();
                cx.simulate_keystrokes(window.into(), &crate::test_keys::chord("cmd-l"));
                cx.run_until_parked();
                window
                    .update(cx, |shell, window, cx| {
                        assert_eq!(shell.workspace.active, Some(session_id));
                        assert!(
                            shell.sessions[&session_id]
                                .read(cx)
                                .input
                                .focus_handle(cx)
                                .is_focused(window)
                        );
                        assert!(!source_focus.is_focused(window));
                    })
                    .unwrap();
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn command_l_settings_support_remapping_disabling_and_reset(cx: &mut TestAppContext) {
        cx.update(|cx| {
            super::super::bind_keys(cx);
            let mut preferences = crate::settings::Preferences::default();
            for (override_keys, expected_label) in [
                (None, Some("⌘L")),
                (Some(Some("cmd-alt-l")), Some("⌘⌥L")),
                (Some(None), None),
                (None, Some("⌘L")),
            ] {
                match override_keys {
                    Some(shortcut) => {
                        preferences
                            .keybindings
                            .insert("App: Focus Prompt".into(), shortcut.map(str::to_owned));
                    }
                    None => {
                        preferences.keybindings.remove("App: Focus Prompt");
                    }
                }
                crate::settings::apply_keybindings(&preferences, cx);
                assert_eq!(
                    crate::settings::command_shortcut(&preferences, "App: Focus Prompt").as_deref(),
                    expected_label
                );
                let expected_shortcut = override_keys.unwrap_or(Some("cmd-l"));
                for shortcut in ["cmd-l", "cmd-alt-l"] {
                    let keys = [gpui::Keystroke::parse(shortcut).unwrap()];
                    let bound = super::candidates(&keys, cx)
                        .iter()
                        .any(|binding| binding.action().name() == "workspace::FocusPrompt");
                    assert_eq!(bound, Some(shortcut) == expected_shortcut);
                }
            }
        });
    }

    #[gpui::test]
    fn lost_focus_shortcuts_follow_live_remaps_and_disabled_bindings(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::input::bind(cx);
            super::super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, _, _) = super::super::tests::window(cx);
        cx.refresh().unwrap();
        let orphan = window
            .update(cx, |_, window, cx| {
                let orphan = cx.focus_handle();
                window.focus(&orphan, cx);
                orphan
            })
            .unwrap();
        let modifier = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        cx.simulate_keystrokes(window.into(), &format!("{modifier}-b"));
        cx.run_until_parked();
        window
            .update(cx, |shell, _, _| assert!(!shell.workspace.sidebar_visible))
            .unwrap();
        for (binding, stroke, expected) in [
            (None, format!("{modifier}-b"), false),
            (
                Some(format!("{modifier}-alt-b")),
                format!("{modifier}-b"),
                false,
            ),
            (
                Some(format!("{modifier}-alt-b")),
                format!("{modifier}-alt-b"),
                true,
            ),
            (
                Some(format!("{modifier}-alt-y {modifier}-alt-b")),
                format!("{modifier}-alt-y {modifier}-alt-b"),
                false,
            ),
        ] {
            window
                .update(cx, |shell, window, cx| {
                    shell
                        .workspace
                        .preferences
                        .keybindings
                        .insert("App: Toggle Sidebar".into(), binding);
                    crate::settings::apply_keybindings(&shell.workspace.preferences, cx);
                    window.focus(&orphan, cx);
                })
                .unwrap();
            cx.simulate_keystrokes(window.into(), &stroke);
            cx.run_until_parked();
            window
                .update(cx, |shell, _, _| {
                    assert_eq!(shell.workspace.sidebar_visible, expected)
                })
                .unwrap();
        }
    }

    #[gpui::test]
    fn f6_and_shift_f6_cycle_visible_regions_in_focused_and_classic_layouts(
        cx: &mut TestAppContext,
    ) {
        use super::super::WorkspaceRegion;
        use gpui::Focusable;

        cx.update(|cx| {
            crate::input::bind(cx);
            crate::terminal::bind(cx);
            super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, session, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.open(session, w, cx);
                shell.workspace.sidebar_visible = true;
                shell.toggle_right_panel(w, cx);
                shell.toggle_terminal(w, cx);
                w.focus(&shell.sidebar_focus, cx);
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();

        // Focused layout with sidebar, main, right panel, and terminal dock all visible.
        window
            .update(cx, |shell, w, cx| {
                assert_eq!(
                    shell.visible_regions(cx),
                    vec![
                        WorkspaceRegion::Sidebar,
                        WorkspaceRegion::Main,
                        WorkspaceRegion::RightPanel,
                        WorkspaceRegion::TerminalDock,
                    ]
                );
                assert_eq!(shell.current_region(w, cx), Some(WorkspaceRegion::Sidebar));
            })
            .unwrap();

        // Only the terminal's own shortcut moves focus out of the dock.
        for (key, expected) in [
            ("f6", WorkspaceRegion::Main),
            ("f6", WorkspaceRegion::RightPanel),
            ("f6", WorkspaceRegion::TerminalDock),
            ("ctrl-shift-f6", WorkspaceRegion::Main),
            ("shift-f6", WorkspaceRegion::Sidebar),
        ] {
            cx.simulate_keystrokes(window.into(), key);
            cx.run_until_parked();
            window
                .update(cx, |shell, w, cx| {
                    assert_eq!(shell.current_region(w, cx), Some(expected));
                })
                .unwrap();
        }

        for (key, expected) in [
            ("shift-f6", WorkspaceRegion::TerminalDock),
            ("ctrl-shift-f6", WorkspaceRegion::Main),
            ("f6", WorkspaceRegion::RightPanel),
            ("shift-f6", WorkspaceRegion::Main),
            ("shift-f6", WorkspaceRegion::Sidebar),
        ] {
            cx.simulate_keystrokes(window.into(), key);
            cx.run_until_parked();
            window
                .update(cx, |shell, w, cx| {
                    assert_eq!(shell.current_region(w, cx), Some(expected));
                })
                .unwrap();
        }

        // Closing sidebar, right panel, and terminal dock skips them cleanly without focus loss.
        window
            .update(cx, |shell, w, cx| {
                shell.toggle_sidebar(w, cx);
                shell.toggle_right_panel(w, cx);
                shell.toggle_terminal(w, cx);
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(shell.visible_regions(cx), vec![WorkspaceRegion::Main]);
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "f6");
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                assert_eq!(shell.current_region(w, cx), Some(WorkspaceRegion::Main));
                assert!(
                    shell.sessions[&session]
                        .read(cx)
                        .input
                        .focus_handle(cx)
                        .is_focused(w)
                );
            })
            .unwrap();

        // Classic layout includes ProjectRail -> Sidebar -> Main and skips collapsed sidebar.
        window
            .update(cx, |shell, w, cx| {
                shell.workspace.classic_layout = true;
                shell.workspace.sidebar_visible = true;
                shell.layout_changed(cx);
                w.focus(&shell.project_rail_focus, cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();
        window
            .update(cx, |shell, w, cx| {
                assert_eq!(
                    shell.visible_regions(cx),
                    vec![
                        WorkspaceRegion::ProjectRail,
                        WorkspaceRegion::Sidebar,
                        WorkspaceRegion::Main,
                    ]
                );
                assert_eq!(
                    shell.current_region(w, cx),
                    Some(WorkspaceRegion::ProjectRail)
                );
            })
            .unwrap();
        for expected in [
            WorkspaceRegion::Sidebar,
            WorkspaceRegion::Main,
            WorkspaceRegion::ProjectRail,
        ] {
            cx.simulate_keystrokes(window.into(), "f6");
            cx.run_until_parked();
            window
                .update(cx, |shell, w, cx| {
                    assert_eq!(shell.current_region(w, cx), Some(expected));
                })
                .unwrap();
        }
        window
            .update(cx, |shell, w, cx| {
                shell.toggle_sidebar(w, cx);
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();
        window
            .update(cx, |shell, _, cx| {
                assert_eq!(
                    shell.visible_regions(cx),
                    vec![WorkspaceRegion::ProjectRail, WorkspaceRegion::Main]
                );
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "f6");
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                assert_eq!(shell.current_region(w, cx), Some(WorkspaceRegion::Main));
            })
            .unwrap();
    }

    #[gpui::test]
    fn focus_main_content_jumps_to_active_session_settings_and_review(cx: &mut TestAppContext) {
        use gpui::Focusable;

        cx.update(|cx| {
            crate::input::bind(cx);
            super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, session, _) = super::super::tests::window(cx);
        let modifier = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        let chord = format!("{modifier}-alt-m");

        // 1. From sidebar to active session composer.
        window
            .update(cx, |shell, w, cx| {
                shell.open(session, w, cx);
                w.focus(&shell.sidebar_focus, cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();
        cx.simulate_keystrokes(window.into(), &chord);
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                assert!(
                    shell.sessions[&session]
                        .read(cx)
                        .input
                        .focus_handle(cx)
                        .is_focused(w)
                );
            })
            .unwrap();

        // 2. From orphaned/titlebar focus to active session composer.
        window
            .update(cx, |_, w, cx| {
                let orphan = cx.focus_handle();
                w.focus(&orphan, cx);
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), &chord);
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                assert!(
                    shell.sessions[&session]
                        .read(cx)
                        .input
                        .focus_handle(cx)
                        .is_focused(w)
                );
            })
            .unwrap();

        // 3. From sidebar to Settings page.
        window
            .update(cx, |shell, w, cx| {
                shell.open_settings(crate::settings::Section::General, w, cx);
                w.focus(&shell.sidebar_focus, cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();
        cx.simulate_keystrokes(window.into(), &chord);
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                let settings = shell.settings.as_ref().expect("settings open");
                assert!(settings.focus_handle(cx).contains_focused(w, cx));
                shell.close_settings(w, cx);
            })
            .unwrap();
        cx.run_until_parked();

        // 4. From sidebar to active review view when review_focused is set.
        let dir =
            std::env::temp_dir().join(format!("natsu-focus-main-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();
        window
            .update(cx, |shell, w, cx| {
                shell
                    .try_open_review(
                        crate::review::ReviewTab::File {
                            cwd: dir.to_string_lossy().into_owned(),
                            path: "sample.rs".into(),
                        },
                        w,
                        cx,
                    )
                    .unwrap();
                shell.review_focused = true;
                w.focus(&shell.sidebar_focus, cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();
        cx.simulate_keystrokes(window.into(), &chord);
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                assert!(shell.active_review(cx).is_some());
                assert!(shell.main_focus.contains_focused(w, cx));
                assert!(!shell.sidebar_focus.contains_focused(w, cx));
                assert!(
                    !shell.sessions[&session]
                        .read(cx)
                        .input
                        .focus_handle(cx)
                        .is_focused(w)
                );
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn single_region_f6_escapes_code_editor_and_tab_moves_focus_leaves_editor(
        cx: &mut TestAppContext,
    ) {
        use super::super::WorkspaceRegion;
        use gpui::Focusable;

        cx.update(|cx| {
            crate::input::bind(cx);
            crate::terminal::bind(cx);
            super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, session, _) = super::super::tests::window(cx);
        let dir =
            std::env::temp_dir().join(format!("natsu-single-region-escape-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();

        window
            .update(cx, |shell, w, cx| {
                shell.open(session, w, cx);
                shell.workspace.sidebar_visible = false;
                shell.workspace.right_panel_open = false;
                shell
                    .try_open_review(
                        crate::review::ReviewTab::File {
                            cwd: dir.to_string_lossy().into_owned(),
                            path: file.to_string_lossy().into_owned(),
                        },
                        w,
                        cx,
                    )
                    .unwrap();
                shell.review_focused = true;
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();

        // Focus CodeEditor inside FileEditor.
        window
            .update(cx, |shell, w, cx| {
                let editor = shell.active_file_editor(cx).expect("active file editor");
                w.focus(&editor.read(cx).input.focus_handle(cx), cx);
                assert_eq!(
                    shell.visible_regions(cx),
                    vec![WorkspaceRegion::Main, WorkspaceRegion::EditorToolbar]
                );
                assert_eq!(shell.current_region(w, cx), Some(WorkspaceRegion::Main));
            })
            .unwrap();
        cx.run_until_parked();

        // F6 escapes CodeEditor to EditorToolbar even when only Main is visible.
        cx.simulate_keystrokes(window.into(), "f6");
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                let editor = shell.active_file_editor(cx).expect("active file editor");
                assert_eq!(
                    shell.current_region(w, cx),
                    Some(WorkspaceRegion::EditorToolbar)
                );
                assert!(editor.read(cx).header_controls_focused(w, cx));
                assert!(!editor.read(cx).input.focus_handle(cx).is_focused(w));
            })
            .unwrap();

        // F6 again cycles back to Main (CodeEditor), and Shift+F6 also escapes to EditorToolbar.
        cx.simulate_keystrokes(window.into(), "f6");
        cx.run_until_parked();
        cx.refresh().unwrap();
        window
            .update(cx, |shell, w, cx| {
                assert_eq!(shell.current_region(w, cx), Some(WorkspaceRegion::Main));
            })
            .unwrap();

        cx.simulate_keystrokes(window.into(), "shift-f6");
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                assert_eq!(
                    shell.current_region(w, cx),
                    Some(WorkspaceRegion::EditorToolbar)
                );
            })
            .unwrap();

        // Return focus to CodeEditor, toggle Tab-moves-focus, and verify Tab escapes CodeEditor.
        window
            .update(cx, |shell, w, cx| {
                let editor = shell.active_file_editor(cx).expect("active file editor");
                w.focus(&editor.read(cx).input.focus_handle(cx), cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes(
            window.into(),
            crate::keyboard_focus::tab_moves_focus_keybinding(),
        );
        cx.run_until_parked();
        cx.simulate_keystrokes(window.into(), "tab");
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                let editor = shell.active_file_editor(cx).expect("active file editor");
                assert!(editor.read(cx).input.read(cx).tab_moves_focus());
                assert!(!editor.read(cx).input.focus_handle(cx).is_focused(w));
            })
            .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn terminal_dock_forwards_f6_and_has_transient_focus_hint(cx: &mut TestAppContext) {
        use super::super::WorkspaceRegion;

        cx.update(|cx| {
            crate::input::bind(cx);
            crate::terminal::bind(cx);
            super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, session, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.open(session, w, cx);
                shell.toggle_terminal(w, cx);
                shell.focus_terminal(w, cx);
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();

        window
            .update(cx, |shell, w, cx| {
                assert_eq!(
                    shell.current_region(w, cx),
                    Some(WorkspaceRegion::TerminalDock)
                );
            })
            .unwrap();
        {
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            visual.run_until_parked();
            assert!(
                visual.debug_bounds("terminal-focus-tip").is_some(),
                "focused terminal dock must display visible focus-escape hint"
            );
            visual
                .executor()
                .advance_clock(std::time::Duration::from_secs(5));
            visual.run_until_parked();
            assert!(visual.debug_bounds("terminal-focus-tip").is_none());
        }

        cx.simulate_keystrokes(window.into(), "f6 shift-f6");
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                let ix = shell.dock_focused(w, cx).unwrap();
                assert_eq!(
                    shell.terminals[&shell.workspace.project][ix]
                        .read(cx)
                        .test_input,
                    b"\x1b[17~\x1b[17;2~"
                );
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "ctrl-shift-f6");
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                assert_ne!(
                    shell.current_region(w, cx),
                    Some(WorkspaceRegion::TerminalDock)
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn terminal_focus_panel_title_split_rebind_and_disable(cx: &mut TestAppContext) {
        use super::super::WorkspaceRegion;
        use gpui::Focusable;
        cx.update(|cx| {
            crate::input::bind(cx);
            crate::terminal::bind(cx);
            super::bind_keys(cx);
            cx.set_reduce_motion(true);
        });
        let (window, session, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, w, cx| {
                shell.open(session, w, cx);
                shell.focus_active(w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes(
            window.into(),
            crate::keyboard_focus::tab_moves_focus_keybinding(),
        );
        cx.run_until_parked();
        window
            .update(cx, |shell, w, cx| {
                let input = &shell.sessions[&session].read(cx).input;
                assert!(input.focus_handle(cx).is_focused(w));
                assert!(!input.read(cx).tab_moves_focus());
            })
            .unwrap();
        for mode in ["panel", "title", "split"] {
            let term = window
                .update(cx, |shell, w, cx| {
                    shell.open(session, w, cx);
                    shell.workspace.classic_layout = false;
                    shell.workspace.sidebar_visible = false;
                    shell.workspace.right_panel_open = false;
                    shell
                        .workspace
                        .preferences
                        .set_terminal_placement(if mode == "panel" { "panel" } else { "title" });
                    shell.layout_changed(cx);
                    if mode == "panel" {
                        shell.toggle_terminal(w, cx);
                        shell.focus_terminal(w, cx);
                        shell.terminals[&shell.workspace.project][0].clone()
                    } else {
                        if mode == "split" {
                            shell.split_title_terminal(w, cx);
                        } else {
                            shell.new_title_terminal(w, cx);
                        }
                        shell.terminal_pane_views[&shell.workspace.active.unwrap()].clone()
                    }
                })
                .unwrap();
            cx.run_until_parked();
            cx.refresh().unwrap();
            cx.simulate_keystrokes(window.into(), "f6 shift-f6");
            cx.run_until_parked();
            window
                .update(cx, |shell, w, cx| {
                    assert!(term.focus_handle(cx).is_focused(w), "{mode}");
                    assert_eq!(term.read(cx).test_input, b"\x1b[17~\x1b[17;2~", "{mode}");
                    if mode == "panel" {
                        assert_eq!(
                            shell.current_region(w, cx),
                            Some(WorkspaceRegion::RightPanel)
                        );
                    }
                })
                .unwrap();
            cx.simulate_keystrokes(window.into(), "ctrl-shift-f6");
            cx.run_until_parked();
            window
                .update(cx, |shell, w, cx| {
                    assert!(!term.focus_handle(cx).is_focused(w), "{mode}");
                    if mode != "panel" {
                        assert!(shell.titlebar_focus.is_focused(w), "{mode}");
                    }
                })
                .unwrap();
            if mode != "split" {
                continue;
            }
            for binding in [Some("ctrl-shift-f8".to_string()), None] {
                window
                    .update(cx, |shell, w, cx| {
                        shell
                            .workspace
                            .preferences
                            .keybindings
                            .insert("Terminal: Move Focus Out".into(), binding.clone());
                        crate::settings::apply_keybindings(&shell.workspace.preferences, cx);
                        assert_eq!(
                            crate::keyboard_focus::terminal_hint(cx).map(|h| h.contains("F8")),
                            binding.as_ref().map(|_| true)
                        );
                        w.focus(&term.focus_handle(cx), cx);
                    })
                    .unwrap();
                cx.run_until_parked();
                cx.simulate_keystrokes(window.into(), "ctrl-shift-f6 ctrl-shift-f8");
                cx.run_until_parked();
                window
                    .update(cx, |_, w, cx| {
                        assert_eq!(term.focus_handle(cx).is_focused(w), binding.is_none());
                        assert!(term.read(cx).test_input.ends_with(if binding.is_none() {
                            b"\x1b[17;6~\x1b[19;6~"
                        } else {
                            b"\x1b[17;6~"
                        }));
                    })
                    .unwrap();
            }
        }
    }
}
