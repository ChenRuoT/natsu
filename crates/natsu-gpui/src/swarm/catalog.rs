//! What a Swarm plan chooses from: the harness/model catalog, in the desktop's
//! `harness:model` ID form so runs saved by either app read the same, and the
//! user's model preferences (`natsu.swarm.modelPreferences`).
use natsu_core::provider::Kind;
use natsu_core::swarm::{
    Choice, ModelPreference, SWARM_MODEL_PREFERENCES_KEY, SwarmModelPreferences,
    SwarmPreferenceSnapshot, resolve_swarm_preferences,
};
use serde_json::Value;

/// The desktop's model ID for a native catalog entry (`claude:claude-opus-5-5`).
/// The desktop names the same model `claude:opus-5-5`; [`native_model`] maps
/// both to what the CLI runs.
pub(crate) fn desktop_model(harness: &str, model: &str) -> String {
    if model.starts_with(&format!("{harness}:")) {
        model.to_owned()
    } else {
        format!("{harness}:{model}")
    }
}

/// The model a member's native session runs; `None` is the harness default.
pub(crate) fn native_model(harness: &str, model: &str) -> Option<String> {
    natsu_core::store::native_model(model, harness)
}

/// Whether two model IDs, in either app's form, name the same model.
pub(crate) fn same_model(harness: &str, a: &str, b: &str) -> bool {
    a == b || native_model(harness, a) == native_model(harness, b)
}

/// Choices from `app_access::models_catalog`: every model of every installed
/// harness, in catalog order.
pub(crate) fn choices(catalog: &Value) -> Vec<Choice> {
    let mut out: Vec<Choice> = Vec::new();
    for harness in catalog["harnesses"].as_array().into_iter().flatten() {
        let Some(id) = harness["id"]
            .as_str()
            .filter(|id| Kind::parse(id).is_some())
        else {
            continue;
        };
        if harness["available"] != true {
            continue;
        }
        for model in harness["models"].as_array().into_iter().flatten() {
            let Some(model_id) = model["id"].as_str().filter(|m| !m.trim().is_empty()) else {
                continue;
            };
            let model = desktop_model(id, model_id);
            if out.iter().any(|c| c.harness == id && c.model == model) {
                continue;
            }
            let name = model_name(harness, model_id);
            out.push(Choice {
                harness: id.to_owned(),
                model,
                name,
            });
        }
    }
    out
}

fn model_name(harness: &Value, model_id: &str) -> String {
    harness["models"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|model| model["id"] == model_id)
        .and_then(|model| model["name"].as_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(model_id)
        .to_owned()
}

/// Preferences with their models rewritten into the choices' IDs, so one the
/// desktop saved (`claude:opus-5-5`) resolves to the native catalog entry.
pub(crate) fn align_preferences(
    preferences: &SwarmModelPreferences,
    choices: &[Choice],
) -> SwarmModelPreferences {
    let align = |preference: &ModelPreference| {
        let mut next = preference.clone();
        if let Some(choice) = choices.iter().find(|choice| {
            choice.harness == preference.harness
                && same_model(&choice.harness, &choice.model, &preference.model)
        }) {
            next.model = choice.model.clone();
        }
        next
    };
    let mut next = preferences.clone();
    for preference in next.kinds.values_mut() {
        *preference = align(preference);
    }
    if let Some(specialties) = next.specialties.as_mut() {
        for preference in specialties.values_mut() {
            *preference = align(preference);
        }
    }
    next
}

/// The snapshot a planning card carries.
pub(crate) fn resolve(
    preferences: &SwarmModelPreferences,
    choices: &[Choice],
) -> Option<SwarmPreferenceSnapshot> {
    resolve_swarm_preferences(&align_preferences(preferences, choices), choices)
}

/// The saved preferences: the native copy in the store, else the exact string
/// M3 migrated from the desktop into the workspace's preference metadata.
pub(crate) fn load_preferences(
    store: &natsu_core::store::Store,
    metadata: Option<&Value>,
) -> SwarmModelPreferences {
    if let Ok(Some(raw)) = store.setting(SWARM_MODEL_PREFERENCES_KEY) {
        return SwarmModelPreferences::parse(&raw);
    }
    metadata
        .and_then(|metadata| metadata.get(SWARM_MODEL_PREFERENCES_KEY))
        .and_then(Value::as_str)
        .map(SwarmModelPreferences::parse)
        .unwrap_or_default()
}

/// Save, or clear when nothing is set (the desktop removes the key then).
pub(crate) fn save_preferences(
    store: &natsu_core::store::Store,
    preferences: &SwarmModelPreferences,
) -> Result<(), String> {
    store.save_setting(
        SWARM_MODEL_PREFERENCES_KEY,
        &preferences.to_json().unwrap_or_default(),
    )
}

/// The user's Swarm model preferences while the app runs. The shell seeds it
/// at startup and Settings > Providers edits it.
#[derive(Clone, Default)]
pub(crate) struct Preferences {
    pub value: SwarmModelPreferences,
    pub store: Option<crate::runtime::Database>,
}
impl gpui::Global for Preferences {}

impl Preferences {
    pub(crate) fn install(
        store: crate::runtime::Database,
        metadata: Option<&Value>,
        cx: &mut gpui::App,
    ) {
        let value = crate::runtime::locked(&store)
            .map(|store| load_preferences(&store, metadata))
            .unwrap_or_default();
        cx.set_global(Self {
            value,
            store: Some(store),
        });
    }

    pub(crate) fn get(cx: &gpui::App) -> SwarmModelPreferences {
        cx.try_global::<Self>()
            .map(|p| p.value.clone())
            .unwrap_or_default()
    }

    /// Set or clear one role or specialty and save in the background.
    pub(crate) fn set(kind: &str, preference: Option<ModelPreference>, cx: &mut gpui::App) {
        let mut current = cx.try_global::<Self>().cloned().unwrap_or_default();
        current.value.set(kind, preference);
        let saved = current.value.clone();
        if let Some(store) = current.store.clone() {
            cx.background_executor()
                .spawn(async move {
                    if let Ok(store) = crate::runtime::locked(&store) {
                        let _ = save_preferences(&store, &saved);
                    }
                })
                .detach();
        }
        cx.set_global(current);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn choices_use_desktop_ids_and_skip_missing_harnesses() {
        let catalog = json!({"harnesses": [
            {"id": "claude", "available": true, "models": [
                {"id": "claude-opus-5-5", "name": "Opus 5.5"},
                {"id": "claude-opus-5-5", "name": "Opus 5.5"},
                {"id": "", "name": "Empty"}
            ]},
            {"id": "codex", "available": false, "models": [{"id": "gpt", "name": "GPT"}]},
            {"id": "nope", "available": true, "models": [{"id": "x", "name": "X"}]},
            {"id": "cursor", "available": true, "models": [{"id": "cursor:composer-2.5", "name": ""}]}
        ]});
        let found = choices(&catalog);
        assert_eq!(
            found,
            vec![
                Choice {
                    harness: "claude".into(),
                    model: "claude:claude-opus-5-5".into(),
                    name: "Opus 5.5".into()
                },
                Choice {
                    harness: "cursor".into(),
                    model: "cursor:composer-2.5".into(),
                    name: "cursor:composer-2.5".into()
                },
            ]
        );
        assert_eq!(
            native_model("claude", &found[0].model).as_deref(),
            Some("claude-opus-5-5")
        );
    }

    #[test]
    fn desktop_preferences_resolve_against_native_choices() {
        let choices = vec![Choice {
            harness: "claude".into(),
            model: "claude:claude-opus-5-5".into(),
            name: "Opus 5.5".into(),
        }];
        let saved = SwarmModelPreferences::from_value(&json!({
            "version": 1,
            "kinds": {"decide": {"harness": "claude", "model": "claude:opus-5.5"}},
            "specialties": {"text": {"harness": "claude", "model": "claude:gone"}}
        }));
        let snapshot = resolve(&saved, &choices).unwrap();
        assert_eq!(snapshot.kinds["decide"].name, "Opus 5.5");
        assert_eq!(snapshot.kinds["decide"].model, "claude:claude-opus-5-5");
        assert_eq!(
            snapshot.unavailable.as_ref().unwrap()["text"].model,
            "claude:gone"
        );
        assert!(same_model("claude", "claude:opus-5.5", "claude-opus-5-5"));
        assert!(!same_model("claude", "claude:opus-5", "claude-opus-5-5"));
    }

    #[test]
    fn preferences_load_from_the_store_before_the_desktop_copy() {
        let store = natsu_core::store::Store::open(std::path::Path::new(":memory:")).unwrap();
        let desktop = json!({SWARM_MODEL_PREFERENCES_KEY: r#"{"version":1,"kinds":{"execute":{"harness":"codex","model":"codex:gpt"}}}"#});
        let seeded = load_preferences(&store, Some(&desktop));
        assert_eq!(seeded.get("execute").unwrap().model, "codex:gpt");
        let mut edited = seeded.clone();
        edited.set("execute", None);
        save_preferences(&store, &edited).unwrap();
        assert!(load_preferences(&store, Some(&desktop)).is_empty());
        edited.set(
            "backend",
            Some(ModelPreference {
                harness: "claude".into(),
                model: "claude:sonnet-5".into(),
                model_settings: None,
            }),
        );
        save_preferences(&store, &edited).unwrap();
        assert_eq!(
            load_preferences(&store, None).get("backend").unwrap().model,
            "claude:sonnet-5"
        );
    }
}
