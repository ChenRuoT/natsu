//! Natsu Swarm for the native app: CLI agents working toward one goal and
//! talking on a shared board. Ported from the desktop's
//! `src/features/swarm/model/` (see `docs/swarm.md`); runs are stored in the
//! same `swarm_runs.state` JSON, so the Tauri app and GPUI read each other's.
//!
//! - [`types`]: the stored state (`SwarmRun`, `SwarmMember`, `SwarmPost`).
//! - [`rules`]: delivery, wake rules, scheduling, prompts and the board file
//!   text (the desktop's `core.ts`).
//! - [`plan`]: the plan card, planning and repair prompts, validation.
//! - [`preferences`]: role and specialty model preferences.
//! - [`host`]: what the engine needs from the app, and the board file.
//! - [`engine`]: the state machine that runs a swarm through a host.
//! - [`paths`]: scope and checkout comparison shared with the desktop.
pub mod engine;
pub mod host;
mod js;
pub mod paths;
pub mod plan;
pub mod preferences;
pub mod rules;
pub mod types;

pub use engine::{
    submission_refusal, ActionResult, SwarmEngine, SwarmRefusal, SwarmRefusalKind, MAX_RECEIPTS,
    REOPEN_TURNS, SWARM_ACTIONS,
};
pub use host::{
    board_path, isolation, list_runs, resolve_scopes, resolve_write_path, save_run, write_board,
    PendingInput, PendingKind, Prepared, QuestionReply, SessionInfo, SwarmHost, SwarmStore,
};
pub use plan::{
    complete_swarm_proposal, is_swarm_planning_prompt, restore_swarm_proposal,
    starts_without_confirmation, swarm_planning_prompt, swarm_proposal_markdown,
    swarm_repair_prompt, validate_limits, validate_model_settings, validate_swarm_members,
    ProposalStatus, SwarmPlanMember, SwarmProposal, ACTIVE_CHOICES, DEFAULT_LIMITS, TURN_CHOICES,
};
pub use preferences::{
    resolve_swarm_preferences, ModelPreference, PreferenceChoice, SwarmModelPreferences,
    SwarmPreferenceSnapshot, SWARM_MODEL_PREFERENCES_KEY,
};
pub use rules::*;
pub use types::*;
