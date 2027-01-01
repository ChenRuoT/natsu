//! Unified Add Project modal: Local folder picker, Clone from Git URL/command,
//! and GitHub repository browser powered by the local `gh` CLI.

use super::*;
use crate::settings::widgets::secondary_button;
use gpui::{EventEmitter, PathPromptOptions};
use natsu_core::scm::clone::{
    CloneError, CloneLayout, CloneOptions, CloneProgress, ParsedCloneTarget, clone_repository,
    default_clone_root, expand_clone_root, parse_clone_input, resolve_clone_destination,
    validate_clone_destination,
};
use natsu_core::scm::github::{GhStatus, GitHubRepo, list_github_repos, search_github_repos};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Which surface initiated the Add Project flow so completion registers the folder there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AddProjectTarget {
    Workspace,
    Onboarding,
    Mono(String),
    Automation,
}

/// Active tab in the unified Add Project modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AddProjectTab {
    GitHub,
    Url,
    Local,
}

impl AddProjectTab {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::Url => "url",
            Self::Local => "local",
        }
    }

    pub(crate) fn from_pref(value: &str) -> Self {
        match value.trim() {
            "url" => Self::Url,
            "local" => Self::Local,
            _ => Self::GitHub,
        }
    }
}

pub(super) struct Open {
    pub(super) dialog: Entity<AddProjectDialog>,
    restore: Option<FocusHandle>,
    _events: Subscription,
}

/// Events emitted by [`AddProjectDialog`] to [`Shell`].
enum DialogEvent {
    /// One or more local directories were chosen (or an existing local repo was opened).
    OpenPaths(Vec<String>),
    /// Start cloning a repository in the background.
    StartClone {
        label: String,
        options: CloneOptions,
    },
    /// Save updated clone preferences (`clone_root`, `clone_layout`, `add_project_tab`).
    SavePrefs {
        clone_root: Option<String>,
        clone_layout: String,
        add_project_tab: String,
    },
    /// Cancel any currently running clone job.
    CancelClone,
    /// Close the modal (any active clone continues in the background).
    Dismiss,
}

/// Events emitted by a background [`CloneJob`] to [`Shell`].
pub(super) enum CloneJobEvent {
    Finished {
        target: AddProjectTarget,
        path: String,
    },
    Failed {
        label: String,
        message: String,
    },
    Cancelled,
}

/// Tracks a single background `git clone --progress` operation so it survives closing the modal.
pub(super) struct CloneJob {
    pub(super) target: AddProjectTarget,
    pub(super) label: String,
    pub(super) destination: PathBuf,
    pub(super) message: String,
    pub(super) percent: Option<u8>,
    cancel: Arc<AtomicBool>,
    _task: gpui::Task<()>,
}

impl EventEmitter<CloneJobEvent> for CloneJob {}

impl CloneJob {
    fn start(
        target: AddProjectTarget,
        label: String,
        options: CloneOptions,
        cx: &mut Context<Self>,
    ) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = cancel.clone();
        let destination = options.destination.clone();
        let (tx, rx) = std::sync::mpsc::channel::<CloneProgress>();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<Result<PathBuf, CloneError>>();

        cx.background_executor()
            .spawn(async move {
                let result = clone_repository(&options, &cancel_bg, |progress| {
                    let _ = tx.send(progress);
                });
                let _ = done_tx.send(result);
            })
            .detach();

        let finish_target = target.clone();
        let finish_label = label.clone();
        let task = cx.spawn(async move |this, cx| {
            loop {
                let mut changed = false;
                while let Ok(progress) = rx.try_recv() {
                    let _ = this.update(cx, |job, _| {
                        job.message = progress.message;
                        if progress.percent.is_some() {
                            job.percent = progress.percent;
                        }
                    });
                    changed = true;
                }
                if changed {
                    let _ = this.update(cx, |_, cx| cx.notify());
                }
                match done_rx.try_recv() {
                    Ok(result) => {
                        while let Ok(progress) = rx.try_recv() {
                            let _ = this.update(cx, |job, _| {
                                job.message = progress.message;
                                if progress.percent.is_some() {
                                    job.percent = progress.percent;
                                }
                            });
                        }
                        let _ = this.update(cx, |_, cx| match result {
                            Ok(path) => cx.emit(CloneJobEvent::Finished {
                                target: finish_target,
                                path: path.to_string_lossy().into_owned(),
                            }),
                            Err(CloneError::Cancelled) => cx.emit(CloneJobEvent::Cancelled),
                            Err(err) => cx.emit(CloneJobEvent::Failed {
                                label: finish_label,
                                message: err.to_string(),
                            }),
                        });
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        let _ = this.update(cx, |_, cx| cx.emit(CloneJobEvent::Cancelled));
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(60))
                            .await;
                    }
                }
            }
        });

        Self {
            target,
            label,
            destination,
            message: tr("Starting clone…").to_string(),
            percent: None,
            cancel,
            _task: task,
        }
    }

    pub(super) fn cancel(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.message = tr("Cancelling clone…").to_string();
        cx.notify();
    }
}

pub(super) struct AddProjectDialog {
    target: AddProjectTarget,
    tab: AddProjectTab,
    clone_root: PathBuf,
    clone_root_custom: Option<String>,
    clone_layout: CloneLayout,
    existing_projects: Vec<String>,
    // URL tab state
    url_input: Entity<input::Input>,
    // GitHub tab state
    gh_search: Entity<input::Input>,
    gh_status: Option<GhStatus>,
    gh_repos: Vec<GitHubRepo>,
    gh_search_repos: Option<Vec<GitHubRepo>>,
    gh_loading: bool,
    gh_searching: bool,
    gh_cancel: Option<Arc<AtomicBool>>,
    gh_search_cancel: Option<Arc<AtomicBool>>,
    gh_search_task: Option<gpui::Task<()>>,
    gh_version: u64,
    // Shared state
    active_clone: Option<Entity<CloneJob>>,
    _clone_obs: Option<Subscription>,
    error: Option<String>,
    picking_local: bool,
    focus: FocusHandle,
    _events: Vec<Subscription>,
}

impl EventEmitter<DialogEvent> for AddProjectDialog {}

impl Focusable for AddProjectDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for AddProjectDialog {
    fn drop(&mut self) {
        if let Some(cancel) = &self.gh_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(cancel) = &self.gh_search_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl AddProjectDialog {
    fn new(
        target: AddProjectTarget,
        prefs: &crate::settings::Preferences,
        existing_projects: Vec<String>,
        active_clone: Option<Entity<CloneJob>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let tab = AddProjectTab::from_pref(&prefs.add_project_tab);
        let clone_root_custom = prefs.clone_root.clone().filter(|s| !s.trim().is_empty());
        let clone_root = clone_root_custom
            .as_deref()
            .map(expand_clone_root)
            .unwrap_or_else(default_clone_root);
        let clone_layout = CloneLayout::from_pref(&prefs.clone_layout);

        let url_input = cx.new(|cx| {
            let mut field = input::Input::field(
                tr("Repository URL or clone command"),
                "https://github.com/owner/repo, owner/repo, or git clone ...",
                content(0.35),
                cx,
            );
            field.set_font_size(12.);
            field
        });

        let gh_search = cx.new(|cx| {
            let mut field = input::Input::field(
                tr("Search GitHub repositories"),
                tr("Filter or search repositories…"),
                content(0.35),
                cx,
            );
            field.set_font_size(12.);
            field
        });

        let events = vec![
            cx.subscribe(&url_input, |this, _, _: &input::Changed, cx| {
                this.error = None;
                cx.notify();
            }),
            cx.subscribe(&url_input, |this, _, _: &input::Submitted, cx| {
                this.start_url_clone(cx);
            }),
            cx.subscribe(&gh_search, |this, _, _: &input::Changed, cx| {
                this.on_gh_search_changed(cx);
            }),
        ];

        let clone_obs = active_clone
            .as_ref()
            .map(|job| cx.observe(job, |_, _, cx| cx.notify()));

        let mut this = Self {
            target,
            tab,
            clone_root,
            clone_root_custom,
            clone_layout,
            existing_projects,
            url_input,
            gh_search,
            gh_status: None,
            gh_repos: Vec::new(),
            gh_search_repos: None,
            gh_loading: false,
            gh_searching: false,
            gh_cancel: None,
            gh_search_cancel: None,
            gh_search_task: None,
            gh_version: 0,
            active_clone,
            _clone_obs: clone_obs,
            error: None,
            picking_local: false,
            focus: cx.focus_handle(),
            _events: events,
        };

        if this.tab == AddProjectTab::GitHub {
            this.load_github_repos(false, cx);
        }
        this
    }

    fn set_active_clone(&mut self, job: Option<Entity<CloneJob>>, cx: &mut Context<Self>) {
        self._clone_obs = job
            .as_ref()
            .map(|job| cx.observe(job, |_, _, cx| cx.notify()));
        self.active_clone = job;
        cx.notify();
    }

    fn set_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = Some(message);
        cx.notify();
    }

    fn switch_tab(&mut self, tab: AddProjectTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.error = None;
        self.emit_save_prefs(cx);
        match tab {
            AddProjectTab::GitHub => {
                if self.gh_status.is_none() && !self.gh_loading {
                    self.load_github_repos(false, cx);
                }
                window.focus(&self.gh_search.focus_handle(cx), cx);
            }
            AddProjectTab::Url => {
                window.focus(&self.url_input.focus_handle(cx), cx);
            }
            AddProjectTab::Local => {
                window.focus(&self.focus, cx);
            }
        }
        cx.notify();
    }

    fn emit_save_prefs(&self, cx: &mut Context<Self>) {
        cx.emit(DialogEvent::SavePrefs {
            clone_root: self.clone_root_custom.clone(),
            clone_layout: self.clone_layout.as_str().to_string(),
            add_project_tab: self.tab.as_str().to_string(),
        });
    }

    fn set_layout(&mut self, layout: CloneLayout, cx: &mut Context<Self>) {
        if self.clone_layout == layout {
            return;
        }
        self.clone_layout = layout;
        self.emit_save_prefs(cx);
        cx.notify();
    }

    fn choose_clone_root(&mut self, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Choose clone folder").into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picker.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    let raw = path.to_string_lossy().into_owned();
                    this.clone_root = path;
                    this.clone_root_custom = Some(raw);
                    this.emit_save_prefs(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn open_local_folder_picker(&mut self, cx: &mut Context<Self>) {
        if self.picking_local {
            return;
        }
        self.picking_local = true;
        self.error = None;
        let multiple = self.target == AddProjectTarget::Onboarding;
        let prompt = if multiple {
            tr("Choose folders…")
        } else {
            tr("Open project")
        };
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |this, cx| {
                this.picking_local = false;
                match result {
                    Ok(Ok(Some(paths))) => {
                        let chosen: Vec<String> = paths
                            .into_iter()
                            .map(|p| p.to_string_lossy().into_owned())
                            .collect();
                        if !chosen.is_empty() {
                            cx.emit(DialogEvent::OpenPaths(chosen));
                        }
                    }
                    Ok(Ok(None)) => {}
                    error => {
                        this.error = Some(tr_fmt(
                            "Could not open folder: {error}",
                            &[("error", &format!("{error:?}"))],
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn load_github_repos(&mut self, force_refresh: bool, cx: &mut Context<Self>) {
        if let Some(prev) = self.gh_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.gh_cancel = Some(cancel.clone());
        self.gh_version += 1;
        let version = self.gh_version;
        self.gh_loading = true;
        self.gh_search_repos = None;
        let work = cx
            .background_executor()
            .spawn(async move { list_github_repos(force_refresh, &cancel) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.gh_version != version {
                    return;
                }
                this.gh_loading = false;
                if result.status != GhStatus::Cancelled {
                    this.gh_status = Some(result.status);
                    if !result.repos.is_empty() || matches!(this.gh_status, Some(GhStatus::Ready)) {
                        this.gh_repos = result.repos;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn on_gh_search_changed(&mut self, cx: &mut Context<Self>) {
        let query = self.gh_search.read(cx).content.trim().to_string();
        if let Some(prev) = self.gh_search_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        self.gh_search_task = None;

        if query.is_empty() {
            self.gh_searching = false;
            self.gh_search_repos = None;
            cx.notify();
            return;
        }

        // Only issue remote `gh search repos` if `gh` is ready.
        if !matches!(self.gh_status, Some(GhStatus::Ready)) {
            cx.notify();
            return;
        }

        let cancel = Arc::new(AtomicBool::new(false));
        self.gh_search_cancel = Some(cancel.clone());
        self.gh_searching = true;
        let query_clone = query.clone();
        self.gh_search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(320))
                .await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let work = cx
                .background_executor()
                .spawn(async move { search_github_repos(&query_clone, &cancel) });
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.gh_search.read(cx).content.trim() != query {
                    return;
                }
                this.gh_searching = false;
                if result.status == GhStatus::Ready {
                    this.gh_search_repos = Some(result.repos);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn parsed_url(&self, cx: &App) -> Option<Result<ParsedCloneTarget, CloneError>> {
        let raw = self.url_input.read(cx).content.trim();
        if raw.is_empty() {
            return None;
        }
        Some(parse_clone_input(raw))
    }

    fn destination_for_target(&self, target: &ParsedCloneTarget) -> PathBuf {
        resolve_clone_destination(&self.clone_root, target, self.clone_layout)
    }

    fn destination_for_repo(&self, repo: &GitHubRepo) -> PathBuf {
        let target = ParsedCloneTarget {
            clone_url: repo.clone_url(),
            host: "github.com".into(),
            owner: repo.owner.clone(),
            repo: repo.name.clone(),
            branch: None,
            explicit_dir: None,
        };
        self.destination_for_target(&target)
    }

    fn existing_local_path(&self, dest: &Path) -> Option<PathBuf> {
        if dest.is_dir() {
            return Some(dest.to_path_buf());
        }
        let dest_key = natsu_core::files::path_key(&dest.to_string_lossy());
        self.existing_projects
            .iter()
            .find(|p| natsu_core::files::path_key(p) == dest_key)
            .map(PathBuf::from)
    }

    fn start_url_clone(&mut self, cx: &mut Context<Self>) {
        if self.active_clone.is_some() {
            return;
        }
        let Some(parsed) = self.parsed_url(cx) else {
            return;
        };
        let target = match parsed {
            Ok(t) => t,
            Err(err) => {
                self.error = Some(err.to_string());
                cx.notify();
                return;
            }
        };
        let dest = self.destination_for_target(&target);
        if let Err(err) = validate_clone_destination(&dest) {
            self.error = Some(err.to_string());
            cx.notify();
            return;
        }
        let label = format!("{}/{}", target.owner, target.repo);
        let options = CloneOptions {
            clone_url: target.clone_url,
            destination: dest,
            root: Some(self.clone_root.clone()),
            branch: target.branch,
            timeout: Some(Duration::from_secs(600)),
        };
        self.error = None;
        cx.emit(DialogEvent::StartClone { label, options });
    }

    fn start_github_clone(&mut self, repo: &GitHubRepo, cx: &mut Context<Self>) {
        if self.active_clone.is_some() {
            return;
        }
        let dest = self.destination_for_repo(repo);
        if let Err(err) = validate_clone_destination(&dest) {
            self.error = Some(err.to_string());
            cx.notify();
            return;
        }
        let options = CloneOptions {
            clone_url: repo.clone_url(),
            destination: dest,
            root: Some(self.clone_root.clone()),
            branch: None,
            timeout: Some(Duration::from_secs(600)),
        };
        self.error = None;
        cx.emit(DialogEvent::StartClone {
            label: repo.name_with_owner.clone(),
            options,
        });
    }

    fn filtered_github_repos(&self, cx: &App) -> Vec<GitHubRepo> {
        let query = self.gh_search.read(cx).content.trim().to_ascii_lowercase();
        if query.is_empty() {
            return self.gh_repos.clone();
        }
        // Instant local filter merged with remote search results (deduplicated).
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for repo in &self.gh_repos {
            let matches_local = repo.name_with_owner.to_ascii_lowercase().contains(&query)
                || repo
                    .description
                    .as_deref()
                    .is_some_and(|d| d.to_ascii_lowercase().contains(&query));
            if matches_local && seen.insert(repo.name_with_owner.to_ascii_lowercase()) {
                out.push(repo.clone());
            }
        }
        if let Some(remote) = &self.gh_search_repos {
            for repo in remote {
                if seen.insert(repo.name_with_owner.to_ascii_lowercase()) {
                    out.push(repo.clone());
                }
            }
        }
        out
    }

    fn tab_button(
        &self,
        id: &'static str,
        tab: AddProjectTab,
        icon_name: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.tab == tab;
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .role(Role::Tab)
            .aria_label(label)
            .aria_selected(active)
            .cursor_pointer()
            .h(px(30.))
            .px_3()
            .rounded_md()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .font_weight(if active {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .text_color(content(if active { 1. } else { 0.6 }))
            .when(active, |d| d.bg(content(0.1)))
            .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
            .child(icon(icon_name, 13.).text_color(content(if active { 0.9 } else { 0.5 })))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| this.switch_tab(tab, window, cx)))
    }

    fn render_clone_destination_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let root_text = self.clone_root.to_string_lossy().into_owned();
        let flat = self.clone_layout == CloneLayout::Flat;
        div()
            .rounded_md()
            .border_1()
            .border_color(content(0.08))
            .bg(content(0.025))
            .px(px(10.))
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(icon("folder", 13.).text_color(content(0.5)))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(content(0.5))
                                    .child(tr("Clone folder:")),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(11.))
                                    .font_family("Menlo")
                                    .text_color(content(0.8))
                                    .child(root_text),
                            ),
                    )
                    .child(
                        secondary_button(
                            "add-project-change-clone-root",
                            tr("Change clone folder"),
                            false,
                            self.active_clone.is_some(),
                        )
                        .child(tr("Change…"))
                        .on_click(cx.listener(|this, _, _, cx| this.choose_clone_root(cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(content(0.5))
                            .child(tr("Folder layout")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .id("add-project-layout-flat")
                                    .debug_selector(|| "add-project-layout-flat".into())
                                    .role(Role::Button)
                                    .cursor_pointer()
                                    .px_2()
                                    .py(px(3.))
                                    .rounded_sm()
                                    .text_size(px(11.))
                                    .text_color(content(if flat { 1. } else { 0.55 }))
                                    .when(flat, |d| d.bg(content(0.12)))
                                    .hover(|s| s.bg(content(0.08)))
                                    .child(tr("Flat (<repo>)"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_layout(CloneLayout::Flat, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id("add-project-layout-nested")
                                    .debug_selector(|| "add-project-layout-nested".into())
                                    .role(Role::Button)
                                    .cursor_pointer()
                                    .px_2()
                                    .py(px(3.))
                                    .rounded_sm()
                                    .text_size(px(11.))
                                    .text_color(content(if !flat { 1. } else { 0.55 }))
                                    .when(!flat, |d| d.bg(content(0.12)))
                                    .hover(|s| s.bg(content(0.08)))
                                    .child(tr("Nested (<host>/<owner>/<repo>)"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_layout(CloneLayout::HostOwnerRepo, cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_active_clone_banner(
        &self,
        job: &Entity<CloneJob>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = job.read(cx);
        let pct = state.percent;
        let label = state.label.clone();
        let message = state.message.clone();
        let dest = state.destination.to_string_lossy().into_owned();
        div()
            .id("add-project-clone-progress")
            .debug_selector(|| "add-project-clone-progress".into())
            .rounded_md()
            .border_1()
            .border_color(content(0.12))
            .bg(content(0.04))
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr_fmt("Cloning {repo}…", &[("repo", &label)])),
                    )
                    .when_some(pct, |d, p| {
                        d.child(
                            div()
                                .text_size(px(11.))
                                .text_color(content(0.6))
                                .child(format!("{p}%")),
                        )
                    }),
            )
            .child(
                div()
                    .h(px(4.))
                    .w_full()
                    .rounded_full()
                    .bg(content(0.1))
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(rgb(0x4da3f5))
                            .w(gpui::relative(
                                pct.map_or(0.25, |p| (p as f32 / 100.).clamp(0.04, 1.0)),
                            )),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .font_family("Menlo")
                    .text_color(content(0.6))
                    .truncate()
                    .child(message),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .font_family("Menlo")
                    .text_color(content(0.45))
                    .truncate()
                    .child(dest),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        crate::modal::ghost_button("add-project-cancel-clone", tr("Cancel clone"))
                            .cursor_pointer()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::CancelClone))),
                    )
                    .child(
                        secondary_button(
                            "add-project-background-clone",
                            tr("Continue in background"),
                            false,
                            false,
                        )
                        .child(tr("Continue in background"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Dismiss))),
                    ),
            )
            .into_any_element()
    }

    fn render_local_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let shortcut = if cfg!(target_os = "macos") {
            "⌘O"
        } else {
            "Ctrl+O"
        };
        div()
            .id("add-project-local-panel")
            .debug_selector(|| "add-project-local-panel".into())
            .rounded_md()
            .border_1()
            .border_color(content(0.08))
            .bg(content(0.025))
            .p_4()
            .flex()
            .flex_col()
            .items_start()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("folder", 16.).text_color(content(0.75)))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Open an existing local folder")),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(content(0.55))
                    .child(tr(
                        "Pick a folder already on this computer, whether or not it is a Git repository.",
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        crate::modal::disabled(
                            crate::modal::primary_button(
                                "add-project-choose-local",
                                if self.picking_local {
                                    tr("Opening picker…")
                                } else {
                                    tr("Choose local folder…")
                                },
                            ),
                            self.picking_local,
                        )
                        .debug_selector(|| "add-project-choose-local".into())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_local_folder_picker(cx);
                        })),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(content(0.45))
                            .child(tr_fmt(
                                "Tip: press {shortcut} from any tab to open the folder picker directly.",
                                &[("shortcut", &shortcut)],
                            )),
                    ),
            )
            .into_any_element()
    }

    fn render_url_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let parsed = self.parsed_url(cx);
        let cloning = self.active_clone.is_some();

        let mut panel = div()
            .id("add-project-url-panel")
            .debug_selector(|| "add-project-url-panel".into())
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(content(0.55))
                    .child(tr(
                        "Paste an HTTPS/SSH Git URL, repository web link, owner/repo, or a git clone / gh repo clone command.",
                    )),
            )
            .child(
                div()
                    .h_8()
                    .w_full()
                    .rounded_md()
                    .border_1()
                    .border_color(content(0.12))
                    .bg(content(0.03))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .font_family("Menlo")
                    .child(self.url_input.clone()),
            );

        let mut can_clone = false;
        let mut existing_dir_to_open: Option<String> = None;

        if let Some(parsed_result) = parsed {
            match parsed_result {
                Ok(target) => {
                    let dest = self.destination_for_target(&target);
                    let dest_str = dest.to_string_lossy().into_owned();
                    let validation = validate_clone_destination(&dest);
                    let mut preview = div()
                        .id("add-project-url-preview")
                        .debug_selector(|| "add-project-url-preview".into())
                        .rounded_md()
                        .border_1()
                        .border_color(content(0.08))
                        .bg(content(0.025))
                        .px(px(10.))
                        .py(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(content(0.5))
                                .child(tr_fmt("Clone URL: {url}", &[("url", &target.clone_url)])),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_family("Menlo")
                                .text_color(content(0.75))
                                .truncate()
                                .child(tr_fmt("Destination: {path}", &[("path", &dest_str)])),
                        );
                    if let Some(branch) = &target.branch {
                        preview = preview.child(
                            div()
                                .text_size(px(11.))
                                .text_color(content(0.55))
                                .child(tr_fmt("Branch: {branch}", &[("branch", branch)])),
                        );
                    }
                    match validation {
                        Ok(()) => {
                            can_clone = !cloning;
                        }
                        Err(CloneError::NonEmptyDestination(_)) => {
                            existing_dir_to_open = Some(dest_str);
                            preview = preview.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(0xfbbf24))
                                    .child(tr(
                                        "Destination folder already exists and is not empty. Open it directly or change the clone folder.",
                                    )),
                            );
                        }
                        Err(err) => {
                            preview = preview.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(0xf87171))
                                    .child(err.to_string()),
                            );
                        }
                    }
                    panel = panel.child(preview);
                }
                Err(err) => {
                    panel = panel.child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(0xf87171))
                            .child(err.to_string()),
                    );
                }
            }
        }

        panel = panel.child(self.render_clone_destination_bar(cx));

        let mut actions = div().flex().items_center().justify_end().gap_2();
        if let Some(existing) = existing_dir_to_open {
            actions = actions.child(
                secondary_button(
                    "add-project-open-existing-url",
                    tr("Open existing folder"),
                    false,
                    false,
                )
                .child(tr("Open existing folder"))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(DialogEvent::OpenPaths(vec![existing.clone()]));
                })),
            );
        }
        actions = actions.child(
            crate::modal::disabled(
                crate::modal::primary_button("add-project-clone-url", tr("Clone & open")),
                !can_clone,
            )
            .on_click(cx.listener(|this, _, _, cx| this.start_url_clone(cx))),
        );

        panel.child(actions).into_any_element()
    }

    fn render_github_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut panel = div()
            .id("add-project-github-panel")
            .debug_selector(|| "add-project-github-panel".into())
            .flex()
            .flex_col()
            .gap(px(10.))
            .min_h_0();

        // Search + refresh toolbar
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .h_8()
                        .min_w_0()
                        .flex_1()
                        .rounded_md()
                        .border_1()
                        .border_color(content(0.1))
                        .bg(content(0.03))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon("search", 13.).text_color(content(0.45)))
                        .child(div().min_w_0().flex_1().child(self.gh_search.clone())),
                )
                .child(
                    secondary_button(
                        "add-project-gh-refresh",
                        tr("Refresh GitHub repositories"),
                        false,
                        self.gh_loading,
                    )
                    .child(icon("refresh-cw", 13.))
                    .child(tr("Refresh"))
                    .on_click(cx.listener(|this, _, _, cx| this.load_github_repos(true, cx))),
                ),
        );

        // Status / repository list body
        match (&self.gh_status, self.gh_loading) {
            (None, true) => {
                panel = panel.child(
                    div()
                        .rounded_md()
                        .border_1()
                        .border_color(content(0.08))
                        .p_4()
                        .text_size(px(12.))
                        .text_color(content(0.5))
                        .child(tr("Loading GitHub repositories via gh CLI…")),
                );
            }
            (Some(GhStatus::NotInstalled), _) => {
                panel = panel.child(self.render_gh_degraded_card(
                    "add-project-gh-not-installed",
                    tr("GitHub CLI (`gh`) is not installed"),
                    tr("Install GitHub CLI and sign in with `gh auth login` to browse and one-click clone your repositories here. You can still clone any repository by URL or open a local folder."),
                    false,
                    cx,
                ));
            }
            (Some(GhStatus::NotAuthenticated { .. }), _) => {
                panel = panel.child(self.render_gh_degraded_card(
                    "add-project-gh-not-authenticated",
                    tr("GitHub CLI is not signed in"),
                    tr("Run `gh auth login` in your terminal to browse your personal and organization repositories. Natsu uses your local `gh` session and never asks for a token."),
                    true,
                    cx,
                ));
            }
            (Some(GhStatus::RateLimited { .. }), _) => {
                panel = panel.child(self.render_gh_degraded_card(
                    "add-project-gh-rate-limited",
                    tr("GitHub API rate limit reached"),
                    tr("GitHub temporarily rate-limited repository queries. Wait a moment and retry, or paste a repository URL directly."),
                    true,
                    cx,
                ));
            }
            (Some(GhStatus::Error { detail }), _) => {
                panel = panel.child(self.render_gh_degraded_card(
                    "add-project-gh-error",
                    tr("Could not load GitHub repositories"),
                    detail.as_str(),
                    true,
                    cx,
                ));
            }
            _ => {
                let repos = self.filtered_github_repos(cx);
                let mut list = div()
                    .id("add-project-gh-repo-list")
                    .debug_selector(|| "add-project-gh-repo-list".into())
                    .role(Role::List)
                    .aria_label(tr("GitHub repositories"))
                    .min_h(px(140.))
                    .max_h(px(270.))
                    .overflow_y_scroll()
                    .rounded_md()
                    .border_1()
                    .border_color(content(0.1))
                    .p_1()
                    .flex()
                    .flex_col()
                    .gap(px(2.));

                if repos.is_empty() {
                    let msg = if self.gh_searching {
                        tr("Searching GitHub…")
                    } else if !self.gh_search.read(cx).content.trim().is_empty() {
                        tr("No matching repositories found.")
                    } else {
                        tr("No repositories found for this GitHub account.")
                    };
                    list = list.child(
                        div()
                            .px_3()
                            .py_3()
                            .text_size(px(12.))
                            .text_color(content(0.45))
                            .child(msg),
                    );
                } else {
                    for (ix, repo) in repos.into_iter().enumerate() {
                        list = list.child(self.render_gh_repo_row(ix, repo, cx));
                    }
                }
                panel = panel.child(list);
                panel = panel.child(self.render_clone_destination_bar(cx));
            }
        }

        panel.into_any_element()
    }

    fn render_gh_degraded_card(
        &self,
        id: &'static str,
        title: &'static str,
        body: &str,
        show_retry: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .rounded_md()
            .border_1()
            .border_color(content(0.08))
            .bg(content(0.025))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(content(0.55))
                    .child(body.to_string()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .when(show_retry, |d| {
                        d.child(
                            secondary_button(
                                "add-project-gh-retry",
                                tr("Retry"),
                                false,
                                self.gh_loading,
                            )
                            .child(tr("Retry"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.load_github_repos(true, cx);
                            })),
                        )
                    })
                    .child(
                        secondary_button(
                            "add-project-fallback-url",
                            tr("Clone from URL"),
                            false,
                            false,
                        )
                        .debug_selector(|| "add-project-fallback-url".into())
                        .child(tr("Clone from URL"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.switch_tab(AddProjectTab::Url, window, cx);
                        })),
                    )
                    .child(
                        secondary_button(
                            "add-project-fallback-local",
                            tr("Choose local folder…"),
                            false,
                            false,
                        )
                        .child(tr("Choose local folder…"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_local_folder_picker(cx);
                        })),
                    ),
            )
            .into_any_element()
    }

    fn render_gh_repo_row(
        &self,
        ix: usize,
        repo: GitHubRepo,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dest = self.destination_for_repo(&repo);
        let existing = self.existing_local_path(&dest);
        let cloning = self.active_clone.is_some();
        let updated_date = format_iso_date(&repo.updated_at);
        let repo_for_click = repo.clone();

        let mut meta = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(10.))
            .text_color(content(0.5))
            .child(
                div()
                    .px(px(5.))
                    .py(px(1.))
                    .rounded_sm()
                    .bg(content(0.08))
                    .child(if repo.is_private {
                        tr("Private")
                    } else {
                        tr("Public")
                    }),
            );

        if let Some(branch) = &repo.default_branch {
            meta = meta.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .child(icon("git-branch-hi", 10.).text_color(content(0.45)))
                    .child(branch.clone()),
            );
        }
        if !updated_date.is_empty() {
            meta = meta.child(updated_date);
        }
        if existing.is_some() {
            meta = meta.child(
                div()
                    .px(px(5.))
                    .py(px(1.))
                    .rounded_sm()
                    .bg(gpui::hsla(142. / 360., 0.55, 0.45, 0.16))
                    .text_color(rgb(0x4ade80))
                    .child(tr("On disk")),
            );
        }

        div()
            .id(("add-project-gh-repo", ix))
            .w_full()
            .rounded_md()
            .px_2()
            .py(px(7.))
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .hover(|s| s.bg(content(0.06)))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(content(0.92))
                                    .child(repo.name_with_owner.clone()),
                            )
                            .child(meta),
                    )
                    .when_some(repo.description.clone(), |d, desc| {
                        d.child(
                            div()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(content(0.5))
                                .child(desc),
                        )
                    }),
            )
            .child(if let Some(existing_path) = existing {
                let open_str = existing_path.to_string_lossy().into_owned();
                secondary_button(
                    SharedString::from(format!("add-project-gh-open-{ix}")),
                    tr("Open"),
                    false,
                    false,
                )
                .child(tr("Open"))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(DialogEvent::OpenPaths(vec![open_str.clone()]));
                }))
                .into_any_element()
            } else {
                crate::modal::disabled(
                    secondary_button(
                        SharedString::from(format!("add-project-gh-clone-{ix}")),
                        tr("Clone"),
                        false,
                        cloning,
                    )
                    .child(tr("Clone")),
                    cloning,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.start_github_clone(&repo_for_click, cx);
                }))
                .into_any_element()
            })
            .into_any_element()
    }
}

impl Render for AddProjectDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut view =
            crate::modal::dialog_shell("add-project-dialog", tr("Add project"), &self.focus)
                .debug_selector(|| "add-project-dialog".into())
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .min_h_0()
                .text_color(content(1.))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        cx.emit(DialogEvent::Dismiss);
                        return;
                    }
                    let primary_mod = if cfg!(target_os = "macos") {
                        event.keystroke.modifiers.platform
                    } else {
                        event.keystroke.modifiers.control
                    };
                    if primary_mod && event.keystroke.key.eq_ignore_ascii_case("o") {
                        cx.stop_propagation();
                        this.open_local_folder_picker(cx);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(tr("Add project")),
                        )
                        .child(
                            div()
                                .id("add-project-close")
                                .role(Role::Button)
                                .aria_label(tr("Close"))
                                .cursor_pointer()
                                .size(px(24.))
                                .rounded_sm()
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.bg(content(0.08)))
                                .child(icon("close", 13.))
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Dismiss))),
                        ),
                )
                .child(
                    div()
                        .id("add-project-tabs")
                        .role(Role::TabList)
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .p(px(3.))
                        .rounded_lg()
                        .bg(content(0.04))
                        .child(self.tab_button(
                            "add-project-tab-github",
                            AddProjectTab::GitHub,
                            "inbox-github",
                            tr("GitHub"),
                            cx,
                        ))
                        .child(self.tab_button(
                            "add-project-tab-url",
                            AddProjectTab::Url,
                            "globe",
                            tr("Clone URL"),
                            cx,
                        ))
                        .child(self.tab_button(
                            "add-project-tab-local",
                            AddProjectTab::Local,
                            "folder",
                            tr("Local folder"),
                            cx,
                        )),
                );

        if let Some(job) = self.active_clone.clone() {
            view = view.child(self.render_active_clone_banner(&job, cx));
        }

        let body = match self.tab {
            AddProjectTab::GitHub => self.render_github_tab(cx),
            AddProjectTab::Url => self.render_url_tab(cx),
            AddProjectTab::Local => self.render_local_tab(cx),
        };
        view = view.child(body);

        if let Some(error) = &self.error {
            view = view.child(
                div()
                    .id("add-project-error")
                    .role(Role::Alert)
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(rgb(0xf87171))
                    .child(error.clone()),
            );
        }

        view
    }
}

fn format_iso_date(iso: &str) -> String {
    let trimmed = iso.trim();
    if trimmed.len() >= 10 {
        trimmed[..10].to_string()
    } else {
        trimmed.to_string()
    }
}

impl Shell {
    pub(crate) fn open_add_project(
        &mut self,
        target: AddProjectTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let restore = self
            .add_project_dialog
            .as_ref()
            .and_then(|o| o.restore.clone())
            .or_else(|| window.focused(cx));
        self.close_menu(cx);
        self.close_preview(cx);

        let prefs = self.workspace.preferences.clone();
        let existing = self.workspace.projects.clone();
        let active_clone = self.active_clone.as_ref().map(|(job, _)| job.clone());
        let dialog_target = target.clone();
        let dialog =
            cx.new(|cx| AddProjectDialog::new(dialog_target, &prefs, existing, active_clone, cx));
        let events = cx.subscribe_in(&dialog, window, {
            let target = target.clone();
            move |this, _, event: &DialogEvent, window, cx| match event {
                DialogEvent::OpenPaths(paths) => {
                    let paths = paths.clone();
                    this.close_add_project(window, cx);
                    this.complete_add_project(target.clone(), paths, window, cx);
                }
                DialogEvent::StartClone { label, options } => {
                    this.start_background_clone(
                        target.clone(),
                        label.clone(),
                        options.clone(),
                        window,
                        cx,
                    );
                }
                DialogEvent::SavePrefs {
                    clone_root,
                    clone_layout,
                    add_project_tab,
                } => {
                    this.workspace.preferences.clone_root = clone_root.clone();
                    this.workspace.preferences.clone_layout = clone_layout.clone();
                    this.workspace.preferences.add_project_tab = add_project_tab.clone();
                    this.apply_preferences(cx);
                    this.persist(cx);
                }
                DialogEvent::CancelClone => {
                    this.cancel_background_clone(cx);
                }
                DialogEvent::Dismiss => {
                    this.close_add_project(window, cx);
                }
            }
        });

        let focus_target =
            match AddProjectTab::from_pref(&self.workspace.preferences.add_project_tab) {
                AddProjectTab::GitHub => dialog.read(cx).gh_search.focus_handle(cx),
                AddProjectTab::Url => dialog.read(cx).url_input.focus_handle(cx),
                AddProjectTab::Local => dialog.focus_handle(cx),
            };
        window.focus(&focus_target, cx);

        self.add_project_dialog = Some(Open {
            dialog,
            restore,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn close_add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = self.add_project_dialog.take() {
            if let Some(restore) = open.restore {
                window.focus(&restore, cx);
            } else {
                self.focus_active(window, cx);
            }
        }
        cx.notify();
    }

    fn start_background_clone(
        &mut self,
        target: AddProjectTarget,
        label: String,
        options: CloneOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_clone.is_some() {
            return;
        }
        let job = cx.new(|cx| CloneJob::start(target, label, options, cx));
        let sub = cx.subscribe_in(
            &job,
            window,
            |this, _, event: &CloneJobEvent, window, cx| {
                this.active_clone = None;
                if let Some(open) = &this.add_project_dialog {
                    open.dialog.update(cx, |d, cx| d.set_active_clone(None, cx));
                }
                match event {
                    CloneJobEvent::Finished { target, path } => {
                        let target = target.clone();
                        let path = path.clone();
                        if this.add_project_dialog.is_some() {
                            this.close_add_project(window, cx);
                        }
                        this.complete_add_project(target, vec![path], window, cx);
                    }
                    CloneJobEvent::Failed { label, message } => {
                        let formatted = tr_fmt(
                            "Failed to clone {repo}: {error}",
                            &[("repo", label), ("error", message)],
                        );
                        if let Some(open) = &this.add_project_dialog {
                            open.dialog.update(cx, |d, cx| d.set_error(formatted, cx));
                        } else {
                            this.error = Some(formatted);
                        }
                    }
                    CloneJobEvent::Cancelled => {}
                }
                cx.notify();
            },
        );
        if let Some(open) = &self.add_project_dialog {
            open.dialog
                .update(cx, |d, cx| d.set_active_clone(Some(job.clone()), cx));
        }
        self.active_clone = Some((job, sub));
        cx.notify();
    }

    pub(super) fn cancel_background_clone(&mut self, cx: &mut Context<Self>) {
        if let Some((job, _)) = &self.active_clone {
            job.update(cx, |job, cx| job.cancel(cx));
        }
    }

    fn complete_add_project(
        &mut self,
        target: AddProjectTarget,
        paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        match target {
            AddProjectTarget::Workspace => {
                for path in &paths {
                    self.workspace.add_project(path);
                }
                if let Some(first) = paths.into_iter().next() {
                    self.select_project(first, window, cx);
                }
            }
            AddProjectTarget::Onboarding => {
                if let Some(setup) = &self.onboarding {
                    setup.view.update(cx, |view, cx| {
                        view.add_picked_folders(paths);
                        cx.notify();
                    });
                }
            }
            AddProjectTarget::Mono(id) => {
                if let Some(monos) = self.monos.clone()
                    && let Some(first) = paths.into_iter().next()
                {
                    monos.update(cx, |m, cx| m.add_project(&id, first, cx));
                }
            }
            AddProjectTarget::Automation => {
                if let Some(automations) = self.automations.clone()
                    && let Some(first) = paths.into_iter().next()
                {
                    automations.update(cx, |a, cx| a.apply_added_project(first, cx));
                }
            }
        }
        self.invalidate_chrome(cx);
        cx.notify();
    }

    pub(super) fn add_project_modal(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.add_project_dialog.as_ref()?;
        let viewport = window.viewport_size();
        let width = 560f32.min(viewport.width.as_f32() - 24.);
        let anchor = Anchor::Point(gpui::point(
            px((viewport.width.as_f32() - width) / 2.),
            px((viewport.height.as_f32() * 0.12).max(16.)),
        ));
        let weak = cx.weak_entity();
        Some(
            div()
                .absolute()
                .size_full()
                .child(crate::modal::scrim("add-project-scrim"))
                .child(
                    popover("add-project-modal", anchor)
                        .modal_surface(self.workspace.boxy_layout())
                        .width(width)
                        .max_height(viewport.height.as_f32() * 0.78)
                        .gap(0.)
                        .padding(0.)
                        .priority(82)
                        .on_dismiss(move |window, cx| {
                            let _ = weak.update(cx, |this, cx| this.close_add_project(window, cx));
                        })
                        .child(open.dialog.clone()),
                )
                .into_any_element(),
        )
    }

    /// Floating status pill shown when a repository clone continues in the background after
    /// the Add Project modal is dismissed.
    pub(super) fn background_clone_pill(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.add_project_dialog.is_some() {
            return None;
        }
        let (job, _) = self.active_clone.as_ref()?;
        let state = job.read(cx);
        let target = state.target.clone();
        let label = state.label.clone();
        let pct_text = state.percent.map(|p| format!(" {p}%")).unwrap_or_default();
        Some(
            div()
                .id("background-clone-pill")
                .debug_selector(|| "background-clone-pill".into())
                .absolute()
                .right_4()
                .bottom_4()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(content(0.14))
                .bg(shell_fill())
                .shadow_md()
                .flex()
                .items_center()
                .gap_3()
                .text_size(px(12.))
                .text_color(content(0.9))
                .child(icon("loader", 13.).text_color(rgb(0x4da3f5)))
                .child(div().child(tr_fmt(
                    "Cloning {repo}…{pct}",
                    &[("repo", &label), ("pct", &pct_text)],
                )))
                .child(
                    div()
                        .id("background-clone-show")
                        .role(Role::Button)
                        .cursor_pointer()
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .text_size(px(11.))
                        .hover(|s| s.bg(content(0.1)))
                        .child(tr("Show"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_add_project(target.clone(), window, cx);
                        })),
                )
                .child(
                    div()
                        .id("background-clone-cancel")
                        .role(Role::Button)
                        .cursor_pointer()
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .text_size(px(11.))
                        .text_color(rgb(0xf87171))
                        .hover(|s| s.bg(content(0.1)))
                        .child(tr("Cancel"))
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_background_clone(cx))),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn add_project_modal_opens_switches_tabs_and_dismisses_on_escape(
        cx: &mut gpui::TestAppContext,
    ) {
        let (window, _, _) = crate::shell::tests::window(cx);
        let previous = window
            .update(cx, |shell, window, cx| {
                let prev = shell.workspace.project.clone();
                shell.open_project(window, cx);
                assert!(shell.add_project_dialog.is_some());
                prev
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(visual.debug_bounds("add-project-dialog").is_some());

        // Switch to URL tab and verify preference persistence.
        let url_tab = visual.debug_bounds("add-project-tab-url").unwrap().center();
        visual.simulate_click(url_tab, gpui::Modifiers::default());
        visual.run_until_parked();
        assert!(visual.debug_bounds("add-project-url-panel").is_some());
        window
            .update(visual, |shell, _, _| {
                assert_eq!(shell.workspace.preferences.add_project_tab, "url");
            })
            .unwrap();

        // Switch layout to nested and verify preference persistence.
        let nested = visual
            .debug_bounds("add-project-layout-nested")
            .unwrap()
            .center();
        visual.simulate_click(nested, gpui::Modifiers::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert_eq!(shell.workspace.preferences.clone_layout, "host-owner-repo");
            })
            .unwrap();

        // Switch to Local tab.
        let local_tab = visual
            .debug_bounds("add-project-tab-local")
            .unwrap()
            .center();
        visual.simulate_click(local_tab, gpui::Modifiers::default());
        visual.run_until_parked();
        assert!(visual.debug_bounds("add-project-local-panel").is_some());
        window
            .update(visual, |shell, _, _| {
                assert_eq!(shell.workspace.preferences.add_project_tab, "local");
            })
            .unwrap();

        // Escape closes modal without switching projects.
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert!(shell.add_project_dialog.is_none());
                assert_eq!(shell.workspace.project, previous);
            })
            .unwrap();
    }

    #[gpui::test]
    fn url_tab_shows_live_parsed_preview_and_destination(cx: &mut gpui::TestAppContext) {
        let (window, _, _) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, window, cx| {
                shell.workspace.preferences.add_project_tab = "url".into();
                shell.open_project(window, cx);
                let dialog = shell.add_project_dialog.as_ref().unwrap().dialog.clone();
                dialog.update(cx, |d, cx| {
                    d.url_input.update(cx, |input, cx| {
                        input.set_text("gh repo clone ChenRuoT/natsu".into(), cx);
                    });
                });
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(visual.debug_bounds("add-project-url-preview").is_some());
    }

    #[gpui::test]
    fn github_degraded_states_offer_fallback_to_url_tab(cx: &mut gpui::TestAppContext) {
        let (window, _, _) = crate::shell::tests::window(cx);
        window
            .update(cx, |shell, window, cx| {
                shell.workspace.preferences.add_project_tab = "github".into();
                shell.open_project(window, cx);
                let dialog = shell.add_project_dialog.as_ref().unwrap().dialog.clone();
                dialog.update(cx, |d, cx| {
                    d.gh_version += 1;
                    d.gh_loading = false;
                    d.gh_status = Some(GhStatus::NotAuthenticated {
                        detail: "not logged in".into(),
                    });
                    cx.notify();
                });
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(
            visual
                .debug_bounds("add-project-gh-not-authenticated")
                .is_some()
        );
        let fallback = visual
            .debug_bounds("add-project-fallback-url")
            .unwrap()
            .center();
        visual.simulate_click(fallback, gpui::Modifiers::default());
        visual.run_until_parked();
        assert!(visual.debug_bounds("add-project-url-panel").is_some());
    }
}
