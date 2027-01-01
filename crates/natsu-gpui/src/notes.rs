//! The desktop Notes split view, backed by the same notes and image assets.
mod preview;

use crate::{
    explorer::DraggedFile,
    input::{self, Input},
    popover::{Anchor, AnchorSlot, popover},
    runtime::{Database, locked},
    theme::*,
};
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, ExternalPaths, FocusHandle,
    Focusable, FontWeight, MouseButton, Role, Subscription, Task, Window, div, prelude::*, px,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::notes::{self, Note};
use std::{collections::HashMap, path::PathBuf, time::Duration};

pub(crate) enum Event {
    Close,
    OpenSource(i64),
    AddToChat(Note),
}

pub(crate) struct Notes {
    store: Database,
    notes: Vec<Note>,
    selected: Option<String>,
    query: Entity<Input>,
    title: Entity<Input>,
    body: Entity<Input>,
    tag: Entity<Input>,
    project_query: Entity<Input>,
    project_anchor: AnchorSlot,
    project_open: bool,
    cwd: String,
    projects: Vec<String>,
    appearances: HashMap<String, natsu_core::project_appearance::ProjectAppearance>,
    source: bool,
    modes: HashMap<String, bool>,
    document: Option<Entity<preview::Preview>>,
    dirty: bool,
    revision: u64,
    loading: bool,
    error: Option<String>,
    debounce: Option<Task<()>>,
    image_busy: bool,
    image_drag: bool,
    list_width: f32,
    resize: Option<(f32, f32)>,
    resize_focus: FocusHandle,
    resize_anchor: AnchorSlot,
    resize_popover_open: bool,
    resize_dragged: bool,
    viewport_width: f32,
    blurs_bound: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Event> for Notes {}
impl Focusable for Notes {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.query.focus_handle(cx)
    }
}

impl Notes {
    pub(crate) fn new(store: Database, cx: &mut Context<Self>) -> Self {
        let query =
            cx.new(|cx| Input::field(tr("Filter notes"), tr("Filter notes"), content(0.4), cx));
        query.update(cx, |input, _| input.set_font_size(12.));
        let title = cx.new(|cx| {
            let mut input = Input::field(tr("Note title"), tr("Untitled"), content(0.35), cx);
            input.set_font_size(20.);
            input.set_max_chars(notes::MAX_TITLE);
            input
        });
        let body = cx.new(|cx| {
            let mut input = Input::editor(cx);
            input.set_font_size(13.);
            input.set_editor_path("note.md".into());
            input.set_max_chars(notes::MAX_BODY);
            input
        });
        let tag = cx.new(|cx| {
            let mut input = Input::field(tr("Add note tag"), tr("Add tag…"), content(0.35), cx);
            input.set_font_size(11.);
            input.set_max_chars(notes::MAX_TAG_LENGTH + 1);
            input
        });
        let project_query =
            cx.new(|cx| Input::field(tr("Find project"), tr("Find project…"), content(0.4), cx));
        let subscriptions = vec![
            cx.subscribe(&query, |_, _, _: &input::Changed, cx| cx.notify()),
            cx.subscribe(&title, |this, _, _: &input::Changed, cx| this.edited(cx)),
            cx.subscribe(&body, |this, _, _: &input::Changed, cx| {
                this.highlight_source(cx);
                this.edited(cx);
            }),
            cx.subscribe(&body, |this, _, event: &input::Rejected, cx| {
                this.error = Some(event.0.into());
                cx.notify();
            }),
            cx.subscribe(&tag, |this, _, _: &input::Changed, cx| {
                if this.tag.read(cx).content.ends_with(',') {
                    this.add_tag(cx);
                }
            }),
            cx.subscribe(&tag, |this, _, _: &input::Submitted, cx| this.add_tag(cx)),
            cx.subscribe(&title, |this, _, _: &input::Submitted, cx| this.flush(cx)),
            cx.subscribe(&project_query, |_, _, _: &input::Changed, cx| cx.notify()),
        ];
        let mut this = Self {
            store,
            notes: Vec::new(),
            selected: None,
            query,
            title,
            body,
            tag,
            project_query,
            project_anchor: AnchorSlot::default(),
            project_open: false,
            cwd: String::new(),
            projects: Vec::new(),
            appearances: HashMap::new(),
            source: false,
            modes: HashMap::new(),
            document: None,
            dirty: false,
            revision: 0,
            loading: true,
            error: None,
            debounce: None,
            image_busy: false,
            image_drag: false,
            list_width: Self::LIST_WIDTH_DEFAULT,
            resize: None,
            resize_focus: cx.focus_handle().tab_stop(true),
            resize_anchor: AnchorSlot::default(),
            resize_popover_open: false,
            resize_dragged: false,
            viewport_width: 1280.,
            blurs_bound: false,
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        this
    }

    const LIST_WIDTH_MIN: f32 = 240.;
    const LIST_WIDTH_MAX: f32 = 420.;
    const LIST_WIDTH_DEFAULT: f32 = 280.;

    pub(crate) fn list_width_limits(viewport_width: f32) -> (f32, f32) {
        let max = Self::LIST_WIDTH_MAX
            .min(viewport_width * 0.5)
            .max(Self::LIST_WIDTH_MIN);
        (Self::LIST_WIDTH_MIN, max)
    }

    fn list_width_metrics(
        &self,
        viewport_width: f32,
    ) -> crate::accessible_splitter::SplitterMetrics {
        let (min, max) = Self::list_width_limits(viewport_width);
        crate::accessible_splitter::SplitterMetrics::pixels(
            self.list_width.clamp(min, max),
            min,
            max,
            Self::LIST_WIDTH_DEFAULT,
            false,
        )
    }

    pub(crate) fn set_list_width(
        &mut self,
        width: f32,
        viewport_width: f32,
        cx: &mut Context<Self>,
    ) -> f32 {
        let (min, max) = Self::list_width_limits(viewport_width);
        let next = width.clamp(min, max).round();
        self.list_width = next;
        cx.notify();
        next
    }

    pub(crate) fn step_list_width(
        &mut self,
        action: crate::accessible_splitter::SplitterAction,
        viewport_width: f32,
        cx: &mut Context<Self>,
    ) -> f32 {
        let metrics = self.list_width_metrics(viewport_width);
        let next = crate::accessible_splitter::apply_splitter_action(metrics, action, true);
        self.list_width = next;
        cx.notify();
        next
    }

    pub(crate) fn set_appearances(
        &mut self,
        appearances: HashMap<String, natsu_core::project_appearance::ProjectAppearance>,
        cx: &mut Context<Self>,
    ) {
        self.appearances = appearances;
        cx.notify();
    }

    fn project_mark(&self, path: &str, side: f32) -> AnyElement {
        crate::project_settings::project_icon(
            &self.appearances.get(path).cloned().unwrap_or_default(),
            &project_name(path),
            side,
        )
    }

    fn highlight_source(&self, cx: &mut Context<Self>) {
        let text = self.body.read(cx).content.clone();
        let mut at = 0;
        let mut analysis = crate::editor_analysis::Analysis::default();
        for line in text.split_inclusive('\n') {
            let start = at;
            at += line.len();
            let trimmed = line.trim_start_matches(' ');
            let count = trimmed.bytes().take_while(|byte| *byte == b'#').count();
            if line.len() - trimmed.len() <= 3
                && (1..=6).contains(&count)
                && trimmed[count..].starts_with(char::is_whitespace)
            {
                analysis.tokens.push(crate::editor_analysis::Token {
                    from: start,
                    to: at - usize::from(line.ends_with('\n')),
                    kind: "var(--color-markdown-heading)".into(),
                });
            }
        }
        self.body
            .update(cx, |input, cx| input.set_editor_analysis(analysis, cx));
    }

    pub(crate) fn set_context(
        &mut self,
        cwd: String,
        projects: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.cwd = cwd;
        self.projects = projects;
        cx.notify();
    }

    /// How many notes the list holds, once it has loaded.
    pub(crate) fn count(&self) -> Option<usize> {
        (!self.loading).then_some(self.notes.len())
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.flush(cx);
        if self.dirty {
            return;
        }
        let revision = self.revision;
        let store = self.store.clone();
        let work = cx
            .background_executor()
            .spawn(async move { locked(&store)?.list_notes() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                if this.revision != revision {
                    return;
                }
                match result {
                    Ok(mut notes) => {
                        // Preserve edits made while the refresh was in flight.
                        if this.dirty
                            && let Some(draft) = this.draft(cx)
                        {
                            notes.retain(|note| note.id != draft.id);
                            notes.insert(0, draft);
                        }
                        this.notes = notes;
                        let next = this
                            .selected
                            .clone()
                            .filter(|id| this.notes.iter().any(|note| &note.id == id))
                            .or_else(|| this.notes.first().map(|note| note.id.clone()));
                        if !this.dirty || next != this.selected || this.document.is_none() {
                            this.load_selection(next, cx);
                        }
                        this.error = None;
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn draft(&self, cx: &App) -> Option<Note> {
        let mut note = self
            .notes
            .iter()
            .find(|note| Some(&note.id) == self.selected.as_ref())?
            .clone();
        note.title = self.title.read(cx).content.to_string();
        note.body = self.body.read(cx).content.to_string();
        Some(note)
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        self.error = None;
        self.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let _ = this.update(cx, |this, cx| this.persist(false, cx));
        }));
        cx.notify();
    }

    /// Serializing at the editor boundary means a delayed save never overwrites
    /// a newer edit or resurrects a deleted note.
    pub(crate) fn flush(&mut self, cx: &mut Context<Self>) {
        self.add_tag(cx);
        self.persist(true, cx);
    }

    fn persist(&mut self, finalize: bool, cx: &mut Context<Self>) {
        self.debounce = None;
        let Some(mut draft) = self.draft(cx) else {
            return;
        };
        let saved_title = self
            .notes
            .iter()
            .find(|note| note.id == draft.id)
            .map(|note| note.title.clone())
            .unwrap_or_default();
        if !self.dirty && !(finalize && (draft.slug_pending || draft.title != saved_title)) {
            return;
        }
        self.dirty = true;
        if draft.title.trim().is_empty() {
            draft.title = if finalize {
                notes::title(&draft.body)
            } else {
                saved_title
            };
        }
        let result =
            locked(&self.store).and_then(|store| store.upsert_note(&draft.upsert(finalize)));
        match result {
            Ok(saved) => {
                self.revision = self.revision.wrapping_add(1);
                if finalize {
                    self.title
                        .update(cx, |input, cx| input.set_text(saved.title.clone(), cx));
                }
                self.notes.retain(|note| note.id != saved.id);
                self.notes.push(saved);
                self.notes
                    .sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
                self.dirty = false;
                self.error = None;
            }
            Err(error) => {
                self.error = Some(tr_fmt("Could not save note: {error}", &[("error", &error)]))
            }
        }
        cx.notify();
    }

    fn select(&mut self, id: String, cx: &mut Context<Self>) {
        if self.selected.as_ref() == Some(&id) {
            return;
        }
        self.flush(cx);
        if self.dirty {
            return;
        }
        self.load_selection(Some(id), cx);
    }

    fn load_selection(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.project_open = false;
        self.selected = id;
        self.dirty = false;
        let note = self
            .notes
            .iter()
            .find(|note| Some(&note.id) == self.selected.as_ref())
            .cloned();
        self.title.update(cx, |input, cx| {
            input.set_text(
                note.as_ref()
                    .map(|note| note.title.clone())
                    .unwrap_or_default(),
                cx,
            )
        });
        self.body.update(cx, |input, cx| {
            input.set_text(
                note.as_ref()
                    .map(|note| note.body.clone())
                    .unwrap_or_default(),
                cx,
            )
        });
        self.highlight_source(cx);
        self.body
            .update(cx, |input, cx| input.set_word_wrap(true, cx));
        self.tag
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.source = note.as_ref().is_some_and(|note| {
            self.modes
                .get(&note.id)
                .copied()
                .unwrap_or(note.body.trim().is_empty() && note.title == "Untitled")
        });
        self.update_preview(cx);
        cx.notify();
    }

    fn update_preview(&mut self, cx: &mut Context<Self>) {
        self.document = self.draft(cx).map(|note| {
            cx.new(|_| {
                preview::Preview::new(
                    &note.body,
                    note.source_cwd.as_deref().unwrap_or(&self.cwd),
                    &self.store,
                )
            })
        });
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush(cx);
        if self.dirty {
            return;
        }
        let result =
            locked(&self.store).and_then(|store| store.create_note(Some(self.cwd.clone())));
        match result {
            Ok(note) => {
                self.revision = self.revision.wrapping_add(1);
                let id = note.id.clone();
                self.notes.insert(0, note);
                self.query
                    .update(cx, |input, cx| input.set_text(String::new(), cx));
                self.load_selection(Some(id), cx);
                window.focus(&self.body.focus_handle(cx), cx);
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note) = self.draft(cx) else {
            return;
        };
        let title = if note.title.trim().is_empty() {
            notes::title(&note.body)
        } else {
            note.title
        };
        let answer = window.prompt(
            gpui::PromptLevel::Critical,
            &tr_fmt("Delete “{title}”?", &[("title", &title)]),
            Some(tr("This note will be permanently deleted.")),
            &[
                gpui::PromptButton::cancel(tr("Cancel")),
                gpui::PromptButton::new(tr("Delete")),
            ],
            cx,
        );
        let id = note.id;
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(1) {
                let _ = this.update(cx, |this, cx| this.delete(id, cx));
            }
        })
        .detach();
    }

    fn delete(&mut self, id: String, cx: &mut Context<Self>) {
        let result = locked(&self.store).and_then(|store| store.delete_note(&id));
        match result {
            Ok(()) => {
                self.revision = self.revision.wrapping_add(1);
                self.notes.retain(|note| note.id != id);
                self.modes.remove(&id);
                // A different note may now own the editor and its pending save.
                if self.selected.as_ref() == Some(&id) {
                    self.debounce = None;
                    self.load_selection(self.notes.first().map(|note| note.id.clone()), cx);
                }
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    fn add_tag(&mut self, cx: &mut Context<Self>) {
        let text = self
            .tag
            .read(cx)
            .content
            .trim()
            .trim_end_matches(',')
            .to_owned();
        if text.is_empty() {
            return;
        }
        self.tag
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        if let Some(note) = self
            .notes
            .iter_mut()
            .find(|note| Some(&note.id) == self.selected.as_ref())
        {
            let tags = notes::normalize_tags(&[note.tags.clone(), vec![text]].concat());
            if tags != note.tags {
                note.tags = tags;
                self.edited(cx);
            }
        }
    }

    fn remove_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        if let Some(note) = self
            .notes
            .iter_mut()
            .find(|note| Some(&note.id) == self.selected.as_ref())
        {
            note.tags.retain(|saved| saved != tag);
            self.edited(cx);
        }
    }

    fn move_project(&mut self, path: String, cx: &mut Context<Self>) {
        if let Some(note) = self
            .notes
            .iter_mut()
            .find(|note| Some(&note.id) == self.selected.as_ref())
        {
            note.source_cwd = Some(path);
            self.revision = self.revision.wrapping_add(1);
            self.dirty = true;
            self.persist(false, cx);
            self.update_preview(cx);
        }
        self.project_open = false;
        cx.notify();
    }

    fn add_images(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() || self.image_busy {
            return;
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        let range = if self.source {
            self.body.read(cx).selection_range()
        } else {
            let length = self.body.read(cx).content.len();
            length..length
        };
        let store = self.store.clone();
        self.image_busy = true;
        self.image_drag = false;
        let work = cx.background_executor().spawn(async move {
            let store = locked(&store)?;
            let mut images = Vec::new();
            let mut failure = None;
            for path in paths {
                match store.save_note_image(&id, &path) {
                    Ok(image) => images.push(image),
                    Err(error) => failure = Some(error),
                }
            }
            if images.is_empty() {
                return Err(failure
                    .unwrap_or_else(|| tr("Drop a PNG, JPG, GIF, WebP, or SVG image.").into()));
            }
            Ok((id, images))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.image_busy = false;
                match result {
                    Ok((id, images)) => {
                        let block = images
                            .iter()
                            .map(notes::image_markdown)
                            .collect::<Vec<_>>()
                            .join("\n\n");
                        if this.selected.as_deref() == Some(&id) {
                            let text = this.body.read(cx).content.to_string();
                            let from = range.start.min(text.len());
                            let to = range.end.max(from).min(text.len());
                            let range = if text.is_char_boundary(from) && text.is_char_boundary(to)
                            {
                                from..to
                            } else {
                                text.len()..text.len()
                            };
                            let before = &text[..range.start];
                            let after = &text[range.end..];
                            let leading = if before.is_empty() || before.ends_with("\n\n") {
                                ""
                            } else if before.ends_with('\n') {
                                "\n"
                            } else {
                                "\n\n"
                            };
                            let trailing = if after.is_empty() || after.starts_with("\n\n") {
                                ""
                            } else if after.starts_with('\n') {
                                "\n"
                            } else {
                                "\n\n"
                            };
                            let insert = format!("{leading}{block}{trailing}");
                            let cursor = leading.len() + block.len();
                            this.body.update(cx, |input, cx| {
                                input.replace_bytes(range, &insert, cursor, cx)
                            });
                            this.edited(cx);
                            this.update_preview(cx);
                            if this.source {
                                window.focus(&this.body.focus_handle(cx), cx);
                            }
                        } else if let Some(note) = this.notes.iter_mut().find(|note| note.id == id)
                        {
                            this.revision = this.revision.wrapping_add(1);
                            // Finish a drop on its original note after navigation.
                            note.body = format!(
                                "{}{}{}",
                                note.body,
                                if note.body.is_empty() || note.body.ends_with("\n\n") {
                                    ""
                                } else {
                                    "\n\n"
                                },
                                block
                            );
                            let update = note.upsert(false);
                            if let Err(error) =
                                locked(&this.store).and_then(|store| store.upsert_note(&update))
                            {
                                this.error = Some(error);
                            }
                        }
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn project_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.project_query.read(cx).content.to_lowercase();
        let mut projects = self.projects.clone();
        if notes::is_project(&self.cwd) {
            projects.insert(0, self.cwd.clone());
        }
        for note in &self.notes {
            if let Some(path) = note
                .source_cwd
                .as_ref()
                .filter(|path| notes::is_project(path))
            {
                projects.push(path.clone());
            }
        }
        let mut seen = std::collections::HashSet::new();
        projects.retain(|path| seen.insert(path.clone()) && path.to_lowercase().contains(&query));
        let weak = cx.weak_entity();
        popover(
            "note-project-picker",
            Anchor::Slot(self.project_anchor.clone()),
        )
        .width(300.)
        .max_height(340.)
        .on_dismiss(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.project_open = false;
                cx.notify();
            });
        })
        .child(
            div()
                .p_2()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().px_2().py_1().child(self.project_query.clone()))
                .child(
                    div()
                        .id("note-no-project")
                        .role(Role::Button)
                        .aria_label(tr("No project"))
                        .px_2()
                        .py_1p5()
                        .rounded_md()
                        .text_size(px(12.))
                        .hover(|style| style.bg(content(0.08)))
                        .child(tr("No project"))
                        .on_click(cx.listener(|this, _, _, cx| this.move_project("~".into(), cx))),
                )
                .child(
                    div()
                        .id("note-project-results")
                        .min_h_0()
                        .overflow_y_scroll()
                        .children(projects.into_iter().enumerate().map(|(ix, path)| {
                            let name = project_name(&path);
                            div()
                                .id(("note-project", ix))
                                .role(Role::Button)
                                .aria_label(path.clone())
                                .px_2()
                                .py_1p5()
                                .rounded_md()
                                .text_size(px(12.))
                                .hover(|style| style.bg(content(0.08)))
                                .child(name)
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(10.))
                                        .text_color(content(0.4))
                                        .child(path.clone()),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.move_project(path.clone(), cx)
                                }))
                        })),
                ),
        )
        .into_any_element()
    }

    fn detail(&mut self, note: Note, cx: &mut Context<Self>) -> AnyElement {
        let body = note.body.clone();
        let source = note.source_session_id.clone();
        let can_add = !body.trim().is_empty();
        let project = div()
            .relative()
            .id("note-move-project")
            .role(Role::Button)
            .aria_label(tr("Move note to project"))
            .rounded_md()
            .px_1p5()
            .py_1()
            .hover(|style| style.bg(content(0.08)))
            .child(self.project_anchor.probe())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        note.source_cwd
                            .as_deref()
                            .map(|path| self.project_mark(path, 12.))
                            .unwrap_or_else(|| icon("folder", 12.).into_any_element()),
                    )
                    .child(
                        note.project_name()
                            .unwrap_or_else(|| tr("No project").into()),
                    )
                    .child(icon("chevron-down", 11.)),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.project_open = !this.project_open;
                if this.project_open {
                    this.project_query
                        .update(cx, |input, cx| input.set_text(String::new(), cx));
                    window.focus(&this.project_query.focus_handle(cx), cx);
                }
                cx.notify();
            }));
        let tags = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .text_size(px(11.))
            .child(div().mr(px(2.)).text_color(content(0.45)).child(tr("Tags")))
            .children(note.tags.iter().enumerate().map(|(ix, tag)| {
                let tag = tag.clone();
                div()
                    .h(px(24.))
                    .max_w(px(192.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded_md()
                    .bg(content(0.08))
                    .pl_2()
                    .pr_1()
                    .text_color(content(0.7))
                    .child(div().truncate().child(format!("#{tag}")))
                    .child(
                        div()
                            .id(("remove-note-tag", ix))
                            .role(Role::Button)
                            .aria_label(tr_fmt("Remove #{tag}", &[("tag", &tag)]))
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .hover(|style| style.bg(content(0.1)))
                            .child(icon("close", 10.))
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_tag(&tag, cx))),
                    )
            }))
            .when(note.tags.len() < notes::MAX_TAGS, |d| {
                d.child(div().min_w(px(80.)).flex_1().child(self.tag.clone()))
            });
        // Solid ink on the inverted fill: dark text on a light button in dark
        // mode, light text on a dark one in light mode.
        let mut ink = shell_fill();
        ink.a = 1.;
        let danger: gpui::Hsla = gpui::rgb(0xf87171).into();
        let actions = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child(
                div()
                    .id("note-add-to-chat")
                    .role(Role::Button)
                    .aria_label(tr("Add to chat"))
                    .h(px(28.))
                    .px_3()
                    .rounded_md()
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .bg(content(1.))
                    .text_color(ink)
                    .map(|d| {
                        if can_add {
                            d.cursor_pointer()
                                .hover(move |s| s.bg(content(0.85)).text_color(ink))
                        } else {
                            d.opacity(0.4)
                        }
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if can_add {
                            this.flush(cx);
                            if !this.dirty
                                && let Some(note) = this.draft(cx)
                            {
                                cx.emit(Event::AddToChat(note));
                            }
                        }
                    }))
                    .child(tr("Add to chat")),
            )
            .child(
                div()
                    .id("delete-note")
                    .debug_selector(|| "delete-note".into())
                    .role(Role::Button)
                    .aria_label(tr("Delete note"))
                    .h(px(28.))
                    .px_3()
                    .rounded_md()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(danger)
                    .cursor_pointer()
                    .hover(|style| style.bg(content(0.08)))
                    .child(icon("trash", 14.).text_color(danger))
                    .child(tr("Delete"))
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_delete(window, cx))),
            )
            .when_some(source, |d, source| {
                d.child(
                    div()
                        .id("note-source-session")
                        .role(Role::Button)
                        .aria_label(tr("Open source conversation"))
                        .rounded_md()
                        .px_2()
                        .py_1()
                        .text_size(px(12.))
                        .text_color(content(0.5))
                        .hover(|style| style.bg(content(0.08)))
                        .child(tr("Source conversation"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.flush(cx);
                            if this.dirty {
                                return;
                            }
                            if let Some(id) = locked(&this.store)
                                .ok()
                                .and_then(|store| store.resolve_existing_session_id(&source))
                            {
                                cx.emit(Event::OpenSource(id));
                            } else {
                                this.error =
                                    Some(tr("Source conversation no longer exists.").into());
                                cx.notify();
                            }
                        })),
                )
            })
            .child(
                icon_button("copy-note", tr("Copy note"), "response-copy").on_click(
                    move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(body.clone())),
                ),
            );
        let tabs = div()
            .id("note-sections")
            .role(Role::TabList)
            .aria_label(tr("Note sections"))
            .h(px(36.))
            .flex()
            .items_stretch()
            .gap_4()
            .border_b_1()
            .border_color(content(0.07))
            .children(
                [(false, tr("Preview")), (true, tr("Source"))].map(|(source, label)| {
                    div()
                        .id(if source {
                            "note-source"
                        } else {
                            "note-preview"
                        })
                        .role(Role::Tab)
                        .aria_label(label)
                        .aria_selected(self.source == source)
                        .flex()
                        .items_center()
                        .text_size(px(12.))
                        .text_color(content(if self.source == source { 1. } else { 0.5 }))
                        .when(self.source == source, |d| {
                            d.border_b_2().border_color(content(1.))
                        })
                        .hover(|style| style.text_color(content(1.)))
                        .child(label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.source = source;
                            if let Some(id) = &this.selected {
                                this.modes.insert(id.clone(), source);
                            }
                            if source {
                                window.focus(&this.body.focus_handle(cx), cx);
                            } else {
                                this.flush(cx);
                                this.update_preview(cx);
                            }
                            cx.notify();
                        }))
                }),
            );
        let editor = div()
            .id("note-image-drop-zone")
            .relative()
            .min_h(px(448.))
            .rounded_lg()
            .border_1()
            .border_color(if self.image_drag {
                accent_color()
            } else {
                content(0.)
            })
            .on_drag_move::<ExternalPaths>(cx.listener(
                |this, event: &gpui::DragMoveEvent<ExternalPaths>, _, cx| {
                    this.image_drag = event.bounds.contains(&event.event.position);
                    cx.notify();
                },
            ))
            .on_drag_move::<DraggedFile>(cx.listener(
                |this, event: &gpui::DragMoveEvent<DraggedFile>, _, cx| {
                    this.image_drag = event.bounds.contains(&event.event.position);
                    cx.notify();
                },
            ))
            .on_file_drop_exit(cx.listener(|this, _, _, cx| {
                this.image_drag = false;
                cx.notify();
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_images(paths.paths().to_vec(), cx)
            }))
            .on_drop(cx.listener(|this, file: &DraggedFile, _, cx| {
                this.add_images(vec![file.0.clone()], cx)
            }))
            .when(self.source, |d| {
                d.h(px((self.body.read(cx).editor_line_count() as f32 * 20.
                    + 16.)
                    .clamp(448., 2000.)))
                    .child(self.body.clone())
            })
            .when(!self.source, |d| {
                d.when_some(self.document.clone(), |d, preview| d.child(preview))
            })
            .when(self.image_drag || self.image_busy, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded_lg()
                        .bg(pane_fill().opacity(0.9))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.))
                        .text_color(content(0.7))
                        .child(if self.image_busy {
                            tr("Adding images…")
                        } else {
                            tr("Drop images here")
                        }),
                )
            });
        div()
            .id("note-detail")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(px(20.))
                    .w_full()
                    .max_w(px(1024.))
                    .mx_auto()
                    .p(px(32.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(px(12.))
                                    .text_color(content(0.5))
                                    .child(icon("note", 14.))
                                    .child(tr("Note"))
                                    .child(div().min_w_0().truncate().child(note.slug.clone()))
                                    .child(project),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(content(0.5))
                                    .child(tr_fmt(
                                        "Updated {time}",
                                        &[("time", &relative_time(note.updated_at))],
                                    )),
                            )
                            .child(tags)
                            .child(actions),
                    )
                    .child(tabs)
                    .child(editor),
            )
            .into_any_element()
    }
}

impl gpui::Render for Notes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.blurs_bound {
            self.blurs_bound = true;
            self._subscriptions.push(cx.on_blur(
                &self.title.focus_handle(cx),
                window,
                |this, _, cx| this.flush(cx),
            ));
            self._subscriptions.push(cx.on_blur(
                &self.tag.focus_handle(cx),
                window,
                |this, _, cx| this.add_tag(cx),
            ));
        }
        if !cx.has_active_drag() {
            self.image_drag = false;
        }
        let query = self.query.read(cx).content.to_string();
        let visible: Vec<_> = self
            .notes
            .iter()
            .filter(|note| note.matches(&query))
            .cloned()
            .collect();
        let list = div().relative().w(px(self.list_width)).h_full().flex_shrink_0().min_h_0().flex().flex_col().border_r_1().border_color(content(0.07))
            .child(div().h(px(36.)).flex_shrink_0().px_2().flex().items_center().gap_1().border_b_1().border_color(content(0.07)).child(icon("search", 12.))
                .child(div().flex_1().min_w_0().child(self.query.clone()))
                .child(icon_button("create-note", tr("New note"), "plus").on_click(cx.listener(|this, _, window, cx| this.create(window, cx)))))
            .child(div().id("notes-list").role(Role::ListBox).aria_label(tr("Saved notes")).flex_1().min_h_0().overflow_y_scroll().p(px(6.))
                .when(visible.is_empty(), |d| d.child(div().px_1p5().py_2().text_size(px(12.)).text_color(content(0.5)).child(if self.loading { tr("Loading notes…") } else if !query.trim().is_empty() { tr("No matching notes") } else { tr("No notes yet. Save a turn from the transcript, or create one here.") })))
                .children(visible.iter().enumerate().map(|(ix, note)| {
                    let id = note.id.clone();
                    let active = self.selected.as_ref() == Some(&id);
                    let preview = note.preview();
                    div().id(("saved-note", ix)).role(Role::Button).aria_label(note.title.clone()).aria_selected(active).mb(px(2.)).px(px(10.)).py_2().rounded_md().text_color(content(0.8)).hover(|style| style.bg(content(0.05))).when(active, |d| d.bg(content(0.1)))
                        .child(div().flex().items_center().gap_2().text_size(px(11.)).text_color(content(0.45))
                            .child(div().flex_1().truncate().when_some(note.project_name(), |d, name| d.child(div().flex().items_center().gap_1p5().child(self.project_mark(note.source_cwd.as_deref().unwrap_or(""), 12.)).child(name))))
                            .child(relative_time(note.updated_at)))
                        .child(div().mt_1().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(content(1.)).child(note.title.clone()))
                        .when(!preview.is_empty(), |d| d.child(div().mt_1().truncate().text_size(px(12.)).text_color(content(0.45)).child(preview)))
                        .when(!note.tags.is_empty(), |d| d.child(div().mt_1p5().flex().items_center().gap_1().overflow_hidden()
                            .children(note.tags.iter().take(3).map(|tag| div().max_w(px(96.)).truncate().rounded_sm().bg(content(0.08)).px_1p5().py(px(2.)).text_size(px(10.)).text_color(content(0.55)).child(format!("#{tag}"))))
                            .when(note.tags.len() > 3, |d| d.child(div().text_size(px(10.)).text_color(content(0.4)).child(format!("+{}", note.tags.len() - 3))))))
                        .on_click(cx.listener(move |this, _, _, cx| this.select(id.clone(), cx)))
                })))
            .child({
                let viewport_width = window.viewport_size().width.as_f32();
                self.viewport_width = viewport_width;
                let metrics = self.list_width_metrics(viewport_width);
                let entity = cx.entity();
                crate::accessible_splitter::AccessibleSplitter::new(
                    "resize-notes-list",
                    tr("Resize notes list"),
                    crate::accessible_splitter::SplitterOrientation::Vertical,
                    metrics,
                    &self.resize_focus,
                    &self.resize_anchor,
                    move |action, window, cx| {
                        entity.update(cx, |this, cx| {
                            this.step_list_width(action, window.viewport_size().width.as_f32(), cx);
                        });
                    },
                )
                .into_div()
                .debug_selector(|| "resize-notes-list".into())
                .absolute()
                .top_0()
                .bottom_0()
                .right(px(-3.))
                .w(px(6.))
                .child(crate::accessible_splitter::resize_border(
                    true,
                    self.resize.is_some() || self.resize_focus.is_focused(window),
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                        this.resize_dragged = false;
                        if event.click_count == 2 {
                            this.resize_popover_open = false;
                            this.step_list_width(
                                crate::accessible_splitter::SplitterAction::Reset,
                                window.viewport_size().width.as_f32(),
                                cx,
                            );
                        } else {
                            this.resize = Some((event.position.x.as_f32(), this.list_width));
                            cx.notify();
                        }
                    }),
                )
                .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                    if event.click_count() == 1 && !std::mem::take(&mut this.resize_dragged) {
                        this.resize_popover_open = !this.resize_popover_open;
                        window.focus(&this.resize_focus, cx);
                        cx.notify();
                    }
                }))
            });
        let detail = if let Some(note) = self.draft(cx) {
            self.detail(note, cx)
        } else {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .text_size(px(13.))
                .text_color(content(0.45))
                .child(icon("note", 24.))
                .child(tr("Select a note"))
                .into_any_element()
        };
        div()
            .id("notes-view")
            .role(Role::Region)
            .aria_label(tr("Notes"))
            .size_full()
            .flex()
            .flex_col()
            .text_color(content(1.))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                if key == "enter"
                    && this.title.focus_handle(cx).is_focused(window)
                    && !this.title.read(cx).is_composing()
                {
                    this.flush(cx);
                    window.focus(&this.query.focus_handle(cx), cx);
                    cx.stop_propagation();
                } else if key == "escape" {
                    if this.resize_popover_open {
                        this.resize_popover_open = false;
                    } else if this.project_open {
                        this.project_open = false;
                    } else {
                        this.flush(cx);
                        if !this.dirty {
                            cx.emit(Event::Close);
                        }
                    }
                    cx.stop_propagation();
                    cx.notify();
                } else if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
                    && key == "s"
                {
                    this.flush(cx);
                    cx.stop_propagation();
                } else if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
                    && key == "n"
                {
                    this.create(window, cx);
                    cx.stop_propagation();
                } else if key == "backspace"
                    && this.tag.focus_handle(cx).is_focused(window)
                    && this.tag.read(cx).content.is_empty()
                    && let Some(tag) = this.draft(cx).and_then(|note| note.tags.last().cloned())
                {
                    this.remove_tag(&tag, cx);
                }
            }))
            .on_mouse_move(
                cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                    if let Some((start, width)) = this.resize {
                        let delta = event.position.x.as_f32() - start;
                        if delta.abs() > 3. {
                            this.resize_dragged = true;
                            this.resize_popover_open = false;
                        }
                        this.set_list_width(
                            width + delta,
                            window.viewport_size().width.as_f32(),
                            cx,
                        );
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.resize = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.resize = None),
            )
            .child(div().flex_1().min_h_0().flex().child(list).child(detail))
            .when(self.resize_popover_open, |d| {
                let metrics = self.list_width_metrics(self.viewport_width);
                let step_entity = cx.entity();
                let dismiss_entity = cx.entity();
                d.child(crate::accessible_splitter::splitter_step_popover(
                    "notes-list-resize-popover",
                    tr("Resize notes list").into(),
                    crate::accessible_splitter::SplitterOrientation::Vertical,
                    metrics,
                    self.resize_anchor.clone(),
                    self.resize_focus.clone(),
                    move |action, window, cx| {
                        step_entity.update(cx, |this, cx| {
                            this.step_list_width(action, window.viewport_size().width.as_f32(), cx);
                        });
                    },
                    move |_, cx| {
                        dismiss_entity.update(cx, |this, cx| {
                            this.resize_popover_open = false;
                            cx.notify();
                        });
                    },
                ))
            })
            .when_some(self.error.clone(), |d, error| {
                d.child(
                    div()
                        .id("note-error")
                        .role(Role::Alert)
                        .flex_shrink_0()
                        .px_4()
                        .py_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(12.))
                        .text_color(gpui::rgb(0xf87171))
                        .child(div().flex_1().child(error))
                        .child(
                            div()
                                .id("retry-note-save")
                                .role(Role::Button)
                                .aria_label(tr("Retry saving note"))
                                .underline()
                                .child(tr("Retry"))
                                .on_click(cx.listener(|this, _, _, cx| this.flush(cx))),
                        ),
                )
            })
            .when(self.project_open, |d| d.child(self.project_picker(cx)))
    }
}

fn project_name(path: &str) -> String {
    natsu_core::files::leaf_name(path)
}
fn relative_time(at: i64) -> String {
    let seconds = (natsu_core::time::now_ms() as i64 - at).max(0) / 1000;
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h", seconds / 3600),
        86400..604800 => format!("{}d", seconds / 86400),
        _ => chrono::DateTime::from_timestamp_millis(at)
            .map(|date| {
                date.with_timezone(&chrono::Local)
                    .format("%b %-d")
                    .to_string()
            })
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::EntityInputHandler;
    use natsu_core::store::Store;
    use std::{
        path::Path,
        sync::{Arc, Mutex},
    };

    #[gpui::test]
    fn a_second_click_on_delete_dismisses_the_prompt_without_deleting(
        cx: &mut gpui::TestAppContext,
    ) {
        let db = Store::open(Path::new(":memory:")).unwrap();
        db.create_note(None).unwrap();
        db.create_note(None).unwrap();
        let store = Arc::new(Mutex::new(db));
        cx.update(|cx| cx.set_prompt_builder(crate::modal::prompt_builder));
        let window = cx.add_window(|_, cx| Notes::new(store.clone(), cx));
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let button = visual.debug_bounds("delete-note").unwrap().center();
        for dismiss in ["second click", "escape"] {
            visual.simulate_click(button, Default::default());
            visual.run_until_parked();
            assert!(
                window
                    .update(visual, |_, w, _| w.has_active_prompt())
                    .unwrap()
            );
            if dismiss == "escape" {
                visual.simulate_keystrokes("escape");
            } else {
                visual.simulate_click(button, Default::default());
            }
            visual.run_until_parked();
            assert!(
                !window
                    .update(visual, |_, w, _| w.has_active_prompt())
                    .unwrap()
            );
            assert_eq!(locked(&store).unwrap().list_notes().unwrap().len(), 2);
        }
    }

    #[gpui::test]
    fn deleting_a_note_requires_confirmation_and_preserves_pending_edits(
        cx: &mut gpui::TestAppContext,
    ) {
        let db = Store::open(Path::new(":memory:")).unwrap();
        let first = db.create_note(None).unwrap().id;
        let second = db.create_note(None).unwrap().id;
        let store = Arc::new(Mutex::new(db));
        let window = cx.add_window(|_, cx| Notes::new(store.clone(), cx));
        cx.run_until_parked();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        window
            .update(visual, |notes, window, cx| {
                notes.select(first.clone(), cx);
                notes
                    .title
                    .update(cx, |input, cx| input.set_text("Draft".into(), cx));
                notes.body.update(cx, |input, cx| {
                    input.replace_text_in_range(None, "edit", window, cx)
                });
            })
            .unwrap();
        visual.run_until_parked();
        let button = visual.debug_bounds("delete-note").unwrap().center();
        visual.simulate_click(button, Default::default());
        visual.run_until_parked();
        assert_eq!(visual.pending_prompt().unwrap().0, "Delete “Draft”?");
        visual.simulate_prompt_answer("Cancel");
        visual.run_until_parked();
        window
            .update(visual, |notes, _, cx| {
                assert_eq!(notes.draft(cx).unwrap().body, "edit");
                notes.flush(cx);
            })
            .unwrap();
        assert_eq!(
            locked(&store)
                .unwrap()
                .get_note(&first)
                .unwrap()
                .unwrap()
                .body,
            "edit"
        );

        visual.simulate_click(button, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |notes, window, cx| {
                notes.select(second.clone(), cx);
                notes.body.update(cx, |input, cx| {
                    input.replace_text_in_range(None, "second edit", window, cx)
                });
            })
            .unwrap();
        visual.simulate_prompt_answer("Delete");
        visual.run_until_parked();
        window
            .update(visual, |notes, _, cx| notes.flush(cx))
            .unwrap();
        let saved = locked(&store).unwrap().list_notes().unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, second);
        assert_eq!(saved[0].body, "second edit");
    }

    #[gpui::test]
    fn accessible_splitter_steps_clamp_and_reset_notes_list_width(cx: &mut gpui::TestAppContext) {
        use crate::accessible_splitter::SplitterAction;
        let db = Store::open(Path::new(":memory:")).unwrap();
        let store = Arc::new(Mutex::new(db));
        let window = cx.add_window(|_, cx| Notes::new(store, cx));
        cx.run_until_parked();
        window
            .update(cx, |notes, _, cx| {
                let viewport = 1200.;
                let (min, max) = Notes::list_width_limits(viewport);
                assert_eq!(notes.list_width, 280.);
                notes.step_list_width(SplitterAction::Step(24.), viewport, cx);
                assert_eq!(notes.list_width, 304.);
                notes.step_list_width(SplitterAction::Max, viewport, cx);
                assert_eq!(notes.list_width, max);
                notes.step_list_width(SplitterAction::Step(24.), viewport, cx);
                assert_eq!(notes.list_width, max);
                notes.step_list_width(SplitterAction::Min, viewport, cx);
                assert_eq!(notes.list_width, min);
                notes.step_list_width(SplitterAction::Step(-24.), viewport, cx);
                assert_eq!(notes.list_width, min);
                notes.step_list_width(SplitterAction::Reset, viewport, cx);
                assert_eq!(notes.list_width, 280.);
            })
            .unwrap();
    }
}
