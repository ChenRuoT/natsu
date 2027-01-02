// The pickers that open as flyouts beside a menu row: ModelPicker.tsx's
// ModelFlyout and SearchableProjectPicker.tsx's ProjectPickerPopover. Each
// owns a search field; arrows and Enter in it move and pick in the list.
use crate::{input, theme::*, workspace::project_name};
use gpui::{
    AnyElement, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, Role,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use natsu_core::catalog::{self, Model};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::provider::{self, Kind};

/// Friendly names used before a provider's live catalog arrives.
pub(crate) const CLAUDE_MODELS: &[(&str, &str)] = &[
    ("claude-sonnet-5", "Claude Sonnet 5"),
    ("claude-opus-5", "Claude Opus 5"),
    ("claude-opus-5-5", "Claude Opus 5.5"),
    ("claude-fable-5", "Claude Fable 5"),
    ("claude-opus-4-6", "Opus 4.6"),
    ("claude-sonnet-4-6", "Sonnet 4.6"),
    ("claude-haiku-4-5", "Haiku 4.5"),
    ("claude-opus-4-5", "Opus 4.5"),
];

/// The display name for a model id; `None` is the provider's default.
pub(crate) fn model_name(kind: Kind, model: Option<&str>) -> SharedString {
    if model.is_some_and(contains_account_id) {
        return kind.label().into();
    }
    match model {
        None => kind.label().into(),
        Some("sonnet") => "Sonnet".into(),
        Some("opus") => "Opus".into(),
        Some("haiku") => "Haiku".into(),
        Some(id) => CLAUDE_MODELS
            .iter()
            .find(|(model, _)| *model == id)
            .map_or_else(
                || {
                    if let Some(name) = id.strip_prefix("gpt-") {
                        let parts = name
                            .split('-')
                            .map(|part| match part {
                                "codex" => "Codex".into(),
                                "sol" => "Sol".into(),
                                "astra" => "Astra".into(),
                                "mini" => "Mini".into(),
                                "max" => "Max".into(),
                                other => other.to_owned(),
                            })
                            .collect::<Vec<String>>()
                            .join("-");
                        format!("GPT-{parts}").into()
                    } else {
                        id.to_owned().into()
                    }
                },
                |(_, name)| (*name).into(),
            ),
    }
}

/// Account metadata is never a model label, including stale fixture responses.
pub(crate) fn model_display_name(kind: Kind, id: &str, name: &str) -> SharedString {
    if name.trim().is_empty() || contains_account_id(name) {
        model_name(kind, Some(id))
    } else {
        name.to_owned().into()
    }
}
/// A model's name from a cached catalog, else its friendly fallback.
pub(crate) fn cached_model_name(kind: Kind, id: Option<&str>) -> SharedString {
    id.and_then(|id| catalog::cached_name(kind, id).map(|name| model_display_name(kind, id, &name)))
        .unwrap_or_else(|| model_name(kind, id))
}
/// saveRecentModelChoice: the pick moves to the front of the six recents.
pub(crate) fn remember_model(kind: Kind, model: Option<String>, cx: &mut gpui::App) {
    if cx.has_global::<crate::settings::Preferences>() {
        cx.update_global::<crate::settings::Preferences, _>(|prefs, _| {
            let choice = crate::settings::ModelChoice {
                provider: kind.id().into(),
                model,
            };
            prefs.recent_models.retain(|old| old != &choice);
            prefs.recent_models.insert(0, choice);
            prefs.recent_models.truncate(6);
        });
    }
}
/// The accessible name of a row's favorite star.
fn favorite_label(starred: bool, name: &str) -> String {
    if starred {
        tr_fmt("Remove {name} from favorites", &[("name", &name)])
    } else {
        tr_fmt("Add {name} to favorites", &[("name", &name)])
    }
}
fn contains_account_id(value: &str) -> bool {
    value.match_indices("account-").any(|(offset, _)| {
        let tail = &value[offset + "account-".len()..];
        let end = tail
            .find(|c: char| !c.is_ascii_hexdigit() && c != '-')
            .unwrap_or(tail.len());
        let token = tail[..end].trim_end_matches('-');
        let canonical = token.len() == 36
            && token.bytes().enumerate().all(|(i, b)| {
                if [8, 13, 18, 23].contains(&i) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            });
        (token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit())) || canonical
    })
}

#[cfg(test)]
mod model_label_tests {
    use super::*;

    #[gpui::test]
    fn remote_model_availability_comes_from_the_host(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let list = cx.new(|cx| {
                ModelList::new_for(
                    Kind::Codex,
                    None,
                    "remote://env/home/code",
                    Default::default(),
                    vec!["claude".into()],
                    true,
                    cx,
                )
            });
            list.update(cx, |list, cx| {
                list.remote_providers = Some(vec![Kind::Claude]);
                list.missing = vec![Kind::Codex];
                list.tab = ModelTab::Harness(Kind::Claude);
                assert!(list.hidden.is_empty());
                assert!(list.enabled(Kind::Claude));
                assert!(!list.enabled(Kind::Codex));
                assert!(!list.enabled(Kind::Cursor));
                // Until its host catalog arrives, no local Claude aliases
                // are advertised as available remote models.
                let entries = list.entries(cx);
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].id, None);
            });
        });
    }

    #[test]
    fn account_metadata_never_becomes_a_model_label() {
        for id in [
            "account-de37caea9106642f26b59835a2e9aa4f",
            "fixture-account-de37caea-9106-642f-26b5-9835a2e9aa4f",
        ] {
            let label = format!("{id} model");
            assert_eq!(model_name(Kind::Codex, Some(id)).as_ref(), "Codex");
            assert_eq!(
                model_display_name(Kind::Codex, id, &label).as_ref(),
                "Codex"
            );
            assert_eq!(
                model_display_name(Kind::Codex, "gpt-6.1-sol", &label).as_ref(),
                "GPT-6.1-Sol"
            );
        }
        assert_eq!(
            model_display_name(Kind::Codex, "custom-model", "My custom model").as_ref(),
            "My custom model"
        );
        assert_eq!(
            model_name(Kind::Codex, Some("custom-model")).as_ref(),
            "custom-model"
        );
    }

    #[gpui::test]
    fn remembered_favorites_and_recents_keep_provider_identity_and_busy_rules(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            let prefs = crate::settings::Preferences {
                model_picker_tab: Some("favorites".into()),
                favorite_models: vec![
                    crate::settings::ModelChoice {
                        provider: "codex".into(),
                        model: Some("gpt-saved".into()),
                    },
                    crate::settings::ModelChoice {
                        provider: "claude".into(),
                        model: Some("opus".into()),
                    },
                ],
                recent_models: vec![crate::settings::ModelChoice {
                    provider: "codex".into(),
                    model: Some("gpt-recent".into()),
                }],
                ..Default::default()
            };
            cx.set_global(prefs);
            let list = cx.new(|cx| {
                ModelList::new_for(
                    Kind::Codex,
                    Some("gpt-saved".into()),
                    "/work",
                    Default::default(),
                    Vec::new(),
                    false,
                    cx,
                )
            });
            let favorites = list.read(cx).entries(cx);
            assert_eq!(favorites.len(), 2);
            assert_eq!(favorites[0].kind, Kind::Codex);
            assert!(favorites[0].enabled);
            assert_eq!(favorites[1].kind, Kind::Claude);
            assert!(!favorites[1].enabled);
            list.update(cx, |list, _| list.tab = ModelTab::Harness(Kind::Codex));
            let rows = list.read(cx).entries(cx);
            assert_eq!(rows[1].id.as_deref(), Some("gpt-recent"));
            assert_eq!(rows[2].id.as_deref(), Some("gpt-saved"));
            assert_eq!(list.read(cx).current_index(cx), 2);
        });
    }

    type Picks = std::rc::Rc<std::cell::RefCell<Vec<(&'static str, Option<String>)>>>;

    /// A rendered picker over `project`, with `models` as `kind`'s live catalog.
    fn rendered_picker(
        cx: &mut gpui::TestAppContext,
        kind: Kind,
        project: &str,
        models: &[&str],
    ) -> (gpui::WindowHandle<ModelList>, Picks, Subscription) {
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    ModelList::new_for(
                        kind,
                        None,
                        project,
                        Default::default(),
                        Vec::new(),
                        true,
                        cx,
                    )
                })
            })
            .unwrap()
        });
        let picks = Picks::default();
        let output = picks.clone();
        let events = window
            .update(cx, |list, _, cx| {
                list.catalogs = vec![(
                    kind,
                    models
                        .iter()
                        .map(|id| Model {
                            id: (*id).into(),
                            name: (*id).into(),
                            alias_target: None,
                            efforts: Vec::new(),
                            default_effort: None,
                            fast: false,
                            thinking: false,
                            default: false,
                            tiers: Vec::new(),
                            controls: Vec::new(),
                        })
                        .collect(),
                )];
                list.remote_providers = list.remote_project.is_some().then(|| vec![kind]);
                cx.notify();
                cx.subscribe(&cx.entity(), move |_, _, picked: &ModelPicked, _| {
                    output.borrow_mut().push((picked.0.id(), picked.1.clone()))
                })
            })
            .unwrap();
        (window, picks, events)
    }
    /// Debug selectors are `'static`; leaking a few test strings is fine.
    fn star(ix: usize) -> &'static str {
        Box::leak(format!("model-star-{ix}").into_boxed_str())
    }
    fn click_star(visual: &mut gpui::VisualTestContext, ix: usize) {
        visual.refresh().unwrap();
        let bounds = visual
            .debug_bounds(star(ix))
            .unwrap_or_else(|| panic!("{} is rendered", star(ix)));
        visual.simulate_click(bounds.center(), Default::default());
        visual.refresh().unwrap();
    }
    fn favorites(cx: &gpui::App) -> Vec<(String, Option<String>)> {
        cx.global::<crate::settings::Preferences>()
            .favorite_models
            .iter()
            .map(|choice| (choice.provider.clone(), choice.model.clone()))
            .collect()
    }

    #[test]
    fn favorite_star_names_say_what_the_click_does() {
        assert_eq!(favorite_label(false, "Fast"), "Add Fast to favorites");
        assert_eq!(favorite_label(true, "Fast"), "Remove Fast from favorites");
    }

    #[gpui::test]
    fn star_toggles_a_favorite_without_picking_the_row(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(crate::settings::Preferences::default()));
        let (window, picks, _events) =
            rendered_picker(cx, Kind::Codex, "/work", &["example-model"]);
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        // Default (0) and the catalog's model (1) both get a star.
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("model-star-0").is_some());
        click_star(visual, 1);
        visual.update(|_, cx| {
            assert_eq!(
                favorites(cx),
                vec![("codex".into(), Some("example-model".into()))]
            )
        });
        assert!(picks.borrow().is_empty(), "the star never picks the row");
        window
            .update(visual, |list, _, cx| {
                assert_eq!(list.current, None);
                assert!(list.favorite(Kind::Codex, Some("example-model"), cx));
                assert!(
                    !cx.global::<crate::settings::Preferences>()
                        .recent_models
                        .iter()
                        .any(|c| c.model.is_some())
                );
                // The Favorites tab now lists it.
                list.tab = ModelTab::Favorites;
                let entries = list.entries(cx);
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].id.as_deref(), Some("example-model"));
                assert_eq!(entries[0].kind, Kind::Codex);
                cx.notify();
            })
            .unwrap();
        // Un-starring from the Favorites tab removes it again.
        click_star(visual, 0);
        visual.update(|_, cx| assert!(favorites(cx).is_empty()));
        assert!(picks.borrow().is_empty());
        window
            .update(visual, |list, _, cx| assert!(list.entries(cx).is_empty()))
            .unwrap();
    }

    #[gpui::test]
    fn picking_the_option_still_picks_and_leaves_favorites_alone(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(crate::settings::Preferences::default()));
        let (window, picks, _events) =
            rendered_picker(cx, Kind::Codex, "/work", &["example-model"]);
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.refresh().unwrap();
        // The option sits left of its star, so aim at the row's left edge.
        let star = visual.debug_bounds("model-star-1").unwrap();
        visual.simulate_click(
            gpui::point(star.left() - gpui::px(80.), star.center().y),
            Default::default(),
        );
        assert_eq!(
            *picks.borrow(),
            vec![("codex", Some("example-model".to_owned()))]
        );
        visual.update(|_, cx| assert!(favorites(cx).is_empty()));
    }

    #[gpui::test]
    fn every_favorite_row_has_a_star(cx: &mut gpui::TestAppContext) {
        let prefs = crate::settings::Preferences {
            favorite_models: vec![
                crate::settings::ModelChoice {
                    provider: "codex".into(),
                    model: Some("example-model".into()),
                },
                crate::settings::ModelChoice {
                    provider: "claude".into(),
                    model: None,
                },
            ],
            ..Default::default()
        };
        cx.update(|cx| cx.set_global(prefs));
        let (window, _picks, _events) = rendered_picker(cx, Kind::Codex, "/work", &[]);
        window
            .update(cx, |list, _, cx| {
                list.tab = ModelTab::Favorites;
                assert_eq!(list.entries(cx).len(), 2);
                cx.notify();
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.refresh().unwrap();
        assert!(visual.debug_bounds(star(0)).is_some());
        assert!(visual.debug_bounds(star(1)).is_some());
        assert!(visual.debug_bounds(star(2)).is_none());
    }

    #[gpui::test]
    fn remote_prefixed_model_is_favorited_and_picked_by_its_full_id(cx: &mut gpui::TestAppContext) {
        const REMOTE: &str = "hermes:example-vendor:example-model";
        cx.update(|cx| cx.set_global(crate::settings::Preferences::default()));
        let (window, picks, _events) =
            rendered_picker(cx, Kind::Hermes, "remote://env/home/code", &[REMOTE]);
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        // Default (0), then the host's model (1).
        click_star(visual, 1);
        visual.update(|_, cx| {
            assert_eq!(favorites(cx), vec![("hermes".into(), Some(REMOTE.into()))])
        });
        window
            .update(visual, |list, _, cx| {
                list.tab = ModelTab::Favorites;
                let entries = list.entries(cx);
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].kind, Kind::Hermes);
                assert_eq!(entries[0].id.as_deref(), Some(REMOTE));
                assert!(entries[0].enabled);
                list.pick(0, cx);
                cx.notify();
            })
            .unwrap();
        assert_eq!(*picks.borrow(), vec![("hermes", Some(REMOTE.to_owned()))]);
        // Toggling again from the Favorites row removes it.
        click_star(visual, 0);
        visual.update(|_, cx| assert!(favorites(cx).is_empty()));
        window
            .update(visual, |list, _, cx| {
                assert!(list.entries(cx).is_empty());
                assert!(!list.favorite(Kind::Hermes, Some(REMOTE), cx));
            })
            .unwrap();
    }
}

fn search_field<T: 'static>(
    label: &'static str,
    placeholder: &'static str,
    placeholder_alpha: f32,
    cx: &mut Context<T>,
) -> Entity<input::Input> {
    cx.new(|cx| input::Input::field(label, placeholder, content(placeholder_alpha), cx))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModelTab {
    Favorites,
    Harness(Kind),
}

struct ModelEntry {
    kind: Kind,
    id: Option<String>,
    name: SharedString,
    enabled: bool,
}

/// Maximum number of models that can be compared in parallel (including primary).
pub(crate) const MAX_COMPARE_MODELS: usize = 4;

/// The model the next turn uses; `None` is the provider's default.
pub(crate) struct ModelPicked(pub Kind, pub Option<String>);

/// Updated multi-model selection from Shift+click in [`ModelList`].
/// Index 0 is the primary model; remaining entries are parallel compare targets.
pub(crate) struct CompareModelsChanged(pub Vec<(Kind, Option<String>)>);

/// ModelFlyout: providers down a rail on the left, a search field over the
/// selected provider's models on the right. Switching providers is available
/// between turns.
pub(crate) struct ModelList {
    provider: Kind,
    /// The provider whose account came from the session; the others follow
    /// the account center's selection for `project`.
    session_provider: Kind,
    project: String,
    remote_project: Option<String>,
    remote_providers: Option<Vec<Kind>>,
    current: Option<String>,
    profiles: std::collections::HashMap<Kind, natsu_core::accounts::Profile>,
    catalogs: Vec<(Kind, Vec<Model>)>,
    errors: Vec<(Kind, String)>,
    expanded_error: Option<Kind>,
    loading: Vec<Kind>,
    /// Stale catalogs being refreshed behind their rows (no loading state).
    refreshing: Vec<Kind>,
    /// The latest discovery per provider; older answers are dropped.
    requests: std::collections::HashMap<Kind, u64>,
    next_request: u64,
    missing: Vec<Kind>,
    /// Local providers on the rail. Fixed while the list is open so rows never
    /// move under the pointer; before the first availability scan it holds
    /// only the session's provider and grows once, by appending.
    rail: Vec<Kind>,
    /// Every visible provider's availability was known when `rail` was built.
    rail_complete: bool,
    prefetched: bool,
    switch_allowed: bool,
    hidden: Vec<String>,
    /// QuickModelSelector.tsx: providers as tabs above the search and list.
    quick: bool,
    multi_select_allowed: bool,
    selected_models: Vec<(Kind, Option<String>)>,
    tab: ModelTab,
    highlighted: usize,
    search: Entity<input::Input>,
    dialog_focus: FocusHandle,
    _changed: Subscription,
}
impl EventEmitter<ModelPicked> for ModelList {}
impl EventEmitter<CompareModelsChanged> for ModelList {}
impl ModelList {
    /// `hidden` (the project's hidden provider IDs) is ignored for remote
    /// projects, whose host decides what is available. `switch_allowed`
    /// decides, before any prefetch, whether other providers can be picked.
    pub(crate) fn new_for(
        provider: Kind,
        current: Option<String>,
        project: &str,
        profile: natsu_core::accounts::Profile,
        hidden: Vec<String>,
        switch_allowed: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut profiles = crate::accounts::get(cx)
            .map(|center| {
                Kind::ALL
                    .into_iter()
                    .map(|kind| (kind, center.read(cx).selected(kind, project)))
                    .collect::<std::collections::HashMap<_, _>>()
            })
            .unwrap_or_default();
        profiles.insert(provider, profile);
        let search = search_field(tr("Search models"), tr("Search models"), 0.4, cx);
        let changed = cx.subscribe(&search, |this, _, _: &input::Changed, cx| {
            this.highlighted = this.current_index(cx);
            cx.notify();
        });
        let remote_project =
            natsu_core::remote::parse_remote_path(project).map(|_| project.to_owned());
        let local = remote_project.is_none();
        let mut list = Self {
            provider,
            session_provider: provider,
            project: project.to_owned(),
            remote_project,
            remote_providers: None,
            current,
            profiles,
            catalogs: Vec::new(),
            errors: Vec::new(),
            expanded_error: None,
            loading: Vec::new(),
            refreshing: Vec::new(),
            requests: Default::default(),
            next_request: 0,
            missing: Vec::new(),
            rail: vec![provider],
            rail_complete: false,
            prefetched: false,
            switch_allowed,
            hidden: if local { hidden } else { Vec::new() },
            quick: false,
            multi_select_allowed: false,
            selected_models: Vec::new(),
            tab: cx
                .try_global::<crate::settings::Preferences>()
                .and_then(|prefs| prefs.model_picker_tab.as_deref())
                .map(|tab| {
                    if tab == "favorites" {
                        ModelTab::Favorites
                    } else {
                        ModelTab::Harness(Kind::parse(tab).unwrap_or(provider))
                    }
                })
                .unwrap_or(ModelTab::Harness(provider)),
            highlighted: 0,
            search,
            dialog_focus: cx.focus_handle(),
            _changed: changed,
        };
        // Everything the first frame shows is settled here, synchronously
        // and without probing: the rail, a valid tab and cached catalogs.
        let snapshot = local.then(provider::cached_availability).flatten();
        if local {
            if let Some(snapshot) = &snapshot {
                // A known snapshot keeps the providers' usual order.
                list.rail.clear();
                list.grow_rail(snapshot);
            }
            if let ModelTab::Harness(kind) = list.tab
                && kind != provider
            {
                if list.is_hidden(kind) {
                    list.tab = ModelTab::Favorites;
                } else if !list.rail.contains(&kind)
                    // Merely opening the picker never starts Claude, Devin or
                    // Dsh for a remembered tab (neither cold nor stale).
                    || (crate::model_warmup::guarded(kind)
                        && !catalog::cached_for(kind, &list.profile(kind)).fresh)
                {
                    list.tab = ModelTab::Harness(provider);
                }
            }
            list.seed_catalogs(cx);
        }
        list.highlighted = list.current_index(cx);
        list.ensure_catalog(
            match list.tab {
                ModelTab::Harness(kind) => kind,
                ModelTab::Favorites => provider,
            },
            cx,
        );
        if local && crate::model_warmup::probes_enabled() {
            match snapshot {
                Some(snapshot) if list.rail_complete => {
                    // Refresh an expired snapshot for the next open; this
                    // open keeps its rail.
                    if snapshot.needs_refresh() {
                        crate::model_warmup::scan_then(cx, |_, _| {});
                    }
                    list.prefetch(cx);
                }
                _ => {
                    let this = cx.weak_entity();
                    crate::model_warmup::scan_then(cx, move |snapshot, cx| {
                        let _ = this.update(cx, |this, cx| this.availability_arrived(snapshot, cx));
                    });
                }
            }
        }
        list
    }
    /// The providers on the rail, in order. A remote host lists its own.
    fn rail_kinds(&self) -> Vec<Kind> {
        if self.remote_project.is_none() {
            return self.rail.clone();
        }
        Kind::ALL
            .into_iter()
            .filter(|kind| {
                *kind == self.provider
                    || self
                        .remote_providers
                        .as_ref()
                        .is_some_and(|providers| providers.contains(kind))
            })
            .collect()
    }
    fn is_hidden(&self, kind: Kind) -> bool {
        self.hidden.iter().any(|id| id == kind.id())
    }
    fn profile(&self, kind: Kind) -> natsu_core::accounts::Profile {
        self.profiles.get(&kind).cloned().unwrap_or_default()
    }
    /// Re-reads the account center's selection for every provider but the
    /// session's, whose account the list was opened with.
    fn refresh_profiles(&mut self, cx: &gpui::App) {
        let Some(center) = crate::accounts::get(cx) else {
            return;
        };
        for kind in Kind::ALL {
            if kind != self.session_provider {
                let profile = center.read(cx).selected(kind, &self.project);
                self.profiles.insert(kind, profile);
            }
        }
    }
    /// Whether the visible tab lists `kind`'s models.
    fn tab_shows(&self, kind: Kind, cx: &gpui::App) -> bool {
        match self.tab {
            ModelTab::Harness(shown) => shown == kind,
            ModelTab::Favorites => {
                cx.try_global::<crate::settings::Preferences>()
                    .is_some_and(|prefs| {
                        prefs
                            .favorite_models
                            .iter()
                            .any(|choice| Kind::parse(&choice.provider) == Some(kind))
                    })
            }
        }
    }
    /// Appends the session's provider and the providers `snapshot` knows to
    /// be installed and visible to the rail, and takes its missing providers.
    fn grow_rail(&mut self, snapshot: &provider::AvailabilitySnapshot) {
        for kind in Kind::ALL {
            if !self.rail.contains(&kind)
                && (kind == self.provider || (!self.is_hidden(kind) && snapshot.installed(kind)))
            {
                self.rail.push(kind);
            }
            match snapshot.known(kind) {
                Some(false) if !self.missing.contains(&kind) => self.missing.push(kind),
                Some(true) => self.missing.retain(|k| *k != kind),
                _ => {}
            }
        }
        self.rail_complete = Kind::ALL
            .into_iter()
            .all(|kind| self.is_hidden(kind) || snapshot.known(kind).is_some());
    }
    /// Cached catalogs for the providers this list can show, read under
    /// natsu-core's lock for exactly this list's accounts.
    fn seed_catalogs(&mut self, cx: &gpui::App) {
        let mut kinds = self.rail.clone();
        if let ModelTab::Harness(kind) = self.tab {
            kinds.push(kind);
        }
        if let Some(prefs) = cx.try_global::<crate::settings::Preferences>() {
            kinds.extend(
                prefs
                    .favorite_models
                    .iter()
                    .filter_map(|choice| Kind::parse(&choice.provider)),
            );
        }
        for kind in kinds {
            if self.catalogs.iter().any(|(k, _)| *k == kind) {
                continue;
            }
            if let Some(models) = catalog::cached_for(kind, &self.profile(kind)).models {
                self.catalogs.push((kind, models));
            }
        }
    }
    /// The first availability scan finished after a cold open: the rail grows
    /// once, by appending, and the tab, search and highlight stay.
    fn availability_arrived(
        &mut self,
        snapshot: provider::AvailabilitySnapshot,
        cx: &mut Context<Self>,
    ) {
        if self.rail_complete {
            return;
        }
        let before = self.highlighted_entry(cx);
        self.grow_rail(&snapshot);
        self.rail_complete = true;
        self.seed_catalogs(cx);
        self.keep_highlight(before, cx);
        cx.notify();
        self.prefetch(cx);
    }
    /// B+: once per local list, queue the remaining installed, visible,
    /// unguarded providers' catalogs at background concurrency 1.
    fn prefetch(&mut self, cx: &mut Context<Self>) {
        if self.prefetched || self.remote_project.is_some() || !self.switch_allowed {
            return;
        }
        let Some(snapshot) = provider::cached_availability() else {
            return;
        };
        self.prefetched = true;
        let jobs = crate::model_warmup::prefetch_targets(&self.rail, &self.hidden, &snapshot)
            .into_iter()
            .filter(|kind| !self.loading.contains(kind) && !self.refreshing.contains(kind))
            .map(|kind| (kind, self.profile(kind)))
            .collect();
        crate::model_warmup::enqueue(jobs, crate::model_warmup::Tier::Prefetch, cx);
    }
    /// Shows `kind`'s cached catalog at once and, automatically (open, hover,
    /// tab select), discovers it only when it is missing or stale; a fresh
    /// catalog costs no work. Automatic discovery runs in the background
    /// mode: it joins a probe already running, and starts none for an account
    /// that is signing in or pausing after a failure. Stale rows then stay;
    /// without rows the reason shows with Retry. Only Retry forces a probe.
    fn ensure_catalog(&mut self, kind: Kind, cx: &mut Context<Self>) {
        if self.remote_project.is_some() {
            // The host answers for every provider at once; a failed answer
            // waits for Retry.
            if !self.catalogs.iter().any(|(k, _)| *k == kind)
                && !self.errors.iter().any(|(k, _)| *k == kind)
            {
                self.start_discovery(kind, catalog::FetchMode::Normal, false, cx);
            }
            return;
        }
        let cached = catalog::cached_for(kind, &self.profile(kind));
        let seeded = cached.models.is_some();
        if let Some(models) = cached.models {
            self.catalogs.retain(|(k, _)| *k != kind);
            self.catalogs.push((kind, models));
            self.errors.retain(|(k, _)| *k != kind);
        }
        if cached.fresh || self.loading.contains(&kind) || self.refreshing.contains(&kind) {
            return;
        }
        if !cached.in_flight {
            let blocked = if cached.auth_in_progress {
                Some(tr_fmt(
                    "Sign in to continue using {provider}.",
                    &[("provider", &kind.label())],
                ))
            } else {
                cached.backoff_error
            };
            if let Some(error) = blocked {
                if !seeded {
                    self.errors.retain(|(k, _)| *k != kind);
                    self.errors.push((kind, error));
                }
                return;
            }
        }
        // Stale rows stay while a quiet refresh runs.
        self.start_discovery(kind, catalog::FetchMode::Background, seeded, cx);
    }
    /// Explicit Retry: re-resolve the binary and probe past any backoff.
    fn retry(&mut self, kind: Kind, cx: &mut Context<Self>) {
        if self.remote_project.is_some() {
            self.loading.clear();
        }
        self.errors.retain(|(k, _)| *k != kind);
        if self.expanded_error == Some(kind) {
            self.expanded_error = None;
        }
        self.start_discovery(kind, catalog::FetchMode::Force, false, cx);
    }
    fn toggle_error_details(&mut self, kind: Option<Kind>) {
        if self.expanded_error == kind {
            self.expanded_error = None;
        } else {
            self.expanded_error = kind;
        }
    }
    fn start_discovery(
        &mut self,
        kind: Kind,
        mode: catalog::FetchMode,
        quiet: bool,
        cx: &mut Context<Self>,
    ) {
        if !crate::model_warmup::probes_enabled() || self.loading.contains(&kind) {
            return;
        }
        if let Some(project) = self.remote_project.clone() {
            self.loading = Kind::ALL.to_vec();
            let work = cx
                .background_executor()
                .spawn(async move { catalog::remote_catalog(&project) });
            cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    this.loading.clear();
                    match result {
                        Ok(catalog) => {
                            this.missing = Kind::ALL
                                .into_iter()
                                .filter(|kind| !catalog.providers.contains(kind))
                                .collect();
                            this.remote_providers = Some(catalog.providers);
                            this.catalogs = catalog.models.into_iter().collect();
                            this.errors = catalog.errors.into_iter().collect();
                            if let ModelTab::Harness(selected) = this.tab
                                && this.missing.contains(&selected)
                                && selected != this.provider
                            {
                                this.tab = ModelTab::Harness(this.provider);
                            }
                        }
                        Err(error) => {
                            this.errors = Kind::ALL
                                .into_iter()
                                .map(|kind| (kind, error.clone()))
                                .collect();
                        }
                    }
                    this.highlighted = this.current_index(cx);
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        self.refreshing.retain(|k| *k != kind);
        if quiet {
            self.refreshing.push(kind);
        } else {
            self.loading.push(kind);
            self.errors.retain(|(k, _)| *k != kind);
        }
        self.next_request += 1;
        let request = self.next_request;
        self.requests.insert(kind, request);
        let profile = self.profile(kind);
        let version = catalog::cached_for(kind, &profile).version;
        let work = cx.background_executor().spawn({
            let profile = profile.clone();
            async move {
                // Retry re-resolves the binary first, past a rejected
                // same-named one, so a CLI installed meanwhile is found.
                let installed = (mode == catalog::FetchMode::Force)
                    .then(|| provider::refresh_availability_kind(kind, true));
                let result = catalog::models_with(kind, &profile, mode);
                // Missing is a fact about the binary, not about the message it
                // produced; catalog errors never mark a provider missing. The
                // shared snapshot is read last, so an older, superseded Retry
                // never overrides a newer fact.
                let missing = result.is_err()
                    && !provider::cached_availability()
                        .and_then(|snapshot| snapshot.known(kind))
                        .or(installed)
                        .unwrap_or_else(|| provider::refresh_availability_kind(kind, false));
                (result, missing)
            }
        });
        cx.spawn(async move |this, cx| {
            let (result, missing) = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.requests.get(&kind) != Some(&request) {
                    return;
                }
                this.requests.remove(&kind);
                this.loading.retain(|k| *k != kind);
                this.refreshing.retain(|k| *k != kind);
                // Arriving rows never move the highlight on another tab, and
                // keep it on the same model on this one.
                let shown = this.tab_shows(kind, cx);
                let before = shown.then(|| this.highlighted_entry(cx)).flatten();
                this.refresh_profiles(cx);
                // An account switch, sign-in or CLI update outdated this
                // answer while it ran. The rows it replaced belong to that
                // older account or version, so they go first; then the cache
                // is read again and, if needed, fetched again.
                if this.profile(kind) != profile
                    || catalog::cached_for(kind, &profile).version != version
                {
                    this.catalogs.retain(|(k, _)| *k != kind);
                    this.errors.retain(|(k, _)| *k != kind);
                    this.ensure_catalog(kind, cx);
                    if shown {
                        this.keep_highlight(before, cx);
                    }
                    cx.notify();
                    return;
                }
                match result {
                    Ok(models) => {
                        this.catalogs.retain(|(k, _)| *k != kind);
                        this.catalogs.push((kind, models));
                        this.errors.retain(|(k, _)| *k != kind);
                    }
                    // A failed refresh keeps the stale rows it was hiding behind.
                    Err(_) if quiet => {}
                    Err(error) => {
                        this.errors.retain(|(k, _)| *k != kind);
                        this.errors.push((kind, error));
                    }
                }
                this.missing.retain(|k| *k != kind);
                if missing {
                    this.missing.push(kind);
                }
                if shown {
                    this.keep_highlight(before, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn highlighted_entry(&self, cx: &gpui::App) -> Option<(Kind, Option<String>)> {
        self.entries(cx)
            .into_iter()
            .nth(self.highlighted)
            .map(|entry| (entry.kind, entry.id))
    }
    /// After rows change behind the list, the same model stays highlighted.
    fn keep_highlight(&mut self, before: Option<(Kind, Option<String>)>, cx: &gpui::App) {
        let entries = self.entries(cx);
        if let Some(ix) = before.and_then(|(kind, id)| {
            entries
                .iter()
                .position(|entry| entry.kind == kind && entry.id == id)
        }) {
            self.highlighted = ix;
        } else {
            self.highlighted = self.highlighted.min(entries.len().saturating_sub(1));
        }
    }
    /// The quick composer's inline selector: providers in a row of tabs,
    /// a favorite star on every model, and no hover-to-switch.
    pub(crate) fn quick(mut self, cx: &mut Context<Self>) -> Self {
        self.quick = true;
        self.search.update(cx, |search, cx| {
            search.set_placeholder(tr("Search models…"), cx)
        });
        self
    }
    /// Follow a pick made through this list, keeping it open.
    pub(crate) fn set_current(
        &mut self,
        kind: Kind,
        model: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.provider = kind;
        self.current = model;
        cx.notify();
    }
    /// The live catalog entry behind a choice, once discovery has run.
    pub(crate) fn catalog_model(&self, kind: Kind, id: Option<&str>) -> Option<&Model> {
        let models = &self.catalogs.iter().find(|(k, _)| *k == kind)?.1;
        match id {
            Some(id) => models.iter().find(|m| m.id == id),
            None => models.iter().find(|m| m.default).or(models.first()),
        }
    }
    fn favorite(&self, kind: Kind, id: Option<&str>, cx: &gpui::App) -> bool {
        cx.try_global::<crate::settings::Preferences>()
            .is_some_and(|prefs| {
                prefs
                    .favorite_models
                    .iter()
                    .any(|c| c.provider == kind.id() && c.model.as_deref() == id)
            })
    }
    fn toggle_favorite(&mut self, kind: Kind, id: Option<String>, cx: &mut Context<Self>) {
        if !cx.has_global::<crate::settings::Preferences>() {
            return;
        }
        cx.update_global::<crate::settings::Preferences, _>(|prefs, _| {
            let before = prefs.favorite_models.len();
            prefs
                .favorite_models
                .retain(|c| !(c.provider == kind.id() && c.model == id));
            if prefs.favorite_models.len() == before {
                prefs.favorite_models.push(crate::settings::ModelChoice {
                    provider: kind.id().into(),
                    model: id,
                });
            }
        });
        cx.notify();
    }
    pub(crate) fn search_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
    fn query(&self, cx: &gpui::App) -> String {
        self.search.read(cx).content.to_lowercase()
    }
    fn entries(&self, cx: &gpui::App) -> Vec<ModelEntry> {
        let ModelTab::Harness(kind) = self.tab else {
            let query = self.query(cx);
            return cx
                .try_global::<crate::settings::Preferences>()
                .into_iter()
                .flat_map(|prefs| &prefs.favorite_models)
                .filter_map(|choice| {
                    let kind = Kind::parse(&choice.provider)?;
                    if kind != self.provider && self.hidden.iter().any(|id| id == kind.id()) {
                        return None;
                    }
                    let name = self.saved_model_name(kind, choice.model.as_deref());
                    let name: SharedString = format!("{} · {}", kind.label(), name).into();
                    if !query.is_empty() && !name.to_lowercase().contains(&query) {
                        return None;
                    }
                    Some(ModelEntry {
                        kind,
                        id: choice.model.clone(),
                        name,
                        enabled: self.enabled(kind),
                    })
                })
                .collect();
        };
        let enabled = self.enabled(kind);
        let mut entries = vec![ModelEntry {
            kind,
            id: None,
            name: tr("Default").into(),
            enabled,
        }];
        if let Some(prefs) = cx.try_global::<crate::settings::Preferences>() {
            for choice in &prefs.recent_models {
                if choice.provider == kind.id()
                    && choice.model.is_some()
                    && !entries.iter().any(|entry| entry.id == choice.model)
                {
                    entries.push(ModelEntry {
                        kind,
                        id: choice.model.clone(),
                        name: self.saved_model_name(kind, choice.model.as_deref()),
                        enabled,
                    });
                }
            }
        }
        if let Some((_, catalog)) = self.catalogs.iter().find(|(k, _)| *k == kind) {
            let additional: Vec<_> = catalog
                .iter()
                .filter(|model| {
                    model.id != "default"
                        && !entries
                            .iter()
                            .any(|entry| entry.id.as_deref() == Some(model.id.as_str()))
                })
                .map(|model| ModelEntry {
                    kind,
                    id: Some(model.id.clone()),
                    name: model_display_name(kind, &model.id, &model.name),
                    enabled,
                })
                .collect();
            entries.extend(additional);
        } else if kind == Kind::Claude && self.remote_project.is_none() {
            // Stable CLI aliases remain usable while discovery is loading.
            let additional: Vec<_> = [("sonnet", "Sonnet"), ("opus", "Opus"), ("haiku", "Haiku")]
                .into_iter()
                .filter(|(id, _)| !entries.iter().any(|entry| entry.id.as_deref() == Some(*id)))
                .map(|(id, name)| ModelEntry {
                    kind,
                    id: Some(id.into()),
                    name: name.into(),
                    enabled,
                })
                .collect();
            entries.extend(additional);
        }
        // An override from the environment that the catalog doesn't name.
        if kind == self.provider
            && let Some(id) = &self.current
            && !entries.iter().any(|e| e.id.as_ref() == Some(id))
        {
            entries.push(ModelEntry {
                kind,
                id: Some(id.clone()),
                name: model_name(kind, Some(id)),
                enabled,
            });
        }
        let query = self.query(cx);
        entries
            .into_iter()
            .filter(|e| {
                query.is_empty()
                    || format!("{} {}", e.name, kind.label())
                        .to_lowercase()
                        .contains(&query)
            })
            .collect()
    }
    fn enabled(&self, kind: Kind) -> bool {
        (kind == self.provider || self.switch_allowed)
            && !self.missing.contains(&kind)
            && (self.remote_project.is_none()
                || self
                    .remote_providers
                    .as_ref()
                    .is_some_and(|providers| providers.contains(&kind)))
    }
    fn saved_model_name(&self, kind: Kind, id: Option<&str>) -> SharedString {
        self.catalogs
            .iter()
            .find(|(provider, _)| *provider == kind)
            .and_then(|(_, models)| models.iter().find(|model| Some(model.id.as_str()) == id))
            .map(|model| model_display_name(kind, &model.id, &model.name))
            .unwrap_or_else(|| model_name(kind, id))
    }
    fn current_index(&self, cx: &gpui::App) -> usize {
        self.entries(cx)
            .iter()
            .position(|entry| entry.kind == self.provider && entry.id == self.current)
            .unwrap_or(0)
    }
    fn select_tab(&mut self, tab: ModelTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.expanded_error = None;
        if cx.has_global::<crate::settings::Preferences>() {
            cx.update_global::<crate::settings::Preferences, _>(|prefs, _| {
                prefs.model_picker_tab = Some(
                    match tab {
                        ModelTab::Favorites => "favorites",
                        ModelTab::Harness(kind) => kind.id(),
                    }
                    .into(),
                );
            });
        }
        // A cached catalog shows at once; only a missing or stale one is
        // fetched (stale rows stay while it refreshes), and never past a
        // failure's pause or a sign-in.
        if let ModelTab::Harness(kind) = tab {
            self.ensure_catalog(kind, cx);
        }
        self.search.update(cx, |search, cx| {
            search.take(cx);
        });
        self.highlighted = self.current_index(cx);
        window.focus(&self.search.focus_handle(cx), cx);
        cx.notify();
    }
    fn step(&mut self, direction: isize, cx: &mut Context<Self>) {
        let count = self.entries(cx).len();
        if count > 0 {
            self.highlighted =
                (self.highlighted as isize + direction).clamp(0, count as isize - 1) as usize;
            cx.notify();
        }
    }
    pub(crate) fn with_multi_select(
        mut self,
        allowed: bool,
        selected: Vec<(Kind, Option<String>)>,
    ) -> Self {
        let allowed = allowed && self.remote_project.is_none();
        self.multi_select_allowed = allowed;
        if allowed {
            let mut deduped = Vec::new();
            for item in selected {
                if !deduped.contains(&item) && deduped.len() < MAX_COMPARE_MODELS {
                    deduped.push(item);
                }
            }
            if deduped.is_empty() {
                deduped.push((self.provider, self.current.clone()));
            }
            self.selected_models = deduped;
        } else {
            self.selected_models.clear();
        }
        self
    }
    fn is_multi_selected(&self, kind: Kind, id: &Option<String>) -> bool {
        self.multi_select_allowed
            && self
                .selected_models
                .iter()
                .any(|(k, m)| *k == kind && m == id)
    }
    fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries(cx).into_iter().nth(ix)
            && entry.enabled
        {
            remember_model(entry.kind, entry.id.clone(), cx);
            cx.emit(ModelPicked(entry.kind, entry.id));
        }
    }
    fn toggle_multi_select(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !self.multi_select_allowed {
            return;
        }
        let Some(entry) = self.entries(cx).into_iter().nth(ix) else {
            return;
        };
        if !entry.enabled {
            return;
        }
        if self.selected_models.is_empty() {
            self.selected_models
                .push((self.provider, self.current.clone()));
        }
        let key = (entry.kind, entry.id);
        if let Some(pos) = self.selected_models.iter().position(|item| item == &key) {
            if self.selected_models.len() <= 1 {
                return;
            }
            self.selected_models.remove(pos);
            if pos == 0
                && let Some((primary_kind, primary_model)) = self.selected_models.first()
            {
                self.provider = *primary_kind;
                self.current = primary_model.clone();
            }
        } else {
            if self.selected_models.len() >= MAX_COMPARE_MODELS {
                return;
            }
            remember_model(key.0, key.1.clone(), cx);
            self.selected_models.push(key);
        }
        cx.emit(CompareModelsChanged(self.selected_models.clone()));
        cx.notify();
    }
    fn tab(&self, tab: ModelTab, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.tab == tab;
        let (id, label): (&'static str, SharedString) = match tab {
            ModelTab::Favorites => ("model-tab-favorites", tr("Favorites").into()),
            ModelTab::Harness(kind) => (
                if kind == Kind::Claude {
                    "model-tab-claude"
                } else if kind == Kind::Codex {
                    "model-tab-codex"
                } else {
                    kind.id()
                },
                kind.label().into(),
            ),
        };
        div()
            .id(id)
            .role(Role::Tab)
            .aria_label(label)
            .aria_selected(selected)
            .group(id)
            .cursor_pointer()
            .flex_shrink_0()
            .size(px(32.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .when(selected, |d| d.bg(content(0.12)))
            .when(!selected, |d| d.hover(|s| s.bg(content(0.08))))
            .child(match tab {
                ModelTab::Favorites => icon(if selected { "star-filled" } else { "star" }, 16.)
                    .text_color(content(if selected { 1. } else { 0.45 }))
                    .group_hover(id, |s| s.text_color(content(1.)))
                    .into_any_element(),
                ModelTab::Harness(kind) => provider_icon(kind.id(), 16.).into_any_element(),
            })
            // Hovering an unselected provider selects it, as in the rail.
            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                if *hovered && !this.quick {
                    this.select_tab(tab, window, cx);
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.select_tab(tab, window, cx)))
            .into_any()
    }
}
impl Render for ModelList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.quick {
            return self.render_quick(cx);
        }
        let entries = self.entries(cx);
        let kind = match self.tab {
            ModelTab::Harness(kind) => Some(kind),
            _ => None,
        };
        let loading = kind.is_some_and(|kind| self.loading.contains(&kind));
        let error = kind.and_then(|kind| {
            self.errors
                .iter()
                .find(|(k, _)| *k == kind)
                .map(|(_, error)| error.clone())
        });
        let empty = match (self.tab, self.query(cx).is_empty()) {
            (ModelTab::Favorites, true) if entries.is_empty() => Some(tr("No favorite models")),
            _ if entries.is_empty() => Some(tr("No matching models")),
            _ => None,
        };
        let rows: Vec<AnyElement> = entries
            .into_iter()
            .enumerate()
            .map(|(ix, entry)| {
                let highlighted = self.highlighted == ix && entry.enabled;
                let current = entry.kind == self.provider && entry.id == self.current;
                let multi_selected = self.is_multi_selected(entry.kind, &entry.id);
                let checked = current || multi_selected;
                let starred = self.favorite(entry.kind, entry.id.as_deref(), cx);
                let (star_kind, star_id) = (entry.kind, entry.id.clone());
                let row_group: SharedString = format!("model-row-{ix}").into();
                div()
                    .id(("model-row", ix))
                    .group(row_group.clone())
                    .flex_shrink_0()
                    .h(px(32.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .text_color(content(if entry.enabled { 1. } else { 0.3 }))
                    .when(highlighted, |d| d.bg(content(0.1)))
                    .when(!highlighted && multi_selected && self.selected_models.len() > 1, |d| {
                        d.bg(content(0.06))
                    })
                    .when(!highlighted && entry.enabled, |d| {
                        d.hover(|s| s.bg(content(0.05)))
                    })
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.highlighted = ix;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .id(("model-option", ix))
                            .role(Role::ListBoxOption)
                            .aria_label(entry.name.clone())
                            .aria_selected(checked)
                            .when(!entry.enabled, |d| {
                                d.aria_description(if self.missing.contains(&entry.kind) {
                                    if self.remote_project.is_some() { tr("This provider is not installed on the connected machine. Install it there, then retry model discovery") } else { tr("This provider is not installed. Install it, then retry model discovery") }
                                } else {
                                    tr("Wait for the current turn to finish before switching providers")
                                })
                            })
                            .cursor_pointer()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .px_1()
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(6.))
                                    .truncate()
                                    .child(entry.name.clone()),
                            )
                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                if this.multi_select_allowed && event.modifiers().shift {
                                    this.toggle_multi_select(ix, cx);
                                } else {
                                    this.pick(ix, cx);
                                }
                            })),
                    )
                    .child(
                        div()
                            .id(("model-star", ix))
                            .debug_selector(move || format!("model-star-{ix}"))
                            .role(Role::Button)
                            .aria_label(favorite_label(starred, &entry.name))
                            .cursor_pointer()
                            .size(px(24.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            // Revealed by hovering the row until it is a favorite.
                            .when(!starred, |d| {
                                d.opacity(0.)
                                    .group_hover(row_group.clone(), |s| s.opacity(1.))
                            })
                            .child(
                                icon(if starred { "star-filled" } else { "star" }, 14.)
                                    .text_color(content(if starred { 0.6 } else { 0.35 })),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_favorite(star_kind, star_id.clone(), cx)
                            })),
                    )
                    .when(checked, |d| {
                        d.child(
                            div()
                                .size(px(24.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("check-2", 14.).text_color(
                                    if multi_selected && self.selected_models.len() > 1 {
                                        accent_color()
                                    } else {
                                        content(0.55)
                                    },
                                )),
                        )
                    })
                    .into_any()
            })
            .collect();
        crate::modal::dialog_shell("model-flyout", tr("Models"), &self.dialog_focus)
            .size_full()
            .min_h_0()
            .flex()
            .capture_action(cx.listener(|this, _: &input::Up, _, cx| {
                this.step(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Down, _, cx| {
                this.step(1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Submit, _, cx| {
                this.pick(this.highlighted, cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .id("model-providers")
                    .role(Role::TabList)
                    .aria_label(tr("Providers"))
                    .w(px(44.))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .items_center()
                    .gap_1()
                    .p(px(6.))
                    .border_r_1()
                    .border_color(content(0.07))
                    .child(self.tab(ModelTab::Favorites, cx))
                    .children(
                        self.rail_kinds()
                            .into_iter()
                            .map(|kind| self.tab(ModelTab::Harness(kind), cx)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py(px(10.))
                            .border_b_1()
                            .border_color(content(0.07))
                            .text_color(content(1.))
                            .child(icon("search", 14.).text_color(content(0.5)))
                            .child(div().flex_1().min_w_0().child(self.search.clone())),
                    )
                    .child(
                        div()
                            .id("model-list")
                            .role(Role::ListBox)
                            .aria_label(tr("Models"))
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p_1()
                            .flex()
                            .flex_col()
                            .when_some(empty, |d, text| {
                                d.child(
                                    div()
                                        .px_2()
                                        .py_3()
                                        .text_size(px(12.))
                                        .text_color(content(0.5))
                                        .child(text),
                                )
                            })
                            .children(rows)
                            .when(loading, |d| {
                                d.child(
                                    div()
                                        .px_2()
                                        .py_2()
                                        .text_size(px(12.))
                                        .text_color(content(0.5))
                                        .child(tr("Loading models…")),
                                )
                            }),
                    )
                    .when(self.multi_select_allowed, |d| {
                        let count = self.selected_models.len();
                        let label = if count > 1 {
                            tr_fmt(
                                "{count}/{max} models selected · Shift+click to toggle",
                                &[("count", &count), ("max", &MAX_COMPARE_MODELS)],
                            )
                        } else {
                            tr_fmt(
                                "Shift+click to compare up to {max} models",
                                &[("max", &MAX_COMPARE_MODELS)],
                            )
                        };
                        d.child(
                            div()
                                .id("model-compare-hint")
                                .flex_shrink_0()
                                .border_t_1()
                                .border_color(content(0.07))
                                .px_3()
                                .py(px(6.))
                                .text_size(px(11.))
                                .text_color(content(if count > 1 { 0.75 } else { 0.45 }))
                                .child(label),
                        )
                    })
                    .when_some(error, |d, error| {
                        let (summary, has_details) = model_error_summary(&error);
                        let details_open =
                            has_details && kind.is_some() && self.expanded_error == kind;
                        d.child(
                            div()
                                .id("model-error-card")
                                .flex_shrink_0()
                                .border_t_1()
                                .border_color(content(0.07))
                                .px_3()
                                .py_2()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .id("model-error-summary")
                                        .line_clamp(2)
                                        .text_ellipsis()
                                        .text_size(px(12.))
                                        .text_color(content(0.75))
                                        .child(summary),
                                )
                                .when(details_open, |card| {
                                    card.child(
                                        div()
                                            .id("model-error-details")
                                            .debug_selector(|| "model-error-details".into())
                                            .max_h(px(110.))
                                            .overflow_y_scroll()
                                            .rounded(px(6.))
                                            .bg(content(0.05))
                                            .px_2()
                                            .py(px(6.))
                                            .text_size(px(11.))
                                            .text_color(content(0.55))
                                            .child(error.clone()),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .id("retry-models")
                                                .debug_selector(|| "retry-models".into())
                                                .role(Role::Button)
                                                .aria_label(tr("Retry model discovery"))
                                                .cursor_pointer()
                                                .px_2()
                                                .py_1()
                                                .rounded(px(6.))
                                                .bg(content(0.08))
                                                .hover(|s| s.bg(content(0.14)))
                                                .text_size(px(12.))
                                                .text_color(content(0.9))
                                                .child(tr("Retry"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(kind) = kind {
                                                        this.retry(kind, cx);
                                                        cx.notify();
                                                    }
                                                })),
                                        )
                                        .when(has_details, |actions| {
                                            actions.child(
                                                div()
                                                    .id("toggle-model-error-details")
                                                    .debug_selector(|| {
                                                        "toggle-model-error-details".into()
                                                    })
                                                    .role(Role::Button)
                                                    .aria_label(if details_open {
                                                        tr("Hide error details")
                                                    } else {
                                                        tr("Show error details")
                                                    })
                                                    .cursor_pointer()
                                                    .px_2()
                                                    .py_1()
                                                    .rounded(px(6.))
                                                    .hover(|s| s.bg(content(0.06)))
                                                    .text_size(px(11.))
                                                    .text_color(content(0.55))
                                                    .child(if details_open {
                                                        tr("Hide details")
                                                    } else {
                                                        tr("Show details")
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.toggle_error_details(kind);
                                                            cx.notify();
                                                        },
                                                    )),
                                            )
                                        }),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }
}
const MODEL_ERROR_SUMMARY_LINES: usize = 2;
const MODEL_ERROR_SUMMARY_CHARS: usize = 220;

/// Extracts a concise summary from a provider discovery error (up to two
/// non-empty lines and a bounded character count) and reports whether the full
/// error has additional details to reveal on demand.
fn model_error_summary(error: &str) -> (String, bool) {
    let trimmed = error.trim();
    let lines: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return (String::new(), false);
    }
    let joined = lines
        .iter()
        .take(MODEL_ERROR_SUMMARY_LINES)
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    let mut summary: String = joined.chars().take(MODEL_ERROR_SUMMARY_CHARS).collect();
    let char_truncated = joined.chars().count() > MODEL_ERROR_SUMMARY_CHARS;
    if char_truncated {
        summary.push('…');
    }
    let has_details =
        char_truncated || lines.len() > 1 || summary.chars().count() > 32 || summary != trimmed;
    (summary, has_details)
}

impl ModelList {
    fn render_quick(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let entries = self.entries(cx);
        let kind = match self.tab {
            ModelTab::Harness(kind) => Some(kind),
            _ => None,
        };
        let loading = kind.is_some_and(|kind| self.loading.contains(&kind));
        let query = !self.query(cx).is_empty();
        let empty = entries.is_empty().then(|| {
            if query {
                tr("No matching models")
            } else if kind.is_none() {
                tr("No favorite models")
            } else if loading {
                tr("Loading models…")
            } else {
                tr("No models")
            }
        });
        let favorites = kind.is_none();
        let rows: Vec<AnyElement> = entries
            .into_iter()
            .enumerate()
            .map(|(ix, entry)| {
                let highlighted = self.highlighted == ix;
                let current = entry.kind == self.provider && entry.id == self.current;
                let multi_selected = self.is_multi_selected(entry.kind, &entry.id);
                let checked = current || multi_selected;
                let starred = self.favorite(entry.kind, entry.id.as_deref(), cx);
                let (star_kind, star_id) = (entry.kind, entry.id.clone());
                div()
                    .id(("quick-model", ix))
                    .group("quick-model-row")
                    .flex_shrink_0()
                    .h(px(32.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .when(highlighted, |d| d.bg(content(0.1)))
                    .when(!highlighted, |d| d.hover(|s| s.bg(content(0.06))))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.highlighted = ix;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .id(("quick-model-option", ix))
                            .role(Role::ListBoxOption)
                            .aria_label(entry.name.clone())
                            .aria_selected(checked)
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(13.))
                            .text_color(content(1.))
                            .when(!entry.enabled, |d| d.opacity(0.35))
                            .when(entry.enabled, |d| d.cursor_pointer())
                            .when(favorites, |d| d.child(provider_icon(entry.kind.id(), 14.)))
                            .child(div().min_w_0().truncate().child(entry.name.clone()))
                            .when(checked, |d| {
                                d.child(icon("check-2", 14.).ml_auto().text_color(accent_color()))
                            })
                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                if this.multi_select_allowed && event.modifiers().shift {
                                    this.toggle_multi_select(ix, cx);
                                } else {
                                    this.pick(ix, cx);
                                }
                            })),
                    )
                    .child(
                        div()
                            .id(("quick-model-star", ix))
                            .role(Role::Button)
                            .aria_label(favorite_label(starred, &entry.name))
                            .group("quick-model-star")
                            .cursor_pointer()
                            .size(px(32.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                icon(if starred { "star-filled" } else { "star" }, 14.)
                                    .text_color(content(0.35))
                                    .group_hover("quick-model-star", |s| s.text_color(content(1.))),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_favorite(star_kind, star_id.clone(), cx)
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let tabs: Vec<ModelTab> = std::iter::once(ModelTab::Favorites)
            .chain(self.rail_kinds().into_iter().map(ModelTab::Harness))
            .collect();
        div()
            .id("quick-model-selector")
            .role(Role::Group)
            .aria_label(tr("Model selector"))
            .w_full()
            .flex()
            .flex_col()
            .capture_action(cx.listener(|this, _: &input::Up, _, cx| {
                this.step(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Down, _, cx| {
                this.step(1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Submit, _, cx| {
                this.pick(this.highlighted, cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .id("quick-model-providers")
                    .role(Role::TabList)
                    .aria_label(tr("Providers"))
                    .h(px(44.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .border_b_1()
                    .border_color(content(0.08))
                    .children(tabs.into_iter().map(|tab| {
                        let selected = self.tab == tab;
                        let id: SharedString = match tab {
                            ModelTab::Favorites => "quick-tab-favorites".into(),
                            ModelTab::Harness(kind) => format!("quick-tab-{}", kind.id()).into(),
                        };
                        let label = match tab {
                            ModelTab::Favorites => tr("Favorites"),
                            ModelTab::Harness(kind) => kind.label(),
                        };
                        div()
                            .id(id.clone())
                            .role(Role::Tab)
                            .aria_label(label)
                            .aria_selected(selected)
                            .group(id.clone())
                            .cursor_pointer()
                            .flex_1()
                            .min_w_0()
                            .h(px(32.))
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(selected, |d| d.bg(content(0.1)))
                            .when(!selected, |d| {
                                d.opacity(0.4).hover(|s| s.opacity(1.).bg(content(0.06)))
                            })
                            .child(match tab {
                                ModelTab::Favorites => {
                                    icon(if selected { "star-filled" } else { "star" }, 16.)
                                        .text_color(content(1.))
                                        .into_any_element()
                                }
                                ModelTab::Harness(kind) => {
                                    provider_icon(kind.id(), 16.).into_any_element()
                                }
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_tab(tab, window, cx)
                            }))
                    })),
            )
            .child(
                div()
                    .h(px(40.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .border_b_1()
                    .border_color(content(0.08))
                    .text_size(px(13.))
                    .text_color(content(1.))
                    .child(icon("search", 14.).text_color(content(0.4)))
                    .child(div().flex_1().min_w_0().child(self.search.clone())),
            )
            .child(
                div()
                    .id("quick-model-list")
                    .role(Role::ListBox)
                    .aria_label(tr("Models"))
                    .h(px(240.))
                    .flex_shrink_0()
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_col()
                    .when_some(empty, |d, text| {
                        d.child(
                            div()
                                .px_2()
                                .py_6()
                                .flex()
                                .justify_center()
                                .text_size(px(12.))
                                .text_color(content(0.45))
                                .child(text),
                        )
                    })
                    .children(rows),
            )
            .into_any_element()
    }
}

pub(crate) enum ProjectPicked {
    Project(String),
    Mono(String),
    New,
    Remote,
}

pub(crate) struct PickerMono {
    pub id: String,
    pub name: String,
    pub mascot: String,
    pub color: u32,
}

/// ProjectPickerPopover: a search field over the projects, the current one
/// first and checked, and tr("New project") at the foot.
pub(crate) struct ProjectPicker {
    appearance:
        std::collections::HashMap<String, natsu_core::project_appearance::ProjectAppearance>,
    projects: Vec<String>,
    monos: Vec<PickerMono>,
    active_mono: Option<String>,
    current: String,
    active: usize,
    allow_remote: bool,
    search: Entity<input::Input>,
    dialog_focus: FocusHandle,
    _changed: Subscription,
}
impl EventEmitter<ProjectPicked> for ProjectPicker {}
impl ProjectPicker {
    pub(crate) fn new(projects: &[String], current: &str, cx: &mut Context<Self>) -> Self {
        let search = search_field(tr("Search projects"), tr("Search projects..."), 0.35, cx);
        let changed = cx.subscribe(&search, |this, _, _: &input::Changed, cx| {
            this.active = 0;
            cx.notify();
        });
        let mut projects: Vec<String> = projects.to_vec();
        if let Some(ix) = projects.iter().position(|p| p == current) {
            let first = projects.remove(ix);
            projects.insert(0, first);
        }
        Self {
            appearance: Default::default(),
            projects,
            monos: Vec::new(),
            active_mono: None,
            current: current.into(),
            active: 0,
            allow_remote: false,
            search,
            dialog_focus: cx.focus_handle(),
            _changed: changed,
        }
    }
    pub(crate) fn search_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
    pub(crate) fn allow_remote(mut self) -> Self {
        self.allow_remote = true;
        self
    }
    pub(crate) fn appearance(
        mut self,
        appearance: std::collections::HashMap<
            String,
            natsu_core::project_appearance::ProjectAppearance,
        >,
    ) -> Self {
        self.appearance = appearance;
        self
    }
    pub(crate) fn monos(
        mut self,
        monos: Vec<PickerMono>,
        active: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        self.active_mono = active.filter(|id| monos.iter().any(|mono| &mono.id == id));
        if !monos.is_empty() {
            self.search.update(cx, |search, cx| {
                search.set_placeholder(tr("Search monos and projects..."), cx)
            });
        }
        self.monos = monos;
        self
    }
    fn matching_monos(&self, cx: &gpui::App) -> Vec<&PickerMono> {
        let query = self.search.read(cx).content.trim().to_lowercase();
        self.monos
            .iter()
            .filter(|mono| mono.name.to_lowercase().contains(&query))
            .collect()
    }
    fn label(&self, path: &str) -> String {
        self.appearance
            .get(path)
            .map_or_else(|| project_name(path), |a| a.label(path))
    }
    fn matches(&self, cx: &gpui::App) -> Vec<String> {
        let query = self.search.read(cx).content.to_lowercase();
        self.projects
            .iter()
            .filter(|path| {
                query.is_empty()
                    || format!("{}\n{}", self.label(path), path)
                        .to_lowercase()
                        .contains(&query)
            })
            .cloned()
            .collect()
    }
    fn step(&mut self, direction: isize, cx: &mut Context<Self>) {
        let count = self.matching_monos(cx).len() + self.matches(cx).len();
        if count > 0 {
            self.active = (self.active as isize + direction).clamp(0, count as isize - 1) as usize;
            cx.notify();
        }
    }
    fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        let monos = self.matching_monos(cx);
        if let Some(mono) = monos.get(ix) {
            cx.emit(ProjectPicked::Mono(mono.id.clone()));
        } else if let Some(path) = self
            .matches(cx)
            .into_iter()
            .nth(ix.saturating_sub(monos.len()))
        {
            cx.emit(ProjectPicked::Project(path));
        }
    }
}
/// `prettyParent`: the folder holding a project, with the home folder as `~`.
pub(crate) fn pretty_parent(path: &str) -> String {
    let parent = std::path::Path::new(path)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && parent.starts_with(&home) => {
            format!("~{}", &parent[home.len()..])
        }
        _ => parent,
    }
}
impl Render for ProjectPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let matches = self.matches(cx);
        let focused = self.search.focus_handle(cx).is_focused(window);
        let matching_monos = self.matching_monos(cx);
        let mono_count = matching_monos.len();
        let mut rows: Vec<AnyElement> = matching_monos
            .into_iter()
            .enumerate()
            .map(|(ix, mono)| {
                let active = self.active == ix;
                let current = self.active_mono.as_ref() == Some(&mono.id);
                div()
                    .id(("project-picker-mono", ix))
                    .debug_selector({
                        let id = mono.id.clone();
                        move || format!("project-picker-mono-{id}")
                    })
                    .role(Role::ListBoxOption)
                    .aria_label(tr_fmt("{name}, Mono", &[("name", &mono.name)]))
                    .aria_selected(current)
                    .cursor_pointer()
                    .flex_shrink_0()
                    .h(px(36.))
                    .px(px(10.))
                    .gap(px(10.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .text_color(content(if active { 1. } else { 0.75 }))
                    .when(active, |d| d.bg(content(0.1)))
                    .when(!active, |d| {
                        d.hover(|s| s.bg(content(0.05)).text_color(content(1.)))
                    })
                    .child(
                        div()
                            .size(px(16.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if current {
                                icon("check-2", 14.)
                                    .text_color(content(1.))
                                    .into_any_element()
                            } else {
                                crate::monos::avatar::avatar(
                                    &mono.mascot,
                                    mono.color,
                                    "idle",
                                    16.,
                                    true,
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(mono.name.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(content(0.4))
                            .child("Mono"),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.active = ix;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(ix, cx)))
                    .into_any_element()
            })
            .collect();
        rows.extend(matches.into_iter().enumerate().map(|(project_ix, path)| {
            let ix = mono_count + project_ix;
            let active = self.active == ix;
            let current = self.active_mono.is_none() && path == self.current;
            div()
                .id(("project-option", ix))
                .debug_selector(move || format!("project-picker-project-{project_ix}"))
                .role(Role::ListBoxOption)
                .aria_label(self.label(&path))
                .aria_description(path.clone())
                .aria_selected(current)
                .cursor_pointer()
                .flex_shrink_0()
                .h(px(36.))
                .px(px(10.))
                .gap(px(10.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .text_color(content(if active { 1. } else { 0.75 }))
                .when(active, |d| d.bg(content(0.1)))
                .when(!active, |d| {
                    d.hover(|s| s.bg(content(0.05)).text_color(content(1.)))
                })
                .child(
                    div()
                        .size(px(16.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(if current {
                            icon("check-2", 14.)
                                .text_color(content(1.))
                                .into_any_element()
                        } else {
                            if path.starts_with("remote://") {
                                icon("globe", 14.)
                                    .text_color(content(0.6))
                                    .into_any_element()
                            } else {
                                crate::project_settings::project_icon(
                                    &self.appearance.get(&path).cloned().unwrap_or_default(),
                                    &path,
                                    14.,
                                )
                            }
                        }),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_shrink_0()
                        .max_w(px(286. - 12. - 20. - 36.))
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(self.label(&path)),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .max_w(px(112.))
                        .truncate()
                        .font_family("Menlo")
                        .text_size(px(11.))
                        .text_color(content(0.4))
                        .child(pretty_parent(&path)),
                )
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered {
                        this.active = ix;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| this.pick(ix, cx)))
                .into_any()
        }));
        let empty = rows.is_empty();
        crate::modal::dialog_shell("project-picker", tr("Project picker"), &self.dialog_focus)
            .debug_selector(|| "project-picker".into())
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .capture_action(cx.listener(|this, _: &input::Up, _, cx| {
                this.step(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Down, _, cx| {
                this.step(1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Submit, _, cx| {
                this.pick(this.active, cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .h(px(44.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px_3()
                    .border_b_1()
                    .border_color(content(0.07))
                    .text_color(content(1.))
                    .child(icon("search", 16.).text_color(content(if focused {
                        0.7
                    } else {
                        0.45
                    })))
                    .child(div().flex_1().min_w_0().child(self.search.clone())),
            )
            .child(
                div()
                    .id("project-list")
                    .role(Role::ListBox)
                    .aria_label(if self.monos.is_empty() {
                        tr("Projects")
                    } else {
                        tr("Monos and projects")
                    })
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(6.))
                    .flex()
                    .flex_col()
                    .when(empty, |d| {
                        d.child(
                            div()
                                .px(px(10.))
                                .py(px(20.))
                                .flex()
                                .justify_center()
                                .text_size(px(12.))
                                .text_color(content(0.45))
                                .child(if self.monos.is_empty() {
                                    tr("No projects found")
                                } else {
                                    tr("No monos or projects found")
                                }),
                        )
                    })
                    .children(rows),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(content(0.07))
                    .p(px(6.))
                    .child(
                        div()
                            .id("project-new")
                            .role(Role::Button)
                            .aria_label(tr("New project"))
                            .group("project-new")
                            .cursor_pointer()
                            .h(px(36.))
                            .px(px(10.))
                            .gap(px(10.))
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .text_size(px(13.))
                            .text_color(content(0.75))
                            .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
                            .child(
                                icon("plus", 16.)
                                    .text_color(content(0.75))
                                    .group_hover("project-new", |s| s.text_color(content(1.))),
                            )
                            .child(tr("New project"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectPicked::New))),
                    )
                    .when(self.allow_remote, |d| {
                        d.child(
                            div()
                                .id("project-remote")
                                .role(Role::Button)
                                .aria_label(tr("Open folder on a machine"))
                                .cursor_pointer()
                                .h(px(36.))
                                .px(px(10.))
                                .gap(px(10.))
                                .rounded(px(8.))
                                .flex()
                                .items_center()
                                .text_size(px(13.))
                                .text_color(content(0.75))
                                .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
                                .child(icon("globe", 16.).text_color(content(0.75)))
                                .child(tr("Open folder on a machine…"))
                                .on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(ProjectPicked::Remote)),
                                ),
                        )
                    }),
            )
    }
}

/// Issue 91: model pickers open on what is already known, never shift rows
/// under the pointer, and never repeat discovery that already ran.
#[cfg(test)]
mod warm_open_tests {
    use super::*;
    use crate::model_warmup::{TestProbes, Tier};
    use natsu_core::accounts::Profile;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    type Probes = Arc<Mutex<Vec<(Kind, String)>>>;

    fn probes_for(probes: &Probes, kind: Kind) -> usize {
        probes
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| *k == kind)
            .count()
    }

    fn model(id: &str) -> Model {
        Model {
            id: id.into(),
            name: id.into(),
            alias_target: None,
            efforts: Vec::new(),
            default_effort: None,
            fast: false,
            thinking: false,
            default: false,
            tiers: Vec::new(),
            controls: Vec::new(),
        }
    }
    fn account(id: &str) -> Profile {
        Profile {
            id: id.into(),
            root: None,
        }
    }
    /// Fakes where `installed` are available and every catalog is one
    /// `<provider>-<account>` model; probes are logged.
    fn fakes(installed: &'static [Kind]) -> (TestProbes, Probes) {
        let probes = Probes::default();
        let log = probes.clone();
        let fakes = TestProbes::new(
            move |kind| installed.contains(&kind),
            move |kind, profile| {
                log.lock().unwrap().push((kind, profile.id.clone()));
                Ok(vec![model(&format!("{}-{}", kind.id(), profile.id))])
            },
        );
        (fakes, probes)
    }
    fn probes_of(probes: &Probes) -> Vec<(Kind, String)> {
        probes.lock().unwrap().clone()
    }
    fn open(
        cx: &mut gpui::TestAppContext,
        provider: Kind,
        project: &str,
        profile: Profile,
        hidden: Vec<String>,
    ) -> gpui::WindowHandle<ModelList> {
        let project = project.to_owned();
        cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| ModelList::new_for(provider, None, &project, profile, hidden, true, cx))
            })
            .unwrap()
        })
    }
    fn ids(list: &ModelList, cx: &gpui::App) -> Vec<Option<String>> {
        list.entries(cx).into_iter().map(|entry| entry.id).collect()
    }
    fn prefs(tab: Option<&str>) -> crate::settings::Preferences {
        crate::settings::Preferences {
            model_picker_tab: tab.map(Into::into),
            ..Default::default()
        }
    }

    #[gpui::test]
    fn warm_open_and_reopen_show_the_final_rail_and_models_without_new_work(
        cx: &mut gpui::TestAppContext,
    ) {
        const INSTALLED: &[Kind] = &[Kind::Claude, Kind::Codex, Kind::Grok, Kind::Pi];
        let (_fakes, probes) = fakes(INSTALLED);
        cx.update(|cx| cx.set_global(prefs(None)));
        // Startup warm-up already ran: a fresh snapshot and two catalogs.
        provider::scan_availability(false);
        catalog::models_for(Kind::Codex, &Profile::default()).unwrap();
        catalog::models_for(Kind::Pi, &Profile::default()).unwrap();
        let scans = provider::availability_metrics();
        let before = probes_of(&probes).len();

        let window = open(
            cx,
            Kind::Codex,
            "/work",
            Profile::default(),
            vec!["grok".into()],
        );
        // The first frame: hidden Grok and missing providers are off the
        // rail, in the usual order, and the cached models are selectable.
        window
            .update(cx, |list, _, cx| {
                assert_eq!(list.rail, vec![Kind::Claude, Kind::Codex, Kind::Pi]);
                assert!(list.rail_complete);
                assert!(list.loading.is_empty());
                assert_eq!(ids(list, cx), vec![None, Some("codex-default".into())]);
                assert!(list.missing.contains(&Kind::Cursor));
            })
            .unwrap();
        cx.run_until_parked();
        // Hovering a warm provider shows its models at once, with no work.
        window
            .update(cx, |list, window, cx| {
                list.select_tab(ModelTab::Harness(Kind::Pi), window, cx);
                assert!(list.loading.is_empty() && list.refreshing.is_empty());
                assert_eq!(ids(list, cx), vec![None, Some("pi-default".into())]);
                assert_eq!(list.rail, vec![Kind::Claude, Kind::Codex, Kind::Pi]);
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(
            probes_of(&probes).len(),
            before,
            "no catalog was probed again"
        );
        let after = provider::availability_metrics();
        assert_eq!(after.full_scans, scans.full_scans);
        assert_eq!(after.partial_scans, scans.partial_scans);
        assert_eq!(after.resolve_calls, scans.resolve_calls);
        // Claude is never prefetched; nothing else was left to warm.
        cx.update(|cx| assert!(crate::model_warmup::started(cx).is_empty()));

        let window = open(cx, Kind::Pi, "/work", Profile::default(), Vec::new());
        window
            .update(cx, |list, _, cx| {
                assert_eq!(
                    list.rail,
                    vec![Kind::Claude, Kind::Codex, Kind::Grok, Kind::Pi]
                );
                assert_eq!(list.tab, ModelTab::Harness(Kind::Pi));
                assert_eq!(ids(list, cx), vec![None, Some("pi-default".into())]);
            })
            .unwrap();
        cx.run_until_parked();
        // B+: the reopened picker prefetches the one ordinary provider left.
        assert_eq!(
            probes_of(&probes)[before..],
            [(Kind::Grok, "default".to_owned())]
        );
        cx.update(|cx| {
            assert_eq!(
                crate::model_warmup::started(cx),
                vec![(Kind::Grok, Tier::Prefetch)]
            )
        });
        assert_eq!(
            provider::availability_metrics().resolve_calls,
            scans.resolve_calls
        );
    }

    #[gpui::test]
    fn cold_open_grows_the_rail_once_without_moving_the_session_provider(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_fakes, probes) = fakes(&[Kind::Codex, Kind::Cursor, Kind::Pi]);
        // The saved tab is a provider whose availability is still unknown.
        cx.update(|cx| cx.set_global(prefs(Some("cursor"))));
        assert!(provider::cached_availability().is_none());
        let window = open(cx, Kind::Pi, "/work", Profile::default(), Vec::new());
        window
            .update(cx, |list, _, cx| {
                // Never all twelve providers: only the session's own.
                assert_eq!(list.rail, vec![Kind::Pi]);
                assert_eq!(list.rail_kinds(), vec![Kind::Pi]);
                assert!(!list.rail_complete);
                assert_eq!(list.tab, ModelTab::Harness(Kind::Pi));
                // Its catalog starts at once, before the scan finishes.
                assert_eq!(list.loading, vec![Kind::Pi]);
                assert!(list.missing.is_empty());
                assert_eq!(ids(list, cx), vec![None]);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |list, _, cx| {
                assert!(list.rail_complete);
                // Appended after Pi, which keeps its place.
                assert_eq!(list.rail, vec![Kind::Pi, Kind::Codex, Kind::Cursor]);
                assert_eq!(list.tab, ModelTab::Harness(Kind::Pi));
                assert_eq!(ids(list, cx), vec![None, Some("pi-default".into())]);
            })
            .unwrap();
        // One shared scan, and every other ordinary provider prefetched once.
        let mut probed = probes_of(&probes);
        probed.sort_by_key(|(kind, _)| kind.id());
        assert_eq!(
            probed,
            vec![
                (Kind::Codex, "default".to_owned()),
                (Kind::Cursor, "default".to_owned()),
                (Kind::Pi, "default".to_owned()),
            ]
        );
        // A late snapshot never moves the tab, the search or the highlight.
        window
            .update(cx, |list, window, cx| {
                list.select_tab(ModelTab::Harness(Kind::Codex), window, cx);
                list.search
                    .update(cx, |search, cx| search.set_text("codex".into(), cx));
                list.highlighted = 1;
                list.rail = vec![Kind::Pi];
                list.rail_complete = false;
                let snapshot = provider::cached_availability().unwrap();
                list.availability_arrived(snapshot, cx);
                assert_eq!(list.rail, vec![Kind::Pi, Kind::Codex, Kind::Cursor]);
                assert_eq!(list.tab, ModelTab::Harness(Kind::Codex));
                assert_eq!(list.query(cx), "codex");
                assert_eq!(list.highlighted, 1);
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_failing_provider_never_blocks_a_ready_one_and_retry_finds_a_new_install(
        cx: &mut gpui::TestAppContext,
    ) {
        static HERMES: AtomicBool = AtomicBool::new(false);
        static CURSOR_FIXED: AtomicBool = AtomicBool::new(false);
        HERMES.store(false, Ordering::SeqCst);
        CURSOR_FIXED.store(false, Ordering::SeqCst);
        let _fakes = TestProbes::new(
            |kind| match kind {
                Kind::Hermes => HERMES.load(Ordering::SeqCst),
                kind => [Kind::Codex, Kind::Cursor].contains(&kind),
            },
            |kind, _| {
                if kind == Kind::Cursor && !CURSOR_FIXED.load(Ordering::SeqCst) {
                    return Err("Cursor is not signed in".into());
                }
                if kind == Kind::Hermes && !HERMES.load(Ordering::SeqCst) {
                    return Err("Hermes is not installed".into());
                }
                Ok(vec![model(&format!("{}-ok", kind.id()))])
            },
        );
        cx.update(|cx| cx.set_global(prefs(Some("cursor"))));
        provider::scan_availability(false);
        catalog::models_for(Kind::Codex, &Profile::default()).unwrap();
        let window = open(cx, Kind::Codex, "/work", Profile::default(), Vec::new());
        window
            .update(cx, |list, window, cx| {
                assert_eq!(list.tab, ModelTab::Harness(Kind::Cursor));
                assert_eq!(list.loading, vec![Kind::Cursor]);
                // Switching while Cursor is still loading: Codex is ready now.
                list.select_tab(ModelTab::Harness(Kind::Codex), window, cx);
                assert_eq!(ids(list, cx), vec![None, Some("codex-ok".into())]);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |list, window, cx| {
                assert_eq!(
                    list.errors,
                    vec![(Kind::Cursor, "Cursor is not signed in".to_owned())]
                );
                // A failed catalog is not a missing binary.
                assert!(!list.missing.contains(&Kind::Cursor));
                list.select_tab(ModelTab::Harness(Kind::Cursor), window, cx);
                CURSOR_FIXED.store(true, Ordering::SeqCst);
                // Background warm-up stays paused by the failure; Retry doesn't.
                assert!(
                    catalog::cached_for(Kind::Cursor, &Profile::default())
                        .backoff_error
                        .is_some()
                );
                list.retry(Kind::Cursor, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |list, window, cx| {
                assert!(list.errors.is_empty());
                assert_eq!(ids(list, cx), vec![None, Some("cursor-ok".into())]);
                // Hermes is missing and its discovery fails.
                assert!(list.missing.contains(&Kind::Hermes));
                list.select_tab(ModelTab::Harness(Kind::Hermes), window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |list, _, cx| {
                assert!(list.missing.contains(&Kind::Hermes));
                assert!(!list.enabled(Kind::Hermes));
                // Installed in another terminal: Retry finds it at once,
                // although the snapshot still says it is missing.
                HERMES.store(true, Ordering::SeqCst);
                assert_eq!(
                    provider::cached_availability().unwrap().known(Kind::Hermes),
                    Some(false)
                );
                list.retry(Kind::Hermes, cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |list, _, cx| {
                assert!(!list.missing.contains(&Kind::Hermes));
                assert!(list.enabled(Kind::Hermes));
                assert_eq!(ids(list, cx), vec![None, Some("hermes-ok".into())]);
            })
            .unwrap();
        assert_eq!(
            provider::cached_availability().unwrap().known(Kind::Hermes),
            Some(true)
        );
    }

    #[gpui::test]
    fn accounts_never_share_catalogs_and_outdated_answers_are_dropped(
        cx: &mut gpui::TestAppContext,
    ) {
        let probes = Probes::default();
        let log = probes.clone();
        let _fakes = TestProbes::new(
            |kind| kind == Kind::Codex,
            move |kind, profile| {
                let mut log = log.lock().unwrap();
                log.push((kind, profile.id.clone()));
                let attempt = log.len();
                drop(log);
                if profile.id == "b" && attempt == 2 {
                    // Account b signs in again while its first probe runs.
                    catalog::invalidate(kind, profile);
                }
                Ok(vec![model(&format!("{}-{attempt}", profile.id))])
            },
        );
        cx.update(|cx| cx.set_global(prefs(None)));
        provider::scan_availability(false);
        catalog::models_for(Kind::Codex, &account("a")).unwrap();
        let window = open(cx, Kind::Codex, "/work", account("b"), Vec::new());
        window
            .update(cx, |list, _, cx| {
                // Account a's cached catalog is never shown for account b.
                assert!(list.catalogs.is_empty());
                assert_eq!(ids(list, cx), vec![None]);
                assert_eq!(list.loading, vec![Kind::Codex]);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |list, _, cx| {
                // The answer outdated mid-probe was dropped and fetched again.
                assert_eq!(ids(list, cx), vec![None, Some("b-3".into())]);
                assert!(list.loading.is_empty());
            })
            .unwrap();
        assert_eq!(
            probes_of(&probes),
            vec![
                (Kind::Codex, "a".to_owned()),
                (Kind::Codex, "b".to_owned()),
                (Kind::Codex, "b".to_owned()),
            ]
        );
    }

    #[gpui::test]
    fn remote_pickers_never_read_local_availability_or_catalogs(cx: &mut gpui::TestAppContext) {
        let (fakes, probes) = fakes(&[Kind::Claude, Kind::Codex]);
        cx.update(|cx| cx.set_global(prefs(Some("claude"))));
        provider::scan_availability(false);
        catalog::models_for(Kind::Codex, &Profile::default()).unwrap();
        catalog::models_for(Kind::Claude, &Profile::default()).unwrap();
        // Remote discovery would contact a host; keep the views quiet.
        fakes.pause();
        let scans = provider::availability_metrics();
        let window = open(
            cx,
            Kind::Codex,
            "remote://env/home/code",
            Profile::default(),
            vec!["codex".into()],
        );
        window
            .update(cx, |list, window, cx| {
                assert!(list.catalogs.is_empty(), "no local catalog is seeded");
                assert!(list.missing.is_empty());
                assert!(list.hidden.is_empty());
                assert_eq!(list.rail_kinds(), vec![Kind::Codex]);
                list.ensure_catalog(Kind::Claude, cx);
                list.select_tab(ModelTab::Harness(Kind::Claude), window, cx);
                assert!(list.catalogs.is_empty());
                // No local Claude aliases on a remote host.
                assert_eq!(ids(list, cx), vec![None]);
                list.prefetch(cx);
                assert!(!list.prefetched);
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(probes_of(&probes).len(), 2);
        assert_eq!(provider::availability_metrics(), scans);
        cx.update(|cx| assert!(crate::model_warmup::started(cx).is_empty()));
    }

    #[gpui::test]
    fn locked_pickers_and_guarded_harnesses_are_not_prefetched(cx: &mut gpui::TestAppContext) {
        let (_fakes, probes) =
            fakes(&[Kind::Claude, Kind::Codex, Kind::Devin, Kind::Dsh, Kind::Fx]);
        cx.update(|cx| cx.set_global(prefs(None)));
        provider::scan_availability(false);
        // Switching providers is not allowed: nothing else is worth warming.
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    ModelList::new_for(
                        Kind::Codex,
                        None,
                        "/work",
                        Profile::default(),
                        Vec::new(),
                        false,
                        cx,
                    )
                })
            })
            .unwrap()
        });
        cx.run_until_parked();
        assert_eq!(
            probes_of(&probes),
            vec![(Kind::Codex, "default".to_owned())]
        );
        window
            .update(cx, |list, _, _| {
                assert!(!list.prefetched);
                assert!(!list.switch_allowed);
                // Only the session's provider can be picked.
                assert!(list.enabled(Kind::Codex));
                assert!(!list.enabled(Kind::Fx));
            })
            .unwrap();
        // An open that may switch prefetches Fx only, never Claude, Devin or Dsh.
        open(cx, Kind::Codex, "/work", Profile::default(), Vec::new());
        cx.run_until_parked();
        assert_eq!(
            probes_of(&probes),
            vec![
                (Kind::Codex, "default".to_owned()),
                (Kind::Fx, "default".to_owned()),
            ]
        );
    }

    #[gpui::test]
    fn automatic_discovery_waits_out_a_failure_and_a_sign_in_until_retry(
        cx: &mut gpui::TestAppContext,
    ) {
        static FIXED: AtomicBool = AtomicBool::new(false);
        FIXED.store(false, Ordering::SeqCst);
        let probes = Probes::default();
        let log = probes.clone();
        let _fakes = TestProbes::new(
            |kind| [Kind::Codex, Kind::Cursor, Kind::Pi].contains(&kind),
            move |kind, profile| {
                log.lock().unwrap().push((kind, profile.id.clone()));
                if kind == Kind::Cursor && !FIXED.load(Ordering::SeqCst) {
                    return Err("Cursor is not signed in".into());
                }
                Ok(vec![model(&format!("{}-ok", kind.id()))])
            },
        );
        // Pi is signing in for the whole test.
        let _signing_in = catalog::begin_auth(Kind::Pi, &Profile::default());
        cx.update(|cx| cx.set_global(prefs(None)));
        provider::scan_availability(false);
        let failure = vec![(Kind::Cursor, "Cursor is not signed in".to_owned())];
        let window = open(cx, Kind::Cursor, "/work", Profile::default(), Vec::new());
        cx.run_until_parked();
        window
            .update(cx, |list, _, _| assert_eq!(list.errors, failure))
            .unwrap();
        assert_eq!(probes_for(&probes, Kind::Cursor), 1);
        // Closing and reopening, and hovering away and back, show the failure
        // (with Retry) at once and start no CLI while automatic retries pause.
        let mut last = window;
        for _ in 0..3 {
            last = open(cx, Kind::Cursor, "/work", Profile::default(), Vec::new());
            last.update(cx, |list, window, cx| {
                assert!(list.loading.is_empty());
                assert_eq!(list.errors, failure);
                list.select_tab(ModelTab::Harness(Kind::Codex), window, cx);
                list.select_tab(ModelTab::Harness(Kind::Cursor), window, cx);
                assert!(list.loading.is_empty() && list.refreshing.is_empty());
                assert_eq!(list.errors, failure);
            })
            .unwrap();
            cx.run_until_parked();
        }
        assert_eq!(probes_for(&probes, Kind::Cursor), 1);
        // Retry forces a probe past the pause.
        FIXED.store(true, Ordering::SeqCst);
        last.update(cx, |list, _, cx| {
            list.retry(Kind::Cursor, cx);
            assert_eq!(list.loading, vec![Kind::Cursor]);
            assert!(list.errors.is_empty());
        })
        .unwrap();
        cx.run_until_parked();
        last.update(cx, |list, _, cx| {
            assert!(list.errors.is_empty());
            assert_eq!(ids(list, cx), vec![None, Some("cursor-ok".into())]);
        })
        .unwrap();
        assert_eq!(probes_for(&probes, Kind::Cursor), 2);
        assert!(
            catalog::cached_for(Kind::Cursor, &Profile::default())
                .backoff_error
                .is_none()
        );
        // An account that is signing in is never probed automatically either.
        cx.update(|cx| cx.set_global(prefs(None)));
        let window = open(cx, Kind::Pi, "/work", Profile::default(), Vec::new());
        window
            .update(cx, |list, window, cx| {
                assert!(list.loading.is_empty());
                assert_eq!(
                    list.errors,
                    vec![(
                        Kind::Pi,
                        tr_fmt(
                            "Sign in to continue using {provider}.",
                            &[("provider", &Kind::Pi.label())]
                        )
                    )]
                );
                list.select_tab(ModelTab::Harness(Kind::Codex), window, cx);
                list.select_tab(ModelTab::Harness(Kind::Pi), window, cx);
                assert!(list.loading.is_empty());
                assert_eq!(list.errors.len(), 1);
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(probes_for(&probes, Kind::Pi), 0);
    }

    #[gpui::test]
    fn a_remembered_guarded_tab_opens_only_when_its_catalog_is_cached(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_fakes, probes) = fakes(&[Kind::Claude, Kind::Codex]);
        cx.update(|cx| cx.set_global(prefs(Some("claude"))));
        provider::scan_availability(false);
        let window = open(cx, Kind::Codex, "/work", Profile::default(), Vec::new());
        window
            .update(cx, |list, _, _| {
                assert_eq!(list.tab, ModelTab::Harness(Kind::Codex));
                assert_eq!(list.loading, vec![Kind::Codex]);
            })
            .unwrap();
        cx.run_until_parked();
        // Opening never cold-started Claude.
        assert_eq!(
            probes_of(&probes),
            vec![(Kind::Codex, "default".to_owned())]
        );
        // With Claude's catalog cached, the remembered tab is kept, at no cost.
        catalog::models_for(Kind::Claude, &Profile::default()).unwrap();
        let window = open(cx, Kind::Codex, "/work", Profile::default(), Vec::new());
        window
            .update(cx, |list, _, cx| {
                assert_eq!(list.tab, ModelTab::Harness(Kind::Claude));
                assert_eq!(ids(list, cx), vec![None, Some("claude-default".into())]);
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(probes_of(&probes).len(), 2);
        // Once Claude's catalog is stale, reopening falls back to Codex rather
        // than automatically starting a background Claude refresh.
        assert!(catalog::expire_cached_for_test(
            Kind::Claude,
            &Profile::default()
        ));
        let window = open(cx, Kind::Codex, "/work", Profile::default(), Vec::new());
        window
            .update(cx, |list, _, _| {
                assert_eq!(list.tab, ModelTab::Harness(Kind::Codex));
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(probes_of(&probes).len(), 2);
    }

    #[gpui::test]
    fn a_late_answer_for_the_previous_account_is_dropped_with_its_rows(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_fakes, probes) = fakes(&[Kind::Pi]);
        cx.update(|cx| cx.set_global(prefs(None)));
        provider::scan_availability(false);
        catalog::models_for(Kind::Pi, &account("a")).unwrap();
        assert!(catalog::expire_cached_for_test(Kind::Pi, &account("a")));
        let window = open(cx, Kind::Pi, "/work", account("a"), Vec::new());
        window
            .update(cx, |list, _, cx| {
                // Account a's stale rows refresh quietly...
                assert_eq!(ids(list, cx), vec![None, Some("pi-a".into())]);
                assert_eq!(list.refreshing, vec![Kind::Pi]);
                // ...when the list moves to account b.
                list.profiles.insert(Kind::Pi, account("b"));
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |list, _, cx| {
                assert_eq!(ids(list, cx), vec![None, Some("pi-b".into())]);
                assert!(list.errors.is_empty());
                assert!(list.loading.is_empty() && list.refreshing.is_empty());
            })
            .unwrap();
        assert_eq!(
            probes_of(&probes),
            vec![
                (Kind::Pi, "a".to_owned()),
                (Kind::Pi, "a".to_owned()),
                (Kind::Pi, "b".to_owned()),
            ]
        );
    }

    #[gpui::test]
    fn rows_invalidated_mid_probe_never_outlive_a_failed_follow_up(cx: &mut gpui::TestAppContext) {
        static ATTEMPT: AtomicUsize = AtomicUsize::new(0);
        ATTEMPT.store(0, Ordering::SeqCst);
        let _fakes = TestProbes::new(
            |kind| kind == Kind::Codex,
            |kind, profile| match ATTEMPT.fetch_add(1, Ordering::SeqCst) + 1 {
                1 => Ok(vec![model("codex-1")]),
                2 => {
                    // The account signs in again while this refresh runs.
                    catalog::invalidate(kind, profile);
                    Ok(vec![model("codex-2")])
                }
                _ => Err("Codex is not signed in".into()),
            },
        );
        cx.update(|cx| cx.set_global(prefs(None)));
        provider::scan_availability(false);
        catalog::models_for(Kind::Codex, &Profile::default()).unwrap();
        catalog::expire_cached_for_test(Kind::Codex, &Profile::default());
        let window = open(cx, Kind::Codex, "/work", Profile::default(), Vec::new());
        window
            .update(cx, |list, _, cx| {
                assert_eq!(ids(list, cx), vec![None, Some("codex-1".into())]);
                assert_eq!(list.refreshing, vec![Kind::Codex]);
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |list, _, cx| {
                // Neither the invalidated rows nor the outdated answer stay.
                assert!(list.catalogs.is_empty());
                assert_eq!(ids(list, cx), vec![None]);
                assert_eq!(
                    list.errors,
                    vec![(Kind::Codex, "Codex is not signed in".to_owned())]
                );
            })
            .unwrap();
        assert_eq!(ATTEMPT.load(Ordering::SeqCst), 3);
    }

    #[gpui::test]
    fn stale_catalogs_show_at_once_and_refresh_behind_the_highlight(cx: &mut gpui::TestAppContext) {
        static ROUND: AtomicUsize = AtomicUsize::new(0);
        ROUND.store(0, Ordering::SeqCst);
        let _fakes = TestProbes::new(
            |kind| [Kind::Codex, Kind::Pi].contains(&kind),
            |kind, _| {
                if kind == Kind::Pi {
                    return Ok(vec![model("pi-1"), model("pi-2")]);
                }
                match ROUND.load(Ordering::SeqCst) {
                    0 => Ok(vec![model("codex-1")]),
                    1 => Ok(vec![model("codex-0"), model("codex-1")]),
                    2 => Ok(vec![model("codex-0"), model("codex-1"), model("codex-2")]),
                    _ => Err("offline".into()),
                }
            },
        );
        let profile = Profile::default();
        cx.update(|cx| cx.set_global(prefs(None)));
        provider::scan_availability(false);
        catalog::models_for(Kind::Codex, &profile).unwrap();
        catalog::models_for(Kind::Pi, &profile).unwrap();

        // The first frame shows the stale rows, and the refresh behind them
        // keeps the highlight on the same model as rows move.
        catalog::expire_cached_for_test(Kind::Codex, &profile);
        ROUND.store(1, Ordering::SeqCst);
        let window = open(cx, Kind::Codex, "/work", profile.clone(), Vec::new());
        window
            .update(cx, |list, _, cx| {
                assert_eq!(ids(list, cx), vec![None, Some("codex-1".into())]);
                assert!(list.loading.is_empty());
                assert_eq!(list.refreshing, vec![Kind::Codex]);
                list.highlighted = 1;
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |list, _, cx| {
                assert_eq!(
                    ids(list, cx),
                    vec![None, Some("codex-0".into()), Some("codex-1".into())]
                );
                assert_eq!(list.highlighted, 2, "still codex-1");
                assert!(list.refreshing.is_empty());
            })
            .unwrap();

        // Rows arriving for another tab leave its tab, search and highlight.
        catalog::expire_cached_for_test(Kind::Codex, &profile);
        ROUND.store(2, Ordering::SeqCst);
        let window = open(cx, Kind::Codex, "/work", profile.clone(), Vec::new());
        window
            .update(cx, |list, window, cx| {
                assert_eq!(list.refreshing, vec![Kind::Codex]);
                list.select_tab(ModelTab::Harness(Kind::Pi), window, cx);
                list.search
                    .update(cx, |search, cx| search.set_text("pi".into(), cx));
            })
            .unwrap();
        window
            .update(cx, |list, _, cx| {
                assert_eq!(
                    ids(list, cx),
                    vec![None, Some("pi-1".into()), Some("pi-2".into())]
                );
                list.highlighted = 2;
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |list, window, cx| {
                assert_eq!(list.tab, ModelTab::Harness(Kind::Pi));
                assert_eq!(list.query(cx), "pi");
                assert_eq!(list.highlighted, 2);
                list.select_tab(ModelTab::Harness(Kind::Codex), window, cx);
                assert_eq!(ids(list, cx).len(), 4, "the refreshed Codex rows");
            })
            .unwrap();

        // A failed stale refresh keeps the old rows and shows no error.
        cx.update(|cx| cx.set_global(prefs(None)));
        catalog::expire_cached_for_test(Kind::Codex, &profile);
        ROUND.store(3, Ordering::SeqCst);
        let window = open(cx, Kind::Codex, "/work", profile.clone(), Vec::new());
        cx.run_until_parked();
        window
            .update(cx, |list, _, cx| {
                assert_eq!(ids(list, cx).len(), 4);
                assert!(list.errors.is_empty());
                assert!(list.refreshing.is_empty());
            })
            .unwrap();
    }

    /// The test executor runs background tasks one at a time, so this shows
    /// that B's discovery starts and finishes on its own while A's CLI is
    /// still running elsewhere, not that both run at once.
    #[gpui::test]
    fn a_slow_provider_never_holds_up_an_unwarmed_one(cx: &mut gpui::TestAppContext) {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let wait = Mutex::new(wait);
        let probes = Probes::default();
        let log = probes.clone();
        let _fakes = TestProbes::new(
            |kind| [Kind::Codex, Kind::Cursor].contains(&kind),
            move |kind, profile| {
                log.lock().unwrap().push((kind, profile.id.clone()));
                if kind == Kind::Cursor {
                    let _ = wait
                        .lock()
                        .unwrap()
                        .recv_timeout(std::time::Duration::from_secs(10));
                }
                Ok(vec![model(&format!("{}-ok", kind.id()))])
            },
        );
        cx.update(|cx| cx.set_global(prefs(None)));
        provider::scan_availability(false);
        // Cursor's CLI is slow: its probe runs on another thread.
        let slow = std::thread::spawn(|| catalog::models_for(Kind::Cursor, &Profile::default()));
        while !catalog::cached_for(Kind::Cursor, &Profile::default()).in_flight {
            std::thread::yield_now();
        }
        let window = open(cx, Kind::Cursor, "/work", Profile::default(), Vec::new());
        window
            .update(cx, |list, window, cx| {
                // Joining the running probe, not starting another.
                assert_eq!(list.loading, vec![Kind::Cursor]);
                // Codex has no catalog yet; its discovery starts at once.
                list.select_tab(ModelTab::Harness(Kind::Codex), window, cx);
                assert_eq!(list.loading, vec![Kind::Cursor, Kind::Codex]);
                assert!(list.requests.contains_key(&Kind::Codex));
            })
            .unwrap();
        release.send(()).unwrap();
        cx.run_until_parked();
        slow.join().unwrap().unwrap();
        window
            .update(cx, |list, window, cx| {
                assert!(list.loading.is_empty());
                assert_eq!(ids(list, cx), vec![None, Some("codex-ok".into())]);
                list.select_tab(ModelTab::Harness(Kind::Cursor), window, cx);
                assert_eq!(ids(list, cx), vec![None, Some("cursor-ok".into())]);
            })
            .unwrap();
        assert_eq!(probes_for(&probes, Kind::Cursor), 1);
        assert_eq!(probes_for(&probes, Kind::Codex), 1);
    }

    #[test]
    fn model_error_summary_clamps_long_stack_traces() {
        let short = "Codex is not signed in";
        assert_eq!(model_error_summary(short), (short.to_owned(), false));

        let mut stack = String::from(
            "Could not start DeepSeek Harness to list models.\nError: dsh: profile \"acp\" does not exist",
        );
        for frame in 0..35 {
            stack.push_str(&format!(
                "\n    at frame{frame} (/usr/lib/node_modules/@deepseek-ai/dsh/index.js:{frame}:11)"
            ));
        }
        let (summary, has_details) = model_error_summary(&stack);
        assert!(has_details);
        assert_eq!(summary.lines().count(), 2);
        assert!(summary.contains("Could not start DeepSeek Harness to list models."));
        assert!(summary.contains("profile \"acp\" does not exist"));

        let long_single = "报".repeat(300);
        let (clamped, has_more) = model_error_summary(&long_single);
        assert!(has_more);
        assert!(clamped.ends_with('…'));
        assert!(clamped.chars().count() <= 221);
    }

    #[gpui::test]
    fn long_stack_trace_error_collapses_details_and_keeps_retry_actionable(
        cx: &mut gpui::TestAppContext,
    ) {
        static ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
        ATTEMPTS.store(0, Ordering::SeqCst);
        let mut stack = String::from(
            "Could not start DeepSeek Harness to list models.\nDeepSeek Harness (dsh) 0.2.1 or newer is required.",
        );
        for frame in 0..35 {
            stack.push_str(&format!("\n    at bootFrame{frame} (index.js:{frame}:1)"));
        }
        let err_payload = stack.clone();
        let _fakes = TestProbes::new(
            |kind| kind == Kind::Dsh,
            move |_, _| {
                if ATTEMPTS.fetch_add(1, Ordering::SeqCst) == 0 {
                    Err(err_payload.clone())
                } else {
                    Ok(vec![model("deepseek-official/deepseek-chat")])
                }
            },
        );
        cx.update(|cx| cx.set_global(prefs(None)));
        provider::scan_availability(false);
        let window = open(cx, Kind::Dsh, "/work", Profile::default(), Vec::new());
        cx.run_until_parked();
        {
            let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
            visual.run_until_parked();
            assert!(visual.debug_bounds("model-error-details").is_none());
            let retry = visual.debug_bounds("retry-models").unwrap();
            let toggle = visual.debug_bounds("toggle-model-error-details").unwrap();
            visual.simulate_click(toggle.center(), Default::default());
            visual.run_until_parked();
            let details = visual.debug_bounds("model-error-details").unwrap();
            assert!(details.size.height > px(0.) && details.size.height <= px(110.));
            let expanded_retry = visual.debug_bounds("retry-models").unwrap();
            assert!(details.bottom() <= expanded_retry.top());
            assert_eq!(expanded_retry.bottom(), retry.bottom());
            visual.simulate_click(expanded_retry.center(), Default::default());
        }
        cx.run_until_parked();
        window
            .update(cx, |list, _, cx| {
                assert!(list.errors.is_empty());
                assert_eq!(list.expanded_error, None);
                assert_eq!(
                    ids(list, cx),
                    vec![None, Some("deepseek-official/deepseek-chat".into())]
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn model_list_multi_select_toggles_up_to_cap_without_emitting_single_pick(
        cx: &mut gpui::TestAppContext,
    ) {
        let _fakes = TestProbes::new(
            |kind| kind == Kind::Claude,
            |_, _| {
                Ok(vec![
                    model("claude-sonnet-4"),
                    model("claude-opus-4"),
                    model("claude-haiku-4"),
                    model("claude-extra-1"),
                    model("claude-extra-2"),
                ])
            },
        );
        cx.update(|cx| cx.set_global(prefs(None)));
        provider::scan_availability(false);

        let single_picks = std::sync::Arc::new(Mutex::new(Vec::<(Kind, Option<String>)>::new()));
        let multi_changes =
            std::sync::Arc::new(Mutex::new(Vec::<Vec<(Kind, Option<String>)>>::new()));
        let single_picks_sub = single_picks.clone();
        let multi_changes_sub = multi_changes.clone();

        let window = cx.add_window(|_, cx| {
            ModelList::new_for(
                Kind::Claude,
                Some("claude-sonnet-4".into()),
                "/work/repo",
                Profile::default(),
                Vec::new(),
                true,
                cx,
            )
            .with_multi_select(true, vec![(Kind::Claude, Some("claude-sonnet-4".into()))])
        });
        let list_entity = window.entity(cx).unwrap();
        cx.update(|cx| {
            cx.subscribe(&list_entity, move |_, picked: &ModelPicked, _| {
                single_picks_sub
                    .lock()
                    .unwrap()
                    .push((picked.0, picked.1.clone()));
            })
            .detach();
            cx.subscribe(&list_entity, move |_, changed: &CompareModelsChanged, _| {
                multi_changes_sub.lock().unwrap().push(changed.0.clone());
            })
            .detach();
        });
        cx.run_until_parked();

        window
            .update(cx, |list, _, cx| {
                // entries: [0]=None (Default), [1]=sonnet, [2]=opus, [3]=haiku, [4]=extra-1, [5]=extra-2
                list.toggle_multi_select(2, cx);
                list.toggle_multi_select(3, cx);
                assert_eq!(list.selected_models.len(), 3);
                // Fourth model hits MAX_COMPARE_MODELS (4).
                list.toggle_multi_select(4, cx);
                assert_eq!(list.selected_models.len(), MAX_COMPARE_MODELS);
                // Fifth model is ignored because cap is reached.
                list.toggle_multi_select(5, cx);
                assert_eq!(list.selected_models.len(), MAX_COMPARE_MODELS);
                // Toggling an already-selected model removes it.
                list.toggle_multi_select(3, cx);
                assert_eq!(list.selected_models.len(), 3);
            })
            .unwrap();
        cx.run_until_parked();
        // No single ModelPicked was emitted during multi-select.
        assert!(single_picks.lock().unwrap().is_empty());
        assert!(!multi_changes.lock().unwrap().is_empty());

        // Normal pick emits ModelPicked as before.
        window
            .update(cx, |list, _, cx| {
                list.pick(2, cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(single_picks.lock().unwrap().len(), 1);
    }
}
