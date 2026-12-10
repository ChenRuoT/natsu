//! Swarm model preferences (`natsu.swarm.modelPreferences`), ported from the
//! desktop's `src/features/swarm/model/preferences.ts`. Parsing reuses
//! [`DesktopPreferences::parse_swarm_model_preferences`], so the desktop
//! value, the copy M3 migrated into the sidecar and what GPUI saves are read
//! by one parser. Preferences are non-binding planning guidance.
use super::types::{Choice, ModelSettings};
use crate::desktop_preferences::DesktopPreferences;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const SWARM_MODEL_PREFERENCES_KEY: &str = "natsu.swarm.modelPreferences";
/// Roles: decision, investigation, execution.
pub const SWARM_WORK_KINDS: [&str; 3] = ["decide", "investigate", "execute"];
/// Specialty overrides; they take precedence over execution when work matches.
pub const SWARM_SPECIALTY_KINDS: [&str; 3] = ["frontend", "backend", "text"];

/// Preferred harness, model and optional model settings for one kind of work.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPreference {
    pub harness: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_settings: Option<ModelSettings>,
}

/// Stored user preferences for Swarm member model selection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmModelPreferences {
    pub version: u8,
    pub kinds: BTreeMap<String, ModelPreference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub specialties: Option<BTreeMap<String, ModelPreference>>,
}

impl Default for SwarmModelPreferences {
    fn default() -> Self {
        Self {
            version: 1,
            kinds: BTreeMap::new(),
            specialties: None,
        }
    }
}

impl SwarmModelPreferences {
    /// Leniently parse a stored value; bad entries are dropped one by one.
    pub fn parse(raw: &str) -> Self {
        DesktopPreferences::parse_swarm_model_preferences(raw)
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    pub fn from_value(value: &Value) -> Self {
        Self::parse(&value.to_string())
    }

    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty() && self.specialties.as_ref().is_none_or(BTreeMap::is_empty)
    }

    /// The value to store, or `None` when every entry is unset (the desktop
    /// then removes the key).
    pub fn to_json(&self) -> Option<String> {
        let sanitized = Self::parse(&serde_json::to_string(self).ok()?);
        (!sanitized.is_empty()).then(|| serde_json::to_string(&sanitized).expect("serializable"))
    }

    /// Set or clear one role (`decide`, `investigate`, `execute`) or
    /// specialty (`frontend`, `backend`, `text`).
    pub fn set(&mut self, kind: &str, preference: Option<ModelPreference>) {
        let section = if SWARM_SPECIALTY_KINDS.contains(&kind) {
            self.specialties.get_or_insert_with(BTreeMap::new)
        } else if SWARM_WORK_KINDS.contains(&kind) {
            &mut self.kinds
        } else {
            return;
        };
        match preference {
            Some(preference) => {
                section.insert(kind.to_owned(), preference);
            }
            None => {
                section.remove(kind);
            }
        }
        // Keep only what the parser accepts, as the desktop does on save.
        let sanitized = serde_json::to_string(self)
            .map(|raw| Self::parse(&raw))
            .unwrap_or_default();
        *self = sanitized;
    }

    pub fn get(&self, kind: &str) -> Option<&ModelPreference> {
        self.kinds
            .get(kind)
            .or_else(|| self.specialties.as_ref()?.get(kind))
    }
}

/// A preference resolved against the catalog.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreferenceChoice {
    pub harness: String,
    pub model: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_settings: Option<ModelSettings>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRef {
    pub harness: String,
    pub model: String,
}

/// Preferences resolved against the catalog when planning a Swarm; stored on
/// the plan card and the run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmPreferenceSnapshot {
    #[serde(default)]
    pub kinds: BTreeMap<String, PreferenceChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub specialties: Option<BTreeMap<String, PreferenceChoice>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<BTreeMap<String, ModelRef>>,
}

/// How one preference resolves against the choices available now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    Unset,
    /// The catalog is still being probed.
    Checking(ModelPreference),
    Unavailable(ModelPreference),
    Available {
        choice: Choice,
        model_settings: Option<ModelSettings>,
    },
}

/// Adjust saved settings to what the chosen model offers (the desktop merges
/// them with the catalog model's setting definitions). The identity keeps them.
pub type Normalize<'a> = &'a dyn Fn(&Choice, &ModelSettings) -> Option<ModelSettings>;

fn keep(_: &Choice, saved: &ModelSettings) -> Option<ModelSettings> {
    (!saved.is_empty()).then(|| saved.clone())
}

pub fn resolve_preference(
    preference: Option<&ModelPreference>,
    choices: &[Choice],
    probing: bool,
    normalize: Normalize,
) -> Resolved {
    let Some(preference) = preference else {
        return Resolved::Unset;
    };
    if let Some(choice) = choices
        .iter()
        .find(|entry| entry.harness == preference.harness && entry.model == preference.model)
    {
        let model_settings = preference
            .model_settings
            .as_ref()
            .filter(|saved| !saved.is_empty())
            .and_then(|saved| normalize(choice, saved))
            .filter(|settings| !settings.is_empty());
        return Resolved::Available {
            choice: choice.clone(),
            model_settings,
        };
    }
    if probing {
        Resolved::Checking(preference.clone())
    } else {
        Resolved::Unavailable(preference.clone())
    }
}

/// Resolve every configured role and specialty into a snapshot for planning
/// and the card; `None` only when nothing is configured.
pub fn resolve_swarm_preferences(
    preferences: &SwarmModelPreferences,
    choices: &[Choice],
) -> Option<SwarmPreferenceSnapshot> {
    resolve_swarm_preferences_with(preferences, choices, &keep)
}

pub fn resolve_swarm_preferences_with(
    preferences: &SwarmModelPreferences,
    choices: &[Choice],
    normalize: Normalize,
) -> Option<SwarmPreferenceSnapshot> {
    let mut kinds = BTreeMap::new();
    let mut specialties = BTreeMap::new();
    let mut unavailable = BTreeMap::new();
    let mut resolve = |kind: &str,
                       preference: Option<&ModelPreference>,
                       into: &mut BTreeMap<String, PreferenceChoice>| {
        match resolve_preference(preference, choices, false, normalize) {
            Resolved::Available {
                choice,
                model_settings,
            } => {
                into.insert(
                    kind.to_owned(),
                    PreferenceChoice {
                        harness: choice.harness,
                        model: choice.model,
                        name: choice.name,
                        model_settings,
                    },
                );
            }
            Resolved::Unavailable(preference) => {
                unavailable.insert(
                    kind.to_owned(),
                    ModelRef {
                        harness: preference.harness,
                        model: preference.model,
                    },
                );
            }
            Resolved::Unset | Resolved::Checking(_) => {}
        }
    };
    for kind in SWARM_WORK_KINDS {
        resolve(kind, preferences.kinds.get(kind), &mut kinds);
    }
    for kind in SWARM_SPECIALTY_KINDS {
        resolve(
            kind,
            preferences
                .specialties
                .as_ref()
                .and_then(|section| section.get(kind)),
            &mut specialties,
        );
    }
    if kinds.is_empty() && specialties.is_empty() && unavailable.is_empty() {
        return None;
    }
    Some(SwarmPreferenceSnapshot {
        kinds,
        specialties: (!specialties.is_empty()).then_some(specialties),
        unavailable: (!unavailable.is_empty()).then_some(unavailable),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn choice(harness: &str, model: &str, name: &str) -> Choice {
        Choice {
            harness: harness.into(),
            model: model.into(),
            name: name.into(),
        }
    }

    #[test]
    fn parses_leniently_and_drops_bad_entries() {
        let raw = json!({
            "version": 1,
            "kinds": {
                "decide": {"harness": "claude", "model": " claude:opus ", "modelSettings": {"effort": "high"}},
                "investigate": {"harness": "nope", "model": "x"},
                "review": {"harness": "codex", "model": "codex:gpt"}
            },
            "specialties": {"text": {"harness": "dsh", "model": "dsh:chat"}, "frontend": {"harness": "dsh", "model": ""}}
        });
        let parsed = SwarmModelPreferences::from_value(&raw);
        assert_eq!(parsed.kinds.len(), 1);
        assert_eq!(parsed.kinds["decide"].model, "claude:opus");
        assert_eq!(
            parsed.kinds["decide"].model_settings.as_ref().unwrap()["effort"],
            "high"
        );
        assert_eq!(parsed.specialties.as_ref().unwrap().len(), 1);
        assert!(SwarmModelPreferences::parse("not json").is_empty());
        assert!(SwarmModelPreferences::parse(r#"{"version":2,"kinds":{}}"#).is_empty());
    }

    #[test]
    fn set_and_save_clear_the_key_when_nothing_is_left() {
        let mut preferences = SwarmModelPreferences::default();
        assert_eq!(preferences.to_json(), None);
        preferences.set(
            "frontend",
            Some(ModelPreference {
                harness: "claude".into(),
                model: "claude:haiku".into(),
                model_settings: None,
            }),
        );
        preferences.set(
            "execute",
            Some(ModelPreference {
                harness: "unknown".into(),
                model: "m".into(),
                model_settings: None,
            }),
        );
        assert!(preferences.get("execute").is_none());
        assert_eq!(preferences.get("frontend").unwrap().model, "claude:haiku");
        let saved: Value = serde_json::from_str(&preferences.to_json().unwrap()).unwrap();
        assert_eq!(
            saved,
            json!({"version": 1, "kinds": {}, "specialties": {"frontend": {"harness": "claude", "model": "claude:haiku"}}})
        );
        preferences.set("frontend", None);
        assert_eq!(preferences.to_json(), None);
    }

    #[test]
    fn resolves_against_the_available_choices() {
        let choices = [
            choice("codex", "gpt", "GPT"),
            choice("claude", "haiku", "Haiku"),
        ];
        let preferences = SwarmModelPreferences::from_value(&json!({
            "version": 1,
            "kinds": {
                "decide": {"harness": "codex", "model": "gpt", "modelSettings": {"reasoning": "high"}},
                "execute": {"harness": "cursor", "model": "gone"}
            },
            "specialties": {"backend": {"harness": "claude", "model": "haiku"}}
        }));
        let snapshot = resolve_swarm_preferences(&preferences, &choices).unwrap();
        assert_eq!(snapshot.kinds["decide"].name, "GPT");
        assert_eq!(
            snapshot.kinds["decide"].model_settings.as_ref().unwrap()["reasoning"],
            "high"
        );
        assert_eq!(
            snapshot.specialties.as_ref().unwrap()["backend"].name,
            "Haiku"
        );
        assert_eq!(
            snapshot.unavailable.as_ref().unwrap()["execute"].model,
            "gone"
        );
        assert!(resolve_swarm_preferences(&SwarmModelPreferences::default(), &choices).is_none());
        assert_eq!(
            resolve_preference(preferences.get("execute"), &choices, true, &keep),
            Resolved::Checking(preferences.get("execute").unwrap().clone())
        );
        assert_eq!(
            resolve_preference(None, &choices, false, &keep),
            Resolved::Unset
        );
    }
}
