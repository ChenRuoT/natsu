//! React Settings forms and their asynchronous actions.
use super::widgets::{note, secondary_button};
use super::*;
use natsu_core::accounts::Profile;
use natsu_core::claude_plugins::Plugin;
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::provider::Kind;

#[derive(Clone)]
pub(super) enum Target {
    Cli(Kind),
    Mcp,
    Skill,
    Worktree,
    DeleteTree(data::Tree),
    ResetMono(super::MonoSetting),
}
pub(super) struct Editor {
    pub target: Target,
    pub name: Entity<Input>,
    pub body: Entity<Input>,
    pub provider: String,
    pub scope: String,
    pub base: String,
    pub existing: bool,
    pub delete_sessions: bool,
    /// The cleanup commands failed, so the next try goes without them.
    pub skip_cleanup: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub editing: bool,
    pub inspection: Option<natsu_core::cli::Inspection>,
    plugins: Option<(Profile, Vec<Plugin>)>,
    pending_plugin: Option<Plugin>,
    previous: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}
impl SettingsView {
    pub(super) fn open_management(
        &mut self,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.management.as_ref().is_some_and(|e| e.busy) {
            return;
        }
        self.management_generation += 1;
        let (label, placeholder) = match target {
            Target::Cli(_) => (tr("CLI path"), tr("Auto-detected path")),
            Target::Mcp => (tr("Name (optional with mcpServers)"), "my-server"),
            Target::Skill => (tr("Skill name"), "skill-name"),
            _ => (tr("New branch name"), "feature/my-task"),
        };
        let name = cx.new(|cx| {
            let mut input = Input::field(label, placeholder, content(0.35), cx);
            input.set_font_size(12.);
            input
        });
        if let Target::Cli(kind) = target {
            name.update(cx, |input, cx| {
                input.set_text(
                    self.prefs
                        .binary_paths
                        .get(kind.id())
                        .cloned()
                        .unwrap_or_default(),
                    cx,
                )
            });
        }
        if matches!(target, Target::Skill) {
            name.update(cx, |input, cx| {
                input.set_font_size(13.);
                input.set_text(natsu_core::skills::slug_name(&self.skill_query), cx);
            });
        }
        let body=cx.new(|cx|Input::multiline_field(tr("JSON configuration"), "{\"mcpServers\":{\"my-server\":{\"command\":\"npx\",\"args\":[\"-y\",\"example-mcp\"]}}}",cx));
        let subscriptions = vec![
            cx.subscribe(&name, |_, _, _: &input::Changed, cx| cx.notify()),
            cx.subscribe(&body, |_, _, _: &input::Changed, cx| cx.notify()),
            cx.subscribe(&name, |this, _, _: &input::Submitted, cx| {
                this.submit_management(cx)
            }),
        ];
        let previous = window.focused(cx);
        if matches!(
            target,
            Target::Cli(_) | Target::DeleteTree(_) | Target::ResetMono(_)
        ) {
            window.focus(&self.focus, cx);
        } else {
            window.focus(&name.read(cx).focus_handle(cx), cx);
        }
        let provider = if self.mcp_filter == "all" {
            "claude".into()
        } else {
            self.mcp_filter.clone()
        };
        let scope = if matches!(target, Target::Skill) {
            if self.selected_project.is_empty() || self.selected_project == "~" {
                "user"
            } else {
                "project"
            }
        } else if matches!(provider.as_str(), "claude_desktop" | "codex") {
            "user"
        } else if provider == "claude" {
            "local"
        } else {
            "project"
        }
        .into();
        self.management = Some(Editor {
            target: target.clone(),
            name,
            body,
            provider,
            scope,
            base: "HEAD".into(),
            existing: false,
            delete_sessions: false,
            skip_cleanup: false,
            busy: false,
            error: None,
            editing: false,
            inspection: None,
            plugins: None,
            pending_plugin: None,
            previous,
            _subscriptions: subscriptions,
        });
        if let Target::Cli(kind) = target {
            self.inspect_cli(kind, false, cx);
        }
        cx.notify();
    }
    pub(super) fn close_management(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.management.as_ref().is_some_and(|e| e.busy) {
            return;
        }
        self.management_generation += 1;
        if let Some(focus) = self.management.take().and_then(|e| e.previous) {
            window.focus(&focus, cx);
        }
        self.select_open = None;
        cx.notify();
    }
    fn plugin_profile(&self, cx: &gpui::App) -> Option<Profile> {
        if self.ctx.cwd.starts_with("remote://") || self.provider_scope.starts_with("remote://") {
            return None;
        }
        let project = if self.provider_scope == "global" {
            ""
        } else {
            &self.provider_scope
        };
        crate::accounts::get(cx).map(|a| a.read(cx).selected(Kind::Claude, project))
    }

    fn load_plugins(&mut self, apply: bool, cx: &mut Context<Self>) {
        let Some(profile) = self.plugin_profile(cx) else {
            return;
        };
        let Some(editor) = &mut self.management else {
            return;
        };
        if editor.busy || editor.editing || !matches!(editor.target, Target::Cli(Kind::Claude)) {
            return;
        }
        let Some(binary) = editor.inspection.as_ref().map(|i| i.path.clone()) else {
            return;
        };
        let change = editor.pending_plugin.take();
        if apply
            && (change.is_none() || !editor.plugins.as_ref().is_some_and(|(p, _)| p == &profile))
        {
            return;
        }
        editor.busy = true;
        editor.error = None;
        editor.plugins = None;
        let generation = self.management_generation;
        let work = cx.background_executor().spawn(async move {
            let result = natsu_core::claude_plugins::manage(
                &binary,
                &profile,
                if apply { change.as_ref() } else { None },
            );
            (profile, result)
        });
        cx.spawn(async move |this, cx| {
            let (profile, result) = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.management_generation != generation {
                    return;
                }
                if let Some(editor) = &mut this.management {
                    editor.busy = false;
                    match result {
                        Ok(plugins) => editor.plugins = Some((profile, plugins)),
                        Err(error) => editor.error = Some(error),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn plugin_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(profile) = self.plugin_profile(cx) else {
            return note(tr("Plugin changes require a local Claude account."));
        };
        let Some(editor) = &self.management else {
            return div().into_any_element();
        };
        let mut panel = div().flex().flex_col().gap_1().text_size(px(11.));
        let refresh = secondary_button(
            "claude-plugins",
            tr("Inspect installed plugins"),
            false,
            editor.busy,
        )
        .child(tr("Inspect installed plugins"))
        .on_click(cx.listener(|this, _, _, cx| this.load_plugins(false, cx)));
        panel = panel.child(refresh);
        let Some((_, plugins)) = editor.plugins.as_ref().filter(|(p, _)| p == &profile) else {
            return panel.into_any_element();
        };
        let Ok(home) = profile.home(Kind::Claude) else {
            return panel.into_any_element();
        };
        panel = panel.child(tr_fmt("User settings · {path}", &[("path",&home.display())]))
            .child(tr("Changes affect all projects using this account. Start a new session to check loading."));
        if !self.prefs.claude_hooks {
            panel = panel.child(tr("Natsu disables Claude hooks."));
        }
        if plugins.is_empty() {
            panel = panel.child(tr("No installed plugins."));
        }
        let mut list = div()
            .id("claude-plugins-scroll")
            .max_h(px(156.))
            .overflow_y_scroll();
        for (ix, plugin) in plugins.iter().enumerate() {
            let mut row = div().flex().gap_2().items_center().py_1().child(
                div().flex_1().min_w_0().child(plugin.id.clone()).child(
                    div().text_color(content(0.6)).child(format!(
                        "{} · {}",
                        plugin.scope,
                        if plugin.enabled {
                            tr("Enabled")
                        } else {
                            tr("Disabled")
                        }
                    )),
                ),
            );
            if plugin.editable() && plugins.iter().filter(|p| p.id == plugin.id).count() == 1 {
                let pending = editor.pending_plugin.as_ref() == Some(plugin);
                let label = match (pending, plugin.enabled) {
                    (false, true) => tr("Disable"),
                    (false, false) => tr("Enable"),
                    (true, true) => tr("Confirm disable"),
                    (true, false) => tr("Confirm enable"),
                };
                let plugin = plugin.clone();
                row = row.child(
                    secondary_button(("plugin-action", ix), label, pending, false)
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if pending {
                                if this
                                    .management
                                    .as_ref()
                                    .and_then(|e| e.pending_plugin.as_ref())
                                    == Some(&plugin)
                                {
                                    this.load_plugins(true, cx);
                                }
                            } else if let Some(editor) = &mut this.management {
                                editor.pending_plugin = Some(plugin.clone());
                                cx.notify();
                            }
                        })),
                );
            } else {
                row = row.child(tr("Read only"));
            }
            list = list.child(row);
        }
        panel.child(list).into_any_element()
    }

    fn inspect_cli(&mut self, kind: Kind, save: bool, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.management else {
            return;
        };
        let draft = editor.name.read(cx).content.trim().to_owned();
        // Removing an override must work even when no CLI is installed.
        if save && draft.is_empty() {
            self.update(cx, |p| {
                p.binary_paths.remove(kind.id());
            });
            natsu_core::cli::initialize(&self.prefs.binary_paths);
            self.management = None;
            self.refresh(cx);
            return;
        }
        let validated_path = save.then(|| draft.clone());
        editor.busy = true;
        editor.error = None;
        let generation = self.management_generation;
        let work = cx
            .background_executor()
            .spawn(async move { natsu_core::cli::inspect(kind, Some(&draft)) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.management_generation != generation {
                    return;
                }
                if let Some(editor) = &mut this.management {
                    editor.busy = false;
                    match result {
                        Ok(inspection) => {
                            editor.inspection = Some(inspection);
                            if let Some(path) = validated_path
                                && editor.name.read(cx).content.trim() == path
                            {
                                this.update(cx, |p| {
                                    p.binary_paths.insert(kind.id().into(), path);
                                });
                                natsu_core::cli::initialize(&this.prefs.binary_paths);
                                this.management = None;
                                this.refresh(cx);
                            }
                        }
                        Err(e) => editor.error = Some(e),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(crate) fn management_finished(
        &mut self,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = &mut self.management {
            editor.busy = false;
            match result {
                Ok(()) => {
                    if let Some(editor) = &self.management
                        && let Target::DeleteTree(tree) = &editor.target
                        && natsu_core::files::is_equal_or_inside(
                            &self.selected_project,
                            &tree.tree.path,
                        )
                    {
                        self.selected_project = self.discovery.worktrees.main.clone();
                    }
                    self.management = None;
                    self.refresh(cx);
                }
                Err(e) => editor.error = Some(e),
            }
        }
        cx.notify();
    }
    /// Nothing is deleted yet: show why and offer to delete it all the same.
    pub(crate) fn worktree_cleanup_failed(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.management {
            editor.skip_cleanup = true;
        }
        self.management_finished(Err(error), cx);
    }
    /// Remember that the user allowed exactly what `info` lists.
    pub(super) fn allow_worktree_setup(
        &mut self,
        info: &natsu_core::worktree_hooks::WorktreeHookInspection,
        cx: &mut Context<Self>,
    ) {
        let record = info.plan.approval();
        natsu_core::worktree_hooks::set_trusted(&info.repo_key, record.clone());
        let key = info.repo_key.clone();
        self.update(cx, |p| {
            p.worktree_hook_trust.insert(key, record);
        });
    }
    pub(super) fn submit_management(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.management else {
            return;
        };
        if editor.busy {
            return;
        }
        if let Target::Cli(kind) = editor.target {
            self.inspect_cli(kind, true, cx);
            return;
        }
        let name = editor.name.read(cx).content.trim().to_owned();
        let body = editor.body.read(cx).content.to_string();
        let cwd = self.selected_project.clone();
        let target = editor.target.clone();
        let provider = editor.provider.clone();
        let scope = editor.scope.clone();
        let base = editor.base.clone();
        let existing = editor.existing;
        if matches!(target, Target::Worktree | Target::Skill) && name.is_empty() {
            return;
        }
        editor.busy = true;
        editor.error = None;
        if let Target::ResetMono(mono) = target {
            cx.emit(SettingsEvent::ResetMono(mono.id));
            cx.notify();
            return;
        }
        if let Target::DeleteTree(tree) = target {
            cx.emit(SettingsEvent::RemoveWorktree {
                cwd,
                path: tree.tree.path,
                delete_sessions: editor.delete_sessions,
                skip_cleanup: editor.skip_cleanup,
            });
            cx.notify();
            return;
        }
        let generation = self.management_generation;
        let work = cx.background_executor().spawn(async move {
            match target {
                Target::Mcp => natsu_core::mcp::mcp_add(cwd, provider, scope, name, body),
                Target::Skill => {
                    natsu_core::skills::create_blank(&cwd, &name, scope == "user").map(|_| ())
                }
                Target::Worktree => natsu_core::git::create_project_worktree(
                    std::path::Path::new(&cwd),
                    &name,
                    Some(&base),
                    existing,
                )
                .map(|_| ()),
                _ => Ok(()),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.management_generation == generation {
                    this.management_finished(result, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn management_form(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(e) = &self.management else {
            return div().into_any_element();
        };
        let target = e.target.clone();
        let name = e.name.clone();
        let body = e.body.clone();
        let busy = e.busy;
        name.update(cx, |input, _| input.set_read_only(busy));
        body.update(cx, |input, _| input.set_read_only(busy));
        let error = e.error.clone();
        let provider = e.provider.clone();
        let scope = e.scope.clone();
        let existing = e.existing;
        let base = e.base.clone();
        let deleting = e.delete_sessions;
        let skip_cleanup = e.skip_cleanup;
        let editing = e.editing;
        let inspection = e.inspection.clone();
        let mut rows = Vec::new();
        match &target {
            Target::ResetMono(mono) => {
                let default = natsu_core::mono::Mono {
                    name: String::new(),
                    mascot: mono.mascot.clone(),
                    ..Default::default()
                }
                .label();
                rows.push(note(tr_fmt("Its soul goes back to the default and its name to {default}. Changes to its soul can't be recovered.", &[("default", &default)])));
                rows.push(
                    div()
                        .text_size(px(12.))
                        .text_color(content(0.5))
                        .child(tr(
                            "Its conversation, projects, memory and habits will be kept.",
                        ))
                        .into_any_element(),
                );
            }
            Target::Cli(kind) => {
                let overridden = self.prefs.binary_paths.contains_key(kind.id());
                let status = if error.is_some() {
                    tr("Needs attention")
                } else if overridden {
                    tr("Configured")
                } else {
                    tr("Auto-detected")
                };
                rows.push(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .text_size(px(12.))
                        .child(format!("{} CLI", kind.label()))
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(content(0.5))
                                .child(tr_fmt("Global path · {status}", &[("status", &status)])),
                        )
                        .into_any_element(),
                );
                if editing {
                    rows.push(form_field("CLI path", name, 32.));
                    rows.push(note(tr("Enter the absolute path to the CLI executable. Changes apply immediately to new sessions and checks.")));
                } else {
                    rows.push(
                        div()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(content(0.1))
                            .bg(content(0.03))
                            .text_size(px(10.))
                            .child(
                                div().font_family(crate::fonts::mono()).child(
                                    inspection
                                        .as_ref()
                                        .map(|i| i.path.display().to_string())
                                        .unwrap_or_else(|| {
                                            if busy {
                                                tr("Checking the selected CLI…").into()
                                            } else {
                                                tr("CLI could not be resolved").into()
                                            }
                                        }),
                                ),
                            )
                            .child(div().mt_1().text_color(content(0.4)).child(
                                inspection.map(|i| i.version).unwrap_or_else(|| {
                                    if busy {
                                        tr("Checking version…").into()
                                    } else {
                                        tr("Retry to check this CLI").into()
                                    }
                                }),
                            ))
                            .into_any_element(),
                    );
                }
            }
            Target::Mcp => {
                let available = self.scroll.bounds().size.width.as_f32();
                let column = ((if available > 0. {
                    available.min(560.)
                } else {
                    560.
                }) - 46.)
                    / 2.;
                rows.push(note(tr(
                    "Paste a server configuration and choose where to add it.",
                )));
                rows.push(
                    div()
                        .flex()
                        .gap_3()
                        .child(labeled_control(
                            "Provider",
                            self.select(
                                "mcp-provider",
                                "Provider",
                                &provider,
                                [
                                    ("claude", "Claude Code"),
                                    ("claude_desktop", "Claude Desktop"),
                                    ("codex", "Codex"),
                                    ("cursor", "Grok Build"),
                                    ("opencode", "OpenCode"),
                                ]
                                .into_iter()
                                .map(|(id, label)| (id.into(), label.into(), None))
                                .collect(),
                                Some(column),
                                cx,
                                |this, v, cx| {
                                    if let Some(e) = &mut this.management {
                                        e.provider = v;
                                        e.scope = match e.provider.as_str() {
                                            "claude" => "local",
                                            "codex" | "claude_desktop" => "user",
                                            _ => "project",
                                        }
                                        .into();
                                    }
                                    cx.notify();
                                },
                            ),
                        ))
                        .child(labeled_control(
                            "Scope",
                            self.select(
                                "mcp-scope",
                                "Scope",
                                &scope,
                                scopes(&provider)
                                    .iter()
                                    .map(|s| {
                                        (
                                            s.to_string(),
                                            SharedString::from(tr(match *s {
                                                "local" => "Local",
                                                "project" => "Project",
                                                _ => "User",
                                            })),
                                            None,
                                        )
                                    })
                                    .collect(),
                                Some(column),
                                cx,
                                |this, v, cx| {
                                    if let Some(e) = &mut this.management {
                                        e.scope = v;
                                    }
                                    cx.notify();
                                },
                            ),
                        ))
                        .into_any_element(),
                );
                rows.push(form_field("Name (optional with mcpServers)", name, 32.));
                rows.push(form_field("JSON configuration", body, 140.));
                rows.push(note(tr("Paste one entry from an mcpServers block, or a single server object with a name above.")));
            }
            Target::Skill => {
                rows.push(form_field("Skill name", name, 32.));
                rows.push(self.segmented(
                    "skill-scope",
                    tr("Skill scope"),
                    &scope,
                    &[("project", tr("Project")), ("user", tr("Personal"))],
                    cx,
                    |this, v, cx| {
                        if let Some(e) = &mut this.management {
                            e.scope = v.into();
                        }
                        cx.notify();
                    },
                ));
                rows.push(note(tr(
                    "Creates a starter SKILL.md in .agents/skills. Edit it in your file editor.",
                )));
            }
            Target::Worktree => {
                rows.push(note(tr_fmt("An independent working copy of {project}. Existing uncommitted changes stay in their current working copy.", &[("project", &self.selected_project)])));
                rows.push(self.select(
                    "worktree-type",
                    "Branch type",
                    if existing { "existing" } else { "new" },
                    vec![
                        ("new".into(), tr("Create a new branch").into(), None),
                        (
                            "existing".into(),
                            tr("Use an existing local branch").into(),
                            None,
                        ),
                    ],
                    None,
                    cx,
                    |this, v, cx| {
                        if let Some(e) = &mut this.management {
                            e.existing = v == "existing";
                            e.name.update(cx, |i, cx| i.set_text(String::new(), cx));
                        }
                        cx.notify();
                    },
                ));
                if existing {
                    let selected = name.read(cx).content.to_string();
                    rows.push(
                        self.select(
                            "worktree-branch",
                            "Existing branch",
                            &selected,
                            self.discovery
                                .worktrees
                                .branches
                                .iter()
                                .filter(|b| b.remote.is_none())
                                .map(|b| (b.name.clone(), b.name.clone().into(), None))
                                .collect(),
                            None,
                            cx,
                            |this, v, cx| {
                                if let Some(e) = &mut this.management {
                                    e.name.update(cx, |i, cx| i.set_text(v, cx));
                                }
                                cx.notify();
                            },
                        ),
                    );
                } else {
                    rows.push(form_field("New branch name", name, 36.));
                    let mut options = vec![("HEAD".into(), tr("Current commit").into(), None)];
                    options.extend(self.discovery.worktrees.branches.iter().map(|b| {
                        let label = b
                            .remote
                            .as_ref()
                            .map(|r| format!("{r}/{}", b.name))
                            .unwrap_or_else(|| b.name.clone());
                        (label.clone(), label.into(), None)
                    }));
                    rows.push(self.select(
                        "worktree-base",
                        "Start from",
                        &base,
                        options,
                        None,
                        cx,
                        |this, v, cx| {
                            if let Some(e) = &mut this.management {
                                e.base = v;
                            }
                            cx.notify();
                        },
                    ));
                }
                if let Some(info) = &self.discovery.worktrees.hook_info
                    && info.trust_status.needs_approval()
                {
                    rows.push(super::pages::worktree_setup::request(info));
                }
                rows.push(note(tr_fmt(
                    "Created in {folder}",
                    &[("folder", &self.discovery.worktrees.default_root.display())],
                )));
            }
            Target::DeleteTree(tree) => {
                let count = self
                    .ctx
                    .sessions
                    .iter()
                    .filter(|(_, p, _)| natsu_core::files::is_equal_or_inside(p, &tree.tree.path))
                    .count();
                rows.push(note(tr(
                    "This permanently deletes the working copy and everything inside it.",
                )));
                let mut consequences = div()
                    .rounded_lg()
                    .border_1()
                    .border_color(content(0.1))
                    .bg(content(0.05))
                    .p_3()
                    .text_size(px(12.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(tree.tree.path.clone());
                if count > 0 {
                    consequences = consequences.child(if deleting {
                        tr_fmt(
                            "{count} sessions using this worktree are permanently deleted.",
                            &[("count", &count)],
                        )
                    } else {
                        tr_fmt(
                            "{count} sessions using this worktree are kept. Select a branch or worktree to continue them.",
                            &[("count", &count)],
                        )
                    });
                }
                if tree.dirty != Some(false) {
                    consequences =
                        consequences.child(div().text_color(crate::theme::warning_ink()).child(
                            tr("All uncommitted and untracked changes here are discarded."),
                        ));
                }
                consequences = consequences.child(tr_fmt(
                    "The {branch} branch and its commits are kept.",
                    &[(
                        "branch",
                        &tree.tree.branch.as_deref().unwrap_or(tr("worktree")),
                    )],
                ));
                if tree.unpushed > 0 {
                    consequences = consequences.child(tr_fmt(
                        "{count} unpublished commits stay on the branch.",
                        &[("count", &tree.unpushed)],
                    ));
                }
                if let Some(info) = &self.discovery.worktrees.hook_info
                    && !info.plan.config.cleanup.is_empty()
                {
                    consequences = consequences.child(if skip_cleanup {
                        tr("The cleanup commands are skipped this time.")
                    } else if info.cleanup_trusted {
                        tr("This repository's cleanup commands run first.")
                    } else {
                        tr("This repository's cleanup commands won't run, because you haven't allowed them.")
                    });
                }
                rows.push(consequences.into_any_element());
                if count > 0 {
                    rows.push(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .p_3()
                            .rounded_lg()
                            .border_1()
                            .border_color(content(0.1))
                            .text_size(px(12.5))
                            .child(tr("Also delete associated sessions"))
                            .child(self.toggle(
                                "delete-worktree-sessions",
                                tr("Also delete associated sessions"),
                                deleting,
                                busy,
                                cx,
                                |this, on, cx| {
                                    if let Some(e) = &mut this.management {
                                        e.delete_sessions = on;
                                    }
                                    cx.notify();
                                },
                            ))
                            .into_any_element(),
                    );
                }
            }
        }
        if matches!(target, Target::Worktree) {
            // The list to allow can be long. It scrolls between the title and
            // the buttons, which stay in the window.
            let height = (window.viewport_size().height - px(220.)).max(px(96.));
            let form = div()
                .id("worktree-form")
                .max_h(height)
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_3()
                .children(rows.into_iter().map(|row| div().flex_shrink_0().child(row)));
            rows = vec![form.into_any_element()];
        }
        if let Some(error) = error {
            rows.push(
                div()
                    .id("management-error")
                    .role(Role::Alert)
                    .text_size(px(11.))
                    .text_color(gpui::rgb(0xf87171))
                    .child(error)
                    .into_any_element(),
            );
        }
        let mut actions = div().flex().items_center().justify_end().gap_2();
        if let Target::Cli(kind) = target {
            if !editing {
                if self.management.as_ref().is_some_and(|e| e.error.is_some()) {
                    actions =
                        actions.child(
                            secondary_button("retry-cli", tr("Retry CLI inspection"), false, busy)
                                .child(tr("Retry"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.inspect_cli(kind, false, cx)
                                })),
                        );
                }
                let path = self
                    .management
                    .as_ref()
                    .and_then(|e| e.inspection.as_ref())
                    .map(|i| i.path.clone());
                actions = actions
                    .child(
                        secondary_button(
                            "reveal-cli",
                            tr("Open CLI location"),
                            false,
                            path.is_none(),
                        )
                        .child(tr("Open location"))
                        .on_click(move |_, _, cx| {
                            if let Some(path) = &path {
                                cx.reveal_path(path);
                            }
                        }),
                    )
                    .child(
                        secondary_button("edit-cli", tr("Edit CLI path"), false, busy)
                            .child(tr("Edit path"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(e) = &mut this.management {
                                    e.editing = true;
                                    window.focus(&e.name.read(cx).focus_handle(cx), cx);
                                }
                                cx.notify();
                            })),
                    );
                if kind == Kind::Claude
                    && self
                        .management
                        .as_ref()
                        .is_some_and(|editor| editor.inspection.is_some())
                    && natsu_core::cli::configured(kind)
                        .as_ref()
                        .map(|p| p.to_string_lossy().into_owned())
                        == self.prefs.binary_paths.get(kind.id()).cloned()
                {
                    rows.push(self.plugin_panel(cx));
                }
                rows.push(actions.into_any_element());
                return div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(rows)
                    .into_any_element();
            } else if self.prefs.binary_paths.contains_key(kind.id()) {
                actions = actions.child(
                    secondary_button("auto-cli", tr("Use auto-detected path"), false, busy)
                        .child(tr("Use auto-detected path"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(e) = &mut this.management {
                                e.name.update(cx, |i, cx| i.set_text(String::new(), cx));
                            }
                            this.inspect_cli(kind, true, cx);
                        })),
                );
            }
        }
        let setup = matches!(target, Target::Worktree)
            .then(|| self.discovery.worktrees.hook_info.clone())
            .flatten();
        let unapproved = setup
            .clone()
            .filter(|info| info.trust_status.needs_approval());
        let label = match target {
            Target::Cli(_) => tr("Save path"),
            Target::Mcp => {
                if busy {
                    tr("Adding…")
                } else {
                    tr("Add server")
                }
            }
            Target::Skill => {
                if busy {
                    tr("Creating…")
                } else {
                    tr("Create skill")
                }
            }
            Target::Worktree => {
                if busy {
                    if setup.is_some_and(|info| {
                        info.trust_status == natsu_core::worktree_hooks::TrustStatus::Trusted
                            && !info.plan.config.setup.is_empty()
                    }) {
                        tr("Running worktree setup…")
                    } else {
                        tr("Creating…")
                    }
                } else if unapproved.is_some() {
                    tr("Create without setup")
                } else {
                    tr("Create worktree")
                }
            }
            Target::ResetMono(_) => {
                if busy {
                    tr("Resetting…")
                } else {
                    tr("Reset Mono")
                }
            }
            Target::DeleteTree(_) => {
                if skip_cleanup {
                    tr("Delete anyway")
                } else if deleting {
                    tr("Delete worktree and sessions")
                } else {
                    tr("Delete worktree")
                }
            }
        };
        actions = actions.child(
            crate::modal::disabled(
                crate::modal::ghost_button("cancel-management", tr("Cancel")),
                busy,
            )
            .on_click(cx.listener(|this, _, window, cx| this.close_management(window, cx))),
        );
        if let Some(info) = unapproved {
            actions = actions.child(
                secondary_button(
                    "allow-and-create-worktree",
                    tr("Allow and create"),
                    false,
                    busy,
                )
                .debug_selector(|| "allow-and-create-worktree".into())
                .child(tr("Allow and create"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    // Without a name nothing is created, so nothing is allowed.
                    if this
                        .management
                        .as_ref()
                        .is_none_or(|e| e.busy || e.name.read(cx).content.trim().is_empty())
                    {
                        return;
                    }
                    this.allow_worktree_setup(&info, cx);
                    if let Some(info) = this.discovery.worktrees.hook_info.as_mut() {
                        info.trust_status = natsu_core::worktree_hooks::TrustStatus::Trusted;
                    }
                    this.submit_management(cx);
                })),
            );
        }
        actions = actions.child(
            crate::modal::disabled(
                if matches!(target, Target::DeleteTree(_) | Target::ResetMono(_)) {
                    crate::modal::danger_button("submit-management", label)
                } else {
                    crate::modal::primary_button("submit-management", label)
                },
                busy,
            )
            .on_click(cx.listener(|this, _, _, cx| this.submit_management(cx))),
        );
        rows.push(actions.into_any_element());
        div()
            .flex()
            .flex_col()
            .gap_3()
            .children(rows)
            .into_any_element()
    }
    pub(super) fn management_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let target = self.management.as_ref()?.target.clone();
        if matches!(target, Target::Skill) {
            return None;
        }
        let title: String = match target {
            Target::Cli(kind) => tr_fmt("{provider} CLI details", &[("provider", &kind.label())]),
            Target::Mcp => tr("Add MCP server").into(),
            Target::Worktree => tr("Create worktree").into(),
            Target::DeleteTree(_) => tr("Delete worktree?").into(),
            Target::ResetMono(ref mono) => {
                tr_fmt("Reset {mono} to its defaults?", &[("mono", &mono.name)])
            }
            _ => String::new(),
        };
        let form = self.management_form(window, cx);
        if let Target::Cli(kind) = target {
            let slot = self
                .binary_anchors
                .borrow()
                .get(&kind)
                .cloned()
                .unwrap_or_default();
            return Some(
                popover("cli-details", Anchor::Slot(slot))
                    .side(Side::Bottom)
                    .align(Align::Start)
                    .width(440.)
                    .on_dismiss({
                        let weak = cx.weak_entity();
                        move |window, cx| {
                            let _ = weak.update(cx, |this, cx| this.close_management(window, cx));
                        }
                    })
                    .child(div().p_3().child(form))
                    .into_any_element(),
            );
        }
        let overlay = div()
            .absolute()
            .inset_0()
            .occlude()
            .child(crate::modal::scrim("settings-management-scrim"))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("settings-management-dialog")
                    .debug_selector(|| "settings-management-dialog".into())
                    .role(Role::Dialog)
                    .aria_label(title.clone())
                    .w(px(if matches!(target, Target::Mcp) {
                        560.
                    } else {
                        448.
                    }))
                    .max_w_full()
                    .relative()
                    .rounded(px(crate::modal::RADIUS))
                    .border_1()
                    .border_color(content(crate::modal::BORDER))
                    .child(crate::modal::surface(crate::modal::RADIUS - 1.))
                    .child(
                        div()
                            .p_4()
                            .border_b_1()
                            .border_color(content(0.1))
                            .text_size(px(14.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(title)
                            .child(
                                secondary_button(
                                    "close-management",
                                    tr("Close dialog"),
                                    false,
                                    self.management.as_ref().is_some_and(|e| e.busy),
                                )
                                .border_0()
                                .size_6()
                                .p_0()
                                .justify_center()
                                .child(icon("x", 14.))
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.close_management(window, cx),
                                )),
                            ),
                    )
                    .child(div().p_4().child(form)),
            );
        Some(crate::modal::window_overlay(window, overlay).into_any_element())
    }
}
fn scopes(provider: &str) -> &'static [&'static str] {
    match provider {
        "claude" => &["local", "project", "user"],
        "codex" | "claude_desktop" => &["user"],
        _ => &["project", "user"],
    }
}
/// `label` is the English key; it is translated here, and compared as English.
fn form_field(label: &'static str, input: Entity<Input>, height: f32) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(content(0.65))
        .child(tr(label))
        .child(
            div()
                .h(px(height))
                .px(px(10.))
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(content(0.1))
                .bg(content(0.04))
                .when(label == "JSON configuration", |d| {
                    d.font_family(crate::fonts::mono())
                })
                .child(input),
        )
        .into_any_element()
}

/// `label` is the English key, translated here.
fn labeled_control(label: &'static str, control: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .text_size(px(12.))
        .text_color(content(0.65))
        .child(tr(label))
        .child(control)
        .into_any_element()
}
