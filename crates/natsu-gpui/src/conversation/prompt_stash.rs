//! Cross-session prompt stash actions, composer restore/auto-preserve, and
//! keyboard-navigable popover picker.
use super::*;
use gpui::{FocusHandle, KeyDownEvent};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::prompt_stash::{
    PromptStash, PromptStashEntry, cleanup_entry_attachments, prepare_restored_attachments,
    retain_entry_attachments,
};
use std::collections::HashSet;

pub(super) enum StashPickerEvent {
    Restore(String),
    Delete(String),
    Dismissed,
}

pub(super) struct PromptStashPicker {
    entries: Vec<PromptStashEntry>,
    active: usize,
    focus: FocusHandle,
}

impl EventEmitter<StashPickerEvent> for PromptStashPicker {}

impl Focusable for PromptStashPicker {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PromptStashPicker {
    pub(super) fn new(entries: Vec<PromptStashEntry>, cx: &mut Context<Self>) -> Self {
        Self {
            entries,
            active: 0,
            focus: cx.focus_handle(),
        }
    }

    pub(super) fn set_entries(&mut self, entries: Vec<PromptStashEntry>, cx: &mut Context<Self>) {
        self.entries = entries;
        if self.entries.is_empty() {
            self.active = 0;
        } else {
            self.active = self.active.min(self.entries.len() - 1);
        }
        cx.notify();
    }

    pub(super) fn focus(&self) -> FocusHandle {
        self.focus.clone()
    }

    #[cfg(test)]
    pub(super) fn active_index(&self) -> usize {
        self.active
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            return;
        }
        self.active = self
            .active
            .saturating_add_signed(delta)
            .min(self.entries.len() - 1);
        cx.notify();
    }

    fn activate_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries.get(self.active) {
            cx.emit(StashPickerEvent::Restore(entry.id.clone()));
        }
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries.get(self.active) {
            cx.emit(StashPickerEvent::Delete(entry.id.clone()));
        }
    }

    fn handle_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        match key {
            "up" => {
                cx.stop_propagation();
                self.move_selection(-1, cx);
            }
            "down" => {
                cx.stop_propagation();
                self.move_selection(1, cx);
            }
            "enter" => {
                cx.stop_propagation();
                self.activate_selected(cx);
            }
            "backspace" | "delete" => {
                cx.stop_propagation();
                self.delete_selected(cx);
            }
            "escape" => {
                cx.stop_propagation();
                cx.emit(StashPickerEvent::Dismissed);
            }
            _ => {}
        }
    }
}

impl gpui::Render for PromptStashPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = natsu_core::time::now_ms();
        let count = self.entries.len();
        let rows: Vec<AnyElement> = self
            .entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| {
                let selected = ix == self.active;
                let id_restore = entry.id.clone();
                let id_delete = entry.id.clone();
                let label = entry.label();
                let mode = entry.mode.clone();
                let attachment_count = entry.attachments.len();
                let age = natsu_core::time::relative(entry.created_at, now);

                div()
                    .id(SharedString::from(format!("prompt-stash-row-{ix}")))
                    .debug_selector(move || format!("prompt-stash-row-{ix}"))
                    .role(Role::ListBoxOption)
                    .aria_selected(selected)
                    .aria_label(tr("Restore stashed prompt"))
                    .px_2p5()
                    .py_2()
                    .rounded_md()
                    .cursor_pointer()
                    .flex()
                    .items_start()
                    .gap_2()
                    .when(selected, |d| d.bg(content(0.1)))
                    .hover(|s| s.bg(content(0.08)))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.active != ix {
                            this.active = ix;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(StashPickerEvent::Restore(id_restore.clone()));
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .text_color(content(0.95))
                                    .child(label),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(px(11.))
                                    .text_color(content(0.45))
                                    .when_some(mode, |d, mode| {
                                        d.child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.))
                                                .rounded(px(4.))
                                                .bg(content(0.08))
                                                .text_color(content(0.75))
                                                .child(format!("/{mode}")),
                                        )
                                    })
                                    .when(attachment_count > 0, |d| {
                                        d.child(if attachment_count == 1 {
                                            tr_fmt(
                                                "{count} attachment",
                                                &[("count", &attachment_count)],
                                            )
                                        } else {
                                            tr_fmt(
                                                "{count} attachments",
                                                &[("count", &attachment_count)],
                                            )
                                        })
                                    })
                                    .child(age),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("prompt-stash-delete-{ix}")))
                            .debug_selector(move || format!("prompt-stash-delete-{ix}"))
                            .role(Role::Button)
                            .aria_label(tr("Delete stashed prompt"))
                            .flex_shrink_0()
                            .w(px(24.))
                            .h(px(24.))
                            .rounded_md()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(content(0.45))
                            .hover(|s| s.bg(content(0.12)).text_color(content(0.95)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(StashPickerEvent::Delete(id_delete.clone()));
                            }))
                            .child(icon("trash", 13.)),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .id("prompt-stash-picker")
            .debug_selector(|| "prompt-stash-picker".into())
            .role(Role::ListBox)
            .aria_label(tr("Prompt stash"))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::handle_key_down))
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(content(0.08))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(content(0.9))
                            .child(tr_fmt("Prompt stash ({count})", &[("count", &count)])),
                    ),
            )
            .child(
                div()
                    .id("prompt-stash-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .when(rows.is_empty(), |d| {
                        d.child(
                            div()
                                .px_3()
                                .py_4()
                                .text_size(px(12.))
                                .text_color(content(0.45))
                                .child(tr("No stashed prompts")),
                        )
                    })
                    .children(rows),
            )
            .child(
                div()
                    .px_3()
                    .py_1p5()
                    .border_t_1()
                    .border_color(content(0.08))
                    .text_size(px(10.5))
                    .text_color(content(0.4))
                    .child(tr("Enter restore · Backspace delete · Esc close")),
            )
    }
}

fn mcp_tokens(text: &str) -> HashSet<String> {
    text.lines()
        .filter(|line| !line.trim_start().starts_with('>'))
        .flat_map(str::split_whitespace)
        .map(|word| word.trim_matches(|c: char| "()[]{}.!?;,".contains(c)))
        .filter(|word| word.starts_with("@mcp/"))
        .map(str::to_owned)
        .collect()
}

impl Conversation {
    pub(super) fn refresh_prompt_stash(&mut self, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let work = cx
            .background_executor()
            .spawn(async move { locked(&store).and_then(|s| s.prompt_stash()) });
        cx.spawn(async move |this, cx| {
            if let Ok(stash) = work.await {
                let _ = this.update(cx, |this, cx| {
                    this.prompt_stash_count = stash.len();
                    if let Some(picker) = &this.prompt_stash_picker {
                        picker.update(cx, |picker, cx| picker.set_entries(stash.entries, cx));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn active_composer_mode(&self, raw: &str) -> Option<&'static str> {
        if let Some(mode) = composer_features::leading_mode(raw) {
            return Some(mode);
        }
        if self.follow_ups.draft_selected {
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
        }
    }

    pub(super) fn can_stash_prompt(&self, cx: &gpui::App) -> bool {
        let input = self.input.read(cx);
        if self.attaching || input.is_composing() {
            return false;
        }
        let raw = input.content.as_ref();
        let body = composer_features::leading_mode(raw)
            .and_then(|mode| natsu_core::composer::consume_command(raw, mode))
            .unwrap_or(raw);
        !body.trim().is_empty() || !self.attachments.is_empty()
    }

    /// Keeps restored MCP context aligned when the user edits restored text.
    pub(super) fn sync_stashed_prepared_prompt(&mut self, cx: &mut Context<Self>) {
        let Some((original_text, original_prepared)) = self.stashed_prepared_source.as_ref() else {
            return;
        };
        let raw = self.input.read(cx).content.to_string();
        let text = composer_features::leading_mode(&raw)
            .and_then(|mode| natsu_core::composer::consume_command(&raw, mode))
            .unwrap_or(&raw)
            .to_owned();
        if text == *original_text {
            self.settings.prepared_prompt = Some(original_prepared.clone());
            return;
        }
        let context_prefix = original_prepared
            .strip_suffix(original_text.as_str())
            .filter(|prefix| prefix.starts_with("MCP context:"));
        let previous = mcp_tokens(original_text);
        if !previous.is_empty()
            && previous == mcp_tokens(&text)
            && let Some(prefix) = context_prefix
        {
            self.settings.prepared_prompt = Some(format!("{prefix}{text}"));
            return;
        }
        self.settings.prepared_prompt = None;
        self.stashed_prepared_source = None;
    }

    fn build_stash_entry_from_composer(&self, cx: &gpui::App) -> Option<PromptStashEntry> {
        let input = self.input.read(cx);
        if self.attaching || input.is_composing() {
            return None;
        }
        let raw = input.content.to_string();
        let mode = self.active_composer_mode(&raw);
        let text = composer_features::leading_mode(&raw)
            .and_then(|leading| natsu_core::composer::consume_command(&raw, leading))
            .unwrap_or(&raw)
            .to_owned();
        if text.trim().is_empty() && self.attachments.is_empty() {
            return None;
        }
        let prepared = self.completion.read(cx).prepare_prompt(&text);
        let prepared_prompt = if prepared != text {
            Some(prepared)
        } else {
            self.settings.prepared_prompt.clone()
        };
        Some(PromptStashEntry::new(
            text,
            prepared_prompt,
            self.attachments.clone(),
            mode.map(str::to_owned),
            Some(self.summary.id),
        ))
    }

    fn clear_composer_after_stash(&mut self, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| {
            i.set_text(String::new(), cx);
            i.selected_command(None, cx);
        });
        self.attachments.clear();
        self.attachment_photos.clear();
        self.attachment_error = None;
        self.follow_ups.draft_selected = false;
        self.settings.plan = false;
        self.settings.operator = false;
        self.settings.orchestrator = false;
        self.swarm_selected = false;
        self.settings.prepared_prompt = None;
        self.stashed_prepared_source = None;
        self.completion
            .update(cx, |completion, cx| completion.dismiss(cx));
        self.save_settings(cx);
    }

    /// Stashes the current composer prompt (text, attachments, mode, and
    /// prepared MCP context) onto the cross-session LIFO stack. Allowed while
    /// `self.busy == true` or when a `/draft` already exists.
    pub(super) fn stash_current_prompt(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(mut entry) = self.build_stash_entry_from_composer(cx) else {
            return false;
        };
        let saved: Result<PromptStash, String> = locked(&self.store).and_then(|store| {
            let data_dir = store.data_dir().map(Path::to_path_buf);
            retain_entry_attachments(&mut entry, data_dir.as_deref())?;
            let mut stash = store.prompt_stash()?;
            let evicted = stash.push(entry);
            store.save_prompt_stash(&stash)?;
            for old in evicted {
                cleanup_entry_attachments(&old.id, data_dir.as_deref());
            }
            store.prompt_stash()
        });
        match saved {
            Ok(stash) => {
                self.clear_composer_after_stash(cx);
                self.prompt_stash_count = stash.len();
                if let Some(picker) = &self.prompt_stash_picker {
                    picker.update(cx, |picker, cx| picker.set_entries(stash.entries, cx));
                }
                cx.notify();
                true
            }
            Err(error) => {
                self.status = tr_fmt("Could not stash prompt: {error}", &[("error", &error)]);
                cx.notify();
                false
            }
        }
    }

    /// Pops and restores the most recently stashed prompt into the composer.
    pub(super) fn pop_prompt_stash(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let top_id = match locked(&self.store).and_then(|store| store.prompt_stash()) {
            Ok(stash) => stash.entries.first().map(|entry| entry.id.clone()),
            Err(error) => {
                self.status = tr_fmt("Could not load prompt stash: {error}", &[("error", &error)]);
                cx.notify();
                return false;
            }
        };
        let Some(id) = top_id else {
            return false;
        };
        self.restore_stashed_entry(&id, Some(window), cx)
    }

    /// Restores a stashed entry into the composer. If the composer currently
    /// contains unsent text or attachments, automatically stashes it onto the
    /// top of the stack first so nothing is lost.
    pub(super) fn restore_stashed_entry(
        &mut self,
        id: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.attaching || self.input.read(cx).is_composing() {
            return false;
        }
        let mut current_to_preserve = self.build_stash_entry_from_composer(cx);
        let outcome: Result<
            Option<(PromptStashEntry, Vec<std::path::PathBuf>, PromptStash)>,
            String,
        > = locked(&self.store).and_then(|store| {
            let data_dir = store.data_dir().map(Path::to_path_buf);
            let mut stash = store.prompt_stash()?;
            let Some(mut restored) = stash.remove(id) else {
                return Ok(None);
            };
            if let Some(existing) = current_to_preserve.as_mut() {
                retain_entry_attachments(existing, data_dir.as_deref())?;
            }
            let evicted = if let Some(existing) = current_to_preserve {
                stash.push(existing)
            } else {
                Vec::new()
            };
            store.save_prompt_stash(&stash)?;
            for old in evicted {
                cleanup_entry_attachments(&old.id, data_dir.as_deref());
            }
            let missing = prepare_restored_attachments(&mut restored, data_dir.as_deref());
            let latest = store.prompt_stash()?;
            Ok(Some((restored, missing, latest)))
        });

        match outcome {
            Ok(Some((entry, missing, latest))) => {
                self.apply_restored_entry(entry, missing, cx);
                self.prompt_stash_count = latest.len();
                self.close_prompt_stash_picker(window, cx);
                cx.notify();
                true
            }
            Ok(None) => {
                self.refresh_prompt_stash(cx);
                false
            }
            Err(error) => {
                self.status = tr_fmt("Could not save prompt stash: {error}", &[("error", &error)]);
                cx.notify();
                false
            }
        }
    }

    fn apply_restored_entry(
        &mut self,
        entry: PromptStashEntry,
        missing_attachments: Vec<std::path::PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.follow_ups.draft_selected = false;
        self.settings.plan = false;
        self.settings.operator = false;
        self.settings.orchestrator = false;
        self.swarm_selected = false;

        let mode = entry.mode.as_deref().and_then(|mode| match mode {
            "draft" => {
                self.follow_ups.draft_selected = true;
                Some("draft")
            }
            "plan" => {
                self.settings.plan = true;
                Some("plan")
            }
            "operator" if !self.is_remote() => {
                self.settings.operator = true;
                Some("operator")
            }
            "orchestrator" if !self.is_remote() => {
                self.settings.orchestrator = true;
                Some("orchestrator")
            }
            "swarm" if !self.is_remote() && self.settings.mono.is_none() => {
                self.swarm_selected = true;
                Some("swarm")
            }
            _ => None,
        });

        let composer_text = match mode {
            Some(mode) => format!("/{mode} {}", entry.text),
            None => entry.text.clone(),
        };

        self.stashed_prepared_source = entry
            .prepared_prompt
            .as_ref()
            .map(|prepared| (entry.text.clone(), prepared.clone()));
        self.settings.prepared_prompt = entry.prepared_prompt;

        self.attachments = entry.attachments;
        self.attachment_photos.clear();
        self.attachment_error = None;

        self.input
            .update(cx, |input, cx| input.set_text(composer_text, cx));
        self.completion
            .update(cx, |completion, cx| completion.dismiss(cx));

        if !missing_attachments.is_empty() {
            let count = missing_attachments.len();
            self.status = if count == 1 {
                tr_fmt("Skipped {count} missing attachment", &[("count", &count)])
            } else {
                tr_fmt("Skipped {count} missing attachments", &[("count", &count)])
            };
        }
        self.save_settings(cx);
    }

    pub(super) fn delete_stashed_entry(&mut self, id: &str, cx: &mut Context<Self>) {
        let outcome: Result<PromptStash, String> = locked(&self.store).and_then(|store| {
            let data_dir = store.data_dir().map(Path::to_path_buf);
            let mut stash = store.prompt_stash()?;
            if let Some(removed) = stash.remove(id) {
                store.save_prompt_stash(&stash)?;
                cleanup_entry_attachments(&removed.id, data_dir.as_deref());
            }
            store.prompt_stash()
        });
        match outcome {
            Ok(stash) => {
                self.prompt_stash_count = stash.len();
                if stash.is_empty() {
                    self.prompt_stash_picker = None;
                    self.prompt_stash_events = None;
                } else if let Some(picker) = &self.prompt_stash_picker {
                    picker.update(cx, |picker, cx| picker.set_entries(stash.entries, cx));
                }
                cx.notify();
            }
            Err(error) => {
                self.status = tr_fmt("Could not save prompt stash: {error}", &[("error", &error)]);
                cx.notify();
            }
        }
    }

    pub(super) fn close_prompt_stash_picker(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.prompt_stash_picker = None;
        self.prompt_stash_events = None;
        if let Some(window) = window {
            window.focus(&self.input.focus_handle(cx), cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_prompt_stash_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.prompt_stash_picker.is_some() {
            self.close_prompt_stash_picker(Some(window), cx);
            return;
        }
        let stash = match locked(&self.store).and_then(|store| store.prompt_stash()) {
            Ok(stash) => stash,
            Err(error) => {
                self.status = tr_fmt("Could not load prompt stash: {error}", &[("error", &error)]);
                cx.notify();
                return;
            }
        };
        self.prompt_stash_count = stash.len();
        self.menu = None;
        self.mono_ui.models = None;
        self.git_picker = None;
        self.git_events = None;
        self.completion
            .update(cx, |completion, cx| completion.dismiss(cx));

        let picker = cx.new(|cx| PromptStashPicker::new(stash.entries, cx));
        let focus = picker.read(cx).focus();
        let subscription = cx.subscribe_in(
            &picker,
            window,
            |this, _, event: &StashPickerEvent, window, cx| match event {
                StashPickerEvent::Restore(id) => {
                    this.restore_stashed_entry(id, Some(window), cx);
                }
                StashPickerEvent::Delete(id) => {
                    this.delete_stashed_entry(id, cx);
                }
                StashPickerEvent::Dismissed => {
                    this.close_prompt_stash_picker(Some(window), cx);
                }
            },
        );
        self.prompt_stash_picker = Some(picker);
        self.prompt_stash_events = Some(subscription);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn prompt_stash_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.prompt_stash_count == 0 && self.prompt_stash_picker.is_none() {
            return None;
        }
        let count = self.prompt_stash_count;
        Some(
            tool_pill(
                "composer-prompt-stash",
                tr_fmt("Prompt stash ({count})", &[("count", &count)]),
            )
            .debug_selector(|| "composer-prompt-stash".into())
            .aria_expanded(self.prompt_stash_picker.is_some())
            .when(self.prompt_stash_picker.is_some(), |d| d.bg(content(0.2)))
            .child(self.stash_anchor.probe())
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_prompt_stash_picker(window, cx);
            }))
            .child(icon("archive", 13.).text_color(content(0.65)))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(content(0.75))
                    .child(count.to_string()),
            )
            .into_any_element(),
        )
    }

    pub(super) fn prompt_stash_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.prompt_stash_picker.clone()?;
        let anchor = if self.prompt_stash_count > 0 {
            self.stash_anchor.clone()
        } else {
            self.add_anchor.clone()
        };
        let weak = cx.entity().downgrade();
        Some(
            popover("composer-prompt-stash-picker", Anchor::Slot(anchor))
                .side(Side::Top)
                .width(340.)
                .height(280.)
                .on_dismiss(move |window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.close_prompt_stash_picker(Some(window), cx);
                    });
                })
                .child(picker)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, WindowHandle};
    use natsu_core::store::Store;

    fn test_conversation(cx: &mut TestAppContext, store: Database) -> WindowHandle<Conversation> {
        cx.update(|cx| {
            input::bind(cx);
            if !cx.has_global::<crate::settings::Preferences>() {
                cx.set_global(crate::settings::Preferences::default());
            }
        });
        let summary = locked(&store).unwrap().create("codex", "/tmp").unwrap();
        let window = cx.add_window(|_, cx| {
            let mut view = Conversation::new(summary, store, cx);
            view.loaded = true;
            view
        });
        cx.run_until_parked();
        window
    }

    struct TestDir(std::path::PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path = std::env::temp_dir()
                .join(format!("natsu-prompt-stash-{}", natsu_core::mono::new_id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_store() -> (TestDir, Database) {
        let dir = TestDir::new();
        let path = dir.path().join("natsu.db");
        let store = Store::open_natsu(&path).unwrap();
        (dir, Arc::new(std::sync::Mutex::new(store)))
    }

    #[gpui::test]
    fn stashes_while_busy_and_with_existing_draft(cx: &mut TestAppContext) {
        let (_dir, store) = temp_store();
        let window = test_conversation(cx, store.clone());

        window
            .update(cx, |view, _, cx| {
                view.busy = true;
                view.follow_ups.state.draft = Some(natsu_core::follow_up::Message {
                    id: "existing-draft".into(),
                    text: "existing single draft".into(),
                    ..Default::default()
                });
                view.input
                    .update(cx, |i, cx| i.set_text("busy stash prompt".into(), cx));
                assert!(view.stash_current_prompt(cx));
                assert!(view.input.read(cx).content.is_empty());
                assert_eq!(view.prompt_stash_count, 1);
                // Existing /draft remains untouched.
                assert_eq!(
                    view.follow_ups.state.draft.as_ref().unwrap().text,
                    "existing single draft"
                );
                // Empty composer is skipped.
                assert!(!view.stash_current_prompt(cx));
                // Attaching guard skips stashing.
                view.input
                    .update(cx, |i, cx| i.set_text("attaching prompt".into(), cx));
                view.attaching = true;
                assert!(!view.stash_current_prompt(cx));
            })
            .unwrap();
    }

    #[gpui::test]
    fn cross_session_restore_preserves_text_attachment_mode_and_prepared_prompt(
        cx: &mut TestAppContext,
    ) {
        let (dir, store) = temp_store();
        let file = dir.path().join("spec.txt");
        std::fs::write(&file, "attachment payload").unwrap();

        let session_a = test_conversation(cx, store.clone());
        let session_b = test_conversation(cx, store.clone());

        session_a
            .update(cx, |view, _, cx| {
                view.toggle_mode("plan", cx);
                view.input.update(cx, |i, cx| {
                    i.set_text("/plan Review @mcp/docs carefully".into(), cx)
                });
                view.settings.prepared_prompt =
                    Some("MCP context: docs\n\nReview @mcp/docs carefully".into());
                view.attachments.push(file.clone());
                assert!(view.stash_current_prompt(cx));
                assert!(view.input.read(cx).content.is_empty());
                assert!(view.attachments.is_empty());
                assert!(!view.settings.plan);
                assert!(view.settings.prepared_prompt.is_none());
            })
            .unwrap();

        // Remove original file to verify snapshot was retained.
        std::fs::remove_file(&file).unwrap();

        session_b
            .update(cx, |view, window, cx| {
                assert!(view.pop_prompt_stash(window, cx));
                assert_eq!(
                    view.input.read(cx).content.as_ref(),
                    "/plan Review @mcp/docs carefully"
                );
                assert!(view.settings.plan);
                assert_eq!(
                    view.settings.prepared_prompt.as_deref(),
                    Some("MCP context: docs\n\nReview @mcp/docs carefully")
                );
                assert_eq!(view.attachments.len(), 1);
                assert_eq!(
                    std::fs::read_to_string(&view.attachments[0]).unwrap(),
                    "attachment payload"
                );
                assert_eq!(view.prompt_stash_count, 0);
            })
            .unwrap();
    }

    #[gpui::test]
    fn restoring_into_non_empty_composer_auto_stashes_current_input(cx: &mut TestAppContext) {
        let (_dir, store) = temp_store();
        let window = test_conversation(cx, store.clone());

        window
            .update(cx, |view, window, cx| {
                view.input
                    .update(cx, |i, cx| i.set_text("first stashed".into(), cx));
                assert!(view.stash_current_prompt(cx));

                view.input
                    .update(cx, |i, cx| i.set_text("work in progress".into(), cx));
                assert!(view.pop_prompt_stash(window, cx));

                assert_eq!(view.input.read(cx).content.as_ref(), "first stashed");
                assert_eq!(view.prompt_stash_count, 1);

                // Popping again brings back the auto-stashed work in progress.
                assert!(view.pop_prompt_stash(window, cx));
                assert_eq!(view.input.read(cx).content.as_ref(), "work in progress");
                assert_eq!(view.prompt_stash_count, 1);
            })
            .unwrap();
    }

    #[gpui::test]
    fn missing_attachment_is_skipped_with_non_blocking_status(cx: &mut TestAppContext) {
        let (dir, store) = temp_store();
        let keep = dir.path().join("keep.txt");
        let gone = dir.path().join("gone.txt");
        std::fs::write(&keep, "still here").unwrap();
        std::fs::write(&gone, "will vanish").unwrap();

        let window = test_conversation(cx, store.clone());
        let entry_id = window
            .update(cx, |view, _, cx| {
                view.input
                    .update(cx, |i, cx| i.set_text("keep my text".into(), cx));
                view.attachments.push(keep.clone());
                view.attachments.push(gone.clone());
                assert!(view.stash_current_prompt(cx));
                locked(&view.store).unwrap().prompt_stash().unwrap().entries[0]
                    .id
                    .clone()
            })
            .unwrap();

        // Simulate external deletion of one snapshot file.
        let stash = locked(&store).unwrap().prompt_stash().unwrap();
        std::fs::remove_file(&stash.entries[0].attachments[1]).unwrap();

        window
            .update(cx, |view, window, cx| {
                assert!(view.restore_stashed_entry(&entry_id, Some(window), cx));
                assert_eq!(view.input.read(cx).content.as_ref(), "keep my text");
                assert_eq!(view.attachments.len(), 1);
                assert_eq!(
                    std::fs::read_to_string(&view.attachments[0]).unwrap(),
                    "still here"
                );
                assert!(view.status.contains("Skipped 1 missing attachment"));
            })
            .unwrap();
    }

    #[gpui::test]
    fn picker_keyboard_navigation_delete_restore_and_escape(cx: &mut TestAppContext) {
        let (_dir, store) = temp_store();
        let window = test_conversation(cx, store.clone());

        window
            .update(cx, |view, window, cx| {
                for text in ["oldest", "middle", "newest"] {
                    view.input.update(cx, |i, cx| i.set_text(text.into(), cx));
                    assert!(view.stash_current_prompt(cx));
                }
                assert_eq!(view.prompt_stash_count, 3);
                view.toggle_prompt_stash_picker(window, cx);
                assert!(view.prompt_stash_picker.is_some());
            })
            .unwrap();
        cx.run_until_parked();

        // Down moves to index 1 ("middle"), Backspace deletes it.
        cx.simulate_keystrokes(window.into(), "down");
        cx.run_until_parked();
        window
            .update(cx, |view, _, cx| {
                assert_eq!(
                    view.prompt_stash_picker
                        .as_ref()
                        .unwrap()
                        .read(cx)
                        .active_index(),
                    1
                );
            })
            .unwrap();

        cx.simulate_keystrokes(window.into(), "backspace");
        cx.run_until_parked();
        window
            .update(cx, |view, _, _| {
                assert_eq!(view.prompt_stash_count, 2);
            })
            .unwrap();

        // Enter restores the currently selected entry (now index 1 = "oldest").
        cx.simulate_keystrokes(window.into(), "enter");
        cx.run_until_parked();
        window
            .update(cx, |view, window, cx| {
                assert!(view.prompt_stash_picker.is_none());
                assert_eq!(view.input.read(cx).content.as_ref(), "oldest");
                assert_eq!(view.prompt_stash_count, 1);

                // Reopen picker and Escape closes it without restoring.
                view.toggle_prompt_stash_picker(window, cx);
                assert!(view.prompt_stash_picker.is_some());
            })
            .unwrap();
        cx.run_until_parked();

        cx.simulate_keystrokes(window.into(), "escape");
        cx.run_until_parked();
        window
            .update(cx, |view, _, cx| {
                assert!(view.prompt_stash_picker.is_none());
                assert_eq!(view.input.read(cx).content.as_ref(), "oldest");
            })
            .unwrap();
    }

    #[gpui::test]
    fn composer_shortcuts_stash_and_toggle_picker(cx: &mut TestAppContext) {
        let (_dir, store) = temp_store();
        let window = test_conversation(cx, store.clone());

        window
            .update(cx, |view, window, cx| {
                view.input
                    .update(cx, |i, cx| i.set_text("shortcut prompt".into(), cx));
                window.focus(&view.input.focus_handle(cx), cx);
            })
            .unwrap();
        cx.run_until_parked();

        // Alt+S stashes the prompt.
        cx.simulate_keystrokes(window.into(), "alt-s");
        cx.run_until_parked();
        window
            .update(cx, |view, _, cx| {
                assert!(view.input.read(cx).content.is_empty());
                assert_eq!(view.prompt_stash_count, 1);
            })
            .unwrap();

        // Alt+Shift+S opens the stash picker.
        cx.simulate_keystrokes(window.into(), "alt-shift-s");
        cx.run_until_parked();
        window
            .update(cx, |view, _, _| {
                assert!(view.prompt_stash_picker.is_some());
            })
            .unwrap();
    }
}
