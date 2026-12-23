import { openUrl } from "@tauri-apps/plugin-opener";
import { useEffect, useState } from "react";
import {
  linkedWorkItemActivityPrompt,
  linkedWorkItemTerminalState,
  linkedWorkItemUpdateSummary,
  type LinkedWorkItemActivityEntry,
  type LinkedWorkItemUpdateCard,
} from "../model/linkedWorkItemActivity";
import { formatRelativeTime } from "../model/githubTasks";
import { announceLinkedActivity } from "../../settings/model/sounds";
import { GlassBackdrop } from "../../../app/shell/GlassBackdrop";
import { useLocale, useT, type TFunction } from "../../../shared/i18n/i18n";
import {
  Archive,
  Check,
  CircleDot,
  GitBranch,
  GitMerge,
  GitPullRequest,
  GitPullRequestClosed,
  Loader,
  MessageSquare,
  Trash2,
  X,
} from "../../../shared/ui/icons";

type Props = {
  sessionId: string;
  card?: LinkedWorkItemUpdateCard;
  onAcknowledge: () => void;
  onDismiss: () => void;
  onOpenDiscussion: () => void;
  onAddToChat: (text: string) => void;
  onArchiveSession?: () => Promise<boolean>;
  onDeleteSession?: () => Promise<boolean>;
};

function entryKindLabel(
  entry: LinkedWorkItemActivityEntry,
  t: TFunction,
): string {
  switch (entry.kind) {
    case "commit":
      return t("inbox.linkedUpdate.entry.commit", {
        sha: entry.id.slice(0, 7),
      });
    case "review":
      return t("inbox.linkedUpdate.entry.review");
    case "review_comment":
      return t("inbox.linkedUpdate.entry.reviewComment");
    default:
      return t("inbox.linkedUpdate.entry.comment");
  }
}

function ActivityIcon({ entry }: { entry: LinkedWorkItemActivityEntry }) {
  if (entry.kind === "commit") {
    return <GitBranch className="size-3.5 shrink-0" strokeWidth={1.75} />;
  }
  if (entry.kind === "review") {
    return <Check className="size-3.5 shrink-0" strokeWidth={1.75} />;
  }
  return <MessageSquare className="size-3.5 shrink-0" strokeWidth={1.75} />;
}

export function LinkedWorkItemUpdateNotice({
  sessionId,
  card,
  onAcknowledge,
  onDismiss,
  onOpenDiscussion,
  onAddToChat,
  onArchiveSession,
  onDeleteSession,
}: Props) {
  const t = useT();
  const locale = useLocale();
  const [cleanupAction, setCleanupAction] = useState<
    "archive" | "delete" | undefined
  >();
  useEffect(() => {
    announceLinkedActivity(sessionId, card);
  }, [sessionId, card]);
  if (!card || card.status === "loading") return null;

  const KindIcon = card.kind === "pr" ? GitPullRequest : CircleDot;
  const kindLabel =
    card.kind === "pr"
      ? t("inbox.linkedUpdate.kind.pullRequest")
      : t("inbox.linkedUpdate.kind.issue");
  const latest = card.entries[0];
  const discussion =
    latest?.kind === "comment" ||
    latest?.kind === "review" ||
    latest?.kind === "review_comment";
  const openLabel =
    latest?.kind === "commit"
      ? t("inbox.linkedUpdate.openCommit")
      : card.kind === "pr"
        ? t("inbox.linkedUpdate.openPr")
        : t("inbox.linkedUpdate.openIssue");
  const agentLabel = discussion
    ? t("inbox.linkedUpdate.agent.address")
    : latest?.kind === "commit"
      ? t("inbox.linkedUpdate.agent.review")
      : t("inbox.linkedUpdate.agent.continue");
  const terminalState = linkedWorkItemTerminalState(card);
  const terminalLabel =
    terminalState === "pr_merged"
      ? t("inbox.linkedUpdate.terminal.prMerged")
      : terminalState === "pr_closed"
        ? t("inbox.linkedUpdate.terminal.prClosed")
        : terminalState === "issue_closed"
          ? t("inbox.linkedUpdate.terminal.issueClosed")
          : "";
  const TerminalIcon =
    terminalState === "pr_merged"
      ? GitMerge
      : terminalState === "pr_closed"
        ? GitPullRequestClosed
        : Check;

  const openActivity = () => {
    onAcknowledge();
    if (discussion) {
      onOpenDiscussion();
      return;
    }
    void openUrl(latest?.url || card.url);
  };
  const dismiss = () => {
    onAcknowledge();
    onDismiss();
  };
  const runCleanup = async (
    action: "archive" | "delete",
    handler: (() => Promise<boolean>) | undefined,
  ) => {
    if (!handler || cleanupAction) return;
    setCleanupAction(action);
    try {
      if (await handler()) onAcknowledge();
    } finally {
      setCleanupAction(undefined);
    }
  };

  return (
    <section
      aria-label={t("inbox.linkedUpdate.newActivityLabel", {
        kind: kindLabel,
        number: card.number,
      })}
      aria-live="polite"
      className="pointer-events-auto absolute top-3 right-3 z-40 isolate w-[min(320px,calc(100%_-_24px))] overflow-hidden rounded-xl border border-content/10 text-content shadow-xl"
    >
      <GlassBackdrop />
      <div className="linked-activity-notice relative z-[1]">
        <div className="relative z-[1] flex items-center justify-between gap-0.5 border-b border-stroke px-3 py-2">
          <div className="flex items-center gap-1.5">
            <span className="size-2 shrink-0 rounded-full bg-accent" />
            <KindIcon className="size-3.5 text-content-secondary" strokeWidth={1.75} />
            <span className="min-w-0 flex-1 truncate text-[12px] font-semibold">
              {t("inbox.linkedUpdate.title")}
            </span>
          </div>
          <button
            type="button"
            title={t("inbox.linkedUpdate.dismiss")}
            aria-label={t("inbox.linkedUpdate.dismissLabel", {
              kind: kindLabel,
              number: card.number,
            })}
            onClick={dismiss}
            className="grid size-6 shrink-0 place-items-center rounded-md text-content-muted hover:bg-content/10 hover:text-content"
          >
            <X className="size-3" strokeWidth={2} />
          </button>
        </div>

        <div className="relative z-[1] px-3 py-2.5">
          <button
            type="button"
            onClick={() => {
              onAcknowledge();
              void openUrl(card.url);
            }}
            className="block w-full text-left"
          >
            <span className="block text-[11px] text-content-secondary">
              {t("inbox.linkedUpdate.itemRef", {
                kind: kindLabel,
                number: card.number,
                repo: card.repo,
              })}
            </span>
            <span className="mt-0.5 block truncate text-[13px] font-medium hover:underline">
              {card.title}
            </span>
          </button>
          <div className="mt-1.5 flex items-center gap-1.5 text-[11px] text-content-secondary">
            <span>{linkedWorkItemUpdateSummary(card, t)}</span>
          </div>
        </div>

        {card.entries.length > 0 ? (
          <div className="relative z-[1] max-h-52 overflow-y-auto border-t border-stroke divide-y divide-stroke">
            {card.entries.slice(0, 3).map((entry) => (
              <button
                key={`${entry.kind}:${entry.id}`}
                type="button"
                disabled={!entry.url}
                onClick={() => {
                  if (entry.url) {
                    onAcknowledge();
                    void openUrl(entry.url);
                  }
                }}
                className="flex w-full items-start gap-2 px-3 py-2 text-left hover:bg-content/5 disabled:cursor-default disabled:hover:bg-transparent"
              >
                <span className="mt-0.5 text-content-muted">
                  <ActivityIcon entry={entry} />
                </span>
                <span className="min-w-0 flex-1">
                  <span className="flex min-w-0 items-center gap-1.5 text-[11px]">
                    <span className="font-medium text-content/70">
                      {entryKindLabel(entry, t)}
                    </span>
                    {entry.author ? (
                      <span className="min-w-0 truncate text-content-muted">
                        @{entry.author}
                      </span>
                    ) : null}
                    <span className="ml-auto shrink-0 text-content-muted">
                      {formatRelativeTime(entry.createdAt, Date.now(), locale)}
                    </span>
                  </span>
                  <span className="mt-0.5 line-clamp-2 block text-[12px] leading-relaxed text-content/65">
                    {entry.text || t("inbox.linkedUpdate.noMessage")}
                  </span>
                </span>
              </button>
            ))}
          </div>
        ) : null}

        {terminalState ? (
          <div className="relative z-[1] border-t border-stroke px-3 py-2.5">
            <div className="flex items-center gap-2 text-[11px]">
              <TerminalIcon
                className={
                  terminalState === "pr_merged"
                    ? "size-3.5 shrink-0 text-violet-400/90"
                    : "size-3.5 shrink-0 text-emerald-400/90"
                }
                strokeWidth={1.75}
              />
              <span className="font-medium text-content/75">
                {terminalLabel}
              </span>
              <span className="text-content-muted">
                {t("inbox.linkedUpdate.cleanup")}
              </span>
            </div>
            <div className="mt-2 flex items-center gap-1.5">
              <button
                type="button"
                title={t("inbox.linkedUpdate.archive")}
                disabled={Boolean(cleanupAction) || !onArchiveSession}
                onClick={() => void runCleanup("archive", onArchiveSession)}
                className="inline-flex min-w-0 items-center gap-1.5 overflow-hidden rounded-md bg-content/10 px-2 py-1 text-[11px] font-medium hover:bg-content/15 disabled:opacity-40"
              >
                {cleanupAction === "archive" ? (
                  <Loader className="size-3 shrink-0 animate-spin" />
                ) : (
                  <Archive className="size-3 shrink-0" strokeWidth={1.75} />
                )}
                <span className="min-w-0 truncate whitespace-nowrap">
                  {t("inbox.linkedUpdate.archive")}
                </span>
              </button>
              <button
                type="button"
                title={t("inbox.linkedUpdate.delete")}
                disabled={Boolean(cleanupAction) || !onDeleteSession}
                onClick={() => void runCleanup("delete", onDeleteSession)}
                className="inline-flex min-w-0 items-center gap-1.5 overflow-hidden rounded-md px-2 py-1 text-[11px] text-red-300/90 hover:bg-red-500/15 disabled:opacity-40"
              >
                {cleanupAction === "delete" ? (
                  <Loader className="size-3 shrink-0 animate-spin" />
                ) : (
                  <Trash2 className="size-3 shrink-0" strokeWidth={1.75} />
                )}
                <span className="min-w-0 truncate whitespace-nowrap">
                  {t("inbox.linkedUpdate.deleteEllipsis")}
                </span>
              </button>
            </div>
          </div>
        ) : null}

        <div className="relative z-[1] flex min-w-0 items-center gap-1.5 border-t border-stroke px-3 py-2.5 text-[11px]">
          <button
            type="button"
            title={agentLabel}
            className="min-w-0 flex-1 truncate whitespace-nowrap rounded-md bg-content px-2 py-1 font-medium text-background-base hover:bg-content/90"
            onClick={() => {
              onAcknowledge();
              onAddToChat(linkedWorkItemActivityPrompt(card));
            }}
          >
            {agentLabel}
          </button>
          <button
            type="button"
            title={openLabel}
            className="min-w-0 flex-1 truncate whitespace-nowrap rounded-md bg-content/10 px-2 py-1 font-medium hover:bg-content/15"
            onClick={openActivity}
          >
            {openLabel}
          </button>
        </div>
      </div>
    </section>
  );
}
