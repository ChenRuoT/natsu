//! Inbox: the original provider rail and work-item detail surface, backed by
//! the native adapters and the desktop app's existing credential files.
mod avatar;
pub(crate) mod cleanup;
mod diff;
mod document;
mod index;
mod ui;
pub(crate) use avatar::image as avatar_image;
pub(crate) use ui::relative_time;

#[cfg(feature = "bench-harness")]
pub(crate) fn bench_prepare_session_index(sessions: &[Session]) -> usize {
    let index = index::SessionIndex::build(sessions);
    std::hint::black_box(index);
    sessions
        .iter()
        .filter(|session| session.work_item.is_some())
        .count()
}

fn is_http_url(url: &str) -> bool {
    let url = url.trim();
    ["https://", "http://"].iter().any(|scheme| {
        url.get(..scheme.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
            && url.len() > scheme.len()
    })
}

use crate::{
    diff_view::{DiffEvent, DiffView, DraftKey, DraftOwner},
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

#[derive(Clone, Debug)]
pub(crate) struct WorktreeLaunch {
    pub project: PathBuf,
    pub branch: String,
    pub base: Option<String>,
    pub auto_in_progress: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct StartSessionRequest {
    pub item: Item,
    pub prompt: String,
    pub send_prompt: bool,
    pub worktree: Option<WorktreeLaunch>,
}

pub(crate) enum Event {
    Close,
    OpenSession(i64),
    StartSession(Box<StartSessionRequest>),
    CleanUpWorktree(Box<cleanup::Request>),
    ItemsChanged(Vec<Item>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Summary,
    Code,
    Checks,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PropertyMenu {
    Status,
    Assignee,
    Priority,
    Labels,
}

struct WorktreeDialog {
    item: Item,
    project: PathBuf,
    branch: Entity<Input>,
    base: Option<String>,
    branches: Vec<String>,
    loading_branches: bool,
    project_menu: bool,
    base_menu: bool,
    send_prompt: bool,
    auto_in_progress: bool,
    error: Option<String>,
    branch_generation: u64,
}

#[derive(Clone, Default)]
struct CreateIssueDraft {
    provider: String,
    target_id: String,
    project_path: String,
    priority_id: Option<String>,
    label_ids: Vec<String>,
    assignee_id: Option<String>,
}

pub(crate) struct Inbox {
    store: Database,
    service: Service,
    projects: Vec<PathBuf>,
    appearances:
        std::collections::HashMap<String, natsu_core::project_appearance::ProjectAppearance>,
    state: ViewState,
    snapshot: Snapshot,
    snapshot_revision: u64,
    snapshot_scope: String,
    loading_more: bool,
    more_failed: bool,
    sessions: Vec<Session>,
    session_index: index::SessionIndex,
    visible_cache: std::cell::RefCell<index::VisibleItemsCache>,
    list_scroll: ListState,
    list_rows: std::cell::RefCell<ui::ListRows>,
    #[cfg(test)]
    rendered_list_rows: std::cell::Cell<usize>,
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
    confirm_focus: FocusHandle,
    cleanup: Option<cleanup::Dialog>,
    worktree_dialog: Option<WorktreeDialog>,
    metadata_cache: std::collections::HashMap<String, model::IssueMetadata>,
    metadata_loading: std::collections::HashSet<String>,
    metadata_errors: std::collections::HashMap<String, String>,
    property_menu: Option<PropertyMenu>,
    property_anchor: AnchorSlot,
    updating_field: Option<&'static str>,
    edit_error: Option<String>,
    create_open: bool,
    create_draft: CreateIssueDraft,
    create_title: Entity<Input>,
    create_body: Entity<Input>,
    create_submitting: bool,
    create_error: Option<String>,
    create_provider_menu: bool,
    create_target_menu: bool,
    create_priority_menu: bool,
    create_labels_menu: bool,
    github_repos: Vec<(String, String)>,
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
        let create_title = cx.new(|cx| {
            Input::field(
                tr("Issue title"),
                tr("Short summary of the issue"),
                content(0.4),
                cx,
            )
        });
        let create_body =
            cx.new(|cx| Input::field(tr("Description"), tr("Optional details…"), content(0.4), cx));
        let diff_view = cx.new(DiffView::new);
        let subscriptions = vec![
            cx.subscribe(&search, |_, _, _: &input::Changed, cx| cx.notify()),
            cx.subscribe(&create_title, |_, _, _: &input::Changed, cx| cx.notify()),
            cx.subscribe(&create_body, |_, _, _: &input::Changed, cx| cx.notify()),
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
            snapshot_revision: 0,
            snapshot_scope: String::new(),
            loading_more: false,
            more_failed: false,
            sessions: vec![],
            session_index: index::SessionIndex::default(),
            visible_cache: Default::default(),
            list_scroll: ListState::new(0, ListAlignment::Top, px(200.))
                .with_uniform_item_height(ui::INBOX_ROW_HEIGHT),
            list_rows: Default::default(),
            #[cfg(test)]
            rendered_list_rows: std::cell::Cell::new(0),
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
            confirm_focus: cx.focus_handle(),
            cleanup: None,
            worktree_dialog: None,
            metadata_cache: Default::default(),
            metadata_loading: Default::default(),
            metadata_errors: Default::default(),
            property_menu: None,
            property_anchor: AnchorSlot::default(),
            updating_field: None,
            edit_error: None,
            create_open: false,
            create_draft: CreateIssueDraft::default(),
            create_title,
            create_body,
            create_submitting: false,
            create_error: None,
            create_provider_menu: false,
            create_target_menu: false,
            create_priority_menu: false,
            create_labels_menu: false,
            github_repos: Vec::new(),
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
            if switched
                && self
                    .selected
                    .as_ref()
                    .is_some_and(|key| !self.visible_contains_key(key, cx))
            {
                self.deselect(cx);
                if self.active
                    && let Some(key) = self.first_visible_key(cx)
                {
                    self.select(key, cx);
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
            } else if let Some(key) = self.first_visible_key(cx) {
                self.select(key, cx);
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
                this.snapshot_revision = this.snapshot_revision.wrapping_add(1);
                this.set_sessions(sessions);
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
                    && let Some(key) = this.first_visible_key(cx)
                {
                    this.select(key, cx);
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
            Ok(pages) => {
                self.snapshot.install_github_pages(pages);
                self.snapshot_revision = self.snapshot_revision.wrapping_add(1);
            }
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
    fn set_sessions(&mut self, sessions: Vec<Session>) {
        self.sessions = sessions;
        self.session_index = index::SessionIndex::build(&self.sessions);
    }

    pub(crate) fn sync_sessions(&mut self, sessions: Vec<Session>, cx: &mut Context<Self>) {
        self.set_sessions(sessions);
        cx.notify();
    }

    pub(crate) fn cached_items(&self) -> Vec<Item> {
        let mut seen = std::collections::HashSet::new();
        let mut out =
            Vec::with_capacity(self.snapshot.items.len() + self.snapshot.github.items.len());
        for item in self
            .snapshot
            .items
            .iter()
            .chain(&self.snapshot.github.items)
        {
            if seen.insert(item.key()) {
                out.push(item.clone());
            }
        }
        out
    }

    pub(crate) fn service(&self) -> Service {
        self.service.clone()
    }

    pub(crate) fn upsert_item(&mut self, item: Item, cx: &mut Context<Self>) {
        let key = item.key();
        if let Some(existing) = self
            .snapshot
            .items
            .iter_mut()
            .chain(&mut self.snapshot.github.items)
            .find(|existing| existing.key() == key)
        {
            *existing = item;
        } else {
            self.snapshot.items.insert(0, item);
        }
        self.snapshot_revision = self.snapshot_revision.wrapping_add(1);
        cx.notify();
    }

    fn related_session_count(&self, item: &Item) -> usize {
        self.session_index.count_for(item)
    }

    fn related_session_indices(&self, item: &Item) -> Vec<usize> {
        self.session_index.indices_for(item)
    }

    fn ensure_visible_cache(&self, cx: &App) {
        let search = self.search.read(cx).content.as_ref();
        self.visible_cache.borrow_mut().ensure(
            self.snapshot_revision,
            &self.snapshot,
            &self.state.source,
            &self.state.filters,
            &self.state.hidden_linear_teams,
            search,
        );
    }

    fn first_visible_key(&self, cx: &App) -> Option<String> {
        self.ensure_visible_cache(cx);
        let cache = self.visible_cache.borrow();
        cache
            .entries
            .first()
            .and_then(|entry| entry.resolve(&self.snapshot))
            .map(Item::key)
    }

    fn visible_contains_key(&self, key: &str, cx: &App) -> bool {
        self.ensure_visible_cache(cx);
        let cache = self.visible_cache.borrow();
        cache
            .entries
            .iter()
            .filter_map(|entry| entry.resolve(&self.snapshot))
            .any(|item| item.key() == key)
    }

    #[cfg(test)]
    fn visible_items(&self, cx: &App) -> Vec<Item> {
        self.ensure_visible_cache(cx);
        let cache = self.visible_cache.borrow();
        cache
            .entries
            .iter()
            .filter_map(|entry| entry.resolve(&self.snapshot).cloned())
            .collect()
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
            if Self::supports_inline_edit(&item) {
                self.ensure_metadata_for_item(&item, cx);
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
        // Queued comments stay with the pull request they were written on:
        // the comment box they go to next posts in public.
        let key = self.selected.clone().map(|item| DraftKey {
            owner: DraftOwner::Inbox(item),
            source: String::new(),
        });
        self.diff_view.update(cx, |view, cx| {
            view.unload(cx);
            view.set_draft_key(key, cx);
        });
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
        self.property_menu = None;
        self.edit_error = None;
        self.updating_field = None;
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
        if let Some(key) = self.first_visible_key(cx) {
            self.select(key, cx);
        }
        self.save();
        cx.notify();
    }
    fn load_detail(&mut self, clear: bool, cx: &mut Context<Self>) {
        let Some(item) = self.item() else {
            return;
        };
        let details_service = self.service.clone();
        let details_item = item.clone();
        let thread_service = self.service.clone();
        self.load_detail_with(
            clear,
            move || details_service.details(&details_item),
            move || thread_service.thread(&item),
            cx,
        );
    }
    fn load_detail_with<D, T>(
        &mut self,
        clear: bool,
        fetch_details: D,
        fetch_thread: T,
        cx: &mut Context<Self>,
    ) where
        D: FnOnce() -> Result<Details, String> + Send + 'static,
        T: FnOnce() -> Result<Thread, String> + Send + 'static,
    {
        self.detail_generation += 1;
        let generation = self.detail_generation;
        self.detail_loading = true;
        self.detail_error = None;
        self.thread_error = None;
        if clear {
            self.document = None;
            self.comments.clear();
        }
        let (details_task, thread_task) =
            spawn_detail_load(cx.background_executor(), fetch_details, fetch_thread);
        cx.spawn(async move |this, cx| {
            let details = details_task.await;
            let thread = thread_task.await;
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
    fn build_prompt(&self, item: &Item) -> String {
        let body = self.details.as_ref().map(|d| d.body.as_str()).unwrap_or("");
        let discussion = self
            .comments
            .iter()
            .map(|(c, _)| format!("{}: {}", c.author, c.body))
            .collect::<Vec<_>>()
            .join("\n\n");
        item.prompt(&format!("{body}\n\n{discussion}"), false)
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if let Some(mut item) = self.item() {
            if item.project_path.is_empty() {
                item.project_path = self.start_project.to_string_lossy().into_owned();
            }
            let prompt = self.build_prompt(&item);
            cx.emit(Event::StartSession(Box::new(StartSessionRequest {
                item,
                prompt,
                send_prompt: true,
                worktree: None,
            })));
        }
    }

    fn open_worktree_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.item() else {
            return;
        };
        let project = if !item.project_path.is_empty() {
            PathBuf::from(&item.project_path)
        } else {
            self.start_project.clone()
        };
        let suggested = item.suggested_branch_name();
        let branch = cx.new(|cx| {
            let mut input = Input::field(
                tr("Branch name"),
                tr("feature/issue-branch"),
                content(0.4),
                cx,
            );
            input.set_text(suggested, cx);
            input
        });
        let auto_in_progress = item
            .auto_in_progress_key()
            .and_then(|key| self.state.auto_in_progress.get(&key).copied())
            .unwrap_or(false);
        self.worktree_dialog = Some(WorktreeDialog {
            item,
            project: project.clone(),
            branch,
            base: None,
            branches: Vec::new(),
            loading_branches: false,
            project_menu: false,
            base_menu: false,
            send_prompt: true,
            auto_in_progress,
            error: None,
            branch_generation: 0,
        });
        self.load_worktree_branches(project, cx);
        cx.notify();
    }

    fn load_worktree_branches(&mut self, project: PathBuf, cx: &mut Context<Self>) {
        let Some(dialog) = self.worktree_dialog.as_mut() else {
            return;
        };
        dialog.branch_generation += 1;
        let generation = dialog.branch_generation;
        dialog.loading_branches = true;
        dialog.branches.clear();
        dialog.base = None;
        let task = cx
            .background_executor()
            .spawn(async move { natsu_core::git::snapshot(&project) });
        cx.spawn(async move |this, cx| {
            let snapshot = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(dialog) = this.worktree_dialog.as_mut() else {
                    return;
                };
                if dialog.branch_generation != generation {
                    return;
                }
                dialog.loading_branches = false;
                if let Ok(snap) = snapshot {
                    let mut branches = Vec::new();
                    if let Some(current) = snap
                        .current
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        branches.push(current.to_string());
                    }
                    for b in snap.branches {
                        if !b.name.is_empty()
                            && !branches.iter().any(|existing| existing == &b.name)
                        {
                            branches.push(b.name);
                        }
                    }
                    dialog.base = branches
                        .iter()
                        .find(|b| b.as_str() == "main" || b.as_str() == "master")
                        .cloned()
                        .or_else(|| snap.current.filter(|s| !s.trim().is_empty()))
                        .or_else(|| branches.first().cloned());
                    dialog.branches = branches;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn launch_worktree_session(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.worktree_dialog.as_mut() else {
            return;
        };
        let branch = dialog.branch.read(cx).content.trim().to_string();
        if branch.is_empty() {
            dialog.error = Some(tr("Enter a branch name").into());
            cx.notify();
            return;
        }
        if !dialog.project.is_dir() {
            dialog.error =
                Some(tr("Choose a project folder before starting work on this item").into());
            cx.notify();
            return;
        }
        let mut item = dialog.item.clone();
        let project = dialog.project.clone();
        if item.project_path.is_empty() {
            item.project_path = project.to_string_lossy().into_owned();
        }
        let base = dialog.base.clone();
        let send_prompt = dialog.send_prompt;
        let auto_in_progress = dialog.auto_in_progress;
        if let Some(key) = item.auto_in_progress_key() {
            self.state.auto_in_progress.insert(key, auto_in_progress);
            self.save();
        }
        self.start_project = project.clone();
        let prompt = self.build_prompt(&item);
        self.worktree_dialog = None;
        cx.emit(Event::StartSession(Box::new(StartSessionRequest {
            item,
            prompt,
            send_prompt,
            worktree: Some(WorktreeLaunch {
                project,
                branch,
                base,
                auto_in_progress,
            }),
        })));
        cx.notify();
    }

    fn supports_inline_edit(item: &Item) -> bool {
        matches!(item.provider.as_str(), "linear" | "jira")
            || (item.provider == "github" && item.kind == "issue")
    }

    fn supports_create_provider(provider: &str) -> bool {
        matches!(provider, "github" | "linear" | "jira")
    }

    fn ensure_metadata_for_item(&mut self, item: &Item, cx: &mut Context<Self>) {
        if !Self::supports_inline_edit(item) {
            return;
        }
        let Some(cache_key) = item.metadata_cache_key() else {
            return;
        };
        if self.metadata_cache.contains_key(&cache_key)
            || self.metadata_loading.contains(&cache_key)
        {
            return;
        }
        self.metadata_loading.insert(cache_key.clone());
        self.metadata_errors.remove(&cache_key);
        let service = self.service.clone();
        let item_clone = item.clone();
        let provider = item.provider.clone();
        let target_id = if item.provider == "linear" {
            item.team_id.clone()
        } else {
            item.repo.clone()
        };
        let task = cx
            .background_executor()
            .spawn(async move { service.issue_metadata(&provider, &target_id, Some(&item_clone)) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.metadata_loading.remove(&cache_key);
                match result {
                    Ok(meta) => {
                        this.metadata_cache.insert(cache_key, meta);
                    }
                    Err(error) => {
                        this.metadata_errors.insert(cache_key, error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ensure_metadata_for_target(
        &mut self,
        provider: String,
        target_id: String,
        cx: &mut Context<Self>,
    ) {
        if !Self::supports_create_provider(&provider) || target_id.trim().is_empty() {
            return;
        }
        let cache_key = format!("{provider}:{target_id}");
        if self.metadata_cache.contains_key(&cache_key)
            || self.metadata_loading.contains(&cache_key)
        {
            return;
        }
        self.metadata_loading.insert(cache_key.clone());
        self.metadata_errors.remove(&cache_key);
        let service = self.service.clone();
        let task = cx
            .background_executor()
            .spawn(async move { service.issue_metadata(&provider, &target_id, None) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.metadata_loading.remove(&cache_key);
                match result {
                    Ok(meta) => {
                        this.metadata_cache.insert(cache_key, meta);
                    }
                    Err(error) => {
                        this.metadata_errors.insert(cache_key, error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_issue_update(
        &mut self,
        field: &'static str,
        update: model::IssueUpdate,
        cx: &mut Context<Self>,
    ) {
        if self.updating_field.is_some() {
            return;
        }
        let Some(item) = self.item() else {
            return;
        };
        self.updating_field = Some(field);
        self.edit_error = None;
        self.property_menu = None;
        let service = self.service.clone();
        let key = item.key();
        let provider = item.provider.clone();
        let meta_key = item.metadata_cache_key();
        let status_changed = update.status_id.is_some();
        let task = cx
            .background_executor()
            .spawn(async move { service.update_issue(&item, &update) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.updating_field = None;
                match result {
                    Ok(updated) => {
                        this.upsert_item(updated.clone(), cx);
                        if provider == "jira" && status_changed {
                            if let Some(meta_key) = &meta_key {
                                this.metadata_cache.remove(meta_key);
                            }
                            this.ensure_metadata_for_item(&updated, cx);
                        }
                        if this.selected.as_ref() == Some(&key) {
                            this.load_detail(false, cx);
                        }
                    }
                    Err(error) => {
                        this.edit_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn available_create_providers(&self) -> Vec<&'static str> {
        ["github", "linear", "jira"]
            .into_iter()
            .filter(|provider| {
                self.snapshot
                    .connections
                    .get(*provider)
                    .is_some_and(|status| status.connected)
            })
            .collect()
    }

    fn open_create_issue(&mut self, cx: &mut Context<Self>) {
        let providers = self.available_create_providers();
        if providers.is_empty() {
            return;
        }
        if self.create_draft.provider.is_empty()
            || !providers.contains(&self.create_draft.provider.as_str())
        {
            self.create_draft.provider = if providers.contains(&self.state.source.as_str()) {
                self.state.source.clone()
            } else {
                providers[0].to_string()
            };
            self.create_draft.target_id.clear();
            self.create_draft.project_path.clear();
        }
        self.create_open = true;
        self.create_error = None;
        self.create_provider_menu = false;
        self.create_target_menu = false;
        self.create_priority_menu = false;
        self.create_labels_menu = false;
        self.sync_create_targets(cx);
        cx.notify();
    }

    fn sync_create_targets(&mut self, cx: &mut Context<Self>) {
        let provider = self.create_draft.provider.clone();
        match provider.as_str() {
            "github" => {
                if self.github_repos.is_empty() {
                    let service = self.service.clone();
                    let projects = self.projects.clone();
                    let task = cx
                        .background_executor()
                        .spawn(async move { service.github_repos(&projects) });
                    cx.spawn(async move |this, cx| {
                        let repos = task.await;
                        let _ = this.update(cx, |this, cx| {
                            this.github_repos = repos;
                            if this.create_draft.provider == "github"
                                && this.create_draft.target_id.is_empty()
                                && let Some((repo, path)) = this.github_repos.first().cloned()
                            {
                                this.create_draft.target_id = repo.clone();
                                this.create_draft.project_path = path;
                                this.ensure_metadata_for_target("github".into(), repo, cx);
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                } else if self.create_draft.target_id.is_empty()
                    && let Some((repo, path)) = self.github_repos.first().cloned()
                {
                    self.create_draft.target_id = repo.clone();
                    self.create_draft.project_path = path;
                    self.ensure_metadata_for_target("github".into(), repo, cx);
                } else if !self.create_draft.target_id.is_empty() {
                    let target = self.create_draft.target_id.clone();
                    self.ensure_metadata_for_target("github".into(), target, cx);
                }
            }
            "linear" => {
                if self.create_draft.target_id.is_empty()
                    && let Some(team) = self.snapshot.linear_teams.first()
                {
                    self.create_draft.target_id = team.id.clone();
                }
                if !self.create_draft.target_id.is_empty() {
                    let target = self.create_draft.target_id.clone();
                    self.ensure_metadata_for_target("linear".into(), target, cx);
                }
            }
            "jira" => {
                if self.create_draft.target_id.is_empty()
                    && let Some(project) = self.snapshot.jira_projects.first()
                {
                    self.create_draft.target_id = project.key.clone();
                }
                if !self.create_draft.target_id.is_empty() {
                    let target = self.create_draft.target_id.clone();
                    self.ensure_metadata_for_target("jira".into(), target, cx);
                }
            }
            _ => {}
        }
    }

    fn submit_create_issue(&mut self, cx: &mut Context<Self>) {
        if self.create_submitting {
            return;
        }
        let title = self.create_title.read(cx).content.trim().to_string();
        if title.is_empty() {
            self.create_error = Some(tr("Enter an issue title").into());
            cx.notify();
            return;
        }
        let target_id = self.create_draft.target_id.trim().to_string();
        if target_id.is_empty() {
            self.create_error =
                Some(tr("Select a destination repository, team, or project").into());
            cx.notify();
            return;
        }
        let request = model::IssueCreate {
            provider: self.create_draft.provider.clone(),
            target_id,
            project_path: self.create_draft.project_path.clone(),
            title,
            description: self.create_body.read(cx).content.trim().to_string(),
            priority_id: self.create_draft.priority_id.clone(),
            label_ids: self.create_draft.label_ids.clone(),
            assignee_id: self.create_draft.assignee_id.clone(),
        };
        self.create_submitting = true;
        self.create_error = None;
        let service = self.service.clone();
        let task = cx
            .background_executor()
            .spawn(async move { service.create_issue(&request) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.create_submitting = false;
                match result {
                    Ok(created) => {
                        this.create_open = false;
                        this.create_draft = CreateIssueDraft::default();
                        this.create_title
                            .update(cx, |input, cx| input.set_text(String::new(), cx));
                        this.create_body
                            .update(cx, |input, cx| input.set_text(String::new(), cx));
                        if this.state.source != created.provider {
                            this.state.source = created.provider.clone();
                            this.save();
                        }
                        let key = created.key();
                        this.upsert_item(created, cx);
                        this.select(key, cx);
                    }
                    Err(error) => {
                        this.create_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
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
                        let merged = item.state.eq_ignore_ascii_case("merged");
                        this.action_notice = (merging && !merged)
                            .then(|| tr("Merge queued or auto-merge enabled.").into());
                        if merging && merged {
                            this.offer_cleanup(item.clone(), cx);
                        }
                        if let Some(old) = this
                            .snapshot
                            .items
                            .iter_mut()
                            .chain(&mut this.snapshot.github.items)
                            .find(|i| i.key() == key)
                        {
                            *old = item;
                            this.snapshot_revision = this.snapshot_revision.wrapping_add(1);
                        }
                        this.confirm_action = None;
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
}

type DetailLoadTasks = (
    gpui::Task<Result<Details, String>>,
    gpui::Task<Result<Thread, String>>,
);

fn spawn_detail_load<D, T>(
    executor: &gpui::BackgroundExecutor,
    fetch_details: D,
    fetch_thread: T,
) -> DetailLoadTasks
where
    D: FnOnce() -> Result<Details, String> + Send + 'static,
    T: FnOnce() -> Result<Thread, String> + Send + 'static,
{
    let details = executor.spawn(async move { fetch_details() });
    let thread = executor.spawn(async move { fetch_thread() });
    (details, thread)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{BackgroundExecutor, ForegroundExecutor, TestAppContext, ThreadedDispatcher};
    use std::sync::{Arc, Barrier, Mutex};

    fn test_inbox(cx: &mut TestAppContext) -> Entity<Inbox> {
        let item = Item {
            provider: "github".into(),
            kind: "pr".into(),
            state: "open".into(),
            number: 42,
            ..Default::default()
        };
        cx.new(|cx| {
            let store = Arc::new(Mutex::new(
                natsu_core::store::Store::open(std::path::Path::new(":memory:")).unwrap(),
            ));
            let mut view = Inbox::new_inner(
                store,
                vec![],
                PathBuf::from("/private/tmp/inbox-load-detail"),
                false,
                cx,
            );
            view.snapshot.items = vec![item.clone()];
            view.selected = Some(item.key());
            view
        })
    }

    #[test]
    fn spawn_detail_load_runs_details_and_thread_concurrently() {
        let dispatcher = Arc::new(ThreadedDispatcher::new());
        let background = BackgroundExecutor::new(dispatcher.clone());
        let foreground = ForegroundExecutor::new(dispatcher.clone());

        // Neither fetch can return until both have started. The timeout only guards against deadlock.
        let barrier = Arc::new(Barrier::new(2));

        let (details_task, thread_task) = spawn_detail_load(
            &background,
            {
                let barrier = barrier.clone();
                move || {
                    barrier.wait();
                    Ok(Details {
                        body: "concurrent details".into(),
                        ..Default::default()
                    })
                }
            },
            {
                let barrier = barrier.clone();
                move || {
                    barrier.wait();
                    Ok(Thread {
                        comments: vec![model::Comment {
                            id: "c1".into(),
                            body: "concurrent comment".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    })
                }
            },
        );

        let Ok((details, thread)) =
            foreground.block_with_timeout(Duration::from_secs(5), async move {
                let details = details_task.await;
                let thread = thread_task.await;
                (details, thread)
            })
        else {
            panic!(
                "details and thread tasks should reach the 2-thread barrier concurrently without deadlocking"
            );
        };

        assert_eq!(details.unwrap().body, "concurrent details");
        assert_eq!(thread.unwrap().comments.len(), 1);
    }

    #[gpui::test]
    fn load_detail_with_discards_stale_generation_responses(cx: &mut TestAppContext) {
        let inbox = test_inbox(cx);

        inbox.update(cx, |inbox, cx| {
            inbox.load_detail_with(
                true,
                || {
                    Ok(Details {
                        body: "stale details".into(),
                        ..Default::default()
                    })
                },
                || Err("stale thread error".into()),
                cx,
            );
            inbox.load_detail_with(
                true,
                || {
                    Ok(Details {
                        body: "fresh details".into(),
                        ..Default::default()
                    })
                },
                || {
                    Ok(Thread {
                        comments: vec![model::Comment {
                            id: "fresh-1".into(),
                            body: "fresh comment".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    })
                },
                cx,
            );
        });
        cx.run_until_parked();

        inbox.read_with(cx, |inbox, _| {
            assert_eq!(inbox.detail_generation, 2);
            assert!(!inbox.detail_loading);
            assert_eq!(
                inbox.details.as_ref().map(|d| d.body.as_str()),
                Some("fresh details")
            );
            assert_eq!(inbox.detail_error, None);
            assert_eq!(inbox.thread_error, None);
            assert_eq!(inbox.comments.len(), 1);
            assert_eq!(inbox.comments[0].0.id, "fresh-1");
        });

        // Also ensure an in-flight load whose generation is superseded before completion
        // does not overwrite state or clear `detail_loading`.
        inbox.update(cx, |inbox, cx| {
            inbox.load_detail_with(
                false,
                || Err("late stale detail error".into()),
                || Err("late stale thread error".into()),
                cx,
            );
            inbox.detail_generation += 1;
        });
        cx.run_until_parked();

        inbox.read_with(cx, |inbox, _| {
            assert!(inbox.detail_loading);
            assert_eq!(
                inbox.details.as_ref().map(|d| d.body.as_str()),
                Some("fresh details")
            );
            assert_eq!(inbox.detail_error, None);
            assert_eq!(inbox.thread_error, None);
        });
    }

    #[gpui::test]
    fn load_detail_with_preserves_partial_success_on_single_side_error(cx: &mut TestAppContext) {
        let inbox = test_inbox(cx);

        inbox.update(cx, |inbox, cx| {
            inbox.load_detail_with(
                true,
                || {
                    Ok(Details {
                        body: "details loaded".into(),
                        ..Default::default()
                    })
                },
                || Err("thread rate limited".into()),
                cx,
            );
        });
        cx.run_until_parked();

        inbox.read_with(cx, |inbox, _| {
            assert!(!inbox.detail_loading);
            assert_eq!(
                inbox.details.as_ref().map(|d| d.body.as_str()),
                Some("details loaded")
            );
            assert!(inbox.document.is_some());
            assert_eq!(inbox.detail_error, None);
            assert_eq!(inbox.thread_error.as_deref(), Some("thread rate limited"));
        });

        inbox.update(cx, |inbox, cx| {
            inbox.load_detail_with(
                false,
                || Err("details failed".into()),
                || {
                    Ok(Thread {
                        comments: vec![model::Comment {
                            id: "c-ok".into(),
                            body: "thread loaded".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    })
                },
                cx,
            );
        });
        cx.run_until_parked();

        inbox.read_with(cx, |inbox, _| {
            assert!(!inbox.detail_loading);
            assert_eq!(inbox.detail_error.as_deref(), Some("details failed"));
            assert_eq!(inbox.thread_error, None);
            assert_eq!(inbox.comments.len(), 1);
            assert_eq!(inbox.comments[0].0.id, "c-ok");
        });
    }
}
