use super::*;
use crate::settings::widgets::secondary_button;
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

#[derive(Default)]
pub(super) struct Panel {
    fields: Option<(String, Entity<Input>, Entity<Input>)>,
    message: Option<&'static str>,
    transfer: Option<Arc<Transfer>>,
}
#[derive(Default)]
struct Transfer {
    cancel: AtomicBool,
    percent: AtomicUsize,
}

impl Transfer {
    fn install(&self, archive: Option<PathBuf>) -> Option<()> {
        let (python, model) = crate::dictation::paths()?;
        let mut cmd = Command::new(&python);
        cmd.current_dir(python.parent()?)
            .args([
                "-I",
                "-u",
                "-c",
                include_str!("../../../../scripts/voice/model.py"),
            ])
            .arg(model)
            .arg("--interactive")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(path) = archive {
            cmd.arg("--archive").arg(path);
        } else {
            cmd.arg("--download");
        }
        natsu_core::process::isolate(&mut cmd);
        let mut child = natsu_core::process::spawn_outside_worktrees(&mut cmd).ok()?;
        let mut input = child.stdin.take()?;
        for line in BufReader::new(child.stdout.take()?)
            .lines()
            .map_while(Result::ok)
        {
            let Ok(total) = line.parse::<usize>() else {
                break;
            };
            self.percent
                .store(total * 100 / 134369642, Ordering::Relaxed);
            if self.cancel.load(Ordering::Relaxed) || input.write_all(b"next\n").is_err() {
                break;
            }
        }
        drop(input);
        child.wait().ok()?.success().then_some(())
    }
}

impl SettingsView {
    fn save_dictionary(&mut self, cx: &mut Context<Self>) {
        let Some((cwd, global, project)) = &self.voice_settings.fields else {
            return;
        };
        let cwd = cwd.clone();
        let global = global.read(cx).content.to_string();
        let project = project.read(cx).content.to_string();
        if !crate::dictation::valid(&global) || !crate::dictation::valid(&project) {
            self.voice_settings.message = Some(tr(
                "Invalid vocabulary. Use one replacement per line, up to 32 KB.",
            ));
        } else {
            self.update(cx, |p| {
                p.dictation.global = global;
                if project.trim().is_empty() {
                    p.dictation.projects.remove(&cwd);
                } else if !cwd.is_empty() {
                    p.dictation.projects.insert(cwd, project);
                }
            });
            self.voice_settings.message = Some(tr("Saved"));
        }
        cx.notify();
    }

    fn install_voice(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.voice_settings.transfer.is_some() {
            return;
        }
        let transfer = Arc::new(Transfer::default());
        self.voice_settings.transfer = Some(transfer.clone());
        self.voice_settings.message = None;
        let work = cx
            .background_executor()
            .spawn(async move { transfer.install(path) });
        cx.spawn(async move |this, cx| {
            let installed = work.await.is_some();
            let _ = this.update(cx, |this, cx| {
                let cancelled = this.voice_settings.transfer.take()
                    .is_some_and(|t| t.cancel.load(Ordering::Relaxed));
                let message = if installed {
                    tr("Speech model installed.")
                } else if cancelled {
                    tr("Cancelled")
                } else {
                    tr("Installation failed. Check the network, archive checksum and destination folder.")
                };
                this.voice_settings.message = Some(message);
                cx.notify();
            });
        }).detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                if !this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.voice_settings.transfer.is_some()
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn dictation_group(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let cwd = self.ctx.cwd.clone();
        let dict = &self.prefs.dictation;
        if self
            .voice_settings
            .fields
            .as_ref()
            .is_none_or(|(old, _, _)| old != &cwd)
        {
            let mut field = |label: &str, text: &str| {
                cx.new(|cx| {
                    let mut i = Input::multiline_field(label, "SQLite = s q light | sql lite", cx);
                    i.set_text(text.into(), cx);
                    i
                })
            };
            self.voice_settings.fields = Some((
                cwd.clone(),
                field(tr("Global vocabulary"), &dict.global),
                field(
                    tr("Project vocabulary"),
                    dict.projects.get(&cwd).map_or("", String::as_str),
                ),
            ));
        }
        let (_, global, project) = self.voice_settings.fields.as_ref().unwrap();
        let mut actions = vec![];
        let status = if !crate::dictation::available() {
            actions.push(secondary_button("voice-guide",tr("Setup guide"),false,false)
                .on_click(|_,_,cx|cx.open_url("https://github.com/ChenRuoT/natsu/blob/main/docs/native/voice-prototype.md")).into_any_element());
            tr("Install the Windows speech runtime first. See the voice setup guide.").to_string()
        } else if let Some(t) = &self.voice_settings.transfer {
            actions.push(
                secondary_button("voice-cancel-install", tr("Cancel"), false, false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(t) = &this.voice_settings.transfer {
                            t.cancel.store(true, Ordering::Relaxed);
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
            format!(
                "{} {}%",
                tr("Downloading and verifying"),
                t.percent.load(Ordering::Relaxed)
            )
        } else if crate::dictation::paths().is_some_and(|(_, m)| m.join("tokens.txt").is_file()) {
            tr("Installed locally. Chinese and English are detected automatically.").into()
        } else {
            actions.push(
                secondary_button("voice-download", tr("Download from GitHub"), false, false)
                    .on_click(cx.listener(|this, _, _, cx| this.install_voice(None, cx)))
                    .into_any_element(),
            );
            actions.push(
                secondary_button("voice-import", tr("Import archive"), false, false)
                    .on_click(cx.listener(|_, _, _, cx| {
                        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
                            files: true,
                            directories: false,
                            multiple: false,
                            prompt: Some(tr("Import archive").into()),
                        });
                        cx.spawn(async move |this, cx| {
                            if let Ok(Ok(Some(paths))) = paths.await
                                && let Some(path) = paths.into_iter().next()
                            {
                                let _ =
                                    this.update(cx, |this, cx| this.install_voice(Some(path), cx));
                            }
                        })
                        .detach();
                    }))
                    .into_any_element(),
            );
            tr("X-ASR · 134 MB · k2-fsa/sherpa-onnx · SHA-256 verified").into()
        };
        let mut rows = vec![self.row(None, true, tr("Speech model"), Some(status.into()), actions)];
        let hint = tr(
            "Restore identifier casing from project names, the current branch, top-level files and package.json.",
        );
        rows.push(self.row(
            None,
            false,
            tr("Use local project terms"),
            Some(hint.into()),
            vec![self.toggle(
                "voice-discover",
                tr("Use local project terms"),
                dict.extract,
                false,
                cx,
                |this, on, cx| this.update(cx, |p| p.dictation.extract = on),
            )],
        ));
        let editor = |title: String, input: Entity<Input>| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .child(title)
                .child(input)
                .into_any_element()
        };
        rows.push(editor(tr("Global vocabulary").into(), global.clone()));
        if !cwd.is_empty() {
            rows.push(editor(
                format!("{} · {}", tr("Project vocabulary"), cwd),
                project.clone(),
            ));
        }
        let defaults = secondary_button("voice-defaults", tr("Restore defaults"), false, false)
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some((_, field, _)) = &this.voice_settings.fields {
                    field.update(cx, |i, cx| {
                        i.set_text(crate::dictation::DEFAULTS.into(), cx)
                    });
                }
            }))
            .into_any_element();
        let save = secondary_button("voice-save", tr("Save"), false, false)
            .on_click(cx.listener(|this, _, _, cx| {
                this.save_dictionary(cx);
            }))
            .into_any_element();
        rows.push(self.row(
            None,
            false,
            tr("Vocabulary"),
            self.voice_settings.message.map(Into::into),
            vec![defaults, save],
        ));
        let description = tr(
            "Audio stays on this computer. Enter one rule per line, e.g. SQLite = sql lite | s q light. Prefix with # to disable. Project rules override global rules.",
        );
        self.group(
            None,
            false,
            tr("Local dictation"),
            Some(description.into()),
            None,
            rows,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[gpui::test]
    fn project_rules_save_and_round_trip(cx: &mut gpui::TestAppContext) {
        let view = cx.new(|cx| {
            SettingsView::new(
                Section::Chat,
                Preferences::default(),
                SettingsContext {
                    cwd: "alpha".into(),
                    ..Default::default()
                },
                cx,
            )
        });
        view.update(cx, |view, cx| {
            let _ = view.dictation_group(cx);
            let (_, global, local) = view.voice_settings.fields.as_ref().unwrap();
            global.update(cx, |i, cx| i.set_text("Global = alias".into(), cx));
            local.update(cx, |i, cx| i.set_text("Alpha = alias".into(), cx));
            view.save_dictionary(cx);
            let json = serde_json::to_string(&view.prefs).unwrap();
            let prefs: Preferences = serde_json::from_str(&json).unwrap();
            assert_eq!(prefs.dictation.apply("alpha", "alias", &[]), "Alpha");
            assert_eq!(prefs.dictation.apply("beta", "alias", &[]), "Global");
            view.ctx.cwd = "beta".into();
            let _ = view.dictation_group(cx);
            assert!(
                view.voice_settings
                    .fields
                    .as_ref()
                    .unwrap()
                    .2
                    .read(cx)
                    .content
                    .is_empty()
            );
        });
    }
}
