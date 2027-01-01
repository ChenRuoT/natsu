//! FirstLaunch.tsx: the setup shown once per database, over the hydrangea
//! garden. Three steps: appearance, local agents, and the projects to open
//! (with the session import the desktop app offers).
mod field;
mod garden;
#[cfg(test)]
mod tests;

pub(crate) use garden::HydrangeaGarden;

use crate::runtime::{Database, locked};
use crate::settings::Preferences;
use crate::settings::widgets::{primary_button, secondary_button};
use crate::theme::*;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    IntoElement, PathPromptOptions, Render, Role, ScrollHandle, SharedString, Task, Window, div,
    prelude::*, px, rgb,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::onboarding::{
    DiscoveredProject, HistoryHomes, ImportReport, MAX_PROJECTS, looks_like_project, project_key,
    project_name,
};
use natsu_core::provider::Kind;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What the setup asks of the app.
pub(crate) enum OnboardingEvent {
    /// A preference changed; apply and save it now, as the desktop app does.
    Preferences(Box<Preferences>),
    /// Setup is over. Open these folders, in order; empty for none.
    Done(Vec<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Appearance,
    Agents,
    Projects,
}

impl Step {
    const ALL: [Step; 3] = [Step::Appearance, Step::Agents, Step::Projects];

    fn index(self) -> usize {
        self as usize
    }
    fn icon(self) -> &'static str {
        match self {
            Step::Appearance => "palette",
            Step::Agents => "terminal",
            Step::Projects => "folder-open",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Step::Appearance => tr("Appearance"),
            Step::Agents => tr("Agents"),
            Step::Projects => tr("Projects"),
        }
    }
    fn title(self) -> &'static str {
        match self {
            Step::Appearance => tr("Make it yours"),
            Step::Agents => tr("Connect local agents"),
            Step::Projects => tr("Bring your projects"),
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Step::Appearance => {
                tr("Choose your language, font, and colors. Changes appear as you make them.")
            }
            Step::Agents => tr("Choose which installed command-line agents to show in Natsu."),
            Step::Projects => tr(
                "Choose folders to open. Natsu can recover saved Natsu conversations and import local Codex and Claude Code history for the selected folders.",
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scan {
    Idle,
    Scanning,
    Done,
    Error,
}

/// The installed agents, and whether each one names its signed-in account.
type AgentProbe = Arc<dyn Fn() -> Vec<(Kind, bool)> + Send + Sync>;

pub(crate) struct Onboarding {
    store: Database,
    prefs: Preferences,
    pub(crate) step: Step,
    garden: Entity<HydrangeaGarden>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    pub(crate) agent_state: Scan,
    pub(crate) agents: Vec<Kind>,
    /// Agents known to be signed in. Only some CLIs tell; an agent that is not
    /// here may be signed in too, so it is never called signed out.
    signed_in: HashSet<Kind>,
    agent_choices: HashMap<Kind, bool>,
    pub(crate) project_state: Scan,
    discovered: Vec<DiscoveredProject>,
    pub(crate) chosen: Vec<String>,
    browsed: Vec<String>,
    folder_error: bool,
    picking: bool,
    importing: bool,
    import_error: bool,
    import_result: Option<ImportReport>,
    known_unreadable: HashSet<PathBuf>,
    show_import_files: bool,
    homes: Option<HistoryHomes>,
    probe: AgentProbe,
    _work: Option<Task<()>>,
}

impl EventEmitter<OnboardingEvent> for Onboarding {}

impl Focusable for Onboarding {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The installed agents, in the picker's order.
fn installed_agents() -> Vec<(Kind, bool)> {
    let account = natsu_core::accounts::Profile::default();
    Kind::ALL
        .into_iter()
        .filter(|kind| natsu_core::provider::resolve(*kind).is_some())
        .map(|kind| (kind, account.identity(kind).is_some()))
        .collect()
}

/// A folder as projects record it: forward slashes, no verbatim prefix.
fn chosen_path(path: &Path) -> String {
    natsu_core::onboarding::local_project(&path.to_string_lossy()).unwrap_or_else(|| {
        let text = natsu_core::instance::strip_verbatim(&path.to_string_lossy());
        let text = if cfg!(windows) {
            text.replace('\\', "/")
        } else {
            text
        };
        let trimmed = text.trim_end_matches('/');
        if trimmed.is_empty() {
            "/".into()
        } else {
            trimmed.into()
        }
    })
}

impl Onboarding {
    pub(crate) fn new(store: Database, prefs: Preferences, cx: &mut Context<Self>) -> Self {
        // A sign-in started from the Agents step shows there once it is done.
        if let Some(accounts) = crate::accounts::get(cx) {
            cx.subscribe(&accounts, |this, _, event, cx| {
                if matches!(event, crate::accounts::AccountEvent::Authenticated(..))
                    && this.agent_state == Scan::Done
                {
                    this.scan_agents(cx);
                }
            })
            .detach();
        }
        let installs = crate::agent_install::events(cx);
        cx.subscribe(
            &installs,
            |this, _, _: &crate::agent_install::Installed, cx| this.scan_agents(cx),
        )
        .detach();
        Self {
            store,
            prefs,
            step: Step::Appearance,
            garden: cx.new(HydrangeaGarden::new),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            agent_state: Scan::Idle,
            agents: Vec::new(),
            signed_in: HashSet::new(),
            agent_choices: HashMap::new(),
            project_state: Scan::Idle,
            discovered: Vec::new(),
            chosen: Vec::new(),
            browsed: Vec::new(),
            folder_error: false,
            picking: false,
            importing: false,
            import_error: false,
            import_result: None,
            known_unreadable: HashSet::new(),
            show_import_files: false,
            homes: None,
            probe: Arc::new(installed_agents),
            _work: None,
        }
    }

    /// Tests read fixtures instead of this machine's agents and history.
    #[cfg(test)]
    pub(crate) fn with_sources(mut self, agents: Vec<Kind>, homes: HistoryHomes) -> Self {
        self.probe = Arc::new(move || {
            // Codex stands for a CLI that names its account.
            let known = |kind| (kind, kind == Kind::Codex);
            agents.iter().copied().map(known).collect()
        });
        self.homes = Some(homes);
        self
    }

    #[cfg(test)]
    pub(crate) fn garden(&self) -> &Entity<HydrangeaGarden> {
        &self.garden
    }

    /// The window's latest preferences, after the shell applied a change.
    pub(crate) fn set_preferences(&mut self, prefs: &Preferences, cx: &mut Context<Self>) {
        if &self.prefs != prefs {
            self.prefs = prefs.clone();
            cx.notify();
        }
    }

    pub(crate) fn change(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Preferences)) {
        edit(&mut self.prefs);
        cx.emit(OnboardingEvent::Preferences(Box::new(self.prefs.clone())));
        cx.notify();
    }

    fn busy(&self) -> bool {
        self.importing || self.picking
    }

    fn can_retry_import(&self) -> bool {
        self.import_error
            || self
                .import_result
                .as_ref()
                .is_some_and(ImportReport::can_retry)
    }

    fn acknowledged_import_issue(&self) -> bool {
        self.import_error
            || self
                .import_result
                .as_ref()
                .is_some_and(|result| result.not_imported() > 0)
    }

    fn reset_import_state(&mut self) {
        self.import_result = None;
        self.import_error = false;
        self.known_unreadable.clear();
        self.show_import_files = false;
    }

    fn visible(&self, kind: Kind) -> bool {
        self.agent_choices
            .get(&kind)
            .copied()
            .unwrap_or_else(|| !self.prefs.hidden_providers.iter().any(|id| id == kind.id()))
    }

    /// Discovered projects, then folders picked here, without repeats.
    pub(crate) fn projects(&self) -> Vec<DiscoveredProject> {
        let mut projects: Vec<DiscoveredProject> = Vec::new();
        for project in self
            .discovered
            .iter()
            .cloned()
            .chain(self.browsed.iter().cloned().map(DiscoveredProject::chosen))
        {
            if !projects
                .iter()
                .any(|known| project_key(&known.path) == project_key(&project.path))
            {
                projects.push(project);
            }
        }
        projects
    }

    fn is_chosen(&self, path: &str) -> bool {
        self.chosen
            .iter()
            .any(|chosen| project_key(chosen) == project_key(path))
    }

    pub(crate) fn scan_agents(&mut self, cx: &mut Context<Self>) {
        self.agent_state = Scan::Scanning;
        let probe = self.probe.clone();
        let work = cx.background_executor().spawn(async move { probe() });
        self._work = Some(cx.spawn(async move |this, cx| {
            let agents = work.await;
            let _ = this.update(cx, |this, cx| {
                this.signed_in = agents.iter().filter(|a| a.1).map(|a| a.0).collect();
                this.agents = agents.into_iter().map(|a| a.0).collect();
                this.agent_state = Scan::Done;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn database(&self) -> Option<PathBuf> {
        locked(&self.store)
            .ok()
            .filter(|store| store.uses_natsu_schema())
            .map(|store| store.database_path().to_path_buf())
            .filter(|path| path != Path::new(":memory:"))
    }

    pub(crate) fn scan_projects(&mut self, cx: &mut Context<Self>) {
        self.project_state = Scan::Scanning;
        let database = self.database();
        let homes = self.homes.clone();
        let work = cx.background_executor().spawn(async move {
            let homes = homes.unwrap_or_else(HistoryHomes::local);
            natsu_core::onboarding::discover_projects(database.as_deref(), &homes)
        });
        self._work = Some(cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                match found {
                    Ok(found) => {
                        this.discovered = found
                            .into_iter()
                            .filter(|project| looks_like_project(&project.path))
                            .collect();
                        this.project_state = Scan::Done;
                    }
                    Err(error) => {
                        eprintln!("Cannot look for past projects: {error}");
                        this.project_state = Scan::Error;
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn choose_folders(&mut self, cx: &mut Context<Self>) {
        self.folder_error = false;
        self.picking = true;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(tr("Choose folders…").into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = picker.await;
            let _ = this.update(cx, |this, cx| {
                this.picking = false;
                match picked {
                    Ok(Ok(Some(paths))) => {
                        let paths: Vec<String> = paths
                            .iter()
                            .map(|path| chosen_path(path))
                            .filter(|path| looks_like_project(path))
                            .collect();
                        this.add_folders(paths);
                    }
                    Ok(Ok(None)) => {}
                    _ => this.folder_error = true,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn add_folders(&mut self, paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        for path in &paths {
            if !self.is_chosen(path) && self.chosen.len() < MAX_PROJECTS {
                self.chosen.push(path.clone());
            }
        }
        self.browsed.extend(paths);
        self.reset_import_state();
    }

    pub(crate) fn toggle_project(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.is_chosen(path) {
            self.chosen
                .retain(|chosen| project_key(chosen) != project_key(path));
        } else if self.chosen.len() < MAX_PROJECTS {
            self.chosen.push(path.to_owned());
        }
        self.reset_import_state();
        cx.notify();
    }

    /// The chosen folders as discovery spelled them.
    fn selected_paths(&self) -> Vec<String> {
        let projects = self.projects();
        self.chosen
            .iter()
            .map(|chosen| {
                projects
                    .iter()
                    .find(|project| project_key(&project.path) == project_key(chosen))
                    .map_or_else(|| chosen.clone(), |project| project.path.clone())
            })
            .collect()
    }

    fn done(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        cx.emit(OnboardingEvent::Done(paths));
    }

    fn restore_projects(&mut self, cx: &mut Context<Self>) {
        if self.chosen.is_empty() {
            self.done(Vec::new(), cx);
            return;
        }
        self.importing = true;
        self.import_error = false;
        let paths = self.selected_paths();
        let database = self.database();
        let homes = self.homes.clone();
        let import_paths = paths.clone();
        let known_unreadable = self.known_unreadable.clone();
        let work = cx.background_executor().spawn(async move {
            let database = database.ok_or("This database cannot import conversations")?;
            let homes = homes.unwrap_or_else(HistoryHomes::local);
            natsu_core::onboarding::import_sessions_skipping(
                &database,
                &import_paths,
                &homes,
                &known_unreadable,
            )
        });
        self._work = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.importing = false;
                match result {
                    Ok(result) => {
                        this.known_unreadable
                            .extend(result.unreadable_files.iter().cloned());
                        if result.not_imported() > 0 {
                            this.import_result = Some(result);
                        } else {
                            this.done(paths, cx);
                        }
                    }
                    Err(error) => {
                        eprintln!("Conversation import did not complete: {error}");
                        this.import_error = true;
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn continue_setup(&mut self, cx: &mut Context<Self>) {
        match self.step {
            Step::Appearance => {
                if self.agent_state == Scan::Idle {
                    self.scan_agents(cx);
                }
                self.go(Step::Agents, cx);
            }
            Step::Agents => {
                if self.agent_state == Scan::Done {
                    let choices: Vec<(Kind, bool)> = self
                        .agents
                        .iter()
                        .map(|kind| (*kind, self.visible(*kind)))
                        .collect();
                    let changed = choices.iter().any(|(kind, visible)| {
                        *visible == self.prefs.hidden_providers.iter().any(|id| id == kind.id())
                    });
                    if changed {
                        self.change(cx, |prefs| {
                            for (kind, visible) in choices {
                                prefs.hidden_providers.retain(|id| id != kind.id());
                                if !visible {
                                    prefs.hidden_providers.push(kind.id().into());
                                }
                            }
                        });
                    }
                }
                if self.project_state == Scan::Idle {
                    self.scan_projects(cx);
                }
                self.go(Step::Projects, cx);
            }
            Step::Projects if self.acknowledged_import_issue() => {
                let paths = self.selected_paths();
                self.done(paths, cx);
            }
            Step::Projects => self.restore_projects(cx),
        }
    }

    pub(crate) fn skip(&mut self, cx: &mut Context<Self>) {
        if !self.busy() {
            self.done(Vec::new(), cx);
        }
    }

    fn go(&mut self, step: Step, cx: &mut Context<Self>) {
        self.step = step;
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.notify();
    }

    fn primary_label(&self) -> &'static str {
        if self.step != Step::Projects {
            tr("Continue")
        } else if self.importing {
            tr("Restoring conversations…")
        } else if self.can_retry_import() {
            tr("Open folders")
        } else if self.acknowledged_import_issue() {
            tr("Continue")
        } else if !self.chosen.is_empty() {
            tr("Import and open")
        } else {
            tr("Open Natsu")
        }
    }
}

const IMPORT_PARENT_MAX_CHARS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ImportFileDisplay {
    pub(crate) name: String,
    pub(crate) parent: Option<String>,
    pub(crate) full: String,
}

/// Split a Windows or POSIX file path into its trailing filename and an
/// optionally middle-truncated parent directory string, preserving UTF-8
/// character boundaries.
pub(crate) fn format_import_file_path(path: &Path) -> ImportFileDisplay {
    let full = path.to_string_lossy().into_owned();
    format_import_file_str(&full, IMPORT_PARENT_MAX_CHARS)
}

pub(crate) fn format_import_file_str(full: &str, max_parent_chars: usize) -> ImportFileDisplay {
    let trimmed = full.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return ImportFileDisplay {
            name: full.to_owned(),
            parent: None,
            full: full.to_owned(),
        };
    }
    match trimmed.rfind(['/', '\\']) {
        Some(sep_idx) => {
            let name = trimmed[sep_idx + 1..].to_owned();
            let raw_parent = &full[..sep_idx];
            let sep = &full[sep_idx..sep_idx + 1];
            // Keep root separators like "/" or "C:\" intact when the parent is only the root.
            let parent = if raw_parent.is_empty()
                || (raw_parent.len() == 2
                    && raw_parent.as_bytes()[0].is_ascii_alphabetic()
                    && raw_parent.as_bytes()[1] == b':')
            {
                format!("{raw_parent}{sep}")
            } else {
                raw_parent.to_owned()
            };
            ImportFileDisplay {
                name,
                parent: Some(middle_truncate_chars(&parent, max_parent_chars)),
                full: full.to_owned(),
            }
        }
        None => ImportFileDisplay {
            name: trimmed.to_owned(),
            parent: None,
            full: full.to_owned(),
        },
    }
}

/// Truncate `text` in the middle to at most `max_chars` Unicode scalar values,
/// inserting `…` between the preserved start and end.
pub(crate) fn middle_truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let keep = max_chars - 1;
    let head_len = keep / 2;
    let tail_len = keep - head_len;
    let head: String = text.chars().take(head_len).collect();
    let tail: String = text.chars().skip(count - tail_len).collect();
    format!("{head}…{tail}")
}

struct PathTooltip(SharedString);

impl Render for PathTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(520.))
            .px_2()
            .py_1()
            .rounded_md()
            .bg(pane_fill())
            .border_1()
            .border_color(content(0.15))
            .text_size(px(11.))
            .line_height(px(15.))
            .text_color(content(1.))
            .child(self.0.clone())
    }
}

/// A rounded group of rows, as `.first-launch-settings` / `-list`.
fn list(id: &'static str, rows: Vec<AnyElement>) -> AnyElement {
    div()
        .id(id)
        .mb(px(12.))
        .overflow_hidden()
        .rounded(px(9.))
        .border_1()
        .border_color(content(0.1))
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            div()
                .min_h(px(41.))
                .px(px(11.))
                .py(px(5.))
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .text_size(px(12.))
                .when(index > 0, |d| d.border_t_1().border_color(content(0.1)))
                .child(row)
        }))
        .into_any_element()
}

fn status(id: &'static str, text: impl Into<SharedString>, alert: bool) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(if alert { Role::Alert } else { Role::Status })
        .mb(px(12.))
        .px(px(10.))
        .py(px(8.))
        .rounded(px(7.))
        .border_1()
        .border_color(content(0.1))
        .text_size(px(12.))
        .line_height(px(18.))
        .child(text.into())
        .into_any_element()
}

fn toggled(on: bool) -> gpui::Toggled {
    if on {
        gpui::Toggled::True
    } else {
        gpui::Toggled::False
    }
}

fn checkbox(checked: bool, disabled: bool) -> AnyElement {
    let accent = picked_accent();
    div()
        .size(px(14.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .border_1()
        .map(|d| {
            if checked {
                d.border_color(accent).bg(accent)
            } else {
                d.border_color(content(0.35))
            }
        })
        .when(disabled, |d| d.opacity(0.5))
        .when(checked, |d| {
            d.child(icon("check", 10.).text_color(if is_light() { white(1.) } else { black(1.) }))
        })
        .into_any_element()
}

impl Onboarding {
    fn segmented(
        &self,
        id: &'static str,
        label: &'static str,
        value: &str,
        options: &[(&'static str, &str)],
        cx: &mut Context<Self>,
        change: impl Fn(&mut Preferences, &'static str) + Clone + 'static,
    ) -> AnyElement {
        div()
            .id(SharedString::from(format!("first-launch-{id}")))
            .role(Role::RadioGroup)
            .aria_label(label)
            .flex()
            .flex_shrink_0()
            .gap(px(2.))
            .rounded_md()
            .border_1()
            .border_color(content(0.1))
            .p(px(2.))
            .children(options.iter().map(|&(option, text)| {
                let selected = value == option;
                let change = change.clone();
                crate::focus_nav::focusable_row(SharedString::from(format!(
                    "first-launch-{id}-{option}"
                )))
                .debug_selector(move || format!("first-launch-{id}-{option}"))
                .role(Role::RadioButton)
                .aria_label(text.to_owned())
                .aria_selected(selected)
                .whitespace_nowrap()
                .rounded(px(5.))
                .px(px(9.))
                .py(px(3.))
                .cursor_pointer()
                .map(|d| {
                    if selected {
                        d.bg(content(0.1)).text_color(content(1.))
                    } else {
                        d.text_color(content(0.55))
                            .hover(|s| s.text_color(content(1.)))
                    }
                })
                .child(text.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let change = change.clone();
                    this.change(cx, move |prefs| change(prefs, option));
                }))
            }))
            .into_any_element()
    }

    fn setting(label: &'static str, control: AnyElement) -> AnyElement {
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(div().min_w_0().child(label))
            .child(control)
            .into_any_element()
    }

    fn scale_stepper(&self, cx: &mut Context<Self>) -> AnyElement {
        let percents = crate::settings::UI_SCALE_PERCENTS;
        let current = self.prefs.ui_scale;
        let index = percents
            .iter()
            .position(|percent| *percent >= current)
            .unwrap_or(percents.len() - 1);
        let step = |id: &'static str, label: &'static str, glyph: &'static str, to: Option<u32>| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::Button)
                .aria_label(label)
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .text_color(content(0.7))
                .map(|d| match to {
                    Some(_) => d.cursor_pointer().hover(|s| s.bg(content(0.08))),
                    None => d.opacity(0.35),
                })
                .child(glyph)
                .when_some(to, |d, to| {
                    d.tab_index(0)
                        .focus_visible(crate::theme::focus_ring)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.change(cx, |prefs| prefs.ui_scale = to)
                        }))
                })
        };
        div()
            .flex()
            .items_center()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(content(0.1))
            .p(px(2.))
            .child(step(
                "first-launch-scale-down",
                tr("Smaller"),
                "−",
                index.checked_sub(1).map(|ix| percents[ix]),
            ))
            .child(
                div()
                    .min_w(px(44.))
                    .flex()
                    .justify_center()
                    .child(format!("{current}%")),
            )
            .child(step(
                "first-launch-scale-up",
                tr("Larger"),
                "+",
                percents.get(index + 1).copied(),
            ))
            .into_any_element()
    }

    fn accent_swatches(&self, cx: &mut Context<Self>) -> AnyElement {
        let value = self.prefs.accent_color.clone();
        let parse = |hex: &str| u32::from_str_radix(hex.trim_start_matches('#'), 16).ok();
        let swatches: Vec<(gpui::Hsla, &'static str, Option<String>)> =
            std::iter::once((content(1.), tr("Default"), None))
                .chain(crate::settings::ACCENTS.iter().map(|&(color, label)| {
                    (rgb(color).into(), tr(label), Some(format!("#{color:06x}")))
                }))
                .collect();
        div()
            .id("first-launch-accent")
            .role(Role::RadioGroup)
            .aria_label(tr("Accent color"))
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(px(1.))
            .children(
                swatches
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (color, label, hex))| {
                        let selected = match (&hex, &value) {
                            (None, None) => true,
                            (Some(hex), Some(value)) => parse(hex) == parse(value),
                            _ => false,
                        };
                        div()
                            .id(("first-launch-accent", ix))
                            .debug_selector(move || format!("first-launch-accent-{ix}"))
                            .role(Role::RadioButton)
                            .aria_label(label)
                            .aria_selected(selected)
                            .w(px(21.))
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(
                                div()
                                    .size(px(13.))
                                    .rounded_full()
                                    .bg(color)
                                    .when(selected, |d| d.border_2().border_color(content(0.85))),
                            )
                            .tab_index(0)
                            .focus_visible(crate::theme::focus_ring)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let hex = hex.clone();
                                this.change(cx, |prefs| prefs.accent_color = hex);
                            }))
                    }),
            )
            .into_any_element()
    }

    fn appearance_step(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = &self.prefs;
        let fonts = Preferences::UI_FONTS.map(|(value, label)| (value, tr(label)));
        let rows = vec![
            Self::setting(
                tr("Language"),
                self.segmented(
                    "language",
                    tr("Language"),
                    &p.language,
                    // Language names stay in their own language so they can always be found.
                    &[
                        ("system", tr("System")),
                        ("en", "English"),
                        ("zh-CN", "简体中文"),
                    ],
                    cx,
                    |prefs, value| prefs.language = value.into(),
                ),
            ),
            Self::setting(
                tr("Interface font"),
                self.segmented(
                    "font",
                    tr("Interface font"),
                    p.ui_font(),
                    &fonts,
                    cx,
                    |prefs, value| prefs.ui_font = value.into(),
                ),
            ),
            Self::setting(tr("Interface scale"), self.scale_stepper(cx)),
            Self::setting(
                tr("Color mode"),
                self.segmented(
                    "theme",
                    tr("Color mode"),
                    &p.theme,
                    &[
                        ("system", tr("System")),
                        ("light", tr("Light")),
                        ("dark", tr("Dark")),
                    ],
                    cx,
                    |prefs, value| prefs.theme = value.into(),
                ),
            ),
            Self::setting(tr("Accent color"), self.accent_swatches(cx)),
        ];
        vec![list("first-launch-settings", rows)]
    }

    fn agents_step(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut body = Vec::new();
        match self.agent_state {
            Scan::Scanning => body.push(status(
                "first-launch-agents-scanning",
                tr("Looking for local agents…"),
                false,
            )),
            Scan::Error => body.push(status(
                "first-launch-agents-error",
                tr("Could not check for local agents."),
                true,
            )),
            Scan::Done if self.agents.is_empty() => body.push(status(
                "first-launch-no-agents",
                tr(
                    "No supported local agents were found. Install one below and check again, or set it up later in Settings → Providers.",
                ),
                false,
            )),
            Scan::Done if self.agents.len() == 1 => body.push(status(
                "first-launch-one-agent",
                tr("One agent is enough to start. You can add others now, or later in Settings → Providers."),
                false,
            )),
            _ => {}
        }
        if !self.agents.is_empty() {
            let rows = self
                .agents
                .iter()
                .map(|&kind| {
                    let checked = self.visible(kind);
                    let signed_in = self.signed_in.contains(&kind);
                    let signs_in = !signed_in
                        && natsu_core::accounts::login_arguments(
                            kind,
                            natsu_core::accounts::AuthAction::SignIn,
                        )
                        .is_some();
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "first-launch-agent-{}",
                                    kind.id()
                                )))
                                .debug_selector(move || format!("first-launch-agent-{}", kind.id()))
                                .role(Role::CheckBox)
                                .aria_label(kind.label())
                                .aria_toggled(toggled(checked))
                                .flex_1()
                                .min_w_0()
                                .py(px(4.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .cursor_pointer()
                                .child(checkbox(checked, false))
                                .child(provider_icon(kind.id(), 16.))
                                .child(kind.label())
                                .tab_index(0)
                                .focus_visible(crate::theme::focus_ring)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let visible = this.visible(kind);
                                    this.agent_choices.insert(kind, !visible);
                                    cx.notify();
                                })),
                        )
                        .when(signed_in, |d| {
                            d.child(
                                div()
                                    .debug_selector(move || {
                                        format!("first-launch-signed-in-{}", kind.id())
                                    })
                                    .flex_shrink_0()
                                    .text_color(content(0.5))
                                    .child(tr("Signed in")),
                            )
                        })
                        .when(signs_in, |d| {
                            d.child(
                                secondary_button(
                                    SharedString::from(format!(
                                        "first-launch-sign-in-{}",
                                        kind.id()
                                    )),
                                    tr("Sign in…"),
                                    false,
                                    false,
                                )
                                .border_0()
                                .child(tr("Sign in…"))
                                .on_click(cx.listener(
                                    move |_, _, _, cx| {
                                        if let Some(center) = crate::accounts::get(cx) {
                                            center.update(cx, |center, cx| {
                                                center.begin_auth(
                                                    kind,
                                                    natsu_core::accounts::DEFAULT,
                                                    natsu_core::accounts::AuthAction::SignIn,
                                                    None,
                                                    cx,
                                                )
                                            });
                                        }
                                    },
                                )),
                            )
                        })
                        .into_any_element()
                })
                .collect();
            body.push(list("first-launch-agents", rows));
        }
        if self.agent_state == Scan::Done {
            let rows: Vec<AnyElement> = Kind::ALL
                .into_iter()
                .filter(|kind| kind.install().is_some() && !self.agents.contains(kind))
                .map(|kind| {
                    div()
                        .debug_selector(move || format!("first-launch-missing-{}", kind.id()))
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(provider_icon(kind.id(), 16.))
                        .child(
                            div().flex_1().min_w_0().child(kind.label()).child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(content(0.45))
                                    .child(crate::agent_install::description(kind)),
                            ),
                        )
                        .children(crate::agent_install::actions(kind, "first-launch"))
                        .into_any_element()
                })
                .collect();
            if !rows.is_empty() {
                body.push(
                    div()
                        .mb(px(6.))
                        .text_size(px(12.))
                        .text_color(content(0.6))
                        .child(tr("Not installed"))
                        .into_any_element(),
                );
                body.push(list("first-launch-missing-agents", rows));
            }
        }
        let scanning = self.agent_state == Scan::Scanning;
        body.push(
            secondary_button(
                "first-launch-check-agents",
                tr("Check again"),
                false,
                scanning,
            )
            .child(icon("refresh-cw", 14.).text_color(content(0.7)))
            .child(tr("Check again"))
            .when(!scanning, |d| {
                d.on_click(cx.listener(|this, _, _, cx| this.scan_agents(cx)))
            })
            .into_any_element(),
        );
        body
    }

    fn projects_step(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut body = Vec::new();
        let projects = self.projects();
        match self.project_state {
            Scan::Scanning => body.push(status(
                "first-launch-projects-scanning",
                tr("Looking for projects in local conversation history…"),
                false,
            )),
            Scan::Error => body.push(status(
                "first-launch-projects-error",
                tr("Could not look for past projects. You can still add folders."),
                true,
            )),
            Scan::Done if projects.is_empty() => body.push(status(
                "first-launch-no-projects",
                tr(
                    "No projects were found in local conversation history. You can add a folder below.",
                ),
                false,
            )),
            _ => {}
        }
        let busy = self.busy();
        let full = self.chosen.len() >= MAX_PROJECTS;
        if !projects.is_empty() {
            let rows =
                projects
                    .iter()
                    .enumerate()
                    .map(|(ix, project)| {
                        let checked = self.is_chosen(&project.path);
                        let disabled = busy || (!checked && full);
                        let path = project.path.clone();
                        let counts: Vec<String> = [
                            ("Natsu", project.natsu_sessions),
                            ("Codex", project.codex_sessions),
                            ("Claude Code", project.claude_sessions),
                        ]
                        .into_iter()
                        .filter(|(_, count)| *count > 0)
                        .map(|(provider, count)| {
                            tr_fmt(
                                "{provider} · {count}",
                                &[("provider", &provider), ("count", &count)],
                            )
                        })
                        .collect();
                        div()
                            .id(("first-launch-project", ix))
                            .debug_selector(move || format!("first-launch-project-{ix}"))
                            .role(Role::CheckBox)
                            .aria_label(project_name(&project.path))
                            .aria_toggled(toggled(checked))
                            .w_full()
                            .min_w_0()
                            .py(px(4.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .when(!disabled, |d| d.cursor_pointer())
                            .child(checkbox(checked, disabled))
                            .child(icon("folder-open", 16.).text_color(content(0.7)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(project_name(&project.path))
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(content(0.6))
                                            .truncate()
                                            .child(project.path.clone()),
                                    )
                                    .when(!counts.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .gap(px(4.))
                                                .text_size(px(10.))
                                                .text_color(content(0.7))
                                                .children(counts),
                                        )
                                    }),
                            )
                            .when(!disabled, |d| {
                                d.tab_index(0)
                                    .focus_visible(crate::theme::focus_ring)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_project(&path, cx)
                                    }))
                            })
                            .into_any_element()
                    })
                    .collect();
            body.push(list("first-launch-projects", rows));
        }
        if full {
            body.push(status(
                "first-launch-project-limit",
                tr_fmt(
                    "Choose up to {count} projects to open in one setup.",
                    &[("count", &MAX_PROJECTS)],
                ),
                false,
            ));
        }
        if self.folder_error {
            body.push(status(
                "first-launch-folder-error",
                tr("Could not open the folder picker."),
                true,
            ));
        }
        if self.import_error {
            body.push(status(
                "first-launch-import-error",
                tr(
                    "Conversation import did not complete. Try again or open your folders with the history currently available.",
                ),
                true,
            ));
        }
        if let Some(result) = self
            .import_result
            .as_ref()
            .filter(|result| result.not_imported() > 0)
        {
            let imported_part = if result.existing > 0 {
                tr_fmt(
                    "Imported {imported} ({existing} already in Natsu).",
                    &[
                        ("imported", &result.imported),
                        ("existing", &result.existing),
                    ],
                )
            } else {
                tr_fmt("Imported {imported}.", &[("imported", &result.imported)])
            };
            let mut reasons = Vec::new();
            if result.unreadable > 0 {
                reasons.push(tr_fmt(
                    "{count} in a format Natsu cannot read",
                    &[("count", &result.unreadable)],
                ));
            }
            if result.too_large > 0 {
                reasons.push(tr_fmt(
                    "{count} larger than 16 MB",
                    &[("count", &result.too_large)],
                ));
            }
            if result.not_reached > 0 {
                reasons.push(tr_fmt(
                    "{count} not reached yet",
                    &[("count", &result.not_reached)],
                ));
            }
            let summary = tr_fmt(
                "{summary} Not imported: {reasons}.",
                &[
                    ("summary", &imported_part),
                    ("reasons", &reasons.join(tr(", "))),
                ],
            );
            let toggle_label = if self.show_import_files {
                tr("Hide files")
            } else {
                tr("Show files")
            };
            let mut details = div()
                .id("first-launch-import-summary")
                .debug_selector(|| "first-launch-import-summary".into())
                .role(Role::Status)
                .mb(px(12.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(7.))
                .border_1()
                .border_color(content(0.1))
                .flex()
                .flex_col()
                .gap(px(6.))
                .text_size(px(12.))
                .line_height(px(18.))
                .child(summary)
                .child(
                    div()
                        .id("first-launch-import-files-toggle")
                        .debug_selector(|| "first-launch-import-files-toggle".into())
                        .role(Role::Button)
                        .aria_label(toggle_label)
                        .self_start()
                        .text_size(px(11.))
                        .text_color(content(0.75))
                        .underline()
                        .cursor_pointer()
                        .child(toggle_label)
                        .tab_index(0)
                        .focus_visible(crate::theme::focus_ring)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_import_files = !this.show_import_files;
                            cx.notify();
                        })),
                );
            if self.show_import_files {
                let mut groups = div()
                    .id("first-launch-import-files")
                    .debug_selector(|| "first-launch-import-files".into())
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .pt(px(4.))
                    .border_t_1()
                    .border_color(content(0.08))
                    .text_size(px(11.))
                    .line_height(px(16.));
                for (group_ix, (label, files)) in [
                    (tr("Format Natsu cannot read"), &result.unreadable_files),
                    (tr("Larger than 16 MB"), &result.too_large_files),
                    (tr("Not reached yet"), &result.not_reached_files),
                ]
                .into_iter()
                .enumerate()
                {
                    if files.is_empty() {
                        continue;
                    }
                    groups = groups.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().font_weight(FontWeight::MEDIUM).child(label))
                            .children(files.iter().enumerate().map(|(file_ix, path)| {
                                let display = format_import_file_path(path);
                                let tooltip = SharedString::from(display.full);
                                div()
                                    .id(SharedString::from(format!(
                                        "first-launch-import-file-{group_ix}-{file_ix}"
                                    )))
                                    .debug_selector(move || {
                                        format!("first-launch-import-file-{group_ix}-{file_ix}")
                                    })
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .tooltip(move |_, cx| {
                                        cx.new(|_| PathTooltip(tooltip.clone())).into()
                                    })
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(content(0.85))
                                            .child(display.name),
                                    )
                                    .when_some(display.parent, |d, parent| {
                                        d.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(10.))
                                                .line_height(px(14.))
                                                .text_color(content(0.55))
                                                .child(parent),
                                        )
                                    })
                            })),
                    );
                }
                details = details.child(groups);
            }
            body.push(details.into_any_element());
        }
        let mut actions = vec![
            secondary_button(
                "first-launch-add-folder",
                tr("Choose folders…"),
                false,
                busy || full,
            )
            .child(icon("folder-open", 14.).text_color(content(0.7)))
            .child(tr("Choose folders…"))
            .when(!busy && !full, |d| {
                d.on_click(cx.listener(|this, _, _, cx| this.choose_folders(cx)))
            })
            .into_any_element(),
        ];
        if self.project_state == Scan::Error {
            actions.push(
                secondary_button(
                    "first-launch-check-projects",
                    tr("Check again"),
                    false,
                    busy,
                )
                .child(icon("refresh-cw", 14.).text_color(content(0.7)))
                .child(tr("Check again"))
                .when(!busy, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.scan_projects(cx)))
                })
                .into_any_element(),
            );
        }
        if self.can_retry_import() {
            actions.push(
                secondary_button("first-launch-retry", tr("Retry"), false, busy)
                    .child(icon("refresh-cw", 14.).text_color(content(0.7)))
                    .child(tr("Retry"))
                    .when(!busy, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.restore_projects(cx)))
                    })
                    .into_any_element(),
            );
        }
        body.push(
            div()
                .flex()
                .flex_wrap()
                .gap(px(7.))
                .children(actions)
                .into_any_element(),
        );
        body
    }

    fn nav(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.busy();
        div()
            .id("first-launch-nav")
            .role(Role::Navigation)
            .aria_label(tr("Setup progress"))
            .w(px(184.))
            .flex_shrink_0()
            .h_full()
            .px(px(8.))
            .py(px(16.))
            .border_r_1()
            .border_color(content(0.1))
            .bg(content(0.03))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(px(8.))
                    .pb(px(18.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(gpui::img("natsu.png").size(px(28.)))
                    .child(tr("Set up Natsu")),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .children(Step::ALL.into_iter().map(|step| {
                        let current = step == self.step;
                        let reachable = step.index() < self.step.index() && !busy;
                        div()
                            .id(("first-launch-step", step.index()))
                            .debug_selector(move || format!("first-launch-step-{}", step.index()))
                            .role(Role::Button)
                            .aria_label(step.label())
                            .aria_selected(current)
                            .w_full()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded(px(6.))
                            .px(px(8.))
                            .py(px(7.))
                            .text_size(px(13.))
                            .map(|d| {
                                if current {
                                    d.bg(content(0.1)).text_color(content(1.))
                                } else {
                                    d.text_color(content(0.7))
                                }
                            })
                            .when(!current && !reachable, |d| d.opacity(0.5))
                            .when(reachable, |d| {
                                d.cursor_pointer()
                                    .hover(|s| s.bg(content(0.06)))
                                    .tab_index(0)
                                    .focus_visible(crate::theme::focus_ring)
                                    .on_click(cx.listener(move |this, _, _, cx| this.go(step, cx)))
                            })
                            .child(icon(step.icon(), 16.).text_color(if current {
                                content(1.)
                            } else {
                                content(0.7)
                            }))
                            .child(step.label())
                            .when(step.index() < self.step.index(), |d| {
                                d.child(
                                    div()
                                        .ml_auto()
                                        .child(icon("check", 12.).text_color(content(0.7))),
                                )
                            })
                    })),
            )
            .into_any_element()
    }

    fn footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.busy();
        let waiting = busy || (self.step == Step::Agents && self.agent_state == Scan::Scanning);
        let label = self.primary_label();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(7.))
            .px(px(16.))
            .py(px(10.))
            .border_t_1()
            .border_color(content(0.1))
            .child(
                secondary_button("first-launch-skip", tr("Skip setup"), false, busy)
                    .border_0()
                    .child(tr("Skip setup"))
                    .when(!busy, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.skip(cx)))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .when(self.step != Step::Appearance, |d| {
                        let back = Step::ALL[self.step.index() - 1];
                        d.child(
                            secondary_button("first-launch-back", tr("Back"), false, busy)
                                .child(tr("Back"))
                                .when(!busy, |d| {
                                    d.on_click(cx.listener(move |this, _, _, cx| this.go(back, cx)))
                                }),
                        )
                    })
                    .child(
                        primary_button("first-launch-continue", label, waiting)
                            .h(px(31.))
                            .child(label)
                            .when(!waiting, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| this.continue_setup(cx)))
                            }),
                    ),
            )
            .into_any_element()
    }

    fn pause_toggle(&self, cx: &mut Context<Self>) -> AnyElement {
        let paused = self.garden.read(cx).paused();
        let label = if paused {
            tr("Play flower animation")
        } else {
            tr("Pause flower animation")
        };
        div()
            .id("first-launch-motion-toggle")
            .debug_selector(|| "first-launch-motion-toggle".into())
            .role(Role::Button)
            .aria_label(label)
            .w(px(28.))
            .h(px(26.))
            .mx(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(2.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(content(0.08)))
            .map(|d| {
                if paused {
                    d.child(icon("play", 14.).text_color(content(0.7)))
                } else {
                    // Two bars: there is no pause glyph among the icons.
                    let bar = || div().w(px(3.)).h(px(10.)).rounded(px(1.)).bg(content(0.7));
                    d.child(bar()).child(bar())
                }
            })
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.garden
                    .update(cx, |garden, cx| garden.set_paused(!paused, cx));
                cx.notify();
            }))
            .into_any_element()
    }
}

impl Render for Onboarding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let step = self.step;
        let body = match step {
            Step::Appearance => self.appearance_step(cx),
            Step::Agents => self.agents_step(cx),
            Step::Projects => self.projects_step(cx),
        };
        let reduced = cx.reduce_motion();
        div()
            .id("first-launch")
            .key_context("FirstLaunch")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .text_color(content(1.))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                this.garden
                    .update(cx, |garden, _| garden.pointer(Some(event.position)));
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered {
                    this.garden.update(cx, |garden, _| garden.pointer(None));
                }
            }))
            .child(
                // Sized to the window: the setup always fills it.
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(window.viewport_size().width)
                    .h(window.viewport_size().height)
                    .child(
                        self.garden
                            .clone()
                            .cached(gpui::StyleRefinement::default().size_full()),
                    ),
            )
            .child(
                div()
                    .relative()
                    .h(px(garden::TITLE_BAR))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .child(crate::shell::titlebar_drag_area().flex_1())
                    .when(!reduced, |d| d.child(self.pause_toggle(cx)))
                    .child(div().w(px(crate::shell::corner_controls_width(window)))),
            )
            .child(
                div()
                    .id("first-launch-stage")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(30.))
                    .px(px(64.))
                    .child(
                        div()
                            .id("first-launch-panel")
                            .debug_selector(|| "first-launch-panel".into())
                            .role(Role::Dialog)
                            .aria_label(tr("Set up Natsu"))
                            .occlude()
                            .w_full()
                            .max_w(px(780.))
                            .h_full()
                            .max_h(px(492.))
                            .flex()
                            .overflow_hidden()
                            .rounded(px(12.))
                            .border_1()
                            .border_color(content(0.1))
                            .bg(floating_fill())
                            .shadow(vec![
                                gpui::BoxShadow::new(
                                    px(0.),
                                    px(12.),
                                    gpui::hsla(0.69, 0.36, 0.14, 0.11),
                                )
                                .blur_radius(px(40.)),
                            ])
                            .child(self.nav(cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .id("first-launch-body")
                                            .role(Role::Main)
                                            .aria_label(step.title())
                                            .flex_1()
                                            .min_h_0()
                                            .overflow_y_scroll()
                                            .track_scroll(&self.scroll)
                                            .px(px(22.))
                                            .pt(px(20.))
                                            .pb(px(22.))
                                            .child(
                                                div()
                                                    .id("first-launch-heading")
                                                    .role(Role::Heading)
                                                    .aria_level(1)
                                                    .text_size(px(21.))
                                                    .line_height(px(27.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(step.title()),
                                            )
                                            .child(
                                                div()
                                                    .mt(px(5.))
                                                    .mb(px(17.))
                                                    .text_size(px(12.))
                                                    .line_height(px(19.))
                                                    .text_color(content(0.64))
                                                    .child(step.hint()),
                                            )
                                            .children(body),
                                    )
                                    .child(self.footer(cx)),
                            ),
                    ),
            )
    }
}
