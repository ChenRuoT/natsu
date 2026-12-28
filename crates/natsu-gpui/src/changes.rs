//! GitChangesPanel.tsx in the inset layout: the Changes header with branch
//! actions, the commit box, sync and pull-request actions, and the staged
//! and unstaged files as a list or a tree. Every Git call runs off-thread,
//! one mutation at a time per checkout.
use crate::{
    file_icons::file_type_icon,
    git_status::{GitChanged, ProjectGit},
    input::{self, Input},
    popover::{
        Align, Anchor, AnchorSlot, Menu, MenuAction, MenuEvent, MenuItem, MenuStyle, menu_popover,
    },
    right_panel::*,
    theme::*,
};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, Focusable, FontWeight, Hsla, PromptLevel, Role,
    SharedString, Subscription, Task, Window, div, prelude::*, px, rgb, uniform_list,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::{
    agent::{AccessMode, Settings},
    git as core_git,
    provider::{self, Event, Kind, Request},
    scm::{self, ChangedFile, DiffIndex, Pr},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const MOD: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl+"
};
const ROW: f32 = 28.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ChangesView {
    #[default]
    List,
    Tree,
}
pub(crate) enum ChangesEvent {
    View(ChangesView),
    /// A file's review, or all of one side's when `path` is None.
    OpenDiff {
        cwd: String,
        path: Option<String>,
        staged: bool,
    },
    /// Ask the session agent to resolve rebase conflicts in `cwd`.
    ResolveConflicts {
        cwd: String,
        files: Vec<String>,
        base: Option<String>,
    },
}

pub(crate) fn conflict_resolution_prompt(files: &[String], base: Option<&str>) -> String {
    let onto = base
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(|b| format!(" onto `{b}`"))
        .unwrap_or_default();
    let list = files
        .iter()
        .map(|path| format!("- `{path}`"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "Resolve the Git rebase merge conflicts{onto} in the following file(s):\n\n{list}\n\nInspect the conflict markers (`<<<<<<<`, `=======`, `>>>>>>>`) in each listed file, resolve them carefully preserving the intent of both sides, verify no conflict markers remain, and stage each resolved file explicitly with `git add -- <path>`. Do not run `git rebase --continue` or `git rebase --abort`; finish with a brief summary of how each conflict was resolved."
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
enum Kind2 {
    Staged,
    Unstaged,
}
impl Kind2 {
    fn key(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Unstaged => "unstaged",
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
enum FileAction {
    Stage,
    Unstage,
    Discard,
}

/// One 28px line of the scrolling list.
#[derive(Clone)]
enum Line {
    Section(Kind2),
    File {
        kind: Kind2,
        file: usize,
        depth: Option<usize>,
    },
    Dir {
        kind: Kind2,
        path: String,
        name: String,
        depth: usize,
        status: Option<String>,
        open: bool,
    },
}

#[derive(Default)]
struct ChangeDir {
    name: String,
    path: String,
    dirs: Vec<ChangeDir>,
    files: Vec<usize>,
    status: Option<String>,
}
/// buildChangeTree / sortChangeDir: folders first, names compared as
/// `localeCompare` roughly does, and a status shared by every descendant.
fn build_tree(files: &[ChangedFile], members: &[usize]) -> ChangeDir {
    let mut root = ChangeDir::default();
    for &ix in members {
        let segments: Vec<&str> = files[ix].relative.split('/').collect();
        let mut node = &mut root;
        for segment in &segments[..segments.len() - 1] {
            let path = if node.path.is_empty() {
                segment.to_string()
            } else {
                format!("{}/{segment}", node.path)
            };
            let pos = match node.dirs.iter().position(|d| d.path == path) {
                Some(pos) => pos,
                None => {
                    node.dirs.push(ChangeDir {
                        name: segment.to_string(),
                        path,
                        ..Default::default()
                    });
                    node.dirs.len() - 1
                }
            };
            node = &mut node.dirs[pos];
        }
        node.files.push(ix);
    }
    sort_dir(&mut root, files);
    root
}
fn locale_key(s: &str) -> (String, String) {
    (s.to_lowercase(), s.to_owned())
}
fn sort_dir(dir: &mut ChangeDir, files: &[ChangedFile]) -> Option<String> {
    dir.dirs.sort_by_key(|d| locale_key(&d.name));
    dir.files
        .sort_by_key(|&ix| locale_key(basename(&files[ix].relative)));
    let mut status: Option<String> = None;
    let mut mixed = false;
    let mut merge = |next: Option<String>| match (next, &status) {
        (None, _) => mixed = true,
        (Some(n), None) => status = Some(n),
        (Some(n), Some(s)) if &n != s => mixed = true,
        _ => {}
    };
    for child in &mut dir.dirs {
        merge(sort_dir(child, files));
    }
    for &ix in &dir.files {
        merge(Some(files[ix].status.clone()));
    }
    dir.status = if mixed { None } else { status };
    dir.status.clone()
}
fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
fn dirname(relative: &str) -> &str {
    match relative.rfind('/') {
        Some(i) if i > 0 => &relative[..i],
        _ => "",
    }
}
fn status_letter(status: &str) -> &'static str {
    match status {
        "untracked" => "U",
        "added" => "A",
        "deleted" => "D",
        _ => "M",
    }
}
pub(crate) fn status_color(status: &str) -> Hsla {
    rgb(match status {
        "untracked" => SKY_400,
        "added" => DIFF_ADD,
        "deleted" => DIFF_DEL,
        _ => AMBER_400,
    })
    .into()
}
/// `one` for a count of 1, `many` otherwise.
fn count_text(count: i64, one: &'static str, many: &'static str) -> String {
    tr_fmt(if count == 1 { one } else { many }, &[("count", &count)])
}
fn sync_status_label(index: &DiffIndex) -> String {
    if index.ahead > 0 && index.behind > 0 {
        tr_fmt(
            "Diverged from {upstream}",
            &[(
                "upstream",
                &index.upstream.as_deref().unwrap_or(tr("upstream")),
            )],
        )
    } else if index.ahead > 0 {
        count_text(
            index.ahead,
            "{count} unpushed commit",
            "{count} unpushed commits",
        )
    } else if index.behind > 0 {
        count_text(
            index.behind,
            "{count} incoming commit",
            "{count} incoming commits",
        )
    } else {
        tr("No files").into()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum MenuKind {
    Branch,
    Commit,
}
struct OpenMenu {
    kind: MenuKind,
    menu: Entity<Menu>,
    _events: Subscription,
}

struct OpenBaseMenu {
    menu: Entity<Menu>,
    _events: Subscription,
}

struct CreatePrModal {
    /// Tells this dialog from one opened later, in results that arrive late.
    id: u64,
    cwd: PathBuf,
    head: String,
    base: String,
    branches: Vec<String>,
    needs_push: bool,
    draft: bool,
    title: Entity<Input>,
    description: Entity<Input>,
    last_programmatic_title: String,
    last_programmatic_description: String,
    title_version: u64,
    description_version: u64,
    generating: bool,
    generate_run_id: u64,
    generate_cancel: Option<Arc<AtomicBool>>,
    ai_error: Option<String>,
    submitting: bool,
    submit_error: Option<String>,
    base_menu: Option<OpenBaseMenu>,
    base_anchor: AnchorSlot,
    _subscriptions: Vec<Subscription>,
}

pub(crate) struct Changes {
    git: Entity<ProjectGit>,
    cwd: String,
    enabled: bool,
    pub(crate) text_provider: Kind,
    message: Entity<Input>,
    amend: Option<(Option<String>, Option<String>)>,
    busy: Option<String>,
    status: Option<String>,
    status_clear: Option<Task<()>>,
    pr: Option<Pr>,
    pr_branch: Option<String>,
    pr_request: u64,
    pr_modal: Option<CreatePrModal>,
    pr_modals: u64,
    rebase: Option<core_git::RebaseStatus>,
    rebase_request: u64,
    rebase_error: Option<String>,
    generate_cancel: Option<Arc<AtomicBool>>,
    staged_open: bool,
    changes_open: bool,
    view: ChangesView,
    collapsed: HashSet<String>,
    selected: Option<(String, Kind2)>,
    /// The row under the pointer, which shows its actions. Kept as state
    /// rather than a group-hover `display`, so layout and paint always agree.
    hovered: Option<usize>,
    lines: Vec<Line>,
    menu: Option<OpenMenu>,
    branch_anchor: AnchorSlot,
    commit_anchor: AnchorSlot,
    /// The commit box as last laid out; it grows with its message.
    commit_box: AnchorSlot,
    _subscriptions: Vec<Subscription>,
}
impl EventEmitter<ChangesEvent> for Changes {}

impl Changes {
    pub(crate) fn new(git: Entity<ProjectGit>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(Input::commit_message);
        let subscriptions = vec![
            cx.observe(&git, |this, _, cx| this.index_changed(cx)),
            cx.subscribe(&git, |this, _, _: &GitChanged, cx| this.index_changed(cx)),
            cx.subscribe(&message, |_, _, _: &input::Changed, cx| cx.notify()),
        ];
        let mut this = Self {
            git,
            cwd: String::new(),
            enabled: false,
            text_provider: Kind::Claude,
            message,
            amend: None,
            busy: None,
            status: None,
            status_clear: None,
            pr: None,
            pr_branch: None,
            pr_request: 0,
            pr_modal: None,
            pr_modals: 0,
            rebase: None,
            rebase_request: 0,
            rebase_error: None,
            generate_cancel: None,
            staged_open: true,
            changes_open: true,
            view: ChangesView::List,
            collapsed: HashSet::new(),
            selected: None,
            hovered: None,
            lines: Vec::new(),
            menu: None,
            branch_anchor: AnchorSlot::default(),
            commit_anchor: AnchorSlot::default(),
            commit_box: AnchorSlot::default(),
            _subscriptions: subscriptions,
        };
        this.rebuild(cx);
        this
    }
    /// The height that keeps the header, the whole commit box and a few files
    /// in view beside Classic's Graph.
    pub(crate) fn reserved_height(&self) -> f32 {
        let commit_box = self
            .commit_box
            .get()
            .map_or(80., |bounds| bounds.size.height.as_f32());
        PANE_HEADER_HEIGHT + commit_box + ROW * 3.
    }
    pub(crate) fn set_view(&mut self, view: ChangesView, cx: &mut Context<Self>) {
        self.view = view;
        self.rebuild(cx);
    }
    pub(crate) fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if enabled {
            let request = self.pr_request;
            self.index_changed(cx);
            if self.pr_request == request {
                self.load_pr(cx);
            }
        }
    }
    pub(crate) fn resume(&mut self, cx: &mut Context<Self>) {
        if self.enabled {
            self.load_pr(cx);
        }
    }
    fn index(&self, cx: &App) -> Option<DiffIndex> {
        self.git.read(cx).index.clone()
    }
    fn index_changed(&mut self, cx: &mut Context<Self>) {
        let git = self.git.read(cx);
        let project = git.project().to_owned();
        if project != self.cwd {
            // Checkouts don't share drafts or in-flight generation.
            self.cwd = project;
            self.cancel_generate();
            self.close_pr_modal();
            self.amend = None;
            self.pr = None;
            self.pr_branch = None;
            self.rebase = None;
            self.rebase_error = None;
            self.selected = None;
            self.message
                .update(cx, |m, cx| m.set_text(String::new(), cx));
        }
        let index = self.git.read(cx).index.clone();
        if let Some((branch, head)) = &self.amend
            && (index.as_ref().map(|i| &i.branch) != Some(branch)
                || index.as_ref().map(|i| &i.head) != Some(head))
        {
            self.amend = None;
            self.message
                .update(cx, |m, cx| m.set_text(String::new(), cx));
        }
        let branch = index.as_ref().and_then(|i| i.branch.clone());
        if self.enabled && branch != self.pr_branch {
            self.pr_branch = branch;
            self.load_pr(cx);
        }
        self.load_rebase_status(cx);
        self.rebuild(cx);
    }
    fn load_rebase_status(&mut self, cx: &mut Context<Self>) {
        self.rebase_request += 1;
        let request = self.rebase_request;
        if self.cwd.is_empty() || self.cwd == "~" {
            self.rebase = None;
            return;
        }
        let path = PathBuf::from(&self.cwd);
        let work = cx
            .background_executor()
            .spawn(async move { core_git::rebase_status(&path) });
        cx.spawn(async move |this, cx| {
            let status = work.await.ok();
            let _ = this.update(cx, |this, cx| {
                if this.rebase_request == request {
                    this.rebase = status.filter(|s| s.in_progress);
                    if this.rebase.is_none() {
                        this.rebase_error = None;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn rebase_onto_base(&mut self, base: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.cwd.is_empty() || self.cwd == "~" {
            return;
        }
        self.busy = Some("rebase".into());
        self.rebase_error = None;
        self.status = None;
        cx.notify();
        let path = PathBuf::from(&self.cwd);
        let target = base.clone();
        let task = cx
            .background_executor()
            .spawn(async move { core_git::rebase_onto_base(&path, &target) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.busy = None;
                this.mutated(cx);
                match result {
                    Ok(core_git::RebaseOutcome::Completed) => {
                        this.rebase = None;
                        this.rebase_error = None;
                        this.set_status(tr("Rebase complete"), cx);
                    }
                    Ok(core_git::RebaseOutcome::Conflicts(status)) => {
                        this.rebase = Some(status);
                        this.rebase_error = None;
                    }
                    Err(error) => {
                        this.rebase_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn rebase_continue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.cwd.is_empty() || self.cwd == "~" {
            return;
        }
        self.busy = Some("rebase-continue".into());
        self.rebase_error = None;
        cx.notify();
        let path = PathBuf::from(&self.cwd);
        let task = cx
            .background_executor()
            .spawn(async move { core_git::rebase_continue(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.busy = None;
                this.mutated(cx);
                match result {
                    Ok(core_git::RebaseOutcome::Completed) => {
                        this.rebase = None;
                        this.rebase_error = None;
                        this.set_status(tr("Rebase complete"), cx);
                    }
                    Ok(core_git::RebaseOutcome::Conflicts(status)) => {
                        this.rebase = Some(status);
                    }
                    Err(error) => {
                        this.rebase_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn rebase_abort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.cwd.is_empty() || self.cwd == "~" {
            return;
        }
        self.busy = Some("rebase-abort".into());
        self.rebase_error = None;
        cx.notify();
        let path = PathBuf::from(&self.cwd);
        let task = cx
            .background_executor()
            .spawn(async move { core_git::rebase_abort(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.busy = None;
                this.mutated(cx);
                match result {
                    Ok(()) => {
                        this.rebase = None;
                        this.rebase_error = None;
                        this.set_status(tr("Rebase aborted"), cx);
                    }
                    Err(error) => {
                        this.rebase_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn resolve_conflicts(&mut self, files: Vec<String>, cx: &mut Context<Self>) {
        if files.is_empty() || self.cwd.is_empty() || self.cwd == "~" {
            return;
        }
        let base = self
            .rebase
            .as_ref()
            .and_then(|r| r.onto.clone())
            .or_else(|| {
                self.git
                    .read(cx)
                    .index
                    .as_ref()
                    .and_then(|i| i.default_branch.clone())
            });
        cx.emit(ChangesEvent::ResolveConflicts {
            cwd: self.cwd.clone(),
            files,
            base,
        });
    }
    fn load_pr(&mut self, cx: &mut Context<Self>) {
        self.pr_request += 1;
        let request = self.pr_request;
        let branch = self
            .git
            .read(cx)
            .index
            .as_ref()
            .and_then(|i| i.branch.clone());
        if self.cwd.is_empty() || self.cwd == "~" || branch.is_none() {
            self.pr = None;
            return;
        }
        let path = PathBuf::from(&self.cwd);
        let work = cx
            .background_executor()
            .spawn(async move { scm::pr_status(&path) });
        cx.spawn(async move |this, cx| {
            let pr = work.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                if this.pr_request == request {
                    this.pr = pr;
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn staged_unstaged(index: Option<&DiffIndex>) -> (Vec<usize>, Vec<usize>) {
        let files = index.map_or(&[][..], |i| &i.files[..]);
        (
            (0..files.len()).filter(|&i| files[i].staged).collect(),
            (0..files.len()).filter(|&i| files[i].unstaged).collect(),
        )
    }
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let index = self.git.read(cx).index.clone();
        let (staged, unstaged) = Self::staged_unstaged(index.as_ref());
        let files = index.as_ref().map_or(&[][..], |i| &i.files[..]);
        let mut lines = Vec::new();
        for (kind, members, open) in [
            (Kind2::Staged, &staged, self.staged_open),
            (Kind2::Unstaged, &unstaged, self.changes_open),
        ] {
            if members.is_empty() {
                continue;
            }
            lines.push(Line::Section(kind));
            if !open {
                continue;
            }
            match self.view {
                ChangesView::List => lines.extend(members.iter().map(|&file| Line::File {
                    kind,
                    file,
                    depth: None,
                })),
                ChangesView::Tree => {
                    let tree = build_tree(files, members);
                    self.push_dir(&tree, kind, 0, &mut lines);
                }
            }
        }
        self.lines = lines;
        self.hovered = None;
        cx.notify();
    }
    fn push_dir(&self, dir: &ChangeDir, kind: Kind2, depth: usize, lines: &mut Vec<Line>) {
        for child in &dir.dirs {
            let open = !self
                .collapsed
                .contains(&format!("{}:{}", kind.key(), child.path));
            lines.push(Line::Dir {
                kind,
                path: child.path.clone(),
                name: child.name.clone(),
                depth,
                status: child.status.clone(),
                open,
            });
            if open {
                self.push_dir(child, kind, depth + 1, lines);
            }
        }
        lines.extend(dir.files.iter().map(|&file| Line::File {
            kind,
            file,
            depth: Some(depth),
        }));
    }

    fn set_status(&mut self, text: &str, cx: &mut Context<Self>) {
        self.status = Some(text.into());
        self.status_clear = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |this, cx| {
                this.status = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn mutated(&mut self, cx: &mut Context<Self>) {
        self.git.update(cx, |git, cx| git.changed(cx));
    }
    /// `window.alert`.
    fn fail(error: String, window: &mut Window, cx: &mut App) {
        drop(window.prompt(PromptLevel::Critical, &error, None, &[tr("OK")], cx));
    }
    /// confirmNative: Tauri's `ask` with the OK label it was given.
    fn confirm(
        message: String,
        detail: Option<&str>,
        ok: impl Into<gpui::SharedString>,
        level: PromptLevel,
        window: &mut Window,
        cx: &mut App,
    ) -> gpui::Task<bool> {
        let answer = window.prompt(
            level,
            &message,
            detail,
            &[
                gpui::PromptButton::ok(ok),
                gpui::PromptButton::cancel(tr("Cancel")),
            ],
            cx,
        );
        cx.background_executor()
            .spawn(async move { matches!(answer.await, Ok(0)) })
    }
    /// Runs `work` against the checkout with `busy` held, then rereads.
    fn run_git(
        &mut self,
        busy: String,
        work: impl FnOnce(PathBuf) -> Result<(), String> + Send + 'static,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(busy);
        cx.notify();
        let path = PathBuf::from(&self.cwd);
        let task = cx.background_executor().spawn(async move { work(path) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                this.mutated(cx);
                match result {
                    Ok(()) => then(this, window, cx),
                    Err(error) => Self::fail(error, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_file(
        &mut self,
        file: ChangedFile,
        action: FileAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() {
            return;
        }
        let relative = file.relative.clone();
        let start = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.run_git(
                relative.clone(),
                move |path| match action {
                    FileAction::Stage => scm::stage_file(&path, &relative),
                    FileAction::Unstage => scm::unstage_file(&path, &relative),
                    FileAction::Discard => scm::discard_file(&path, &relative),
                },
                |_, _, _| {},
                window,
                cx,
            );
        };
        if action != FileAction::Discard {
            start(self, window, cx);
            return;
        }
        let cwd = self.cwd.clone();
        let ask = Self::confirm_file_discard(&file, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if ask.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.cwd == cwd {
                        start(this, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn confirm_file_discard(
        file: &ChangedFile,
        window: &mut Window,
        cx: &mut App,
    ) -> gpui::Task<bool> {
        let name = basename(&file.relative).to_owned();
        let untracked = file.status == "untracked";
        Self::confirm(
            if untracked {
                tr_fmt("Delete untracked file {name}?", &[("name", &name)])
            } else {
                tr_fmt(
                    "Discard changes in {name}? This cannot be undone.",
                    &[("name", &name)],
                )
            },
            untracked.then(|| tr("This does not go to the recycle bin.")),
            if untracked {
                tr("Delete file")
            } else {
                tr("Discard")
            },
            PromptLevel::Critical,
            window,
            cx,
        )
    }
    fn run_all(&mut self, action: FileAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let key = match action {
            FileAction::Stage => "stage",
            FileAction::Unstage => "unstage",
            FileAction::Discard => "discard",
        };
        let start = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.run_git(
                key.into(),
                move |path| match action {
                    FileAction::Stage => scm::stage_all(&path),
                    FileAction::Unstage => scm::unstage_all(&path),
                    FileAction::Discard => scm::discard_all(&path),
                },
                |_, _, _| {},
                window,
                cx,
            );
        };
        if action != FileAction::Discard {
            start(self, window, cx);
            return;
        }
        let index = self.index(cx);
        let (_, unstaged) = Self::staged_unstaged(index.as_ref());
        let Some(index) = index.filter(|_| !unstaged.is_empty()) else {
            return;
        };
        let only = &index.files[unstaged[0]];
        let n = unstaged.len();
        let untracked_only = n == 1 && only.status == "untracked";
        let message = if untracked_only {
            tr_fmt(
                "Delete untracked file {name}?",
                &[("name", &basename(&only.relative))],
            )
        } else if n == 1 {
            tr_fmt(
                "Discard changes in {name}? This cannot be undone.",
                &[("name", &basename(&only.relative))],
            )
        } else {
            tr_fmt(
                "Discard all unstaged changes in {count} files? This cannot be undone.",
                &[("count", &n)],
            )
        };
        let detail = if untracked_only {
            Some(tr("This does not go to the recycle bin."))
        } else if unstaged
            .iter()
            .any(|&file| index.files[file].status == "untracked")
        {
            Some(tr(
                "Untracked files are deleted and do not go to the recycle bin.",
            ))
        } else {
            None
        };
        let ask = Self::confirm(
            message,
            detail,
            if untracked_only {
                tr("Delete file")
            } else {
                tr("Discard")
            },
            PromptLevel::Critical,
            window,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if ask.await {
                let _ = this.update_in(cx, start);
            }
        })
        .detach();
    }
    fn run_folder(
        &mut self,
        relative: String,
        stage: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = format!("{}:{relative}", if stage { "stage" } else { "unstage" });
        self.run_git(
            key,
            move |path| {
                if stage {
                    scm::stage_file(&path, &relative)
                } else {
                    scm::unstage_file(&path, &relative)
                }
            },
            |_, _, _| {},
            window,
            cx,
        );
    }

    fn pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.index(cx);
        if !index.is_some_and(|i| i.remote.is_some() && i.upstream.is_some()) {
            return;
        }
        self.status = None;
        self.run_git(
            "pull".into(),
            |path| scm::pull(&path),
            |this, _, cx| this.set_status(tr("Pull complete"), cx),
            window,
            cx,
        );
    }
    fn cancel_generate(&mut self) {
        if let Some(cancel) = self.generate_cancel.take() {
            cancel.store(true, Ordering::SeqCst);
            if self.busy.as_deref() == Some("generate") {
                self.busy = None;
            }
        }
    }
    /// pickTextHarness: the background model picked in Settings, else the
    /// conversation's provider when installed, else Claude Code, then Codex.
    fn text_harness(&self, cx: &App) -> Option<TextHarness> {
        let chosen = cx
            .try_global::<crate::settings::Preferences>()
            .and_then(|p| p.background_text_model());
        pick_text_harness(self.text_provider, chosen)
    }
    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_files = self.index(cx).is_some_and(|i| !i.files.is_empty());
        if !has_files || self.busy.is_some() || self.generate_cancel.is_some() {
            return;
        }
        let Some(harness) = self.text_harness(cx) else {
            Self::fail(
                tr("No provider CLI is installed to write a commit message.").into(),
                window,
                cx,
            );
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.generate_cancel = Some(cancel.clone());
        self.busy = Some("generate".into());
        cx.notify();
        let cwd = PathBuf::from(&self.cwd);
        let flag = cancel.clone();
        let work = cx
            .background_executor()
            .spawn(async move { generate_commit_message(harness, cwd, flag) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if cancel.load(Ordering::SeqCst) {
                    return;
                }
                this.generate_cancel = None;
                this.busy = None;
                match result {
                    Ok(message) => this.message.update(cx, |m, cx| m.set_text(message, cx)),
                    Err(error) => Self::fail(error, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn toggle_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.amend.take().is_some() {
            cx.notify();
            return;
        }
        let path = PathBuf::from(&self.cwd);
        let work = cx
            .background_executor()
            .spawn(async move { scm::head_message(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(head) => {
                    if this.message.read(cx).content.trim().is_empty() {
                        this.message.update(cx, |m, cx| m.set_text(head, cx));
                    }
                    let index = this.index(cx);
                    this.amend = Some((
                        index.as_ref().and_then(|i| i.branch.clone()),
                        index.and_then(|i| i.head),
                    ));
                    cx.notify();
                }
                Err(error) => Self::fail(error, window, cx),
            });
        })
        .detach();
    }

    fn can_commit(&self, cx: &App) -> bool {
        let index = self.git.read(cx).index.as_ref();
        let staged = index.is_some_and(|i| i.files.iter().any(|f| f.staged));
        (staged || self.amend.is_some())
            && !self.message.read(cx).content.trim().is_empty()
            && self.busy.is_none()
    }
    fn on_default(index: Option<&DiffIndex>) -> bool {
        index.is_some_and(|i| i.branch.is_some() && i.branch == i.default_branch)
    }
    /// What to ask before publishing from the default branch, and the button
    /// that does it.
    fn default_branch_question(create_pr: bool, branch: &str) -> (String, String) {
        let branch = [("branch", &branch as &dyn std::fmt::Display)];
        if create_pr {
            (
                tr_fmt(
                    "Create a pull request from default branch \"{branch}\"?",
                    &branch,
                ),
                tr_fmt("Create pull request from {branch}", &branch),
            )
        } else {
            (
                tr_fmt("Push to default branch \"{branch}\"?", &branch),
                tr_fmt("Push to {branch}", &branch),
            )
        }
    }
    fn commit(&mut self, push: bool, create_pr: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_commit(cx) {
            return;
        }
        let index = self.index(cx);
        let mut questions: Vec<(String, gpui::SharedString, PromptLevel)> = Vec::new();
        if (push || create_pr)
            && Self::on_default(index.as_ref())
            && let Some(branch) = index.as_ref().and_then(|i| i.branch.clone())
        {
            let (question, ok) = Self::default_branch_question(create_pr, &branch);
            // Both commit and push at once.
            questions.push((question, ok.into(), PromptLevel::Critical));
        }
        if self.amend.is_some() && index.as_ref().is_some_and(|i| i.head_pushed) {
            questions.push((
                tr("Amend a commit that is already pushed? Natsu cannot push the result. You will need a force push from the terminal.").into(),
                tr("Amend").into(),
                PromptLevel::Warning,
            ));
        }
        self.menu = None;
        cx.spawn_in(window, async move |this, cx| {
            for (question, ok, level) in questions {
                let Ok(ask) = this.update_in(cx, |_, window, cx| {
                    Self::confirm(question, None, ok, level, window, cx)
                }) else {
                    return;
                };
                if !ask.await {
                    return;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.commit_now(push, create_pr, window, cx)
            });
        })
        .detach();
    }
    fn commit_now(
        &mut self,
        push: bool,
        create_pr: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = self.message.read(cx).content.to_string();
        let amend = self.amend.is_some();
        self.run_git(
            if create_pr { "pr" } else { "commit" }.into(),
            move |path| {
                scm::commit(&path, &message, amend)?;
                if push || create_pr {
                    scm::push(&path)?;
                }
                Ok(())
            },
            move |this, window, cx| {
                this.amend = None;
                this.message
                    .update(cx, |m, cx| m.set_text(String::new(), cx));
                if create_pr {
                    this.open_pr_modal(false, window, cx);
                }
            },
            window,
            cx,
        );
    }
    fn close_pr_modal(&mut self) {
        if let Some(modal) = self.pr_modal.take()
            && let Some(cancel) = modal.generate_cancel
        {
            cancel.store(true, Ordering::Relaxed);
        }
    }
    fn open_pr_modal(&mut self, needs_push: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.index(cx) else {
            return;
        };
        let (Some(head), Some(default_base)) = (index.branch, index.default_branch) else {
            return;
        };
        self.close_pr_modal();
        let cwd = PathBuf::from(&self.cwd);
        let title =
            cx.new(|cx| Input::field(tr("Title"), tr("Pull request title"), content(0.35), cx));
        let description = cx
            .new(|cx| Input::multiline_field(tr("Description"), tr("Describe your changes…"), cx));
        let title_sub = cx.subscribe(&title, |this, input, _: &input::Changed, cx| {
            if let Some(modal) = &mut this.pr_modal {
                if input.read(cx).content.as_ref() != modal.last_programmatic_title {
                    modal.title_version += 1;
                }
                cx.notify();
            }
        });
        let desc_sub = cx.subscribe(&description, |this, input, _: &input::Changed, cx| {
            if let Some(modal) = &mut this.pr_modal {
                if input.read(cx).content.as_ref() != modal.last_programmatic_description {
                    modal.description_version += 1;
                }
                cx.notify();
            }
        });
        window.focus(&title.focus_handle(cx), cx);
        let initial_branches = if default_base != head {
            vec![default_base.clone()]
        } else {
            Vec::new()
        };
        self.pr_modals += 1;
        let modal_id = self.pr_modals;
        self.pr_modal = Some(CreatePrModal {
            id: modal_id,
            cwd: cwd.clone(),
            head: head.clone(),
            base: default_base.clone(),
            branches: initial_branches,
            needs_push,
            draft: false,
            title,
            description,
            last_programmatic_title: String::new(),
            last_programmatic_description: String::new(),
            title_version: 0,
            description_version: 0,
            generating: false,
            generate_run_id: 0,
            generate_cancel: None,
            ai_error: None,
            submitting: false,
            submit_error: None,
            base_menu: None,
            base_anchor: AnchorSlot::default(),
            _subscriptions: vec![title_sub, desc_sub],
        });
        cx.notify();

        self.fill_pr_modal(cx);

        let branch_cwd = PathBuf::from(&self.cwd);
        let branch_head = head;
        let branch_default = default_base;
        let branch_work = cx
            .background_executor()
            .spawn(async move { core_git::snapshot(&branch_cwd) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(snapshot) = branch_work.await else {
                return;
            };
            let _ = this.update_in(cx, |this, _, cx| {
                let Some(modal) = &mut this.pr_modal else {
                    return;
                };
                if modal.id != modal_id {
                    return;
                }
                let mut seen = HashSet::new();
                let mut ordered = Vec::new();
                let mut add = |name: &str| {
                    let trimmed = name.trim();
                    if trimmed.is_empty() || trimmed == branch_head {
                        return;
                    }
                    if seen.insert(trimmed.to_owned()) {
                        ordered.push(trimmed.to_owned());
                    }
                };
                add(&branch_default);
                for branch in &snapshot.branches {
                    add(&branch.name);
                }
                modal.branches = ordered;
                if (modal.base.is_empty() || modal.base == modal.head)
                    && let Some(first) = modal.branches.first()
                {
                    modal.base = first.clone();
                    this.fill_pr_modal(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// Suggest a title and description from the commits the chosen base would
    /// get. A field the user has edited is left alone.
    fn fill_pr_modal(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = &self.pr_modal else {
            return;
        };
        let (id, cwd, base) = (modal.id, modal.cwd.clone(), modal.base.clone());
        let range_base = base.clone();
        let work = cx
            .background_executor()
            .spawn(async move { scm::range_context_onto(&cwd, Some(&range_base)) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let Some(modal) = this
                    .pr_modal
                    .as_mut()
                    .filter(|modal| modal.id == id && modal.base == base)
                else {
                    return;
                };
                let (title, body) = match result {
                    Ok(range) => scm::fallback_pr_content(&range),
                    Err(_) => (format!("Changes on {}", modal.head), String::new()),
                };
                if modal.title_version == 0 {
                    modal.last_programmatic_title = title.clone();
                    modal.title.update(cx, |m, cx| m.set_text(title, cx));
                }
                if modal.description_version == 0 {
                    modal.last_programmatic_description = body.clone();
                    modal.description.update(cx, |m, cx| m.set_text(body, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn open_pr_base_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = &mut self.pr_modal else {
            return;
        };
        if modal.base_menu.is_some() {
            modal.base_menu = None;
            cx.notify();
            return;
        }
        let items: Vec<MenuItem> = modal
            .branches
            .iter()
            .map(|branch| {
                let mut action = MenuAction::new(branch.clone(), branch.clone());
                if branch == &modal.base {
                    action = action.icon("check-2");
                }
                action.into()
            })
            .collect();
        let menu = cx.new(|cx| {
            Menu::new(tr("Base branch"), items, window, cx)
                .width(240.)
                .style(MenuStyle::Git)
        });
        let events = cx.subscribe_in(&menu, window, move |this, _, event: &MenuEvent, _, cx| {
            if let Some(modal) = &mut this.pr_modal {
                modal.base_menu = None;
                if let MenuEvent::Picked(id, _) = event {
                    modal.base = id.to_string();
                    this.cancel_pr_modal_ai();
                    this.fill_pr_modal(cx);
                }
                cx.notify();
            }
        });
        modal.base_menu = Some(OpenBaseMenu {
            menu,
            _events: events,
        });
        cx.notify();
    }
    fn cancel_pr_modal_ai(&mut self) {
        if let Some(modal) = &mut self.pr_modal {
            modal.generate_run_id += 1;
            modal.generating = false;
            if let Some(cancel) = modal.generate_cancel.take() {
                cancel.store(true, Ordering::Relaxed);
            }
        }
    }
    fn generate_pr_modal_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pr_modal.as_ref().is_some_and(|m| m.generating) {
            self.cancel_pr_modal_ai();
            cx.notify();
            return;
        }
        let harness = self.text_harness(cx);
        let Some(modal) = &mut self.pr_modal else {
            return;
        };
        if modal.submitting {
            return;
        }
        let Some(harness) = harness else {
            modal.ai_error =
                Some(tr("No provider CLI is installed to write pull request content.").to_owned());
            cx.notify();
            return;
        };
        modal.generate_run_id += 1;
        let run_id = modal.generate_run_id;
        let start_title_version = modal.title_version;
        let start_description_version = modal.description_version;
        let cancel = Arc::new(AtomicBool::new(false));
        modal.generate_cancel = Some(cancel.clone());
        modal.generating = true;
        modal.ai_error = None;
        let modal_id = modal.id;
        let cwd = modal.cwd.clone();
        let base = modal.base.clone();
        cx.notify();

        let work = cx.background_executor().spawn(async move {
            let range = scm::range_context_onto(&cwd, Some(&base))?;
            let output = text_prompt(harness, cwd, scm::pr_content_prompt(&range), cancel)?;
            scm::parse_pr_content(&output).ok_or_else(|| {
                tr("Could not generate pull request content. You can edit the fields manually.")
                    .to_owned()
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, _, cx| {
                let Some(modal) = &mut this.pr_modal else {
                    return;
                };
                if modal.id != modal_id || modal.generate_run_id != run_id {
                    return;
                }
                modal.generating = false;
                modal.generate_cancel = None;
                match result {
                    Ok((ai_title, ai_body)) => {
                        let ai_title = ai_title.trim().to_owned();
                        let ai_body = ai_body.trim().to_owned();
                        if modal.title_version == start_title_version && !ai_title.is_empty() {
                            modal.last_programmatic_title = ai_title.clone();
                            modal.title.update(cx, |m, cx| m.set_text(ai_title, cx));
                        }
                        if modal.description_version == start_description_version
                            && !ai_body.is_empty()
                        {
                            modal.last_programmatic_description = ai_body.clone();
                            modal
                                .description
                                .update(cx, |m, cx| m.set_text(ai_body, cx));
                        }
                    }
                    Err(error) => {
                        modal.ai_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn submit_pr_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_pr_modal_ai();
        let Some(modal) = &mut self.pr_modal else {
            return;
        };
        if modal.submitting {
            return;
        }
        let title = modal.title.read(cx).content.trim().to_owned();
        let body = modal.description.read(cx).content.trim().to_owned();
        let base = modal.base.trim().to_owned();
        let head = modal.head.clone();
        let draft = modal.draft;
        let needs_push = modal.needs_push;
        let cwd = modal.cwd.clone();
        if title.is_empty() || base.is_empty() {
            return;
        }
        let modal_id = modal.id;
        modal.submitting = true;
        modal.submit_error = None;
        cx.notify();

        let work = cx.background_executor().spawn(async move {
            if needs_push {
                scm::push(&cwd)?;
            }
            scm::pr_create(&cwd, &title, &body, &base, &head, draft)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Switching projects closes the dialog but not the request.
                let open = this.pr_modal.as_mut().filter(|modal| modal.id == modal_id);
                match (result, open) {
                    (Ok(url), open) => {
                        if open.is_some() {
                            this.close_pr_modal();
                            this.mutated(cx);
                            this.load_pr(cx);
                        }
                        cx.open_url(url.trim());
                    }
                    (Err(error), Some(modal)) => {
                        modal.submitting = false;
                        modal.submit_error = Some(error);
                    }
                    (Err(error), None) => Self::fail(error, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_git(
            "sync".into(),
            |path| scm::sync(&path),
            |this, _, cx| this.load_pr(cx),
            window,
            cx,
        );
    }
    fn create_pr(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.index(cx);
        let needs_push = index
            .as_ref()
            .is_some_and(|i| i.ahead > 0 || i.upstream.is_none());
        let question = Self::on_default(index.as_ref()).then(|| {
            Self::default_branch_question(
                true,
                index
                    .as_ref()
                    .and_then(|i| i.branch.as_deref())
                    .unwrap_or_default(),
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Some((question, ok)) = question {
                let Ok(ask) = this.update_in(cx, |_, window, cx| {
                    // The form that follows is what publishes.
                    Self::confirm(question, None, ok, PromptLevel::Warning, window, cx)
                }) else {
                    return;
                };
                if !ask.await {
                    return;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.open_pr_modal(needs_push, window, cx);
            });
        })
        .detach();
    }

    fn open_menu(&mut self, kind: MenuKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.as_ref().is_some_and(|m| m.kind == kind) {
            self.menu = None;
            cx.notify();
            return;
        }
        self.menu = None;
        let index = self.index(cx);
        let items: Vec<MenuItem> = match kind {
            MenuKind::Branch => {
                let can_pull = index
                    .as_ref()
                    .is_some_and(|i| i.remote.is_some() && i.upstream.is_some());
                let pulling = self.busy.as_deref() == Some("pull");
                let rebasing = self.busy.as_deref() == Some("rebase");
                let base_branch = index.as_ref().and_then(|i| i.default_branch.clone());
                let can_rebase = base_branch.is_some()
                    && !Self::on_default(index.as_ref())
                    && !self.rebase.as_ref().is_some_and(|r| r.in_progress);
                let mut branch_items: Vec<MenuItem> = vec![
                    MenuAction::new(
                        "pull",
                        if pulling {
                            tr("Pulling…")
                        } else {
                            tr("Pull")
                        },
                    )
                    .icon(if pulling { "loader" } else { "refresh-cw" })
                    .disabled(self.busy.is_some() || !can_pull)
                    .into(),
                ];
                if let Some(base) = base_branch {
                    let label = if rebasing {
                        tr("Rebasing…").into()
                    } else {
                        tr_fmt("Rebase on {base}", &[("base", &base)])
                    };
                    branch_items.push(
                        MenuAction::new("rebase-base", label)
                            .icon(if rebasing { "loader" } else { "git-merge" })
                            .disabled(self.busy.is_some() || !can_rebase)
                            .into(),
                    );
                }
                branch_items
            }
            MenuKind::Commit => {
                let (can_push, can_push_pr) = self.push_options(cx);
                vec![
                    MenuAction::new("push", tr("Commit & Push"))
                        .disabled(!can_push)
                        .into(),
                    MenuAction::new("push-pr", tr("Commit, Push & Create PR"))
                        .disabled(!can_push_pr)
                        .into(),
                    MenuItem::Separator,
                    MenuAction::new("amend", tr("Amend Last Commit"))
                        .checked(self.amend.is_some())
                        .into(),
                ]
            }
        };
        let (label, width) = match kind {
            MenuKind::Branch => (tr("Branch actions"), 184.),
            MenuKind::Commit => (tr("Commit options"), 192.),
        };
        let menu = cx.new(|cx| {
            Menu::new(label, items, window, cx)
                .width(width)
                .style(MenuStyle::Git)
        });
        let events = cx.subscribe_in(
            &menu,
            window,
            move |this, _, event: &MenuEvent, window, cx| {
                this.menu = None;
                if let MenuEvent::Picked(id, _) = event {
                    match id.as_ref() {
                        "pull" => this.pull(window, cx),
                        "rebase-base" => {
                            if let Some(base) =
                                this.index(cx).and_then(|i| i.default_branch.clone())
                            {
                                this.rebase_onto_base(base, window, cx);
                            }
                        }
                        "push" => this.commit(true, false, window, cx),
                        "push-pr" => this.commit(true, true, window, cx),
                        "amend" => this.toggle_amend(window, cx),
                        _ => {}
                    }
                }
                cx.notify();
            },
        );
        self.menu = Some(OpenMenu {
            kind,
            menu,
            _events: events,
        });
        cx.notify();
    }
    fn push_options(&self, cx: &App) -> (bool, bool) {
        let index = self.git.read(cx).index.as_ref();
        let has_remote = index.is_some_and(|i| i.remote.is_some());
        let diverged = index.is_some_and(|i| i.ahead > 0 && i.behind > 0);
        let head_pushed = index.is_some_and(|i| i.head_pushed);
        let can_push = self.can_commit(cx)
            && has_remote
            && !diverged
            && (self.amend.is_none() || !head_pushed);
        let open_pr = self.pr.as_ref().is_some_and(|p| p.state == "open");
        (can_push, can_push && !open_pr && !Self::on_default(index))
    }

    fn rebase_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let status = self.rebase.as_ref().filter(|r| r.in_progress);
        if status.is_none() && self.rebase_error.is_none() {
            return None;
        }
        let busy = self.busy.is_some();
        let conflicts = status.map(|s| s.conflicts.clone()).unwrap_or_default();
        let in_progress = status.is_some();
        let has_conflicts = !conflicts.is_empty();
        let summary = if has_conflicts {
            count_text(
                conflicts.len() as i64,
                "{count} conflicted file",
                "{count} conflicted files",
            )
        } else {
            tr("All conflicts resolved").into()
        };
        Some(
            div()
                .id("changes-rebase-panel")
                .debug_selector(|| "changes-rebase-panel".into())
                .flex_shrink_0()
                .border_b_1()
                .border_color(stroke())
                .bg(Hsla::from(rgb(AMBER_400)).opacity(0.08))
                .p_2()
                .flex()
                .flex_col()
                .gap(px(6.))
                .when(in_progress, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(icon("git-merge", 13.).text_color(rgb(AMBER_400)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(content(0.95))
                                    .child(tr("Rebase in progress")),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.))
                                    .text_color(rgb(if has_conflicts {
                                        AMBER_400
                                    } else {
                                        DIFF_ADD
                                    }))
                                    .child(summary),
                            ),
                    )
                    .when(has_conflicts, |d| {
                        d.child(
                            div()
                                .id("changes-rebase-conflicts")
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .max_h(px(128.))
                                .overflow_y_scroll()
                                .children(conflicts.iter().enumerate().map(|(ix, path)| {
                                    let file_for_agent = path.clone();
                                    let full_path = PathBuf::from(&self.cwd)
                                        .join(path)
                                        .to_string_lossy()
                                        .into_owned();
                                    div()
                                        .id(("changes-rebase-file", ix))
                                        .h(px(24.))
                                        .px(px(6.))
                                        .rounded(px(5.))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .hover(|s| s.bg(content(0.06)))
                                        .child(
                                            div()
                                                .id(("changes-rebase-open", ix))
                                                .role(Role::Button)
                                                .aria_label(SharedString::from(path.clone()))
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(11.))
                                                .text_color(content(0.85))
                                                .cursor_pointer()
                                                .child(path.clone())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.emit(ChangesEvent::OpenDiff {
                                                        cwd: this.cwd.clone(),
                                                        path: Some(full_path.clone()),
                                                        staged: false,
                                                    });
                                                })),
                                        )
                                        .child(
                                            div()
                                                .id(("changes-rebase-resolve", ix))
                                                .debug_selector(move || {
                                                    format!("changes-rebase-resolve-{ix}")
                                                })
                                                .role(Role::Button)
                                                .aria_label(tr("Resolve with agent"))
                                                .flex_shrink_0()
                                                .h(px(20.))
                                                .px(px(6.))
                                                .rounded(px(4.))
                                                .flex()
                                                .items_center()
                                                .gap(px(4.))
                                                .bg(content(0.08))
                                                .text_size(px(10.))
                                                .text_color(content(0.85))
                                                .cursor_pointer()
                                                .hover(|s| {
                                                    s.bg(content(0.14)).text_color(content(1.))
                                                })
                                                .child(icon("wand", 10.))
                                                .child(tr("Resolve with agent"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.resolve_conflicts(
                                                        vec![file_for_agent.clone()],
                                                        cx,
                                                    );
                                                })),
                                        )
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .when(has_conflicts, |d| {
                                let all_files = conflicts.clone();
                                d.child(
                                    div()
                                        .id("changes-rebase-resolve-all")
                                        .debug_selector(|| "changes-rebase-resolve-all".into())
                                        .role(Role::Button)
                                        .aria_label(tr("Resolve all with agent"))
                                        .h(px(24.))
                                        .px(px(8.))
                                        .rounded(px(5.))
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .bg(content(0.92))
                                        .text_color(background_base())
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(content(0.82)))
                                        .child(icon("wand", 11.).text_color(background_base()))
                                        .child(tr("Resolve all with agent"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.resolve_conflicts(all_files.clone(), cx);
                                        })),
                                )
                            })
                            .child({
                                let can_continue = !has_conflicts && !busy;
                                div()
                                    .id("changes-rebase-continue")
                                    .debug_selector(|| "changes-rebase-continue".into())
                                    .role(Role::Button)
                                    .aria_label(tr("Continue rebase"))
                                    .h(px(24.))
                                    .px(px(8.))
                                    .rounded(px(5.))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .bg(if can_continue {
                                        Hsla::from(rgb(0x10b981)).opacity(0.22)
                                    } else {
                                        content(0.06)
                                    })
                                    .text_color(if can_continue {
                                        rgb(0x6ee7b7).into()
                                    } else {
                                        content(0.4)
                                    })
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .when(can_continue, |d| {
                                        d.cursor_pointer()
                                            .hover(|s| {
                                                s.bg(Hsla::from(rgb(0x10b981)).opacity(0.32))
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.rebase_continue(window, cx);
                                            }))
                                    })
                                    .child(tr("Continue rebase"))
                            })
                            .child(
                                div()
                                    .id("changes-rebase-abort")
                                    .debug_selector(|| "changes-rebase-abort".into())
                                    .role(Role::Button)
                                    .aria_label(tr("Abort rebase"))
                                    .h(px(24.))
                                    .px(px(8.))
                                    .rounded(px(5.))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .bg(Hsla::from(rgb(0xf43f5e)).opacity(0.16))
                                    .text_color(rgb(0xfda4af))
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .when(busy, |d| d.opacity(0.4))
                                    .when(!busy, |d| {
                                        d.cursor_pointer()
                                            .hover(|s| {
                                                s.bg(Hsla::from(rgb(0xf43f5e)).opacity(0.26))
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.rebase_abort(window, cx);
                                            }))
                                    })
                                    .child(tr("Abort rebase")),
                            ),
                    )
                })
                .when_some(self.rebase_error.clone(), |d, err| {
                    d.child(
                        div()
                            .id("changes-rebase-error")
                            .role(Role::Alert)
                            .text_size(px(11.))
                            .text_color(rgb(0xf87171))
                            .child(err),
                    )
                })
                .into_any_element(),
        )
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let index = self.git.read(cx).index.clone();
        let busy = self.busy.is_some();
        let menu_open = self
            .menu
            .as_ref()
            .is_some_and(|m| m.kind == MenuKind::Branch);
        let branch = index.as_ref().and_then(|i| i.branch.clone());
        let index = index.unwrap_or_default();
        pane_header("changes-header", tr("Changes"))
            .when_some(branch.clone(), |d, branch| {
                d.child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(icon("git-branch-hi", 12.).text_color(content(0.5)))
                        .child(div().min_w_0().truncate().child(branch))
                        .when(index.ahead > 0, |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .font_features(tabular())
                                    .text_size(px(11.))
                                    .text_color(content(0.4))
                                    .child(format!("↑{}", index.ahead)),
                            )
                        })
                        .when(index.behind > 0, |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .font_features(tabular())
                                    .text_size(px(11.))
                                    .text_color(content(0.4))
                                    .child(format!("↓{}", index.behind)),
                            )
                        }),
                )
            })
            .when(branch.is_none(), |d| {
                d.child(div().flex_shrink_0().child(tr("Changes")))
            })
            .when_some(self.status.clone(), |d, status| {
                d.child(
                    div()
                        .id("changes-status")
                        .role(Role::Status)
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(content(0.5))
                        .child(status),
                )
            })
            .child(div().ml_auto())
            .when(branch.is_some(), |d| {
                d.child(
                    div()
                        .id("branch-actions")
                        .role(Role::Button)
                        .aria_label(tr("Branch actions"))
                        .aria_expanded(menu_open)
                        .group("branch-actions")
                        .relative()
                        .size(px(24.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .child(self.branch_anchor.probe())
                        .when(busy, |d| d.opacity(0.4))
                        .when(menu_open, |d| d.bg(content(0.1)))
                        .when(!busy && !menu_open, |d| d.hover(|s| s.bg(content(0.05))))
                        .child(if self.busy.as_deref() == Some("pull") {
                            spinner("pull-spin", "loader", 14.)
                        } else {
                            icon("more-horizontal", 16.)
                                .text_color(content(if menu_open { 1. } else { 0.5 }))
                                .group_hover("branch-actions", |s| s.text_color(content(1.)))
                                .into_any_element()
                        })
                        .when(!busy, |d| {
                            d.on_click(cx.listener(|this, _, window, cx| {
                                this.open_menu(MenuKind::Branch, window, cx)
                            }))
                        }),
                )
            })
    }

    fn commit_box(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let index = self.git.read(cx).index.clone();
        let has_files = index.as_ref().is_some_and(|i| !i.files.is_empty());
        let generating = self.busy.as_deref() == Some("generate");
        let can_generate = has_files && self.busy.is_none();
        let can_commit = self.can_commit(cx);
        let amend = self.amend.is_some();
        let can_open_menu =
            index.as_ref().is_some_and(|i| i.branch.is_some()) && self.busy.is_none();
        let menu_open = self
            .menu
            .as_ref()
            .is_some_and(|m| m.kind == MenuKind::Commit);
        let placeholder = if amend {
            tr_fmt("Amend message ({mod}↩ to amend)", &[("mod", &MOD)])
        } else {
            tr_fmt("Message ({mod}↩ to commit)", &[("mod", &MOD)])
        };
        self.message
            .update(cx, |m, cx| m.set_placeholder(placeholder, cx));
        // `bg-content` buttons with `text-background-base`, 40% when unavailable.
        let solid: Hsla = content(1.);
        let face = if can_commit { solid } else { content(0.4) };
        let ink = crate::theme::background_base();
        let generate_label = if generating {
            tr("Cancel commit message generation")
        } else {
            tr("Generate commit message")
        };
        div()
            .relative()
            .flex_shrink_0()
            .border_b_1()
            .border_color(stroke())
            .p_2()
            .child(self.commit_box.layout_probe())
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .w_full()
                            .rounded_md()
                            .bg(content(0.1))
                            .py_1()
                            .pl_2()
                            .pr_8()
                            .text_size(px(13.))
                            .line_height(px(20.))
                            .text_color(content(1.))
                            .when(self.busy.is_some(), |d| d.opacity(0.4))
                            .child(self.message.clone()),
                    )
                    .child(
                        div()
                            .id("generate-commit-message")
                            .role(Role::Button)
                            .aria_label(generate_label)
                            .group("generate")
                            .absolute()
                            .top_1()
                            .right_1()
                            .size(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .bg(content(0.1))
                            .when(!generating && !can_generate, |d| d.opacity(0.4))
                            .when(generating || can_generate, |d| {
                                d.hover(|s| s.bg(content(0.2)))
                            })
                            .child(if generating {
                                div()
                                    .relative()
                                    .size(px(14.))
                                    .child(
                                        div()
                                            .absolute()
                                            .group_hover("generate", |s| s.opacity(0.))
                                            .child(spinner("generate-spin", "loader", 14.)),
                                    )
                                    .child(
                                        icon("x", 14.)
                                            .absolute()
                                            .text_color(content(1.))
                                            .opacity(0.)
                                            .group_hover("generate", |s| s.opacity(1.)),
                                    )
                                    .into_any_element()
                            } else {
                                icon("wand", 12.).text_color(content(1.)).into_any_element()
                            })
                            .when(generating || can_generate, |d| {
                                d.on_click(cx.listener(move |this, _, window, cx| {
                                    if generating {
                                        this.cancel_generate();
                                        cx.notify();
                                    } else {
                                        this.generate(window, cx);
                                    }
                                }))
                            }),
                    ),
            )
            .child(
                div()
                    .relative()
                    .mt(px(6.))
                    .flex()
                    .child(self.commit_anchor.probe())
                    .child(
                        div()
                            .id("commit")
                            .role(Role::Button)
                            .aria_label(if amend {
                                tr("Amend Commit")
                            } else {
                                tr("Commit")
                            })
                            .h(px(28.))
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(6.))
                            .rounded_l_md()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .bg(face)
                            .text_color(ink)
                            .child(icon("check-2", 14.).text_color(ink))
                            .child(if amend {
                                tr("Amend Commit")
                            } else {
                                tr("Commit")
                            })
                            .when(can_commit, |d| {
                                d.on_click(cx.listener(|this, _, window, cx| {
                                    this.commit(false, false, window, cx)
                                }))
                            }),
                    )
                    .child(
                        div()
                            .id("commit-options")
                            .role(Role::Button)
                            .aria_label(tr("Commit options"))
                            .aria_expanded(menu_open)
                            .size(px(28.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_r_md()
                            .border_l_1()
                            .border_color(ink.opacity(0.1))
                            .bg(if menu_open { solid } else { face })
                            .when(can_open_menu && !menu_open, |d| {
                                d.hover(move |s| {
                                    s.bg(if can_commit { content(0.8) } else { solid })
                                })
                            })
                            .child(icon("chevron-down-2", 14.).text_color(ink))
                            .when(can_open_menu, |d| {
                                d.on_click(cx.listener(|this, _, window, cx| {
                                    this.open_menu(MenuKind::Commit, window, cx)
                                }))
                            }),
                    ),
            )
            .when_some(index, |d, index| d.child(self.sync_actions(&index, cx)))
    }

    fn sync_actions(&self, index: &DiffIndex, cx: &mut Context<Self>) -> AnyElement {
        if index.remote.is_none() {
            return div().into_any_element();
        }
        let busy = self.busy.is_some();
        let (ahead, behind) = (index.ahead, index.behind);
        let has_open_pr = self.pr.as_ref().is_some_and(|p| p.state == "open");
        let on_default = Self::on_default(Some(index));
        let diverged = ahead > 0 && behind > 0;
        let files = index.files.len();
        let can_publish = index.upstream.is_none();
        let can_sync = index.upstream.is_some() && (ahead > 0 || behind > 0);
        let can_create_pr = index.branch.is_some()
            && index.default_branch.is_some()
            && !has_open_pr
            && !on_default
            && !diverged
            && files == 0
            && index.ahead_of_default > 0
            && behind == 0;
        let can_view_pr = has_open_pr && self.pr.as_ref().is_some_and(|p| !p.url.is_empty());
        let show_create = !has_open_pr && !on_default;
        if !can_publish && !can_sync && !show_create && !has_open_pr {
            return div().into_any_element();
        }
        let dest = index.upstream.clone().unwrap_or_else(|| {
            format!(
                "{}/{}",
                index.remote.as_deref().unwrap_or("origin"),
                index.branch.as_deref().unwrap_or("HEAD")
            )
        });
        let syncing = self.busy.as_deref() == Some("sync");
        let sync_title = if syncing {
            tr("Synchronizing Changes...").to_owned()
        } else if can_publish {
            index
                .branch
                .as_ref()
                .map_or(tr("Publish Branch").into(), |b| {
                    tr_fmt("Publish Branch \"{branch}\"", &[("branch", b)])
                })
        } else if behind > 0 && ahead > 0 {
            tr_fmt(
                "Pull {behind} and push {ahead} commits between {dest}",
                &[("behind", &behind), ("ahead", &ahead), ("dest", &dest)],
            )
        } else if behind > 0 {
            if behind == 1 {
                tr_fmt(
                    "Pull {behind} commit from {dest}",
                    &[("behind", &behind), ("dest", &dest)],
                )
            } else {
                tr_fmt(
                    "Pull {behind} commits from {dest}",
                    &[("behind", &behind), ("dest", &dest)],
                )
            }
        } else if ahead == 1 {
            tr_fmt(
                "Push {ahead} commit to {dest}",
                &[("ahead", &ahead), ("dest", &dest)],
            )
        } else {
            tr_fmt(
                "Push {ahead} commits to {dest}",
                &[("ahead", &ahead), ("dest", &dest)],
            )
        };
        let button = |id: &'static str, title: String, enabled: bool| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(SharedString::from(title))
                .h(px(28.))
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .px_2()
                .rounded_md()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .bg(content(0.1))
                .text_color(content(1.))
                .when(!enabled, |d| d.opacity(0.4))
                .when(enabled, |d| d.hover(|s| s.bg(content(0.15))))
        };
        let glyph = |path: &'static str| icon(path, 14.).text_color(content(1.)).into_any_element();
        div()
            .mt(px(6.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .when(can_publish, |d| {
                d.child(
                    button("publish-branch", sync_title.clone(), !busy)
                        .child(if syncing {
                            spinner("sync-spin", "loader", 14.)
                        } else {
                            glyph("cloud-upload")
                        })
                        .child(div().min_w_0().truncate().child(tr("Publish Branch")))
                        .when(!busy, |d| {
                            d.on_click(cx.listener(|this, _, window, cx| this.sync(window, cx)))
                        }),
                )
            })
            .when(!can_publish && can_sync, |d| {
                d.child(
                    button("sync-changes", sync_title.clone(), !busy)
                        .child(if syncing {
                            spinner("sync-spin", "refresh-cw", 14.)
                        } else {
                            glyph("refresh-cw")
                        })
                        .child(div().min_w_0().truncate().child(tr("Sync Changes")))
                        .when(behind > 0, |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .font_features(tabular())
                                    .text_color(content(0.55))
                                    .child(format!("↓{behind}")),
                            )
                        })
                        .when(ahead > 0, |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .font_features(tabular())
                                    .text_color(content(0.55))
                                    .child(format!("↑{ahead}")),
                            )
                        })
                        .when(!busy, |d| {
                            d.on_click(cx.listener(|this, _, window, cx| this.sync(window, cx)))
                        }),
                )
            })
            .when(show_create, |d| {
                let title = index
                    .default_branch
                    .as_ref()
                    .map_or(tr("Create pull request").to_owned(), |b| {
                        tr_fmt("Create a pull request into {branch}", &[("branch", b)])
                    });
                let enabled = can_create_pr && !busy;
                d.child(
                    button("create-pr", title, enabled)
                        .child(if self.busy.as_deref() == Some("pr") {
                            spinner("pr-spin", "loader", 14.)
                        } else {
                            glyph("git-pull-request")
                        })
                        .child(tr("Create PR"))
                        .when(enabled, |d| {
                            d.on_click(
                                cx.listener(|this, _, window, cx| this.create_pr(window, cx)),
                            )
                        }),
                )
            })
            .when(has_open_pr, |d| {
                let pr = self.pr.clone().unwrap_or(Pr {
                    number: 0,
                    title: String::new(),
                    url: String::new(),
                    state: String::new(),
                });
                let title = if pr.title.is_empty() {
                    tr("View pull request").to_owned()
                } else {
                    tr_fmt(
                        "View PR #{number}: {title}",
                        &[("number", &pr.number), ("title", &pr.title)],
                    )
                };
                let enabled = can_view_pr && !busy;
                let url = pr.url.clone();
                d.child(
                    button("view-pr", title, enabled)
                        .child(glyph("external-link"))
                        .child(div().min_w_0().truncate().child(if pr.number > 0 {
                            tr_fmt("View PR #{number}", &[("number", &pr.number)])
                        } else {
                            tr("View PR").into()
                        }))
                        .when(enabled, |d| d.on_click(move |_, _, cx| cx.open_url(&url))),
                )
            })
            .into_any_element()
    }

    fn hover_line(&mut self, ix: usize, hovering: bool, cx: &mut Context<Self>) {
        let next = if hovering {
            Some(ix)
        } else if self.hovered == Some(ix) {
            None
        } else {
            self.hovered
        };
        if next != self.hovered {
            self.hovered = next;
            cx.notify();
        }
    }
    fn line(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let index = self.git.read(cx).index.clone();
        let files = index.as_ref().map_or(&[][..], |i| &i.files[..]);
        let busy = self.busy.is_some();
        match self.lines[ix].clone() {
            Line::Section(kind) => {
                let (title, open) = match kind {
                    Kind2::Staged => (tr("Staged Changes"), self.staged_open),
                    Kind2::Unstaged => (tr("Changes"), self.changes_open),
                };
                let count = files
                    .iter()
                    .filter(|f| match kind {
                        Kind2::Staged => f.staged,
                        Kind2::Unstaged => f.unstaged,
                    })
                    .count();
                let tree = self.view == ChangesView::Tree;
                let actions: Vec<(&'static str, &'static str, &'static str)> = match kind {
                    Kind2::Staged => vec![
                        ("open-all-staged", tr("Open All Changes"), "file-diff"),
                        ("unstage-all", tr("Unstage All Changes"), "minus-sign"),
                    ],
                    Kind2::Unstaged => vec![
                        ("open-all-unstaged", tr("Open All Changes"), "file-diff"),
                        ("discard-all", tr("Discard All Changes"), "undo"),
                        ("stage-all", tr("Stage All Changes"), "plus"),
                    ],
                };
                div()
                    .h(px(ROW))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px(px(6.))
                    .child(
                        div()
                            .id(("section", ix))
                            .role(Role::Button)
                            .aria_label(title)
                            .aria_expanded(open)
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                icon(
                                    if open {
                                        "chevron-down"
                                    } else {
                                        "chevron-right"
                                    },
                                    14.,
                                )
                                .text_color(content(0.5)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(content(0.55))
                                    .child(title.to_uppercase()),
                            )
                            .child(
                                div()
                                    .ml_1()
                                    .h_4()
                                    .min_w_4()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .bg(accent_color().opacity(0.8))
                                    .px_1()
                                    .text_size(px(8.))
                                    .text_color(white(1.))
                                    .child(count.to_string()),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                match kind {
                                    Kind2::Staged => this.staged_open = !this.staged_open,
                                    Kind2::Unstaged => this.changes_open = !this.changes_open,
                                }
                                this.rebuild(cx);
                            })),
                    )
                    .child(
                        icon_action(
                            ("view", ix),
                            if tree {
                                tr("View as List")
                            } else {
                                tr("View as Tree")
                            },
                            if tree { "list-bullet" } else { "folder-tree" },
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view = match this.view {
                                ChangesView::List => ChangesView::Tree,
                                ChangesView::Tree => ChangesView::List,
                            };
                            cx.emit(ChangesEvent::View(this.view));
                            this.rebuild(cx);
                        })),
                    )
                    .children(actions.into_iter().map(|(id, label, path)| {
                        icon_action(id, label, path, true)
                            .on_click(cx.listener(move |this, _, window, cx| match id {
                                "unstage-all" => this.run_all(FileAction::Unstage, window, cx),
                                "discard-all" => this.run_all(FileAction::Discard, window, cx),
                                "stage-all" => this.run_all(FileAction::Stage, window, cx),
                                _ => cx.emit(ChangesEvent::OpenDiff {
                                    cwd: this.cwd.clone(),
                                    path: None,
                                    staged: kind == Kind2::Staged,
                                }),
                            }))
                            .into_any_element()
                    }))
                    .into_any_element()
            }
            Line::Dir {
                kind,
                path,
                name,
                depth,
                status,
                open,
            } => {
                let key = format!("{}:{path}", kind.key());
                let stage = kind == Kind2::Unstaged;
                let folder = path.clone();
                div()
                    .id(("change-dir", ix))
                    .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                        this.hover_line(ix, *hovering, cx)
                    }))
                    .h(px(ROW))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl(px(8. + depth as f32 * 12.))
                    .pr_2()
                    .text_color(content(1.))
                    .hover(|s| s.bg(content(0.05)))
                    .child(
                        div()
                            .id(("change-dir-toggle", ix))
                            .role(Role::TreeItem)
                            .aria_label(SharedString::from(path.clone()))
                            .aria_expanded(open)
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .size_4()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        icon(
                                            if open {
                                                "chevron-down"
                                            } else {
                                                "chevron-right"
                                            },
                                            14.,
                                        )
                                        .text_color(content(0.5)),
                                    ),
                            )
                            .child(file_type_icon(&name, true, open, 16.))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(name.clone()),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.collapsed.remove(&key) {
                                    this.collapsed.insert(key.clone());
                                }
                                this.rebuild(cx);
                            })),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .map(|d| {
                                if self.hovered == Some(ix) {
                                    d.flex()
                                } else {
                                    d.hidden()
                                }
                            })
                            .items_center()
                            .child(
                                icon_action(
                                    ("dir-action", ix),
                                    if stage {
                                        tr_fmt("Stage Changes in {path}", &[("path", &path)])
                                    } else {
                                        tr_fmt("Unstage Changes in {path}", &[("path", &path)])
                                    },
                                    if stage { "plus" } else { "minus-sign" },
                                    !busy,
                                )
                                .when(!busy, |d| {
                                    d.on_click(cx.listener(move |this, _, window, cx| {
                                        this.run_folder(folder.clone(), stage, window, cx)
                                    }))
                                }),
                            ),
                    )
                    .child(
                        div()
                            .w(px(14.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(status.as_deref().map_or(content(0.4), status_color)),
                            ),
                    )
                    .into_any_element()
            }
            Line::File { kind, file, depth } => {
                let Some(file) = files.get(file).cloned() else {
                    return div().h(px(ROW)).into_any_element();
                };
                let active = self
                    .selected
                    .as_ref()
                    .is_some_and(|(rel, k)| rel == &file.relative && *k == kind);
                let name = basename(&file.relative).to_owned();
                let dir = if depth.is_some() {
                    ""
                } else {
                    dirname(&file.relative)
                };
                let relative = file.relative.clone();
                let open_path = file.path.clone();
                let can_open = file.status != "deleted";
                let row_file = file.clone();
                let stage_file = file.clone();
                div()
                    .id(("change-row", ix))
                    .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                        this.hover_line(ix, *hovering, cx)
                    }))
                    .h(px(ROW))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pr_2()
                    .map(|d| match depth {
                        Some(depth) => d.pl(px(8. + depth as f32 * 12.)),
                        None => d.pl_2(),
                    })
                    .text_color(content(1.))
                    .when(active, |d| d.bg(selection()))
                    .when(!active, |d| d.hover(|s| s.bg(content(0.05))))
                    .child(
                        div()
                            .id(("change-open", ix))
                            .role(Role::Button)
                            .aria_label(SharedString::from(file.relative.clone()))
                            .h_full()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .when(depth.is_some(), |d| d.child(div().size_4().flex_shrink_0()))
                            .child(file_type_icon(&name, false, false, 16.))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .items_baseline()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(name),
                                    )
                                    .when(!dir.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .ml(px(6.))
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(11.))
                                                .text_color(content(0.4))
                                                .child(dir.to_owned()),
                                        )
                                    }),
                            )
                            .when(can_open, |d| {
                                d.on_click(cx.listener(move |this, _, _, cx| {
                                    this.selected = Some((relative.clone(), kind));
                                    cx.emit(ChangesEvent::OpenDiff {
                                        cwd: this.cwd.clone(),
                                        path: Some(open_path.clone()),
                                        staged: kind == Kind2::Staged,
                                    });
                                    cx.notify();
                                }))
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .items_center()
                            .map(|d| {
                                if active || self.hovered == Some(ix) {
                                    d.flex()
                                } else {
                                    d.hidden()
                                }
                            })
                            .when(kind == Kind2::Unstaged, |d| {
                                d.child(
                                    icon_action(
                                        ("discard", ix),
                                        tr("Discard Changes"),
                                        "undo",
                                        !busy,
                                    )
                                    .when(!busy, |d| {
                                        d.on_click(cx.listener(move |this, _, window, cx| {
                                            this.run_file(
                                                row_file.clone(),
                                                FileAction::Discard,
                                                window,
                                                cx,
                                            )
                                        }))
                                    }),
                                )
                            })
                            .child(
                                icon_action(
                                    ("stage", ix),
                                    if kind == Kind2::Staged {
                                        tr("Unstage Changes")
                                    } else {
                                        tr("Stage Changes")
                                    },
                                    if kind == Kind2::Staged {
                                        "minus-sign"
                                    } else {
                                        "plus"
                                    },
                                    !busy,
                                )
                                .when(!busy, |d| {
                                    d.on_click(cx.listener(move |this, _, window, cx| {
                                        let action = if kind == Kind2::Staged {
                                            FileAction::Unstage
                                        } else {
                                            FileAction::Stage
                                        };
                                        this.run_file(stage_file.clone(), action, window, cx)
                                    }))
                                }),
                            ),
                    )
                    .child(
                        div()
                            .w(px(14.))
                            .flex_shrink_0()
                            .flex()
                            .justify_end()
                            .font_family(crate::fonts::mono())
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(status_color(&file.status))
                            .child(status_letter(&file.status)),
                    )
                    .into_any_element()
            }
        }
    }
}

/// A provider CLI and model for one-off text, `None` for its default model.
pub(crate) type TextHarness = (Kind, PathBuf, Option<String>);

/// pickTextHarness: `chosen` (the background model picked in Settings) when
/// installed, else `preferred`, then Claude Code, then Codex on their default
/// models.
pub(crate) fn pick_text_harness(
    preferred: Kind,
    chosen: Option<(Kind, Option<String>)>,
) -> Option<TextHarness> {
    chosen
        .and_then(|(kind, model)| provider::resolve(kind).map(|binary| (kind, binary, model)))
        .or_else(|| {
            [preferred, Kind::Claude, Kind::Codex]
                .into_iter()
                .find_map(|kind| provider::resolve(kind).map(|binary| (kind, binary, None)))
        })
}

/// generateCommitMessage: a message for the staged changes, written by a
/// read-only turn of `kind`. Blocking.
pub(crate) fn generate_commit_message(
    harness: TextHarness,
    cwd: PathBuf,
    cancel: Arc<AtomicBool>,
) -> Result<String, String> {
    let kind = harness.0;
    let context = scm::staged_context(&cwd)?;
    let prompt =
        scm::commit_message_prompt(context.branch.as_deref(), &context.summary, &context.patch);
    let output = text_prompt(harness, cwd, prompt, cancel)?;
    scm::parse_commit_message(&output).ok_or_else(|| {
        let snippet: String = output
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(240)
            .collect();
        if snippet.is_empty() {
            tr_fmt(
                "Could not generate a commit message. {provider} returned no text.",
                &[("provider", &kind.label())],
            )
        } else {
            tr_fmt(
                "Could not generate a commit message. Model replied: {snippet}",
                &[("snippet", &snippet)],
            )
        }
    })
}

/// generatePrContent, falling back to the commits, then `gh pr create`; the
/// new pull request's URL. Blocking.
pub(crate) fn create_pr_blocking(
    harness: Option<TextHarness>,
    cwd: &std::path::Path,
) -> Result<String, String> {
    let range = scm::range_context(cwd)?;
    let parsed = harness.and_then(|harness| {
        let output = text_prompt(
            harness,
            cwd.to_path_buf(),
            scm::pr_content_prompt(&range),
            Arc::new(AtomicBool::new(false)),
        )
        .ok()?;
        scm::parse_pr_content(&output)
    });
    let (fallback_title, fallback_body) = scm::fallback_pr_content(&range);
    let title = parsed
        .as_ref()
        .map(|(t, _)| t.clone())
        .filter(|t| !t.is_empty())
        .unwrap_or(fallback_title);
    let body = parsed
        .map(|(_, b)| b)
        .filter(|b| !b.is_empty())
        .unwrap_or(fallback_body);
    scm::pr_create(cwd, &title, &body, &range.base, &range.head, false)
}

/// A read-only one-shot turn, as the React text harness runs: the final
/// assistant message's text.
fn text_prompt(
    (kind, binary, model): TextHarness,
    cwd: PathBuf,
    prompt: String,
    cancel: Arc<AtomicBool>,
) -> Result<String, String> {
    let request = Request {
        kind,
        binary,
        cwd,
        prompt,
        provider_id: None,
        model,
        settings: Settings {
            access: AccessMode::ReadOnly,
            ..Default::default()
        },
    };
    let mut text = String::new();
    provider::run(request, cancel.clone(), |events| {
        if cancel.load(Ordering::SeqCst) {
            return Err("Cancelled".into());
        }
        for event in events {
            match event {
                Event::BeginAssistant => text.clear(),
                Event::Text(chunk) => text.push_str(&chunk),
                _ => {}
            }
        }
        Ok(())
    })?;
    Ok(text)
}

impl Changes {
    fn render_pr_modal(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let modal = self.pr_modal.as_ref()?;
        let can_submit = !modal.submitting
            && !modal.title.read(cx).content.trim().is_empty()
            && !modal.base.trim().is_empty();
        let submitting = modal.submitting;
        let generating = modal.generating;
        let draft = modal.draft;
        let base_label = modal.base.clone();
        let branch_summary = format!("{} → {}", modal.head, modal.base);
        let is_remote = natsu_core::files::remote::is_remote(&modal.cwd);
        let base_menu = modal.base_menu.as_ref().map(|open| {
            menu_popover(&open.menu, Anchor::Slot(modal.base_anchor.clone()), cx)
                .align(Align::Start)
        });
        let entity = cx.entity();
        let dismiss_entity = entity.clone();
        let card = crate::modal::card().w(px(520.)).child(
            crate::modal::card_body()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(crate::modal::title(tr("Create pull request")))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(content(0.5))
                                .child(branch_summary),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(content(0.7))
                                        .child(tr("Base branch")),
                                )
                                .child(
                                    div()
                                        .id("pr-base-branch")
                                        .role(Role::Button)
                                        .aria_label(tr("Base branch"))
                                        .relative()
                                        .h(px(34.))
                                        .px(px(10.))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.))
                                        .rounded_md()
                                        .border_1()
                                        .border_color(content(0.1))
                                        .bg(content(0.05))
                                        .text_size(px(13.))
                                        .text_color(content(0.9))
                                        .child(modal.base_anchor.probe())
                                        .child(div().min_w_0().truncate().child(base_label))
                                        .child(icon("chevron-down-2", 14.).text_color(content(0.5)))
                                        .when(!submitting, |d| {
                                            d.cursor_pointer()
                                                .hover(|s| s.bg(content(0.08)))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.open_pr_base_menu(window, cx)
                                                }))
                                        }),
                                ),
                        )
                        .when(!is_remote, |d| {
                            d.child(
                                div()
                                    .id("pr-generate-ai")
                                    .role(Role::Button)
                                    .aria_label(if generating {
                                        tr("Cancel generation")
                                    } else {
                                        tr("Generate with AI")
                                    })
                                    .h(px(34.))
                                    .px(px(12.))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .rounded_md()
                                    .border_1()
                                    .border_color(content(0.1))
                                    .bg(content(0.06))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(content(0.85))
                                    .when(submitting, |d| d.opacity(0.4))
                                    .when(!submitting, |d| {
                                        d.cursor_pointer().hover(|s| s.bg(content(0.12))).on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.generate_pr_modal_ai(window, cx)
                                            }),
                                        )
                                    })
                                    .child(if generating {
                                        spinner("pr-ai-spin", "loader", 13.)
                                    } else {
                                        icon("wand", 13.)
                                            .text_color(content(0.85))
                                            .into_any_element()
                                    })
                                    .child(if generating {
                                        tr("Cancel generation")
                                    } else {
                                        tr("Generate with AI")
                                    }),
                            )
                        }),
                )
                .when_some(modal.ai_error.clone(), |d, err| {
                    d.child(
                        div()
                            .px(px(10.))
                            .py(px(6.))
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(AMBER_400).opacity(0.3))
                            .bg(rgb(AMBER_400).opacity(0.1))
                            .text_size(px(11.))
                            .text_color(rgb(AMBER_400))
                            .child(err),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(0.7))
                                .child(tr("Title")),
                        )
                        .child(
                            div()
                                .h(px(34.))
                                .px(px(10.))
                                .flex()
                                .items_center()
                                .rounded_md()
                                .border_1()
                                .border_color(content(0.1))
                                .bg(content(0.05))
                                .child(modal.title.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(0.7))
                                .child(tr("Description")),
                        )
                        .child(
                            div()
                                .px(px(10.))
                                .py(px(8.))
                                .rounded_md()
                                .border_1()
                                .border_color(content(0.1))
                                .bg(content(0.05))
                                .child(modal.description.clone()),
                        ),
                )
                .child(
                    div()
                        .id("pr-draft-toggle")
                        .role(Role::CheckBox)
                        .aria_label(tr("Create as draft"))
                        .aria_toggled(if draft {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .when(!submitting, |d| {
                            d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                if let Some(modal) = &mut this.pr_modal {
                                    modal.draft = !modal.draft;
                                    cx.notify();
                                }
                            }))
                        })
                        .child(
                            div()
                                .size(px(15.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .border_1()
                                .border_color(if draft { accent_color() } else { content(0.25) })
                                .when(draft, |d| {
                                    d.bg(accent_color())
                                        .child(icon("check-2", 11.).text_color(white(1.)))
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(content(0.85))
                                .child(tr("Create as draft")),
                        ),
                )
                .when_some(modal.submit_error.clone(), |d, err| {
                    d.child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(DIFF_DEL))
                            .child(err),
                    )
                })
                .child(
                    crate::modal::actions()
                        .mt(px(4.))
                        .child(
                            crate::modal::disabled(
                                crate::modal::ghost_button("pr-cancel", tr("Cancel")),
                                submitting,
                            )
                            .when(!submitting, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| {
                                    this.close_pr_modal();
                                    cx.notify();
                                }))
                            }),
                        )
                        .child(
                            crate::modal::disabled(
                                crate::modal::primary_button(
                                    "pr-submit",
                                    if draft {
                                        tr("Create Draft Pull Request")
                                    } else {
                                        tr("Create Pull Request")
                                    },
                                ),
                                !can_submit,
                            )
                            .when(can_submit, |d| {
                                d.on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_pr_modal(window, cx)
                                }))
                            }),
                        ),
                ),
        );
        Some(
            div()
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    let idle = this
                        .pr_modal
                        .as_ref()
                        .is_some_and(|m| !m.submitting && m.base_menu.is_none());
                    if event.keystroke.key == "escape" && idle {
                        this.close_pr_modal();
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(crate::modal::window_overlay(
                    window,
                    crate::modal::overlay("create-pr", card, move |_, cx| {
                        dismiss_entity.update(cx, |this, cx| {
                            if this.pr_modal.as_ref().is_some_and(|m| !m.submitting) {
                                this.close_pr_modal();
                                cx.notify();
                            }
                        });
                    }),
                ))
                .children(base_menu)
                .into_any_element(),
        )
    }
}

impl Render for Changes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let available = !self.cwd.is_empty() && self.cwd != "~";
        if !available {
            return div()
                .px_3()
                .py_2()
                .text_size(px(12.))
                .text_color(content(0.5))
                .child(tr("No project folder"))
                .into_any_element();
        }
        let index = self.git.read(cx).index.clone();
        let empty = match &index {
            None => Some(tr("Loading changes…").to_owned()),
            Some(i) if i.files.is_empty() => Some(if i.ahead > 0 || i.behind > 0 {
                sync_status_label(i)
            } else {
                tr("No uncommitted changes").into()
            }),
            _ => None,
        };
        let count = self.lines.len();
        let entity = cx.entity();
        let menu = self.menu.as_ref().map(|open| {
            let anchor = match open.kind {
                MenuKind::Branch => self.branch_anchor.clone(),
                MenuKind::Commit => self.commit_anchor.clone(),
            };
            menu_popover(&open.menu, Anchor::Slot(anchor), cx).align(Align::End)
        });
        div()
            .id("changes")
            .role(Role::TabPanel)
            .aria_label(tr("Changes"))
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.header(cx))
            .children(self.rebase_panel(cx))
            .child(self.commit_box(cx))
            .map(|d| match empty {
                Some(text) => d.child(
                    div().py_1().child(
                        div()
                            .px_3()
                            .py_2()
                            .text_size(px(12.))
                            .text_color(content(0.45))
                            .child(text),
                    ),
                ),
                None => d.child(
                    uniform_list("change-lines", count, move |range, _, cx| {
                        entity.update(cx, |this, cx| {
                            range.map(|ix| this.line(ix, cx)).collect::<Vec<_>>()
                        })
                    })
                    .py_1()
                    .flex_1()
                    .min_h_0(),
                ),
            })
            .children(menu)
            .children(self.render_pr_modal(window, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[gpui::test]
    fn enabling_an_enabled_changes_panel_does_not_reload(cx: &mut gpui::TestAppContext) {
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |window, cx| {
                let git = cx.new(|cx| ProjectGit::new("~".into(), cx));
                cx.new(|cx| Changes::new(git, window, cx))
            })
            .unwrap()
        });
        window
            .update(cx, |changes, _, cx| {
                changes.set_enabled(true, cx);
                let request = changes.pr_request;
                changes.set_enabled(true, cx);
                assert_eq!(request, changes.pr_request);
                changes.set_enabled(false, cx);
                changes.set_enabled(false, cx);
                assert_eq!(request, changes.pr_request);
            })
            .unwrap();
    }
    #[gpui::test]
    async fn publishing_from_the_default_branch_is_named_and_not_the_default_answer(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| cx.set_prompt_builder(crate::modal::prompt_builder));
        let window = cx.add_window(|_, _| gpui::Empty);
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        for (create_pr, label) in [
            (false, "Push to main"),
            (true, "Create pull request from main"),
        ] {
            let (question, ok) = Changes::default_branch_question(create_pr, "main");
            assert_eq!(ok, label);
            for (keys, pushed) in [("enter", false), ("tab enter", true)] {
                let answer = window
                    .update(visual, |_, window, cx| {
                        Changes::confirm(
                            question.clone(),
                            None,
                            ok.clone(),
                            PromptLevel::Critical,
                            window,
                            cx,
                        )
                    })
                    .unwrap();
                visual.run_until_parked();
                visual.simulate_keystrokes(keys);
                visual.run_until_parked();
                assert_eq!(answer.await, pushed, "{label}: {keys}");
            }
        }
    }
    fn f(relative: &str, status: &str) -> ChangedFile {
        ChangedFile {
            path: format!("/r/{relative}"),
            relative: relative.into(),
            status: status.into(),
            additions: 0,
            deletions: 0,
            staged: false,
            unstaged: true,
        }
    }
    #[test]
    fn tree_nests_sorts_and_rolls_status_up() {
        let files = vec![
            f("src/b.rs", "modified"),
            f("src/a.rs", "modified"),
            f("README.md", "added"),
            f("src/ui/x.rs", "untracked"),
        ];
        let tree = build_tree(&files, &[0, 1, 2, 3]);
        assert_eq!(tree.files, [2]);
        let src = &tree.dirs[0];
        assert_eq!(src.name, "src");
        assert_eq!(src.files, [1, 0]);
        assert_eq!(src.status, None);
        assert_eq!(src.dirs[0].status.as_deref(), Some("untracked"));
        assert_eq!(status_letter("untracked"), "U");
        assert_eq!(dirname("a/b/c.rs"), "a/b");
        assert_eq!(dirname("c.rs"), "");
    }

    #[gpui::test]
    fn rebase_conflict_panel_renders_and_emits_resolve_events(cx: &mut gpui::TestAppContext) {
        type ResolveLog =
            std::sync::Arc<std::sync::Mutex<Vec<(String, Vec<String>, Option<String>)>>>;
        let resolved: ResolveLog = Default::default();
        let captured = resolved.clone();
        let window = cx.update(|cx| {
            cx.open_window(
                gpui::WindowOptions {
                    window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::new(
                        gpui::point(px(0.), px(0.)),
                        gpui::size(px(420.), px(700.)),
                    ))),
                    ..Default::default()
                },
                |window, cx| {
                    let git = cx.new(|cx| ProjectGit::new("/tmp/repo".into(), cx));
                    let changes = cx.new(|cx| Changes::new(git, window, cx));
                    cx.subscribe(&changes, move |_, event: &ChangesEvent, _| {
                        if let ChangesEvent::ResolveConflicts { cwd, files, base } = event {
                            captured.lock().unwrap().push((
                                cwd.clone(),
                                files.clone(),
                                base.clone(),
                            ));
                        }
                    })
                    .detach();
                    changes
                },
            )
            .unwrap()
        });
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        window
            .update(visual, |changes, _, cx| {
                changes.cwd = "/tmp/repo".into();
                changes.rebase_request += 1;
                changes.rebase = Some(natsu_core::git::RebaseStatus {
                    in_progress: true,
                    conflicts: vec!["src/a.rs".into(), "src/b.rs".into()],
                    onto: Some("main".into()),
                    current_branch: Some("feat".into()),
                });
                cx.notify();
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("changes-rebase-panel").is_some());
        let one = visual.debug_bounds("changes-rebase-resolve-0").unwrap();
        visual.simulate_click(one.center(), Default::default());
        visual.run_until_parked();
        let all = visual.debug_bounds("changes-rebase-resolve-all").unwrap();
        visual.simulate_click(all.center(), Default::default());
        visual.run_until_parked();
        assert!(visual.debug_bounds("changes-rebase-continue").is_some());
        assert!(visual.debug_bounds("changes-rebase-abort").is_some());
        let events = resolved.lock().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].1, vec!["src/a.rs".to_string()]);
        assert_eq!(events[0].2.as_deref(), Some("main"));
        assert_eq!(
            events[1].1,
            vec!["src/a.rs".to_string(), "src/b.rs".to_string()]
        );
    }
}
