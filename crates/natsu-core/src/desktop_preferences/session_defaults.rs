//! Read the same model choices and remembered controls used by newSession.
use super::DesktopPreferences;
use crate::agent::Settings;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

const SWARM_KINDS: [&str; 3] = ["decide", "investigate", "execute"];
const SWARM_SPECIALTIES: [&str; 3] = ["frontend", "backend", "text"];

impl DesktopPreferences {
    /// The desktop Swarm role and specialty model preferences
    /// (`natsu.swarm.modelPreferences`), or `None` when nothing usable is saved.
    pub fn swarm_model_preferences(&self) -> Option<Value> {
        Self::parse_swarm_model_preferences(self.get("natsu.swarm.modelPreferences")?)
    }

    /// The desktop Usage Statistics custom per-model rates
    /// (`natsu.statistics.modelRates`), or `None` when nothing usable is saved.
    pub fn model_rates(&self) -> Option<Map<String, Value>> {
        Self::parse_model_rates(self.get(super::MODEL_RATES_KEY)?)
    }

    /// The imported rates string kept in a workspace's
    /// `desktop_preferences_metadata`, verbatim as the desktop saved it.
    pub fn imported_model_rates(workspace: &Value) -> Option<&str> {
        workspace["desktop_preferences_metadata"][super::MODEL_RATES_KEY].as_str()
    }

    /// Parse a saved `natsu.statistics.modelRates` string the way the
    /// desktop's Statistics page uses it: an object keyed by
    /// `JSON.stringify([provider, model | null])`, each value
    /// `{input, output}` holding the typed USD per million tokens as strings.
    /// Entries with another key shape or non-string rates are dropped; a
    /// missing field becomes `""`, as the desktop editor writes it.
    pub fn parse_model_rates(raw: &str) -> Option<Map<String, Value>> {
        let Value::Object(raw) = serde_json::from_str(raw).ok()? else {
            return None;
        };
        let rates: Map<String, Value> = raw
            .into_iter()
            .filter(|(key, _)| {
                serde_json::from_str::<Value>(key).is_ok_and(|key| {
                    key.as_array().is_some_and(|parts| {
                        parts.len() == 2
                            && parts[0].is_string()
                            && (parts[1].is_string() || parts[1].is_null())
                    })
                })
            })
            .filter_map(|(key, rate)| {
                let field = |name: &str| match rate.get(name) {
                    None | Some(Value::Null) => Some(String::new()),
                    Some(Value::String(text)) => Some(text.clone()),
                    Some(_) => None,
                };
                let mut parsed = Map::new();
                parsed.insert("input".into(), Value::String(field("input")?));
                parsed.insert("output".into(), Value::String(field("output")?));
                for optional in ["cacheRead", "cacheWrite"] {
                    let value = field(optional)?;
                    if !value.is_empty() {
                        parsed.insert(optional.into(), Value::String(value));
                    }
                }
                Some((key, Value::Object(parsed)))
            })
            .collect();
        (!rates.is_empty()).then_some(rates)
    }

    /// Parse a saved `natsu.swarm.modelPreferences` string, such as the copy
    /// kept in `desktop_preferences_metadata`, the way the desktop's
    /// `parseSwarmModelPreferences` does: `{version:1, kinds, specialties?}`,
    /// each entry `{harness, model, modelSettings?}`. Bad entries are dropped
    /// one by one; model IDs stay in the desktop's `provider:model` form.
    pub fn parse_swarm_model_preferences(raw: &str) -> Option<Value> {
        let raw: Value = serde_json::from_str(raw).ok()?;
        if raw["version"] != 1 || !raw["kinds"].is_object() {
            return None;
        }
        let kinds = swarm_section(&raw["kinds"], &SWARM_KINDS);
        let specialties = swarm_section(&raw["specialties"], &SWARM_SPECIALTIES);
        if kinds.is_empty() && specialties.is_empty() {
            return None;
        }
        let mut out = json!({"version": 1, "kinds": kinds});
        if !specialties.is_empty() {
            out["specialties"] = Value::Object(specialties);
        }
        Some(out)
    }

    /// Defaults for a new conversation of the already selected provider.
    /// Stored conversations retain their own model and control values.
    pub fn session_defaults(&self, provider: &str, cwd: &str) -> Option<Settings> {
        if !self.is_available() {
            return None;
        }
        let projects = self.json("natsu.projectProviderSettings.v1");
        let key = crate::files::path_key(cwd);
        let project = projects.as_ref().and_then(|values| values.get(&key));
        let defaults = self.json("natsu.defaultModels");
        let last = self.json("natsu.lastModel");
        let model = project
            .and_then(|project| project["models"][provider].as_str())
            .or_else(|| {
                project
                    .filter(|project| project["defaultHarness"] == provider)
                    .and_then(|project| project["defaultModel"].as_str())
            })
            .or_else(|| {
                defaults
                    .as_ref()
                    .and_then(|models| models[provider].as_str())
            })
            .or_else(|| {
                last.as_ref()
                    .filter(|last| last["harness"] == provider)
                    .and_then(|last| last["model"].as_str())
            })
            .and_then(|model| crate::store::native_model(model, provider));
        let controls: HashMap<String, String> = self
            .json("natsu.lastModelSettings")
            .as_ref()
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(key, value)| value.as_str().map(|value| (key.clone(), value.to_owned())))
            // lastModelSettings remembers every provider's controls together.
            // newSession merges only controls defined by the chosen provider.
            .filter(|(key, value)| match provider {
                "codex" => matches!(key.as_str(), "reasoningEffort" | "serviceTier"),
                "claude" => {
                    matches!(key.as_str(), "effort" | "fast" | "context")
                        || (key == "thinking" && matches!(value.as_str(), "true" | "false"))
                }
                _ if matches!(
                    key.as_str(),
                    "effort"
                        | "reasoning"
                        | "reasoningEffort"
                        | "reasoning_effort"
                        | "thinking"
                        | "variant"
                ) =>
                {
                    effort_keys(provider).contains(&key.as_str())
                }
                _ => true,
            })
            .collect();
        if model.is_none() && controls.is_empty() {
            return None;
        }
        Some(Settings {
            model,
            effort: effort_keys(provider)
                .iter()
                .find_map(|key| controls.get(*key).cloned()),
            fast: controls.get("fast").is_some_and(|value| value == "true"),
            service_tier: controls.get("serviceTier").cloned(),
            thinking: controls
                .get("thinking")
                .and_then(|value| value.parse().ok()),
            model_settings: controls,
            ..Default::default()
        })
    }
}

fn swarm_section(value: &Value, names: &[&str]) -> Map<String, Value> {
    names
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), swarm_entry(&value[*name])?)))
        .collect()
}

/// JavaScript string lengths count UTF-16 units.
fn js_length(value: &str) -> usize {
    value.encode_utf16().count()
}

fn swarm_entry(value: &Value) -> Option<Value> {
    let harness = value["harness"]
        .as_str()
        .filter(|id| crate::provider::Kind::parse(id).is_some())?;
    let model = value["model"]
        .as_str()
        .map(str::trim)
        .filter(|model| !model.is_empty() && js_length(model) <= 256)?;
    let mut entry = json!({"harness": harness, "model": model});
    if let Some(settings) = swarm_settings(&value["modelSettings"]) {
        entry["modelSettings"] = settings;
    }
    Some(entry)
}

/// All settings or none, as on the desktop: one bad pair drops the map.
fn swarm_settings(value: &Value) -> Option<Value> {
    let settings = value.as_object()?;
    if settings.is_empty() || settings.len() > 32 {
        return None;
    }
    let mut out = Map::new();
    for (key, value) in settings {
        let key = key.trim();
        let value = value.as_str()?.trim();
        if key.is_empty() || js_length(key) > 128 || value.is_empty() || js_length(value) > 256 {
            return None;
        }
        out.insert(key.to_owned(), json!(value));
    }
    Some(Value::Object(out))
}

fn effort_keys(provider: &str) -> &'static [&'static str] {
    match provider {
        "codex" => &["reasoningEffort"],
        "claude" | "grok" | "fx" | "devin" | "antigravity" | "dsh" => &["effort"],
        "cursor" => &["reasoning", "reasoning_effort"],
        "pi" | "omp" => &["thinking"],
        "opencode" => &["variant"],
        _ => &[
            "effort",
            "reasoning",
            "reasoningEffort",
            "reasoning_effort",
            "variant",
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preferences(entries: &[(&str, Value)]) -> DesktopPreferences {
        DesktopPreferences {
            available: true,
            values: entries
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn model_rates_parse_like_the_desktop_and_drop_bad_entries() {
        let source = preferences(&[(
            "natsu.statistics.modelRates",
            json!({
                r#"["claude","claude-opus-4-8"]"#: {"input":"15", "output":"75", "cacheRead":"1.5", "cacheWrite":"18.75"},
                r#"["codex",null]"#: {"input":"1.25"},
                r#"["dsh","chat"]"#: {"input":2, "output":"3"},
                "claude-opus-4-8": {"input":"1", "output":"2"},
                r#"["claude"]"#: {"input":"1", "output":"2"}
            }),
        )]);
        let rates = source.model_rates().unwrap();
        assert_eq!(
            Value::Object(rates),
            json!({
                r#"["claude","claude-opus-4-8"]"#: {"input":"15", "output":"75", "cacheRead":"1.5", "cacheWrite":"18.75"},
                r#"["codex",null]"#: {"input":"1.25", "output":""}
            })
        );
        for raw in ["{}", "[]", "not json", r#"{"x":{"input":"1"}}"#] {
            assert_eq!(DesktopPreferences::parse_model_rates(raw), None);
        }
    }

    #[test]
    fn imported_model_rates_survive_the_workspace_import() {
        let raw = json!({r#"["claude","claude-opus-4-8"]"#: {"input":"15", "output":"75"}});
        let source = preferences(&[("natsu.statistics.modelRates", raw.clone())]);
        let mut workspace = json!({});
        source.apply_workspace(&mut workspace);
        let imported = DesktopPreferences::imported_model_rates(&workspace).unwrap();
        assert_eq!(imported, raw.to_string());
        assert!(DesktopPreferences::parse_model_rates(imported).is_some());
        assert_eq!(DesktopPreferences::imported_model_rates(&json!({})), None);
    }

    #[test]
    fn swarm_model_preferences_parse_like_the_desktop_and_drop_bad_entries() {
        let source = preferences(&[(
            "natsu.swarm.modelPreferences",
            json!({
                "version": 1,
                "kinds": {
                    "decide": {"harness":"claude", "model":" claude:opus-4.8 ", "modelSettings":{"effort":"high"}},
                    "investigate": {"harness":"unknown", "model":"x"},
                    "execute": {"harness":"codex", "model":"codex:gpt-6.1-sol", "modelSettings":{"reasoningEffort":"xhigh", "bad": 3}},
                    "review": {"harness":"codex", "model":"codex:gpt-6.1-sol"}
                },
                "specialties": {
                    "frontend": {"harness":"dsh", "model":""},
                    "text": {"harness":"dsh", "model":"dsh:chat"}
                }
            }),
        )]);
        assert_eq!(
            source.swarm_model_preferences(),
            Some(json!({
                "version": 1,
                "kinds": {
                    "decide": {"harness":"claude", "model":"claude:opus-4.8", "modelSettings":{"effort":"high"}},
                    "execute": {"harness":"codex", "model":"codex:gpt-6.1-sol"}
                },
                "specialties": {"text": {"harness":"dsh", "model":"dsh:chat"}}
            }))
        );
        for raw in [
            r#"{"version":2,"kinds":{"decide":{"harness":"claude","model":"m"}}}"#,
            r#"{"version":1,"kinds":{"decide":{"harness":"nope","model":"m"}}}"#,
            r#"{"version":1,"specialties":{"text":{"harness":"dsh","model":"m"}}}"#,
            "not json",
        ] {
            assert_eq!(DesktopPreferences::parse_swarm_model_preferences(raw), None);
        }
        assert!(preferences(&[]).swarm_model_preferences().is_none());
    }

    #[test]
    fn desktop_model_keys_and_remembered_effort_seed_new_conversations() {
        let source = preferences(&[
            ("natsu.defaultModels", json!({"codex":"codex:gpt-6.1-sol"})),
            (
                "natsu.lastModelSettings",
                json!({"effort":"medium","reasoningEffort":"xhigh","serviceTier":"default","thinking":"high","variant":"xhigh"}),
            ),
        ]);
        let settings = source.session_defaults("codex", "/work").unwrap();
        assert_eq!(settings.model.as_deref(), Some("gpt-6.1-sol"));
        assert_eq!(settings.effort.as_deref(), Some("xhigh"));
        assert_eq!(settings.service_tier.as_deref(), Some("default"));
        assert!(!settings.model_settings.contains_key("effort"));
        let claude = source.session_defaults("claude", "/work").unwrap();
        assert_eq!(claude.effort.as_deref(), Some("medium"));
        assert!(!claude.model_settings.contains_key("reasoningEffort"));
    }

    #[test]
    fn project_models_win_and_other_provider_last_choices_do_not_leak() {
        let source = preferences(&[
            (
                "natsu.projectProviderSettings.v1",
                json!({"/work":{"defaultHarness":"claude","defaultModel":"claude:opus-4.8","models":{"codex":"codex:gpt-project"}}}),
            ),
            ("natsu.defaultModels", json!({"codex":"codex:gpt-global"})),
            (
                "natsu.lastModel",
                json!({"harness":"codex","model":"codex:gpt-last"}),
            ),
        ]);
        assert_eq!(
            source
                .session_defaults("codex", "/work")
                .unwrap()
                .model
                .as_deref(),
            Some("gpt-project")
        );
        assert_eq!(
            source
                .session_defaults("claude", "/work")
                .unwrap()
                .model
                .as_deref(),
            Some("claude-opus-4-8")
        );
        assert!(source.session_defaults("claude", "/other").is_none());
        assert!(DesktopPreferences::default()
            .session_defaults("codex", "/work")
            .is_none());
    }
}
