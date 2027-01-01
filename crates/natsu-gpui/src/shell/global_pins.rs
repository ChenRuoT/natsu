//! The sidebar's persistent shortcuts use the existing session pin, independently
//! of the project, worktree and provider filters on the history underneath.
use super::*;

const ROW_HEIGHT: f32 = 42.;

#[derive(Clone)]
struct DragPin {
    id: i64,
    title: String,
}
impl Render for DragPin {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(background_base())
            .text_size(px(12.))
            .text_color(content(1.))
            .child(icon("pin", 12.))
            .child(div().max_w(px(220.)).truncate().child(self.title.clone()))
    }
}

impl Shell {
    /// Rebuild with the history index, never per frame. Only opening a pin loads a chat.
    pub(super) fn global_pin_ids(&self, cx: &App) -> Vec<i64> {
        let mut ids: Vec<_> = self
            .order
            .iter()
            .copied()
            .filter(|&id| {
                let s = self.session_metadata(id, cx).summary;
                s.pinned
                    && s.has_messages
                    && !s.archived
                    && !self.sidebar_hidden_sessions.contains(&id)
                    && !self.orchestration_worker(id)
                    && !self
                        .monos
                        .as_ref()
                        .is_some_and(|m| m.read(cx).hidden_session(id))
                    && self.workspace.projects.contains(&s.cwd)
            })
            .collect();
        let order: HashMap<_, _> = self
            .workspace
            .global_pin_order
            .iter()
            .copied()
            .enumerate()
            .map(|(index, id)| (id, index))
            .collect();
        ids.sort_by_key(|id| {
            (
                order.get(id).copied().unwrap_or(usize::MAX),
                std::cmp::Reverse((self.session_metadata(*id, cx).summary.updated_at, *id)),
            )
        });
        ids
    }

    /// Shift-selection and keyboard traversal remain project-local. Never
    /// include a hidden shortcut in a destructive range selection.
    pub(super) fn ordered_pin_navigation(&self, mut local: Vec<i64>, cx: &App) -> Vec<i64> {
        let pins = self.global_pin_ids(cx);
        if pins.is_empty() {
            return local;
        }
        if self.workspace.global_pins_collapsed {
            let hidden: HashSet<_> = pins.into_iter().collect();
            let groups = self.project_groups();
            local.retain(|id| {
                !hidden.contains(id)
                    || groups.folder_of(*id).is_some()
                    || self.reminders.iter().any(|r| r.session_id == *id)
                    || self.rails.started.contains_key(id)
                    || self.orchestration_summaries.contains_key(id)
            });
            return local;
        }
        let mut remaining: HashSet<_> = local.iter().copied().collect();
        let mut visible: Vec<_> = pins.into_iter().filter(|id| remaining.remove(id)).collect();
        visible.extend(local.into_iter().filter(|id| remaining.contains(id)));
        visible
    }

    fn reorder_pin(&mut self, from: i64, to: i64, cx: &mut Context<Self>) {
        let mut ids = self.global_pin_ids(cx);
        let Some((start, end)) = ids
            .iter()
            .position(|id| *id == from)
            .zip(ids.iter().position(|id| *id == to))
        else {
            return;
        };
        if start != end {
            ids.remove(start);
            ids.insert(end, from);
            self.workspace.global_pin_order = ids;
            self.notify_sidebar(cx);
            self.save_state(cx);
        }
    }

    pub(crate) fn reorder_pin_action(
        &mut self,
        id: i64,
        action: crate::reorderable::ReorderAction,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut ids = self.global_pin_ids(cx);
        let Some(from) = ids.iter().position(|pin| *pin == id) else {
            return false;
        };
        let Some(to) = crate::reorderable::reorder_target_index(from, ids.len(), action) else {
            return false;
        };
        if !crate::reorderable::apply_reorder(&mut ids, from, to) {
            return false;
        }
        self.workspace.global_pin_order = ids;
        self.notify_sidebar(cx);
        self.save_state(cx);
        true
    }

    pub(super) fn global_pins(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let count = self.sidebar_list.global_pins.len();
        if count == 0 {
            return None;
        }
        let collapsed = self.workspace.global_pins_collapsed;
        let entity = cx.entity();
        Some(
            div()
                .px_2()
                .pb_1()
                .flex_shrink_0()
                .border_b_1()
                .border_color(content(0.07))
                .child(
                    div()
                        .id("global-pins")
                        .debug_selector(|| "global-pins".into())
                        .role(Role::Button)
                        .aria_label(tr("Global pins"))
                        .aria_expanded(!collapsed)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(28.))
                        .px_2()
                        .rounded_md()
                        .text_size(px(12.))
                        .text_color(content(0.68))
                        .hover(|s| s.bg(content(0.05)))
                        .child(icon("pin", 13.))
                        .child(div().flex_1().min_w_0().truncate().child(tr("Global pins")))
                        .child(count.to_string())
                        .child(icon(
                            if collapsed {
                                "chevron-right"
                            } else {
                                "chevron-down"
                            },
                            12.,
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.global_pins_collapsed =
                                !this.workspace.global_pins_collapsed;
                            this.selected_sessions.clear();
                            this.selection_anchor = None;
                            this.notify_sidebar(cx);
                            this.save_state(cx);
                        })),
                )
                .when(!collapsed, |d| {
                    d.child(
                        gpui::uniform_list("global-pins-list", count, move |range, _, cx| {
                            entity.update(cx, |this, cx| {
                                range
                                    .filter_map(|index| {
                                        this.sidebar_list
                                            .global_pins
                                            .get(index)
                                            .copied()
                                            .map(|id| (index, id))
                                    })
                                    .filter(|(_, id)| this.session_summaries.contains_key(id))
                                    .map(|(index, id)| this.global_pin_row(id, index, count, cx))
                                    .collect::<Vec<_>>()
                            })
                        })
                        .h(px(ROW_HEIGHT * count.min(4) as f32))
                        .w_full(),
                    )
                })
                .into_any(),
        )
    }

    fn global_pin_row(
        &self,
        id: i64,
        index: usize,
        count: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = self.session_metadata(id, cx);
        let project = self.project_label(&session.summary.cwd);
        let title = session.display_title();
        let local = self.workspace.project == session.summary.cwd;
        let active = self.workspace.active == Some(id) || self.selected_sessions.contains(&id);
        let approval = session.needs_approval();
        let busy = session.busy;
        let status = if approval {
            tr("Need approval")
        } else if busy {
            tr("Working")
        } else {
            ""
        };
        let project_mark = self.project_mark(&session.summary.cwd, 16.);
        if let Some(row) = self.rename_row(&session_groups::RenameTarget::Session(id), cx) {
            return div().h(px(ROW_HEIGHT)).child(row).into_any();
        }
        let focus = self.global_pin_focus_handle(id, cx);
        let entity = cx.entity();
        crate::reorderable::configure_reorderable_item(
            div()
                .id(("global-pin", id as usize))
                .debug_selector(move || format!("global-pin-{id}"))
                .role(Role::Button)
                .aria_label(format!("{title} · {project} {status}"))
                .group("global-pin"),
            crate::reorderable::ReorderAxis::Vertical,
            index,
            count,
            &focus,
            move |action, _, cx| {
                entity.update(cx, |this, cx| {
                    this.reorder_pin_action(id, action, cx);
                });
            },
        )
        .cursor_pointer()
        .w_full()
        .h(px(ROW_HEIGHT))
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .rounded_md()
        .when(active, |d| d.bg(accent_color().opacity(0.14)))
        .when(!active, |d| d.hover(|s| s.bg(content(0.06))))
        .drag_over::<DragPin>(|s, _, _, _| s.bg(accent_color().opacity(0.2)))
        .child(project_mark)
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .text_color(content(0.92))
                        .child(title.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(11.))
                        .line_height(px(15.))
                        .text_color(content(0.55))
                        .child(project),
                ),
        )
        .when(self.is_detached(id), |d| {
            d.child(icon("external-link", 13.).text_color(content(0.65)))
        })
        .when(approval || busy, |d| {
            d.child(
                div()
                    .debug_selector(move || format!("global-pin-status-{id}"))
                    .flex_shrink_0()
                    .text_size(px(11.))
                    .text_color(if approval {
                        warning_ink()
                    } else {
                        accent_color()
                    })
                    .child(status),
            )
        })
        .child(
            div()
                .id(("global-pin-menu", id as usize))
                .debug_selector(move || format!("global-pin-menu-{id}"))
                .role(Role::Button)
                .aria_label(tr("More pin actions"))
                .size(px(20.))
                .flex_shrink_0()
                .rounded_md()
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(content(0.1)))
                .child(
                    icon("more-horizontal", 13.)
                        .opacity(0.35)
                        .group_hover("global-pin", |s| s.opacity(1.)),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(
                    cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_menu(
                            MenuTarget::GlobalPin(id),
                            Anchor::Point(event.position()),
                            window,
                            cx,
                        );
                    }),
                ),
        )
        .child(
            div()
                .id(("unpin", id as usize))
                .debug_selector(move || format!("global-unpin-{id}"))
                .role(Role::Button)
                .aria_label(tr("Unpin"))
                .size(px(20.))
                .flex_shrink_0()
                .rounded_md()
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(content(0.1)))
                .child(
                    icon("pin-off", 13.)
                        .opacity(0.35)
                        .group_hover("global-pin", |s| s.opacity(1.)),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.selected_sessions.clear();
                    this.run_session_menu(id, "pin", window, cx);
                })),
        )
        .on_drag(DragPin { id, title }, |pin, _, _, cx| {
            cx.new(|_| pin.clone())
        })
        .on_drop(cx.listener(move |this, pin: &DragPin, _, cx| this.reorder_pin(pin.id, id, cx)))
        .on_click(
            cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                if local {
                    this.click_sidebar_session(id, event, window, cx)
                } else {
                    this.close_menu(cx);
                    this.selected_sessions.clear();
                    this.selection_anchor = Some(id);
                    this.open(id, window, cx);
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                this.close_menu(cx);
                if local {
                    if !this.selected_sessions.contains(&id)
                        || !this.sidebar_session_ids(cx).contains(&id)
                    {
                        this.selected_sessions.clear();
                    }
                    this.open_menu(
                        MenuTarget::Session(id),
                        Anchor::Point(event.position),
                        window,
                        cx,
                    );
                } else {
                    this.open_menu(
                        MenuTarget::GlobalPin(id),
                        Anchor::Point(event.position),
                        window,
                        cx,
                    );
                }
            }),
        )
        .into_any()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    #[gpui::test]
    fn pins_cross_projects_and_bypass_worktree_and_provider_filters(cx: &mut TestAppContext) {
        let (window, a, b) = super::super::tests::window(cx);
        window
            .update(cx, |shell, w, cx| {
                assert_eq!(shell.workspace.active, Some(b));
                shell.run_session_menu(a, "pin", w, cx);
                shell.workspace.session_filters.toggle_provider("codex");
                shell.worktree_focus.insert(
                    "/work/another-project".to_owned(),
                    crate::worktree_switcher::WorktreeFocus {
                        path: "/work/feature".to_owned(),
                        branch: Some("feature".to_owned()),
                    },
                );
                assert_eq!(shell.global_pin_ids(cx), [a]);
                assert!(!shell.sidebar_session_ids(cx).contains(&a));
            })
            .unwrap();
        cx.run_until_parked();
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let row = Box::leak(format!("global-pin-{a}").into_boxed_str()) as &'static str;
        let target = visual.debug_bounds(row).unwrap();
        visual.simulate_click(target.center(), Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, cx| {
                assert_eq!(shell.workspace.active, Some(a));
                assert_eq!(shell.workspace.project, "/work/another-project");
                assert_eq!(shell.working_copy(), "/work/feature");
                assert!(!shell.sidebar_session_ids(cx).contains(&a));
                assert_eq!(shell.global_pin_ids(cx), [a]);
                shell.workspace.classic_layout = true;
                shell.invalidate_chrome(cx);
                cx.notify();
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds(row).is_some());
        let unpin = visual
            .debug_bounds(Box::leak(format!("global-unpin-{a}").into_boxed_str()))
            .unwrap();
        visual.simulate_click(unpin.center(), Default::default());
        visual.run_until_parked();
        assert!(visual.debug_bounds("global-pins").is_none());
        window
            .update(visual, |shell, _, cx| {
                assert!(!shell.session_metadata(a, cx).summary.pinned);
            })
            .unwrap();
    }

    #[gpui::test]
    fn drag_and_collapse_pins_persist_without_reordering_tabs(cx: &mut TestAppContext) {
        let (window, a, b) = super::super::tests::window(cx);
        let tabs = window
            .update(cx, |shell, w, cx| {
                shell.sessions[&b].update(cx, |chat, _| chat.summary.has_messages = true);
                for id in [a, b] {
                    shell.run_session_menu(id, "pin", w, cx);
                }
                shell.workspace.global_pin_order = vec![a, b];
                shell.invalidate_chrome(cx);
                shell.workspace.tabs.clone()
            })
            .unwrap();
        cx.run_until_parked();
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let row = |id| Box::leak(format!("global-pin-{id}").into_boxed_str()) as &'static str;
        let from = visual.debug_bounds(row(a)).unwrap().center();
        let to = visual.debug_bounds(row(b)).unwrap().center();
        assert!(from.y < to.y);
        visual.simulate_mouse_down(from, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(
            gpui::point(from.x + px(12.), from.y),
            MouseButton::Left,
            Default::default(),
        );
        visual.simulate_mouse_move(to, MouseButton::Left, Default::default());
        visual.run_until_parked();
        visual.simulate_mouse_up(to, MouseButton::Left, Default::default());
        visual.run_until_parked();
        assert!(
            visual.debug_bounds(row(a)).unwrap().top() > visual.debug_bounds(row(b)).unwrap().top()
        );
        let heading = visual.debug_bounds("global-pins").unwrap();
        visual.simulate_click(heading.center(), Default::default());
        visual.run_until_parked();
        assert!(visual.debug_bounds(row(a)).is_none());
        window
            .update(visual, |shell, _, cx| {
                let saved: Workspace =
                    serde_json::from_str(&shell.latest_state.lock().unwrap()).unwrap();
                assert_eq!(saved.global_pin_order, [b, a]);
                assert!(saved.global_pins_collapsed);
                assert_eq!(shell.workspace.tabs, tabs);
                assert!(!shell.sidebar_navigation_ids(cx).contains(&b));
                shell.sessions[&a].update(cx, |chat, _| chat.summary.archived = true);
                assert_eq!(shell.global_pin_ids(cx), [b]);
                shell.sidebar_hidden_sessions.insert(b);
                assert!(shell.global_pin_ids(cx).is_empty());
            })
            .unwrap();
    }
}
