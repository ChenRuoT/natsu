//! Native counterpart of AutomationsView: persisted list, example gallery,
//! trigger editor and run history. All scheduling lives in natsu-core.
use crate::{
    input::{self, Input},
    pickers::{ModelList, ModelPicked, ProjectPicked, ProjectPicker, cached_model_name},
    popover::{Anchor, AnchorSlot, popover},
    runtime::{Database, locked},
    theme::*,
};
use chrono::{Local, TimeZone};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, Role, SharedString,
    Subscription, Window, div, prelude::*, px, rgb,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::{
    automations::{
        self, Automation, AutomationRun, AutomationTrigger, AutomationUpsert, DueAutomationRun,
        Service,
    },
    provider::Kind,
    session_groups::Folder,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

mod editor;
mod gallery;
mod templates;
mod trigger_menu;

/// Event providers and schedules are separate from agent harness branding.
fn trigger_mark(kind: &str, side: f32) -> AnyElement {
    if kind == "gitlab" {
        return gpui::img("inbox-gitlab-color.svg")
            .size(px(side))
            .flex_shrink_0()
            .object_fit(gpui::ObjectFit::Contain)
            .into_any_element();
    }
    let (path, color) = match kind {
        "time" => ("clock", content(0.45)),
        "github" => ("inbox-github", content(0.65)),
        "linear" => ("inbox-linear", content(0.65)),
        "jira" => ("inbox-jira", rgb(0x2684ff).into()),
        "azuredevops" => ("inbox-azuredevops", content(0.65)),
        _ => ("zap", content(0.45)),
    };
    icon(path, side).text_color(color).into_any_element()
}

pub(crate) enum Event {
    Close,
    Launch(Box<DueAutomationRun>),
    OpenSession(String),
}

use templates::Template;
struct TriggerFields {
    id: String,
    time: Entity<Input>,
    repos: Entity<Input>,
    actor: Entity<Input>,
}
struct Editor {
    draft: AutomationUpsert,
    name: Entity<Input>,
    prompt: Entity<Input>,
    completion: Entity<crate::composer_completion::Completion>,
    fields: Vec<TriggerFields>,
    saved: bool,
    dirty: bool,
    _subscriptions: Vec<Subscription>,
}
#[derive(Clone)]
enum Choice {
    Access,
    Workspace,
    Conversation,
    Folder,
    Grace,
    AddTrigger,
    TriggerEvent(String),
    Schedule(String),
    Time(String),
    Minute(String),
    Weekday(String),
    ModelSetting(String),
}
struct ChoiceMenu {
    field: Choice,
    options: Vec<(String, String)>,
    anchor: AnchorSlot,
}

pub(crate) struct Automations {
    service: Arc<Mutex<Service>>,
    database: Option<Database>,
    cwd: String,
    projects: Vec<String>,
    appearances: HashMap<String, natsu_core::project_appearance::ProjectAppearance>,
    automations: Vec<Automation>,
    runs: Vec<AutomationRun>,
    selected: Option<String>,
    editor: Option<Editor>,
    loading: bool,
    error: Option<String>,
    saving: bool,
    running: bool,
    gallery: bool,
    category: String,
    templates: Vec<Template>,
    filter: Entity<Input>,
    focus: FocusHandle,
    _filter_subscription: Subscription,
    history: bool,
    advanced: bool,
    confirm_delete: bool,
    folders: Vec<Folder>,
    choice: Option<ChoiceMenu>,
    models: Option<Entity<ModelList>>,
    model_controls: Vec<natsu_core::catalog::ModelControl>,
    project_picker: Option<Entity<ProjectPicker>>,
    picker_subscription: Option<Subscription>,
    project_anchor: AnchorSlot,
    model_anchor: AnchorSlot,
    trigger_anchor: AnchorSlot,
    trigger_menu: Option<Entity<trigger_menu::TriggerMenu>>,
    trigger_subscription: Option<Subscription>,
    trigger_connections: HashMap<String, bool>,
    request_generation: u64,
}
impl EventEmitter<Event> for Automations {}
impl Focusable for Automations {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Automations {
    pub(crate) fn new(
        service: Arc<Mutex<Service>>,
        cwd: String,
        projects: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| {
            Input::field(
                tr("Filter automations"),
                tr("Filter automations"),
                content(0.4),
                cx,
            )
        });
        let subscription = cx.subscribe(&filter, |_, _, _: &input::Changed, cx| cx.notify());
        let mut this = Self {
            service,
            database: None,
            cwd,
            projects,
            appearances: HashMap::new(),
            automations: Vec::new(),
            runs: Vec::new(),
            selected: None,
            editor: None,
            loading: true,
            error: None,
            saving: false,
            running: false,
            gallery: true,
            category: "popular".into(),
            templates: templates::TEMPLATES.to_vec(),
            filter,
            focus: cx.focus_handle(),
            _filter_subscription: subscription,
            history: false,
            advanced: false,
            confirm_delete: false,
            folders: Vec::new(),
            choice: None,
            models: None,
            model_controls: Vec::new(),
            project_picker: None,
            picker_subscription: None,
            project_anchor: AnchorSlot::default(),
            model_anchor: AnchorSlot::default(),
            trigger_anchor: AnchorSlot::default(),
            trigger_menu: None,
            trigger_subscription: None,
            trigger_connections: HashMap::new(),
            request_generation: 0,
        };
        this.refresh(cx);
        this
    }
    pub(crate) fn set_database(&mut self, database: Database, cx: &mut Context<Self>) {
        self.database = Some(database);
        self.load_folders(cx);
    }
    pub(crate) fn set_appearances(
        &mut self,
        appearances: HashMap<String, natsu_core::project_appearance::ProjectAppearance>,
        cx: &mut Context<Self>,
    ) {
        self.appearances = appearances;
        cx.notify();
    }
    fn project_label(&self, path: &str) -> String {
        self.appearances
            .get(path)
            .map_or_else(|| project_name(path), |appearance| appearance.label(path))
    }
    fn project_mark(&self, path: &str, side: f32) -> AnyElement {
        crate::project_settings::project_icon(
            &self.appearances.get(path).cloned().unwrap_or_default(),
            path,
            side,
        )
    }
    pub(crate) fn set_context(
        &mut self,
        cwd: String,
        projects: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.cwd = cwd;
        self.projects = projects;
        self.load_folders(cx);
        cx.notify();
    }
    fn show_gallery(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        self.selected = None;
        self.runs.clear();
        self.gallery = true;
        self.history = false;
        self.confirm_delete = false;
        self.choice = None;
        self.trigger_menu = None;
        self.models = None;
        self.project_picker = None;
        self.error = None;
        self.request_generation += 1;
        cx.notify();
    }
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        let service = self.service.clone();
        let selected = self.selected.clone();
        let selected_for_work = selected.clone();
        let work = cx.background_executor().spawn(async move {
            let mut service = service
                .lock()
                .map_err(|_| tr("Automations unavailable").to_string())?;
            let list = service.list()?;
            let runs = selected_for_work
                .as_deref()
                .map(|id| service.runs(id))
                .transpose()?
                .unwrap_or_default();
            Ok::<_, String>((list, runs))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok((list, runs)) => {
                        this.automations = list;
                        if this.selected == selected {
                            this.runs = runs;
                        }
                        if this
                            .selected
                            .as_ref()
                            .is_some_and(|id| !this.automations.iter().any(|a| &a.id == id))
                        {
                            this.selected = None;
                            if !this.editor.as_ref().is_some_and(|e| e.dirty) {
                                this.editor = None;
                                this.gallery = true;
                            }
                        }
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn load_folders(&mut self, cx: &mut Context<Self>) {
        let Some(database) = self.database.clone() else {
            return;
        };
        let cwd = self
            .editor
            .as_ref()
            .map(|e| e.draft.cwd.clone())
            .unwrap_or_else(|| self.cwd.clone());
        let expected = cwd.clone();
        let work = cx
            .background_executor()
            .spawn(async move { locked(&database)?.groups(&cwd) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .editor
                    .as_ref()
                    .map(|e| e.draft.cwd.as_str())
                    .unwrap_or(&this.cwd)
                    == expected
                {
                    this.folders = result.map(|g| g.folders).unwrap_or_default();
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn begin(&mut self, template: Option<Template>, cx: &mut Context<Self>) {
        let preferences = cx.try_global::<crate::settings::Preferences>();
        let kind = preferences
            .and_then(|p| p.project_providers.get(&self.cwd))
            .and_then(|p| p.provider.as_deref())
            .or_else(|| preferences.and_then(|p| p.default_provider.as_deref()))
            .map(Kind::from_id)
            .unwrap_or(Kind::Codex);
        let model = preferences
            .and_then(|p| p.project_providers.get(&self.cwd))
            .and_then(|p| p.models.get(kind.id()))
            .or_else(|| preferences.and_then(|p| p.default_models.get(kind.id())))
            .cloned()
            .unwrap_or_default();
        let mut draft = AutomationUpsert::new(self.cwd.clone(), kind.id().into(), model);
        if let Some(template) = template {
            draft.name = tr(template.name).into();
            draft.prompt = tr(template.prompt).into();
            draft.triggers = Some(vec![template.trigger.to_automation_trigger()]);
        }
        self.selected = None;
        self.runs.clear();
        self.set_editor(draft, false, cx);
    }
    fn select(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(automation) = self.automations.iter().find(|a| a.id == id) else {
            return;
        };
        let draft = AutomationUpsert::from_automation(automation);
        self.selected = Some(id);
        self.runs.clear();
        self.set_editor(draft, true, cx);
        self.refresh(cx);
    }
    fn set_editor(&mut self, draft: AutomationUpsert, saved: bool, cx: &mut Context<Self>) {
        let name = cx.new(|cx| {
            let mut input = Input::automation_name(cx);
            input.set_text(draft.name.clone(), cx);
            input
        });
        let prompt = cx.new(|cx| {
            let mut input = Input::automation_instructions(cx);
            input.set_text(draft.prompt.clone(), cx);
            input
        });
        let completion = cx.new(|cx| {
            let completion =
                crate::composer_completion::Completion::new(prompt.clone(), draft.cwd.clone(), cx)
                    .inline_field();
            if let Some(store) = &self.database {
                completion.with_store(store.clone())
            } else {
                completion
            }
        });
        completion.update(cx, |completion, cx| {
            completion.set_provider(&draft.harness, cx)
        });
        let mut subscriptions = Vec::new();
        for field in [&name, &prompt] {
            subscriptions.push(cx.subscribe(field, |this, _, _: &input::Changed, cx| {
                if let Some(editor) = &mut this.editor {
                    editor.dirty = true;
                }
                cx.notify();
            }));
        }
        self.editor = Some(Editor {
            draft,
            name,
            prompt,
            completion,
            fields: Vec::new(),
            saved,
            dirty: !saved,
            _subscriptions: subscriptions,
        });
        self.rebuild_trigger_fields(cx);
        self.gallery = false;
        self.history = false;
        self.confirm_delete = false;
        self.choice = None;
        self.trigger_menu = None;
        self.models = None;
        self.project_picker = None;
        self.error = None;
        self.load_folders(cx);
        self.load_controls(cx);
        cx.notify();
    }
    fn rebuild_trigger_fields(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let triggers = editor.draft.triggers.clone().unwrap_or_default();
        editor
            .fields
            .retain(|fields| triggers.iter().any(|t| t.id == fields.id));
        for trigger in triggers {
            if editor.fields.iter().any(|f| f.id == trigger.id) {
                continue;
            }
            let field = |label: &str, placeholder: &str, text: String, cx: &mut Context<Self>| {
                cx.new(|cx| {
                    let mut input = Input::field(
                        label.to_string(),
                        placeholder.to_string(),
                        content(0.35),
                        cx,
                    );
                    input.set_text(text, cx);
                    input
                })
            };
            let time = field(tr("Trigger time"), "09:00", trigger.time, cx);
            let repos = field(
                tr("Trigger repositories"),
                tr("Any repository"),
                trigger
                    .repos
                    .iter()
                    .chain(std::iter::once(&trigger.repo))
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
                cx,
            );
            let actor = field(tr("Trigger actor"), tr("Anyone"), trigger.actor, cx);
            for input in [&time, &repos, &actor] {
                editor._subscriptions.push(cx.subscribe(
                    input,
                    |this, _, _: &input::Changed, cx| {
                        if let Some(e) = &mut this.editor {
                            e.dirty = true;
                        }
                        cx.notify();
                    },
                ));
            }
            editor.fields.push(TriggerFields {
                id: trigger.id,
                time,
                repos,
                actor,
            });
        }
    }
    fn collected(&self, cx: &App) -> Option<AutomationUpsert> {
        let editor = self.editor.as_ref()?;
        let mut draft = editor.draft.clone();
        draft.name = editor.name.read(cx).content.trim().to_string();
        // Runs later without the picker's index, so save full mention paths.
        draft.prompt = editor
            .completion
            .read(cx)
            .expand_mentions(&editor.prompt.read(cx).content);
        for trigger in draft.triggers.get_or_insert_with(Vec::new) {
            if let Some(fields) = editor.fields.iter().find(|f| f.id == trigger.id) {
                trigger.time = fields.time.read(cx).content.trim().to_string();
                trigger.repo.clear();
                trigger.repos = fields
                    .repos
                    .read(cx)
                    .content
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                trigger.actor = fields.actor.read(cx).content.trim().to_string();
            }
        }
        draft.sync_triggers(natsu_core::time::now_ms() as i64);
        Some(draft)
    }
    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let Some(draft) = self.collected(cx) else {
            return;
        };
        self.saving = true;
        self.error = None;
        let service = self.service.clone();
        let work = cx.background_executor().spawn(async move {
            service
                .lock()
                .map_err(|_| tr("Automations unavailable").to_string())?
                .upsert(draft)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Ok(saved) => {
                        this.selected = Some(saved.id.clone());
                        this.set_editor(AutomationUpsert::from_automation(&saved), true, cx);
                        this.refresh(cx);
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn toggle(&mut self, id: String, enabled: bool, cx: &mut Context<Self>) {
        let service = self.service.clone();
        let work = cx.background_executor().spawn(async move {
            service
                .lock()
                .map_err(|_| tr("Automations unavailable").to_string())?
                .set_enabled(&id, enabled)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(saved) => {
                        if let Some(editor) = &mut this.editor
                            && editor.draft.id == saved.id
                            && !editor.dirty
                        {
                            editor.draft.enabled = saved.enabled;
                        }
                    }
                    Err(error) => this.error = Some(error),
                }
                this.refresh(cx);
            });
        })
        .detach();
    }
    fn run(&mut self, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let Some(automation) = self
            .selected
            .as_ref()
            .and_then(|id| self.automations.iter().find(|a| &a.id == id))
            .cloned()
        else {
            return;
        };
        self.running = true;
        let service = self.service.clone();
        let work = cx.background_executor().spawn(async move {
            let run = service
                .lock()
                .map_err(|_| tr("Automations unavailable").to_string())?
                .run_now(&automation.id, natsu_core::time::now_ms() as i64)?;
            Ok::<_, String>(DueAutomationRun { automation, run })
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.running = false;
                match result {
                    Ok(run) => cx.emit(Event::Launch(Box::new(run))),
                    Err(error) => this.error = Some(error),
                }
                this.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }
    /// Asks with the standard confirmation before deleting the open automation.
    fn ask_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = window.prompt(
            gpui::PromptLevel::Critical,
            tr("Delete this automation?"),
            Some(tr("Its run history will be deleted too.")),
            &crate::modal::confirm_buttons(tr("Delete")),
            cx,
        );
        cx.spawn(async move |this, cx| {
            if prompt.await == Ok(0) {
                let _ = this.update(cx, |this, cx| this.delete(cx));
            }
        })
        .detach();
    }
    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let service = self.service.clone();
        let work = cx.background_executor().spawn(async move {
            service
                .lock()
                .map_err(|_| tr("Automations unavailable").to_string())?
                .delete(&id)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.confirm_delete = false;
                match result {
                    Ok(()) => {
                        this.editor = None;
                        this.selected = None;
                        this.gallery = true;
                        this.runs.clear();
                    }
                    Err(error) => this.error = Some(error),
                }
                this.refresh(cx);
            });
        })
        .detach();
    }
    fn load_controls(&mut self, cx: &mut Context<Self>) {
        self.model_controls.clear();
        self.request_generation += 1;
        let generation = self.request_generation;
        let Some(editor) = &self.editor else {
            return;
        };
        let kind = Kind::from_id(&editor.draft.harness);
        let model = natsu_core::store::native_model(&editor.draft.model, &editor.draft.harness)
            .unwrap_or_default();
        let profile = crate::accounts::get(cx)
            .map(|a| a.read(cx).selected(kind, &editor.draft.cwd))
            .unwrap_or_default();
        let work = cx
            .background_executor()
            .spawn(async move { natsu_core::catalog::models_for(kind, &profile) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.request_generation != generation {
                    return;
                }
                if let Ok(models) = result
                    && let Some(model) = models
                        .iter()
                        .find(|m| m.id == model)
                        .or_else(|| models.iter().find(|m| m.default))
                {
                    this.model_controls = model.controls.clone();
                    if !model.efforts.is_empty()
                        && !this.model_controls.iter().any(|c| {
                            matches!(
                                c.id.as_str(),
                                "reasoningEffort" | "reasoning_effort" | "effort" | "reasoning"
                            )
                        })
                    {
                        this.model_controls.push(natsu_core::catalog::ModelControl {
                            id: "reasoningEffort".into(),
                            name: tr("Reasoning").into(),
                            current: model
                                .default_effort
                                .clone()
                                .unwrap_or_else(|| "medium".into()),
                            choices: model
                                .efforts
                                .iter()
                                .map(|e| (e.clone(), e.clone()))
                                .collect(),
                        });
                    }
                    if !model.tiers.is_empty()
                        && !this
                            .model_controls
                            .iter()
                            .any(|c| c.id == "serviceTier" || c.id == "service_tier")
                    {
                        let mut choices = vec![("default".into(), tr("Standard").into())];
                        choices.extend(model.tiers.clone());
                        this.model_controls.push(natsu_core::catalog::ModelControl {
                            id: "serviceTier".into(),
                            name: tr("Speed").into(),
                            current: "default".into(),
                            choices,
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn choose_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        let kind = Kind::from_id(&editor.draft.harness);
        let profile = crate::accounts::get(cx)
            .map(|a| a.read(cx).selected(kind, &editor.draft.cwd))
            .unwrap_or_default();
        let picker = cx.new(|cx| {
            ModelList::new_for(
                kind,
                natsu_core::store::native_model(&editor.draft.model, &editor.draft.harness),
                &editor.draft.cwd,
                profile,
                Vec::new(),
                true,
                cx,
            )
        });
        self.picker_subscription = Some(cx.subscribe_in(
            &picker,
            window,
            |this, _, picked: &ModelPicked, window, cx| {
                if let Some(editor) = &mut this.editor {
                    let current =
                        natsu_core::store::native_model(&editor.draft.model, &editor.draft.harness);
                    let picked_model = picked
                        .1
                        .as_deref()
                        .and_then(|model| natsu_core::store::native_model(model, picked.0.id()));
                    if Kind::from_id(&editor.draft.harness) != picked.0 || current != picked_model {
                        editor.draft.harness = picked.0.id().into();
                        editor.draft.model = picked.1.clone().unwrap_or_default();
                        editor.completion.update(cx, |completion, cx| {
                            completion.set_provider(picked.0.id(), cx)
                        });
                        editor.dirty = true;
                    }
                }
                this.models = None;
                this.load_controls(cx);
                window.focus(&this.focus, cx);
                cx.notify();
            },
        ));
        window.focus(&picker.read(cx).search_focus(cx), cx);
        self.models = Some(picker);
        self.choice = None;
        self.trigger_menu = None;
        cx.notify();
    }
    fn choose_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        let picker = cx.new(|cx| {
            ProjectPicker::new(&self.projects, &editor.draft.cwd, cx)
                .appearance(self.appearances.clone())
        });
        self.picker_subscription = Some(cx.subscribe_in(
            &picker,
            window,
            |this, _, picked: &ProjectPicked, window, cx| {
                this.project_picker = None;
                match picked {
                    ProjectPicked::Project(path) => {
                        if let Some(editor) = &mut this.editor {
                            editor.draft.cwd = path.clone();
                            editor.draft.session_folder_id.clear();
                            editor
                                .completion
                                .update(cx, |completion, cx| completion.set_cwd(path, cx));
                            editor.dirty = true;
                        }
                        this.load_folders(cx);
                        this.load_controls(cx);
                    }
                    ProjectPicked::New => this.browse_project(cx),
                    ProjectPicked::Remote | ProjectPicked::Mono(_) => {}
                }
                window.focus(&this.focus, cx);
                cx.notify();
            },
        ));
        window.focus(&picker.read(cx).search_focus(cx), cx);
        self.project_picker = Some(picker);
        self.choice = None;
        self.trigger_menu = None;
        cx.notify();
    }
    fn browse_project(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Choose project").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = prompt.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Ok(Some(paths))) = result
                    && let Some(path) = paths.first()
                {
                    let path = path.to_string_lossy().to_string();
                    if !this.projects.contains(&path) {
                        this.projects.push(path.clone());
                    }
                    if let Some(e) = &mut this.editor {
                        e.draft.cwd = path;
                        e.completion
                            .update(cx, |completion, cx| completion.set_cwd(&e.draft.cwd, cx));
                        e.draft.session_folder_id.clear();
                        e.dirty = true;
                    }
                    this.load_folders(cx);
                    this.load_controls(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

fn row_status_badge(automation: &Automation) -> Option<(&'static str, gpui::Hsla, gpui::Hsla)> {
    match automation.last_run_status.as_deref()? {
        "failed" => Some((
            tr("Failed"),
            rgb(0xfb7185).into(),
            rgb(0xf43f5e).alpha(0.14).into(),
        )),
        "running" => Some((
            tr("Running"),
            rgb(0x60a5fa).into(),
            rgb(0x3b82f6).alpha(0.14).into(),
        )),
        "pending" => Some((
            tr("Pending"),
            rgb(0x60a5fa).into(),
            rgb(0x3b82f6).alpha(0.14).into(),
        )),
        "succeeded" => Some((
            tr("Succeeded"),
            rgb(0x34d399).into(),
            rgb(0x10b981).alpha(0.14).into(),
        )),
        "skipped" => Some((
            tr("Skipped"),
            rgb(0xfbbf24).into(),
            rgb(0xf59e0b).alpha(0.14).into(),
        )),
        "cancelled" => Some((tr("Cancelled"), content(0.5), content(0.08))),
        _ => None,
    }
}

fn row_error_summary(automation: &Automation) -> Option<String> {
    if automation.last_run_status.as_deref() != Some("failed") {
        return None;
    }
    let collapsed = automation
        .last_run_error
        .as_deref()?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        return None;
    }
    const MAX_CHARS: usize = 120;
    let mut chars = collapsed.chars();
    let prefix: String = chars.by_ref().take(MAX_CHARS).collect();
    if chars.next().is_some() {
        Some(format!("{prefix}…"))
    } else {
        Some(prefix)
    }
}

fn row_next_run_label(automation: &Automation) -> Option<String> {
    if !automation.enabled || automation.next_run_at <= 0 {
        return None;
    }
    let date = Local
        .timestamp_millis_opt(automation.next_run_at)
        .single()?;
    Some(tr_fmt(
        "Next: {date}",
        &[("date", &date.format("%a %-d %b, %H:%M"))],
    ))
}

fn project_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.into())
}
fn button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .px(px(12.))
        .h(px(28.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(content(0.8))
        .border_1()
        .border_color(content(0.15))
        .hover(|s| s.bg(content(0.1)).border_color(content(0.3)))
        .child(label)
}
impl Render for Automations {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.filter.read(cx).content.to_lowercase();
        let visible: Vec<_> = self
            .automations
            .iter()
            .filter(|a| {
                format!("{} {} {}", a.name, a.prompt, a.cwd)
                    .to_lowercase()
                    .contains(query.trim())
            })
            .cloned()
            .collect();
        let mut list = div()
            .id("automations-list")
            .role(Role::ListBox)
            .aria_label(tr("Automations"))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(2.));
        if visible.is_empty() {
            list = list.child(
                div()
                    .px(px(12.))
                    .py(px(32.))
                    .text_size(px(12.))
                    .text_color(content(0.45))
                    .child(if self.loading {
                        tr("Loading automations…")
                    } else if query.trim().is_empty() {
                        tr("No automations yet")
                    } else {
                        tr("No matching automations")
                    }),
            );
        }
        for automation in visible {
            let id = automation.id.clone();
            let toggle_id = id.clone();
            let enabled = automation.enabled;
            let active = !self.gallery && self.selected.as_deref() == Some(&id);
            let kind = Kind::from_id(&automation.harness);
            let model = natsu_core::store::native_model(&automation.model, &automation.harness);
            let status_badge = row_status_badge(&automation);
            let error_summary = row_error_summary(&automation);
            let next_run = row_next_run_label(&automation);
            let has_meta = status_badge.is_some() || next_run.is_some();
            list = list.child(
                div()
                    .id(SharedString::from(format!("automation-{id}")))
                    .relative()
                    .rounded(px(6.))
                    .when(active, |d| d.bg(content(0.1)))
                    .hover(|s| s.bg(content(0.05)))
                    .child(
                        div()
                            .id(SharedString::from(format!("open-{id}")))
                            .role(Role::Button)
                            .aria_label(tr_fmt("Open {name}", &[("name", &automation.name)]))
                            .px(px(10.))
                            .py(px(8.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .pr(px(36.))
                                    .truncate()
                                    .text_size(px(10.))
                                    .text_color(content(0.45))
                                    .child(automation.trigger_label()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(13.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(automation.name),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .text_size(px(11.))
                                    .text_color(content(0.45))
                                    .child(self.project_mark(&automation.cwd, 12.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .truncate()
                                            .child(self.project_label(&automation.cwd)),
                                    )
                                    .child(provider_icon(kind.id(), 13.))
                                    .child(
                                        div()
                                            .max_w(px(100.))
                                            .truncate()
                                            .child(cached_model_name(kind, model.as_deref())),
                                    ),
                            )
                            .when(has_meta, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(px(10.))
                                        .when_some(status_badge, |row, (label, color, fill)| {
                                            row.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px(px(6.))
                                                    .py(px(1.))
                                                    .rounded_full()
                                                    .bg(fill)
                                                    .text_color(color)
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .child(label),
                                            )
                                        })
                                        .when_some(next_run, |row, next| {
                                            row.child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_color(content(0.45))
                                                    .child(next),
                                            )
                                        }),
                                )
                            })
                            .when_some(error_summary, |d, summary| {
                                d.child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(rgb(0xfb7185))
                                        .child(summary),
                                )
                            })
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.select(id.clone(), cx)),
                            ),
                    )
                    .child(div().absolute().right(px(10.)).top(px(8.)).child({
                        let entity = cx.weak_entity();
                        editor::toggle(
                            SharedString::from(format!("toggle-{toggle_id}")),
                            enabled,
                            move |next, _, cx| {
                                let _ = entity.update(cx, |this, cx| {
                                    this.toggle(toggle_id.clone(), next, cx);
                                });
                            },
                        )
                    })),
            );
        }
        let aside = div()
            .w(px(280.))
            .flex_shrink_0()
            .border_r_1()
            .border_color(content(0.07))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(36.))
                    .px(px(8.))
                    .border_b_1()
                    .border_color(content(0.07))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(icon("search", 12.))
                    .child(div().flex_1().min_w_0().child(self.filter.clone()))
                    .child(
                        icon_button("new-automation", tr("New automation"), "plus").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.show_gallery(cx);
                            }),
                        ),
                    ),
            )
            .child(list);
        let main_content = if self.gallery || self.editor.is_none() {
            self.render_gallery(cx)
        } else {
            self.render_editor(cx)
        };
        let mut root = div()
            .id("automations-view")
            .role(Role::Region)
            .aria_label(tr("Automations"))
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .text_color(content(1.))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    // Let the trigger menu close its active submenu first.
                    if this.trigger_menu.is_some() {
                        cx.propagate();
                        return;
                    }
                    if this.confirm_delete {
                        this.confirm_delete = false;
                    } else if this.choice.is_some()
                        || this.trigger_menu.is_some()
                        || this.models.is_some()
                        || this.project_picker.is_some()
                    {
                        this.choice = None;
                        this.trigger_menu = None;
                        this.models = None;
                        this.project_picker = None;
                    } else if this.editor.is_some() && !this.gallery {
                        this.show_gallery(cx);
                    } else {
                        cx.emit(Event::Close);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                div().flex_1().min_h_0().flex().child(aside).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .when_some(self.error.clone(), |d, error| {
                            d.child(
                                div()
                                    .m(px(16.))
                                    .p(px(10.))
                                    .rounded(px(8.))
                                    .bg(gpui::rgba(0xf8717114))
                                    .text_size(px(12.))
                                    .text_color(rgb(0xfca5a5))
                                    .child(error),
                            )
                        })
                        .child(main_content),
                ),
            );
        if let Some(menu) = &self.trigger_menu {
            root = root.child(
                menu.read(cx)
                    .popover(Anchor::Slot(self.trigger_anchor.clone()), cx),
            );
        }
        if let Some(menu) = &self.choice {
            let weak = cx.weak_entity();
            let field = menu.field.clone();
            root = root.child(
                popover("automation-choice", Anchor::Slot(menu.anchor.clone()))
                    .width(250.)
                    .on_dismiss(move |_, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.choice = None;
                            cx.notify();
                        });
                    })
                    .child(
                        div()
                            .id("automation-choices")
                            .max_h(px(360.))
                            .overflow_y_scroll()
                            .p(px(4.))
                            .children(menu.options.iter().enumerate().map(
                                |(index, (value, label))| {
                                    let field = field.clone();
                                    let value = value.clone();
                                    div()
                                        .id(("automation-choice", index))
                                        .role(Role::MenuItem)
                                        .aria_label(label.clone())
                                        .px(px(8.))
                                        .py(px(8.))
                                        .rounded(px(6.))
                                        .text_size(px(13.))
                                        .hover(|s| s.bg(content(0.07)))
                                        .child(label.clone())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.apply_choice(field.clone(), value.clone(), cx)
                                        }))
                                },
                            )),
                    ),
            );
        }
        if let Some(picker) = &self.models {
            let weak = cx.weak_entity();
            root = root.child(
                popover(
                    "automation-model-picker",
                    Anchor::Slot(self.model_anchor.clone()),
                )
                .width(340.)
                .on_dismiss(move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.models = None;
                        cx.notify();
                    });
                })
                .child(self.render_model_settings(cx))
                .child(div().h(px(440.)).child(picker.clone())),
            );
        }
        if let Some(picker) = &self.project_picker {
            let weak = cx.weak_entity();
            root = root.child(
                popover(
                    "automation-project-picker",
                    Anchor::Slot(self.project_anchor.clone()),
                )
                .width(320.)
                .on_dismiss(move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.project_picker = None;
                        cx.notify();
                    });
                })
                .child(picker.clone()),
            );
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_automation() -> Automation {
        Automation {
            id: "auto-1".into(),
            name: "Nightly check".into(),
            prompt: "Run tests".into(),
            harness: "codex".into(),
            model: "gpt-5.4".into(),
            model_settings: HashMap::new(),
            cwd: "/tmp/project".into(),
            workspace_mode: "current".into(),
            worktree_cwd: String::new(),
            session_folder_id: String::new(),
            reuse_session: false,
            runtime_mode: "workspace-write".into(),
            trigger_kind: "time".into(),
            trigger_event: String::new(),
            schedule_kind: "daily".into(),
            minute: 0,
            time: "09:00".into(),
            day_of_week: 1,
            triggers: None,
            missed_run_grace_minutes: 60,
            enabled: true,
            next_run_at: 1_767_344_400_000,
            last_run_at: Some(1_767_258_000_000),
            last_run_status: Some("failed".into()),
            last_run_error: Some("Folder\n  not   found".into()),
            last_session_id: None,
            created_at: 1_767_000_000_000,
            updated_at: 1_767_258_000_000,
        }
    }

    #[test]
    fn row_status_and_error_summary_handle_failed_and_truncated_errors() {
        let mut auto = sample_automation();
        assert_eq!(
            row_status_badge(&auto).map(|(label, _, _)| label),
            Some("Failed")
        );
        assert_eq!(
            row_error_summary(&auto).as_deref(),
            Some("Folder not found")
        );

        auto.last_run_error = Some("x".repeat(150));
        let summary = row_error_summary(&auto).unwrap();
        assert!(summary.ends_with('…'));
        assert_eq!(summary.chars().count(), 121);

        auto.last_run_status = Some("succeeded".into());
        assert_eq!(
            row_status_badge(&auto).map(|(label, _, _)| label),
            Some("Succeeded")
        );
        assert_eq!(row_error_summary(&auto), None);
    }

    #[test]
    fn row_next_run_label_requires_enabled_and_positive_timestamp() {
        let mut auto = sample_automation();
        let label = row_next_run_label(&auto).expect("enabled with valid next_run_at");
        assert!(label.starts_with("Next: "));

        auto.enabled = false;
        assert_eq!(row_next_run_label(&auto), None);

        auto.enabled = true;
        auto.next_run_at = 0;
        assert_eq!(row_next_run_label(&auto), None);
    }
}
