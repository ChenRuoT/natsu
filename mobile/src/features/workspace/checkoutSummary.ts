import type { ChangeStatus } from "@/features/connection/useProjectChanges";
import type { TFunction } from "@/i18n/i18n";

/** File totals cover the whole working copy, including other sessions. */
export function checkoutSummary(t: TFunction, status: ChangeStatus, count: number, current: boolean) {
  const scope = current ? t("workspace.workspaceMenuAndroid.checkout") : t("workspace.workspaceMenuAndroid.worktree");
  const text = status === "loading" ? t("workspace.workspaceMenuAndroid.loadingChanges")
    : status === "failed" ? t("workspace.workspaceMenuAndroid.failed")
    : status === "stale" ? t("workspace.workspaceMenuAndroid.stale")
    : status === "plain" ? t("workspace.workspaceMenuAndroid.noRepository")
    : status === "clean" || (status === "changed" && count > 0)
      ? count === 1 ? t("workspace.workspaceMenuAndroid.oneFile")
        : t("workspace.workspaceMenuAndroid.fileCount", { count })
      : t("workspace.workspaceMenuAndroid.unmeasured");
  return `${scope} · ${text}`;
}
