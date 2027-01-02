//! Project menu "Environment & secrets" dialog: manages non-sensitive project
//! environment variables, OS keyring encrypted secrets, and `.env` block import.
use crate::{input::Input, popover::AnchorSlot, project_settings::button, theme::*};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, Role, SharedString, Window, div,
    prelude::*, px,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::project_env::{
    ProjectEnvConfig, delete_secret, get_secret, is_remote_project, parse_env_block,
    resolve_project_env, set_secret, validate_env_key,
};

pub(crate) enum ProjectEnvEvent {
    Changed(ProjectEnvConfig),
    Close,
}

struct VarRow {
    key: String,
    value_input: Entity<Input>,
}

struct SecretRow {
    key: String,
    value_input: Entity<Input>,
    revealed: bool,
    loaded: bool,
}

pub(crate) struct ProjectEnvDialog {
    project: String,
    config: ProjectEnvConfig,
    focus: FocusHandle,
    bounds: AnchorSlot,
    var_rows: Vec<VarRow>,
    secret_rows: Vec<SecretRow>,
    new_var_key: Entity<Input>,
    new_var_value: Entity<Input>,
    new_secret_key: Entity<Input>,
    new_secret_value: Entity<Input>,
    new_secret_revealed: bool,
    dotenv_input: Entity<Input>,
    dotenv_open: bool,
    error: Option<String>,
    status: Option<String>,
}

impl EventEmitter<ProjectEnvEvent> for ProjectEnvDialog {}

impl Focusable for ProjectEnvDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ProjectEnvDialog {
    pub(crate) fn new(
        project: String,
        mut config: ProjectEnvConfig,
        cx: &mut Context<Self>,
    ) -> Self {
        config.normalize();
        let var_rows = config
            .vars
            .iter()
            .map(|var| {
                let value = var.value.clone();
                let value_input = cx.new(|cx| {
                    let mut field = Input::field(tr("Value"), tr("Value"), content(0.35), cx);
                    field.set_text(value, cx);
                    field
                });
                VarRow {
                    key: var.key.clone(),
                    value_input,
                }
            })
            .collect();

        let secret_rows = config
            .secrets
            .iter()
            .map(|meta| {
                let value_input = cx.new(|cx| {
                    let mut field = Input::field(
                        tr("Secret value"),
                        tr("Stored in OS keyring (leave blank to keep)"),
                        content(0.35),
                        cx,
                    );
                    field.set_secret(true);
                    field
                });
                SecretRow {
                    key: meta.key.clone(),
                    value_input,
                    revealed: false,
                    loaded: false,
                }
            })
            .collect();

        let new_var_key =
            cx.new(|cx| Input::field(tr("Variable name"), "DATABASE_URL", content(0.35), cx));
        let new_var_value = cx.new(|cx| Input::field(tr("Value"), tr("Value"), content(0.35), cx));
        let new_secret_key =
            cx.new(|cx| Input::field(tr("Secret name"), "STRIPE_SECRET_KEY", content(0.35), cx));
        let new_secret_value = cx.new(|cx| {
            let mut field = Input::field(tr("Secret value"), tr("Secret value"), content(0.35), cx);
            field.set_secret(true);
            field
        });
        let dotenv_input = cx.new(|cx| {
            let mut field = Input::multiline_field(
                tr("Paste .env block"),
                "DATABASE_URL=postgres://localhost/app\nSTRIPE_SECRET_KEY=sk_live_...",
                cx,
            );
            field.set_min_height(76.);
            field.set_max_height(130.);
            field
        });

        Self {
            project,
            config,
            focus: cx.focus_handle(),
            bounds: AnchorSlot::default(),
            var_rows,
            secret_rows,
            new_var_key,
            new_var_value,
            new_secret_key,
            new_secret_value,
            new_secret_revealed: false,
            dotenv_input,
            dotenv_open: false,
            error: None,
            status: None,
        }
    }

    pub(crate) fn measured_height(&self) -> Option<f32> {
        self.bounds.get().map(|bounds| bounds.size.height.as_f32())
    }

    #[cfg(test)]
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn config(&self) -> &ProjectEnvConfig {
        &self.config
    }

    fn emit_changed(&mut self, cx: &mut Context<Self>) {
        self.config.normalize();
        cx.emit(ProjectEnvEvent::Changed(self.config.clone()));
        cx.notify();
    }

    pub(crate) fn add_var(&mut self, cx: &mut Context<Self>) {
        let key = self.new_var_key.read(cx).content.trim().to_owned();
        let value = self.new_var_value.read(cx).content.to_string();
        if let Err(err) = validate_env_key(&key) {
            self.error = Some(err.to_string());
            self.status = None;
            cx.notify();
            return;
        }
        if let Err(err) = self.config.upsert_var(key.clone(), value.clone()) {
            self.error = Some(err.to_string());
            self.status = None;
            cx.notify();
            return;
        }
        if let Some(row) = self.var_rows.iter().find(|r| r.key == key) {
            let input = row.value_input.clone();
            input.update(cx, |input, cx| input.set_text(value, cx));
        } else {
            let value_input = cx.new(|cx| {
                let mut field = Input::field(tr("Value"), tr("Value"), content(0.35), cx);
                field.set_text(value, cx);
                field
            });
            self.var_rows.push(VarRow {
                key: key.clone(),
                value_input,
            });
        }
        self.new_var_key
            .update(cx, |i, cx| i.set_text(String::new(), cx));
        self.new_var_value
            .update(cx, |i, cx| i.set_text(String::new(), cx));
        self.error = None;
        self.status = Some(tr_fmt("Saved variable {key}.", &[("key", &key)]));
        self.emit_changed(cx);
    }

    fn update_var(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(value) = self
            .var_rows
            .iter()
            .find(|r| r.key == key)
            .map(|r| r.value_input.read(cx).content.to_string())
        else {
            return;
        };
        if let Err(err) = self.config.upsert_var(key.to_owned(), value) {
            self.error = Some(err.to_string());
            self.status = None;
            cx.notify();
            return;
        }
        self.error = None;
        self.status = Some(tr_fmt("Saved variable {key}.", &[("key", &key)]));
        self.emit_changed(cx);
    }

    fn remove_var(&mut self, key: &str, cx: &mut Context<Self>) {
        self.config.remove_var(key);
        self.var_rows.retain(|r| r.key != key);
        self.error = None;
        self.status = Some(tr_fmt("Removed {key}.", &[("key", &key)]));
        self.emit_changed(cx);
    }

    pub(crate) fn add_secret(&mut self, cx: &mut Context<Self>) {
        let key = self.new_secret_key.read(cx).content.trim().to_owned();
        let value = self.new_secret_value.read(cx).content.to_string();
        if let Err(err) = validate_env_key(&key) {
            self.error = Some(err.to_string());
            self.status = None;
            cx.notify();
            return;
        }
        if value.is_empty() {
            self.error = Some(tr("Secret value cannot be empty.").to_owned());
            self.status = None;
            cx.notify();
            return;
        }
        if let Err(err) = set_secret(&self.project, &key, &value) {
            self.error = Some(err);
            self.status = None;
            cx.notify();
            return;
        }
        if let Err(err) = self.config.upsert_secret_meta(key.clone(), "project") {
            self.error = Some(err.to_string());
            self.status = None;
            cx.notify();
            return;
        }
        if !self.secret_rows.iter().any(|r| r.key == key) {
            let value_input = cx.new(|cx| {
                let mut field = Input::field(
                    tr("Secret value"),
                    tr("Stored in OS keyring (leave blank to keep)"),
                    content(0.35),
                    cx,
                );
                field.set_secret(true);
                field
            });
            self.secret_rows.push(SecretRow {
                key: key.clone(),
                value_input,
                revealed: false,
                loaded: false,
            });
        }
        self.new_secret_key
            .update(cx, |i, cx| i.set_text(String::new(), cx));
        self.new_secret_value
            .update(cx, |i, cx| i.set_text(String::new(), cx));
        self.error = None;
        self.status = Some(tr_fmt(
            "Saved secret {key} to OS keyring.",
            &[("key", &key)],
        ));
        self.emit_changed(cx);
    }

    fn toggle_secret_visibility(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(row) = self.secret_rows.iter_mut().find(|r| r.key == key) else {
            return;
        };
        row.revealed = !row.revealed;
        let revealed = row.revealed;
        let input = row.value_input.clone();
        if revealed && !row.loaded {
            match get_secret(&self.project, key) {
                Ok(Some(val)) => {
                    row.loaded = true;
                    input.update(cx, |i, cx| {
                        i.set_secret(false);
                        i.set_text(val, cx);
                    });
                }
                Ok(None) => {
                    input.update(cx, |i, _| i.set_secret(false));
                }
                Err(err) => {
                    self.error = Some(err);
                    row.revealed = false;
                }
            }
        } else {
            input.update(cx, |i, _| i.set_secret(!revealed));
        }
        cx.notify();
    }

    fn update_secret(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(value) = self
            .secret_rows
            .iter()
            .find(|r| r.key == key)
            .map(|r| r.value_input.read(cx).content.to_string())
        else {
            return;
        };
        if value.is_empty() {
            self.error = Some(tr("Enter a new secret value to update.").to_owned());
            self.status = None;
            cx.notify();
            return;
        }
        if let Err(err) = set_secret(&self.project, key, &value) {
            self.error = Some(err);
            self.status = None;
            cx.notify();
            return;
        }
        let _ = self.config.upsert_secret_meta(key.to_owned(), "project");
        self.error = None;
        self.status = Some(tr_fmt(
            "Updated secret {key} in OS keyring.",
            &[("key", &key)],
        ));
        self.emit_changed(cx);
    }

    fn remove_secret(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Err(err) = delete_secret(&self.project, key) {
            self.error = Some(err);
            self.status = None;
            cx.notify();
            return;
        }
        self.config.remove_secret_meta(key);
        self.secret_rows.retain(|r| r.key != key);
        self.error = None;
        self.status = Some(tr_fmt("Removed {key}.", &[("key", &key)]));
        self.emit_changed(cx);
    }

    pub(crate) fn import_dotenv(&mut self, force_all_secrets: bool, cx: &mut Context<Self>) {
        let raw = self.dotenv_input.read(cx).content.to_string();
        let parsed = parse_env_block(&raw);
        if parsed.entries.is_empty() && parsed.errors.is_empty() {
            self.error = Some(tr("Paste at least one KEY=VALUE line to import.").to_owned());
            self.status = None;
            cx.notify();
            return;
        }
        let mut imported_vars = 0usize;
        let mut imported_secrets = 0usize;
        let mut errors: Vec<String> = parsed.errors.into_iter().map(|e| e.message).collect();

        for entry in parsed.entries {
            if force_all_secrets || entry.looks_secret {
                match set_secret(&self.project, &entry.key, &entry.value) {
                    Ok(()) => {
                        let _ = self.config.upsert_secret_meta(entry.key.clone(), "project");
                        if !self.secret_rows.iter().any(|r| r.key == entry.key) {
                            let value_input = cx.new(|cx| {
                                let mut field = Input::field(
                                    tr("Secret value"),
                                    tr("Stored in OS keyring (leave blank to keep)"),
                                    content(0.35),
                                    cx,
                                );
                                field.set_secret(true);
                                field
                            });
                            self.secret_rows.push(SecretRow {
                                key: entry.key,
                                value_input,
                                revealed: false,
                                loaded: false,
                            });
                        }
                        imported_secrets += 1;
                    }
                    Err(err) => errors.push(format!("{}: {err}", entry.key)),
                }
            } else {
                let _ = self
                    .config
                    .upsert_var(entry.key.clone(), entry.value.clone());
                if let Some(row) = self.var_rows.iter().find(|r| r.key == entry.key) {
                    let input = row.value_input.clone();
                    input.update(cx, |i, cx| i.set_text(entry.value, cx));
                } else {
                    let value_input = cx.new(|cx| {
                        let mut field = Input::field(tr("Value"), tr("Value"), content(0.35), cx);
                        field.set_text(entry.value, cx);
                        field
                    });
                    self.var_rows.push(VarRow {
                        key: entry.key,
                        value_input,
                    });
                }
                imported_vars += 1;
            }
        }

        if errors.is_empty() {
            self.error = None;
            self.dotenv_input
                .update(cx, |i, cx| i.set_text(String::new(), cx));
        } else {
            self.error = Some(errors.join(" "));
        }
        let vars_s = imported_vars.to_string();
        let secrets_s = imported_secrets.to_string();
        self.status = Some(tr_fmt(
            "Imported {vars} variables and {secrets} secrets.",
            &[("vars", &vars_s), ("secrets", &secrets_s)],
        ));
        self.emit_changed(cx);
    }

    fn check_configuration(&mut self, cx: &mut Context<Self>) {
        let resolved = resolve_project_env(&self.project, &self.config);
        if !resolved.warnings.is_empty() {
            self.error = Some(resolved.warnings.join(" "));
            self.status = None;
        } else if !resolved.missing_secrets.is_empty() {
            let missing = resolved.missing_secrets.join(", ");
            self.error = Some(tr_fmt(
                "Missing keyring values for: {keys}",
                &[("keys", &missing)],
            ));
            self.status = None;
        } else {
            let count = resolved.env.len().to_string();
            self.error = None;
            self.status = Some(tr_fmt(
                "Configuration ready ({count} variables and secrets resolved).",
                &[("count", &count)],
            ));
        }
        cx.notify();
    }

    fn input_box(input: Entity<Input>) -> gpui::Div {
        div()
            .flex_1()
            .min_w_0()
            .h(px(30.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(content(0.1))
            .bg(content(0.04))
            .child(input)
    }
}

impl Render for ProjectEnvDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let remote = is_remote_project(&self.project);
        let vars_count = self.config.vars.len().to_string();
        let secrets_count = self.config.secrets.len().to_string();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(icon("lock", 14.).text_color(content(0.75)))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(content(0.95))
                            .child(tr("Environment & secrets")),
                    ),
            )
            .child(
                div()
                    .id("project-env-close")
                    .role(Role::Button)
                    .aria_label(tr("Close"))
                    .size(px(26.))
                    .rounded_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(content(0.55))
                    .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectEnvEvent::Close)))
                    .child(icon("close", 14.)),
            );

        if remote {
            return div()
                .id("project-env-dialog")
                .debug_selector(|| "project-env-dialog".into())
                .track_focus(&self.focus)
                .w_full()
                .p(px(16.))
                .flex()
                .flex_col()
                .gap_3()
                .child(self.bounds.probe())
                .child(header)
                .child(
                    div()
                        .p(px(12.))
                        .rounded_md()
                        .border_1()
                        .border_color(content(0.1))
                        .bg(content(0.04))
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(content(0.9))
                                .child(tr("Only available for local projects")),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(content(0.6))
                                .child(tr("Local OS keyring secrets and worktree hooks are not forwarded to remote hosts.")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .child(button("project-env-remote-close", tr("Close")).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(ProjectEnvEvent::Close)),
                        )),
                );
        }

        let var_rows_ui: Vec<_> = self
            .var_rows
            .iter()
            .enumerate()
            .map(|(ix, row)| {
                let key_save = row.key.clone();
                let key_remove = row.key.clone();
                div()
                    .id(SharedString::from(format!("project-env-var-row-{ix}")))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .w(px(130.))
                            .flex_shrink_0()
                            .truncate()
                            .text_size(px(11.))
                            .font_family("monospace")
                            .text_color(content(0.85))
                            .child(row.key.clone()),
                    )
                    .child(Self::input_box(row.value_input.clone()))
                    .child(
                        button(
                            SharedString::from(format!("project-env-var-save-{ix}")),
                            tr("Save"),
                        )
                        .h(px(28.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_var(&key_save, cx);
                        })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("project-env-var-del-{ix}")))
                            .role(Role::Button)
                            .aria_label(tr("Remove"))
                            .size(px(28.))
                            .rounded_md()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(content(0.55))
                            .hover(|s| {
                                s.bg(content(0.08))
                                    .text_color(gpui::rgb(crate::session_mark::FAILED))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_var(&key_remove, cx);
                            }))
                            .child(icon("trash", 13.)),
                    )
            })
            .collect();

        let secret_rows_ui: Vec<_> = self
            .secret_rows
            .iter()
            .enumerate()
            .map(|(ix, row)| {
                let key_toggle = row.key.clone();
                let key_save = row.key.clone();
                let key_remove = row.key.clone();
                let toggle_label = if row.revealed { tr("Hide") } else { tr("Show") };
                div()
                    .id(SharedString::from(format!("project-env-secret-row-{ix}")))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .w(px(130.))
                            .flex_shrink_0()
                            .truncate()
                            .text_size(px(11.))
                            .font_family("monospace")
                            .text_color(content(0.85))
                            .child(row.key.clone()),
                    )
                    .child(Self::input_box(row.value_input.clone()))
                    .child(
                        button(
                            SharedString::from(format!("project-env-secret-toggle-{ix}")),
                            toggle_label,
                        )
                        .h(px(28.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_secret_visibility(&key_toggle, cx);
                        })),
                    )
                    .child(
                        button(
                            SharedString::from(format!("project-env-secret-save-{ix}")),
                            tr("Update"),
                        )
                        .h(px(28.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_secret(&key_save, cx);
                        })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("project-env-secret-del-{ix}")))
                            .role(Role::Button)
                            .aria_label(tr("Remove"))
                            .size(px(28.))
                            .rounded_md()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(content(0.55))
                            .hover(|s| {
                                s.bg(content(0.08))
                                    .text_color(gpui::rgb(crate::session_mark::FAILED))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_secret(&key_remove, cx);
                            }))
                            .child(icon("trash", 13.)),
                    )
            })
            .collect();

        let new_secret_toggle_label = if self.new_secret_revealed {
            tr("Hide")
        } else {
            tr("Show")
        };

        div()
            .id("project-env-dialog")
            .debug_selector(|| "project-env-dialog".into())
            .track_focus(&self.focus)
            .w_full()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap_3()
            .child(self.bounds.probe())
            .child(header)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(content(0.55))
                            .child(tr_fmt(
                                "{vars} variables · {secrets} encrypted secrets",
                                &[("vars", &vars_count), ("secrets", &secrets_count)],
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                button("project-env-toggle-dotenv", tr("Paste .env"))
                                    .h(px(26.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dotenv_open = !this.dotenv_open;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                button("project-env-check", tr("Check"))
                                    .h(px(26.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.check_configuration(cx);
                                    })),
                            ),
                    ),
            )
            .children(self.error.as_ref().map(|err| {
                let err_color = gpui::rgb(crate::session_mark::FAILED);
                div()
                    .p(px(8.))
                    .rounded_md()
                    .bg(err_color.opacity(0.12))
                    .text_size(px(11.))
                    .text_color(err_color)
                    .child(err.clone())
            }))
            .children(self.status.as_ref().map(|msg| {
                div()
                    .p(px(8.))
                    .rounded_md()
                    .bg(content(0.06))
                    .text_size(px(11.))
                    .text_color(content(0.8))
                    .child(msg.clone())
            }))
            .when(self.dotenv_open, |d| {
                d.child(
                    div()
                        .p(px(10.))
                        .rounded_md()
                        .border_1()
                        .border_color(content(0.1))
                        .bg(content(0.03))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(content(0.75))
                                .child(tr("Import .env block")),
                        )
                        .child(
                            div()
                                .p(px(8.))
                                .rounded_md()
                                .border_1()
                                .border_color(content(0.1))
                                .bg(content(0.04))
                                .child(self.dotenv_input.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap_1p5()
                                .child(
                                    button("project-env-import-auto", tr("Import"))
                                        .h(px(28.))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.import_dotenv(false, cx);
                                        })),
                                )
                                .child(
                                    button(
                                        "project-env-import-secrets",
                                        tr("Import all as secrets"),
                                    )
                                    .h(px(28.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.import_dotenv(true, cx);
                                    })),
                                ),
                        ),
                )
            })
            // Plain environment variables section
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(content(0.85))
                            .child(tr("Environment variables")),
                    )
                    .children(var_rows_ui)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(Self::input_box(self.new_var_key.clone()))
                            .child(Self::input_box(self.new_var_value.clone()))
                            .child(
                                button("project-env-add-var", tr("Add"))
                                    .h(px(30.))
                                    .on_click(cx.listener(|this, _, _, cx| this.add_var(cx))),
                            ),
                    ),
            )
            // Encrypted secrets section
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(content(0.85))
                            .child(tr("Encrypted secrets (OS keyring)")),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(content(0.5))
                            .child(tr("Values are stored in your system keyring and injected in memory without writing .env files.")),
                    )
                    .children(secret_rows_ui)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(Self::input_box(self.new_secret_key.clone()))
                            .child(Self::input_box(self.new_secret_value.clone()))
                            .child(
                                button("project-env-new-secret-toggle", new_secret_toggle_label)
                                    .h(px(30.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.new_secret_revealed = !this.new_secret_revealed;
                                        let secret = !this.new_secret_revealed;
                                        this.new_secret_value
                                            .update(cx, |i, _| i.set_secret(secret));
                                        cx.notify();
                                    })),
                            )
                            .child(
                                button("project-env-add-secret", tr("Save secret"))
                                    .h(px(30.))
                                    .on_click(cx.listener(|this, _, _, cx| this.add_secret(cx))),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use natsu_core::project_env::{MemorySecretVault, get_secret, set_secret_vault_for_tests};
    use std::sync::{Arc, Mutex};

    static DIALOG_VAULT_LOCK: Mutex<()> = Mutex::new(());

    #[gpui::test]
    fn dialog_saves_vars_and_secrets_rejects_reserved_and_imports_dotenv(cx: &mut TestAppContext) {
        let _lock = DIALOG_VAULT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let vault = Arc::new(MemorySecretVault::default());
        let prev = set_secret_vault_for_tests(vault);

        let project = "/tmp/natsu-test-project".to_owned();
        let dialog =
            cx.new(|cx| ProjectEnvDialog::new(project.clone(), ProjectEnvConfig::default(), cx));

        // 1. Add plain variable
        dialog.update(cx, |d, cx| {
            d.new_var_key
                .update(cx, |i, cx| i.set_text("DATABASE_URL".into(), cx));
            d.new_var_value.update(cx, |i, cx| {
                i.set_text("postgres://localhost/natsu".into(), cx)
            });
            d.add_var(cx);
        });
        dialog.read_with(cx, |d, _| {
            assert!(d.error().is_none());
            assert!(d.status().is_some());
            assert_eq!(d.config().vars.len(), 1);
            assert_eq!(d.config().vars[0].key, "DATABASE_URL");
        });

        // 2. Reject reserved key NATSU_CONTROL_TOKEN
        dialog.update(cx, |d, cx| {
            d.new_var_key
                .update(cx, |i, cx| i.set_text("NATSU_CONTROL_TOKEN".into(), cx));
            d.new_var_value
                .update(cx, |i, cx| i.set_text("evil".into(), cx));
            d.add_var(cx);
        });
        dialog.read_with(cx, |d, _| {
            assert!(d.error().is_some_and(|e| e.contains("reserved")));
            assert_eq!(d.config().vars.len(), 1);
        });

        // 3. Add encrypted secret (stored in vault, never in serialized config)
        let secret_value = "sk-proj-dialogSecretValue1234567890";
        dialog.update(cx, |d, cx| {
            d.new_secret_key
                .update(cx, |i, cx| i.set_text("OPENAI_API_KEY".into(), cx));
            d.new_secret_value
                .update(cx, |i, cx| i.set_text(secret_value.into(), cx));
            d.add_secret(cx);
        });
        dialog.read_with(cx, |d, _| {
            assert!(d.error().is_none());
            assert_eq!(d.config().secrets.len(), 1);
            let serialized = serde_json::to_string(d.config()).unwrap();
            assert!(!serialized.contains(secret_value));
        });
        assert_eq!(
            get_secret(&project, "OPENAI_API_KEY").unwrap().as_deref(),
            Some(secret_value)
        );

        // 4. Import .env block
        dialog.update(cx, |d, cx| {
            d.dotenv_input.update(cx, |i, cx| {
                i.set_text(
                    "APP_PORT=3000\nSTRIPE_SECRET_KEY=sk_live_abcdef1234567890abcd\nNATSU_APP_TOKEN=nope"
                        .into(),
                    cx,
                );
            });
            d.import_dotenv(false, cx);
        });
        dialog.read_with(cx, |d, _| {
            assert!(
                d.config()
                    .vars
                    .iter()
                    .any(|v| v.key == "APP_PORT" && v.value == "3000")
            );
            assert!(
                d.config()
                    .secrets
                    .iter()
                    .any(|s| s.key == "STRIPE_SECRET_KEY")
            );
            assert!(d.error().is_some_and(|e| e.contains("NATSU_APP_TOKEN")));
        });
        assert_eq!(
            get_secret(&project, "STRIPE_SECRET_KEY")
                .unwrap()
                .as_deref(),
            Some("sk_live_abcdef1234567890abcd")
        );

        let _ = set_secret_vault_for_tests(prev);
    }
}
