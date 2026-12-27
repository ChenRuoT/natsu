use crate::{
    settings::{
        SettingsView,
        management::Target,
        widgets::{note, secondary_button},
    },
    theme::*,
};
use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use natsu_core::i18n::{tr, tr_fmt};
impl SettingsView {
    pub(super) fn worktrees_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let project = self.project_picker(cx);
        let ready = !self.discovery_loading
            && self.discovery.worktrees.error.is_none()
            && !self.discovery.worktrees.main.is_empty();
        let mut page=vec![div().relative().child(self.reveal_probe("project-worktrees")).flex().items_center().gap_1().child(project).child(secondary_button("create-settings-worktree",tr("Create worktree"),false,!ready).child(icon("plus",12.)).child(tr("Create worktree")).on_click(cx.listener(move|this,_,window,cx|{if ready{this.open_management(Target::Worktree,window,cx);}}))).into_any_element(),div().mt_4().flex().items_center().justify_between().gap_3().child(div().min_w_0().flex_1().text_size(px(12.)).line_height(px(18.)).text_color(content(0.5)).child(tr("Sessions can share a worktree. Deleting one keeps its sessions by default and discards uncommitted changes. Its branch and commits are kept."))).child(self.refresh_button("refresh-settings-worktrees",tr("Refresh"),cx)).into_any_element()];
        if self.selected_project.is_empty() {
            page.push(note(tr("Add a project to manage its worktrees.")));
        } else if self.discovery_loading {
            page.push(note(tr("Loading worktrees…")));
        } else if let Some(error) = &self.discovery.worktrees.error {
            page.push(
                div()
                    .id("settings-page-error")
                    .mt_4()
                    .role(gpui::Role::Alert)
                    .text_size(px(12.))
                    .text_color(gpui::rgb(0xf87171))
                    .child(error.clone())
                    .into_any_element(),
            );
        } else if self.discovery.worktrees.trees.is_empty() {
            page.push(
                div()
                    .mt_4()
                    .rounded_xl()
                    .border_1()
                    .border_color(content(0.1))
                    .px_4()
                    .py_8()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(icon("folder-tree", 20.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(tr("No additional worktrees")),
                    )
                    .child(div().text_size(px(12.)).text_color(content(0.5)).child(tr(
                        "Create a worktree to work on another branch in a separate folder.",
                    )))
                    .into_any_element(),
            );
        } else {
            let trees = self.discovery.worktrees.trees.clone();
            page.push(
                div()
                    .mt_4()
                    .rounded_xl()
                    .border_1()
                    .border_color(content(0.1))
                    .overflow_hidden()
                    .children(trees.into_iter().enumerate().map(|(ix, tree)| {
                        let t = &tree.tree;
                        let path = std::path::PathBuf::from(&t.path);
                        let count = self
                            .ctx
                            .sessions
                            .iter()
                            .filter(|(_, p, _)| natsu_core::files::is_equal_or_inside(p, &t.path))
                            .count();
                        let status = if t.missing {
                            tr("Missing folder")
                        } else if tree.dirty == Some(true) {
                            tr("Uncommitted changes")
                        } else if tree.dirty == Some(false) {
                            tr("Clean")
                        } else {
                            tr("Status unavailable")
                        };
                        let blocked = tree.locked || t.branch.is_none();
                        div()
                            .p_4()
                            .flex()
                            .items_start()
                            .gap_3()
                            .border_b_1()
                            .border_color(content(0.1))
                            .child(icon("folder-tree", 16.))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .child(
                                                path.file_name()
                                                    .unwrap_or_default()
                                                    .to_string_lossy()
                                                    .into_owned(),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .mt_1()
                                            .text_size(px(11.))
                                            .text_color(content(0.4))
                                            .child(t.path.clone()),
                                    )
                                    .child(
                                        div()
                                            .mt_2()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(px(11.))
                                            .text_color(content(0.55))
                                            .child(icon("git-branch", 12.))
                                            .child(
                                                t.branch
                                                    .as_ref()
                                                    .map(|b| tr_fmt("Current branch: {branch}", &[("branch", b)]))
                                                    .unwrap_or_else(|| {
                                                        tr_fmt(
                                                            "Detached at {head}",
                                                            &[(
                                                                "head",
                                                                &t.head
                                                                    .chars()
                                                                    .take(7)
                                                                    .collect::<String>(),
                                                            )],
                                                        )
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .mt_2()
                                            .text_size(px(11.))
                                            .text_color(content(0.55))
                                            .child({
                                                let unpublished = if tree.unpushed > 0 {
                                                    tr_fmt(
                                                        " · {commits} unpublished commits",
                                                        &[("commits", &tree.unpushed)],
                                                    )
                                                } else {
                                                    String::new()
                                                };
                                                let locked = if tree.locked {
                                                    tr(" · Locked")
                                                } else {
                                                    ""
                                                };
                                                if count == 1 {
                                                    tr_fmt(
                                                        "{count} session in this worktree · {status}{unpublished}{locked}",
                                                        &[
                                                            ("count", &count),
                                                            ("status", &status),
                                                            ("unpublished", &unpublished),
                                                            ("locked", &locked),
                                                        ],
                                                    )
                                                } else {
                                                    tr_fmt(
                                                        "{count} sessions in this worktree · {status}{unpublished}{locked}",
                                                        &[
                                                            ("count", &count),
                                                            ("status", &status),
                                                            ("unpublished", &unpublished),
                                                            ("locked", &locked),
                                                        ],
                                                    )
                                                }
                                            }),
                                    ),
                            )
                            .child(
                                secondary_button(
                                    SharedString::from(format!("reveal-tree-{ix}")),
                                    tr_fmt(
                                        "Reveal {branch}",
                                        &[(
                                            "branch",
                                            &t.branch.as_deref().unwrap_or(tr("worktree")),
                                        )],
                                    ),
                                    false,
                                    t.missing,
                                )
                                .child(icon("folder-open", 16.))
                                .on_click(move |_, _, cx| cx.reveal_path(&path)),
                            )
                            .child(
                                secondary_button(
                                    SharedString::from(format!("delete-tree-{ix}")),
                                    tr_fmt(
                                        "Delete {branch}",
                                        &[(
                                            "branch",
                                            &t.branch.as_deref().unwrap_or(tr("worktree")),
                                        )],
                                    ),
                                    false,
                                    blocked,
                                )
                                .child(icon("trash", 16.))
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        if !blocked {
                                            this.open_management(
                                                Target::DeleteTree(tree.clone()),
                                                window,
                                                cx,
                                            );
                                        }
                                    },
                                )),
                            )
                    }))
                    .into_any_element(),
            );
        }
        if ready {
            if let Some(info) = self.discovery.worktrees.hook_info.clone()
                && (info.has_json_config
                    || info.has_worktree_include
                    || info.config_error.is_some()
                    || info.latest_status.is_some())
            {
                page.push(self.worktree_hooks_card(info, cx));
            }
            page.push(note(tr_fmt(
                "New worktrees are created in {folder}.",
                &[("folder", &self.discovery.worktrees.default_root.display())],
            )));
        }
        page
    }

    fn worktree_hooks_card(
        &mut self,
        info: natsu_core::worktree_hooks::WorktreeHookInspection,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use natsu_core::worktree_hooks::TrustStatus;
        let trust_label = match info.trust_status {
            TrustStatus::Trusted => tr("Trusted"),
            TrustStatus::Untrusted => tr("Approval required"),
            TrustStatus::Modified => tr("Hooks modified"),
            TrustStatus::NoHooks => tr("No scripts"),
        };
        let trust_color: gpui::Hsla = match info.trust_status {
            TrustStatus::Trusted => gpui::rgb(0x4ade80).into(),
            TrustStatus::Untrusted | TrustStatus::Modified => crate::theme::warning_ink(),
            TrustStatus::NoHooks => content(0.5),
        };
        let mut sources = Vec::new();
        if info.has_json_config {
            sources.push(natsu_core::worktree_hooks::CONFIG_RELATIVE_PATH);
        }
        if info.has_worktree_include {
            sources.push(natsu_core::worktree_hooks::INCLUDE_RELATIVE_PATH);
        }
        let header_meta = format!(
            "{} · {} · {}",
            sources.join(" + "),
            tr_fmt(
                "Copy paths: {count}",
                &[("count", &info.effective_copy_paths.len())]
            ),
            tr_fmt(
                "Link paths: {count}",
                &[("count", &info.effective_link_paths.len())]
            ),
        );

        let mut header_actions = div().flex().items_center().gap_2();
        let repo_key = info.repo_key.clone();
        let hook_hash = info.hook_hash.clone();
        if matches!(
            info.trust_status,
            TrustStatus::Untrusted | TrustStatus::Modified
        ) {
            let key = repo_key.clone();
            let hash = hook_hash.clone();
            header_actions = header_actions.child(
                secondary_button("trust-worktree-hooks", tr("Trust hooks"), false, false)
                    .child(tr("Trust hooks"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let record = natsu_core::worktree_hooks::set_trusted_hash(&key, &hash);
                        let key_copy = key.clone();
                        this.update(cx, |p| {
                            p.worktree_hook_trust.insert(key_copy, record);
                        });
                        this.refresh(cx);
                    })),
            );
        } else if info.trust_status == TrustStatus::Trusted {
            let key = repo_key.clone();
            header_actions = header_actions.child(
                secondary_button("revoke-worktree-hooks", tr("Revoke trust"), false, false)
                    .child(tr("Revoke trust"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        natsu_core::worktree_hooks::revoke_trust(&key);
                        let key_copy = key.clone();
                        this.update(cx, |p| {
                            p.worktree_hook_trust.remove(&key_copy);
                        });
                        this.refresh(cx);
                    })),
            );
        }

        let mut card = div()
            .id("worktree-hooks-card")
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
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .child(tr("Worktree lifecycle hooks")),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(trust_color)
                                            .child(trust_label),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(content(0.5))
                                    .child(header_meta),
                            ),
                    )
                    .child(header_actions),
            );

        if let Some(err) = info.config_error {
            card = card.child(
                div()
                    .id("worktree-hooks-config-error")
                    .role(gpui::Role::Alert)
                    .text_size(px(11.))
                    .text_color(gpui::rgb(0xf87171))
                    .child(err),
            );
        }

        if !info.config.setup.is_empty() {
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(content(0.65))
                            .child(tr("Setup commands")),
                    )
                    .children(info.config.setup.iter().map(|cmd| {
                        div()
                            .rounded_md()
                            .bg(content(0.05))
                            .px_2()
                            .py_1()
                            .text_size(px(11.))
                            .text_color(content(0.85))
                            .child(cmd.clone())
                    })),
            );
        }

        if !info.config.cleanup.is_empty() {
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(content(0.65))
                            .child(tr("Cleanup commands")),
                    )
                    .children(info.config.cleanup.iter().map(|cmd| {
                        div()
                            .rounded_md()
                            .bg(content(0.05))
                            .px_2()
                            .py_1()
                            .text_size(px(11.))
                            .text_color(content(0.85))
                            .child(cmd.clone())
                    })),
            );
        }

        if let Some(status) = info.latest_status {
            if status.running {
                let text = if status.phase == "cleanup" {
                    tr("Running worktree cleanup…")
                } else {
                    tr("Running worktree setup…")
                };
                card = card.child(
                    div()
                        .text_size(px(11.))
                        .text_color(content(0.65))
                        .child(text),
                );
            } else if let Some(err) = status.error {
                card = card.child(
                    div()
                        .id("worktree-hooks-status-error")
                        .role(gpui::Role::Alert)
                        .rounded_md()
                        .bg(content(0.05))
                        .p_2()
                        .text_size(px(11.))
                        .text_color(gpui::rgb(0xf87171))
                        .child(err),
                );
            } else if status.skipped_untrusted {
                card = card.child(
                    div()
                        .text_size(px(11.))
                        .text_color(crate::theme::warning_ink())
                        .child(tr(
                            "Setup hooks skipped because this repository's hooks are not trusted yet.",
                        )),
                );
            }
        }

        card.into_any_element()
    }
}
