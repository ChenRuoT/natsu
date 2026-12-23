import { CircleDot, GitPullRequest, X } from "../../../shared/ui/icons";
import { openUrl } from "@tauri-apps/plugin-opener";
import type { GithubLabel, InboxComposerCard } from "../model/githubTasks";
import { InboxProviderMark } from "./InboxProviderMark";
import { useT } from "../../../shared/i18n/i18n";

type Props = {
  card: InboxComposerCard;
  onDismiss?: () => void;
};

export function InboxMiniCard({ card, onDismiss }: Props) {
  const t = useT();
  const KindIcon = card.kind === "pr" ? GitPullRequest : CircleDot;
  const kindLabel =
    card.kind === "pr"
      ? card.provider === "gitlab"
        ? t("inbox.miniCard.kind.mergeRequest")
        : t("inbox.miniCard.kind.pullRequest")
      : t("inbox.miniCard.kind.issue");
  const providerLabel =
    card.provider === "linear"
      ? "Linear"
      : card.provider === "jira"
        ? "Jira"
        : card.provider === "gitlab"
          ? "GitLab"
          : card.provider === "azuredevops"
            ? "ADO"
            : "GitHub";

  return (
    <div className="px-3 pt-2">
      <div className="relative rounded-md border border-content/10 bg-content/6 px-2.5 py-2 pr-8">
        <button
          type="button"
          title={t("inbox.miniCard.openIn", { provider: providerLabel })}
          aria-label={t("inbox.miniCard.openLabel", {
            kind: kindLabel,
            identifier: card.identifier,
            provider: providerLabel,
          })}
          disabled={!card.url}
          onClick={() => {
            if (card.url) void openUrl(card.url);
          }}
          className="flex w-full flex-col text-left disabled:cursor-default"
        >
          <span className="flex min-w-0 items-center gap-1.5">
            <InboxProviderMark
              provider={card.provider}
              className="size-3.5 shrink-0"
            />
            <KindIcon
              className="size-3 shrink-0 text-content-muted"
              strokeWidth={1.75}
            />
            <span className="min-w-0 truncate text-[11px] text-content-secondary">
              {t("inbox.miniCard.kindId", {
                kind: kindLabel,
                identifier: card.identifier,
              })}
            </span>
          </span>
          <span className="mt-1 line-clamp-1 text-[13px] font-semibold leading-snug text-content">
            {card.title}
          </span>
          <span className="mt-1 flex min-w-0 items-center gap-2">
            {card.source ? (
              <span className="min-w-0 flex-1 truncate text-[11px] text-content-muted">
                {card.source}
              </span>
            ) : (
              <span className="min-w-0 flex-1" />
            )}
            {card.labels.length > 0 ? (
              <span className="flex min-w-0 shrink-0 items-center gap-1">
                {card.labels.map((label) => (
                  <InboxMiniLabel key={label.name} label={label} />
                ))}
              </span>
            ) : null}
          </span>
        </button>
        {onDismiss ? (
          <button
            type="button"
            title={t("inbox.miniCard.remove")}
            aria-label={t("inbox.miniCard.removeLabel", {
              kind: kindLabel,
              identifier: card.identifier,
            })}
            onClick={onDismiss}
            className="absolute right-1.5 top-1.5 grid size-5 place-items-center rounded text-content-muted hover:bg-content/10 hover:text-content"
          >
            <X className="size-3" strokeWidth={2} />
          </button>
        ) : null}
      </div>
    </div>
  );
}

function InboxMiniLabel({ label }: { label: GithubLabel }) {
  const color = labelColor(label.color);
  return (
    <span className="inline-flex min-w-0 max-w-20 items-center gap-1 rounded bg-content/8 px-1.5 py-px text-[10px] text-content-secondary">
      {color ? (
        <span
          aria-hidden
          className="size-1.5 shrink-0 rounded-full"
          style={{ backgroundColor: color }}
        />
      ) : null}
      <span className="min-w-0 truncate">{label.name}</span>
    </span>
  );
}

function labelColor(value: string): string | null {
  const hex = value.trim().replace(/^#/, "");
  if (!/^[0-9a-fA-F]{6}$/.test(hex)) return null;
  return `#${hex}`;
}
