//! Compact semantic tool captions with clickable file targets.
use super::{TranscriptView, tasks};
use crate::markdown;
use crate::theme::*;
use gpui::{AnyElement, Context, Div, Role, div, prelude::*, px, rgb};
use natsu_core::i18n::{tr, tr_ctx, tr_fmt};
use natsu_core::tool::{CommandStep, ToolCall, ToolState};
use std::sync::Arc;

fn translate_handoff_source(from: &str) -> &str {
    if from == "the previous model" {
        tr("the previous model")
    } else {
        from
    }
}

fn translate_milestone_label(label: &str) -> String {
    match label {
        "Compacting context…" => tr("Compacting context…").into(),
        "Context compacted" => tr("Context compacted").into(),
        "Context compaction failed" => tr("Context compaction failed").into(),
        "Context compaction cancelled" => tr("Context compaction cancelled").into(),
        _ => {
            if let Some(from) = label.strip_prefix("Transferring from ") {
                let from = translate_handoff_source(from);
                tr_fmt("Transferring from {from}", &[("from", &from)])
            } else if let Some(from) = label.strip_prefix("Transferred from ") {
                let from = translate_handoff_source(from);
                tr_fmt("Transferred from {from}", &[("from", &from)])
            } else if let Some(from) = label
                .strip_prefix("Transfer from ")
                .and_then(|s| s.strip_suffix(" failed"))
            {
                let from = translate_handoff_source(from);
                tr_fmt("Transfer from {from} failed", &[("from", &from)])
            } else if let Some(from) = label
                .strip_prefix("Transfer from ")
                .and_then(|s| s.strip_suffix(" cancelled"))
            {
                let from = translate_handoff_source(from);
                tr_fmt("Transfer from {from} cancelled", &[("from", &from)])
            } else {
                label.to_owned()
            }
        }
    }
}

/// Translates a tool step's action/target pair at the rendering boundary while
/// leaving `ToolPresentation` in English for `search_patterns()` and branching.
fn translate_step(action: &str, target: &str) -> (String, String) {
    let whole_phrase = match (action, target) {
        ("Planning", "a chart") => Some(tr("Planning a chart")),
        ("Planned", "a chart") => Some(tr("Planned a chart")),
        ("Checking", "a chart") => Some(tr("Checking a chart")),
        ("Checked", "a chart") => Some(tr("Checked a chart")),
        ("Remembering", "that") => Some(tr("Remembering that")),
        ("Remembered", "that") => Some(tr("Remembered that")),
        ("Checking", "memory") => Some(tr("Checking memory")),
        ("Checked", "memory") => Some(tr("Checked memory")),
        ("Starting", "a session") => Some(tr("Starting a session")),
        ("Started", "a session") => Some(tr("Started a session")),
        ("Messaging", "a session") => Some(tr("Messaging a session")),
        ("Messaged", "a session") => Some(tr("Messaged a session")),
        ("Checking", "sessions") => Some(tr("Checking sessions")),
        ("Checked", "sessions") => Some(tr("Checked sessions")),
        ("Updating", "a session") => Some(tr("Updating a session")),
        ("Updated", "a session") => Some(tr("Updated a session")),
        ("Writing", "a document") => Some(tr("Writing a document")),
        ("Wrote", "a document") => Some(tr("Wrote a document")),
        ("Reading", "documents") => Some(tr("Reading documents")),
        ("Read", "documents") => Some(tr("Read documents")),
        ("Writing", "a note") => Some(tr("Writing a note")),
        ("Wrote", "a note") => Some(tr("Wrote a note")),
        ("Reading", "notes") => Some(tr("Reading notes")),
        ("Read", "notes") => Some(tr("Read notes")),
        ("Checking", "habits") => Some(tr("Checking habits")),
        ("Checked", "habits") => Some(tr("Checked habits")),
        ("Running", "a habit") => Some(tr("Running a habit")),
        ("Ran", "a habit") => Some(tr("Ran a habit")),
        ("Updating", "habits") => Some(tr("Updating habits")),
        ("Updated", "habits") => Some(tr("Updated habits")),
        ("Updating", "instructions") => Some(tr("Updating instructions")),
        ("Updated", "instructions") => Some(tr("Updated instructions")),
        ("Checking", "instructions") => Some(tr("Checking instructions")),
        ("Checked", "instructions") => Some(tr("Checked instructions")),
        ("Checking", "models") => Some(tr("Checking models")),
        ("Checked", "models") => Some(tr("Checked models")),
        ("Preparing", "a card") => Some(tr("Preparing a card")),
        ("Prepared", "a card") => Some(tr("Prepared a card")),
        ("Organizing", "the project") => Some(tr("Organizing the project")),
        ("Organized", "the project") => Some(tr("Organized the project")),
        ("Using", "the app") => Some(tr("Using the app")),
        ("Used", "the app") => Some(tr("Used the app")),
        _ => None,
    };
    if let Some(phrase) = whole_phrase {
        return (phrase.to_owned(), String::new());
    }
    let display_action = match action {
        "Read" => tr("Read"),
        "Write" => tr("Write"),
        "Edit" => tr_ctx("tool step", "Edit"),
        "List" => tr("List"),
        "Search" => tr_ctx("tool step", "Search"),
        "Find" => tr_ctx("tool step", "Find"),
        "Run" => tr("Run"),
        "Drawing" => tr("Drawing"),
        "Drew" => tr("Drew"),
        other => other,
    };
    let display_target = if matches!(action, "Drawing" | "Drew") && target == "a chart" {
        tr("a chart").to_owned()
    } else {
        target.to_owned()
    };
    (display_action.to_owned(), display_target)
}

/// Shell plumbing that says nothing about what a chained command was for.
fn is_noise(step: &CommandStep) -> bool {
    step.action == "Run"
        && matches!(
            step.command.split_whitespace().next(),
            Some("cd" | "pwd" | "echo" | "printf" | "true" | "false" | "sleep" | "clear")
        )
}

/// `git status --short` reads as `git status`; flags and paths are detail.
fn command_label(command: &str) -> String {
    let mut words = command.split_whitespace();
    let program = words.next().unwrap_or("");
    let program = program.rsplit('/').next().unwrap_or(program);
    match words.next() {
        Some(sub)
            if !sub.starts_with('-')
                && !sub.contains(['/', '.', '=', '\'', '"'])
                && sub.len() <= 16 =>
        {
            format!("{program} {sub}")
        }
        _ => program.to_owned(),
    }
}

/// A shared fixed box keeps overflow counts aligned with the pattern pills.
fn search_pill() -> Div {
    div()
        .flex()
        .min_w_0()
        .h(px(24.))
        .items_center()
        .px_2()
        .border_1()
        .border_color(content(0.))
        .rounded(px(6.))
        .bg(content(0.06))
}

fn file_button(d: gpui::Stateful<Div>, path: crate::file_editor::FileLink) -> gpui::Stateful<Div> {
    let menu = Arc::new(path.clone());
    d.role(Role::Button)
        .aria_label(tr_fmt("Open {path}", &[("path", &path.label())]))
        .cursor_pointer()
        .hover(|style| style.text_color(rgb(0x7dd3fc)))
        .on_mouse_down(gpui::MouseButton::Right, move |event, window, cx| {
            markdown::link_menu(
                &menu.label(),
                Some(menu.clone()),
                event.position,
                window,
                cx,
            );
            cx.stop_propagation();
        })
        .tab_index(0)
        .focus_visible(crate::theme::focus_ring)
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            window.dispatch_action(Box::new(crate::file_editor::OpenPath(path.clone())), cx);
        })
}

impl TranscriptView {
    /// `tiled`: the row leads with its own tile, so the line drops the
    /// inline logo a Natsu tool would otherwise carry.
    pub(super) fn tool(
        &mut self,
        tool: &ToolCall,
        start: usize,
        tiled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.tool_line(tool, start, None, None, tiled, cx)
    }

    pub(super) fn tool_in(
        &mut self,
        tool: &ToolCall,
        start: usize,
        scope: Option<&str>,
        width: Option<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.tool_line(tool, start, scope, width, false, cx)
    }

    fn tool_line(
        &mut self,
        tool: &ToolCall,
        start: usize,
        scope: Option<&str>,
        width: Option<gpui::Pixels>,
        tiled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(panel) = tasks::render(self, tool, start, width, cx) {
            return panel;
        }
        let identity = scope.map_or_else(|| start.to_string(), |scope| format!("{start}:{scope}"));
        if tool.is_milestone() {
            let running = tool.state == ToolState::Running;
            let failed = tool.state == ToolState::Failed;
            let label = translate_milestone_label(&tool.summary().0);
            return div()
                .id(gpui::SharedString::from(format!("tool:{identity}")))
                .debug_selector(move || format!("tool-{start}"))
                .role(Role::Group)
                .aria_label(label.clone())
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_2()
                .py_1()
                .line_height(px(20.))
                .text_color(if failed {
                    rgb(0xf87171).into()
                } else {
                    content(0.55)
                })
                .child(if running {
                    div()
                        .size(px(14.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::session_mark::spinner(
                            gpui::SharedString::from(format!("compaction-loader:{identity}")),
                            crate::pulse::Rate::Half,
                        ))
                        .into_any_element()
                } else {
                    let glyph = match tool.state {
                        ToolState::Completed => "check",
                        ToolState::Failed => "close",
                        _ => "minus",
                    };
                    icon(glyph, 14.)
                        .text_color(if failed {
                            rgb(0xf87171).into()
                        } else {
                            content(0.45)
                        })
                        .into_any_element()
                })
                .child(div().min_w_0().truncate().child(if running {
                    crate::activity::shimmer(label, self.started_at.elapsed().as_secs_f32())
                } else {
                    div().child(label).into_any_element()
                }))
                .into_any_element();
        }
        let base = self.tool_context(start).for_tool(&tool.id);
        let shown = tool.presentation_in(Some(&base.root));
        let context = base.operation(&shown.directories);
        let visual = tool.visual_step().is_some();
        let failed = matches!(tool.state, ToolState::Failed | ToolState::Cancelled);
        let is_search =
            matches!(shown.action.as_str(), "Find" | "Search") && !shown.target.is_empty();
        let action = if is_search { "Search" } else { &shown.action };
        let (display_action, display_target) = translate_step(action, &shown.target);
        let is_file = matches!(shown.action.as_str(), "Read" | "Edit" | "Write" | "List");
        let link = |path: &str, line: Option<u64>| {
            context.link(
                path,
                line.map(|line| {
                    (
                        line.max(1) as usize,
                        shown.column.unwrap_or(1).max(1) as usize,
                    )
                }),
            )
        };
        let target_path = if is_file {
            shown
                .file_path
                .as_deref()
                .map(|path| link(path, shown.start_line))
        } else {
            None
        };
        let chain = shown.action == "Run" && !shown.steps.is_empty();
        let caption = match (&shown.description, chain) {
            (Some(description), true) => description.clone(),
            _ if display_target.is_empty() => display_action.clone(),
            _ => format!("{display_action} {display_target}"),
        };
        let state_label = match tool.state {
            ToolState::Running => tr("Running"),
            ToolState::Completed => tr("Completed"),
            ToolState::Failed => tr("Failed"),
            ToolState::Cancelled => tr("Cancelled"),
        };
        // Chained commands and failures share one disclosure: steps, then error.
        let error_key = format!("tool-detail:{start}:{}", tool.id);
        let error_open = self.agent_panels.part_open(&error_key, false);
        let has_error = failed && !tool.output.trim().is_empty();
        let has_detail = has_error || chain;
        let chips = if chain {
            let mut seen = std::collections::HashSet::new();
            let chips: Vec<_> = shown
                .steps
                .iter()
                .filter(|step| !is_noise(step))
                .filter_map(|step| {
                    let (label, path) = match step.action {
                        "Read" | "List" => (
                            step.target
                                .rsplit(['/', '\\'])
                                .find(|part| !part.is_empty())
                                .unwrap_or(&step.target)
                                .to_owned(),
                            step.file_path
                                .as_deref()
                                .map(|path| link(path, step.start_line)),
                        ),
                        "Find" => (step.target.clone(), None),
                        _ => (command_label(&step.command), None),
                    };
                    seen.insert((step.action, label.clone()))
                        .then_some((step.action, label, path))
                })
                .collect();
            chips
        } else {
            Vec::new()
        };
        let steps = if chain {
            shown
                .steps
                .iter()
                .map(|step| {
                    let path = step
                        .file_path
                        .as_deref()
                        .map(|path| link(path, step.start_line));
                    (step.op, step.command.clone(), path)
                })
                .collect()
        } else {
            Vec::new()
        };
        let error_detail = tool.output.clone();
        let summary = div()
            .id(gpui::SharedString::from(format!("tool:{identity}")))
            .debug_selector(move || format!("tool-{start}"))
            .role(Role::Group)
            .aria_label(tr_fmt(
                "{state_label} tool call: {caption}",
                &[("state_label", &state_label), ("caption", &caption)],
            ))
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_1p5()
            .py_1()
            .line_height(px(20.))
            // React's activity rows are always bare: no status glyph, only
            // a failure stays marked. Natsu's own tools carry its logo.
            .when(visual && !tiled, |d| {
                d.child(crate::activity::glyph("natsu", 14.))
            })
            .when(shown.action != "Run", |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .text_color(if failed {
                            rgb(0xf87171).into()
                        } else {
                            content(0.5)
                        })
                        .child(display_action),
                )
            })
            .child(
                div().min_w_0().flex_1().flex().child(
                    div()
                        .id(gpui::SharedString::from(format!("tool-target:{identity}")))
                        .debug_selector(move || format!("tool-target-{start}"))
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        // A chain's description is prose; only its chips are
                        // code. A chart's title is prose too.
                        .when(!chain && !visual, |d| {
                            d.font_family(crate::fonts::mono()).text_size(px(12.))
                        })
                        .text_color(if failed {
                            rgb(0xff6467).into()
                        } else {
                            content(0.7)
                        })
                        .when(is_search, |d| {
                            let patterns = shown.search_patterns();
                            let hidden = patterns.len().saturating_sub(2);
                            d.children(patterns.iter().take(2).enumerate().map(
                                |(index, pattern)| {
                                    search_pill()
                                        .debug_selector(move || {
                                            format!("tool-search-pill-{start}-{index}")
                                        })
                                        .child(
                                            div().min_w_0().truncate().child((*pattern).to_owned()),
                                        )
                                },
                            ))
                            .when(hidden > 0, |d| {
                                d.child(
                                    search_pill()
                                        .id(gpui::SharedString::from(format!(
                                            "tool-search-more:{identity}"
                                        )))
                                        .debug_selector(move || format!("tool-search-more-{start}"))
                                        .flex_shrink_0()
                                        .bg(content(0.))
                                        .border_color(content(0.12))
                                        .text_color(if failed {
                                            rgb(0xff6467).into()
                                        } else {
                                            content(0.5)
                                        })
                                        .aria_label(tr_fmt(
                                            "{hidden} more patterns: {patterns}",
                                            &[
                                                ("hidden", &hidden),
                                                ("patterns", &patterns[2..].join(", ")),
                                            ],
                                        ))
                                        .child(format!("+{hidden}")),
                                )
                            })
                        })
                        .when(is_file, |d| {
                            d.rounded(px(4.)).px_1().bg(content(0.06)).child(
                                if shown.action == "List" {
                                    icon("folder", 16.).into_any_element()
                                } else {
                                    crate::activity::file_icon(&shown.target, 16.)
                                },
                            )
                        })
                        .when_some(target_path, file_button)
                        .when(!is_search && !chain && !display_target.is_empty(), |d| {
                            d.child(div().min_w_0().truncate().child(display_target))
                        })
                        .when(chain, |d| {
                            let hidden = chips.len().saturating_sub(3);
                            let rest: Vec<_> = chips
                                .iter()
                                .skip(3)
                                .map(|(_, label, _)| label.clone())
                                .collect();
                            d.gap_1p5()
                                .when_some(shown.description.clone(), |d, description| {
                                    d.child(
                                        div()
                                            .min_w(px(64.))
                                            .flex_shrink(1.)
                                            .truncate()
                                            .child(description),
                                    )
                                })
                                .children(chips.into_iter().take(3).enumerate().map(
                                    |(index, (action, label, path))| {
                                        search_pill()
                                            .id(gpui::SharedString::from(format!(
                                                "tool-step-chip:{identity}:{index}"
                                            )))
                                            .debug_selector(move || {
                                                format!("tool-step-chip-{start}-{index}")
                                            })
                                            .max_w(px(200.))
                                            .flex_shrink(1.)
                                            .font_family(crate::fonts::mono())
                                            .text_size(px(12.))
                                            .gap_1()
                                            .px_1p5()
                                            .when(matches!(action, "Read" | "List"), |d| {
                                                d.child(if action == "List" {
                                                    icon("folder", 14.).into_any_element()
                                                } else {
                                                    crate::activity::file_icon(&label, 14.)
                                                })
                                            })
                                            .when(action == "Find", |d| {
                                                d.child(
                                                    icon("search", 12.)
                                                        .text_color(content(0.45))
                                                        .flex_shrink_0(),
                                                )
                                            })
                                            .child(div().min_w_0().truncate().child(label.clone()))
                                            .when_some(path, file_button)
                                    },
                                ))
                                .when(hidden > 0, |d| {
                                    d.child(
                                        search_pill()
                                            .id(gpui::SharedString::from(format!(
                                                "tool-step-more:{identity}"
                                            )))
                                            .debug_selector(move || {
                                                format!("tool-step-more-{start}")
                                            })
                                            .flex_shrink_0()
                                            .font_family(crate::fonts::mono())
                                            .text_size(px(12.))
                                            .bg(content(0.))
                                            .border_color(content(0.12))
                                            .text_color(if failed {
                                                rgb(0xff6467).into()
                                            } else {
                                                content(0.5)
                                            })
                                            .aria_label(tr_fmt(
                                                "{hidden} more steps: {steps}",
                                                &[("hidden", &hidden), ("steps", &rest.join(", "))],
                                            ))
                                            .child(format!("+{hidden}")),
                                    )
                                })
                        }),
                ),
            )
            .when(failed, |d| {
                d.child(icon("close", 14.).text_color(rgb(0xff6467)).flex_shrink_0())
            })
            .when(has_detail, |d| {
                let toggle_key = error_key.clone();
                d.cursor_pointer()
                    .child(
                        div()
                            .id("error-toggle")
                            .role(Role::Button)
                            .aria_expanded(error_open)
                            .aria_label(tr_fmt(
                                "{action} {kind} for {caption}",
                                &[
                                    ("action", &if error_open { tr("Hide") } else { tr("Show") }),
                                    (
                                        "kind",
                                        &if has_error {
                                            tr("error details")
                                        } else {
                                            tr("steps")
                                        },
                                    ),
                                    ("caption", &caption),
                                ],
                            ))
                            .p_1()
                            .child(
                                icon(
                                    if error_open {
                                        "chevron-down"
                                    } else {
                                        "chevron-right"
                                    },
                                    14.,
                                )
                                .text_color(if has_error {
                                    rgb(0xf87171).into()
                                } else {
                                    content(0.4)
                                }),
                            ),
                    )
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_agent_part(toggle_key.clone(), !error_open, start, cx);
                    }))
            });
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(summary)
            .when(chain && error_open, |d| {
                d.child(
                    div()
                        .debug_selector(move || format!("tool-steps-{start}"))
                        .min_w_0()
                        .pb_2()
                        .flex()
                        .flex_col()
                        .font_family(crate::fonts::mono())
                        .text_size(px(12.))
                        .line_height(px(20.))
                        .children(steps.into_iter().enumerate().map(
                            |(index, (op, command, path))| {
                                div()
                                    .id(gpui::SharedString::from(format!(
                                        "tool-step:{identity}:{index}"
                                    )))
                                    .flex()
                                    .min_w_0()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(16.))
                                            .flex_shrink_0()
                                            .flex()
                                            .justify_end()
                                            .text_color(content(0.3))
                                            .child(op.unwrap_or("")),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(content(0.6))
                                            .child(command),
                                    )
                                    .when_some(path, file_button)
                            },
                        )),
                )
            })
            .when(has_error && error_open, |d| {
                d.child(
                    div()
                        .min_w_0()
                        .pb_2()
                        .font_family(crate::fonts::mono())
                        .text_size(px(12.))
                        .line_height(px(20.))
                        .text_color(rgb(0xf87171))
                        .child(error_detail),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::Body;
    use gpui::{TestAppContext, point};
    use natsu_core::transcript::Row;

    #[gpui::test]
    fn search_pills_and_overflow_count_share_a_single_compact_row(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|_| TranscriptView::new())
            })
            .unwrap()
        });
        window.update(cx, |view, _, cx| {
            let mut call = ToolCall::new("search", "Bash");
            call.input = r#"{"command":"rg -n 'model_settings_menu|render_model_settings|self.models|models.clone' src"}"#.into();
            call.state = ToolState::Completed;
            view.patch(0, vec![
                Row { role: "user".into(), text: "Find model settings".into(), first: true, sent_at: None, delivered: false },
                Row { role: "tool".into(), text: serde_json::to_string(&call).unwrap(), first: true, sent_at: None, delivered: false },
            ], cx);
            view.work_folds.insert(1, true);
            view.phases.insert(1, true);
            view.rebuild(0, cx);
        }).unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        for width in [900., 320.] {
            visual.simulate_resize(gpui::size(px(width), px(600.)));
            visual.run_until_parked();
            let row = visual.debug_bounds("tool-1").expect("search row");
            let first = visual
                .debug_bounds("tool-search-pill-1-0")
                .expect("first pattern");
            let second = visual
                .debug_bounds("tool-search-pill-1-1")
                .expect("second pattern");
            let more = visual
                .debug_bounds("tool-search-more-1")
                .expect("overflow count");
            assert_eq!(first.size.height, px(24.));
            assert_eq!(second.size.height, first.size.height);
            assert_eq!(more.size.height, first.size.height);
            assert_eq!(more.center().y, first.center().y);
            assert!(more.right() <= row.right());
            assert!(visual.debug_bounds("tool-search-pill-1-2").is_none());
            assert!(visual.debug_bounds("tool-input-toggle-1").is_none());
            visual.simulate_click(more.center(), Default::default());
            visual.run_until_parked();
            assert_eq!(
                visual.debug_bounds("tool-1").unwrap().size.height,
                row.size.height
            );
        }
    }

    #[gpui::test]
    fn chained_commands_show_step_chips_and_expand_into_steps(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|_| TranscriptView::new())
            })
            .unwrap()
        });
        window.update(cx, |view, _, cx| {
            let mut call = ToolCall::new("chain", "Bash");
            call.input = serde_json::json!({
                "command": "cd /repo && git status --short && cat package.json && sed -n '1,260p' scripts/build-native.mjs && sed -n '1,260p' scripts/dev-native.mjs",
                "description": "Inspect the native build scripts",
            })
            .to_string();
            call.state = ToolState::Completed;
            view.patch(0, vec![
                Row { role: "user".into(), text: "Check the build".into(), first: true, sent_at: None, delivered: false },
                Row { role: "tool".into(), text: serde_json::to_string(&call).unwrap(), first: true, sent_at: None, delivered: false },
            ], cx);
            view.work_folds.insert(1, true);
            view.phases.insert(1, true);
            view.rebuild(0, cx);
        }).unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        for width in [900., 320.] {
            visual.simulate_resize(gpui::size(px(width), px(600.)));
            visual.run_until_parked();
            let row = visual.debug_bounds("tool-1").expect("chain row");
            // `cd` is plumbing: git status, package.json, build-native.mjs, then +1.
            let first = visual
                .debug_bounds("tool-step-chip-1-0")
                .expect("first chip");
            let more = visual.debug_bounds("tool-step-more-1").expect("overflow");
            assert!(visual.debug_bounds("tool-step-chip-1-2").is_some());
            assert!(visual.debug_bounds("tool-step-chip-1-3").is_none());
            assert_eq!(more.center().y, first.center().y);
            assert!(more.right() <= row.right());
            assert!(row.size.height <= px(32.));
            assert!(visual.debug_bounds("tool-steps-1").is_none());
        }
        let row = visual.debug_bounds("tool-1").unwrap();
        visual.simulate_click(
            point(row.right() - px(8.), row.center().y),
            Default::default(),
        );
        visual.run_until_parked();
        let steps = visual.debug_bounds("tool-steps-1").expect("expanded steps");
        assert!(steps.size.height >= px(100.));
    }

    #[gpui::test]
    fn grouped_tool_rows_stay_compact_when_clicked(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|_| TranscriptView::new())
            })
            .unwrap()
        });
        window
            .update(cx, |view, _, cx| {
                let row = |role: &str, text: String| Row {
                    role: role.into(),
                    text,
                    first: true,
                    sent_at: None,
                    delivered: false,
                };
                let mut call = ToolCall::new("read", "commandExecution");
                call.input = r#"{"command":"/bin/zsh -lc 'cat src/lib.rs'","cwd":"/repo"}"#.into();
                call.output = "pub fn main() {}".into();
                call.state = ToolState::Completed;
                let mut failed = ToolCall::new("run", "Bash");
                failed.input = r#"{"command":"npm run build"}"#.into();
                failed.output = "Build failed".into();
                failed.state = ToolState::Failed;
                view.patch(
                    0,
                    vec![
                        row("user", "Inspect".into()),
                        row("tool", serde_json::to_string(&call).unwrap()),
                        row("tool", serde_json::to_string(&failed).unwrap()),
                        row("assistant", "Done".into()),
                    ],
                    cx,
                );
                view.work_folds.insert(1, true);
                view.phases.insert(1, true);
                view.rebuild(0, cx);
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let caption = visual
            .debug_bounds("tool-1")
            .expect("the grouped tool is visible");
        // Clicking the caption does not open raw command/output details.
        visual.simulate_click(
            point(caption.right() - px(4.), caption.center().y),
            Default::default(),
        );
        visual.run_until_parked();
        window
            .update(visual, |view, _, _| {
                assert!(!view.expanded.contains(&1));
                let calls: Vec<_> = view
                    .rows
                    .iter()
                    .filter_map(|row| match &row.body {
                        Body::Tool { call, .. } => Some(call),
                        _ => None,
                    })
                    .collect();
                assert_eq!(calls.len(), 2);
                assert_eq!(calls[0].presentation().action, "Read");
                assert_eq!(calls[1].state, ToolState::Failed);
            })
            .unwrap();
        assert!(visual.debug_bounds("tool-target-1").is_some());
        assert!(visual.debug_bounds("tool-input-toggle-1").is_none());
    }

    #[gpui::test]
    fn reasoning_and_tools_share_the_phase_rail_and_command_count(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|_| TranscriptView::new())
            })
            .unwrap()
        });
        window
            .update(cx, |view, _, cx| {
                let row = |role: &str, text: &str| Row {
                    role: role.into(),
                    text: text.into(),
                    first: true,
                    sent_at: None,
                    delivered: false,
                };
                let tool = |id: &str, name: &str, input: &str| {
                    let mut call = ToolCall::new(id, name);
                    call.input = input.into();
                    call.state = ToolState::Completed;
                    row("tool", &serde_json::to_string(&call).unwrap())
                };
                view.patch(
                    0,
                    vec![
                        row("user", "Check"),
                        row("assistant", "I'll inspect the connector."),
                        tool("run1", "Bash", r#"{"command":"pwd"}"#),
                        tool("read", "Read", r#"{"file_path":"src/transcript.rs"}"#),
                        row("reasoning", " \n"),
                        tool("find", "Grep", r#"{"pattern":"fn tool"}"#),
                        row(
                            "reasoning",
                            "**The connector is shared.**\n\nCheck its callers.",
                        ),
                        tool("run2", "Bash", r#"{"command":"cargo test"}"#),
                        row("assistant", "Done"),
                    ],
                    cx,
                );
                view.work_folds.insert(1, true);
                view.phases.insert(2, true);
                view.expanded.insert(6);
                view.rebuild(0, cx);
                let phases: Vec<_> = view
                    .rows
                    .iter()
                    .filter_map(|row| match &row.body {
                        Body::Phase { title, group, .. } => Some((title.as_str(), *group)),
                        _ => None,
                    })
                    .collect();
                assert_eq!(phases, [("Ran 2 commands · Explored the project", 2)]);
                assert!(!view.rows.iter().any(|row| row.key.0 == 4));
                let thought: Vec<_> = view.rows.iter().filter(|row| row.key.0 == 6).collect();
                assert!(
                    thought
                        .iter()
                        .any(|row| matches!(row.body, Body::Reasoning))
                );
                assert!(
                    thought
                        .iter()
                        .any(|row| matches!(row.body, Body::Markdown(_)))
                );
                assert!(thought.iter().all(|row| row.phase_group() == Some(2)));
                assert_eq!(
                    view.rows
                        .iter()
                        .filter(|row| matches!(row.body, Body::Tool { .. }))
                        .count(),
                    4
                );
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(visual.debug_bounds("thinking-4").is_none());
        assert!(visual.debug_bounds("thinking-6").is_some());
        assert!(visual.debug_bounds("tool-7").is_some());
    }

    #[gpui::test]
    fn first_assistant_prose_replaces_all_streamed_initial_thoughts(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let view = cx.new(|_| TranscriptView::new());
        view.update(cx, |view, cx| {
            let row = |role: &str, text: &str| Row {
                role: role.into(),
                text: text.into(),
                first: true,
                sent_at: None,
                delivered: false,
            };
            view.streaming(true, cx);
            view.patch(
                0,
                vec![
                    row("user", "Check"),
                    row("reasoning", "Plan one"),
                    row("reasoning", "Plan two"),
                ],
                cx,
            );
            view.phases.insert(1, true);
            view.rebuild(0, cx);
            assert_eq!(
                view.rows
                    .iter()
                    .filter(|r| matches!(r.body, Body::Reasoning))
                    .count(),
                2
            );
            view.patch(3, vec![row("assistant", "I'll inspect the connector.")], cx);
            assert!(
                !view
                    .rows
                    .iter()
                    .any(|r| matches!(r.body, Body::Reasoning | Body::Phase { .. }))
            );
        });
    }

    #[gpui::test]
    fn a_lone_tool_call_gets_its_own_group_header(cx: &mut TestAppContext) {
        let view = cx.new(|_| TranscriptView::new());
        let row = |role: &str, text: String| Row {
            role: role.into(),
            text,
            first: true,
            sent_at: None,
            delivered: false,
        };
        let step = |id: &str, state: ToolState| {
            let mut call = ToolCall::new(id, "Bash");
            call.input = r#"{"command":"ls"}"#.into();
            call.state = state;
            row("tool", serde_json::to_string(&call).unwrap())
        };
        // The header's activity, if there is one.
        let header = |view: &TranscriptView| {
            view.rows.iter().find_map(|r| match &r.body {
                Body::Phase { active, .. } => Some(*active),
                _ => None,
            })
        };
        let ungrouped = |view: &TranscriptView| {
            view.rows
                .iter()
                .any(|r| matches!(r.body, Body::Tool { group: None, .. }))
        };
        view.update(cx, |view, cx| {
            view.smooth_reveal = false;
            view.work_folds.insert(1, true);
            view.streaming(true, cx);
            view.patch(
                0,
                vec![
                    row("user", "List files".into()),
                    step("first", ToolState::Completed),
                ],
                cx,
            );
            assert_eq!(
                header(view),
                Some(true),
                "one call already has a live header"
            );
            assert!(!ungrouped(view), "the call sits under its header");

            view.patch(2, vec![row("assistant", "Done".into())], cx);
            assert_eq!(header(view), Some(false), "an answer settles the header");

            cx.set_reduce_motion(true);
            view.work_folds.insert(1, false);
            view.rebuild(1, cx);
            assert_eq!(header(view), None, "collapsed work hides the header too");
        });
    }

    #[gpui::test]
    fn streaming_patches_and_reveal_frames_reuse_cached_tool_parses_and_track_agent_panels(
        cx: &mut TestAppContext,
    ) {
        use natsu_core::tool::tasks::{AgentRun, AgentStep, Panel};

        let row = |role: &str, text: String| Row {
            role: role.into(),
            text,
            first: true,
            sent_at: None,
            delivered: false,
        };
        let tool_row = |id: &str, output: &str| {
            let mut call = ToolCall::new(id, "Bash");
            call.input = r#"{"command":"ls"}"#.into();
            call.output = output.into();
            call.state = ToolState::Completed;
            row("tool", serde_json::to_string(&call).unwrap())
        };
        let agent_row = |id: &str, state: ToolState| {
            let mut call = ToolCall::new(id, "Agent");
            call.state = state;
            call.output = "x".repeat(4096);
            call.panel = Some(Panel::Agent(AgentRun {
                name: Some("Explorer".into()),
                brief: "Inspect transcript".into(),
                steps: vec![AgentStep {
                    id: "s1".into(),
                    kind: "tool".into(),
                    text: "Read file".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }));
            row("tool", serde_json::to_string(&call).unwrap())
        };
        let row_signature = |view: &TranscriptView| -> Vec<((usize, usize), &'static str)> {
            view.rows
                .iter()
                .map(|r| {
                    let kind = match &r.body {
                        Body::WorkLine { .. } => "work_line",
                        Body::Phase { .. } => "phase",
                        Body::Tool { .. } => "tool",
                        Body::Markdown(_) => "markdown",
                        Body::Plain(_) => "plain",
                        Body::Actions { .. } => "actions",
                        _ => "other",
                    };
                    (r.key, kind)
                })
                .collect()
        };

        let view = cx.new(|_| TranscriptView::new());
        view.update(cx, |view, cx| {
            cx.set_reduce_motion(true);
            view.smooth_reveal = false;
            view.streaming(true, cx);

            // 1. Normal turn with two tool calls and streaming prose + reveal rebuilds.
            let big_output = "o".repeat(16 * 1024);
            view.patch(
                0,
                vec![
                    row("user", "Inspect files".into()),
                    tool_row("t1", &big_output),
                    tool_row("t2", &big_output),
                ],
                cx,
            );
            assert_eq!(view.tool_parse_count, 2);
            assert!(view.source_agent_panel_turns.is_empty());
            assert!(view.rendered_agent_panel_turns.is_empty());
            // Summary copies must strip large outputs.
            assert!(
                view.parsed_tools[&1]
                    .as_ref()
                    .unwrap()
                    .summary
                    .output
                    .is_empty()
            );

            // Stream multiple assistant prose patches and simulate 30 Hz reveal rebuilds.
            for step in 1..=5 {
                view.patch(
                    3,
                    vec![row("assistant", format!("Streaming prose step {step}"))],
                    cx,
                );
                view.rebuild_rows(3, cx);
            }
            // Overlapping patch with unchanged tool row must also not re-parse.
            let unchanged_t2 = view.source[2].clone();
            view.patch(
                2,
                vec![unchanged_t2, row("assistant", "Final prose".into())],
                cx,
            );
            assert_eq!(
                view.tool_parse_count, 2,
                "unchanged tool rows must not be re-parsed across streaming patches or reveal frames"
            );

            // 2. Agent-panel turn: pinned agent panel + regular tools.
            let turn2_prompt = view.source.len();
            let turn2 = turn2_prompt + 1;
            view.patch(
                turn2_prompt,
                vec![
                    row("user", "Run subagent".into()),
                    tool_row("t3", &big_output),
                    agent_row("a1", ToolState::Running),
                    tool_row("t4", &big_output),
                ],
                cx,
            );
            assert_eq!(view.tool_parse_count, 5);
            assert!(view.source_agent_panel_turns.contains_key(&turn2));
            assert!(view.rendered_agent_panel_turns.contains_key(&turn2));
            let agent_ix = turn2 + 1;
            let cached_agent = view.parsed_tools[&agent_ix].as_ref().unwrap();
            assert!(cached_agent.is_agent_panel);
            assert!(cached_agent.summary.output.is_empty());
            assert!(matches!(
                cached_agent.summary.panel(),
                Some(Panel::Agent(run)) if run.steps.is_empty()
            ));

            // Stream prose in the agent-panel turn + reveal frames: whole turn rebuilds
            // to preserve pinned ordering, yet zero tool rows are re-parsed.
            let prose_ix = view.source.len();
            for step in 1..=5 {
                view.patch(
                    prose_ix,
                    vec![row("assistant", format!("Agent turn reply {step}"))],
                    cx,
                );
                view.rebuild_rows(prose_ix, cx);
            }
            assert_eq!(
                view.tool_parse_count, 5,
                "agent-panel turn rebuilds must reuse cached tool parses"
            );
            // Verify pinned agent panel sits before the final answer and matches a fresh build.
            let snapshot_with_agent = row_signature(view);
            let source_with_agent = view.source.clone();

            // 3. Agent-panel removal patch: overwrite the agent-panel tool row with a normal tool.
            view.patch(agent_ix, vec![tool_row("t3b", &big_output)], cx);
            assert_eq!(view.tool_parse_count, 6);
            assert!(!view.source_agent_panel_turns.contains_key(&turn2));
            assert!(!view.rendered_agent_panel_turns.contains_key(&turn2));
            let snapshot_after_removal = row_signature(view);
            let source_after_removal = view.source.clone();

            // 4. Compare both snapshots against fresh TranscriptView builds from scratch.
            let fresh_with_agent = cx.new(|_| TranscriptView::new());
            fresh_with_agent.update(cx, |fresh, cx| {
                fresh.smooth_reveal = false;
                fresh.streaming(true, cx);
                fresh.patch(0, source_with_agent, cx);
                assert_eq!(row_signature(fresh), snapshot_with_agent);
            });
            let fresh_after_removal = cx.new(|_| TranscriptView::new());
            fresh_after_removal.update(cx, |fresh, cx| {
                fresh.smooth_reveal = false;
                fresh.streaming(true, cx);
                fresh.patch(0, source_after_removal, cx);
                assert_eq!(row_signature(fresh), snapshot_after_removal);
            });
        });
    }

    #[test]
    fn tool_steps_and_milestones_translate_at_render_boundary() {
        use natsu_core::i18n::{Locale, locale, set_locale};
        let prev = locale();

        set_locale(Locale::ZhCn);
        assert_eq!(
            translate_step("Read", "src/reader.py"),
            ("已读取".into(), "src/reader.py".into())
        );
        assert_eq!(
            translate_step("Write", "src/out.rs"),
            ("已写入".into(), "src/out.rs".into())
        );
        assert_eq!(
            translate_step("Edit", "src/main.rs"),
            ("已编辑".into(), "src/main.rs".into())
        );
        assert_eq!(
            translate_step("List", "src"),
            ("已列出".into(), "src".into())
        );
        assert_eq!(
            translate_step("Search", "foo|bar"),
            ("已搜索".into(), "foo|bar".into())
        );
        assert_eq!(
            translate_step("Run", "cargo test"),
            ("已运行".into(), "cargo test".into())
        );
        assert_eq!(
            translate_step("Planned", "a chart"),
            ("已规划图表".into(), String::new())
        );
        assert_eq!(
            translate_step("Checked", "a chart"),
            ("已检查图表".into(), String::new())
        );
        assert_eq!(
            translate_step("Drew", "a chart"),
            ("已绘制".into(), "一张图表".into())
        );
        assert_eq!(
            translate_step("Drew", "Latency"),
            ("已绘制".into(), "Latency".into())
        );
        assert_eq!(
            translate_step("Started", "a session"),
            ("已启动会话".into(), String::new())
        );
        assert_eq!(
            translate_milestone_label("Compacting context…"),
            "正在压缩上下文…"
        );
        assert_eq!(
            translate_milestone_label("Context compacted"),
            "上下文已压缩"
        );
        assert_eq!(
            translate_milestone_label("Transferred from Claude"),
            "已从 Claude 交接"
        );
        assert_eq!(
            translate_milestone_label("Transfer from the previous model failed"),
            "从 上一个模型 交接失败"
        );

        set_locale(Locale::En);
        assert_eq!(
            translate_step("Read", "src/reader.py"),
            ("Read".into(), "src/reader.py".into())
        );
        assert_eq!(
            translate_step("Edit", "src/main.rs"),
            ("Edit".into(), "src/main.rs".into())
        );
        assert_eq!(
            translate_step("Planned", "a chart"),
            (
                "Planning a chart".replace("Planning", "Planned"),
                String::new()
            )
        );
        assert_eq!(
            translate_milestone_label("Context compacted"),
            "Context compacted"
        );
        assert_eq!(
            translate_milestone_label("Transferred from Claude"),
            "Transferred from Claude"
        );
        set_locale(prev);
    }
}
