//! Composer settings and approval decisions shared by the native view and transports.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccessMode {
    ReadOnly,
    #[default]
    Supervised,
    AutoAcceptEdits,
    Auto,
    FullAccess,
}
impl AccessMode {
    pub fn id(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::Supervised => "supervised",
            Self::AutoAcceptEdits => "auto-accept-edits",
            Self::Auto => "auto",
            Self::FullAccess => "full-access",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "Read-only",
            Self::Supervised => "Supervised",
            Self::AutoAcceptEdits => "Auto-accept edits",
            Self::Auto => "Auto",
            Self::FullAccess => "Full access",
        }
    }
    pub fn from_id(id: &str) -> Self {
        match id {
            "read-only" => Self::ReadOnly,
            "auto-accept-edits" => Self::AutoAcceptEdits,
            "auto" => Self::Auto,
            "full-access" => Self::FullAccess,
            _ => Self::Supervised,
        }
    }
    /// codexProtocol.ts::runtimeModeToCodexConfig.
    pub fn codex(self) -> (Value, &'static str, Value, &'static str) {
        match self {
            Self::ReadOnly => (
                json!("never"),
                "read-only",
                json!({"type":"readOnly"}),
                "user",
            ),
            Self::Supervised => (
                json!("untrusted"),
                "read-only",
                json!({"type":"readOnly"}),
                "user",
            ),
            Self::AutoAcceptEdits => (
                json!("on-request"),
                "workspace-write",
                json!({"type":"workspaceWrite"}),
                "user",
            ),
            Self::Auto => (
                json!("on-request"),
                "workspace-write",
                json!({"type":"workspaceWrite"}),
                "auto_review",
            ),
            Self::FullAccess => (
                json!("on-request"),
                "danger-full-access",
                json!({"type":"dangerFullAccess"}),
                "user",
            ),
        }
    }
    pub fn claude(self) -> &'static str {
        match self {
            Self::ReadOnly => "plan",
            Self::Supervised => "default",
            Self::AutoAcceptEdits => "acceptEdits",
            Self::Auto => "auto",
            Self::FullAccess => "bypassPermissions",
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Native remote control invocation, never saved as provider configuration.
    #[serde(skip)]
    pub remote_action: Option<serde_json::Value>,
    pub account: crate::accounts::Profile,
    pub usage_limit: Option<crate::usage::Limit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage_grant: Option<crate::usage::ResumeGrant>,
    #[serde(skip)]
    pub automatic_resume: Option<crate::usage::Limit>,
    /// Isolated background text jobs; never persisted as conversation settings.
    #[serde(skip)]
    pub text_only: bool,
    /// How long such a job may take, when not the default.
    #[serde(skip)]
    pub text_limit: Option<std::time::Duration>,
    /// Transport-only context (for example selected MCP servers). The raw user
    /// message remains the transcript and queue label.
    #[serde(skip)]
    pub prepared_prompt: Option<String>,
    /// Exact directive submitted by the local composer. Never inferred from
    /// provider messages, prepared prompts, history, automation or delegation.
    #[serde(skip)]
    pub workspace_directive: Option<String>,
    /// Immutable identity captured for this newly submitted turn.
    #[serde(skip)]
    pub turn_model: Option<TurnInfo>,
    #[serde(skip)]
    pub disable_claude_hooks: bool,
    #[serde(skip)]
    pub environment: std::collections::HashMap<String, String>,
    #[serde(skip)]
    pub mono: Option<MonoContext>,
    #[serde(skip)]
    pub mono_message_id: Option<String>,
    #[serde(skip)]
    pub mono_sent_at: Option<u64>,
    #[serde(skip)]
    pub internal_message: bool,
    #[serde(skip)]
    pub attachments: Vec<std::path::PathBuf>,
    pub revision: u64,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub access: AccessMode,
    pub fast: bool,
    pub service_tier: Option<String>,
    pub thinking: Option<bool>,
    /// Provider-advertised controls beyond the common effort/speed switches.
    pub model_settings: std::collections::HashMap<String, String>,
    pub plan: bool,
    pub operator: bool,
    /// A submitted /operator grants this thread access independently of its next draft.
    pub operator_enabled: bool,
    pub orchestrator: bool,
    pub new_worktree: bool,
    pub worktree_base: Option<String>,
    pub worktree_cwd: Option<String>,
    pub worktree_removed: bool,
    pub handoff: Option<Handoff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_origin: Option<ForkOrigin>,
    pub pending_provider_switch: Option<ProviderSwitch>,
    pub turns: std::collections::HashMap<usize, TurnInfo>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ForkMode {
    Native,
    Pending,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForkOrigin {
    pub parent_id: i64,
    pub row_end: usize,
    pub mode: ForkMode,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchReason {
    QuotaExhausted,
    ProviderError,
    #[default]
    ManualSwitch,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderSwitch {
    pub from: String,
    /// The outgoing model's display name, for the transfer status.
    pub model_label: String,
    pub cwd: String,
    pub model: Option<String>,
    pub model_settings: std::collections::HashMap<String, String>,
    pub effort: Option<String>,
    pub fast: bool,
    pub service_tier: Option<String>,
    pub thinking: Option<bool>,
    pub reason: SwitchReason,
    pub account: crate::accounts::Profile,
    pub provider_id: Option<String>,
}
#[derive(Clone, Debug)]
pub struct MonoContext {
    pub mono: crate::mono::Mono,
    pub root: std::path::PathBuf,
    pub executable: std::path::PathBuf,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StopReason {
    Composer,
    Escape,
    Resources,
    Phone,
    Agent,
    HabitTimeout,
    Account,
    ProviderSwitch,
    ChatRemoved,
    Orchestration,
    Swarm,
    #[serde(other)]
    Unknown,
}
impl StopReason {
    pub fn id(self) -> &'static str {
        match self {
            Self::Composer => "composer",
            Self::Escape => "escape",
            Self::Resources => "resources",
            Self::Phone => "phone",
            Self::Agent => "agent",
            Self::HabitTimeout => "habit-timeout",
            Self::Account => "account",
            Self::ProviderSwitch => "provider-switch",
            Self::ChatRemoved => "chat-removed",
            Self::Orchestration => "orchestration",
            Self::Swarm => "swarm",
            Self::Unknown => "unknown",
        }
    }
    pub fn report_phrase(self) -> &'static str {
        match self {
            Self::Composer | Self::Escape => "it was stopped by the user",
            Self::Resources => "it was stopped from the resource panel",
            Self::Phone => "it was stopped from a paired phone",
            Self::Agent => "it was stopped by another agent",
            Self::HabitTimeout => "it was stopped by a habit timeout",
            Self::Account => "it was stopped because the provider account became unavailable",
            Self::ProviderSwitch => "it was stopped for a provider switch",
            Self::ChatRemoved => "it was stopped because the chat was archived or removed",
            Self::Orchestration => "it was stopped by orchestration",
            Self::Swarm => "it was stopped by swarm",
            Self::Unknown => "it was stopped",
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailoverTier {
    #[default]
    Account,
    Model,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FailoverInfo {
    pub tier: FailoverTier,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_account: Option<String>,
    pub reason: SwitchReason,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TurnInfo {
    /// Execution directory at dispatch. Independent of later session/worktree changes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution_cwd: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checkouts: Vec<crate::git::inventory::Visit>,
    /// An accepted steer belongs to the provider run that opened this receipt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joined_turn: Option<usize>,
    pub provider_turn_id: Option<String>,
    /// The recording of this turn's file changes in `checkpoint::Store`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint_turn_id: Option<String>,
    /// Opaque identity of a settled project reply. Stable across window paging.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub provider: String,
    pub model: String,
    /// The id picked for the turn, which can be an alias such as `opus`.
    pub model_id: Option<String>,
    /// The concrete model the CLI reported running for an alias.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    /// Display label of the provider account that executed this turn, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    /// Recorded when this turn was served via automatic two-tier failover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failover: Option<FailoverInfo>,
    pub duration_ms: u64,
    /// Distinguishes a measured zero from a legacy turn without timing.
    pub duration_known: bool,
    pub started_at: Option<u64>,
    pub completed_at: Option<u64>,
    pub metrics: Option<TurnMetrics>,
    /// What its subagents used, by model. `metrics` leaves them out.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subagents: Vec<SubagentUsage>,
    /// The user or a Mono stopped this turn. Native stops leave no transcript
    /// row, so completion reports read this after a reload or restart.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    /// What requested the stop, when recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
}
impl TurnInfo {
    pub fn has_duration(&self) -> bool {
        self.duration_known || self.duration_ms > 0
    }
    /// Record the model the CLI says it runs. Claude names the concrete model
    /// behind a picked alias, so both are kept; the others report the id in
    /// the terms it was picked by.
    pub fn report_model(&mut self, id: &str) {
        if self.provider == "claude" && self.model_id.is_some() {
            // `claude-opus-5-5[1m]` is the same model with a larger window.
            let id = id.split('[').next().unwrap_or(id);
            self.resolved_model = Some(id.into());
        } else {
            self.model_id = Some(id.into());
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Handoff {
    pub from: String,
    pub brief: String,
    #[serde(default)]
    pub reason: SwitchReason,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
    /// The user closed the card: the next agent gets their message and nothing
    /// about the earlier work, not even the history a new session is otherwise
    /// given.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dismissed: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TurnMetrics {
    #[serde(alias = "inputTokens")]
    pub input_tokens: u64,
    #[serde(alias = "outputTokens")]
    pub output_tokens: u64,
    #[serde(alias = "cacheReadTokens")]
    pub cache_read_tokens: u64,
    #[serde(alias = "cacheWriteTokens")]
    pub cache_write_tokens: u64,
    #[serde(alias = "cacheHitPercent")]
    pub cache_hit_percent: Option<f64>,
    /// From sending the prompt to the model's first output, thinking included.
    #[serde(alias = "firstTokenMs", skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    /// The output tokens whose writing could be timed, which can be fewer than
    /// `output_tokens`, and how long the model took to write them.
    #[serde(alias = "timedOutputTokens", skip_serializing_if = "is_zero")]
    pub timed_output_tokens: u64,
    #[serde(alias = "timedOutputMs", skip_serializing_if = "is_zero")]
    pub timed_output_ms: u64,
}
fn is_zero(value: &u64) -> bool {
    *value == 0
}
impl TurnMetrics {
    /// Output that took less time than this came in one piece, so the time
    /// does not show how fast the model wrote it.
    pub const SHORTEST_TIMED_MS: u64 = 250;
    pub fn reported(self) -> bool {
        self.input_tokens > 0
            || self.output_tokens > 0
            || self.cache_read_tokens > 0
            || self.cache_write_tokens > 0
            || self.cache_hit_percent.is_some()
    }
    /// Output tokens per second while the model wrote, without the wait for
    /// the first token, tools, commands or approvals.
    pub fn output_speed(self) -> Option<f64> {
        (self.timed_output_tokens > 0 && self.timed_output_ms > 0)
            .then_some(self.timed_output_tokens as f64 * 1000. / self.timed_output_ms as f64)
    }
}
/// What one model used in a turn's subagents.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubagentUsage {
    /// `None` for the model of the turn itself.
    pub model: Option<String>,
    pub metrics: TurnMetrics,
}
impl SubagentUsage {
    /// Add `used` to the entry of its model.
    pub fn add(list: &mut Vec<Self>, model: Option<&str>, used: TurnMetrics) {
        let at = list
            .iter()
            .position(|entry| entry.model.as_deref() == model)
            .unwrap_or_else(|| {
                list.push(Self {
                    model: model.map(str::to_owned),
                    ..Default::default()
                });
                list.len() - 1
            });
        let metrics = &mut list[at].metrics;
        metrics.input_tokens += used.input_tokens;
        metrics.output_tokens += used.output_tokens;
        metrics.cache_read_tokens += used.cache_read_tokens;
        metrics.cache_write_tokens += used.cache_write_tokens;
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Approval {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub can_remember: bool,
    /// All the agent asks to do, from the provider's own request: `detail` may
    /// be shortened or a label. None when the provider did not say, and then
    /// only someone at the desktop may allow it.
    pub request: Option<String>,
    /// Whether the provider takes an answer for this one request only.
    pub allow_once: bool,
}
#[derive(Clone, Debug)]
pub enum Decision {
    Steer(crate::follow_up::Message),
    Allow,
    Session,
    Deny,
    Answer(Vec<Vec<String>>),
    KeepOpen,
    /// Not an answer: a line for the chat, such as which phone decided.
    Note(String),
    /// Stop a single background task by its provider task_id without interrupting the turn.
    StopTask(String),
}
impl Decision {
    /// The chat line a [`Decision::Note`] becomes.
    pub(crate) fn note(text: String) -> crate::provider::Event {
        crate::provider::Event::Interjection {
            text,
            custom_type: "custom".into(),
            severity: None,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct QuestionOption {
    pub id: String,
    pub label: String,
    pub description: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct QuestionItem {
    pub id: String,
    pub prompt: String,
    pub multiple: bool,
    pub allow_custom: bool,
    pub options: Vec<QuestionOption>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub id: String,
    pub title: String,
    pub items: Vec<QuestionItem>,
    pub auto_resolve_at: Option<u64>,
}
pub struct Control {
    pub id: String,
    pub decision: Decision,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reported_claude_model_keeps_the_picked_alias() {
        let turn = |provider: &str, id: Option<&str>| TurnInfo {
            provider: provider.into(),
            model_id: id.map(str::to_owned),
            ..Default::default()
        };
        let mut claude = turn("claude", Some("opus"));
        claude.report_model("claude-opus-5-5[1m]");
        assert_eq!(claude.model_id.as_deref(), Some("opus"));
        assert_eq!(claude.resolved_model.as_deref(), Some("claude-opus-5-5"));
        // With no pick there is no alias to keep.
        for provider in ["claude", "codex"] {
            let mut default = turn(provider, None);
            default.report_model("model-a");
            assert_eq!(default.model_id.as_deref(), Some("model-a"));
            assert_eq!(default.resolved_model, None);
        }
    }
}
