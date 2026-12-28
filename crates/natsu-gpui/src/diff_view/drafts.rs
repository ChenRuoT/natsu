//! Diff comments that are queued but not sent. They belong to the chat, Mono
//! or inbox item they were written for, not to the view that shows them: a
//! closed diff's view is reused for the next chat that opens the same diff.
//! They live in memory only, so quitting asks first (`unsent`).
use super::*;
use gpui::{Entity, EntityId, Global, WeakEntity};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DraftOwner {
    Session(i64),
    Mono(String),
    /// An inbox item's key. What is sent from here can become public.
    Inbox(String),
}

/// One owner's queue for one diff.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct DraftKey {
    pub owner: DraftOwner,
    pub source: String,
}

#[derive(Default)]
struct Drafts {
    /// Queues whose diff is closed.
    parked: HashMap<DraftKey, Vec<QueuedAnnotation>>,
    views: Vec<WeakEntity<DiffView>>,
}
impl Global for Drafts {}
impl Drafts {
    fn live(cx: &App) -> Vec<Entity<DiffView>> {
        cx.try_global::<Self>()
            .map(|drafts| drafts.views.iter().filter_map(|v| v.upgrade()).collect())
            .unwrap_or_default()
    }
}

/// How many queued comments quitting would lose.
pub(crate) fn unsent(cx: &App) -> usize {
    let parked: usize = cx
        .try_global::<Drafts>()
        .map_or(0, |drafts| drafts.parked.values().map(Vec::len).sum());
    // Views of the same diff show the same comments.
    let mut counted = std::collections::HashSet::new();
    let shown: usize = Drafts::live(cx)
        .iter()
        .map(|view| view.read(cx))
        .filter(|view| {
            view.draft_key
                .as_ref()
                .is_none_or(|key| counted.insert(key.clone()))
        })
        .map(|view| view.queued.len())
        .sum();
    parked + shown
}

/// The owner was deleted, and its comments with it.
pub(crate) fn forget(owner: &DraftOwner, cx: &mut App) {
    if cx.has_global::<Drafts>() {
        cx.global_mut::<Drafts>()
            .parked
            .retain(|key, _| key.owner != *owner);
    }
    for view in Drafts::live(cx) {
        view.update(cx, |view, cx| {
            if view.draft_key.as_ref().is_some_and(|k| k.owner == *owner) {
                view.clear_queue(cx);
            }
        });
    }
}

/// Where a comment goes, which its buttons say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    /// The chat's draft, for the user to send.
    Composer,
    /// Straight to the Mono.
    Mono,
    /// The inbox item's comment box, for the user to post.
    CommentBox,
}
impl Target {
    pub(super) fn one(self) -> &'static str {
        match self {
            Self::Composer => tr("Add to chat"),
            Self::Mono => tr("Send now"),
            Self::CommentBox => tr("Add to comment"),
        }
    }
    pub(super) fn all(self) -> &'static str {
        match self {
            Self::Composer => tr("Add all to chat"),
            Self::Mono => tr("Send all annotations"),
            Self::CommentBox => tr("Add all to comment"),
        }
    }
    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::Mono => "mono-send",
            _ => "comment-add",
        }
    }
}

/// Where commented lines are in the current diff.
pub(super) enum Found {
    /// The file is still being read, so nothing is known.
    Loading,
    /// Changed, removed, or in several places that can't be told apart.
    Lost,
    At {
        file: usize,
        block: usize,
        last: usize,
        lines: Vec<Line>,
        /// No other place in the file has the same text.
        sole: bool,
    },
}

fn number(line: &Line) -> Option<u32> {
    if line.kind == LineKind::Del {
        line.old_number
    } else {
        line.new_number
    }
}
/// The same code on the same side. Staging or committing turns an added line
/// into context without moving it.
fn same_code(a: &Line, b: &Line) -> bool {
    b.kind != LineKind::Hunk
        && (a.kind == LineKind::Del) == (b.kind == LineKind::Del)
        && a.text == b.text
}
/// A lone brace or blank line says nothing about where it came from.
fn distinctive(lines: &[Line]) -> bool {
    lines
        .iter()
        .flat_map(|line| line.text.chars())
        .filter(|ch| ch.is_alphanumeric())
        .take(3)
        .count()
        == 3
}

impl DiffView {
    pub(super) fn register(cx: &mut Context<Self>) -> Subscription {
        let view = cx.weak_entity();
        let drafts = cx.default_global::<Drafts>();
        drafts.views.retain(|view| view.upgrade().is_some());
        drafts.views.push(view);
        let id = cx.entity_id();
        cx.on_release(move |this, cx| this.park_drafts(id, cx))
    }

    pub(super) fn target(&self) -> Target {
        match self.draft_key.as_ref().map(|key| &key.owner) {
            Some(DraftOwner::Mono(_)) => Target::Mono,
            Some(DraftOwner::Inbox(_)) => Target::CommentBox,
            _ => Target::Composer,
        }
    }

    /// Show another owner's comments. This owner's are kept for its return.
    pub(crate) fn set_draft_key(&mut self, key: Option<DraftKey>, cx: &mut Context<Self>) {
        if self.draft_key == key {
            return;
        }
        self.park_drafts(cx.entity_id(), cx);
        self.comment = None;
        self.selection = None;
        self.selection_drag = false;
        self.last_clicked_row = None;
        self.queue_open = false;
        self.draft_key = key;
        self.unpark_drafts(cx);
        cx.notify();
    }
    /// The same diff under another name: the comments stay on screen.
    pub(crate) fn rename_draft_key(&mut self, key: Option<DraftKey>, cx: &mut Context<Self>) {
        if self.draft_key == key {
            return;
        }
        let shared = !self.siblings(cx.entity_id(), cx).is_empty();
        let own = std::mem::take(&mut self.queued);
        self.draft_key = key;
        self.unpark_drafts(cx);
        if !shared && !own.is_empty() {
            for mut annotation in own {
                annotation.id = self.next_annotation_id;
                self.next_annotation_id += 1;
                self.queued.push(annotation);
            }
            self.reconcile_queue();
            self.share_queue(cx);
        }
        cx.notify();
    }
    /// The other views of this owner and diff: a second pane, or the hidden
    /// diff behind a file's editor. They all have the same comments.
    fn siblings(&self, id: EntityId, cx: &App) -> Vec<Entity<Self>> {
        if self.draft_key.is_none() {
            return Vec::new();
        }
        Drafts::live(cx)
            .into_iter()
            .filter(|view| view.entity_id() != id && view.read(cx).draft_key == self.draft_key)
            .collect()
    }
    /// Call after every change to the queue.
    pub(super) fn share_queue(&self, cx: &mut Context<Self>) {
        for view in self.siblings(cx.entity_id(), cx) {
            let queue = self.queued.clone();
            view.update(cx, |view, cx| {
                view.show_queue(queue);
                cx.notify();
            });
        }
    }
    fn show_queue(&mut self, queue: Vec<QueuedAnnotation>) {
        self.queued = queue;
        let next = self.queued.iter().map(|a| a.id + 1).max().unwrap_or(0);
        self.next_annotation_id = self.next_annotation_id.max(next);
        self.queue_open &= !self.queued.is_empty();
        let editing = self.comment.as_ref().and_then(|c| c.editing_id);
        if editing.is_some_and(|id| !self.queued.iter().any(|a| a.id == id)) {
            self.comment = None;
        }
        self.reconcile_queue();
    }
    fn unpark_drafts(&mut self, cx: &mut Context<Self>) {
        let Some(key) = &self.draft_key else {
            return;
        };
        let queue = match self.siblings(cx.entity_id(), cx).first() {
            Some(view) => view.read(cx).queued.clone(),
            None => cx
                .default_global::<Drafts>()
                .parked
                .remove(key)
                .unwrap_or_default(),
        };
        self.show_queue(queue);
    }
    fn park_drafts(&mut self, id: EntityId, cx: &mut App) {
        let shared = !self.siblings(id, cx).is_empty();
        let queue = std::mem::take(&mut self.queued);
        if let Some(key) = self.draft_key.clone()
            && !shared
            && !queue.is_empty()
        {
            cx.default_global::<Drafts>().parked.insert(key, queue);
        }
    }

    /// The file a comment is on: its own side first, since a file can be
    /// listed both staged and unstaged.
    pub(super) fn file_of(&self, id: &SharedString, path: &str) -> Option<usize> {
        self.by_id
            .get(id)
            .copied()
            .or_else(|| self.files.iter().position(|f| f.path == path))
    }

    /// Finds commented lines again. They are where they were if their numbers
    /// and text still match. Otherwise they moved only if this exact code was
    /// in one place before (`sole`) and is in one place now.
    pub(super) fn find_lines(
        &self,
        id: &SharedString,
        path: &str,
        lines: &[Line],
        sole: bool,
    ) -> Found {
        if !self.files_known {
            return Found::Loading;
        }
        let Some(file) = self.file_of(id, path).filter(|_| !lines.is_empty()) else {
            return Found::Lost;
        };
        if self.files[file].empty_message.as_deref() == Some(tr("Loading…")) {
            return Found::Loading;
        }
        let blocks = &self.files[file].blocks;
        let mut exact = None;
        let mut first = None;
        let mut places = 0;
        for (block, found) in blocks.iter().enumerate() {
            for (start, found) in found.lines().windows(lines.len()).enumerate() {
                if !lines.iter().zip(found).all(|(a, b)| same_code(a, b)) {
                    continue;
                }
                places += 1;
                first.get_or_insert((block, start));
                if lines.iter().zip(found).all(|(a, b)| number(a) == number(b)) {
                    exact.get_or_insert((block, start));
                }
            }
        }
        let sole_now = places == 1 && distinctive(lines);
        let Some((block, start)) = exact.or(first.filter(|_| sole && sole_now)) else {
            return Found::Lost;
        };
        let last = start + lines.len() - 1;
        Found::At {
            file,
            block,
            last,
            lines: blocks[block].lines()[start..=last].to_vec(),
            sole: sole_now,
        }
    }
    fn row_of(&self, file: usize, at: usize, last: usize) -> Option<usize> {
        self.rows.iter().position(|row| {
            row.file == file
                && matches!(row.kind, RowKind::Line { block, line, .. } if block == at && line == last)
        })
    }

    pub(super) fn reconcile_queue(&mut self) {
        let mut queued = std::mem::take(&mut self.queued);
        for ann in &mut queued {
            ann.anchor_row = None;
            match self.find_lines(&ann.file_id, &ann.path, &ann.lines, ann.sole) {
                Found::Loading => {}
                Found::Lost => ann.stale = true,
                Found::At {
                    file,
                    block,
                    last,
                    lines,
                    sole,
                } => {
                    ann.stale = false;
                    ann.sole = sole;
                    ann.lines = lines;
                    ann.anchor_row = self.row_of(file, block, last);
                }
            }
        }
        self.queued = queued;
    }
    /// The comment being written follows its lines too.
    pub(super) fn reconcile_comment(&mut self) {
        let Some(mut comment) = self.comment.take() else {
            return;
        };
        match self.find_lines(
            &comment.file_id,
            &comment.path,
            &comment.lines,
            comment.sole,
        ) {
            Found::Loading => {}
            Found::Lost => {
                comment.stale = true;
                comment.anchor_row = None;
            }
            Found::At {
                file,
                block,
                last,
                lines,
                sole,
            } => {
                comment.stale = false;
                comment.sole = sole;
                comment.lines = lines;
                comment.anchor_row = self.row_of(file, block, last);
                if let Some(slot) = comment
                    .anchor_row
                    .and_then(|row| self.action_slots.get(&row))
                {
                    comment.anchor = slot.clone();
                }
            }
        }
        self.comment = Some(comment);
    }

    /// Clearing cannot be undone, so it asks. Cancel has the focus.
    pub(super) fn confirm_clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.queued.len();
        if count == 0 {
            return;
        }
        let detail = if count == 1 {
            tr("1 comment that was not sent will be deleted. This cannot be undone.").to_owned()
        } else {
            tr_fmt(
                "{count} comments that were not sent will be deleted. This cannot be undone.",
                &[("count", &count)],
            )
        };
        let asked = self.draft_key.clone();
        let answer = window.prompt(
            gpui::PromptLevel::Critical,
            tr("Clear all annotations?"),
            Some(&detail),
            &crate::modal::confirm_buttons(tr("Clear all")),
            cx,
        );
        cx.spawn(async move |this, cx| {
            if matches!(answer.await, Ok(0)) {
                let _ = this.update(cx, |this, cx| {
                    if this.draft_key == asked {
                        this.clear_queue(cx);
                    }
                });
            }
        })
        .detach();
    }
}

#[cfg(test)]
impl DiffView {
    /// Queue a comment on the diff's first line.
    pub(crate) fn queue_for_test(&mut self, comment: &str) {
        let (file, line) = self
            .files
            .iter()
            .find_map(|file| {
                let mut lines = file.blocks.iter().flat_map(|block| block.lines());
                Some((file, lines.find(|line| line.kind != LineKind::Hunk)?))
            })
            .expect("the diff has a line");
        let annotation = QueuedAnnotation {
            id: self.next_annotation_id,
            file_id: file.id.clone(),
            path: file.path.clone(),
            lines: vec![line.clone()],
            body: comment.into(),
            anchor_row: None,
            stale: false,
            sole: false,
        };
        self.next_annotation_id += 1;
        self.queued.push(annotation);
    }
    pub(crate) fn queued_for_test(&self) -> Vec<String> {
        self.queued.iter().map(|q| q.body.clone()).collect()
    }
}

/// `path:lines` on one line. A long path is cut at its start, so the file
/// name and the line numbers always show.
pub(super) fn location(path: &str, lines: &[Line]) -> gpui::Div {
    let full = diff::comment_range_location(path, lines);
    let numbers = full.strip_prefix(path).unwrap_or_default().to_owned();
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .font_family(crate::fonts::mono())
        .text_size(px(11.))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis_start()
                .child(path.to_owned()),
        )
        .child(
            div()
                .debug_selector(|| "diff-comment-lines".into())
                .flex_shrink_0()
                .child(numbers),
        )
}
