//! Inbox: the original provider rail and work-item detail surface, backed by
//! the native adapters and the desktop app's existing credential files.
mod avatar;
mod diff;
mod document;
mod ui;
pub(crate) use avatar::image as avatar_image;
pub(crate) use ui::relative_time;

fn is_http_url(url: &str) -> bool {
    let url = url.trim();
    ["https://", "http://"].iter().any(|scheme| {
        url.get(..scheme.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
            && url.len() > scheme.len()
    })
}

use crate::{
    diff_view::{DiffEvent, DiffView},
    input::{self, Input},
    popover::AnchorSlot,
    runtime::{Database, locked},
    theme::*,
};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, ListAlignment,
    ListState, Pixels, Subscription, px,
};
use natsu_core::i18n::tr;
use natsu_core::{
    inbox::{self as model, Checks, Details, Diff, Item, Service, Snapshot, Thread, ViewState},
    store::Session,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

pub(crate) enum Event {
    Close,
    OpenSession(i64),
    StartSession {
        item: Box<Item>,
        prompt: String,
    },
    ResolveConflicts {
        item: Box<Item>,
        cwd: String,
        files: Vec<String>,
        base: Option<String>,
    },
    CleanupWorktree {
        project_cwd: String,
        worktree_path: String,
        branch: String,
        force: bool,
        archive_sessions: bool,
        related_sessions: Vec<i64>,
    },
    ItemsChanged(Vec<Item>),
}

#[derive(Clone, Debug)]
struct PrWorktreeState {
    path: String,
    branch: String,
    base: Option<String>,
    rebase: natsu_core::git::RebaseStatus,
    rebasing: bool,
    error: Option<String>,
}

#[derive(Clone, Debug)]
struct PostMergeCleanup {
    project_cwd: String,
    worktree_path: String,
    branch: String,
    pr_reference: String,
    dirty: bool,
    locked: bool,
    force_confirmed: bool,
    related_sessions: Vec<i64>,
    running: bool,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Summary,
    Code,
    Checks,
}

pub(crate) struct Inbox {
    store: Database,
    service: Service,
    projects: Vec<PathBuf>,
    appearances:
        std::collections::HashMap<String, natsu_core::project_appearance::ProjectAppearance>,
    state: ViewState,
    snapshot: Snapshot,
    snapshot_scope: String,
    loading_more: bool,
    more_failed: bool,
    sessions: Vec<Session>,
    focus: FocusHandle,
    search: Entity<Input>,
    comment: Entity<Input>,
    summary_scroll: ListState,
    summary_width: std::rc::Rc<std::cell::Cell<Pixels>>,
    activity: Vec<ui::Activity>,
    activity_revision: u64,
    summary_rows: std::cell::RefCell<ui::SummaryRows>,
    focus_comment: bool,
    selected: Option<String>,
    /// The address last copied and the press that copied it, until the tick fades.
    copied_link: Option<(String, u64)>,
    details: Option<Details>,
    thread: Option<Thread>,
    document: Option<Entity<document::InboxDocument>>,
    comments: Vec<(model::Comment, Entity<document::InboxDocument>)>,
    diff: Option<Diff>,
    diff_view: Entity<DiffView>,
    checks: Option<Checks>,
    tab: Tab,
    loading: bool,
    detail_loading: bool,
    extra_loading: bool,
    posting: bool,
    acting: bool,
    error: Option<String>,
    detail_error: Option<String>,
    extra_error: Option<String>,
    post_error: Option<String>,
    thread_error: Option<String>,
    expanded_comments: std::collections::HashSet<String>,
    merge_action: String,
    reply: Option<(String, String)>,
    generation: u64,
    detail_generation: u64,
    extra_request: u64,
    filters_open: bool,
    connections_open: bool,
    filter_anchor: AnchorSlot,
    connection_anchor: AnchorSlot,
    connect_provider: Option<String>,
    connect_url: Entity<Input>,
    connect_email: Entity<Input>,
    connect_token: Entity<Input>,
    connecting: bool,
    connect_error: Option<String>,
    start_project: PathBuf,
    project_picker: bool,
    project_anchor: AnchorSlot,
    action_menu: bool,
    action_anchor: AnchorSlot,
    pr_action_anchors: [AnchorSlot; 4],
    action_error: Option<String>,
    action_notice: Option<String>,
    confirm_action: Option<String>,
    pr_worktree: Option<PrWorktreeState>,
    pr_worktree_request: u64,
    post_merge_cleanup: Option<PostMergeCleanup>,
    post_merge_request: u64,
    resize_start: Option<(f32, f32)>,
    active: bool,
    refresh_queued: bool,
    notifications: model::NotificationTracker,
    last_refresh: Instant,
    _subscriptions: Vec<Subscription>,
}

/// The inbox opens scoped to the project it was opened from.
fn other_projects(projects: &[PathBuf], cwd: &PathBuf) -> Vec<String> {
    projects
        .iter()
        .filter(|project| *project != cwd)
        .map(|project| project.to_string_lossy().into_owned())
        .collect()
}

impl EventEmitter<Event> for Inbox {}
impl Focusable for Inbox {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Inbox {
    fn copy_link(&mut self, url: String, cx: &mut Context<Self>) {
        if url.is_empty() {
            return;
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()));
        let press = self.copied_link.as_ref().map_or(0, |(_, press)| press + 1);
        self.copied_link = Some((url, press));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |this, cx| {
                if this.copied_link.as_ref().is_some_and(|(_, p)| *p == press) {
                    this.copied_link = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(crate) fn new(
        store: Database,
        projects: Vec<PathBuf>,
        cwd: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_inner(store, projects, cwd, true, cx)
    }

    fn new_inner(
        store: Database,
        mut projects: Vec<PathBuf>,
        cwd: PathBuf,
        poll: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        if !projects.contains(&cwd) {
            projects.push(cwd.clone());
        }
        let (mut state, data_dir) = locked(&store)
            .map(|db| {
                (
                    ViewState::load(&db),
                    db.data_dir()
                        .map(PathBuf::from)
                        .unwrap_or_else(|| cwd.clone()),
                )
            })
            .unwrap_or_else(|_| (ViewState::default(), cwd.clone()));
        state.filters.hidden_projects = other_projects(&projects, &cwd);
        let search =
            cx.new(|cx| Input::field(tr("Filter inbox"), tr("Filter inbox"), content(0.4), cx));
        let comment = cx.new(Input::inbox_comment);
        let connect_url =
            cx.new(|cx| Input::field(tr("Instance URL"), "https://", content(0.4), cx));
        let connect_email =
            cx.new(|cx| Input::field(tr("Email"), "you@example.com", content(0.4), cx));
        let connect_token = cx.new(|cx| {
            Input::field(
                tr("API token"),
                tr("Personal access token"),
                content(0.4),
                cx,
            )
        });
        let diff_view = cx.new(DiffView::new);
        let subscriptions = vec![
            cx.subscribe(&search, |_, _, _: &input::Changed, cx| cx.notify()),
            cx.subscribe(&comment, |this, _, _: &input::Changed, cx| {
                let count = this.summary_scroll.item_count();
                this.summary_scroll
                    .remeasure_items(count.saturating_sub(1)..count);
                cx.notify();
            }),
            cx.subscribe(&comment, |this, _, _: &input::Submitted, cx| {
                this.post_comment(cx)
            }),
            cx.subscribe(&diff_view, |this, _, event: &DiffEvent, cx| {
                if let DiffEvent::Comment(text) = event {
                    this.comment
                        .update(cx, |input, cx| input.set_text(text.clone(), cx));
                    this.tab = Tab::Summary;
                    this.summary_scroll.scroll_to_end();
                    this.focus_comment = true;
                    cx.notify();
                }
            }),
        ];
        if poll {
            cx.spawn(async move |this, cx| {
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    return;
                }
                loop {
                    cx.background_executor()
                        .timer(Duration::from_secs(30))
                        .await;
                    if this
                        .update(cx, |this, cx| {
                            let interval = Duration::from_secs(if this.active { 120 } else { 300 });
                            if this.last_refresh.elapsed() >= interval {
                                this.refresh(cx);
                            }
                            if this.active
                                && this.selected.is_some()
                                && !this.detail_loading
                                && !this.posting
                                && !this.acting
                            {
                                this.load_detail(false, cx);
                                if this.tab == Tab::Checks && !this.extra_loading {
                                    this.checks = None;
                                    this.set_tab(Tab::Checks, cx);
                                }
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        Self {
            service: Service {
                data_dir,
                cwd: cwd.clone(),
            },
            store,
            projects,
            appearances: Default::default(),
            state,
            snapshot: Snapshot::default(),
            snapshot_scope: String::new(),
            loading_more: false,
            more_failed: false,
            sessions: vec![],
            focus: cx.focus_handle(),
            search,
            comment,
            summary_scroll: ListState::new(0, ListAlignment::Top, px(200.)),
            summary_width: Default::default(),
            activity: vec![],
            activity_revision: 0,
            summary_rows: Default::default(),
            focus_comment: false,
            selected: None,
            copied_link: None,
            details: None,
            thread: None,
            document: None,
            comments: vec![],
            diff: None,
            diff_view,
            checks: None,
            tab: Tab::Summary,
            loading: false,
            detail_loading: false,
            extra_loading: false,
            posting: false,
            acting: false,
            error: None,
            detail_error: None,
            extra_error: None,
            post_error: None,
            thread_error: None,
            expanded_comments: Default::default(),
            merge_action: "merge".into(),
            reply: None,
            generation: 0,
            detail_generation: 0,
            extra_request: 0,
            filters_open: false,
            connections_open: false,
            filter_anchor: AnchorSlot::default(),
            connection_anchor: AnchorSlot::default(),
            connect_provider: None,
            connect_url,
            connect_email,
            connect_token,
            connecting: false,
            connect_error: None,
            start_project: cwd,
            project_picker: false,
            project_anchor: AnchorSlot::default(),
            action_menu: false,
            action_anchor: AnchorSlot::default(),
            pr_action_anchors: std::array::from_fn(|_| AnchorSlot::default()),
            action_error: None,
            action_notice: None,
            confirm_action: None,
            pr_worktree: None,
            pr_worktree_request: 0,
            post_merge_cleanup: None,
            post_merge_request: 0,
            resize_start: None,
            active: false,
            refresh_queued: false,
            notifications: model::NotificationTracker::default(),
            last_refresh: Instant::now(),
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn set_context(
        &mut self,
        mut projects: Vec<PathBuf>,
        cwd: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if !projects.contains(&cwd) {
            projects.push(cwd.clone());
        }
        if self.projects != projects || self.service.cwd != cwd {
            let switched = self.service.cwd != cwd;
            if switched {
                self.state.filters.hidden_projects = other_projects(&projects, &cwd);
                self.save();
            }
            self.projects = projects;
            self.service.cwd = cwd.clone();
            self.start_project = cwd;
            if switched {
                let visible = self.visible_items(cx);
                if self
                    .selected
                    .as_ref()
                    .is_some_and(|key| !visible.iter().any(|item| &item.key() == key))
                {
                    self.deselect(cx);
                    if self.active
                        && let Some(item) = visible.first()
                    {
                        self.select(item.key(), cx);
                    }
                }
            }
            self.refresh(cx);
        }
    }

    pub(crate) fn set_appearances(
        &mut self,
        appearances: std::collections::HashMap<
            String,
            natsu_core::project_appearance::ProjectAppearance,
        >,
        cx: &mut Context<Self>,
    ) {
        if self.appearances != appearances {
            self.appearances = appearances;
            cx.notify();
        }
    }

    pub(crate) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        if active {
            if let Some(item) = self.item() {
                self.state.seen.mark(&item);
                self.save();
            } else if let Some(item) = self.visible_items(cx).first() {
                self.select(item.key(), cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn unread_count(&self) -> usize {
        self.snapshot
            .items
            .iter()
            .filter(|item| self.state.seen.unseen(item))
            .count()
    }

    pub(crate) fn connection_statuses(&self) -> std::collections::HashMap<String, (bool, String)> {
        let mut statuses = self
            .snapshot
            .connections
            .iter()
            .map(|(provider, status)| {
                let description = if !status.connected {
                    tr("Not connected").into()
                } else if !status.site.is_empty() {
                    status.site.clone()
                } else if !status.url.is_empty() {
                    status.url.clone()
                } else if !status.organization.is_empty() {
                    status.organization.clone()
                } else {
                    tr("Connected").into()
                };
                (provider.clone(), (status.connected, description))
            })
            .collect::<std::collections::HashMap<_, _>>();
        for (provider, error) in &self.snapshot.errors {
            if !statuses.contains_key(provider) {
                statuses.insert(provider.clone(), (false, error.clone()));
            }
        }
        statuses
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            self.refresh_queued = true;
            return;
        }
        self.loading = true;
        self.loading_more = false;
        self.last_refresh = Instant::now();
        self.generation += 1;
        let generation = self.generation;
        let service = self.service.clone();
        let state = self.state.clone();
        let projects = self.projects.clone();
        let scope = self.fetch_scope();
        let store = self.store.clone();
        let task = cx.background_executor().spawn(async move {
            let snapshot = service.list(&projects, &state);
            let sessions = locked(&store)
                .and_then(|db| db.sessions())
                .unwrap_or_default();
            (snapshot, sessions)
        });
        cx.spawn(async move |this, cx| {
            let (mut snapshot, sessions) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                if scope != this.fetch_scope() {
                    this.refresh_queued = false;
                    this.refresh(cx);
                    return;
                }
                let appeared = this.notifications.observe(&snapshot, scope.clone());
                // A temporary outage must not erase the last usable provider list.
                for provider in snapshot.errors.keys() {
                    snapshot.items.extend(
                        this.snapshot
                            .items
                            .iter()
                            .filter(|i| &i.provider == provider)
                            .cloned(),
                    );
                }
                snapshot
                    .items
                    .sort_by_key(|item| std::cmp::Reverse(item.updated_ms()));
                this.state.seen.seed(&snapshot.items);
                if this.snapshot_scope == scope {
                    snapshot.keep_github_history(&mut this.snapshot);
                }
                this.snapshot_scope = scope;
                this.more_failed = false;
                this.snapshot = snapshot;
                this.sessions = sessions;
                if this.active
                    && let Some(item) = this.item()
                {
                    this.state.seen.mark(&item);
                }
                if !this
                    .snapshot
                    .connections
                    .get(&this.state.source)
                    .is_some_and(|s| s.connected)
                    && let Some(source) = model::PROVIDERS.into_iter().find(|p| {
                        this.snapshot
                            .connections
                            .get(*p)
                            .is_some_and(|s| s.connected)
                    })
                {
                    this.state.source = source.into();
                }
                this.save();
                cx.emit(Event::ItemsChanged(appeared));
                if this.selected.is_some()
                    && this
                        .item()
                        .is_none_or(|item| item.provider != this.state.source)
                {
                    this.deselect(cx);
                }
                if this.active
                    && this.selected.is_none()
                    && let Some(item) = this.visible_items(cx).first()
                {
                    this.select(item.key(), cx);
                }
                if std::mem::take(&mut this.refresh_queued) {
                    this.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn has_more(&self) -> bool {
        self.state.source == "github"
            && self.snapshot.github.has_more(&self.state.filters)
            && self.snapshot_scope == self.fetch_scope()
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.loading_more || !self.has_more() {
            return;
        }
        self.loading_more = true;
        self.more_failed = false;
        let generation = self.generation;
        let filters = self.state.filters.clone();
        let pages = self.snapshot.github.clone();
        let task = cx
            .background_executor()
            .spawn(async move { pages.load_more(&filters) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_more(generation, result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_more(&mut self, generation: u64, result: Result<model::GitHubPages, String>) {
        if self.generation != generation {
            return;
        }
        self.loading_more = false;
        if self.state.source != "github" || self.snapshot_scope != self.fetch_scope() {
            return;
        }
        // A manual page is only used for display. Do not emit ItemsChanged.
        match result {
            Ok(pages) => self.snapshot.install_github_pages(pages),
            Err(_) => self.more_failed = true,
        }
    }

    /// Rows are assigned to the active checkout, so a fetch made for another
    /// one is stale even when the project list is the same.
    fn fetch_scope(&self) -> String {
        format!(
            "{}:{}",
            self.state.fetch_scope(&self.projects),
            natsu_core::files::path_key(&self.service.cwd.to_string_lossy())
        )
    }
    fn save(&mut self) {
        if let Err(error) = locked(&self.store).and_then(|db| self.state.save(&db)) {
            self.error = Some(error);
        }
    }
    fn visible_items(&self, cx: &App) -> Vec<Item> {
        let search = self.search.read(cx).content.as_ref();
        let mut items: Vec<_> = self
            .snapshot
            .items
            .iter()
            .chain(&self.snapshot.github.items)
            .filter(|item| self.state.filters.matches(item, &self.state.source, search))
            .filter(|item| {
                item.provider != "linear" || !self.state.hidden_linear_teams.contains(&item.team_id)
            })
            .cloned()
            .collect();
        if !self.snapshot.github.items.is_empty() {
            items.sort_by_key(|item| std::cmp::Reverse(item.updated_ms()));
        }
        items
    }
    fn item(&self) -> Option<Item> {
        self.snapshot
            .items
            .iter()
            .chain(&self.snapshot.github.items)
            .find(|item| Some(item.key()) == self.selected)
            .cloned()
    }
    fn select(&mut self, key: String, cx: &mut Context<Self>) {
        if self.selected.as_ref() == Some(&key) {
            return;
        }
        self.selected = Some(key);
        self.reset_detail(cx);
        if let Some(item) = self.item() {
            if self.active {
                self.state.seen.mark(&item);
                self.save();
            }
            if !item.project_path.is_empty() {
                self.start_project = PathBuf::from(&item.project_path);
            }
        }
        self.load_detail(true, cx);
        cx.notify();
    }
    fn deselect(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.reset_detail(cx);
        cx.notify();
    }
    /// Drops the detail pane's state and invalidates its in-flight requests.
    fn reset_detail(&mut self, cx: &mut Context<Self>) {
        self.detail_generation += 1;
        self.detail_loading = false;
        self.detail_error = None;
        self.summary_scroll = ListState::new(0, ListAlignment::Top, px(200.));
        self.activity.clear();
        self.activity_revision += 1;
        self.summary_rows = Default::default();
        self.focus_comment = false;
        self.tab = Tab::Summary;
        self.diff = None;
        self.extra_request += 1;
        self.diff_view
            .update(cx, |view, cx| view.set_files(vec![], cx));
        self.checks = None;
        self.extra_loading = false;
        self.extra_error = None;
        self.details = None;
        self.thread = None;
        self.document = None;
        self.comments.clear();
        self.reply = None;
        self.post_error = None;
        self.thread_error = None;
        self.expanded_comments.clear();
        self.merge_action = "merge".into();
        self.confirm_action = None;
        self.action_error = None;
        self.action_notice = None;
        self.action_menu = false;
        self.pr_worktree = None;
        self.pr_worktree_request += 1;
        self.comment
            .update(cx, |input, cx| input.set_text(String::new(), cx));
    }
    fn change_source(&mut self, source: String, cx: &mut Context<Self>) {
        self.state.source = source;
        self.selected = None;
        self.details = None;
        self.document = None;
        self.comments.clear();
        self.search
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        if let Some(item) = self.visible_items(cx).first() {
            self.select(item.key(), cx);
        }
        self.save();
        cx.notify();
    }
    fn load_detail(&mut self, clear: bool, cx: &mut Context<Self>) {
        let Some(item) = self.item() else {
            return;
        };
        self.detail_generation += 1;
        let generation = self.detail_generation;
        self.detail_loading = true;
        self.detail_error = None;
        self.thread_error = None;
        if clear {
            self.document = None;
            self.comments.clear();
        }
        let service = self.service.clone();
        let task = cx
            .background_executor()
            .spawn(async move { (service.details(&item), service.thread(&item)) });
        cx.spawn(async move |this, cx| {
            let (details, thread) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.detail_generation != generation {
                    return;
                }
                this.detail_loading = false;
                match details {
                    Ok(details) => {
                        if this
                            .details
                            .as_ref()
                            .is_none_or(|old| old.body != details.body)
                        {
                            this.document = Some(cx.new(|cx| {
                                document::InboxDocument::new(
                                    details.body.clone(),
                                    this.document_cwd(),
                                    cx,
                                )
                            }));
                        }
                        this.details = Some(details);
                    }
                    Err(error) => this.detail_error = Some(error),
                }
                match thread {
                    Ok(thread) => {
                        let mut rows = vec![];
                        for comment in &thread.comments {
                            let document = this
                                .comments
                                .iter()
                                .find(|(old, _)| old.id == comment.id && old.body == comment.body)
                                .map(|(_, document)| document.clone())
                                .unwrap_or_else(|| {
                                    cx.new(|cx| {
                                        document::InboxDocument::new(
                                            comment.body.clone(),
                                            this.document_cwd(),
                                            cx,
                                        )
                                    })
                                });
                            rows.push((comment.clone(), document));
                            for reply in &comment.replies {
                                let document = this
                                    .comments
                                    .iter()
                                    .find(|(old, _)| old.id == reply.id && old.body == reply.body)
                                    .map(|(_, document)| document.clone())
                                    .unwrap_or_else(|| {
                                        cx.new(|cx| {
                                            document::InboxDocument::new(
                                                reply.body.clone(),
                                                this.document_cwd(),
                                                cx,
                                            )
                                        })
                                    });
                                rows.push((reply.clone(), document));
                            }
                        }
                        this.comments = rows;
                        this.thread = Some(thread);
                        this.rebuild_activity();
                    }
                    Err(error) => this.thread_error = Some(error),
                }
                this.load_pr_worktree(cx);
                this.summary_scroll.remeasure();
                cx.notify();
            });
        })
        .detach();
    }
    fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.extra_error = None;
        let Some(item) = self.item() else {
            return;
        };
        if tab == Tab::Summary
            || (tab == Tab::Code && self.diff.is_some())
            || (tab == Tab::Checks && self.checks.is_some())
        {
            self.extra_loading = false;
            cx.notify();
            return;
        }
        self.extra_loading = true;
        self.extra_request += 1;
        let request = self.extra_request;
        let key = item.key();
        let service = self.service.clone();
        let task = cx.background_executor().spawn(async move {
            if tab == Tab::Code {
                service.diff(&item).map(|diff| {
                    let files = diff::models(&diff);
                    (Some((diff, files)), None)
                })
            } else {
                service.checks(&item).map(|checks| (None, Some(checks)))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.selected.as_ref() != Some(&key)
                    || this.tab != tab
                    || request != this.extra_request
                {
                    return;
                }
                this.extra_loading = false;
                match result {
                    Ok((diff, checks)) => {
                        if let Some((diff, files)) = diff {
                            this.diff_view.update(cx, |view, cx| {
                                view.file_count = Some(diff.files.len());
                                view.totals = Some((
                                    diff.additions.max(0).min(u32::MAX as i64) as u32,
                                    diff.deletions.max(0).min(u32::MAX as i64) as u32,
                                ));
                                view.set_files(files, cx);
                            });
                            this.diff = Some(diff);
                        }
                        if let Some(checks) = checks {
                            this.checks = Some(checks);
                        }
                    }
                    Err(error) => this.extra_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn post_comment(&mut self, cx: &mut Context<Self>) {
        if self.posting {
            return;
        }
        let Some(item) = self.item() else {
            return;
        };
        let body = self.comment.read(cx).content.trim().to_string();
        if body.is_empty() {
            return;
        }
        self.posting = true;
        self.post_error = None;
        let key = item.key();
        let service = self.service.clone();
        let reply = self.reply.as_ref().map(|r| r.0.clone()).unwrap_or_default();
        let task = cx
            .background_executor()
            .spawn(async move { service.comment(&item, body, reply) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.posting = false;
                if this.selected.as_ref() != Some(&key) {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(_) => {
                        this.comment
                            .update(cx, |input, cx| input.set_text(String::new(), cx));
                        this.reply = None;
                        this.load_detail(false, cx);
                        this.refresh(cx);
                    }
                    Err(error) => this.post_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn document_cwd(&self) -> PathBuf {
        self.item()
            .filter(|item| !item.project_path.is_empty())
            .map(|item| PathBuf::from(item.project_path))
            .unwrap_or_else(|| self.start_project.clone())
    }
    fn start(&mut self, cx: &mut Context<Self>) {
        if let Some(mut item) = self.item() {
            if item.project_path.is_empty() {
                item.project_path = self.start_project.to_string_lossy().into_owned();
            }
            let body = self.details.as_ref().map(|d| d.body.as_str()).unwrap_or("");
            let discussion = self
                .comments
                .iter()
                .map(|(c, _)| format!("{}: {}", c.author, c.body))
                .collect::<Vec<_>>()
                .join("\n\n");
            let prompt = item.prompt(&format!("{body}\n\n{discussion}"), false);
            cx.emit(Event::StartSession {
                item: Box::new(item),
                prompt,
            });
        }
    }
    pub(crate) fn open_connection(&mut self, provider: String, cx: &mut Context<Self>) {
        self.connections_open = false;
        self.connect_error = None;
        let status = self
            .snapshot
            .connections
            .get(&provider)
            .cloned()
            .unwrap_or_default();
        let url = if !status.site.is_empty() {
            status.site
        } else if !status.url.is_empty() {
            status.url
        } else if !status.organization.is_empty() {
            status.organization
        } else if provider == "gitlab" {
            "https://gitlab.com".into()
        } else {
            String::new()
        };
        self.connect_url
            .update(cx, |input, cx| input.set_text(url, cx));
        self.connect_email
            .update(cx, |input, cx| input.set_text(status.email, cx));
        self.connect_token
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.connect_provider = Some(provider);
        cx.notify();
    }
    fn connect(&mut self, disconnect: bool, cx: &mut Context<Self>) {
        if self.connecting {
            return;
        }
        let Some(provider) = self.connect_provider.clone() else {
            return;
        };
        let url = self.connect_url.read(cx).content.to_string();
        let email = self.connect_email.read(cx).content.to_string();
        let token = if disconnect {
            String::new()
        } else {
            self.connect_token.read(cx).content.to_string()
        };
        if provider != "github" && !disconnect && token.trim().is_empty() {
            self.connect_error = Some(tr("Enter an API token").into());
            cx.notify();
            return;
        }
        self.connecting = true;
        self.connect_error = None;
        let service = self.service.clone();
        let source = provider.clone();
        let task = cx
            .background_executor()
            .spawn(async move { service.connect(&source, url, email, token) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.connecting = false;
                match result {
                    Ok(status) => {
                        let connected = status.connected;
                        this.snapshot.connections.insert(provider.clone(), status);
                        this.connect_token.update(cx, |input, cx| input.set_text(String::new(), cx));
                        if connected || disconnect {
                            this.connect_provider = None;
                            if connected { this.change_source(provider, cx); }
                            this.refresh(cx);
                        } else { this.connect_error = Some(tr("GitHub is not connected. Run gh auth login in a terminal, then check again.").into()); }
                    }
                    Err(error) => this.connect_error = Some(error),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
    fn run_action(&mut self, cx: &mut Context<Self>) {
        if self.acting {
            return;
        }
        let (Some(item), Some(action)) = (self.item(), self.confirm_action.clone()) else {
            return;
        };
        let head_ref = self.pr_head_base().0;
        self.acting = true;
        self.action_error = None;
        let service = self.service.clone();
        let key = item.key();
        let merging = matches!(action.as_str(), "merge" | "squash" | "rebase");
        let task = cx
            .background_executor()
            .spawn(async move { service.action(&item, &action) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.acting = false;
                match result {
                    Ok(item) => {
                        let merged = merging && item.state.eq_ignore_ascii_case("merged");
                        let merged_item = item.clone();
                        this.action_notice = (merging && !merged)
                            .then(|| tr("Merge queued or auto-merge enabled.").into());
                        if let Some(old) = this
                            .snapshot
                            .items
                            .iter_mut()
                            .chain(&mut this.snapshot.github.items)
                            .find(|i| i.key() == key)
                        {
                            *old = item;
                        }
                        this.confirm_action = None;
                        if merged {
                            let branch = if head_ref.is_empty() {
                                this.pr_head_base().0
                            } else {
                                head_ref
                            };
                            this.check_post_merge_cleanup(&merged_item, branch, cx);
                        }
                        this.load_detail(false, cx);
                        this.refresh(cx);
                    }
                    Err(error) => this.action_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn pr_head_base(&self) -> (String, String) {
        let head = self
            .details
            .as_ref()
            .map(|d| d.head_ref_name.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.thread
                    .as_ref()
                    .map(|t| t.head_ref_name.as_str())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("")
            .to_owned();
        let base = self
            .details
            .as_ref()
            .map(|d| d.base_ref_name.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.thread
                    .as_ref()
                    .map(|t| t.base_ref_name.as_str())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("")
            .to_owned();
        (head, base)
    }

    fn load_pr_worktree(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.item() else {
            self.pr_worktree = None;
            return;
        };
        if item.kind != "pr" || item.project_path.is_empty() {
            self.pr_worktree = None;
            return;
        }
        let (head_ref, base_ref) = self.pr_head_base();
        if head_ref.is_empty() {
            self.pr_worktree = None;
            return;
        }
        self.pr_worktree_request += 1;
        let request = self.pr_worktree_request;
        let project_path = item.project_path.clone();
        let task = cx.background_executor().spawn(async move {
            let worktrees = natsu_core::git::worktrees(std::path::Path::new(&project_path)).ok()?;
            let wt = worktrees
                .into_iter()
                .find(|w| w.branch.as_deref() == Some(head_ref.as_str()))?;
            let rebase =
                natsu_core::git::rebase_status(std::path::Path::new(&wt.path)).unwrap_or_default();
            Some(PrWorktreeState {
                path: wt.path,
                branch: head_ref,
                base: (!base_ref.is_empty()).then_some(base_ref),
                rebase,
                rebasing: false,
                error: None,
            })
        });
        cx.spawn(async move |this, cx| {
            let state = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.pr_worktree_request != request {
                    return;
                }
                match (&this.pr_worktree, state) {
                    (Some(existing), Some(mut fresh)) => {
                        if existing.path == fresh.path {
                            fresh.rebasing = existing.rebasing;
                            if existing.rebasing {
                                fresh.error = existing.error.clone();
                            }
                        }
                        this.pr_worktree = Some(fresh);
                    }
                    (_, state) => {
                        this.pr_worktree = state;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn rebase_pr(&mut self, cx: &mut Context<Self>) {
        let Some(wt) = self.pr_worktree.as_mut() else {
            return;
        };
        if wt.rebasing || wt.rebase.in_progress {
            return;
        }
        wt.rebasing = true;
        wt.error = None;
        let path = wt.path.clone();
        let base = wt.base.clone();
        self.pr_worktree_request += 1;
        let request = self.pr_worktree_request;
        let task = cx.background_executor().spawn(async move {
            let base_ref = base
                .or_else(|| {
                    natsu_core::git::snapshot(std::path::Path::new(&path))
                        .ok()
                        .and_then(|s| s.worktrees.into_iter().next().and_then(|w| w.branch))
                })
                .unwrap_or_else(|| "main".to_owned());
            let outcome = natsu_core::git::rebase_onto_base(std::path::Path::new(&path), &base_ref);
            let fallback =
                natsu_core::git::rebase_status(std::path::Path::new(&path)).unwrap_or_default();
            (outcome, fallback)
        });
        cx.spawn(async move |this, cx| {
            let (outcome, fallback) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.pr_worktree_request != request {
                    return;
                }
                if let Some(wt) = this.pr_worktree.as_mut() {
                    wt.rebasing = false;
                    match outcome {
                        Ok(natsu_core::git::RebaseOutcome::Completed) => {
                            wt.rebase = natsu_core::git::RebaseStatus::default();
                            wt.error = None;
                        }
                        Ok(natsu_core::git::RebaseOutcome::Conflicts(status)) => {
                            wt.rebase = status;
                            wt.error = None;
                        }
                        Err(error) => {
                            wt.rebase = fallback;
                            wt.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn rebase_pr_continue(&mut self, cx: &mut Context<Self>) {
        let Some(wt) = self.pr_worktree.as_mut() else {
            return;
        };
        if wt.rebasing {
            return;
        }
        wt.rebasing = true;
        wt.error = None;
        let path = wt.path.clone();
        self.pr_worktree_request += 1;
        let request = self.pr_worktree_request;
        let task = cx.background_executor().spawn(async move {
            let outcome = natsu_core::git::rebase_continue(std::path::Path::new(&path));
            let fallback =
                natsu_core::git::rebase_status(std::path::Path::new(&path)).unwrap_or_default();
            (outcome, fallback)
        });
        cx.spawn(async move |this, cx| {
            let (outcome, fallback) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.pr_worktree_request != request {
                    return;
                }
                if let Some(wt) = this.pr_worktree.as_mut() {
                    wt.rebasing = false;
                    match outcome {
                        Ok(natsu_core::git::RebaseOutcome::Completed) => {
                            wt.rebase = natsu_core::git::RebaseStatus::default();
                            wt.error = None;
                        }
                        Ok(natsu_core::git::RebaseOutcome::Conflicts(status)) => {
                            wt.rebase = status;
                            wt.error = None;
                        }
                        Err(error) => {
                            wt.rebase = fallback;
                            wt.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn rebase_pr_abort(&mut self, cx: &mut Context<Self>) {
        let Some(wt) = self.pr_worktree.as_mut() else {
            return;
        };
        if wt.rebasing {
            return;
        }
        wt.rebasing = true;
        wt.error = None;
        let path = wt.path.clone();
        self.pr_worktree_request += 1;
        let request = self.pr_worktree_request;
        let task = cx.background_executor().spawn(async move {
            let result = natsu_core::git::rebase_abort(std::path::Path::new(&path));
            let fallback =
                natsu_core::git::rebase_status(std::path::Path::new(&path)).unwrap_or_default();
            (result, fallback)
        });
        cx.spawn(async move |this, cx| {
            let (result, fallback) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.pr_worktree_request != request {
                    return;
                }
                if let Some(wt) = this.pr_worktree.as_mut() {
                    wt.rebasing = false;
                    match result {
                        Ok(()) => {
                            wt.rebase = natsu_core::git::RebaseStatus::default();
                            wt.error = None;
                        }
                        Err(error) => {
                            wt.rebase = fallback;
                            wt.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn resolve_pr_conflicts(&mut self, files: Vec<String>, cx: &mut Context<Self>) {
        let (Some(mut item), Some(wt)) = (self.item(), self.pr_worktree.as_ref()) else {
            return;
        };
        if item.project_path.is_empty() {
            item.project_path = self.start_project.to_string_lossy().into_owned();
        }
        let files = if files.is_empty() {
            wt.rebase.conflicts.clone()
        } else {
            files
        };
        cx.emit(Event::ResolveConflicts {
            item: Box::new(item),
            cwd: wt.path.clone(),
            files,
            base: wt.base.clone().or_else(|| wt.rebase.onto.clone()),
        });
    }

    fn check_post_merge_cleanup(&mut self, item: &Item, head_ref: String, cx: &mut Context<Self>) {
        if head_ref.is_empty() || item.project_path.is_empty() {
            return;
        }
        let project_cwd = item.project_path.clone();
        let pr_reference = item.reference();
        let related_sessions = self
            .related_sessions(item)
            .into_iter()
            .map(|s| s.id)
            .collect::<Vec<_>>();
        self.post_merge_request += 1;
        let request = self.post_merge_request;
        let task = cx.background_executor().spawn(async move {
            let worktrees = natsu_core::git::worktrees(std::path::Path::new(&project_cwd)).ok()?;
            // Never offer to delete the main repository checkout.
            let wt = worktrees
                .into_iter()
                .find(|w| !w.main && w.branch.as_deref() == Some(head_ref.as_str()))?;
            let (locked, dirty_opt, _) =
                natsu_core::worktree_management::status(std::path::Path::new(&project_cwd), &wt);
            let dirty = dirty_opt.unwrap_or(false);
            Some(PostMergeCleanup {
                project_cwd,
                worktree_path: wt.path,
                branch: head_ref,
                pr_reference,
                dirty,
                locked,
                force_confirmed: false,
                related_sessions,
                running: false,
                error: None,
            })
        });
        cx.spawn(async move |this, cx| {
            let cleanup = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.post_merge_request != request {
                    return;
                }
                if cleanup.is_some() {
                    this.post_merge_cleanup = cleanup;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn confirm_post_merge_cleanup(&mut self, archive_sessions: bool, cx: &mut Context<Self>) {
        let Some(cleanup) = self.post_merge_cleanup.as_mut() else {
            return;
        };
        if cleanup.running || ((cleanup.dirty || cleanup.locked) && !cleanup.force_confirmed) {
            return;
        }
        cleanup.running = true;
        cleanup.error = None;
        let event = Event::CleanupWorktree {
            project_cwd: cleanup.project_cwd.clone(),
            worktree_path: cleanup.worktree_path.clone(),
            branch: cleanup.branch.clone(),
            force: cleanup.force_confirmed,
            archive_sessions,
            related_sessions: cleanup.related_sessions.clone(),
        };
        cx.emit(event);
        cx.notify();
    }

    pub(crate) fn finish_post_merge_cleanup(
        &mut self,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(()) => {
                self.post_merge_cleanup = None;
                self.pr_worktree = None;
                self.action_notice = Some(tr("Worktree and branch deleted.").into());
            }
            Err(error) => {
                if let Some(cleanup) = self.post_merge_cleanup.as_mut() {
                    cleanup.running = false;
                    cleanup.error = Some(error);
                }
            }
        }
        cx.notify();
    }
}
