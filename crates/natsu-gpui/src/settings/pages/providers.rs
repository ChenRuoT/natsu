use crate::{
    settings::{
        ModelChoice, SettingsView,
        widgets::{note, secondary_button},
    },
    theme::*,
};
use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::provider::Kind;
impl SettingsView {
    pub(super) fn providers_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = self.prefs.clone();
        let accounts = if let Some(center) = crate::accounts::get(cx) {
            center.update(cx, |center, cx| {
                center.mask_emails = p.mask_emails;
                center.show_remaining = p.show_remaining_usage;
                for kind in natsu_core::accounts::PROVIDERS {
                    center.load_provider(kind, false, cx);
                }
                center.settings_rows(cx)
            })
        } else {
            vec![note(tr("Provider accounts load with the workspace."))]
        };
        let usage = vec![
            self.row(
                Some("show-remaining-usage"),
                true,
                tr("Show remaining usage"),
                Some(tr("Show remaining capacity in usage meters.").into()),
                vec![self.toggle(
                    "show-remaining-usage",
                    tr("Show remaining usage"),
                    p.show_remaining_usage,
                    false,
                    cx,
                    |this, on, cx| this.update(cx, |p| p.show_remaining_usage = on),
                )],
            ),
            self.row(
                Some("mask-emails"),
                false,
                tr("Mask account emails"),
                Some(tr("Hide email addresses until clicked.").into()),
                vec![self.toggle(
                    "mask-emails",
                    tr("Mask account emails"),
                    p.mask_emails,
                    false,
                    cx,
                    |this, on, cx| this.update(cx, |p| p.mask_emails = on),
                )],
            ),
        ];
        let mut options = vec![(
            "global".into(),
            SharedString::from(tr("Global")),
            Some(icon("globe", 14.).into_any_element()),
        )];
        options.extend(self.ctx.projects.iter().map(|(path, label)| {
            (
                path.clone(),
                SharedString::from(label.clone()),
                Some(icon("folder", 14.).into_any_element()),
            )
        }));
        let scope = self.provider_scope.clone();
        let action = self.select(
            "provider-scope",
            "Provider defaults scope",
            &scope,
            options,
            None,
            cx,
            |this, value, cx| {
                this.provider_scope = value;
                cx.notify();
            },
        );
        let binaries = self.discovery.binaries.clone();
        let mut clis = Vec::new();
        for (index, kind) in Kind::ALL.into_iter().enumerate() {
            let installed = binaries
                .iter()
                .find(|(k, _)| *k == kind)
                .and_then(|(_, p)| p.as_ref());
            let project = if scope == "global" {
                None
            } else {
                p.project_providers.get(&scope)
            };
            let selected = project
                .and_then(|p| p.provider.as_deref())
                .or(p.default_provider.as_deref())
                == Some(kind.id());
            let globally_hidden = p.hidden_providers.iter().any(|id| id == kind.id());
            let locked = scope != "global" && globally_hidden;
            let visible = !globally_hidden
                && !project.is_some_and(|p| p.hidden.iter().any(|id| id == kind.id()));
            let models = self
                .ctx
                .catalogs
                .get(kind.id())
                .cloned()
                .unwrap_or_default();
            let selected_model = project
                .and_then(|p| p.models.get(kind.id()))
                .or(p.default_models.get(kind.id()))
                .cloned()
                .or_else(|| models.first().map(|m| m.0.clone()));
            let label = div()
                .flex()
                .items_center()
                .gap_2()
                .child(provider_icon(kind.id(), 16.))
                .child(kind.label())
                .child({
                    let slot = self
                        .binary_anchors
                        .borrow_mut()
                        .entry(kind)
                        .or_default()
                        .clone();
                    secondary_button(
                        SharedString::from(format!("binary-{}", kind.id())),
                        tr_fmt(
                            "Show {provider} CLI details",
                            &[("provider", &kind.label())],
                        ),
                        false,
                        false,
                    )
                    .relative()
                    .size_6()
                    .p_0()
                    .justify_center()
                    .child(slot.probe())
                    .child(icon("folder-open", 14.))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_management(
                            super::super::management::Target::Cli(kind),
                            window,
                            cx,
                        )
                    }))
                })
                .child(
                    div()
                        .rounded_full()
                        .bg(content(0.1))
                        .px(px(6.))
                        .py(px(2.))
                        .text_size(px(10.))
                        .text_color(content(0.6))
                        .child(if installed.is_some() {
                            tr("INSTALLED")
                        } else {
                            tr("NOT INSTALLED")
                        }),
                );
            let mut controls = Vec::new();
            // A missing CLI offers its installer instead, unless it is the default.
            if installed.is_some() || selected {
                controls.push(
                    secondary_button(
                        SharedString::from(format!("default-provider-{}", kind.id())),
                        if selected {
                            tr("Default")
                        } else {
                            tr("Use by default")
                        },
                        false,
                        selected || selected_model.is_none() || installed.is_none(),
                    )
                    .child(if selected {
                        tr("Default")
                    } else {
                        tr("Use by default")
                    })
                    .when(
                        !selected && selected_model.is_some() && installed.is_some(),
                        |d| {
                            d.on_click(cx.listener(move |this, _, _, cx| {
                                let scope = this.provider_scope.clone();
                                this.update(cx, |p| {
                                    if scope == "global" {
                                        p.default_provider = Some(kind.id().into());
                                    } else {
                                        p.project_providers.entry(scope).or_default().provider =
                                            Some(kind.id().into());
                                    }
                                })
                            }))
                        },
                    )
                    .into_any_element(),
                );
            }
            if installed.is_none() {
                controls.extend(crate::agent_install::actions(kind, "providers"));
            }
            if let Some(model) = &selected_model {
                controls.insert(
                    0,
                    self.select(
                        kind.id(),
                        kind.label(),
                        model,
                        models
                            .iter()
                            .map(|(id, name)| (id.clone(), SharedString::from(name.clone()), None))
                            .collect(),
                        None,
                        cx,
                        move |this, model, cx| {
                            let scope = this.provider_scope.clone();
                            this.update(cx, |p| {
                                if scope == "global" {
                                    p.default_models.insert(kind.id().into(), model);
                                } else {
                                    p.project_providers
                                        .entry(scope)
                                        .or_default()
                                        .models
                                        .insert(kind.id().into(), model);
                                }
                            });
                        },
                    ),
                );
            }
            if installed.is_some() {
                controls.push(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(content(0.5))
                                .child(if locked {
                                    tr("Hidden globally")
                                } else {
                                    tr("Show in picker")
                                }),
                        )
                        .child(self.toggle(
                            kind.id(),
                            tr("Show provider in the model picker"),
                            visible,
                            locked,
                            cx,
                            move |this, on, cx| {
                                let scope = this.provider_scope.clone();
                                this.update(cx, |p| {
                                    let hidden = if scope == "global" {
                                        &mut p.hidden_providers
                                    } else {
                                        &mut p.project_providers.entry(scope).or_default().hidden
                                    };
                                    hidden.retain(|id| id != kind.id());
                                    if !on {
                                        hidden.push(kind.id().into());
                                    }
                                })
                            },
                        ))
                        .into_any_element(),
                );
            }
            let description = installed
                .map(|_| {
                    let text = if models.len() == 1 {
                        tr_fmt("{count} model available.", &[("count", &models.len())])
                    } else {
                        tr_fmt("{count} models available.", &[("count", &models.len())])
                    };
                    SharedString::from(text)
                })
                .unwrap_or_else(|| crate::agent_install::description(kind));
            clis.push(self.row(None, index == 0, label, Some(description), controls));
        }
        if self.discovery_loading {
            clis.insert(0, note(tr("Checking installed CLIs…")));
        }
        // Any installed harness that can write one-off text, with the models
        // its sessions have listed; the harness default when none are loaded.
        let mut background = vec![(
            "auto".to_owned(),
            SharedString::from(tr("Automatic")),
            None::<AnyElement>,
        )];
        for kind in Kind::ALL {
            let installed = binaries.iter().any(|(k, p)| *k == kind && p.is_some());
            if !installed || !natsu_core::session_title::supports(kind) {
                continue;
            }
            match self.ctx.catalogs.get(kind.id()).filter(|m| !m.is_empty()) {
                Some(models) => background.extend(models.iter().map(|(id, name)| {
                    (
                        format!("{}:{id}", kind.id()),
                        SharedString::from(format!("{} · {name}", kind.label())),
                        Some(provider_icon(kind.id(), 14.).into_any_element()),
                    )
                })),
                None => background.push((
                    format!("{}:", kind.id()),
                    SharedString::from(tr_fmt(
                        "{provider} · Default model",
                        &[("provider", &kind.label())],
                    )),
                    Some(provider_icon(kind.id(), 14.).into_any_element()),
                )),
            }
        }
        let background_value = p
            .background_model
            .as_ref()
            .map(|c| format!("{}:{}", c.provider, c.model.as_deref().unwrap_or_default()))
            .unwrap_or_else(|| "auto".into());
        if !background.iter().any(|(v, _, _)| *v == background_value) {
            // A saved pick whose catalog is not loaded keeps its own label.
            let choice = p.background_model.clone().unwrap_or(ModelChoice {
                provider: String::new(),
                model: None,
            });
            background.push((
                background_value.clone(),
                SharedString::from(format!(
                    "{} · {}",
                    Kind::from_id(&choice.provider).label(),
                    choice.model.as_deref().unwrap_or(tr("Default model"))
                )),
                Some(provider_icon(&choice.provider, 14.).into_any_element()),
            ));
        }
        let background = vec![self.row(
            Some("background-model"),
            true,
            tr("Background model"),
            Some(tr("Writes session titles, worktree branch names, commit messages and pull requests. Automatic uses each session's provider and its quick model.").into()),
            vec![self.select(
                "background-model",
                "Background model",
                &background_value,
                background,
                Some(240.),
                cx,
                |this, value, cx| {
                    this.update(cx, |p| {
                        p.background_model = value.split_once(':').map(|(provider, model)| {
                            ModelChoice {
                                provider: provider.into(),
                                model: (!model.is_empty()).then(|| model.into()),
                            }
                        });
                    })
                },
            )],
        )];
        let advanced=vec![
            self.row(Some("idle-agents"),true,tr("Keep idle agents ready"),Some(tr("Keep up to this many idle agents running for faster follow-ups. Uses additional memory.").into()),vec![self.segmented("idle-agents",tr("Keep idle agents ready"),&p.idle_agents.to_string(),&[("0",tr("None")),("1","1"),("2","2"),("3","3"),("5","5")],cx,|this,value,cx|if let Ok(value)=value.parse(){this.update(cx,|p|p.idle_agents=value)})]),
            self.row(Some("claude-hooks"),false,tr("Claude Code hooks"),Some(tr("Run your configured Claude Code hooks. Changes apply on the next turn.").into()),vec![self.toggle("claude-hooks",tr("Claude Code hooks"),p.claude_hooks,false,cx,|this,on,cx|this.update(cx,|p|p.claude_hooks=on))]),
            self.row(Some("claude-entrypoint"),false,tr("Identify as Natsu to Claude (experimental)"),Some(tr("Report Natsu as the client instead of the default sdk-cli, which community tests show uses the 5-hour limit up to ~2x faster. Anthropic hasn't confirmed this or whether relabeling is allowed. Applies to new sessions.").into()),vec![self.toggle("claude-entrypoint",tr("Identify as Natsu to Claude"),p.claude_entrypoint,false,cx,|this,on,cx|this.update(cx,|p|p.claude_entrypoint=on))])];
        vec![
            self.group(
                Some("provider-accounts"),
                true,
                tr("Accounts"),
                Some(tr("Manage sign-ins and choose accounts for each project.").into()),
                Some(self.refresh_button("refresh-provider-accounts", tr("Refresh"), cx)),
                accounts,
            ),
            self.group(None, false, tr("Usage and privacy"), None, None, usage),
            self.group(
                Some("agent-clis"),
                false,
                tr("Agent CLIs"),
                Some(
                    tr("Choose available agents and default models for new conversations.").into(),
                ),
                Some(action),
                clis,
            ),
            self.group(
                None,
                false,
                tr("Background tasks"),
                Some(tr("Small jobs Natsu runs with a model on your behalf.").into()),
                None,
                background,
            ),
            self.failover_group(cx),
            self.swarm_preferences_group(cx),
            self.group(None, false, tr("Advanced"), None, None, advanced),
        ]
    }

    /// Automatic two-tier failover: same-provider healthy account migration
    /// followed by an ordered cross-model fallback chain.
    fn failover_group(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.prefs.clone();
        let binaries = self.discovery.binaries.clone();
        let mut add_options = vec![(
            String::new(),
            SharedString::from(tr("Add fallback model…")),
            None::<AnyElement>,
        )];
        for kind in Kind::ALL {
            let installed = binaries
                .iter()
                .any(|(k, path)| *k == kind && path.is_some());
            if !installed {
                continue;
            }
            match self.ctx.catalogs.get(kind.id()).filter(|m| !m.is_empty()) {
                Some(models) => add_options.extend(models.iter().map(|(id, name)| {
                    (
                        format!("{}:{id}", kind.id()),
                        SharedString::from(format!("{} · {name}", kind.label())),
                        Some(provider_icon(kind.id(), 14.).into_any_element()),
                    )
                })),
                None => add_options.push((
                    format!("{}:", kind.id()),
                    SharedString::from(tr_fmt(
                        "{provider} · Default model",
                        &[("provider", &kind.label())],
                    )),
                    Some(provider_icon(kind.id(), 14.).into_any_element()),
                )),
            }
        }

        let mut rows = vec![
            self.row(
                Some("auto-failover-account"),
                true,
                tr("Auto-switch accounts on usage limit"),
                Some(
                    tr("Automatically migrate to another healthy account of the same provider (>20% remaining) when a turn hits a usage limit.")
                        .into(),
                ),
                vec![self.toggle(
                    "auto-failover-account",
                    tr("Auto-switch accounts on usage limit"),
                    p.auto_failover_account,
                    false,
                    cx,
                    |this, on, cx| this.update(cx, |p| p.auto_failover_account = on),
                )],
            ),
            self.row(
                Some("auto-failover-models"),
                false,
                tr("Cross-model fallback chain"),
                Some(
                    tr("Automatically hand off to the next healthy fallback model when no same-provider account is available or the provider fails. Keeps your primary model for future turns.")
                        .into(),
                ),
                vec![self.toggle(
                    "auto-failover-models",
                    tr("Cross-model fallback chain"),
                    p.auto_failover_models,
                    false,
                    cx,
                    |this, on, cx| this.update(cx, |p| p.auto_failover_models = on),
                )],
            ),
        ];

        let total = p.fallback_models.len();
        for (index, choice) in p.fallback_models.iter().enumerate() {
            let kind = Kind::from_id(&choice.provider);
            let model_text = choice
                .model
                .as_deref()
                .map(|id| {
                    self.ctx
                        .catalogs
                        .get(kind.id())
                        .and_then(|models| models.iter().find(|(mid, _)| mid == id))
                        .map(|(_, name)| name.clone())
                        .unwrap_or_else(|| id.to_owned())
                })
                .unwrap_or_else(|| tr("Default model").to_owned());
            let label = div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(content(0.45))
                        .child(format!("{}.", index + 1)),
                )
                .child(provider_icon(kind.id(), 14.))
                .child(format!("{} · {model_text}", kind.label()));
            let mut controls: Vec<AnyElement> = Vec::new();
            if index > 0 {
                controls.push(
                    secondary_button(
                        SharedString::from(format!("fallback-up-{index}")),
                        tr("Move up"),
                        false,
                        false,
                    )
                    .child(tr("Up"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update(cx, |p| {
                            if index > 0 && index < p.fallback_models.len() {
                                p.fallback_models.swap(index - 1, index);
                            }
                        });
                    }))
                    .into_any_element(),
                );
            }
            if index + 1 < total {
                controls.push(
                    secondary_button(
                        SharedString::from(format!("fallback-down-{index}")),
                        tr("Move down"),
                        false,
                        false,
                    )
                    .child(tr("Down"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update(cx, |p| {
                            if index + 1 < p.fallback_models.len() {
                                p.fallback_models.swap(index, index + 1);
                            }
                        });
                    }))
                    .into_any_element(),
                );
            }
            controls.push(
                secondary_button(
                    SharedString::from(format!("fallback-remove-{index}")),
                    tr("Remove fallback model"),
                    false,
                    false,
                )
                .child(tr("Remove"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.update(cx, |p| {
                        if index < p.fallback_models.len() {
                            p.fallback_models.remove(index);
                        }
                    });
                }))
                .into_any_element(),
            );
            rows.push(self.row(None, false, label, None, controls));
        }

        rows.push(self.row(
            Some("fallback-models-add"),
            false,
            tr("Fallback model order"),
            Some(
                tr("Models are tried from top to bottom, skipping any target currently in cooldown.")
                    .into(),
            ),
            vec![self.select(
                "fallback-models-add",
                "Add fallback model",
                "",
                add_options,
                Some(240.),
                cx,
                |this, value, cx| {
                    if let Some((provider, model)) = value.split_once(':') {
                        let choice = ModelChoice {
                            provider: provider.into(),
                            model: (!model.is_empty()).then(|| model.into()),
                        };
                        this.update(cx, |p| {
                            if !p.fallback_models.contains(&choice) {
                                p.fallback_models.push(choice);
                            }
                        });
                    }
                },
            )],
        ));

        self.group(
            Some("automatic-failover"),
            false,
            tr("Automatic failover"),
            Some(
                tr("Recover automatically from quota limits and provider outages with shared cooldown protection.")
                    .into(),
            ),
            None,
            rows,
        )
    }

    /// The desktop's "Swarm preferred models": a model per role and
    /// specialty that the lead weighs when it plans members.
    fn swarm_preferences_group(&mut self, cx: &mut Context<Self>) -> AnyElement {
        use crate::swarm::catalog::{Preferences, desktop_model, same_model};
        use natsu_core::swarm::ModelPreference;
        let saved = Preferences::get(cx);
        let binaries = self.discovery.binaries.clone();
        let mut models: Vec<(String, String, String)> = Vec::new();
        for kind in Kind::ALL {
            if !binaries.iter().any(|(k, p)| *k == kind && p.is_some()) {
                continue;
            }
            for (id, name) in self.ctx.catalogs.get(kind.id()).into_iter().flatten() {
                models.push((
                    kind.id().to_owned(),
                    desktop_model(kind.id(), id),
                    format!("{} · {name}", kind.label()),
                ));
            }
        }
        const KINDS: [(&str, &str, &str); 6] = [
            ("decide", "swarm-model-decide", "Decision"),
            ("investigate", "swarm-model-investigate", "Investigation"),
            ("execute", "swarm-model-execute", "Execution"),
            ("frontend", "swarm-model-frontend", "Frontend coding"),
            ("backend", "swarm-model-backend", "Backend coding"),
            ("text", "swarm-model-text", "Text work"),
        ];
        let mut rows = Vec::new();
        if models.is_empty() {
            rows.push(note(if self.discovery_loading {
                tr("Checking available models…")
            } else {
                tr("No agent CLI was detected. Configure one in Agent CLIs first.")
            }));
        } else if models.len() == 1 {
            rows.push(note(tr(
                "Only one model is available, so every kind of work will use it.",
            )));
        }
        for (index, (kind, id, label)) in KINDS.into_iter().enumerate() {
            let preference = saved.get(kind).cloned();
            let mut options = vec![(
                String::new(),
                SharedString::from(tr("Lead decides")),
                None::<AnyElement>,
            )];
            options.extend(models.iter().map(|(harness, model, name)| {
                (
                    model.clone(),
                    SharedString::from(name.clone()),
                    Some(provider_icon(harness, 14.).into_any_element()),
                )
            }));
            let mut unavailable = false;
            let value = match &preference {
                None => String::new(),
                Some(preference) => match models.iter().find(|(harness, model, _)| {
                    *harness == preference.harness && same_model(harness, model, &preference.model)
                }) {
                    Some((_, model, _)) => model.clone(),
                    None => {
                        // A saved pick whose CLI is missing keeps its own row.
                        unavailable = !self.discovery_loading;
                        options.push((
                            preference.model.clone(),
                            SharedString::from(format!(
                                "{} · {}",
                                Kind::from_id(&preference.harness).label(),
                                preference.model
                            )),
                            Some(provider_icon(&preference.harness, 14.).into_any_element()),
                        ));
                        preference.model.clone()
                    }
                },
            };
            let description = match kind {
                "decide" => tr("Planning, design, review, judging results"),
                "investigate" => tr("Read-only research of code, docs and logs"),
                "execute" => tr("Default for members that write files"),
                "frontend" => tr("UI, components, styling and interactions"),
                "backend" => tr("Business logic, APIs, data and systems code"),
                _ => tr("Documentation, copy, translation and prose"),
            };
            let description = if unavailable {
                format!(
                    "{description} {}",
                    tr("Unavailable now; the lead chooses for this kind of work.")
                )
            } else if matches!(kind, "frontend" | "backend" | "text") {
                format!(
                    "{description} {}",
                    tr("Takes precedence over execution when a member's work matches.")
                )
            } else {
                description.to_owned()
            };
            let control = self.select(
                id,
                label,
                &value,
                options,
                Some(240.),
                cx,
                move |this, model, cx| {
                    let preference = model.split_once(':').map(|(harness, _)| ModelPreference {
                        harness: harness.to_owned(),
                        model: model.clone(),
                        model_settings: None,
                    });
                    Preferences::set(kind, preference, cx);
                    cx.notify();
                    let _ = this;
                },
            );
            rows.push(self.row(
                None,
                index == 0 && rows.is_empty(),
                tr(label),
                Some(description.into()),
                vec![control],
            ));
        }
        self.group(
            None,
            false,
            tr("Swarm preferred models"),
            Some(
                tr("Models the lead should prefer when planning members, by kind of work. A guide, not a rule.")
                    .into(),
            ),
            None,
            rows,
        )
    }
}
