//! The Swarm plan card, ported from the desktop's
//! `src/features/swarm/model/plan.ts`: the planning prompt, the
//! `<natsu_proposal>` extraction, member validation, the repair prompt and
//! the auto-start rule.
use super::js;
use super::paths::{project_relative_scope, scopes_overlap};
use super::preferences::{
    PreferenceChoice, SwarmPreferenceSnapshot, SWARM_SPECIALTY_KINDS, SWARM_WORK_KINDS,
};
use super::rules::{valid_handle, MAX_MEMBERS};
use super::types::{Choice, ModelSettings, SwarmIsolation, SwarmLimits};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::sync::LazyLock;

/// One member as the lead planned it and the user may edit it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmPlanMember {
    pub name: String,
    pub role: String,
    /// The member's first post from the lead: everything it starts with.
    pub brief: String,
    pub harness: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_settings: Option<ModelSettings>,
    pub files: Vec<String>,
    pub watches: Vec<String>,
    /// Start at once; otherwise it waits until a post reaches it.
    pub wake: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProposalStatus {
    #[default]
    Planning,
    Ready,
    Invalid,
    Starting,
    Approved,
}

/// The plan card. Execution needs the user's confirmation of this card,
/// unless the lead's permission mode already lets agents act without asking.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmProposal {
    pub version: u8,
    /// Always "swarm".
    pub kind: String,
    pub lead_id: String,
    pub cwd: String,
    /// The checkout inspected while planning; merged work lands here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_cwd: Option<String>,
    pub request: String,
    pub author: Choice,
    pub choices: Vec<Choice>,
    pub limits: SwarmLimits,
    pub status: ProposalStatus,
    pub title: String,
    pub summary: String,
    pub members: Vec<SwarmPlanMember>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Detected before planning; the swarm detects it again when it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation: Option<SwarmIsolation>,
    /// Snapshot of user model preferences resolved when planning started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferences: Option<SwarmPreferenceSnapshot>,
    /// Kept on an invalid card so a retry repairs the response directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<String>,
    /// Started without confirmation, under the lead's permission mode then
    /// (`"auto"` or `"full-access"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_started: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SwarmProposal {
    /// A card in `planning` state for a request.
    pub fn draft(
        lead_id: &str,
        cwd: &str,
        checkout_cwd: Option<&str>,
        request: &str,
        author: Choice,
        choices: Vec<Choice>,
    ) -> Self {
        Self {
            version: 1,
            kind: "swarm".into(),
            lead_id: lead_id.into(),
            cwd: cwd.into(),
            checkout_cwd: checkout_cwd.map(str::to_owned),
            request: request.into(),
            author,
            choices,
            limits: DEFAULT_LIMITS,
            ..Default::default()
        }
    }

    /// Where the plan was inspected and merged work lands.
    pub fn checkout(&self) -> &str {
        self.checkout_cwd.as_deref().unwrap_or(&self.cwd)
    }
}

pub const ACTIVE_CHOICES: [u32; 4] = [1, 2, 3, 4];
pub const TURN_CHOICES: [u32; 4] = [20, 40, 80, 160];
pub const DEFAULT_LIMITS: SwarmLimits = SwarmLimits {
    active: 3,
    turns: 40,
};

/// Whether a ready plan starts without the user's confirmation. Members
/// inherit the lead's permission mode (`"supervised"`, `"auto-accept-edits"`,
/// `"auto"`, `"full-access"`), so Auto and Full access have already said "act
/// without asking". In a shared folder writes land without a merge to review,
/// so there only Full access skips the card.
pub fn starts_without_confirmation(mode: Option<&str>, isolation: Option<SwarmIsolation>) -> bool {
    match mode {
        Some("full-access") => true,
        Some("auto") => isolation != Some(SwarmIsolation::Shared),
        _ => false,
    }
}

fn integer(value: &Value) -> Option<i64> {
    let number = value.as_f64()?;
    (number.fract() == 0.0 && number.is_finite()).then_some(number as i64)
}

pub fn validate_limits(value: &Value) -> Result<SwarmLimits, String> {
    let active = integer(&value["active"])
        .filter(|active| ACTIVE_CHOICES.contains(&(*active as u32)) && (1..=4).contains(active))
        .ok_or("Choose 1 to 4 members running at once")?;
    let turns = integer(&value["turns"])
        .filter(|turns| (4..=400).contains(turns))
        .ok_or("Choose a turn budget between 4 and 400")?;
    Ok(SwarmLimits {
        active: active as u32,
        turns: turns as u32,
    })
}

impl SwarmLimits {
    pub fn validate(self) -> Result<Self, String> {
        validate_limits(&json!({"active": self.active, "turns": self.turns}))
    }
}

fn text(value: &Value, label: &str, max: usize) -> Result<String, String> {
    match value.as_str() {
        Some(raw) if !raw.trim().is_empty() && js::len(raw) <= max => Ok(raw.trim().to_owned()),
        _ => Err(format!("Provide {label} (up to {max} characters)")),
    }
}

fn list(value: &Value, label: &str, max: usize) -> Result<Vec<String>, String> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    let items = value
        .as_array()
        .filter(|items| items.len() <= max)
        .ok_or_else(|| format!("Invalid {label}"))?;
    let mut out: Vec<String> = Vec::new();
    for item in items.iter().filter(|item| item.as_str() != Some("")) {
        let item = text(item, label, 512)?;
        if !out.contains(&item) {
            out.push(item);
        }
    }
    Ok(out)
}

pub fn validate_model_settings(value: &Value) -> Result<Option<ModelSettings>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let entries = value
        .as_object()
        .filter(|entries| entries.len() <= 32)
        .ok_or("Invalid model settings")?;
    if entries.is_empty() {
        return Ok(None);
    }
    entries
        .iter()
        .map(|(key, entry)| {
            Ok((
                text(&Value::String(key.clone()), "a model setting", 128)?,
                text(entry, "a model setting value", 256)?,
            ))
        })
        .collect::<Result<ModelSettings, String>>()
        .map(Some)
}

fn display(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Validate members before anything can run. Scopes must not overlap.
pub fn validate_swarm_members(
    value: &Value,
    choices: &[Choice],
    cwd: Option<&str>,
) -> Result<Vec<SwarmPlanMember>, String> {
    let raw = value
        .as_array()
        .filter(|items| !items.is_empty() && items.len() <= MAX_MEMBERS)
        .ok_or_else(|| format!("Plan 1 to {MAX_MEMBERS} members"))?;
    let mut members = Vec::with_capacity(raw.len());
    for (index, input) in raw.iter().enumerate() {
        if !input.is_object() {
            return Err("Each member must be an object".into());
        }
        let name = text(
            &input["name"],
            &format!("a name for member {}", index + 1),
            32,
        )?
        .to_lowercase();
        if !valid_handle(&name) {
            return Err(format!(
                "Member name \"{name}\" must be a lowercase handle (letters, digits, - and _), not lead, user or all"
            ));
        }
        let model = text(&input["model"], &format!("a model for {name}"), 256)?;
        let mut harnesses: Vec<&str> = Vec::new();
        for choice in choices.iter().filter(|choice| choice.model == model) {
            if !harnesses.contains(&choice.harness.as_str()) {
                harnesses.push(&choice.harness);
            }
        }
        let given = &input["harness"];
        let harness = match given {
            Value::Null => (harnesses.len() == 1).then(|| harnesses[0].to_owned()),
            Value::String(harness) if harness.is_empty() => {
                (harnesses.len() == 1).then(|| harnesses[0].to_owned())
            }
            other => Some(display(other)),
        };
        // Only a string can equal a catalog harness (JavaScript's ===).
        let known = harness.as_ref().is_some_and(|harness| {
            (given.is_string() || given.is_null())
                && choices
                    .iter()
                    .any(|choice| choice.harness == *harness && choice.model == model)
        });
        let harness = match harness {
            Some(harness) if known => harness,
            other => {
                return Err(format!(
                    "{name} uses {} / {model}, which is not in the available catalog",
                    other.as_deref().unwrap_or("an unknown harness")
                ))
            }
        };
        let model_settings = validate_model_settings(&input["modelSettings"])?;
        let watches: Vec<String> = list(
            &input["watches"],
            &format!("watches for {name}"),
            MAX_MEMBERS,
        )?
        .into_iter()
        .map(|entry| entry.to_lowercase())
        .collect();
        let role = text(&input["role"], &format!("a role for {name}"), 160)?;
        let brief = text(&input["brief"], &format!("a brief for {name}"), 30_000)?;
        let files = list(&input["files"], &format!("files for {name}"), 64)?
            .iter()
            .map(|path| project_relative_scope(path, cwd, &name))
            .collect::<Result<Vec<_>, _>>()?;
        let wake = input["wake"].as_bool().unwrap_or(watches.is_empty());
        members.push(SwarmPlanMember {
            name,
            role,
            brief,
            harness,
            model,
            model_settings,
            files,
            watches,
            wake,
        });
    }
    let names: Vec<&str> = members.iter().map(|entry| entry.name.as_str()).collect();
    for (index, name) in names.iter().enumerate() {
        if names[..index].contains(name) {
            return Err("Member names must be unique".into());
        }
    }
    for entry in &members {
        for watched in &entry.watches {
            if !names.contains(&watched.as_str()) || *watched == entry.name {
                return Err(format!(
                    "{} watches \"{watched}\", which is not another member",
                    entry.name
                ));
            }
        }
    }
    for (index, entry) in members.iter().enumerate() {
        let other = members[index + 1..].iter().find(|next| {
            !entry.files.is_empty()
                && !next.files.is_empty()
                && scopes_overlap(&entry.files, &next.files)
        });
        if let Some(other) = other {
            let shared = other
                .files
                .iter()
                .find(|path| scopes_overlap(std::slice::from_ref(path), &entry.files))
                .cloned()
                .unwrap_or_default();
            return Err(format!(
                "{} and {} would both write {shared}. Each file has one owner.",
                entry.name, other.name
            ));
        }
    }
    if !members.iter().any(|entry| entry.wake) {
        return Err("At least one member must start at once".into());
    }
    Ok(members)
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "decide" => "decision (planning, design, review, judging results)",
        "investigate" => "investigation (read-only research: reading code, docs and logs)",
        "execute" => "execution (default for members that write files)",
        "frontend" => "frontend coding (UI, components, styling, client interactions)",
        "backend" => "backend coding (business logic, APIs, data, systems code)",
        _ => "text work (documentation, copy, translation, prose and summaries)",
    }
}

/// `JSON.stringify({harness, model, modelSettings?})`.
fn preference_payload(entry: &PreferenceChoice) -> (String, bool) {
    let settings = entry
        .model_settings
        .as_ref()
        .filter(|settings| !settings.is_empty());
    // serde_json keeps harness before model only when its map preserves
    // order; write the object by hand so the prompt matches the desktop's.
    let mut out = format!(
        "{{\"harness\":{},\"model\":{}",
        Value::String(entry.harness.clone()),
        Value::String(entry.model.clone())
    );
    if let Some(settings) = settings {
        out.push_str(&format!(",\"modelSettings\":{}", json!(settings)));
    }
    out.push('}');
    (out, settings.is_some())
}

fn preference_block(preferences: Option<&SwarmPreferenceSnapshot>) -> (Option<String>, bool) {
    let Some(preferences) = preferences else {
        return (None, false);
    };
    let mut has_settings = false;
    let mut roles = Vec::new();
    let mut specialties = Vec::new();
    for kind in SWARM_WORK_KINDS {
        if let Some(entry) = preferences.kinds.get(kind) {
            let (payload, settings) = preference_payload(entry);
            has_settings |= settings;
            roles.push(format!("- {}: {payload}", kind_label(kind)));
        }
    }
    for kind in SWARM_SPECIALTY_KINDS {
        if let Some(entry) = preferences
            .specialties
            .as_ref()
            .and_then(|section| section.get(kind))
        {
            let (payload, settings) = preference_payload(entry);
            has_settings |= settings;
            specialties.push(format!("- {}: {payload}", kind_label(kind)));
        }
    }
    if roles.is_empty() && specialties.is_empty() {
        return (None, false);
    }
    let mut lines = vec![
        "<user_model_preferences>".to_owned(),
        "The user prefers these models by kind of work. They are preferences, not rules: use them for members whose work fits a kind or specialty, and choose otherwise when the work calls for it, for example a reviewer on a different model from the author it checks. Kinds or specialties not listed are yours to choose from the available models.".to_owned(),
    ];
    lines.extend(roles);
    if !specialties.is_empty() {
        lines.push(
            "By specialty (takes precedence over execution when a member's work matches):".into(),
        );
        lines.extend(specialties);
    }
    lines.push("</user_model_preferences>".into());
    (Some(lines.join("\n")), has_settings)
}

/// `JSON.stringify(choices)`: `[{"harness","model","name"}, ...]`.
fn choices_json(choices: &[Choice]) -> String {
    serde_json::to_string(choices).expect("choices serialize")
}

/// The read-only planning turn's prompt.
/// How every Swarm planning and repair prompt opens.
const PLANNING_OPENING: &str = "Plan a Natsu Swarm for the request below.";

/// Whether a turn's prepared prompt plans (or repairs the plan of) a swarm:
/// the transcript gives such a turn the Swarm send burst.
pub fn is_swarm_planning_prompt(prompt: &str) -> bool {
    prompt.starts_with(PLANNING_OPENING)
}

pub fn swarm_planning_prompt(request: &str, proposal: &SwarmProposal) -> String {
    let cwd = proposal.checkout();
    let cwd_json = Value::String(cwd.to_owned()).to_string();
    let shared = proposal.isolation == Some(SwarmIsolation::Shared);
    let (block, has_settings) = preference_block(proposal.preferences.as_ref());
    let schema = if has_settings {
        r#"Return one JSON object inside <natsu_proposal>...</natsu_proposal>, with no Markdown in its fields: {"title":"Short title","summary":"How the work fits together","members":[{"name":"parser","role":"One line","brief":"...","harness":"exact harness ID","model":"exact model ID","modelSettings":{"id":"value"},"files":["src/parse.ts"],"watches":[],"wake":true}]}. "modelSettings" is optional; copy it from a preference when you use that model."#
    } else {
        r#"Return one JSON object inside <natsu_proposal>...</natsu_proposal>, with no Markdown in its fields: {"title":"Short title","summary":"How the work fits together","members":[{"name":"parser","role":"One line","brief":"...","harness":"exact harness ID","model":"exact model ID","files":["src/parse.ts"],"watches":[],"wake":true}]}"#
    };
    let mut parts = vec![
        format!("{PLANNING_OPENING} Investigate what you need, but do not edit files, start agents or call the Natsu control CLI: Natsu shows your plan to the user as a card and starts the swarm from it."),
        format!(
            "How a Swarm runs. Each member is a CLI agent with its own conversation and, {}. Members talk on a shared board: a member's final reply each turn is its post, and @name delivers it. A post that reaches a member wakes it for a turn, unless it mentions nobody. A member that watches another receives all of its posts. You lead: you read the board, post, add or retire members{}. Natsu enforces only boundaries: each file has one owner, at most {} members run at once, and the swarm has {} turns, yours included. The user can change these limits on the card.",
            if shared {
                format!("when it writes, edits {cwd_json} directly: it is not a Git repository with a commit, so there are no separate checkouts and members' writes land as they make them")
            } else {
                format!("when it writes, its own checkout of {cwd_json}")
            },
            if shared { "" } else { ", and merge members' checkouts into yours" },
            proposal.limits.active,
            proposal.limits.turns
        ),
        r#"Decide the members: how many, what each owns, who watches whom, and which CLI and model each runs. "name" is a short lowercase handle. "files" is the member's write scope relative to the checkout root ("." for everything, [] for a read-only member). "brief" is the member's first post from you and all it starts with. "wake": false holds a member until a post reaches it, for example one that watches others."#.to_owned(),
        schema.to_owned(),
        format!("<available_models>\n{}\n</available_models>", choices_json(&proposal.choices)),
    ];
    if let Some(block) = block {
        parts.push(block);
    }
    parts.push(format!("<user_request>\n{request}\n</user_request>"));
    parts.join("\n\n")
}

static TAGGED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"<natsu_proposal>\s*([\s\S]*?)\s*</natsu_proposal>")
        .expect("valid proposal pattern")
});
static FENCED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"```(?:json)?\s*([\s\S]*?)```").expect("valid fence pattern"));

/// The card after the planning turn: `ready` with validated members, or
/// `invalid` keeping the response for a repair turn.
pub fn complete_swarm_proposal(
    draft: &SwarmProposal,
    response: &str,
    error: Option<&str>,
) -> SwarmProposal {
    let parsed = (|| -> Result<(String, String, Vec<SwarmPlanMember>), String> {
        if let Some(error) = error {
            return Err(error.to_owned());
        }
        let body = TAGGED
            .captures(response)
            .or_else(|| FENCED.captures(response))
            .and_then(|found| found.get(1))
            .map_or(response, |found| found.as_str());
        let input: Value = serde_json::from_str(body.trim()).map_err(|error| error.to_string())?;
        if !input.is_object() {
            return Err("Expected a JSON object".into());
        }
        Ok((
            text(&input["title"], "a title", 160)?,
            text(&input["summary"], "a summary", 2000)?,
            validate_swarm_members(&input["members"], &draft.choices, Some(draft.checkout()))?,
        ))
    })();
    let mut next = draft.clone();
    match parsed {
        Ok((title, summary, members)) => {
            next.title = title;
            next.summary = summary;
            next.members = members;
            next.status = ProposalStatus::Ready;
            next.error = None;
            next.response = None;
        }
        Err(reason) => {
            next.status = ProposalStatus::Invalid;
            next.response = Some(js::suffix(response, 200_000).to_owned());
            next.error = Some(match error {
                Some(error) => error.to_owned(),
                None => format!("Could not prepare the Swarm card: {reason}"),
            });
        }
    }
    next
}

/// The turn that corrects an invalid plan without inspecting the project again.
pub fn swarm_repair_prompt(proposal: &SwarmProposal) -> String {
    [
        swarm_planning_prompt(&proposal.request, proposal),
        "Correct the previous plan using the validation error below. Reuse your investigation; do not inspect the project again. Return only the corrected <natsu_proposal> JSON.".to_owned(),
        format!(
            "Validation error: {}",
            proposal.error.as_deref().unwrap_or("The previous plan was invalid")
        ),
        format!(
            "<previous_response>\n{}\n</previous_response>",
            proposal.response.as_deref().map(|text| js::suffix(text, 60_000)).unwrap_or("")
        ),
    ]
    .join("\n\n")
}

/// The card as Markdown (copy, transcript export).
pub fn swarm_proposal_markdown(proposal: &SwarmProposal) -> String {
    let mut parts = vec![format!("# {}", proposal.title), proposal.summary.clone()];
    parts.extend(proposal.members.iter().map(|entry| {
        format!(
            "## {}: {}\n{} · {}\n{}\nFiles: {}{}",
            entry.name,
            entry.role,
            entry.harness,
            entry.model,
            entry.brief,
            if entry.files.is_empty() {
                "read-only".to_owned()
            } else {
                entry.files.join(", ")
            },
            if entry.watches.is_empty() {
                String::new()
            } else {
                format!("\nWatches: {}", entry.watches.join(", "))
            }
        )
    }));
    parts.join("\n\n")
}

/// A reload never turns a half-generated card into an executable plan.
pub fn restore_swarm_proposal(mut value: SwarmProposal) -> SwarmProposal {
    match value.status {
        ProposalStatus::Planning => {
            value.status = ProposalStatus::Invalid;
            value.error = Some("Planning was interrupted. Plan the swarm again.".into());
        }
        ProposalStatus::Starting => value.status = ProposalStatus::Ready,
        _ => {}
    }
    value
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
