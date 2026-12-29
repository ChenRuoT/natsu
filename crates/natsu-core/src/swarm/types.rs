//! The Swarm state, as the desktop's `src/features/swarm/model/types.ts`
//! stores it in `swarm_runs.state`: camelCase, `version: 1`, optional fields
//! omitted when unset. Each app reads and saves the other's runs, so fields
//! this build does not know are kept in `extra` and written back unchanged.
//!
//! A Swarm is CLI agents working toward one goal and talking on a shared
//! board. The state records the boundaries Natsu enforces (write scopes,
//! checkouts, limits) and the conversation; how the work is divided, who
//! talks to whom and when it is done are the agents' decisions.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub type ModelSettings = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SwarmStatus {
    #[default]
    Active,
    Paused,
    Finished,
    Stopped,
}

impl SwarmStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Finished => "finished",
            Self::Stopped => "stopped",
        }
    }
}

/// idle: between turns; a post that reaches it starts its next turn.
/// running / stopping: a turn is in flight / being stopped.
/// merging: the lead is bringing its checkout into the project.
/// stopped: Natsu or the lead stopped it; only the lead or the user wakes it.
/// retired: no longer part of the swarm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemberState {
    #[default]
    Idle,
    Running,
    Stopping,
    Merging,
    Stopped,
    Retired,
}

impl MemberState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Stopping => "stopping",
            Self::Merging => "merging",
            Self::Stopped => "stopped",
            Self::Retired => "retired",
        }
    }
}

/// Why a member is stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StopKind {
    Boundary,
    Failure,
    Interrupt,
    Lead,
}

impl StopKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Boundary => "boundary",
            Self::Failure => "failure",
            Self::Interrupt => "interrupt",
            Self::Lead => "lead",
        }
    }
}

/// How writers are kept apart. `Worktree`: each has its own Git worktree and
/// the lead merges it. `Shared`: the project is not a Git repository with a
/// commit, so writers edit the lead's folder directly, each in its own files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SwarmIsolation {
    Worktree,
    Shared,
}

impl SwarmIsolation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Worktree => "worktree",
            Self::Shared => "shared",
        }
    }
}

/// One message on the board. A member's final reply each turn is a post.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SwarmPost {
    pub n: u32,
    /// A member name, "lead" or "user".
    pub from: String,
    /// Member names, "lead" or "all"; empty means "on the board".
    pub to: Vec<String>,
    pub text: String,
    pub at: i64,
    /// Reaches its recipients at their next turn without waking them.
    #[serde(default, skip_serializing_if = "is_false")]
    pub quiet: bool,
}

/// The desktop's `OrchestrationWorkspace`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    /// Stable comparison identity; not a display path.
    pub id: String,
    /// Project identity used by recents, history and project-level settings.
    pub project_cwd: String,
    /// Concrete checkout in which this run may read and write.
    pub checkout_cwd: String,
    /// "main" or "worktree".
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

impl Workspace {
    /// The desktop's `workspaceIdentity(projectCwd, checkoutCwd, branch)`.
    pub fn identity(project_cwd: &str, checkout_cwd: &str, branch: Option<&str>) -> Self {
        use super::paths::path_key;
        let kind = if path_key(project_cwd) == path_key(checkout_cwd) {
            "main"
        } else {
            "worktree"
        };
        Self {
            id: format!("checkout:{}", path_key(checkout_cwd)),
            project_cwd: project_cwd.to_owned(),
            checkout_cwd: checkout_cwd.to_owned(),
            kind: kind.into(),
            branch: branch
                .filter(|branch| !branch.is_empty())
                .map(str::to_owned),
        }
    }
}

/// The turn in flight; `through` is the last post it was given.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberTurn {
    pub id: String,
    pub through: u32,
    pub started_at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmMember {
    /// Unique handle; the address on the board.
    pub name: String,
    pub session_id: String,
    /// One line describing what the member is for.
    pub role: String,
    pub harness: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_settings: Option<ModelSettings>,
    /// Write scope relative to the project; empty for a read-only member.
    #[serde(default)]
    pub files: Vec<String>,
    /// The scope resolved in the lead checkout (for exclusive ownership).
    #[serde(default)]
    pub scopes: Vec<String>,
    /// The scope resolved in the member's own checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_scopes: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scratch_dir: Option<String>,
    /// Members whose every post reaches this one.
    #[serde(default)]
    pub watches: Vec<String>,
    pub state: MemberState,
    /// Highest post number already delivered to this member.
    #[serde(default)]
    pub seen: u32,
    #[serde(default)]
    pub turns: u32,
    /// Its checkout; absent until its first turn and after a merge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<Workspace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<MemberTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<StopKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Delivered with its next turn, e.g. after an interruption.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<String>,
    /// Fields written by a newer build, kept as they are.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The boundaries the user approved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmLimits {
    /// Members that may run a turn at the same time (1-4).
    pub active: u32,
    /// Turns the swarm may spend in total, the lead's included (4-400).
    pub turns: u32,
}

impl Default for SwarmLimits {
    fn default() -> Self {
        super::plan::DEFAULT_LIMITS
    }
}

/// A harness/model pair members may run (`OrchestrationChoice`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub harness: String,
    pub model: String,
    pub name: String,
}

/// A lead control receipt, so a retried request never applies twice.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub signature: String,
    /// The desktop omits an `undefined` result.
    #[serde(default)]
    pub result: Value,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmRun {
    pub version: u8,
    /// The plan card's block ID; one run per approved plan.
    pub id: String,
    pub lead_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub goal: String,
    /// The lead's checkout: where merged work lands.
    #[serde(default)]
    pub workspace: Workspace,
    pub status: SwarmStatus,
    #[serde(default)]
    pub limits: SwarmLimits,
    /// Harness/model pairs members may run.
    #[serde(default)]
    pub choices: Vec<Choice>,
    /// User model preferences resolved when the swarm was planned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferences: Option<super::preferences::SwarmPreferenceSnapshot>,
    pub members: Vec<SwarmMember>,
    pub posts: Vec<SwarmPost>,
    /// Turns spent so far, the lead's included.
    #[serde(default)]
    pub turns: u32,
    /// Highest post number the lead has been shown.
    #[serde(default)]
    pub lead_seen: u32,
    /// Events already reported to the lead.
    #[serde(default)]
    pub announced: Vec<String>,
    #[serde(default)]
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    /// The Natsu executable the lead's control client runs.
    #[serde(default)]
    pub cli: String,
    /// Renewed whenever control is granted, so providers reconnect.
    #[serde(default)]
    pub epoch: String,
    /// The board, written in full for members to read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_file: Option<String>,
    /// Absent on swarms saved before it existed: those used worktrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation: Option<SwarmIsolation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Lead control receipts in the order they were recorded.
    #[serde(default, with = "receipts")]
    pub requests: Vec<(String, Receipt)>,
    /// Fields written by a newer build, kept as they are.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SwarmRun {
    /// Parse a saved run, refusing what the desktop's `parseRun` refuses.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let value: Value =
            serde_json::from_str(raw).map_err(|_| "Unsupported swarm history".to_owned())?;
        if value["version"] != 1
            || !value["id"].is_string()
            || !value["members"].is_array()
            || !value["posts"].is_array()
        {
            return Err("Unsupported swarm history".into());
        }
        // From the text, not `value`: receipts keep their recorded order.
        serde_json::from_str(raw).map_err(|error| format!("Unsupported swarm history: {error}"))
    }

    /// The JSON saved in `swarm_runs.state`.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a swarm run always serializes")
    }

    pub fn receipt(&self, request_id: &str) -> Option<&Receipt> {
        self.requests
            .iter()
            .find(|(id, _)| id == request_id)
            .map(|(_, receipt)| receipt)
    }
}

/// How a turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnStatus {
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnOutcome {
    pub status: TurnStatus,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl TurnOutcome {
    pub fn completed(text: impl Into<String>) -> Self {
        Self {
            status: TurnStatus::Completed,
            text: text.into(),
            error: None,
        }
    }
    pub fn failed(error: impl Into<String>) -> Self {
        Self {
            status: TurnStatus::Failed,
            text: String::new(),
            error: Some(error.into()),
        }
    }
    pub fn cancelled() -> Self {
        Self {
            status: TurnStatus::Cancelled,
            text: String::new(),
            error: None,
        }
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// `requests` is a JSON object whose key order is the order receipts were
/// recorded; the oldest are dropped first, so the order must survive a reload.
mod receipts {
    use super::Receipt;
    use serde::de::{MapAccess, Visitor};
    use serde::ser::SerializeMap;
    use serde::{Deserializer, Serializer};
    use std::fmt;

    pub fn serialize<S: Serializer>(
        value: &[(String, Receipt)],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(value.len()))?;
        for (key, receipt) in value {
            map.serialize_entry(key, receipt)?;
        }
        map.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<(String, Receipt)>, D::Error> {
        struct Ordered;
        impl<'de> Visitor<'de> for Ordered {
            type Value = Vec<(String, Receipt)>;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("an object of request receipts")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out: Vec<(String, Receipt)> = Vec::new();
                while let Some((key, receipt)) = map.next_entry::<String, Receipt>()? {
                    // A repeated key replaces the earlier entry, as JSON.parse does.
                    out.retain(|(existing, _)| existing != &key);
                    out.push((key, receipt));
                }
                Ok(out)
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(Vec::new())
            }
        }
        deserializer.deserialize_any(Ordered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ended_at_is_optional_and_skipped_when_none() {
        let legacy = r#"{"version":1,"id":"run-1","leadId":"lead-1","status":"finished","members":[],"posts":[],"startedAt":1000}"#;
        let run = SwarmRun::parse(legacy).unwrap();
        assert_eq!(run.ended_at, None);
        let serialized = run.to_json();
        assert!(!serialized.contains("endedAt"));

        let mut ended = run;
        ended.ended_at = Some(4600);
        let with_end = ended.to_json();
        assert!(with_end.contains(r#""endedAt":4600"#));
        let reparsed = SwarmRun::parse(&with_end).unwrap();
        assert_eq!(reparsed.ended_at, Some(4600));
    }
}
