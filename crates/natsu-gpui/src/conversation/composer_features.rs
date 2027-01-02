use super::*;
use natsu_core::i18n::{tr, tr_fmt};
use std::path::PathBuf;
pub(crate) struct StartOrchestration(pub natsu_core::orchestration::Plan);
pub(crate) struct StopOrchestration;

pub(crate) struct ProjectSecretSaved {
    pub(crate) project: String,
    pub(crate) key: String,
}

pub(super) struct PendingSecretPaste {
    pub(super) text: String,
    pub(super) detections: Vec<natsu_core::project_env::DetectedSecret>,
    pub(super) error: Option<String>,
}

fn clip_first_line(text: &str, max_utf16: usize) -> String {
    let first_line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let collapsed = first_line.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.encode_utf16().count() <= max_utf16 {
        return collapsed;
    }
    let limit = max_utf16.saturating_sub(1);
    let mut used = 0;
    let mut clipped = String::new();
    for ch in collapsed.chars() {
        used += ch.len_utf16();
        if used > limit {
            break;
        }
        clipped.push(ch);
    }
    clipped.push('…');
    clipped
}

/// Concise single-line error diagnostic (first non-empty line, <= 240 UTF-16 code units)
/// for Mono outbox errors, `pending_row`, and `Role::Alert` announcements.
pub(crate) fn compact_error_summary(text: &str) -> String {
    clip_first_line(text, 240)
}

/// Bounded single-paragraph error preview for `mono-internal-queue-list` cards,
/// dropping multi-line assistant prose while keeping long single-line errors bounded.
pub(crate) fn compact_queue_error(text: &str) -> String {
    clip_first_line(text, 900)
}

impl Conversation {
    pub(crate) fn request_folder(&mut self, cx: &mut Context<Self>) {
        if self.settings.mono.is_none() {
            self.completion
                .update(cx, |completion, cx| completion.dismiss(cx));
            cx.emit(ChooseFolder(self.composer_anchor.clone()));
            cx.notify();
        }
    }
    pub(crate) fn folder_chosen(&mut self, cx: &mut Context<Self>) {
        self.folder_selected = true;
        let text = self.input.read(cx).content.clone();
        if text.trim().eq_ignore_ascii_case("/add-to-folder") {
            self.input
                .update(cx, |input, cx| input.set_text(format!("{text} "), cx));
        }
    }
    pub(crate) fn set_app_environment(
        &mut self,
        environment: std::collections::HashMap<String, String>,
    ) {
        self.app_environment = environment;
    }
    pub(crate) fn enable_mode(&mut self, id: &str, cx: &mut Context<Self>) {
        let enabled = match id {
            "draft" => self.follow_ups.draft_selected,
            "plan" => self.settings.plan,
            "operator" => self.settings.operator,
            "orchestrator" => self.settings.orchestrator,
            "swarm" => self.swarm_selected,
            _ => true,
        };
        if !enabled {
            self.toggle_mode(id, cx);
        }
    }
    pub(crate) fn clear_mode(&mut self, id: &str, cx: &mut Context<Self>) {
        let enabled = match id {
            "draft" => &mut self.follow_ups.draft_selected,
            "plan" => &mut self.settings.plan,
            "operator" => &mut self.settings.operator,
            "orchestrator" => &mut self.settings.orchestrator,
            "swarm" => &mut self.swarm_selected,
            _ => return,
        };
        if *enabled {
            // The input has already been edited. Clearing its old mode must
            // preserve the replacement text and the user's caret position.
            *enabled = false;
            self.save_settings(cx);
            cx.notify();
        }
    }
    pub(super) fn clear_submitted_mode(&mut self, cx: &mut Context<Self>) {
        // The accepted turn or queue item already owns its mode. The empty
        // composer starts a fresh draft, matching Composer.tsx's submit reset.
        self.settings.plan = false;
        self.settings.operator = false;
        self.settings.orchestrator = false;
        self.swarm_selected = false;
        self.input
            .update(cx, |input, cx| input.selected_command(None, cx));
        self.save_settings(cx);
        cx.notify();
    }
    pub(crate) fn toggle_mode(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.is_remote() && matches!(id, "operator" | "orchestrator" | "swarm") {
            self.status = tr("This mode is not available on remote projects.").into();
            cx.notify();
            return;
        }
        if id != "draft" {
            self.follow_ups.draft_selected = false;
        }
        match id {
            "draft" => {
                self.follow_ups.draft_selected = !self.follow_ups.draft_selected;
                // Draft wraps the selected mode. Keep the inline command so
                // restoring or toggling Draft off preserves the original mode.
                let selected = self.follow_ups.draft_selected;
                self.input.update(cx, |input, cx| {
                    let raw = input.content.to_string();
                    let body = natsu_core::composer::consume_command(&raw, "draft").unwrap_or(&raw);
                    input.set_text(
                        if selected {
                            format!("/draft {body}")
                        } else {
                            body.to_owned()
                        },
                        cx,
                    );
                });
                cx.notify();
                return;
            }
            "plan" => {
                self.settings.plan = !self.settings.plan;
                self.settings.orchestrator = false;
                self.settings.operator = false;
                self.swarm_selected = false;
            }
            "operator" => {
                self.settings.operator = !self.settings.operator;
                self.settings.plan = false;
                self.settings.orchestrator = false;
                self.swarm_selected = false;
            }
            "orchestrator" => {
                self.settings.orchestrator = !self.settings.orchestrator;
                self.settings.plan = false;
                self.settings.operator = false;
                self.swarm_selected = false;
            }
            "swarm" => {
                self.swarm_selected = !self.swarm_selected;
                self.settings.plan = false;
                self.settings.operator = false;
                self.settings.orchestrator = false;
            }
            _ => return,
        }
        let selected = if self.follow_ups.draft_selected {
            Some("draft")
        } else if self.swarm_selected {
            Some("swarm")
        } else if self.settings.orchestrator {
            Some("orchestrator")
        } else if self.settings.plan {
            Some("plan")
        } else if self.settings.operator {
            Some("operator")
        } else {
            None
        };
        self.input.update(cx, |input, cx| {
            let content = input.content.to_string();
            let leading = leading_mode(&content);
            if leading != selected {
                let body = leading.map_or(content.as_str(), |mode| {
                    natsu_core::composer::consume_command(&content, mode).unwrap_or(&content)
                });
                let next =
                    selected.map_or_else(|| body.to_owned(), |name| format!("/{name} {body}"));
                input.set_text(next, cx);
            }
        });
        self.save_settings(cx);
        cx.notify();
    }
    pub(super) fn consume_mode_command(
        &mut self,
        mut text: String,
        cx: &mut Context<Self>,
    ) -> String {
        // The `/swarm` text is the mode: removing it from the draft clears it.
        self.swarm_selected = false;
        if let Some(rest) = natsu_core::composer::consume_command(&text, "swarm") {
            if self.is_remote() || self.settings.mono.is_some() {
                self.status = tr("This mode is not available on remote projects.").into();
                return text;
            }
            let rest = rest.to_owned();
            self.swarm_selected = true;
            self.settings.plan = false;
            self.settings.operator = false;
            self.settings.orchestrator = false;
            return rest;
        }
        for mode in ["plan", "operator", "orchestrator"] {
            if let Some(rest) = natsu_core::composer::consume_command(&text, mode) {
                let rest = rest.to_owned();
                self.swarm_selected = false;
                match mode {
                    "plan" => {
                        self.settings.plan = true;
                        self.settings.orchestrator = false;
                        self.settings.operator = false;
                    }
                    "operator" => {
                        self.settings.operator = true;
                        self.settings.plan = false;
                        self.settings.orchestrator = false;
                    }
                    _ => {
                        self.settings.orchestrator = true;
                        self.settings.plan = false;
                        self.settings.operator = false;
                    }
                }
                self.save_settings(cx);
                text = if rest.is_empty() && mode == "operator" {
                    "Explain what you can do in Natsu with the app CLI.".into()
                } else {
                    rest
                };
                break;
            }
        }
        text
    }
    pub(super) fn choose_attachments(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr("Attach files").into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = this.update(cx, |this, cx| this.add_attachments(paths, cx));
            }
        })
        .detach();
    }
    pub(super) fn paste_attachments(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(clipboard) = cx.read_from_clipboard() else {
            return false;
        };
        let paths: Vec<_> = clipboard
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                gpui::ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().to_vec()),
                _ => None,
            })
            .flatten()
            .collect();
        if !paths.is_empty() {
            self.add_attachments(paths, cx);
            return true;
        }
        let images: Vec<_> = clipboard
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                gpui::ClipboardEntry::Image(image) => Some(image.clone()),
                _ => None,
            })
            .collect();
        if images.is_empty() {
            return false;
        }
        if self.attaching {
            return true;
        }
        self.begin_attachment_read(cx);
        let store = self.store.clone();
        let id = self.summary.id;
        let mut all = self.attachments.clone();
        let existing = all.len();
        let work = cx.background_executor().spawn(async move {
            if all.len() + images.len() > natsu_core::composer::MAX_ATTACHMENTS
                || images.iter().map(|i| i.bytes().len() as u64).sum::<u64>()
                    > natsu_core::composer::MAX_EMBED_BYTES
            {
                return Err(tr("Attach up to 20 files totalling 20 MB.").to_owned());
            }
            // Kept with the conversation so deleting it removes them.
            let root = locked(&store)?
                .thread_attachments_dir(id)?
                .unwrap_or_else(|| std::env::temp_dir().join("natsu-attachments"));
            std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
            for image in images {
                let path = root.join(format!(
                    "pasted-{}.{}",
                    natsu_core::mono::new_id(),
                    image.format().extension()
                ));
                std::fs::write(&path, image.bytes()).map_err(|e| e.to_string())?;
                all.push(path);
            }
            natsu_core::composer::validate_attachments(&all)?;
            Ok(all.split_off(existing))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_attachment_read(result, cx);
            });
        })
        .detach();
        cx.notify();
        true
    }
    pub(super) fn intercept_secret_paste(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) else {
            return false;
        };
        self.intercept_secret_text(text, cx)
    }
    pub(super) fn intercept_secret_text(&mut self, text: String, cx: &mut Context<Self>) -> bool {
        let normalized = text.replace("\r\n", "\n");
        let detections = natsu_core::project_env::detect_pasted_secrets(&normalized);
        if detections.is_empty() {
            return false;
        }
        self.pending_secret_paste = Some(PendingSecretPaste {
            text: normalized,
            detections,
            error: None,
        });
        cx.notify();
        true
    }
    pub(super) fn save_pending_secrets_to_project(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending_secret_paste.take() else {
            return;
        };
        let project = self.summary.cwd.clone();
        if natsu_core::project_env::is_remote_project(&project) {
            self.pending_secret_paste = Some(PendingSecretPaste {
                error: Some(tr("Only available for local projects").to_owned()),
                ..pending
            });
            cx.notify();
            return;
        }
        let mut saved_keys = Vec::new();
        for detection in &pending.detections {
            if let Err(err) = natsu_core::project_env::set_secret(
                &project,
                &detection.suggested_key,
                &detection.raw_value,
            ) {
                self.pending_secret_paste = Some(PendingSecretPaste {
                    error: Some(err),
                    ..pending
                });
                cx.notify();
                return;
            }
            if !saved_keys.contains(&detection.suggested_key) {
                saved_keys.push(detection.suggested_key.clone());
            }
        }
        for key in saved_keys {
            cx.emit(ProjectSecretSaved {
                project: project.clone(),
                key,
            });
        }
        let sanitized = natsu_core::project_env::replace_with_key_references(
            &pending.text,
            &pending.detections,
        );
        self.input
            .update(cx, |input, cx| input.insert_text(&sanitized, window, cx));
        cx.notify();
    }
    pub(super) fn convert_pending_secrets_to_temp_ref(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending_secret_paste.take() else {
            return;
        };
        let root = locked(&self.store)
            .ok()
            .and_then(|s| s.thread_attachments_dir(self.summary.id).ok().flatten())
            .unwrap_or_else(|| std::env::temp_dir().join("natsu-attachments"));
        match natsu_core::project_env::write_temp_secret_file(&root, &pending.text) {
            Ok(path) => {
                let reference = format!(
                    "[Secret reference (expires in 24h): {}]",
                    path.to_string_lossy()
                );
                self.input
                    .update(cx, |input, cx| input.insert_text(&reference, window, cx));
            }
            Err(err) => {
                self.pending_secret_paste = Some(PendingSecretPaste {
                    error: Some(err),
                    ..pending
                });
            }
        }
        cx.notify();
    }
    pub(super) fn paste_pending_secrets_as_is(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending_secret_paste.take() else {
            return;
        };
        self.input
            .update(cx, |input, cx| input.insert_text(&pending.text, window, cx));
        cx.notify();
    }
    pub(super) fn dismiss_pending_secret_paste(&mut self, cx: &mut Context<Self>) {
        self.pending_secret_paste = None;
        cx.notify();
    }
    pub(super) fn secret_paste_bar(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let pending = self.pending_secret_paste.as_ref()?;
        let remote = natsu_core::project_env::is_remote_project(&self.summary.cwd);
        let summary = if pending.detections.len() == 1 {
            let first = &pending.detections[0];
            tr_fmt("Secret detected ({key})", &[("key", &first.suggested_key)])
        } else {
            let count = pending.detections.len().to_string();
            tr_fmt("{count} secrets detected", &[("count", &count)])
        };
        let action_btn = |id: &'static str, label: &'static str, disabled: bool| {
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(label)
                .h(px(24.))
                .px(px(8.))
                .rounded_md()
                .border_1()
                .border_color(content(0.14))
                .bg(content(0.06))
                .flex()
                .items_center()
                .text_size(px(11.))
                .text_color(if disabled {
                    content(0.35)
                } else {
                    content(0.88)
                })
                .when(!disabled, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(content(0.14)).text_color(content(1.)))
                })
                .child(label)
        };
        Some(
            div()
                .id("composer-secret-paste-guard")
                .debug_selector(|| "composer-secret-paste-guard".into())
                .mx_2()
                .mt_2()
                .p(px(8.))
                .rounded_md()
                .border_1()
                .border_color(gpui::rgb(0xf59e0b).opacity(0.45))
                .bg(gpui::rgb(0xf59e0b).opacity(0.1))
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(icon("lock", 13.).text_color(gpui::rgb(0xf59e0b)))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(content(0.92))
                                        .child(summary),
                                ),
                        )
                        .child(
                            div()
                                .id("composer-secret-dismiss")
                                .role(gpui::Role::Button)
                                .aria_label(tr("Dismiss"))
                                .size(px(20.))
                                .rounded_sm()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(content(0.55))
                                .hover(|s| s.bg(content(0.1)).text_color(content(1.)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dismiss_pending_secret_paste(cx);
                                }))
                                .child(icon("close", 12.)),
                        ),
                )
                .children(pending.error.as_ref().map(|err| {
                    div()
                        .text_size(px(11.))
                        .text_color(gpui::rgb(crate::session_mark::FAILED))
                        .child(err.clone())
                }))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child(
                            action_btn(
                                "composer-secret-save-vault",
                                tr("Save to project secrets"),
                                remote,
                            )
                            .when(!remote, |d| {
                                d.on_click(cx.listener(|this, _, window, cx| {
                                    this.save_pending_secrets_to_project(window, cx);
                                }))
                            }),
                        )
                        .child(
                            action_btn(
                                "composer-secret-temp-ref",
                                tr("24h secure reference"),
                                false,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.convert_pending_secrets_to_temp_ref(window, cx);
                                },
                            )),
                        )
                        .child(
                            action_btn("composer-secret-paste-raw", tr("Paste as-is"), false)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.paste_pending_secrets_as_is(window, cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
    pub(crate) fn add_attachments(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for path in paths {
            if !self.attachments.contains(&path) && !self.pending_attachments.contains(&path) {
                self.pending_attachments.push(path);
            }
        }
        // Rapid successive drops must wait for the active read, rather than
        // silently losing the later files (including during an image paste).
        if self.attaching || self.pending_attachments.is_empty() {
            return;
        }
        let incoming = std::mem::take(&mut self.pending_attachments);
        let mut all = self.attachments.clone();
        all.extend(incoming.iter().cloned());
        self.begin_attachment_read(cx);
        let work = cx.background_executor().spawn(async move {
            natsu_core::composer::validate_attachments(&all).map(|_| incoming)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_attachment_read(result, cx);
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn begin_attachment_read(&mut self, cx: &mut Context<Self>) {
        self.attaching = true;
        self.attaching_indicator = false;
        self.attaching_generation = self.attaching_generation.wrapping_add(1);
        let generation = self.attaching_generation;
        self._attaching_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(200))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.attaching && this.attaching_generation == generation {
                    this.attaching_indicator = true;
                    cx.notify();
                }
            });
        }));
    }
    pub(super) fn finish_attachment_read(
        &mut self,
        result: Result<Vec<PathBuf>, String>,
        cx: &mut Context<Self>,
    ) {
        self.attaching = false;
        self.attaching_indicator = false;
        self.attaching_generation = self.attaching_generation.wrapping_add(1);
        self._attaching_timer = None;
        match result {
            Ok(paths) => {
                // Keep removals made while the background validation ran.
                for path in paths {
                    if !self.attachments.contains(&path) {
                        self.attachments.push(path);
                    }
                }
                self.attachment_error = None;
            }
            Err(error) => self.attachment_error = Some(error),
        }
        let pending = std::mem::take(&mut self.pending_attachments);
        self.add_attachments(pending, cx);
        cx.notify();
    }
    /// Directory where exported annotated PNGs for this conversation are stored.
    pub(crate) fn annotation_output_dir(&self) -> PathBuf {
        locked(&self.store)
            .ok()
            .and_then(|s| s.thread_attachments_dir(self.summary.id).ok().flatten())
            .unwrap_or_else(|| std::env::temp_dir().join("natsu-attachments"))
    }
    pub(crate) fn attachments(&self) -> &[PathBuf] {
        &self.attachments
    }
    /// Applies a flattened annotated PNG emitted by `ImageLightbox`, replacing
    /// the originating pending attachment when present or adding a new one, and
    /// appending any formatted region notes to the composer draft.
    pub(crate) fn apply_annotated_image(
        &mut self,
        path: PathBuf,
        replace: Option<PathBuf>,
        notes: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.input.update(cx, |input, cx| {
            let mut tracked = std::mem::take(&mut input.annotation_notes);
            let mut draft = input.content.to_string();
            tracked.append(
                &mut draft,
                &path,
                replace.as_deref(),
                notes.as_deref().unwrap_or_default(),
            );
            if draft != input.content.as_ref() {
                input.set_text(draft, cx);
            }
            input.annotation_notes = tracked;
        });
        // The lightbox checked the result against the attachment limits.
        if let Some(old_path) = replace
            && let Some(pos) = self.attachments.iter().position(|p| p == &old_path)
        {
            self.attachments[pos] = path;
            self.attachment_photos.remove(&old_path);
            self.attachment_error = None;
        } else {
            self.add_attachments(vec![path], cx);
        }
        cx.notify();
    }
    fn remove_attachment(&mut self, ix: usize, cx: &mut Context<Self>) {
        let path = self.attachments.remove(ix);
        self.input.update(cx, |input, cx| {
            let mut tracked = std::mem::take(&mut input.annotation_notes);
            if let Some(next) = tracked.remove(&input.content, &path) {
                input.set_text(next, cx);
            }
            input.annotation_notes = tracked;
        });
        cx.notify();
    }
    /// The composer's top strip: what a running swarm would refuse of this
    /// draft (see [`Self::swarm_send_notice`]), then the attachment chips.
    pub(super) fn attachment_chips(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notice = self.swarm_notice_strip(cx);
        let chips = self.attachment_list(cx);
        match (notice, chips) {
            (Some(notice), Some(chips)) => Some(
                div()
                    .flex()
                    .flex_col()
                    .child(notice)
                    .child(chips)
                    .into_any_element(),
            ),
            (notice, chips) => notice.or(chips),
        }
    }

    fn swarm_notice_strip(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (notice, plan) = self.swarm_send_notice(cx)?;
        Some(
            div()
                .debug_selector(|| "composer-swarm-notice".into())
                .mx_3()
                .mt_3()
                .px_3()
                .py(px(6.))
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .rounded_lg()
                .border_1()
                .border_color(content(0.1))
                .bg(content(0.03))
                .text_size(px(12.))
                .text_color(content(0.75))
                .child(div().flex_1().min_w_0().child(tr(notice)))
                .when(plan, |d| {
                    d.child(
                        div()
                            .id("swarm-notice-plan")
                            .role(Role::Button)
                            .cursor_pointer()
                            .flex_shrink_0()
                            .px_2()
                            .py(px(2.))
                            .rounded_md()
                            .border_1()
                            .border_color(content(0.12))
                            .bg(content(0.04))
                            .text_size(px(11.))
                            .text_color(content(0.85))
                            .hover(|s| s.bg(content(0.09)).text_color(content(1.)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.enable_mode("plan", cx);
                                window.focus(&this.input.focus_handle(cx), cx);
                            }))
                            .child(tr("Plan mode")),
                    )
                })
                .into_any_element(),
        )
    }

    fn attachment_list(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Removed chips release their thumbnail sprites with the entity.
        let attachments = &self.attachments;
        self.attachment_photos
            .retain(|path, _| attachments.contains(path));
        if self.attachments.is_empty() && self.attachment_error.is_none() {
            return None;
        }
        for path in &self.attachments {
            if let Some(mime) = natsu_core::composer::image_mime(path)
                && !self.attachment_photos.contains_key(path)
            {
                let origin = crate::transcript::attachments::Origin::Path(path.clone());
                let photo = cx
                    .new(|cx| crate::transcript::attachments::Photo::new(origin, mime.into(), cx));
                self.attachment_photos.insert(path.clone(), photo);
            }
        }
        Some(
            div()
                .debug_selector(|| "composer-attachments".into())
                .px_3()
                .pt_3()
                .flex()
                .flex_wrap()
                .gap_1p5()
                .children(self.attachments.iter().enumerate().map(|(ix, path)| {
                    let label = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    let photo = self.attachment_photos.get(path).cloned();
                    let image = natsu_core::composer::image_mime(path).is_some();
                    let remove = div()
                        .id(("remove-attachment", ix))
                        .role(Role::Button)
                        .aria_label(tr_fmt("Remove {label}", &[("label", &label)]))
                        .cursor_pointer()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(image, |d| {
                            d.absolute()
                                .top(px(-4.))
                                .right(px(-4.))
                                .size(px(20.))
                                .rounded_full()
                                .bg(content(0.2))
                                .text_color(content(0.7))
                                .hover(|s| s.bg(content(0.3)).text_color(content(1.)))
                        })
                        .when(!image, |d| {
                            d.h(px(26.))
                                .px(px(6.))
                                .rounded_md()
                                .bg(content(0.1))
                                .text_color(content(1.))
                                .hover(|s| s.bg(content(0.15)))
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(icon("close", if image { 12. } else { 10. }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if ix < this.attachments.len() {
                                this.remove_attachment(ix, cx);
                            }
                        }));
                    if image {
                        let preview = crate::image_lightbox::Open {
                            source: crate::image_lightbox::Source::Path(path.clone()),
                            alt: label.clone().into(),
                            origin: crate::image_lightbox::Origin::Composer(path.clone()),
                            target: Some(cx.entity()),
                        };
                        return div()
                            .id(("attachment", ix))
                            .relative()
                            .size(px(36.))
                            .flex_shrink_0()
                            .role(Role::Button)
                            .focusable()
                            .debug_selector(move || format!("composer-image-{ix}"))
                            .aria_label(tr_fmt("Open {label} full screen", &[("label", &label)]))
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                window.dispatch_action(Box::new(preview.clone()), cx);
                            })
                            .children(photo)
                            .child(remove)
                            .into_any_element();
                    }
                    div()
                        .id(("attachment", ix))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(content(0.06))
                        .text_size(px(11.))
                        .child(crate::file_icons::file_type_icon(&label, false, false, 14.))
                        .child(div().max_w(px(190.)).truncate().child(label))
                        .child(remove)
                        .into_any_element()
                }))
                .when_some(self.attachment_error.clone(), |d, error| {
                    d.child(
                        div()
                            .text_size(px(11.))
                            .text_color(tint(AMBER_400, 0.9))
                            .child(error),
                    )
                })
                .into_any_element(),
        )
    }
    pub(super) fn finish_orchestration_plan(&mut self, cx: &mut Context<Self>) {
        if !self.planning_orchestration {
            return;
        }
        self.planning_orchestration = false;
        let rows = self.transcript.read(cx).source_rows();
        let start = rows.iter().rposition(|row| row.role == "user").unwrap_or(0);
        let text: String = rows[start..]
            .iter()
            .filter(|row| row.role == "assistant")
            .map(|row| row.text.as_str())
            .collect();
        match natsu_core::orchestration::parse(&text) {
            Ok(plan) => self.orchestration_plan = Some(plan),
            Err(error) => self.orchestration_error = Some(error),
        }
    }
    pub(crate) fn set_orchestration_progress(
        &mut self,
        progress: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.orchestration_progress = progress;
        if self.needs_history_restore() {
            self.load(cx);
        }
        cx.notify();
    }
    pub(crate) fn external_outcome(&self, cx: &gpui::App) -> (bool, String) {
        let rows = self.transcript.read(cx).source_rows();
        let start = rows
            .iter()
            .rposition(natsu_core::transcript::Row::is_prompt)
            .unwrap_or(0);
        let text = natsu_core::response::prose(&rows[start..]);
        (
            self.status == "Ready",
            natsu_core::response::limit(&format!("{}\n{}", self.status, text), 12_000),
        )
    }
    /// Lightweight turn state ("done", "stopped", or "failed") without formatting
    /// up to 12 KB of transcript prose.
    pub(crate) fn external_status_state(&self, cx: &gpui::App) -> &'static str {
        if self.status == "Ready" {
            "done"
        } else if self.notification_was_cancelled()
            || self.status.starts_with("Stopped")
            || self.transcript.read(cx).turn_stopped()
        {
            "stopped"
        } else {
            "failed"
        }
    }
    /// Concise single-line failure diagnostic for the latest turn, excluding
    /// assistant prose and stopped turns.
    pub(crate) fn external_failure_diagnostic(&self, cx: &gpui::App) -> Option<String> {
        if self.external_status_state(cx) != "failed" {
            return None;
        }
        let transcript = self.transcript.read(cx);
        let raw = transcript
            .turn_error()
            .or(self.turn_error.as_deref())
            .unwrap_or(self.status.as_str());
        let summary = compact_error_summary(raw);
        let summary = if summary.is_empty() {
            compact_error_summary(&self.status)
        } else {
            summary
        };
        Some(summary)
    }
    #[cfg(test)]
    pub(crate) fn set_test_status(&mut self, status: impl Into<String>) {
        self.status = status.into();
    }
    #[cfg(test)]
    pub(crate) fn mark_test_delivered(&mut self, id: String, cx: &mut Context<Self>) {
        self.mono_message_delivered(id, cx);
    }
    pub(crate) fn ready_for_external(&self, cx: &gpui::App) -> bool {
        self.history_ready()
            && !self.editing_last_turn.pending()
            && !self.busy
            && !self.stopping
            && !self.preparing_worktree
            && !self.attaching
            && self.input.read(cx).content.is_empty()
            && self.attachments.is_empty()
    }
    /// Managed runs must wait for history restoration and worktree setup as
    /// well as the provider, including submissions deferred by the editor.
    pub(crate) fn external_submission_pending(&self) -> bool {
        self.busy
            || self.stopping
            || self.preparing_worktree
            || self.attaching
            || self.account_switching
            || self.loading
            || (!self.history_actions.is_empty() && self.history_ready())
            || self.editing_last_turn.pending()
            || self.mono_external_pending()
    }
    /// An evicted history can be restored for a managed run; a user's draft
    /// or an already accepted message must keep ownership of this composer.
    pub(crate) fn available_for_managed_run(&self, cx: &gpui::App) -> bool {
        !self.busy
            && !self.stopping
            && !self.preparing_worktree
            && !self.attaching
            && !self.account_switching
            && !self.editing_last_turn.pending()
            && !self.mono_external_pending()
            && self.input.read(cx).content.is_empty()
            && self.attachments.is_empty()
            && self.follow_ups.state.messages.is_empty()
            && self.follow_ups.state.draft.is_none()
            && !self.settings.worktree_removed
    }
    pub(crate) fn send_coordinator_report(&mut self, prompt: String, cx: &mut Context<Self>) {
        if !self.history_ready() || self.stopping {
            self.defer_history_action(move |this, cx| this.send_coordinator_report(prompt, cx), cx);
            return;
        }
        let internal = self.settings.internal_message;
        self.settings.internal_message = true;
        self.launch_prompt(prompt, cx);
        self.settings.internal_message = internal;
    }
    pub(super) fn orchestration_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.orchestration_plan.is_none()
            && self.orchestration_error.is_none()
            && self.orchestration_progress.is_none()
        {
            return None;
        }
        let mut card = div()
            .id("orchestration-card")
            .mb_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(tint(FUCHSIA_300, 0.2))
            .bg(tint(FUCHSIA_300, 0.04))
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("share", 16.).text_color(tint(FUCHSIA_300, 0.8)))
                    .child(
                        self.orchestration_plan
                            .as_ref()
                            .map(|p| p.title.clone())
                            .unwrap_or_else(|| tr("Orchestrator").into()),
                    ),
            );
        if let Some(plan) = &self.orchestration_plan {
            card = card
                .child(
                    div()
                        .text_color(content(0.6))
                        .child(natsu_core::response::limit(&plan.summary, 600)),
                )
                .child(
                    div()
                        .id("orchestration-tasks")
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .children(plan.tasks.iter().map(|task| {
                            div()
                                .py_1()
                                .child(format!("{} · {}", task.id, task.title))
                                .child(div().text_size(px(10.)).text_color(content(0.4)).child(
                                    format!(
                                        "{}{}",
                                        task.files.join(", "),
                                        if task.depends_on.is_empty() {
                                            String::new()
                                        } else {
                                            format!(" · after {}", task.depends_on.join(", "))
                                        }
                                    ),
                                ))
                        })),
                );
            if self.orchestration_progress.is_none() {
                card = card.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            tool_pill("start-orchestration", tr("Start agents"))
                                .bg(content(0.1))
                                .child(tr("Start agents"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(plan) = this.orchestration_plan.clone() {
                                        cx.emit(StartOrchestration(plan));
                                    }
                                })),
                        )
                        .child(
                            tool_pill("dismiss-orchestration", tr("Dismiss plan"))
                                .child(tr("Dismiss"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.orchestration_plan = None;
                                    cx.notify();
                                })),
                        ),
                );
            }
        }
        if let Some(error) = &self.orchestration_error {
            card = card
                .child(div().text_color(tint(AMBER_400, 0.9)).child(error.clone()))
                .child(
                    tool_pill("dismiss-plan-error", tr("Dismiss"))
                        .child(tr("Dismiss"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.orchestration_error = None;
                            cx.notify();
                        })),
                );
        }
        if let Some(progress) = &self.orchestration_progress {
            card = card
                .child(div().text_color(content(0.6)).child(progress.clone()))
                .child(
                    tool_pill("stop-orchestration", tr("Stop agents"))
                        .child(tr("Stop agents"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(StopOrchestration))),
                );
        }
        Some(card.into_any_element())
    }
}

/// A Swarm request for the shell, which drives the engine.
pub(crate) struct SwarmEvent(pub crate::swarm::SwarmCommand);

/// The Swarm planning turn in flight; a plan gets one corrective turn.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SwarmPlanning {
    pub repaired: bool,
}

/// How the next turn's prompt is wrapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SwarmWrap {
    Plan,
    Repair,
}

/// The composer's leading mode command, `/swarm` included (it has no chip).
fn leading_mode(text: &str) -> Option<&'static str> {
    input::Command::leading(text)
        .map(input::Command::name)
        .or_else(|| natsu_core::composer::consume_command(text, "swarm").map(|_| "swarm"))
}

/// The sidecar key of a lead's plan card, so an unstarted plan survives a
/// restart the way the desktop keeps it in the transcript.
pub(crate) fn swarm_card_key(lead: &str) -> String {
    format!("natsu.swarm.card:{lead}")
}

/// What is saved under [`swarm_card_key`].
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedSwarmCard {
    pub block_id: String,
    pub proposal: natsu_core::swarm::SwarmProposal,
}

/// A card for a run whose plan was not saved here (the desktop started it).
pub(crate) fn proposal_for_run(
    run: &natsu_core::swarm::SwarmRun,
    author: natsu_core::swarm::Choice,
) -> natsu_core::swarm::SwarmProposal {
    let checkout = run.workspace.checkout_cwd.as_str();
    let mut proposal = natsu_core::swarm::SwarmProposal::draft(
        &run.lead_id,
        if run.workspace.project_cwd.is_empty() {
            checkout
        } else {
            &run.workspace.project_cwd
        },
        (!checkout.is_empty()).then_some(checkout),
        &run.goal,
        author,
        run.choices.clone(),
    );
    proposal.status = natsu_core::swarm::ProposalStatus::Approved;
    proposal.title = run.title.clone();
    proposal.limits = run.limits;
    proposal.isolation = run.isolation;
    proposal.preferences = run.preferences.clone();
    proposal
}

impl Conversation {
    fn swarm_author(&self) -> natsu_core::swarm::Choice {
        let harness = self.summary.provider.clone();
        let model = self
            .model_info()
            .map(|model| model.id.clone())
            .or(self.model.clone())
            .map(|model| crate::swarm::catalog::desktop_model(&harness, &model))
            .unwrap_or_default();
        natsu_core::swarm::Choice {
            harness,
            model,
            name: self.model_label().to_string(),
        }
    }

    fn swarm_running(&self, cx: &gpui::App) -> bool {
        self.swarm_card.as_ref().is_some_and(|card| {
            card.read(cx).run.as_ref().is_some_and(|run| {
                matches!(
                    run.status,
                    natsu_core::swarm::SwarmStatus::Active | natsu_core::swarm::SwarmStatus::Paused
                )
            })
        })
    }

    /// Install the card and route its commands: Try again plans here, the
    /// rest goes to the shell's engine.
    pub(crate) fn install_swarm_card(
        &mut self,
        card: Entity<crate::swarm::SwarmCard>,
        cx: &mut Context<Self>,
    ) {
        self.swarm_events = Some(cx.subscribe(
            &card,
            |this, card, command: &crate::swarm::SwarmCommand, cx| match command {
                crate::swarm::SwarmCommand::Retry => {
                    this.retry_swarm(cx);
                    card.update(cx, |card, cx| card.settle(Ok(()), cx));
                }
                other => cx.emit(SwarmEvent(other.clone())),
            },
        ));
        self.transcript.update(cx, |view, cx| view.attach_swarm(cx));
        self.swarm_card = Some(card);
        cx.notify();
    }

    /// Send `/swarm REQUEST`: show the card, find what members can run, then
    /// start the read-only planning turn.
    pub(super) fn plan_swarm(&mut self, prompt: String, cx: &mut Context<Self>) {
        self.swarm_selected = false;
        self.input
            .update(cx, |input, cx| input.selected_command(None, cx));
        let refusal = if self.is_remote() || self.settings.mono.is_some() {
            Some(tr("This mode is not available on remote projects."))
        } else if self.sends_as_follow_up() || self.swarm_planning.is_some() {
            Some(tr(
                "Wait for the current turn to finish before planning a swarm.",
            ))
        } else if self.swarm_running(cx) {
            Some(tr("This conversation already leads a running swarm."))
        } else {
            None
        };
        if let Some(refusal) = refusal {
            // Keep the request so nothing typed is lost.
            self.input.update(cx, |input, cx| {
                input.set_text(format!("/swarm {prompt}"), cx)
            });
            self.swarm_selected = true;
            self.show_notice(refusal, cx);
            return;
        }
        let cwd = self.summary.cwd.clone();
        let checkout = self.settings.worktree_cwd.clone();
        let draft = natsu_core::swarm::SwarmProposal::draft(
            "",
            &cwd,
            checkout.as_deref(),
            &prompt,
            self.swarm_author(),
            Vec::new(),
        );
        let block_id = natsu_core::mono::new_id();
        let card = cx.new(|cx| crate::swarm::SwarmCard::new(block_id, draft, cx));
        self.install_swarm_card(card, cx);
        self.start_swarm_discovery(prompt, cx);
    }

    fn start_swarm_discovery(&mut self, prompt: String, cx: &mut Context<Self>) {
        let project = self.summary.cwd.clone();
        let provider = self.summary.provider.clone();
        let account = self.settings.account.clone();
        let profiles: Vec<_> = Kind::ALL
            .into_iter()
            .map(|kind| {
                let profile = if kind.id() == provider {
                    account.clone()
                } else {
                    crate::accounts::get(cx)
                        .map(|center| center.read(cx).selected(kind, &project))
                        .unwrap_or_default()
                };
                (kind, profile)
            })
            .collect();
        let inspect = self
            .settings
            .worktree_cwd
            .clone()
            .unwrap_or_else(|| project.clone());
        let preferences = crate::swarm::catalog::Preferences::get(cx);
        let store = self.store.clone();
        let id = self.summary.id;
        self.swarm_planning = Some(SwarmPlanning { repaired: false });
        let work = cx.background_executor().spawn(async move {
            let lead = locked(&store)?.persisted_session_id(id)?;
            let catalog = natsu_core::app_access::models_catalog(profiles)?;
            let choices = crate::swarm::catalog::choices(&catalog);
            let isolation = natsu_core::swarm::isolation(std::path::Path::new(&inspect));
            let preferences = crate::swarm::catalog::resolve(&preferences, &choices);
            Ok::<_, String>((lead, choices, isolation, preferences))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| this.swarm_discovered(prompt, result, cx));
        })
        .detach();
        cx.notify();
    }

    #[allow(clippy::type_complexity)]
    fn swarm_discovered(
        &mut self,
        prompt: String,
        result: Result<
            (
                String,
                Vec<natsu_core::swarm::Choice>,
                natsu_core::swarm::SwarmIsolation,
                Option<natsu_core::swarm::SwarmPreferenceSnapshot>,
            ),
            String,
        >,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = self.swarm_card.clone() else {
            return;
        };
        if self.swarm_planning.is_none() {
            return;
        }
        let mut proposal = card.read(cx).proposal.clone();
        let failure = match result {
            Err(error) => Some(error),
            Ok((lead, choices, isolation, preferences)) => {
                proposal.lead_id = lead;
                proposal.isolation = Some(isolation);
                proposal.preferences = preferences;
                let empty = choices.is_empty();
                proposal.choices = choices;
                if empty {
                    Some(tr("No installed agent CLI lists a model the swarm can run.").to_owned())
                } else if self.sends_as_follow_up() {
                    Some("Planning was interrupted. Plan the swarm again.".to_owned())
                } else {
                    None
                }
            }
        };
        if let Some(error) = failure {
            self.swarm_planning = None;
            proposal.status = natsu_core::swarm::ProposalStatus::Invalid;
            proposal.error = Some(error);
            card.update(cx, |card, cx| card.set_proposal(proposal, cx));
            self.save_swarm_card(cx);
            return;
        }
        card.update(cx, |card, cx| card.set_proposal(proposal, cx));
        self.swarm_wrap = Some(SwarmWrap::Plan);
        self.launch_prompt(prompt, cx);
    }

    /// The prompt the provider receives for a Swarm planning or repair turn.
    pub(super) fn swarm_turn_prompt(
        &mut self,
        prompt: &str,
        settings: &natsu_core::agent::Settings,
        cx: &gpui::App,
    ) -> Option<String> {
        let wrap = self.swarm_wrap.take()?;
        let proposal = self.swarm_card.as_ref()?.read(cx).proposal.clone();
        Some(match wrap {
            SwarmWrap::Plan => natsu_core::swarm::swarm_planning_prompt(
                settings.prepared_prompt.as_deref().unwrap_or(prompt),
                &proposal,
            ),
            SwarmWrap::Repair => natsu_core::swarm::swarm_repair_prompt(&proposal),
        })
    }

    /// The planning turn ended: fill the card, repair once, or start at once
    /// when the lead's permission mode already lets members act unasked.
    pub(super) fn finish_swarm_plan(&mut self, stopping: bool, cx: &mut Context<Self>) {
        let Some(planning) = self.swarm_planning.take() else {
            return;
        };
        let Some(card) = self.swarm_card.clone() else {
            return;
        };
        let draft = card.read(cx).proposal.clone();
        if draft.status != natsu_core::swarm::ProposalStatus::Planning {
            return;
        }
        if stopping {
            card.update(cx, |card, cx| {
                card.set_proposal(natsu_core::swarm::restore_swarm_proposal(draft), cx)
            });
            self.save_swarm_card(cx);
            return;
        }
        // A repair turn is an internal message: read only its own reply.
        let rows = self.transcript.read(cx).source_rows();
        let text: String = rows[turn_start(rows)..]
            .iter()
            .filter(|row| row.role == "assistant")
            .map(|row| row.text.as_str())
            .collect();
        let error = (self.status != "Ready").then(|| self.status.clone());
        let mut next = natsu_core::swarm::complete_swarm_proposal(&draft, &text, error.as_deref());
        if next.status == natsu_core::swarm::ProposalStatus::Invalid
            && error.is_none()
            && !planning.repaired
        {
            // At most one corrective turn; provider failures never loop.
            let mut repairing = next;
            repairing.status = natsu_core::swarm::ProposalStatus::Planning;
            card.update(cx, |card, cx| card.set_proposal(repairing, cx));
            self.swarm_planning = Some(SwarmPlanning { repaired: true });
            self.swarm_wrap = Some(SwarmWrap::Repair);
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.send_coordinator_report("Correct the Swarm plan.".into(), cx)
                });
            })
            .detach();
            return;
        }
        let mode = self.settings.access.id();
        let auto = next.status == natsu_core::swarm::ProposalStatus::Ready
            && natsu_core::swarm::starts_without_confirmation(Some(mode), next.isolation);
        if auto {
            next.auto_started = Some(mode.to_owned());
        }
        card.update(cx, |card, cx| {
            card.set_proposal(next, cx);
            card.set_busy(false, cx);
            if auto {
                card.confirm(cx);
            }
        });
        self.save_swarm_card(cx);
    }

    /// Try again: repair an invalid plan from its response, else plan anew.
    fn retry_swarm(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.swarm_card.clone() else {
            return;
        };
        if self.busy || self.swarm_planning.is_some() || self.sends_as_follow_up() {
            return;
        }
        let mut proposal = card.read(cx).proposal.clone();
        if proposal.status != natsu_core::swarm::ProposalStatus::Invalid {
            return;
        }
        let repair = proposal.response.is_some() && !proposal.choices.is_empty();
        proposal.status = natsu_core::swarm::ProposalStatus::Planning;
        if !repair {
            proposal.error = None;
            proposal.response = None;
        }
        let request = proposal.request.clone();
        let rediscover = proposal.choices.is_empty() || proposal.lead_id.is_empty();
        card.update(cx, |card, cx| card.set_proposal(proposal, cx));
        if rediscover {
            self.start_swarm_discovery(request, cx);
            return;
        }
        self.swarm_planning = Some(SwarmPlanning { repaired: repair });
        self.swarm_wrap = Some(if repair {
            SwarmWrap::Repair
        } else {
            SwarmWrap::Plan
        });
        if repair {
            self.send_coordinator_report("Correct the Swarm plan.".into(), cx);
        } else {
            self.launch_prompt(request, cx);
        }
    }

    /// Keep the plan card with the lead, so an unstarted plan survives a restart.
    pub(crate) fn save_swarm_card(&self, cx: &mut Context<Self>) {
        let Some(card) = &self.swarm_card else {
            return;
        };
        let card = card.read(cx);
        if card.proposal.lead_id.is_empty() {
            return;
        }
        let saved = SavedSwarmCard {
            block_id: card.block_id.clone(),
            proposal: card.proposal.clone(),
        };
        let store = self.store.clone();
        cx.background_executor()
            .spawn(async move {
                let Ok(value) = serde_json::to_string(&saved) else {
                    return;
                };
                if let Ok(store) = locked(&store) {
                    let _ = store.save_setting(&swarm_card_key(&saved.proposal.lead_id), &value);
                }
            })
            .detach();
    }

    /// Bring back this lead's plan card and its latest swarm after a restart.
    pub(crate) fn hydrate_swarm(&mut self, cx: &mut Context<Self>) {
        if self.swarm_card.is_some() || self.is_remote() {
            return;
        }
        let store = self.store.clone();
        let id = self.summary.id;
        let author = self.swarm_author();
        let work = cx.background_executor().spawn(async move {
            let store = locked(&store)?;
            let lead = store.persisted_session_id(id)?;
            let saved = store
                .setting(&swarm_card_key(&lead))?
                .and_then(|raw| serde_json::from_str::<SavedSwarmCard>(&raw).ok());
            let runs: Vec<_> = store
                .swarms(&lead)?
                .iter()
                .filter_map(|raw| natsu_core::swarm::SwarmRun::parse(raw).ok())
                .collect();
            Ok::<_, String>((saved, runs))
        });
        cx.spawn(async move |this, cx| {
            let Ok((saved, runs)) = work.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.swarm_card.is_some() {
                    return;
                }
                let run = match &saved {
                    Some(saved) => runs
                        .iter()
                        .find(|run| run.id == saved.block_id)
                        .or_else(|| runs.last())
                        .cloned(),
                    None => runs.last().cloned(),
                };
                let run_present = run.is_some();
                let (block_id, proposal) = match (saved, &run) {
                    (Some(saved), Some(run)) if run.id != saved.block_id => {
                        (run.id.clone(), proposal_for_run(run, author))
                    }
                    (Some(saved), _) => (
                        saved.block_id,
                        natsu_core::swarm::restore_swarm_proposal(saved.proposal),
                    ),
                    (None, Some(run)) => (run.id.clone(), proposal_for_run(run, author)),
                    (None, None) => return,
                };
                let card = cx.new(|cx| {
                    let mut card = crate::swarm::SwarmCard::new(block_id, proposal, cx);
                    card.run = run;
                    card
                });
                this.install_swarm_card(card, cx);
                if run_present {
                    cx.emit(SwarmEvent(crate::swarm::SwarmCommand::Hydrate));
                }
            });
        })
        .detach();
    }
}

/// What the native Swarm host needs from a lead's or member's conversation.
impl Conversation {
    /// The session as the engine sees it. `pending_turn`: the engine
    /// submitted a turn this conversation has not started yet.
    pub(crate) fn swarm_session_info(
        &self,
        id: String,
        pending_turn: bool,
        cx: &gpui::App,
    ) -> natsu_core::swarm::SessionInfo {
        use natsu_core::swarm::{PendingInput, PendingKind};
        let pending = if let Some(approval) = self.approvals.front() {
            Some(PendingInput {
                kind: PendingKind::Approval,
                request_id: crate::swarm::host::request_number(&approval.id),
                label: approval.title.clone(),
                detail: (!approval.detail.is_empty()).then(|| approval.detail.clone()),
                questions: None,
            })
        } else {
            self.questions.front().map(|(card, _)| {
                let request = card.read(cx).request();
                let questions = request
                    .items
                    .iter()
                    .map(|item| {
                        serde_json::json!({
                            "id": item.id,
                            "prompt": item.prompt,
                            "multiple": item.multiple,
                            "options": item.options.iter().map(|option| serde_json::json!({
                                "id": option.id,
                                "label": option.label,
                                "description": option.description,
                            })).collect::<Vec<_>>(),
                        })
                    })
                    .collect::<Vec<_>>();
                PendingInput {
                    kind: PendingKind::Question,
                    request_id: crate::swarm::host::request_number(&request.id),
                    label: request.title.clone(),
                    detail: None,
                    questions: Some(serde_json::Value::Array(questions)),
                }
            })
        };
        natsu_core::swarm::SessionInfo {
            id,
            cwd: self.summary.cwd.clone(),
            worktree_cwd: self.settings.worktree_cwd.clone(),
            branch: self.branch.clone(),
            title: self.summary.title.clone(),
            harness: self.summary.provider.clone(),
            busy: self.busy || self.stopping || pending_turn,
            queued: !self.follow_ups.state.messages.is_empty(),
            // Whole percent of the window in use, as the desktop's contextPercent.
            context_percent: self
                .context
                .and_then(natsu_core::context::Usage::ratio)
                .map(|ratio| (f64::from(ratio) * 100.).round()),
            pending,
        }
    }

    /// Paths the current turn's edit and write tools name, started or
    /// finished but not failed, for the engine's boundary check. `seen`
    /// holds the tool rows already read (by position and a hash of their
    /// text), so a call reads only rows that are new or changed.
    pub(crate) fn swarm_turn_writes(
        &self,
        seen: &mut std::collections::HashMap<usize, u64>,
        cx: &gpui::App,
    ) -> Vec<String> {
        turn_write_paths(self.transcript.read(cx).source_rows(), seen)
    }

    /// A managed turn is over once nothing of it is still running or saving.
    pub(crate) fn swarm_turn_settled(&self) -> bool {
        !self.busy && !self.stopping
    }

    /// How the last turn ended, with the reply it gave.
    pub(crate) fn swarm_outcome(&self, cx: &gpui::App) -> natsu_core::swarm::TurnOutcome {
        if self.status != "Ready" {
            return natsu_core::swarm::TurnOutcome::failed(self.status.clone());
        }
        natsu_core::swarm::TurnOutcome::completed(turn_reply(
            self.transcript.read(cx).source_rows(),
        ))
    }

    /// The lead answers a member's approval.
    pub(crate) fn swarm_respond(&mut self, request: i64, allow: bool, cx: &mut Context<Self>) {
        let Some(id) = self
            .approvals
            .iter()
            .find(|approval| crate::swarm::host::request_number(&approval.id) == request)
            .map(|approval| approval.id.clone())
        else {
            return;
        };
        let decision = if allow {
            natsu_core::agent::Decision::Allow
        } else {
            natsu_core::agent::Decision::Deny
        };
        self.decide_notification_request(&id, decision, cx);
    }

    /// The lead answers a member's question, by question and option IDs.
    pub(crate) fn swarm_answer(
        &mut self,
        request: i64,
        reply: natsu_core::swarm::QuestionReply,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = self
            .questions
            .iter()
            .map(|(card, _)| card.clone())
            .find(|card| crate::swarm::host::request_number(card.read(cx).id()) == request)
        else {
            return;
        };
        let answers = match reply {
            natsu_core::swarm::QuestionReply::Skipped => None,
            natsu_core::swarm::QuestionReply::Answered(answers) => Some(
                card.read(cx)
                    .request()
                    .items
                    .iter()
                    .map(|item| {
                        answers
                            .iter()
                            .find(|(id, _)| *id == item.id)
                            .map(|(_, chosen)| chosen.clone())
                            .unwrap_or_default()
                    })
                    .collect(),
            ),
        };
        card.update(cx, |card, cx| card.reply(answers, cx));
    }

    /// The lead's guidance for a member's turn in flight.
    pub(crate) fn swarm_steer(&mut self, text: String, cx: &mut Context<Self>) {
        let message = natsu_core::follow_up::Message {
            id: format!("swarm-steer-{}", natsu_core::mono::new_id()),
            text,
            sent_at: Some(natsu_core::time::now_ms()),
            steer: true,
            ..Default::default()
        };
        let sent = self.controls.as_ref().is_some_and(|controls| {
            controls
                .send(natsu_core::agent::Control {
                    id: message.id.clone(),
                    decision: natsu_core::agent::Decision::Steer(message),
                })
                .is_ok()
        });
        if !sent {
            self.show_notice(
                tr("The provider disconnected before accepting this message"),
                cx,
            );
        }
    }

    /// The folder a send from here works in, as a swarm's checks see it.
    pub(crate) fn swarm_checkout(&self) -> &str {
        self.settings
            .worktree_cwd
            .as_deref()
            .unwrap_or(&self.summary.cwd)
    }

    /// A swarm refuses this user turn (a member, a paused lead, a checkout
    /// a member or a shared-folder swarm owns).
    fn swarm_refusal(&self, cx: &gpui::App) -> Option<&'static str> {
        if self.is_remote() {
            return None;
        }
        let checkout = self.swarm_checkout();
        let read_only = self.settings.plan || self.settings.access == AccessMode::ReadOnly;
        crate::swarm::host::submission_error(cx, self.summary.id, checkout, read_only)
    }

    /// What a running swarm would refuse of a send from here, shown before
    /// sending (the desktop's `submissionBlocked`), and whether Plan mode
    /// would be let through (its `planSubmissionBlocked` is empty).
    pub(crate) fn swarm_send_notice(&self, cx: &gpui::App) -> Option<(&'static str, bool)> {
        if self.is_remote() || self.settings.mono.is_some() || self.swarm_selected {
            return None;
        }
        let checkout = self.swarm_checkout();
        let plan = self.settings.plan;
        let read_only = plan || self.settings.access == AccessMode::ReadOnly;
        let notice =
            crate::swarm::host::submission_error(cx, self.summary.id, checkout, read_only)?;
        let switch = !read_only
            && crate::swarm::host::submission_error(cx, self.summary.id, checkout, true).is_none();
        Some((notice, switch))
    }

    /// Refuse a user send a swarm does not allow; the typed text stays.
    pub(super) fn refuse_for_swarm(&mut self, cx: &mut Context<Self>) -> bool {
        if self.swarm_selected {
            return false;
        }
        let Some(error) = self.swarm_refusal(cx) else {
            return false;
        };
        self.status = tr(error).into();
        cx.notify();
        true
    }

    /// The lead's prompt carries the swarm's runtime while it leads one.
    pub(super) fn swarm_lead_prompt(&self, text: &str, cx: &gpui::App) -> Option<String> {
        crate::swarm::host::lead_prompt(cx, self.summary.id, &self.summary.provider, text)
    }
}

/// Where the newest turn's rows start: at its prompt, a user's or an
/// internal one. Swarm's engine turns and plan repairs are internal messages
/// (role `mono-system`), so a member may have no user row at all.
fn turn_start(rows: &[natsu_core::transcript::Row]) -> usize {
    rows.iter()
        .rposition(natsu_core::transcript::Row::is_prompt)
        .unwrap_or(0)
}

/// Paths the newest turn's edit and write tools name, in tool rows `seen`
/// (by position and a hash of their text) does not hold yet. Earlier turns'
/// writes are never read again: a member stopped at its boundary, or moved
/// to another scope, is judged only on what it writes now.
fn turn_write_paths(
    rows: &[natsu_core::transcript::Row],
    seen: &mut std::collections::HashMap<usize, u64>,
) -> Vec<String> {
    use std::hash::BuildHasher;
    let hasher =
        std::hash::BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default();
    let mut paths = Vec::new();
    for (index, row) in rows.iter().enumerate().skip(turn_start(rows)) {
        if row.role != "tool" {
            continue;
        }
        let hash = hasher.hash_one(&row.text);
        if seen.insert(index, hash) == Some(hash) {
            continue;
        }
        paths.extend(crate::swarm::host::tool_write_paths(&row.text));
    }
    paths
}

/// The newest turn's reply, its non-empty assistant rows.
fn turn_reply(rows: &[natsu_core::transcript::Row]) -> String {
    rows[turn_start(rows)..]
        .iter()
        .filter(|row| row.role == "assistant" && !row.text.trim().is_empty())
        .map(|row| row.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod swarm_turn_tests {
    use super::{turn_reply, turn_write_paths};
    use natsu_core::tool::{ToolCall, ToolState};
    use natsu_core::transcript::Row;

    fn row(role: &str, text: &str) -> Row {
        Row {
            role: role.into(),
            text: text.into(),
            first: true,
            sent_at: None,
            delivered: false,
        }
    }

    fn write(path: &str) -> Row {
        let mut tool = ToolCall::new(path, "Write");
        tool.state = ToolState::Completed;
        tool.input = serde_json::json!({"file_path": path, "content": "x"}).to_string();
        row("tool", &serde_json::to_string(&tool).unwrap())
    }

    #[test]
    fn a_member_stopped_at_its_boundary_is_not_stopped_again_when_posted_to() {
        // The first engine turn wrote outside the member's scope and was stopped.
        let mut rows = vec![
            row("user", "An old prompt from before the swarm"),
            row("mono-system", "Write the parser"),
            write("README.md"),
            row("assistant", "Stopped."),
        ];
        let mut seen = Default::default();
        assert_eq!(turn_write_paths(&rows, &mut seen), ["README.md"]);
        // The lead posts again: a new engine turn reads nothing until it writes.
        rows.push(row(
            "mono-system",
            "Revert README.md and stay in src/parse.rs",
        ));
        let mut seen = Default::default();
        assert!(turn_write_paths(&rows, &mut seen).is_empty());
        rows.push(write("src/parse.rs"));
        assert_eq!(turn_write_paths(&rows, &mut seen), ["src/parse.rs"]);
        // Rows already read are not reported twice in one turn.
        assert!(turn_write_paths(&rows, &mut seen).is_empty());
    }

    #[test]
    fn the_reply_is_the_newest_internal_turns_own() {
        let rows = vec![
            row("user", "Plan a swarm"),
            row("assistant", "An invalid plan"),
            row("mono-system", "Correct the Swarm plan."),
            row("assistant", "The corrected plan"),
            row("assistant", "  "),
        ];
        assert_eq!(turn_reply(&rows), "The corrected plan");
        assert_eq!(
            turn_reply(&[row("assistant", "No prompt yet")]),
            "No prompt yet"
        );
    }

    #[gpui::test]
    fn secret_paste_guard_saves_to_vault_or_creates_24h_temp_ref(cx: &mut gpui::TestAppContext) {
        use super::{Conversation, ProjectSecretSaved};
        use natsu_core::project_env::{
            MemorySecretVault, SECRET_TEMP_PREFIX, get_secret, set_secret_vault_for_tests,
        };
        use std::sync::{Arc, Mutex};

        let vault = Arc::new(MemorySecretVault::default());
        let prev = set_secret_vault_for_tests(vault);

        let dir = std::env::temp_dir().join(format!(
            "natsu-paste-guard-test-{}",
            natsu_core::mono::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("natsu.db");
        let store = Arc::new(Mutex::new(
            natsu_core::store::Store::open(&db_path).unwrap(),
        ));
        let project = dir.to_string_lossy().into_owned();
        let summary = store.lock().unwrap().create("claude", &project).unwrap();

        let saved_events: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let saved_events_cb = saved_events.clone();

        let (view, cx) = cx.add_window_view(|_, cx| {
            let conv = Conversation::new(summary.clone(), store.clone(), cx);
            cx.subscribe(&cx.entity(), move |_, _, event: &ProjectSecretSaved, _| {
                saved_events_cb
                    .lock()
                    .unwrap()
                    .push((event.project.clone(), event.key.clone()));
            })
            .detach();
            conv
        });

        // 1. Intercept API key paste and save to project secrets
        let api_key = "sk-proj-testPasteGuardSecretValue123456789";
        let intercepted = view.update(cx, |conv, cx| {
            conv.intercept_secret_text(format!("Use {api_key}"), cx)
        });
        assert!(intercepted);
        view.update_in(cx, |conv, window, cx| {
            assert!(conv.pending_secret_paste.is_some());
            conv.save_pending_secrets_to_project(window, cx);
            assert!(conv.pending_secret_paste.is_none());
            let content = conv.input.read(cx).content.to_string();
            assert!(!content.contains(api_key));
            assert!(content.contains("${OPENAI_API_KEY}"));
        });
        assert_eq!(
            get_secret(&project, "OPENAI_API_KEY").unwrap().as_deref(),
            Some(api_key)
        );
        assert_eq!(
            saved_events.lock().unwrap().as_slice(),
            &[(project.clone(), "OPENAI_API_KEY".to_owned())]
        );

        // 2. Intercept KEY=VALUE paste and convert to 24h secure temp file reference
        let gh_secret = "GITHUB_TOKEN=ghp_1234567890abcdefghij1234567890";
        view.update_in(cx, |conv, window, cx| {
            conv.input.update(cx, |i, cx| i.set_text(String::new(), cx));
            assert!(conv.intercept_secret_text(gh_secret.to_owned(), cx));
            conv.convert_pending_secrets_to_temp_ref(window, cx);
            assert!(conv.pending_secret_paste.is_none());
            let content = conv.input.read(cx).content.to_string();
            assert!(!content.contains("ghp_1234567890"));
            assert!(content.contains(SECRET_TEMP_PREFIX));
            assert!(content.contains("expires in 24h"));
        });

        let _ = set_secret_vault_for_tests(prev);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
