import type { HarnessId, RuntimeMode } from "../../sessions/model/session";
import {
  projectRelativeScope,
  type OrchestrationChoice,
} from "../../orchestration/model/orchestrationPlan";
import { scopesOverlap } from "../../orchestration/model/orchestration";
import { MAX_MEMBERS, validHandle } from "./core";
import {
  SWARM_SPECIALTY_KINDS,
  SWARM_WORK_KINDS,
  type SwarmPreferenceSnapshot,
  type SwarmSpecialtyKind,
  type SwarmWorkKind,
} from "./preferences";
import type { SwarmIsolation, SwarmLimits } from "./types";

/** One member as the lead planned it and the user may edit it. */
export type SwarmPlanMember = {
  name: string;
  role: string;
  /** The member's first post from the lead: everything it starts with. */
  brief: string;
  harness: HarnessId;
  model: string;
  modelSettings?: Record<string, string>;
  files: string[];
  watches: string[];
  /** Start at once; otherwise it waits until a post reaches it. */
  wake: boolean;
};

/**
 * The plan card. Execution needs the user's confirmation of this card, unless
 * the lead's permission mode already lets agents act without asking.
 */
export type SwarmProposal = {
  version: 1;
  kind: "swarm";
  leadId: string;
  cwd: string;
  /** The checkout inspected while planning; merged work lands here. */
  checkoutCwd?: string;
  request: string;
  author: OrchestrationChoice;
  choices: OrchestrationChoice[];
  limits: SwarmLimits;
  status: "planning" | "ready" | "invalid" | "starting" | "approved";
  title: string;
  summary: string;
  members: SwarmPlanMember[];
  error?: string;
  /** Detected before planning; the swarm detects it again when it starts. */
  isolation?: SwarmIsolation;
  /** Snapshot of user model preferences resolved when planning started. */
  preferences?: SwarmPreferenceSnapshot;
  /** Kept on an invalid card so a retry repairs the response directly. */
  response?: string;
  /** Started without confirmation, under the lead's permission mode at the time. */
  autoStarted?: RuntimeMode;
};

export const ACTIVE_CHOICES = [1, 2, 3, 4] as const;
export const TURN_CHOICES = [20, 40, 80, 160] as const;
export const DEFAULT_LIMITS: SwarmLimits = { active: 3, turns: 40 };

/**
 * Whether a ready plan starts without the user's confirmation. Members inherit
 * the lead's permission mode, so Auto and Full access have already said "act
 * without asking"; the boundaries (scopes, lead-only merge, limits) hold
 * either way. In a shared folder writes land without a merge to review, so
 * there only Full access, which allows edits outright, skips the card.
 */
export function startsWithoutConfirmation(
  mode: RuntimeMode | undefined,
  isolation: SwarmIsolation | undefined,
): boolean {
  if (mode === "full-access") return true;
  return mode === "auto" && isolation !== "shared";
}

export function validateLimits(value: unknown): SwarmLimits {
  const input = (value ?? {}) as Partial<SwarmLimits>;
  if (!ACTIVE_CHOICES.includes(input.active as 1))
    throw new Error("Choose 1 to 4 members running at once");
  if (!Number.isInteger(input.turns) || input.turns! < 4 || input.turns! > 400)
    throw new Error("Choose a turn budget between 4 and 400");
  return { active: input.active!, turns: input.turns! };
}

function text(value: unknown, label: string, max: number): string {
  if (typeof value !== "string" || !value.trim() || value.length > max)
    throw new Error(`Provide ${label} (up to ${max} characters)`);
  return value.trim();
}

function list(value: unknown, label: string, max = 64): string[] {
  if (value == null) return [];
  if (!Array.isArray(value) || value.length > max)
    throw new Error(`Invalid ${label}`);
  return [
    ...new Set(
      value.filter((item) => item !== "").map((item) => text(item, label, 512)),
    ),
  ];
}

export function validateModelSettings(
  value: unknown,
): Record<string, string> | undefined {
  if (value == null) return undefined;
  if (typeof value !== "object" || Array.isArray(value))
    throw new Error("Invalid model settings");
  const entries = Object.entries(value);
  if (entries.length > 32) throw new Error("Invalid model settings");
  if (!entries.length) return undefined;
  return Object.fromEntries(
    entries.map(([key, entry]) => [
      text(key, "a model setting", 128),
      text(entry, "a model setting value", 256),
    ]),
  );
}

/** Validate members before anything can run. Scopes must not overlap. */
export function validateSwarmMembers(
  value: unknown,
  choices: OrchestrationChoice[],
  cwd?: string,
): SwarmPlanMember[] {
  if (!Array.isArray(value) || !value.length || value.length > MAX_MEMBERS)
    throw new Error(`Plan 1 to ${MAX_MEMBERS} members`);
  const members = value.map((raw, index) => {
    if (!raw || typeof raw !== "object" || Array.isArray(raw))
      throw new Error("Each member must be an object");
    const input = raw as Record<string, unknown>;
    const name = text(input.name, `a name for member ${index + 1}`, 32).toLowerCase();
    if (!validHandle(name))
      throw new Error(
        `Member name "${name}" must be a lowercase handle (letters, digits, - and _), not lead, user or all`,
      );
    const model = text(input.model, `a model for ${name}`, 256);
    const harnesses = [
      ...new Set(
        choices.filter((choice) => choice.model === model).map((choice) => choice.harness),
      ),
    ];
    const harness = (
      input.harness == null || input.harness === ""
        ? harnesses.length === 1
          ? harnesses[0]
          : undefined
        : input.harness
    ) as HarnessId | undefined;
    if (
      !harness ||
      !choices.some((choice) => choice.harness === harness && choice.model === model)
    )
      throw new Error(
        `${name} uses ${harness ?? "an unknown harness"} / ${model}, which is not in the available catalog`,
      );
    const modelSettings = validateModelSettings(input.modelSettings);
    const watches = list(input.watches, `watches for ${name}`, MAX_MEMBERS).map(
      (entry) => entry.toLowerCase(),
    );
    return {
      name,
      role: text(input.role, `a role for ${name}`, 160),
      brief: text(input.brief, `a brief for ${name}`, 30_000),
      harness,
      model,
      ...(modelSettings ? { modelSettings } : {}),
      files: list(input.files, `files for ${name}`).map((path) =>
        projectRelativeScope(path, cwd, name),
      ),
      watches,
      wake: typeof input.wake === "boolean" ? input.wake : !watches.length,
    };
  });
  const names = new Set(members.map((entry) => entry.name));
  if (names.size !== members.length) throw new Error("Member names must be unique");
  for (const entry of members)
    for (const watched of entry.watches)
      if (!names.has(watched) || watched === entry.name)
        throw new Error(`${entry.name} watches "${watched}", which is not another member`);
  members.forEach((entry, index) => {
    const other = members
      .slice(index + 1)
      .find((next) => entry.files.length && next.files.length && scopesOverlap(entry.files, next.files));
    if (other)
      throw new Error(
        `${entry.name} and ${other.name} would both write ${other.files.find((path) => scopesOverlap([path], entry.files))}. Each file has one owner.`,
      );
  });
  if (!members.some((entry) => entry.wake))
    throw new Error("At least one member must start at once");
  return members;
}

const KIND_PROMPT_LABEL: Record<SwarmWorkKind, string> = {
  decide: "decision (planning, design, review, judging results)",
  investigate: "investigation (read-only research: reading code, docs and logs)",
  execute: "execution (default for members that write files)",
};

const SPECIALTY_PROMPT_LABEL: Record<SwarmSpecialtyKind, string> = {
  frontend: "frontend coding (UI, components, styling, client interactions)",
  backend: "backend coding (business logic, APIs, data, systems code)",
  text: "text work (documentation, copy, translation, prose and summaries)",
};

function preferencePayload(entry: {
  harness: HarnessId;
  model: string;
  modelSettings?: Record<string, string>;
}): { json: string; hasSettings: boolean } {
  const settingsEntries = entry.modelSettings
    ? Object.entries(entry.modelSettings)
    : [];
  const payload: Record<string, unknown> = {
    harness: entry.harness,
    model: entry.model,
  };
  if (settingsEntries.length > 0) {
    payload.modelSettings = entry.modelSettings;
    return { json: JSON.stringify(payload), hasSettings: true };
  }
  return { json: JSON.stringify(payload), hasSettings: false };
}

function preferencePromptBlock(
  preferences: SwarmPreferenceSnapshot | undefined,
): { block?: string; hasModelSettings: boolean } {
  if (!preferences) return { hasModelSettings: false };
  const roleLines: string[] = [];
  const specialtyLines: string[] = [];
  let hasModelSettings = false;

  for (const kind of SWARM_WORK_KINDS) {
    const entry = preferences.kinds[kind];
    if (!entry) continue;
    const { json, hasSettings } = preferencePayload(entry);
    if (hasSettings) hasModelSettings = true;
    roleLines.push(`- ${KIND_PROMPT_LABEL[kind]}: ${json}`);
  }
  for (const specialty of SWARM_SPECIALTY_KINDS) {
    const entry = preferences.specialties?.[specialty];
    if (!entry) continue;
    const { json, hasSettings } = preferencePayload(entry);
    if (hasSettings) hasModelSettings = true;
    specialtyLines.push(`- ${SPECIALTY_PROMPT_LABEL[specialty]}: ${json}`);
  }

  if (roleLines.length === 0 && specialtyLines.length === 0) {
    return { hasModelSettings: false };
  }
  const sections: string[] = [];
  if (roleLines.length > 0) {
    sections.push(...roleLines);
  }
  if (specialtyLines.length > 0) {
    sections.push(
      "By specialty (takes precedence over execution when a member's work matches):",
      ...specialtyLines,
    );
  }
  return {
    hasModelSettings,
    block: [
      "<user_model_preferences>",
      "The user prefers these models by kind of work. They are preferences, not rules: use them for members whose work fits a kind or specialty, and choose otherwise when the work calls for it, for example a reviewer on a different model from the author it checks. Kinds or specialties not listed are yours to choose from the available models.",
      ...sections,
      "</user_model_preferences>",
    ].join("\n"),
  };
}

export function swarmPlanningPrompt(
  request: string,
  proposal: Pick<
    SwarmProposal,
    "choices" | "limits" | "checkoutCwd" | "cwd" | "isolation" | "preferences"
  >,
): string {
  const cwd = proposal.checkoutCwd ?? proposal.cwd;
  const { block: prefBlock, hasModelSettings } = preferencePromptBlock(
    proposal.preferences,
  );
  const schemaLine = hasModelSettings
    ? 'Return one JSON object inside <natsu_proposal>...</natsu_proposal>, with no Markdown in its fields: {"title":"Short title","summary":"How the work fits together","members":[{"name":"parser","role":"One line","brief":"...","harness":"exact harness ID","model":"exact model ID","modelSettings":{"id":"value"},"files":["src/parse.ts"],"watches":[],"wake":true}]}. "modelSettings" is optional; copy it from a preference when you use that model.'
    : 'Return one JSON object inside <natsu_proposal>...</natsu_proposal>, with no Markdown in its fields: {"title":"Short title","summary":"How the work fits together","members":[{"name":"parser","role":"One line","brief":"...","harness":"exact harness ID","model":"exact model ID","files":["src/parse.ts"],"watches":[],"wake":true}]}';
  return [
    "Plan a Natsu Swarm for the request below. Investigate what you need, but do not edit files, start agents or call the Natsu control CLI: Natsu shows your plan to the user as a card and starts the swarm from it.",
    `How a Swarm runs. Each member is a CLI agent with its own conversation and, ${proposal.isolation === "shared" ? `when it writes, edits ${JSON.stringify(cwd)} directly: it is not a Git repository with a commit, so there are no separate checkouts and members' writes land as they make them` : `when it writes, its own checkout of ${JSON.stringify(cwd)}`}. Members talk on a shared board: a member's final reply each turn is its post, and @name delivers it. A post that reaches a member wakes it for a turn, unless it mentions nobody. A member that watches another receives all of its posts. You lead: you read the board, post, add or retire members${proposal.isolation === "shared" ? "" : ", and merge members' checkouts into yours"}. Natsu enforces only boundaries: each file has one owner, at most ${proposal.limits.active} members run at once, and the swarm has ${proposal.limits.turns} turns, yours included. The user can change these limits on the card.`,
    `Decide the members: how many, what each owns, who watches whom, and which CLI and model each runs. "name" is a short lowercase handle. "files" is the member's write scope relative to the checkout root ("." for everything, [] for a read-only member). "brief" is the member's first post from you and all it starts with. "wake": false holds a member until a post reaches it, for example one that watches others.`,
    schemaLine,
    `<available_models>\n${JSON.stringify(proposal.choices)}\n</available_models>`,
    ...(prefBlock ? [prefBlock] : []),
    `<user_request>\n${request}\n</user_request>`,
  ].join("\n\n");
}

export function completeSwarmProposal(
  draft: SwarmProposal,
  response: string,
  error?: string,
): SwarmProposal {
  try {
    if (error) throw new Error(error);
    const tagged = response.match(/<natsu_proposal>\s*([\s\S]*?)\s*<\/natsu_proposal>/);
    const fenced = response.match(/```(?:json)?\s*([\s\S]*?)```/);
    const input = JSON.parse((tagged?.[1] ?? fenced?.[1] ?? response).trim());
    if (!input || typeof input !== "object" || Array.isArray(input))
      throw new Error("Expected a JSON object");
    return {
      ...draft,
      title: text(input.title, "a title", 160),
      summary: text(input.summary, "a summary", 2000),
      members: validateSwarmMembers(input.members, draft.choices, draft.checkoutCwd ?? draft.cwd),
      status: "ready",
      error: undefined,
      response: undefined,
    };
  } catch (reason) {
    return {
      ...draft,
      status: "invalid",
      response: response.slice(-200_000),
      error:
        error ??
        `Could not prepare the Swarm card: ${reason instanceof Error ? reason.message : String(reason)}`,
    };
  }
}

export function swarmRepairPrompt(proposal: SwarmProposal): string {
  return [
    swarmPlanningPrompt(proposal.request, proposal),
    "Correct the previous plan using the validation error below. Reuse your investigation; do not inspect the project again. Return only the corrected <natsu_proposal> JSON.",
    `Validation error: ${proposal.error ?? "The previous plan was invalid"}`,
    `<previous_response>\n${proposal.response?.slice(-60_000) ?? ""}\n</previous_response>`,
  ].join("\n\n");
}

export function swarmProposalMarkdown(proposal: SwarmProposal): string {
  return [
    `# ${proposal.title}`,
    proposal.summary,
    ...proposal.members.map(
      (entry) =>
        `## ${entry.name}: ${entry.role}\n${entry.harness} · ${entry.model}\n${entry.brief}\nFiles: ${entry.files.join(", ") || "read-only"}${entry.watches.length ? `\nWatches: ${entry.watches.join(", ")}` : ""}`,
    ),
  ].join("\n\n");
}

/** A reload never turns a half-generated card into an executable plan. */
export function restoreSwarmProposal(value: SwarmProposal): SwarmProposal {
  if (value.status === "planning")
    return { ...value, status: "invalid", error: "Planning was interrupted. Plan the swarm again." };
  if (value.status === "starting") return { ...value, status: "ready" };
  return value;
}
