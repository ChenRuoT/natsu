import { useId, useState, useSyncExternalStore } from "react";
import { useT, type MessageKey } from "../../../shared/i18n/i18n";
import { richText } from "../../../shared/i18n/rich";
import {
  getCiRepairs,
  subscribeCiRepairs,
  type TrackedCiRepair,
} from "../model/ciRepairTracking";
import { sameProjectPath } from "../../projects/model/recents";
import {
  CheckCircle,
  ChevronRight,
  CircleDashed,
  CircleX,
  LoaderCircle,
  MessageSquare,
  type IconComponent,
} from "../../../shared/ui/icons";
import type { CheckRepair } from "./CheckRepairForm";
import type { GithubPrChecksView } from "../hooks/useGithubPrChecks";
import type {
  GithubPrCheck,
  GithubPrChecks,
  GithubPrCheckState,
} from "../model/githubPrChecks";
import { githubActionsJobId } from "../model/githubPrChecks";

type RepairState =
  | GithubPrCheckState
  | "repairing"
  | "waiting"
  | "stale"
  | "refreshing"
  | "stopped"
  | "interrupted"
  | "agent-error";
type RepairItem = {
  attempt: TrackedCiRepair;
  check: TrackedCiRepair["checks"][number];
  state: RepairState;
};
export type RepairGroup = { sessionId: string; items: RepairItem[] };

export function findCheckRepair(
  groups: RepairGroup[],
  check: GithubPrCheck,
  current: GithubPrChecks,
): RepairItem | undefined {
  const candidates = groups
    .flatMap((group) => group.items)
    .filter(
      (item) =>
        item.check.name === check.name &&
        item.check.workflow === check.workflow,
    );
  const exact = candidates.find(
    (item) =>
      item.attempt.headOid === current.headOid && item.check.url === check.url,
  );
  if (exact) return exact;
  // A new commit changes job URLs. Match by name only when both sides are unique.
  if (
    candidates.length !== 1 ||
    candidates[0].attempt.headOid === current.headOid
  )
    return undefined;
  return current.checks.filter(
    (item) => item.name === check.name && item.workflow === check.workflow,
  ).length === 1
    ? candidates[0]
    : undefined;
}

function repairState(
  attempt: TrackedCiRepair,
  check: RepairItem["check"],
  view: GithubPrChecksView,
  ambiguous: boolean,
): RepairState {
  if (attempt.phase === "running") return "repairing";
  if (attempt.phase === "failed") return "agent-error";
  if (attempt.phase === "cancelled") return "stopped";
  if (attempt.phase === "interrupted") return "interrupted";
  if (view.stale || view.error) return "stale";
  if (view.loading || view.refreshing) return "refreshing";
  const current = view.checks;
  if (!current || current.headOid === attempt.headOid || ambiguous)
    return "waiting";
  const matches = current.checks.filter(
    (item) => item.name === check.name && item.workflow === check.workflow,
  );
  const originals = attempt.checks.filter(
    (item) => item.name === check.name && item.workflow === check.workflow,
  );
  if (matches.length !== 1 || originals.length !== 1) return "waiting";
  const latest = matches[0];
  // Only a distinct, newer job can verify a completed repair attempt.
  if (
    (githubActionsJobId(check.url, attempt.repo) && latest.url === check.url) ||
    !latest.startedAt ||
    !Number.isFinite(Date.parse(latest.startedAt)) ||
    Date.parse(latest.startedAt) < attempt.startedAt
  )
    return "waiting";
  return latest.state;
}

export function useCheckRepairs(
  cwd: string,
  repo: string,
  number: number | undefined,
  view: GithubPrChecksView,
): RepairGroup[] {
  const attempts = useSyncExternalStore(
    subscribeCiRepairs,
    getCiRepairs,
    getCiRepairs,
  );
  const seen = new Map<string, { headOid: string; urls: Set<string | null> }>();
  const groups = new Map<string, RepairGroup>();
  const counts = new Map<string, number>();
  for (const attempt of attempts) {
    if (
      !sameProjectPath(attempt.cwd, cwd) ||
      attempt.repo.toLowerCase() !== repo.toLowerCase() ||
      attempt.number !== number
    )
      continue;
    for (const check of attempt.checks) {
      const key = JSON.stringify([check.workflow, check.name]);
      const previous = seen.get(key);
      if (
        previous &&
        (previous.headOid !== attempt.headOid || previous.urls.has(check.url))
      )
        continue;
      if (previous) previous.urls.add(check.url);
      else
        seen.set(key, { headOid: attempt.headOid, urls: new Set([check.url]) });
      const group = groups.get(attempt.sessionId) ?? {
        sessionId: attempt.sessionId,
        items: [],
      };
      group.items.push({
        attempt,
        check,
        state: "waiting",
      });
      counts.set(key, (counts.get(key) ?? 0) + 1);
      groups.set(attempt.sessionId, group);
    }
  }
  for (const group of groups.values()) {
    for (const item of group.items) {
      const key = JSON.stringify([item.check.workflow, item.check.name]);
      item.state = repairState(
        item.attempt,
        item.check,
        view,
        (counts.get(key) ?? 0) > 1,
      );
    }
  }
  return [...groups.values()];
}

const neutral = "text-content/55";
const positive = "text-emerald-700 dark:text-emerald-400";
const negative = "text-rose-700 dark:text-rose-400";
const active = "text-amber-700 dark:text-amber-400";
const states: Record<
  RepairState,
  {
    labelKey: MessageKey;
    summaryKey: MessageKey;
    Icon: IconComponent;
    color: string;
  }
> = {
  repairing: {
    labelKey: "inbox.checkRepairProgress.state.repairing.label",
    summaryKey: "inbox.checkRepairProgress.state.repairing.summary",
    Icon: LoaderCircle,
    color: active,
  },
  waiting: {
    labelKey: "inbox.checkRepairProgress.state.waiting.label",
    summaryKey: "inbox.checkRepairProgress.state.waiting.summary",
    Icon: CircleDashed,
    color: neutral,
  },
  refreshing: {
    labelKey: "inbox.checkRepairProgress.state.refreshing.label",
    summaryKey: "inbox.checkRepairProgress.state.refreshing.summary",
    Icon: LoaderCircle,
    color: neutral,
  },
  stale: {
    labelKey: "inbox.checkRepairProgress.state.stale.label",
    summaryKey: "inbox.checkRepairProgress.state.stale.summary",
    Icon: CircleDashed,
    color: neutral,
  },
  pass: {
    labelKey: "inbox.checkRepairProgress.state.pass.label",
    summaryKey: "inbox.checkRepairProgress.state.pass.summary",
    Icon: CheckCircle,
    color: positive,
  },
  fail: {
    labelKey: "inbox.checkRepairProgress.state.fail.label",
    summaryKey: "inbox.checkRepairProgress.state.fail.summary",
    Icon: CircleX,
    color: negative,
  },
  pending: {
    labelKey: "inbox.checkRepairProgress.state.pending.label",
    summaryKey: "inbox.checkRepairProgress.state.pending.summary",
    Icon: LoaderCircle,
    color: active,
  },
  cancel: {
    labelKey: "inbox.checkRepairProgress.state.cancel.label",
    summaryKey: "inbox.checkRepairProgress.state.cancel.summary",
    Icon: CircleDashed,
    color: neutral,
  },
  skipping: {
    labelKey: "inbox.checkRepairProgress.state.skipping.label",
    summaryKey: "inbox.checkRepairProgress.state.skipping.summary",
    Icon: CircleDashed,
    color: neutral,
  },
  unknown: {
    labelKey: "inbox.checkRepairProgress.state.unknown.label",
    summaryKey: "inbox.checkRepairProgress.state.unknown.summary",
    Icon: CircleDashed,
    color: neutral,
  },
  stopped: {
    labelKey: "inbox.checkRepairProgress.state.stopped.label",
    summaryKey: "inbox.checkRepairProgress.state.stopped.summary",
    Icon: CircleDashed,
    color: neutral,
  },
  interrupted: {
    labelKey: "inbox.checkRepairProgress.state.interrupted.label",
    summaryKey: "inbox.checkRepairProgress.state.interrupted.summary",
    Icon: CircleDashed,
    color: neutral,
  },
  "agent-error": {
    labelKey: "inbox.checkRepairProgress.state.agentError.label",
    summaryKey: "inbox.checkRepairProgress.state.agentError.summary",
    Icon: CircleX,
    color: negative,
  },
};
function StatusIcon({ state }: { state: RepairState }) {
  const { Icon, color } = states[state];
  return (
    <Icon
      aria-hidden="true"
      strokeWidth={1.75}
      className={`size-3.5 shrink-0 ${color} ${["repairing", "refreshing", "pending"].includes(state) ? "animate-spin motion-reduce:animate-none" : ""}`}
    />
  );
}

export function CheckRepairStatus({ item }: { item: RepairItem }) {
  const t = useT();
  const status = states[item.state];
  return (
    <span
      data-repair-status
      role="status"
      title={t(status.summaryKey)}
      className={`inline-flex shrink-0 items-center gap-1.5 text-[11px] font-medium ${status.color}`}
    >
      <StatusIcon state={item.state} />
      {t(status.labelKey)}
    </span>
  );
}

function RepairCard({
  group,
  repair,
  view,
  onShowCheck,
}: {
  group: RepairGroup;
  repair: CheckRepair;
  view: GithubPrChecksView;
  onShowCheck?: (check: RepairItem["check"]) => void;
}) {
  const t = useT();
  const [expanded, setExpanded] = useState(false);
  const detailsId = useId();
  const counts = new Map<RepairState, number>();
  for (const item of group.items)
    counts.set(item.state, (counts.get(item.state) ?? 0) + 1);
  const priority: RepairState[] = [
    "repairing",
    "agent-error",
    "fail",
    "stale",
    "refreshing",
    "pending",
    "waiting",
    "interrupted",
    "stopped",
    "cancel",
    "unknown",
    "skipping",
    "pass",
  ];
  const lead = priority.find((state) => counts.has(state))!;
  const label =
    group.items.length === 1
      ? t("inbox.checkRepairProgress.checkCount.one", {
          count: group.items.length,
        })
      : t("inbox.checkRepairProgress.checkCount.other", {
          count: group.items.length,
        });
  const single = group.items.length === 1 ? group.items[0] : undefined;
  const canShowCheck =
    single?.state === "pass" &&
    onShowCheck &&
    view.checks?.checks.filter(
      (check) =>
        check.name === single.check.name &&
        check.workflow === single.check.workflow,
    ).length === 1;
  return (
    <div className="overflow-hidden rounded-lg border border-stroke bg-content/[0.02]">
      <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2.5">
        <button
          type="button"
          aria-label={t("inbox.checkRepairProgress.detailsLabel", { label })}
          aria-expanded={expanded}
          aria-controls={detailsId}
          onClick={() => setExpanded(!expanded)}
          className="flex min-w-0 flex-1 items-center gap-2.5 rounded text-left focus-visible:outline focus-visible:outline-1 focus-visible:outline-content/50"
        >
          <StatusIcon state={lead} />
          <span className="min-w-0 flex-1">
            <span
              role="status"
              className="flex flex-wrap gap-x-3 gap-y-0.5 text-[12px] font-medium"
            >
              {[...counts].map(([state, count]) => (
                <span key={state} className={states[state].color}>
                  {[
                    "pass",
                    "fail",
                    "pending",
                    "cancel",
                    "skipping",
                    "unknown",
                  ].includes(state)
                    ? single
                      ? t(states[state].labelKey)
                      : t("inbox.checkRepairProgress.countSummary", {
                          count,
                          summary: t(states[state].summaryKey),
                        })
                    : counts.size === 1
                      ? t(states[state].summaryKey)
                      : t("inbox.checkRepairProgress.countLabel", {
                          count,
                          label: t(states[state].labelKey).toLowerCase(),
                        })}
                </span>
              ))}
            </span>
            <span
              title={
                single
                  ? `${single.check.workflow}: ${single.check.name}`
                  : undefined
              }
              className="mt-0.5 block truncate text-[11px] text-content/65"
            >
              {single
                ? single.check.name
                : t("inbox.checkRepairProgress.ciRepairFor", { label })}
            </span>
          </span>
          <ChevronRight
            aria-hidden="true"
            className={`size-3 shrink-0 text-content/40 transition-transform motion-reduce:transition-none ${expanded ? "rotate-90" : ""}`}
          />
        </button>
        {canShowCheck ? (
          <button
            type="button"
            onClick={() => onShowCheck?.(single.check)}
            className="shrink-0 rounded-md px-2 py-1.5 text-[11px] text-content/70 hover:bg-selection hover:text-content focus-visible:outline focus-visible:outline-1 focus-visible:outline-content/50"
          >
            {t("inbox.checkRepairProgress.showCheck")}
          </button>
        ) : null}
        {repair.onOpenSession ? (
          <button
            type="button"
            onClick={() => void repair.onOpenSession?.(group.sessionId)}
            className="inline-flex shrink-0 items-center gap-1.5 rounded-md border border-stroke px-2.5 py-1.5 text-[11px] text-content/70 hover:bg-selection hover:text-content focus-visible:outline focus-visible:outline-1 focus-visible:outline-content/50"
          >
            <MessageSquare aria-hidden="true" className="size-3.5" />
            {t("inbox.checkRepairProgress.openConversation")}
          </button>
        ) : null}
      </div>
      {expanded ? (
        <div
          id={detailsId}
          className="space-y-2 border-t border-stroke px-3 py-2.5 text-[11px] text-content/55"
        >
          <p>{t("inbox.checkRepairProgress.includedChecks")}</p>
          <ul className="flex max-h-36 flex-wrap gap-1.5 overflow-y-auto">
            {group.items.map(({ check }) => (
              <li
                key={JSON.stringify([check.workflow, check.name, check.url])}
                title={check.workflow}
                className="max-w-full truncate rounded bg-content/5 px-2 py-1 text-content/75"
              >
                {check.name}
              </li>
            ))}
          </ul>
          <p>
            {richText(
              t("inbox.checkRepairProgress.latestCommit", {
                sha:
                  view.checks?.headOid.slice(0, 7) ||
                  t("inbox.checkRepairProgress.unavailable"),
              }),
              { mono: (chunk) => <span className="font-mono">{chunk}</span> },
            )}
          </p>
        </div>
      ) : null}
    </div>
  );
}

export function CheckRepairProgress({
  cwd,
  repo,
  repair,
  view,
  onShowCheck,
}: {
  cwd: string;
  repo: string;
  repair: CheckRepair;
  view: GithubPrChecksView;
  onShowCheck?: (check: RepairItem["check"]) => void;
}) {
  const t = useT();
  const groups = useCheckRepairs(cwd, repo, repair.number, view);
  if (!groups.length) return null;
  return (
    <div
      role="region"
      className="space-y-2"
      aria-label={t("inbox.checkRepairProgress.progressLabel")}
    >
      {groups.map((group) => (
        <RepairCard
          key={group.sessionId}
          group={group}
          repair={repair}
          view={view}
          onShowCheck={onShowCheck}
        />
      ))}
    </div>
  );
}
