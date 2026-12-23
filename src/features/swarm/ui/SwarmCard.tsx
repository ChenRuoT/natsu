import { useContext, useEffect, useState, useSyncExternalStore } from "react";
import { useT } from "../../../shared/i18n/i18n";
import { HARNESS_TITLE, RUNTIME_MODE_LABEL, type Block } from "../../sessions/model/session";
import { HarnessIcon } from "../../sessions/ui/HarnessIcon";
import { findModel, modelEffortLabel } from "../../sessions/model/models";
import { AssignmentModel, InstructionsField } from "../../orchestration/ui/OrchestrationPreview";
import {
  Check,
  ChevronDown,
  ChevronRight,
  CircleDashed,
  Pause,
  Play,
  Swarm,
} from "../../../shared/ui/icons";
import { swarm } from "../model/engine";
import {
  ACTIVE_CHOICES,
  TURN_CHOICES,
  type SwarmPlanMember,
  type SwarmProposal,
} from "../model/plan";
import {
  SWARM_SPECIALTY_KINDS,
  SWARM_WORK_KINDS,
  type SwarmPreferenceKind,
  type SwarmPreferenceSnapshot,
} from "../model/preferences";
import type { SwarmRun } from "../model/types";
import { SwarmActions } from "./SwarmActions";
import { SwarmBoard } from "./SwarmBoard";

const STATUS: Record<SwarmRun["status"], string> = {
  active: "Running",
  paused: "Paused",
  finished: "Finished",
  stopped: "Stopped",
};

const secondary =
  "flex h-7 items-center gap-1.5 rounded-md px-2.5 text-[11px] text-content/50 hover:bg-content/8 hover:text-content disabled:opacity-35";
const primary =
  "flex h-7 items-center gap-1.5 rounded-md bg-content px-2.5 text-[11px] font-medium text-background-base hover:bg-content/80 disabled:opacity-40";
const field =
  "w-full rounded-md border border-content/12 bg-background-base/40 px-2 py-1.5 text-[12px] leading-5 text-content outline-none placeholder:text-content/35 focus:border-content/30";
const fieldLabel = "mb-1 block text-[11px] leading-tight text-content/45";

function Radios({
  label,
  values,
  value,
  onChange,
}: {
  label: string;
  values: readonly number[];
  value: number;
  onChange(value: number): void;
}) {
  return (
    <div
      role="radiogroup"
      aria-label={label}
      className="flex items-center gap-0.5 rounded-md bg-content/5 p-0.5"
    >
      {values.map((number) => (
        // biome-ignore lint/a11y/useSemanticElements: baseline: pre-existing violation before Biome adoption
        <button
          key={number}
          type="button"
          role="radio"
          aria-checked={value === number}
          onClick={() => onChange(number)}
          className={`grid h-5 min-w-5 place-items-center rounded-[5px] px-1 text-[11px] leading-none tabular-nums ${
            value === number
              ? "bg-selection-hover font-medium text-content"
              : "text-content/45 hover:bg-content/8 hover:text-content"
          }`}
        >
          {number}
        </button>
      ))}
    </div>
  );
}

/** One planned member: name, model, and on expansion the brief the lead wrote for it. */
function PlanMember({
  member,
  proposal,
  editable,
  onChange,
}: {
  member: SwarmPlanMember;
  proposal: SwarmProposal;
  editable: boolean;
  onChange(patch: Partial<SwarmPlanMember>): void;
}) {
  const [open, setOpen] = useState(false);
  const choice = proposal.choices.find(
    (entry) => entry.harness === member.harness && entry.model === member.model,
  );
  const model = findModel(member.model);
  const effort =
    model?.harness === member.harness ? modelEffortLabel(model, member.modelSettings) : undefined;
  return (
    <li>
      <div className="flex min-h-9 min-w-0 flex-wrap items-center gap-x-2 gap-y-1 px-3 py-1 hover:bg-content/5">
        <button
          type="button"
          aria-label={`Details for ${member.name}`}
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          className="flex min-w-0 flex-1 items-center gap-2 py-1 text-left text-content/65 hover:text-content"
        >
          {open ? (
            <ChevronDown className="size-3.5 shrink-0" />
          ) : (
            <ChevronRight className="size-3.5 shrink-0" />
          )}
          <span className="shrink-0 text-[12px] font-medium text-content/80">{member.name}</span>
          <span className="truncate text-[12px] text-content/50" title={member.role}>
            {member.role}
          </span>
          {!member.wake && (
            <span
              className="shrink-0 text-[11px] text-content/35"
              title="Starts when a post reaches it"
            >
              · waits
            </span>
          )}
        </button>
        <div className="max-w-[55%] min-w-0">
          {editable ? (
            <AssignmentModel
              task={{ ...member, title: member.name }}
              choices={proposal.choices}
              onChange={(next, modelSettings) =>
                onChange({ harness: next.harness, model: next.model, modelSettings })
              }
            />
          ) : (
            <span
              className="flex min-w-0 items-center gap-1.5 text-[11px] text-content/50"
              title={HARNESS_TITLE[member.harness]}
            >
              <HarnessIcon harness={member.harness} className="size-3 shrink-0" />
              <span className="truncate">
                {choice?.name ?? member.model}
                {effort ? ` · ${effort}` : ""}
              </span>
            </span>
          )}
        </div>
      </div>
      {open && (
        <div className="space-y-2.5 px-3 pb-3 pl-8 text-[11px] leading-4 text-content/45">
          {editable ? (
            <>
              <label className="block">
                <span className={fieldLabel}>Role</span>
                <input
                  aria-label={`Role for ${member.name}`}
                  className={field}
                  value={member.role}
                  onChange={(event) => onChange({ role: event.target.value })}
                />
              </label>
              {/** biome-ignore lint/a11y/noLabelWithoutControl: baseline: pre-existing violation before Biome adoption */}
              <label className="block">
                <span className={fieldLabel}>First post from the lead</span>
                <InstructionsField
                  label={`Brief for ${member.name}`}
                  value={member.brief}
                  className={field}
                  onChange={(brief) => onChange({ brief })}
                />
              </label>
            </>
          ) : (
            <p className="whitespace-pre-wrap text-[12px] leading-5 text-content/60">
              {member.brief}
            </p>
          )}
          <p>{member.files.length ? `Writes · ${member.files.join(", ")}` : "Read-only"}</p>
          {!!member.watches.length && <p>Watches · {member.watches.join(", ")}</p>}
        </div>
      )}
    </li>
  );
}

const PREF_KIND_KEY: Record<
  SwarmPreferenceKind,
  | "settings.swarmModels.decide"
  | "settings.swarmModels.investigate"
  | "settings.swarmModels.execute"
  | "swarm.card.specialty.frontend"
  | "swarm.card.specialty.backend"
  | "swarm.card.specialty.text"
> = {
  decide: "settings.swarmModels.decide",
  investigate: "settings.swarmModels.investigate",
  execute: "settings.swarmModels.execute",
  frontend: "swarm.card.specialty.frontend",
  backend: "swarm.card.specialty.backend",
  text: "swarm.card.specialty.text",
};

function PreferenceSummary({
  preferences,
  onOpenSettings,
}: {
  preferences: SwarmPreferenceSnapshot;
  onOpenSettings?: () => void;
}) {
  const t = useT();
  const entries = [
    ...SWARM_WORK_KINDS.flatMap((kind) => {
      const available = preferences.kinds[kind];
      if (available) {
        return [{ kind, label: available.name, unavailable: false }];
      }
      const missing = preferences.unavailable?.[kind];
      if (missing) {
        return [{ kind, label: missing.model, unavailable: true }];
      }
      return [];
    }),
    ...SWARM_SPECIALTY_KINDS.flatMap((specialty) => {
      const available = preferences.specialties?.[specialty];
      if (available) {
        return [{ kind: specialty, label: available.name, unavailable: false }];
      }
      const missing = preferences.unavailable?.[specialty];
      if (missing) {
        return [{ kind: specialty, label: missing.model, unavailable: true }];
      }
      return [];
    }),
  ];
  if (!entries.length) return null;
  return (
    <div
      data-swarm-preferences
      title={t("swarm.card.preferencesHint")}
      className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 border-t border-stroke px-3 py-1.5 text-[11px] leading-4 text-content/50"
    >
      <div className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-0.5">
        <span className="shrink-0 text-content/40">{t("swarm.card.preferences")}</span>
        {entries.map((entry, index) => (
          <span
            key={entry.kind}
            className={`inline-flex items-center gap-1 ${
              entry.unavailable ? "text-amber-500/90" : "text-content/65"
            }`}
          >
            {index > 0 ? (
              <span aria-hidden className="text-content/30">
                ·
              </span>
            ) : null}
            <span>
              {t(PREF_KIND_KEY[entry.kind])} {entry.label}
              {entry.unavailable ? ` (${t("swarm.card.preferenceUnavailable")})` : ""}
            </span>
          </span>
        ))}
      </div>
      {onOpenSettings ? (
        <button
          type="button"
          onClick={onOpenSettings}
          className="shrink-0 text-content/50 underline-offset-2 hover:text-content hover:underline"
        >
          {t("swarm.card.preferencesOpen")}
        </button>
      ) : null}
    </div>
  );
}

/**
 * A Swarm in the lead's transcript. Before it starts, the plan the lead
 * proposed and the two limits the user sets; afterwards, the board.
 */
export function SwarmCard({ block, busy }: { block: Block; busy?: boolean }) {
  const actions = useContext(SwarmActions);
  const runs = useSyncExternalStore(swarm.subscribe, swarm.snapshot, swarm.snapshot);
  const proposal = block.swarm!;
  const run = runs.find((entry) => entry.id === block.id);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string>();
  const [showBoard, setShowBoard] = useState(true);
  useEffect(() => {
    if (actions)
      void swarm.hydrate(proposal.leadId).catch((reason: unknown) => setError(String(reason)));
  }, [actions, proposal.leadId]);
  const planning = proposal.status === "planning";
  const editable = proposal.status === "ready" && !run && !pending && !busy && !!actions;
  const starting = pending || proposal.status === "starting";
  const perform = async (fn: () => Promise<unknown>) => {
    setPending(true);
    setError(undefined);
    try {
      await fn();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setPending(false);
    }
  };
  const update = (next: SwarmProposal) => {
    setError(undefined);
    actions?.update(proposal.leadId, block.id, next);
  };
  const members = run?.members.length ?? proposal.members.length;
  const live = run && (run.status === "active" || run.status === "paused");
  return (
    // biome-ignore lint/a11y/useAriaPropsSupportedByRole: baseline: pre-existing violation before Biome adoption
    <div
      className="mb-2 overflow-hidden rounded-xl border border-content/10 bg-content/3 font-sans"
      aria-label="Swarm"
      data-swarm-card
    >
      <div className="flex min-w-0 flex-wrap items-center gap-2.5 px-3 py-2.5">
        <span className="grid size-8 shrink-0 place-items-center rounded-lg bg-content/8 text-content/55">
          {planning || starting ? (
            <CircleDashed className="size-4 animate-spin" />
          ) : (
            <Swarm className="size-4" strokeWidth={1.75} />
          )}
        </span>
        <div className="min-w-0 flex-1">
          <div className="truncate text-[13px] font-medium leading-tight text-content/90">
            {planning ? "Planning the swarm…" : (run?.title ?? proposal.title)}
          </div>
          <div className="mt-1 flex items-center gap-1.5 text-[11px] leading-tight text-content/45">
            <HarnessIcon harness={proposal.author.harness} className="size-3 shrink-0" />
            <span className="truncate" title={HARNESS_TITLE[proposal.author.harness]}>
              Swarm · Lead · {proposal.author.name}
            </span>
            {!!members && (
              <span className="shrink-0">
                · {members} {members === 1 ? "member" : "members"}
              </span>
            )}
            {run && <span className="shrink-0">· {STATUS[run.status]}</span>}
          </div>
        </div>
        <div className="ml-auto flex shrink-0 items-center gap-0.5">
          {!run && proposal.status === "invalid" && (
            <button
              type="button"
              className={secondary}
              disabled={busy || !actions}
              onClick={() => actions?.retry(proposal.leadId, block.id)}
            >
              Try again
            </button>
          )}
          {!run && ["ready", "starting"].includes(proposal.status) && (
            <button
              type="button"
              className={primary}
              disabled={!editable}
              onClick={() => void perform(() => actions!.confirm(proposal.leadId, block.id))}
            >
              <Play className="size-3" strokeWidth={1.75} />
              {starting ? "Starting…" : "Start swarm"}
            </button>
          )}
          {run && actions?.openAgents && (
            <button
              type="button"
              className={secondary}
              onClick={() =>
                actions.openAgents?.(
                  run.members.map((entry) => ({
                    sessionId: entry.sessionId,
                    leadId: run.leadId,
                    title: entry.name,
                    harness: entry.harness,
                  })),
                )
              }
            >
              View members
            </button>
          )}
          {run?.status === "paused" && actions && (
            <button
              type="button"
              className={secondary}
              disabled={pending}
              onClick={() => void perform(() => swarm.resume(run.id))}
            >
              <Play className="size-3" strokeWidth={1.75} />
              Resume
            </button>
          )}
          {(run?.status === "finished" || run?.status === "stopped") && actions && !showBoard && (
            <button
              type="button"
              className={secondary}
              disabled={pending}
              title="Reopen the swarm and post a follow-up"
              onClick={() => setShowBoard(true)}
            >
              <Play className="size-3" strokeWidth={1.75} />
              Continue
            </button>
          )}
          {run?.status === "active" && actions && (
            <button
              type="button"
              className={secondary}
              disabled={pending}
              title="Every member must be merged or unchanged"
              onClick={() => void perform(() => swarm.act(run.id, "finish", {}))}
            >
              <Check className="size-3" strokeWidth={1.75} />
              Finish
            </button>
          )}
          {live && actions && (
            <button
              type="button"
              className={secondary}
              disabled={pending}
              title="Stop every member. Unchanged checkouts are removed; changed ones are kept."
              onClick={() => void perform(() => swarm.stop(run.id))}
            >
              <Pause className="size-3" strokeWidth={1.75} />
              Stop
            </button>
          )}
        </div>
      </div>
      {planning && (
        <p className="px-3 pb-2.5 text-[12px] leading-5 text-content/50">
          {proposal.choices.length
            ? "Your lead is choosing members, what each owns and who watches whom. The plan appears here when it is ready."
            : "Checking available harnesses and models…"}
        </p>
      )}
      {!run && !planning && proposal.summary && (
        <p className="px-3 pb-2.5 text-[12px] leading-5 text-content/55">{proposal.summary}</p>
      )}
      {!run && proposal.isolation === "shared" && (
        <p className="px-3 pb-2.5 text-[11px] leading-4 text-content/45">
          This folder is not a Git repository with a commit, so writers edit it directly, each in
          its own files. Their changes land as they make them; there is no separate checkout to
          review or merge.
        </p>
      )}
      {proposal.autoStarted && (
        <p data-swarm-auto-started className="px-3 pb-2.5 text-[11px] leading-4 text-content/45">
          Started without confirmation: this thread is in {RUNTIME_MODE_LABEL[proposal.autoStarted]}
          , so its members act without asking. Stop ends every member&apos;s turn.
        </p>
      )}
      {!run && !planning && proposal.preferences && (
        <PreferenceSummary
          preferences={proposal.preferences}
          onOpenSettings={actions?.openPreferences}
        />
      )}
      {!run && !!proposal.members.length && (
        <ul aria-label="Members" className="border-t border-stroke py-1">
          {proposal.members.map((member, index) => (
            <PlanMember
              key={`${
                // biome-ignore lint/suspicious/noArrayIndexKey: baseline: pre-existing violation before Biome adoption
                index
              }:${member.name}`}
              member={member}
              proposal={proposal}
              editable={editable}
              onChange={(patch) =>
                update({
                  ...proposal,
                  members: proposal.members.map((entry, at) =>
                    at === index ? { ...entry, ...patch } : entry,
                  ),
                })
              }
            />
          ))}
        </ul>
      )}
      {run && (
        <>
          <button
            type="button"
            aria-expanded={showBoard}
            onClick={() => setShowBoard(!showBoard)}
            className="flex h-8 w-full items-center gap-1.5 border-t border-stroke px-3 text-left text-[11px] text-content/45 hover:bg-content/5 hover:text-content/70"
          >
            {showBoard ? (
              <ChevronDown className="size-3.5" />
            ) : (
              <ChevronRight className="size-3.5" />
            )}
            {showBoard ? "Hide board" : `Show board · ${run.posts.length} posts`}
          </button>
          {showBoard && (
            <SwarmBoard
              run={run}
              act={actions ? (action, input) => swarm.act(run.id, action, input) : undefined}
              post={actions ? (to, text) => swarm.post(run.id, to, text) : undefined}
              reopen={actions ? (to, text) => swarm.reopen(run.id, to, text) : undefined}
              extend={actions ? (turns) => swarm.extend(run.id, turns) : undefined}
            />
          )}
        </>
      )}
      {(error || (!run && proposal.error)) && (
        <p role="alert" className="border-t border-stroke px-3 py-2 text-[12px] text-red-400">
          {error ?? proposal.error}
        </p>
      )}
      {!run && !planning && (
        <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 border-t border-stroke px-3 py-2 text-[11px] text-content/45">
          <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
            {editable ? (
              <>
                {/** biome-ignore lint/a11y/noLabelWithoutControl: baseline: pre-existing violation before Biome adoption */}
                <label className="flex items-center gap-1.5">
                  <span title="Members in a turn at the same time; the rest wait for a free slot">
                    Running at once
                  </span>
                  <Radios
                    label="Running at once"
                    values={ACTIVE_CHOICES}
                    value={proposal.limits.active}
                    onChange={(active) =>
                      update({ ...proposal, limits: { ...proposal.limits, active } })
                    }
                  />
                </label>
                {/** biome-ignore lint/a11y/noLabelWithoutControl: baseline: pre-existing violation before Biome adoption */}
                <label className="flex items-center gap-1.5">
                  <span title="Member and lead turns together. Once it is spent, members start no new turns and the lead is told; you can add more from the board.">
                    Turn budget
                  </span>
                  <Radios
                    label="Turn budget"
                    values={TURN_CHOICES}
                    value={proposal.limits.turns}
                    onChange={(turns) =>
                      update({ ...proposal, limits: { ...proposal.limits, turns } })
                    }
                  />
                </label>
              </>
            ) : (
              <span>
                {proposal.limits.active} at once · {proposal.limits.turns} turns
              </span>
            )}
          </div>
          <span>
            {proposal.status === "approved"
              ? proposal.autoStarted
                ? "Started automatically"
                : "Approved"
              : proposal.status === "ready"
                ? "Awaiting confirmation"
                : ""}
            {proposal.status === "approved" || proposal.status === "ready" ? " · " : ""}
            {proposal.isolation === "shared" ? "Shared folder" : "Own checkout per writer"}
          </span>
        </div>
      )}
    </div>
  );
}
