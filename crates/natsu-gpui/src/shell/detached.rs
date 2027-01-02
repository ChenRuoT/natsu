//! Standalone chat windows own presentation only. The main shell retains each
//! Conversation, its subscriptions, provider, pending approvals and draft.
use super::*;
use crate::swarm::Tip;
use gpui::{WindowBounds, WindowHandle, WindowOptions, point, size};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct ChatWindow {
    tabs: Vec<i64>,
    pub(super) active: i64,
    rect: Option<[f32; 4]>,
    maximized: bool,
}

impl ChatWindow {
    fn bounds(&self, cx: &App) -> WindowBounds {
        let rect = self
            .rect
            .and_then(|[x, y, w, h]| {
                if ![x, y, w, h].into_iter().all(f32::is_finite) || w < 320. || h < 240. {
                    return None;
                }
                // A secondary monitor may no longer exist. Keep the title bar reachable.
                let display = cx.displays().into_iter().find(|d| {
                    d.visible_bounds()
                        .contains(&point(px(x + 50.), px(y + 16.)))
                })?;
                let area = display.visible_bounds();
                let width = px(w).min(area.size.width);
                let height = px(h).min(area.size.height);
                Some(Bounds::new(
                    point(
                        px(x).max(area.left()).min(area.right() - width),
                        px(y).max(area.top()).min(area.bottom() - height),
                    ),
                    size(width, height),
                ))
            })
            .unwrap_or_else(|| Bounds::centered(None, size(px(720.), px(700.)), cx));
        if self.maximized {
            WindowBounds::Maximized(rect)
        } else {
            WindowBounds::Windowed(rect)
        }
    }

    fn record(&mut self, bounds: WindowBounds) -> bool {
        let maximized = matches!(bounds, WindowBounds::Maximized(_));
        let rect = match bounds {
            WindowBounds::Windowed(b) if b.size.width > px(0.) && b.size.height > px(0.) => Some([
                b.left().as_f32(),
                b.top().as_f32(),
                b.size.width.as_f32(),
                b.size.height.as_f32(),
            ]),
            _ => self.rect,
        };
        if (rect, maximized) == (self.rect, self.maximized) {
            return false;
        }
        self.rect = rect;
        self.maximized = maximized;
        true
    }
}

type Main = WindowHandle<Shell>;

pub(super) struct Detached {
    main: Main,
    tabs: Vec<(i64, Entity<Conversation>)>,
    active: i64,
    _bounds: Subscription,
    pressed_tab: Option<i64>,
    tab_scroll: ScrollHandle,
    background_card: AnchorSlot,
    glass: Option<bool>,
    image_lightbox: Option<OpenLightbox>,
}

// A child action can move its last tab and remove that very window. Let
// GPUI finish dispatch before updating either window.
fn route(
    main: Main,
    cx: &mut App,
    f: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
) {
    cx.defer(move |cx| {
        let _ = main.update(cx, f);
    });
}

impl Detached {
    fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some((_, chat)) = self.tabs.iter().find(|(id, _)| *id == self.active) {
            window.focus(&chat.read(cx).input.focus_handle(cx), cx);
        }
    }
    fn cycle(&self, delta: isize, cx: &mut App) {
        let n = self.tabs.len() as isize;
        let pos = self
            .tabs
            .iter()
            .position(|(id, _)| *id == self.active)
            .unwrap_or_default();
        let id = self.tabs[(pos as isize + delta).rem_euclid(n) as usize].0;
        route(self.main, cx, move |shell, _, cx| {
            shell.focus_detached(id, cx);
        });
    }
}
impl Detached {
    fn sync_title(&self, window: &mut Window, cx: &App) {
        let mode = crate::window_title::Mode::current(cx);
        let title = match self.tabs.iter().find(|(id, _)| *id == self.active) {
            Some((_, chat)) => {
                let chat = chat.read(cx);
                mode.session(&chat.summary.cwd, || chat.display_title())
            }
            None => crate::window_title::format_title(&[tr("Session")]),
        };
        crate::window_title::sync_window_title(window, &title);
    }
}
impl Render for Detached {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let main = self.main;
        let active = self.active;
        self.sync_title(window, cx);
        let Some((_, chat)) = self.tabs.iter().find(|(id, _)| *id == active) else {
            return div().into_any_element();
        };
        let controls = client_controls_width(window);
        let lead = if window.is_fullscreen() {
            NO_TRAFFIC_LIGHTS
        } else {
            TRAFFIC_LIGHTS
        };
        let dock_label = tr("Move back to main window");
        let dock = icon_button("dock-chat", dock_label, "window-dock")
            .debug_selector(|| "dock-chat".into())
            .tip(dock_label)
            .on_click(move |_, _, cx| route(main, cx, move |s, w, cx| s.dock_chat(active, w, cx)));
        let buttons = match controls > 0. {
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            true => window_chrome::controls_with_leading(window, Some(dock), move |_, w, cx| {
                let handle = w.window_handle();
                route(main, cx, move |s, w, cx| s.dock_window(handle, w, cx));
            }),
            _ => div()
                .absolute()
                .top_0()
                .right_0()
                .h(px(TITLE_BAR_HEIGHT))
                .px(px(CAPTION_PADDING))
                .flex()
                .items_center()
                .child(dock.w(px(CAPTION_BUTTON_WIDTH)))
                .into_any_element(),
        };
        let trailing = controls.max(2. * CAPTION_PADDING) + CAPTION_BUTTON_WIDTH;
        // Preserve a draggable caption even when the strip has to scroll.
        let available = (window.viewport_size().width.as_f32() - lead - trailing - 32.).max(0.);
        let count = self.tabs.len() as f32;
        let width = ((available + 2.) / count - 2.)
            .floor()
            .clamp(TAB_CLOSE_MIN_WIDTH, TITLE_TAB_MAX_WIDTH);
        let strip = (count * (width + 2.) - 2.).min(available);
        let view = cx.weak_entity();
        let Ok((tabs, pane, boxy, glass)) = main.update(cx, |shell, _, cx| {
            shell.sync_ui_scale(window, cx);
            let tabs = self
                .tabs
                .iter()
                .map(|(id, chat)| {
                    let id = *id;
                    let current = id == active;
                    let copy = shell.tab_copy(id, cx);
                    shell
                        .session_title_tab(
                            SessionTabStyle {
                                id,
                                width,
                                active: current,
                                hovered: false,
                                close: true,
                                draft: chat.read(cx).has_saved_draft(),
                            },
                            &copy,
                            ((None, 0., 1.), 1.),
                            move |_, _, cx| {
                                cx.stop_propagation();
                                route(main, cx, move |s, w, cx| s.dock_chat(id, w, cx));
                            },
                        )
                        .on_mouse_down(MouseButton::Left, {
                            let view = view.clone();
                            move |_, _, cx| {
                                let _ = view.update(cx, |this, _| this.pressed_tab = Some(id));
                            }
                        })
                        .on_click(move |_, _, cx| {
                            route(main, cx, move |s, _, cx| {
                                s.focus_detached(id, cx);
                            });
                        })
                })
                .collect::<Vec<_>>();
            let pane = shell.chat_with_background(
                active,
                Some(chat.clone()),
                self.background_card.clone(),
                cx,
            );
            (
                tabs,
                pane,
                shell.workspace.boxy_layout(),
                shell.window_glass.unwrap_or(false),
            )
        }) else {
            // GPUI draws once inside open_window, while the owner is still
            // handling the detach. Build the shared surfaces after it returns.
            window.request_animation_frame();
            return div().size_full().bg(shell_fill()).into_any_element();
        };
        if self.glass != Some(glass) {
            self.glass = Some(glass);
            window.set_background_appearance(crate::theme::window_backdrop(glass));
        }
        let body = div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(self.background_card.probe())
            .child(pane);
        let caption = div()
            .w_full()
            .h(px(TITLE_BAR_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .pr(px(trailing))
            .when(!boxy, |d| d.bg(inset_chrome_wash()))
            .child(titlebar_drag_area().w(px(lead)).flex_shrink_0())
            .child(
                div()
                    .id("window-tabs")
                    .debug_selector(|| "title-tab-strip".into())
                    .w(px(strip))
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .flex()
                    .gap(px(2.))
                    .items_center()
                    .children(tabs),
            )
            .child(
                titlebar_drag_area()
                    .flex_1()
                    .min_w(px(32.))
                    .debug_selector(|| "detached-drag".into()),
            );
        div()
            .id("detached-chat")
            .key_context("Workspace")
            .size_full()
            .flex()
            .flex_col()
            .font_family(crate::fonts::UI)
            .text_color(content(1.))
            .relative()
            .bg(shell_fill())
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.pressed_tab = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseUpEvent, w, cx| {
                    if let Some(id) = this.pressed_tab.take()
                        && let Some(pos) = outside(w, e.position)
                    {
                        route(main, cx, move |s, w, cx| {
                            s.transfer_dragged_chat(id, pos, w, cx)
                        });
                    }
                }),
            )
            .on_action(move |_: &crate::MenuQuit, _, cx| {
                route(main, cx, |s, w, cx| {
                    w.activate_window();
                    s.request_quit(w, cx)
                })
            })
            .on_action(move |_: &crate::Quit, _, cx| {
                route(main, cx, |s, w, cx| s.handle_quit_shortcut(false, w, cx))
            })
            .capture_key_up(move |event: &gpui::KeyUpEvent, _, cx| {
                let event = event.clone();
                route(main, cx, move |s, _, cx| s.handle_quit_key_up(&event, cx));
            })
            .on_modifiers_changed(move |event: &gpui::ModifiersChangedEvent, _, cx| {
                let event = event.clone();
                route(main, cx, move |s, _, cx| {
                    s.handle_quit_modifiers_changed(&event, cx)
                });
            })
            .on_action(move |_: &CloseTab, _, cx| {
                route(main, cx, move |s, w, cx| s.dock_chat(active, w, cx))
            })
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.cycle(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| this.cycle(-1, cx)))
            .child(caption)
            .child(if boxy {
                body.bg(body_fill()).into_any_element()
            } else {
                // Paint only the gutters. A wash behind the entire pane would
                // tint translucent chat content a second time.
                let gutter = || div().flex_shrink_0().w(px(6.)).bg(inset_chrome_wash());
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .child(gutter())
                            .child(layout::rounded_main_pane(body))
                            .child(gutter()),
                    )
                    .child(div().flex_shrink_0().h(px(6.)).bg(inset_chrome_wash()))
                    .into_any_element()
            })
            .map(|root| {
                // A file's tab is never in a chat window.
                with_lightbox(root, self, cx, |s| &mut s.image_lightbox, |_, _, _, _| ())
            })
            .child(buttons)
            .map(|root| {
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                let root = root.children(window_chrome::resize_handles(window));
                root
            })
            .into_any_element()
    }
}

// GPUI reports captured mouse releases in the source window's zoomed
// coordinate system. Convert to desktop points before testing other windows.
fn outside(window: &Window, point: Point<Pixels>) -> Option<Point<Pixels>> {
    let pos = window.bounds().origin + point.map(|v| v * window.content_zoom());
    (!window.bounds().contains(&pos)).then_some(pos)
}

impl Shell {
    pub(super) fn release_window_drag(
        &mut self,
        e: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pos) = outside(window, e.position) else {
            return;
        };
        let dragged = self
            .tab_drag
            .take()
            .filter(|drag| drag.active || drag.armed)
            .and_then(|drag| drag.id.session())
            .or_else(|| {
                self.pane_drag
                    .as_ref()
                    .filter(|drag| drag.active)
                    .and_then(|drag| match drag.source {
                        DragSource::Session(id) | DragSource::Tab(id) | DragSource::Pane(id) => {
                            Some(id)
                        }
                        _ => None,
                    })
            });
        self.cancel_pane_drag(cx);
        if let Some(id) = dragged.filter(|id| self.session_summaries.contains_key(id)) {
            self.transfer_dragged_chat(id, pos, window, cx);
        }
    }
    fn transfer_dragged_chat(
        &mut self,
        id: i64,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = self.window_index(id);
        let target = self
            .detached
            .iter()
            .enumerate()
            .rev()
            .find_map(|(ix, handle)| {
                if Some(ix) == source {
                    return None;
                }
                handle
                    .update(cx, |_, w, _| w.bounds().contains(&pos))
                    .unwrap_or(false)
                    .then_some(self.workspace.chat_windows[ix].active)
            });
        if let Some(dest) = target {
            self.move_chat_to_window(id, dest, window, cx);
        } else if source.is_some() && window.bounds().contains(&pos) {
            self.dock_chat(id, window, cx);
        } else {
            self.detach_chat(id, window, cx);
        }
    }

    fn window_index(&self, id: i64) -> Option<usize> {
        self.workspace
            .chat_windows
            .iter()
            .position(|w| w.tabs.contains(&id))
    }
    pub(super) fn is_detached(&self, id: i64) -> bool {
        self.window_index(id).is_some()
    }

    pub(super) fn chat_window_menu(&self, id: i64, items: &mut Vec<MenuItem>, cx: &App) {
        items.push(MenuItem::Separator);
        items.push(
            MenuAction::new("open-side", tr("Open to the side"))
                .disabled(self.workspace.active.is_none() || self.workspace.active == Some(id))
                .into(),
        );
        if self.is_detached(id) {
            items.push(MenuAction::new("return-window", tr("Move back to main window")).into());
        }
        if self
            .window_index(id)
            .is_none_or(|ix| self.workspace.chat_windows[ix].tabs.len() > 1)
        {
            items.push(MenuAction::new("detach-window", tr("Move to new window")).into());
        }
        let targets: Vec<_> = self
            .workspace
            .chat_windows
            .iter()
            .filter(|w| !w.tabs.contains(&id) && self.session_summaries.contains_key(&w.active))
            .map(|w| {
                MenuAction::new(
                    format!("move-window:{}", w.active),
                    self.session_metadata(w.active, cx).display_title(),
                )
            })
            .collect();
        if !targets.is_empty() {
            items.push(
                MenuAction::new("move-window", tr("Move to window"))
                    .submenu(targets)
                    .into(),
            );
        }
        items.push(MenuItem::Separator);
    }

    fn window_chats(&self, state: &ChatWindow) -> Vec<(i64, Entity<Conversation>)> {
        state
            .tabs
            .iter()
            .filter_map(|id| self.sessions.get(id).map(|chat| (*id, chat.clone())))
            .collect()
    }

    fn create_chat_window(
        &mut self,
        state: ChatWindow,
        main: Main,
        focus: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let tabs = self.window_chats(&state);
        let active = state.active;
        let zoom = self.workspace.preferences.ui_scale.clamp(50, 200) as f32 / 100.;
        let options = WindowOptions {
            focus,
            ..crate::workspace_window_options(
                state.bounds(cx),
                size(px(420.), px(360.)),
                &self.workspace.preferences,
                cx,
            )
        };
        let chrome = self.tabs_frame.clone();
        let result = cx.open_window(options, move |window, cx| {
            #[cfg(windows)]
            crate::taskbar::configure(window);
            window.set_content_zoom(zoom, cx);
            let handle = window.window_handle();
            window.on_window_should_close(cx, move |_, cx| {
                route(main, cx, move |s, w, cx| s.dock_window(handle, w, cx));
                false
            });
            cx.new(|cx: &mut Context<Detached>| {
                cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
                cx.observe_global_in::<crate::settings::Preferences>(window, |this, window, cx| {
                    this.sync_title(window, cx);
                    cx.notify();
                })
                .detach();
                cx.observe_window_activation(window, move |_, window, cx| {
                    if !window.is_window_active() {
                        route(main, cx, |s, _, cx| s.cancel_quit_shortcut_guard(cx));
                    }
                    #[cfg(target_os = "macos")]
                    crate::traffic_lights::pin(window, TITLE_BAR_HEIGHT);
                })
                .detach();
                #[cfg(target_os = "macos")]
                {
                    window.set_traffic_light_position(crate::traffic_lights::position(
                        zoom,
                        TITLE_BAR_HEIGHT,
                    ));
                    crate::traffic_lights::pin(window, TITLE_BAR_HEIGHT);
                }
                let bounds = cx.observe_window_bounds(window, move |_, w, cx| {
                    let rect = w.inner_window_bounds();
                    route(main, cx, move |s, _, cx| {
                        if let Some(ix) = s
                            .detached
                            .iter()
                            .position(|h| gpui::AnyWindowHandle::from(*h) == handle)
                            && s.workspace.chat_windows[ix].record(rect)
                        {
                            s.save_state(cx);
                        }
                    });
                });
                let view = Detached {
                    main,
                    tabs,
                    active,
                    _bounds: bounds,
                    pressed_tab: Default::default(),
                    tab_scroll: ScrollHandle::new(),
                    background_card: AnchorSlot::default(),
                    glass: None,
                    image_lightbox: None,
                };
                view.focus(window, cx);
                view
            })
        });
        match result {
            Ok(handle) => {
                self.detached.push(handle);
                self.workspace.chat_windows.push(state);
                true
            }
            Err(err) => {
                self.error = Some(err.to_string());
                cx.notify();
                false
            }
        }
    }

    pub(super) fn restore_chat_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.chat_windows.is_empty() || !self.detached.is_empty() {
            return;
        }
        let Some(main) = window.window_handle().downcast::<Shell>() else {
            return;
        };
        route(main, cx, move |shell, _, cx| {
            let mut seen: HashSet<_> = shell.workspace.open_sessions().into_iter().collect();
            for mut state in std::mem::take(&mut shell.workspace.chat_windows) {
                state.tabs.retain(|id| {
                    seen.insert(*id)
                        && shell.session_summaries.contains_key(id)
                        && shell.ensure_session(*id, cx).is_some()
                });
                let Some(first) = state.tabs.first().copied() else {
                    continue;
                };
                if !state.tabs.contains(&state.active) {
                    state.active = first;
                }
                let ids = state.tabs.clone();
                if !shell.create_chat_window(state, main, false, cx) {
                    let active = shell.workspace.active;
                    for id in ids {
                        shell.workspace.open(id);
                    }
                    if let Some(id) = active {
                        shell.workspace.open(id);
                    }
                }
            }
            shell.persist(cx);
            cx.notify();
        });
    }

    fn sync_window(&self, ix: usize, focus: bool, cx: &mut Context<Self>) {
        let state = &self.workspace.chat_windows[ix];
        let chats = self.window_chats(state);
        let Some(handle) = self.detached.get(ix) else {
            return;
        };
        let _ = handle.update(cx, |view, w, cx| {
            view.tabs = chats;
            view.active = state.active;
            if let Some(ix) = state.tabs.iter().position(|id| *id == state.active) {
                view.tab_scroll.scroll_to_item(ix);
            }
            if focus {
                w.activate_window();
            }
            view.focus(w, cx);
            cx.notify();
        });
    }

    pub(super) fn foreground_detached(&self, id: i64, cx: &App) -> bool {
        self.workspace
            .chat_windows
            .iter()
            .zip(&self.detached)
            .any(|(state, handle)| {
                state.active == id && cx.active_window() == Some((*handle).into())
            })
    }

    pub(super) fn focus_detached(&mut self, id: i64, cx: &mut Context<Self>) -> bool {
        let Some(ix) = self.window_index(id) else {
            return false;
        };
        if ix >= self.detached.len() {
            return false;
        }
        let changed = self.workspace.chat_windows[ix].active != id;
        self.workspace.chat_windows[ix].active = id;
        if !self.unread_replies.contains_key(&id) {
            self.unseen_finished.remove(&id);
        }
        self.close_preview(cx);
        self.sync_window(ix, true, cx);
        if changed {
            self.update_chat_visibility(cx);
            self.save_state(cx);
        }
        self.invalidate_chrome(cx);
        cx.notify();
        true
    }

    pub(super) fn take_detached(&mut self, id: i64, cx: &mut Context<Self>) -> bool {
        let Some(ix) = self.window_index(id) else {
            return false;
        };
        let state = &mut self.workspace.chat_windows[ix];
        state.tabs.retain(|tab| *tab != id);
        if state.tabs.is_empty() {
            self.workspace.chat_windows.remove(ix);
            if ix < self.detached.len() {
                let _ = self
                    .detached
                    .remove(ix)
                    .update(cx, |_, w, _| w.remove_window());
            }
        } else {
            if state.active == id {
                state.active = state.tabs[0];
            }
            self.sync_window(ix, false, cx);
        }
        true
    }

    fn finish_detaching(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.close_preview(cx);
        self.swarm_clear_pane_member(id);
        self.pane_motion = None;
        let active = self.workspace.active;
        if self.workspace.tab_of(id).is_some() {
            if self.separate_session_review(id, cx).is_some()
                && active != Some(id)
                && let Some(previous) = active
            {
                self.workspace.open(previous);
            }
            if !self.workspace.close_pane(id) {
                self.workspace.close(id);
            }
            if active == Some(id) {
                if let Some(next) = self.workspace.active {
                    self.activate_session(next, window, cx);
                } else {
                    self.ensure_project_session(window, cx);
                }
            }
        }
        if let Some(chat) = self.sessions.get(&id) {
            chat.update(cx, |chat, cx| chat.set_beside_pane(false, cx));
        }
        self.history
            .prune(&self.workspace.open_sessions(), self.workspace.active);
        self.persist(cx);
        self.focus_detached(id, cx);
    }

    pub(super) fn detach_chat(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = window.window_handle().downcast::<Shell>() else {
            return;
        };
        if self.deleting.contains(&id) || self.ensure_session(id, cx).is_none() {
            return;
        }
        let old = self.window_index(id);
        if old.is_some_and(|ix| self.workspace.chat_windows[ix].tabs.len() == 1) {
            self.focus_detached(id, cx);
            return;
        }
        let state = ChatWindow {
            tabs: vec![id],
            active: id,
            rect: None,
            maximized: false,
        };
        if self.create_chat_window(state, main, true, cx) {
            if old.is_some() {
                self.take_detached(id, cx);
            }
            self.finish_detaching(id, window, cx);
        }
    }

    pub(super) fn move_chat_to_window(
        &mut self,
        id: i64,
        dest: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.window_index(dest).is_none()
            || self.window_index(id) == self.window_index(dest)
            || self.deleting.contains(&id)
            || self.ensure_session(id, cx).is_none()
        {
            return;
        }
        self.take_detached(id, cx);
        if let Some(ix) = self.window_index(dest) {
            self.workspace.chat_windows[ix].tabs.push(id);
            self.workspace.chat_windows[ix].active = id;
            self.finish_detaching(id, window, cx);
        }
    }

    pub(super) fn dock_chat(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.take_detached(id, cx) {
            self.close_settings(window, cx);
            self.open(id, window, cx);
            #[cfg(all(windows, not(test)))]
            super::tray_window::show(window, cx);
            window.activate_window();
        }
    }

    fn dock_window(
        &mut self,
        handle: gpui::AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self
            .detached
            .iter()
            .position(|h| gpui::AnyWindowHandle::from(*h) == handle)
        else {
            return;
        };
        let state = self.workspace.chat_windows.remove(ix);
        let _ = self
            .detached
            .remove(ix)
            .update(cx, |_, w, _| w.remove_window());
        for id in state.tabs {
            self.workspace.open(id);
        }
        self.close_settings(window, cx);
        self.open(state.active, window, cx);
        #[cfg(all(windows, not(test)))]
        super::tray_window::show(window, cx);
        window.activate_window();
    }

    pub(super) fn open_to_side(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.workspace.active else {
            return;
        };
        if target == id || self.deleting.contains(&id) || self.ensure_session(id, cx).is_none() {
            return;
        }
        self.take_detached(id, cx);
        self.workspace.place(id, target, Edge::Right);
        self.activate_session(id, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn moving_a_live_chat_preserves_identity_draft_and_single_ownership(cx: &mut TestAppContext) {
        let (main, a, b) = super::super::tests::window(cx);
        let (child, chat) = main
            .update(cx, |s, w, cx| {
                let chat = s.sessions[&a].clone();
                chat.update(cx, |chat, cx| {
                    chat.busy = true;
                    chat.input
                        .update(cx, |input, cx| input.set_text("draft".into(), cx));
                });
                s.run_session_menu(a, "detach-window", w, cx);
                assert_eq!(s.workspace.tabs, vec![b]);
                assert!(s.is_detached(a));
                (s.detached[0], chat)
            })
            .unwrap();
        cx.run_until_parked();
        child
            .update(cx, |view, _, cx| {
                assert_eq!(view.tabs[0].1, chat);
                assert!(chat.read(cx).busy);
                assert_eq!(chat.read(cx).input.read(cx).content, "draft");
            })
            .unwrap();
        main.update(cx, |s, w, cx| {
            s.workspace.preferences.session_tabs = "reuse".into();
            s.open_sidebar_session(a, w, cx);
            assert_eq!(s.workspace.active, Some(b));
            assert_eq!(s.workspace.tabs, vec![b]);
            assert_eq!(s.detached.len(), 1);
            let snapshot = Workspace::restore(
                Some(&s.saved_workspace()),
                &[
                    (a, "/work/another-project".into()),
                    (b, "/work/natsu".into()),
                ],
                "/work/natsu",
            );
            assert_eq!(snapshot.chat_windows[0].tabs, vec![a]);
        })
        .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(child.into(), cx);
        visual.run_until_parked();
        let back = visual.debug_bounds("dock-chat").unwrap();
        visual.simulate_click(back.center(), Default::default());
        visual.run_until_parked();
        main.update(cx, |s, _, cx| {
            assert!(s.detached.is_empty());
            assert!(s.workspace.chat_windows.is_empty());
            assert_eq!(s.workspace.active, Some(a));
            assert_eq!(s.sessions[&a], chat);
            assert_eq!(chat.read(cx).input.read(cx).content, "draft");
            chat.update(cx, |chat, _| chat.busy = false);
        })
        .unwrap();
    }

    #[gpui::test]
    fn detached_chrome_tracks_layout_scale_and_docks_only_the_clicked_tab(cx: &mut TestAppContext) {
        let (main, a, b) = super::super::tests::window(cx);
        let child = main
            .update(cx, |s, w, cx| {
                s.workspace.classic_layout = false;
                s.workspace.new_layout_boxy = false;
                s.layout_changed(cx);
                s.detach_chat(a, w, cx);
                s.move_chat_to_window(b, a, w, cx);
                s.detached[0]
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(child.into(), cx);
        visual.simulate_resize(size(px(420.), px(420.)));
        visual.run_until_parked();
        let first = visual
            .debug_bounds(Box::leak(format!("title-tab-{a}").into_boxed_str()))
            .unwrap();
        let second = visual
            .debug_bounds(Box::leak(format!("title-tab-{b}").into_boxed_str()))
            .unwrap();
        let drag = visual.debug_bounds("detached-drag").unwrap();
        let back = visual.debug_bounds("dock-chat").unwrap();
        let card = visual.debug_bounds("rounded-main-pane").unwrap();
        assert_eq!(first.size.height, px(TITLE_BAR_HEIGHT));
        assert_eq!(second.left() - first.right(), px(2.));
        assert!(second.right() <= drag.left() && drag.right() <= back.left());
        assert_eq!(back.size.width, px(CAPTION_BUTTON_WIDTH));
        assert_eq!(back.center().y, first.center().y);
        assert!(drag.size.width >= px(32.));
        assert_eq!(card.top(), first.bottom());
        assert_eq!(card.left(), px(6.));

        main.update(visual, |s, _, cx| {
            s.toggle_workspace_style(cx);
            s.workspace.preferences.ui_scale = 125;
            s.apply_preferences(cx);
        })
        .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("rounded-main-pane").is_none());
        let zoom = child.update(visual, |_, w, _| w.content_zoom()).unwrap();
        assert_eq!(zoom, 1.25);
        let close = visual
            .debug_bounds(Box::leak(format!("close-title-tab-{a}").into_boxed_str()))
            .unwrap();
        // The simulated platform takes window points, before GPUI unzooms input.
        visual.simulate_click(close.center().map(|p| p * zoom), Default::default());
        visual.run_until_parked();
        main.update(visual, |s, _, _| {
            assert_eq!(s.workspace.chat_windows[0].tabs, vec![b]);
            assert_eq!(s.workspace.active, Some(a));
        })
        .unwrap();
    }

    #[gpui::test]
    fn closing_a_detached_window_returns_all_its_tabs_and_allows_side_by_side(
        cx: &mut TestAppContext,
    ) {
        let (main, a, b) = super::super::tests::window(cx);
        main.update(cx, |s, w, cx| {
            s.run_session_menu(a, "open-side", w, cx);
            assert_eq!(s.workspace.tab_of(a), s.workspace.tab_of(b));
            s.detach_chat(a, w, cx);
            assert!(s.workspace.tab_of(a).is_none());
            assert!(s.workspace.tab_of(b).is_some());
            let summary = locked(&s.store)
                .unwrap()
                .create("codex", "/work/natsu")
                .unwrap();
            let other = summary.id;
            s.add(summary, cx);
            s.move_chat_to_window(other, a, w, cx);
            assert_eq!(s.workspace.chat_windows[0].tabs, vec![a, other]);
            assert_eq!(s.workspace.chat_windows[0].active, other);
            s.open(a, w, cx);
            assert_eq!(s.workspace.chat_windows[0].active, a);
            s.dock_window(s.detached[0].into(), w, cx);
            assert_eq!(s.workspace.active, Some(a));
            assert!(s.workspace.tab_of(other).is_some());
            assert!(s.workspace.tab_of(b).is_some());
            assert!(s.detached.is_empty());
        })
        .unwrap();
        cx.run_until_parked();
    }

    #[gpui::test]
    fn window_title_updates_main_detached_and_quick_together(cx: &mut TestAppContext) {
        use crate::window_title::synced_title;
        let (main, a, _) = super::super::tests::window(cx);
        let (child, quick) = main
            .update(cx, |shell, window, cx| {
                shell.detach_chat(a, window, cx);
                shell.workspace.project = "/work/natsu".into();
                shell.show_quick_composer(window, cx);
                (shell.detached[0], shell.quick.window.unwrap())
            })
            .unwrap();
        cx.run_until_parked();
        for (mode, main_title, child_title, quick_title) in [
            (
                "project",
                "natsu — Natsu",
                "another-project — Natsu",
                "natsu — Natsu",
            ),
            (
                "type",
                "Session — Natsu",
                "Session — Natsu",
                "Quick Composer — Natsu",
            ),
        ] {
            if mode == "type" {
                main.update(cx, |shell, _, cx| {
                    shell.workspace.preferences.window_title = mode.into();
                    shell.apply_preferences(cx);
                    cx.notify();
                })
                .unwrap();
                cx.run_until_parked();
            }
            for (handle, expected) in [
                (gpui::AnyWindowHandle::from(main), main_title),
                (child.into(), child_title),
                (quick.into(), quick_title),
            ] {
                handle
                    .update(cx, |_, window, _| {
                        assert_eq!(synced_title(window).as_deref(), Some(expected));
                    })
                    .unwrap();
            }
        }
    }

    #[gpui::test]
    fn restore_skips_missing_and_already_open_chats(cx: &mut TestAppContext) {
        let (main, a, b) = super::super::tests::window(cx);
        main.update(cx, |s, w, cx| {
            s.workspace.close(a);
            s.workspace.chat_windows = vec![ChatWindow {
                tabs: vec![b, a, a, i64::MAX],
                active: i64::MAX,
                rect: Some([90000., 0., 640., 520.]),
                maximized: false,
            }];
            s.workspace.preferences.window_title = "type".into();
            s.apply_preferences(cx);
            s.restore_chat_windows(w, cx);
        })
        .unwrap();
        cx.run_until_parked();
        main.update(cx, |s, w, cx| {
            s.detached[0]
                .update(cx, |_, window, _| {
                    assert_eq!(
                        crate::window_title::synced_title(window).as_deref(),
                        Some("Session — Natsu")
                    );
                })
                .unwrap();
            assert_eq!(s.workspace.chat_windows.len(), 1);
            assert_eq!(s.workspace.chat_windows[0].tabs, vec![a]);
            assert_eq!(s.workspace.chat_windows[0].active, a);
            assert_eq!(s.workspace.tabs, vec![b]);
            s.dock_chat(a, w, cx);
        })
        .unwrap();
    }
}
