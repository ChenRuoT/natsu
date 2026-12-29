//! Settings layout, search targets and bindings to Natsu UI controls.
use super::SettingsView;
use crate::{
    popover::{Align, Anchor, AnchorSlot, Side, popover},
    theme::*,
};
use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, Hsla, Role, SharedString, Stateful, div,
    prelude::*, px, relative, rgb,
};
use natsu_core::i18n::{tr, tr_fmt};

pub(super) const RED: u32 = 0xf87171;
/// `text-[12px] leading-relaxed` and `text-[13px]` line boxes.
const RELAXED_12: f32 = 19.5;

pub(super) fn red(alpha: f32) -> Hsla {
    let mut color: Hsla = rgb(RED).into();
    color.a = alpha;
    color
}
pub(super) fn accent(alpha: f32) -> Hsla {
    let mut color: Hsla = accent_color();
    color.a = alpha;
    color
}

/// PageHeader: the page's title and what it is for.
pub(super) fn page_header(title: &'static str, description: &'static str) -> Div {
    div()
        .debug_selector(|| "settings-page-header".into())
        .pb_4()
        .child(
            div()
                .text_size(px(20.))
                .line_height(px(25.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(content(1.))
                .child(title),
        )
        .child(
            div()
                .mt(px(6.))
                .max_w(px(576.))
                .text_size(px(13.))
                .line_height(px(21.125))
                .text_color(content(0.45))
                .child(description),
        )
}

/// A muted line inside a group card: an empty state or a hint.
pub(super) fn note(text: impl Into<SharedString>) -> AnyElement {
    div()
        .px_4()
        .py(px(14.))
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(content(0.45))
        .child(text.into())
        .into_any_element()
}

/// SecondaryButton.tsx.
pub(crate) fn secondary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    danger: bool,
    disabled: bool,
) -> Stateful<Div> {
    button_base(id, label).map(|d| {
        if disabled {
            d.opacity(0.4).text_color(if danger {
                rgb(RED).into()
            } else {
                content(0.7)
            })
        } else if danger {
            d.cursor_pointer()
                .text_color(rgb(RED))
                .hover(|s| s.border_color(red(0.4)).bg(red(0.1)))
        } else {
            d.cursor_pointer()
                .text_color(content(0.7))
                .hover(|s| s.bg(content(0.1)).text_color(content(1.)))
        }
    })
}

fn button_base(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.))
        .rounded_md()
        .border_1()
        .border_color(content(0.1))
        .px(px(10.))
        .py_1()
        .text_size(px(12.))
        .line_height(px(16.))
        .whitespace_nowrap()
}

/// Borderless, square icon actions used by SkillsPage and MonoRow.
pub(super) fn icon_action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    path: &'static str,
    side: f32,
    icon_side: f32,
    alpha: f32,
    disabled: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.into())
        .group("settings-icon-action")
        .size(px(side))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(if side == 20. { 4. } else { 6. }))
        .text_color(content(alpha))
        .when(disabled, |d| d.opacity(0.4))
        .when(!disabled, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(content(0.1)).text_color(content(1.)))
        })
        .child(
            icon(path, icon_side)
                .text_color(content(alpha))
                .when(!disabled, |i| {
                    i.group_hover("settings-icon-action", |s| s.text_color(content(1.)))
                }),
        )
}

pub(crate) fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    disabled: bool,
) -> Stateful<Div> {
    let mut ink = shell_fill();
    ink.a = 1.;
    button_base(id, label)
        .border_0()
        .bg(content(1.))
        .text_color(ink)
        .font_weight(gpui::FontWeight::MEDIUM)
        .map(|d| {
            if disabled {
                d.opacity(0.4)
            } else {
                d.cursor_pointer()
                    .hover(move |s| s.bg(content(0.85)).text_color(ink))
            }
        })
}

impl SettingsView {
    pub(super) fn flashing(&self, id: Option<&str>) -> bool {
        id.is_some() && self.revealed.as_deref() == id
    }

    /// Group: a titled card. `first` drops the `pt-8` the CSS `first:` does.
    pub(super) fn group(
        &self,
        id: Option<&'static str>,
        first: bool,
        title: impl IntoElement,
        description: Option<SharedString>,
        action: Option<AnyElement>,
        children: Vec<AnyElement>,
    ) -> AnyElement {
        let flash = self.flashing(id);
        div()
            .relative()
            .when(!first, |d| d.pt_8())
            .when_some(id, |d, id| d.child(self.reveal_probe(id)))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_4()
                    .pb(px(10.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .line_height(px(19.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(content(1.))
                                    .child(title),
                            )
                            .when_some(description, |d, text| {
                                d.child(
                                    div()
                                        .mt_1()
                                        .text_size(px(12.))
                                        .line_height(px(RELAXED_12))
                                        .text_color(content(0.45))
                                        .child(text),
                                )
                            }),
                    )
                    .when_some(action, |d, action| {
                        d.child(div().flex_shrink_0().pb(px(2.)).child(action))
                    }),
            )
            .child(
                div()
                    .rounded(natsu_ui::GROUP)
                    .when(flash, |d| d.border_1().border_color(accent(0.6)))
                    .child(natsu_ui::Group::new().compact().children(children)),
            )
            .into_any_element()
    }

    /// Row: a label and description beside its controls. Rows draw their
    /// own top rule, which reads the same as Tailwind's `border-b` with
    /// `last:border-b-0`.
    pub(super) fn row(
        &self,
        id: Option<&'static str>,
        first: bool,
        label: impl IntoElement,
        description: Option<SharedString>,
        controls: Vec<AnyElement>,
    ) -> AnyElement {
        let flash = self.flashing(id);
        let narrow =
            self.scroll.bounds().size.width > px(0.) && self.scroll.bounds().size.width < px(560.);
        let toggle_only = id.is_some_and(|id| {
            matches!(
                id,
                "sounds"
                    | "notifications"
                    | "tab-animations"
                    | "notes"
                    | "quick-composer"
                    | "working-agents"
                    | "action-opens-terminal"
                    | "close-to-tray"
                    | "main-pane-glass"
                    | "show-excluded-files"
                    | "anchor-prompts"
                    | "paced-reveal"
                    | "collapse-tool-groups"
                    | "fold-finished-work"
                    | "composer-autocorrect"
                    | "format-on-save"
                    | "composer-mascot"
                    | "empty-session-games"
                    | "show-remaining-usage"
                    | "mask-emails"
                    | "claude-hooks"
                    | "claude-entrypoint"
                    | "monos-enabled"
                    | "rail-monos-pinned"
                    | "mono-menu-bar-icon"
                    | "show-archived"
            )
        });
        let stacked = narrow && !toggle_only;
        div()
            .debug_selector(|| format!("settings-row-{}", id.unwrap_or("anonymous")))
            .relative()
            .flex()
            .items_start()
            .map(|d| {
                if stacked {
                    d.flex_col().gap_3()
                } else {
                    d.gap_6()
                }
            })
            .px_1()
            .py(px(6.))
            .when(!first, |d| d.border_t_1().border_color(content(0.05)))
            .when(flash, |d| d.bg(accent(0.1)))
            .when_some(id, |d, id| d.child(self.reveal_probe(id)))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(19.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(content(1.))
                            .child(label),
                    )
                    .when_some(description, |d, text| {
                        d.child(
                            div()
                                .mt_1()
                                .text_size(px(12.))
                                .line_height(px(RELAXED_12))
                                .text_color(content(0.72))
                                .child(text),
                        )
                    }),
            )
            .child(
                div()
                    .min_w_0()
                    .map(|d| {
                        if stacked {
                            d.max_w_full()
                        } else {
                            d.max_w(relative(0.6))
                        }
                    })
                    .flex_shrink_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .map(|d| {
                        if stacked {
                            d.justify_start()
                        } else {
                            d.justify_end()
                        }
                    })
                    .gap_2()
                    .children(controls),
            )
            .into_any_element()
    }

    /// Where search lands: each target reports its place in the page.
    pub(in crate::settings) fn reveal_probe(&self, id: &'static str) -> AnyElement {
        let slot = self.targets.borrow_mut().entry(id).or_default().clone();
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(slot.layout_probe())
            .into_any_element()
    }

    /// Keep a stable search and test target around the switch.
    pub(super) fn toggle(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        on: bool,
        disabled: bool,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Self, bool, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let switch = natsu_ui::Switch::new(SharedString::from(format!("toggle-{id}")), label, on)
            .when(disabled, |s| s.disabled(tr("Unavailable")))
            .on_change(cx.listener(move |this, value: &bool, _, cx| change(this, *value, cx)));
        div()
            .flex_shrink_0()
            .debug_selector(move || format!("settings-toggle-{id}"))
            .child(switch)
            .into_any_element()
    }

    pub(super) fn segmented(
        &self,
        id: &'static str,
        label: &'static str,
        value: &str,
        options: &[(&'static str, &str)],
        cx: &mut Context<Self>,
        change: impl Fn(&mut Self, &'static str, &mut Context<Self>) + Clone + 'static,
    ) -> AnyElement {
        crate::ui::segmented(
            SharedString::from(format!("segmented-{id}")),
            label,
            value,
            options,
            cx,
            change,
        )
        .into_any_element()
    }

    /// Select: a bordered trigger opening a listbox popover below it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn select(
        &self,
        id: &'static str,
        label: &'static str,
        value: &str,
        options: Vec<(String, SharedString, Option<AnyElement>)>,
        width: Option<f32>,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Self, String, &mut Context<Self>) + Clone + 'static,
    ) -> AnyElement {
        // Custom project/provider icons and unlisted saved models require the
        // host list. Plain choices use the same keyboard path as Appearance.
        if let Some(index) = options.iter().position(|(key, _, _)| key == value)
            && options
                .iter()
                .all(|(_, text, icon)| icon.is_none() && text.chars().count() <= 24)
        {
            let items = options
                .iter()
                .map(|(_, text, _)| natsu_ui::MenuItem::new(text.clone()));
            let select = natsu_ui::Select::new(
                SharedString::from(format!("select-{id}")),
                tr(label),
                items,
                index,
            )
            .when(options.len() > SEARCHABLE_SELECT, |s| {
                s.filterable().filter_hint(tr("Search"))
            });
            let keys: Vec<_> = options.into_iter().map(|(key, _, _)| key).collect();
            return div()
                .debug_selector(move || format!("settings-select-{id}"))
                .when_some(width, |d, width| d.w(px(width)))
                .child(select.on_change(
                    cx.listener(move |this, i: &usize, _, cx| change(this, keys[*i].clone(), cx)),
                ))
                .into_any_element();
        }
        let open = self.select_open == Some(id);
        let slot: AnchorSlot = self
            .select_anchors
            .borrow_mut()
            .entry(id)
            .or_default()
            .clone();
        let selected = options.iter().position(|(v, _, _)| v == value);
        let mut options = options;
        let (trigger_label, trigger_icon) = match selected {
            Some(ix) => {
                let (_, text, icon) = &mut options[ix];
                (text.clone(), icon.take())
            }
            None => (SharedString::from(value.to_owned()), None),
        };
        // Long lists get a filter field; the list shows only matching rows.
        let searchable = options.len() > SEARCHABLE_SELECT;
        let query = if open && searchable {
            self.select_query.trim().to_lowercase()
        } else {
            String::new()
        };
        if !query.is_empty() {
            options.retain(|(_, text, _)| text.to_lowercase().contains(&query));
        }
        let values: Vec<String> = options.iter().map(|(v, _, _)| v.clone()).collect();
        let weak = cx.weak_entity();
        div()
            .relative()
            .map(|d| match width {
                Some(w) => d.w(px(w)),
                None => d.max_w(px(208.)),
            })
            .child(
                div()
                    .id(SharedString::from(format!("select-{id}")))
                    .debug_selector(move || format!("settings-select-{id}"))
                    .role(Role::ComboBox)
                    .aria_label(tr_fmt(
                        "{label}: {value}",
                        &[("label", &tr(label)), ("value", &trigger_label)],
                    ))
                    .aria_expanded(open)
                    .relative()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(content(0.1))
                    .bg(content(0.05))
                    .px_2()
                    .py_1()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(content(1.))
                    .cursor_pointer()
                    .hover(|s| s.border_color(content(0.2)))
                    .child(slot.probe())
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .when_some(trigger_icon, |d, icon| {
                                d.child(
                                    div()
                                        .size_4()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon),
                                )
                            })
                            .child(div().min_w_0().truncate().child(trigger_label)),
                    )
                    .child(
                        icon("chevron-down-hi", 14.)
                            .text_color(content(0.5))
                            .when(open, |s| {
                                s.with_transformation(gpui::Transformation::rotate(
                                    gpui::percentage(0.5),
                                ))
                            }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.select_open == Some(id) {
                            this.select_open = None;
                        } else {
                            this.select_open = Some(id);
                            this.select_active = selected.unwrap_or(0);
                            this.select_scroll.scroll_to_item(this.select_active);
                            this.select_query.clear();
                            if searchable {
                                this.select_filter
                                    .update(cx, |i, cx| i.set_text(String::new(), cx));
                                window.focus(
                                    &gpui::Focusable::focus_handle(&this.select_filter, cx),
                                    cx,
                                );
                            } else {
                                window.focus(&this.select_focus, cx);
                            }
                        }
                        cx.notify();
                    })),
            )
            .when(open, |d| {
                let active = self.select_active;
                let rows = options
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (option, text, icon_el))| {
                        let is_selected = option == value;
                        let highlighted = ix == active;
                        let change = change.clone();
                        div()
                            .id(SharedString::from(format!("select-{id}-{ix}")))
                            .debug_selector(move || format!("settings-option-{id}-{ix}"))
                            .role(Role::ListBoxOption)
                            .aria_label(text.clone())
                            .aria_selected(is_selected)
                            .w_full()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded_lg()
                            .px_2()
                            .py(px(6.))
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(content(1.))
                            .cursor_pointer()
                            .map(|d| {
                                if highlighted || is_selected {
                                    d.bg(content(0.1))
                                } else {
                                    d.hover(|s| s.bg(content(0.05)))
                                }
                            })
                            .when_some(icon_el, |d, icon_el| {
                                d.child(
                                    div()
                                        .size_4()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon_el),
                                )
                            })
                            .child(div().min_w_0().flex_1().truncate().child(text))
                            .when(is_selected, |d| {
                                d.child(icon("check-hi", 14.).text_color(content(1.)))
                            })
                            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                                if this.select_active != ix {
                                    this.select_active = ix;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_open = None;
                                change(this, option.clone(), cx);
                                window.focus(&this.focus, cx);
                                cx.notify();
                            }))
                    })
                    .collect::<Vec<_>>();
                let count = rows.len();
                let filter = searchable.then(|| {
                    div()
                        .flex_shrink_0()
                        .h(px(28.))
                        .mb_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded_md()
                        .border_1()
                        .border_color(content(0.1))
                        .px_2()
                        .child(icon("search-01", 14.).text_color(content(0.45)))
                        .child(div().min_w_0().flex_1().child(self.select_filter.clone()))
                });
                let keys_change = change.clone();
                d.child(
                    popover(
                        SharedString::from(format!("select-popover-{id}")),
                        Anchor::Slot(slot),
                    )
                    .side(Side::Bottom)
                    .align(Align::End)
                    .width(280.)
                    .max_height(320.)
                    .padding(4.)
                    .on_dismiss(move |window, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.select_open = None;
                            window.focus(&this.focus, cx);
                            cx.notify();
                        });
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .children(filter)
                            .child(
                                div()
                                    .id(SharedString::from(format!("select-list-{id}")))
                                    .role(Role::ListBox)
                                    .aria_label(label)
                                    .track_focus(&self.select_focus)
                                    .track_scroll(&self.select_scroll)
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .children(rows)
                                    .when(count == 0, |d| {
                                        d.child(
                                            div()
                                                .px_2()
                                                .py(px(6.))
                                                .text_size(px(12.))
                                                .line_height(px(16.))
                                                .text_color(content(0.5))
                                                .child(tr("No matches")),
                                        )
                                    }),
                            )
                            .on_key_down(cx.listener(
                                move |this, event: &gpui::KeyDownEvent, window, cx| {
                                    let key = event.keystroke.key.as_str();
                                    let last = count.saturating_sub(1);
                                    match key {
                                        "down" => {
                                            this.select_active = (this.select_active + 1).min(last)
                                        }
                                        "up" => {
                                            this.select_active =
                                                this.select_active.saturating_sub(1)
                                        }
                                        "home" => this.select_active = 0,
                                        "end" => this.select_active = last,
                                        "enter" | "tab" => {
                                            if let Some(v) = values.get(this.select_active) {
                                                keys_change(this, v.clone(), cx);
                                            }
                                            this.select_open = None;
                                            window.focus(&this.focus, cx);
                                        }
                                        "escape" => {
                                            this.select_open = None;
                                            window.focus(&this.focus, cx);
                                        }
                                        _ => return,
                                    }
                                    this.select_scroll.scroll_to_item(this.select_active);
                                    cx.stop_propagation();
                                    cx.notify();
                                },
                            )),
                    ),
                )
            })
            .into_any_element()
    }
}

/// Selects with more options than this get a filter field.
const SEARCHABLE_SELECT: usize = 8;

impl SettingsView {
    pub(super) fn project_picker(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let options = self
            .ctx
            .projects
            .iter()
            .map(|(path, label)| {
                (
                    path.clone(),
                    SharedString::from(label.clone()),
                    Some(icon("folder", 14.).into_any_element()),
                )
            })
            .collect();
        let value = self.selected_project.clone();
        self.select(
            "settings-project",
            "Project",
            &value,
            options,
            None,
            cx,
            |this, value, cx| {
                this.selected_project = value;
                this.refresh(cx);
            },
        )
    }
    pub(super) fn refresh_button(
        &self,
        id: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        secondary_button(id, label, false, self.discovery_loading)
            .child(icon("refresh-cw", 14.))
            .child(label)
            .when(!self.discovery_loading, |d| {
                d.on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
            })
            .into_any_element()
    }
}
