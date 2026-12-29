//! What a repository asks Natsu to do in its new worktrees
//! (`natsu_core::worktree_hooks`), and the user's permission for it.
use crate::{
    settings::{SettingsView, widgets::secondary_button},
    theme::*,
};
use gpui::{AnyElement, Context, FontWeight, Role, SharedString, div, prelude::*, px};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::worktree_hooks::{Phase, Plan, TrustStatus, WorktreeHookInspection};

/// One heading with its lines. A long list scrolls instead of being cut: the
/// user allows every line of it.
fn section(id: &'static str, title: String, lines: Vec<String>) -> Option<AnyElement> {
    (!lines.is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(content(0.65))
                    .child(title),
            )
            .child(
                div()
                    .id(id)
                    .debug_selector(move || id.into())
                    .max_h(px(132.))
                    .overflow_y_scroll()
                    .rounded_md()
                    .bg(content(0.05))
                    .px_2()
                    .py_1()
                    .text_size(px(11.))
                    .font_family(crate::fonts::mono())
                    .text_color(content(0.85))
                    .child(SharedString::from(lines.join("\n"))),
            )
            .into_any_element()
    })
}

fn small(text: impl Into<SharedString>) -> AnyElement {
    div()
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(content(0.55))
        .child(text.into())
        .into_any_element()
}

/// Every file, link and command, and what allowing them does not cover.
fn details(plan: &Plan) -> Vec<AnyElement> {
    let config = &plan.config;
    let problems = plan.problems.iter().map(|p| p.text()).collect();
    let mut out: Vec<AnyElement> = [
        section(
            "worktree-setup-copies",
            tr_fmt(
                "Files to copy into the worktree ({count})",
                &[("count", &plan.copies.len())],
            ),
            plan.copies.clone(),
        ),
        section(
            "worktree-setup-links",
            tr("Shared with the main working copy through links").into(),
            plan.links.clone(),
        ),
        section(
            "worktree-setup-commands",
            tr("Setup commands").into(),
            config.setup.clone(),
        ),
        section(
            "worktree-setup-cleanup",
            tr("Cleanup commands, run before a worktree is deleted").into(),
            config.cleanup.clone(),
        ),
        section("worktree-setup-problems", tr("Left out").into(), problems),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !plan.links.is_empty() {
        out.push(small(tr(
            "Changing a linked file in a worktree also changes it in the main working copy.",
        )));
    }
    if !config.setup.is_empty() || !config.cleanup.is_empty() {
        out.push(small(tr(
            "Natsu asks again when this list or a command changes. It can't notice changes in a script that a command starts.",
        )));
    } else if !plan.is_empty() {
        out.push(small(tr("Natsu asks again when this list changes.")));
    }
    out
}

/// In the Create worktree dialog, above its buttons.
pub(in crate::settings) fn request(info: &WorktreeHookInspection) -> AnyElement {
    div()
        .debug_selector(|| "worktree-setup-request".into())
        .rounded_lg()
        .border_1()
        .border_color(content(0.14))
        .bg(content(0.05))
        .p_3()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_size(px(11.5))
                .text_color(warning_ink())
                .child(if info.trust_status == TrustStatus::Modified {
                    tr("What this repository wants to do in new worktrees has changed. Check it before you allow it again.")
                } else {
                    tr("This repository wants to do the following in new worktrees. Allow it only if you trust the repository.")
                }),
        )
        .children(details(&info.plan))
        .into_any_element()
}

impl SettingsView {
    /// `None` when the repository asks for nothing.
    pub(super) fn worktree_setup_card(
        &mut self,
        info: WorktreeHookInspection,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if info.plan.is_empty() && info.plan.problems.is_empty() && info.config_error.is_none() {
            return None;
        }
        let (label, color) = match info.trust_status {
            TrustStatus::Trusted => (tr("Allowed"), content(0.65)),
            TrustStatus::Untrusted => (tr("Not allowed yet"), warning_ink()),
            TrustStatus::Modified => (tr("Changed since you allowed it"), warning_ink()),
            TrustStatus::Nothing => ("", content(0.5)),
        };
        let action = match info.trust_status {
            TrustStatus::Untrusted | TrustStatus::Modified => {
                let allowed = info.clone();
                Some(
                    secondary_button("allow-worktree-setup", tr("Allow"), false, false)
                        .debug_selector(|| "allow-worktree-setup".into())
                        .child(tr("Allow"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.allow_worktree_setup(&allowed, cx);
                            this.refresh(cx);
                        })),
                )
            }
            TrustStatus::Trusted => {
                let key = info.repo_key.clone();
                Some(
                    secondary_button("revoke-worktree-setup", tr("Stop allowing"), false, false)
                        .debug_selector(|| "revoke-worktree-setup".into())
                        .child(tr("Stop allowing"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            natsu_core::worktree_hooks::revoke_trust(&key);
                            this.update(cx, |p| {
                                p.worktree_hook_trust.remove(&key);
                            });
                            this.refresh(cx);
                        })),
                )
            }
            TrustStatus::Nothing => None,
        };
        let mut sources = Vec::new();
        if info.plan.has_json_config || info.config_error.is_some() {
            sources.push(natsu_core::worktree_hooks::CONFIG_RELATIVE_PATH);
        }
        if info.plan.has_worktree_include {
            sources.push(natsu_core::worktree_hooks::INCLUDE_RELATIVE_PATH);
        }
        let alert = |text: String| {
            div()
                .id(SharedString::from(text.clone()))
                .role(Role::Alert)
                .text_size(px(11.))
                .text_color(gpui::rgb(0xf87171))
                .child(text)
                .into_any_element()
        };
        let latest = info.latest_status.iter().flat_map(|status| {
            let mut lines = Vec::new();
            if status.running {
                let text = if status.phase == Phase::Cleanup {
                    tr("Running worktree cleanup…")
                } else {
                    tr("Running worktree setup…")
                };
                lines.push(
                    div()
                        .id("worktree-setup-running-status")
                        .role(Role::Status)
                        .aria_label(text)
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(content(0.55))
                        .child(text)
                        .into_any_element(),
                );
            }
            if status.skipped {
                let text = tr_fmt(
                    "Skipped for {folder}, because it wasn't allowed.",
                    &[("folder", &status.worktree_path)],
                );
                lines.push(
                    div()
                        .id("worktree-setup-skipped-status")
                        .role(Role::Status)
                        .aria_label(text.clone())
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(content(0.55))
                        .child(text)
                        .into_any_element(),
                );
            }
            let problems = status.problems.iter().map(|p| p.text());
            let failed = problems.chain(status.error.clone()).collect::<Vec<_>>();
            if !failed.is_empty() {
                lines.push(alert(format!(
                    "{}\n{}",
                    status.worktree_path,
                    failed.join("\n")
                )));
            }
            lines
        });
        Some(
            div()
                .id("worktree-setup-card")
                .debug_selector(|| "worktree-setup-card".into())
                .mt_4()
                .rounded_xl()
                .border_1()
                .border_color(content(0.1))
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(tr("Setup for new worktrees")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(color)
                                                .child(label),
                                        ),
                                )
                                .child(small(tr_fmt(
                                    "Requested by {files} in this repository. Nothing is copied, linked or run unless you allow it.",
                                    &[("files", &sources.join(" + "))],
                                ))),
                        )
                        .children(action),
                )
                .children(info.config_error.clone().map(alert))
                .children(details(&info.plan))
                .children(latest)
                .into_any_element(),
        )
    }
}
