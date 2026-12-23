import { useContext, useId } from "react";
import { NativePopupHost } from "../../../shared/ui/NativePopupHost";
import type { ComponentPropsWithoutRef } from "react";
import { FolderTree, GitBranch } from "../../../shared/ui/icons";
import { useT } from "../../../shared/i18n/i18n";

type Props = Omit<
  ComponentPropsWithoutRef<"button">,
  "children" | "className" | "aria-label" | "aria-labelledby"
> & {
  label: string;
  loading?: boolean;
  loadingLabel?: string;
  contextDescription?: string;
  worktree?: boolean;
  dimWhenDisabled?: boolean;
};

/** Keep working-copy and branch modes visually identical in the composer. */
export function GitPickerTrigger({
  label,
  loading = false,
  loadingLabel,
  contextDescription,
  worktree = false,
  dimWhenDisabled = true,
  "aria-describedby": ariaDescribedBy,
  ...props
}: Props) {
  const host = useContext(NativePopupHost);
  const t = useT();
  const descriptionId = useId();
  if (host) return null;
  const Icon = worktree ? FolderTree : GitBranch;
  const describedBy =
    [ariaDescribedBy, contextDescription ? descriptionId : undefined]
      .filter(Boolean)
      .join(" ") || undefined;
  return (
    <>
      <button
        type="button"
        {...props}
        aria-label={loading ? (loadingLabel ?? label) : undefined}
        aria-describedby={describedBy}
        className={`-ml-1.5 flex h-6 min-w-0 max-w-64 items-center gap-1.5 rounded-md px-1.5 text-[12px] text-content/55 hover:bg-content/8 hover:text-content aria-expanded:bg-content/8 aria-expanded:text-content disabled:hover:bg-transparent disabled:hover:text-content/55 active:scale-[0.97] ${dimWhenDisabled ? "disabled:opacity-40" : ""}`}
      >
        <Icon className="size-3.5 shrink-0" />
        <span className="relative min-w-0 flex-1 truncate">
          {loading ? (
            <>
              {/* Reserve the same line box while the current branch loads. */}
              <span aria-hidden="true" className="invisible">
                main
              </span>
              <span className="absolute inset-x-0 top-1/2 h-1.5 -translate-y-1/2 rounded-full bg-current opacity-50" />
            </>
          ) : (
            label
          )}
        </span>
        {worktree && (
          <span className="shrink-0 rounded bg-content/8 px-1 text-[10px] text-content/45">
            {t("scm.gitPickerTrigger.worktreeBadge")}
          </span>
        )}
      </button>
      {contextDescription ? (
        <span id={descriptionId} className="sr-only">
          {contextDescription}
        </span>
      ) : null}
    </>
  );
}
