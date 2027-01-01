import { Text, View } from "react-native";
import { formatCount, useDiffTheme } from "@/features/changes/diffTheme";
import type { ChangeStatus } from "@/features/connection/useProjectChanges";
import { useT } from "@/i18n/i18n";
import { ChoiceMenu } from "@/ui/ChoiceMenu";
import { Icon } from "@/ui/Icon";
import { useColors } from "@/ui/theme";
import { checkoutSummary } from "./checkoutSummary";
import type { ChangedFile, Worktree } from "./types";
import type { Workspace } from "./WorkspaceMenu";
export type { Workspace } from "./WorkspaceMenu";

export function WorkspaceMenu({
  value,
  worktrees,
  onChange,
  branch,
  checkoutBranch,
  files,
  status,
  onOpenChanges,
}: {
  value: Workspace;
  worktrees: Worktree[];
  onChange: (value: Workspace) => void;
  branch: string;
  checkoutBranch?: string;
  files: ChangedFile[];
  status: ChangeStatus;
  loading: boolean;
  onOpenChanges: () => void;
}) {
  const t = useT();
  return (
    <ChoiceMenu
      style={{ maxWidth: "100%", flexShrink: 1 }}
      label={[t("workspace.workspaceMenuAndroid.triggerLabel", { branch }),
        checkoutSummary(t, status, files.length, value.mode === "current")].join(" · ")}
      actions={[
        {
          label: checkoutBranch
            ? t("workspace.workspaceMenuAndroid.currentCheckoutBranch", { branch: checkoutBranch })
            : t("workspace.workspaceMenuAndroid.currentCheckout"),
          selected: value.mode === "current",
          onPress: () => onChange({ mode: "current" }),
        },
        {
          label: t("workspace.workspaceMenuAndroid.newWorktree"),
          selected: value.mode === "worktree",
          onPress: () => onChange({ mode: "worktree" }),
        },
        ...worktrees.map((worktree) => ({
          label: `${worktree.name} — ${worktree.path}`,
          selected:
            value.mode === "existing" && value.worktree.path === worktree.path,
          onPress: () => onChange({ mode: "existing", worktree }),
        })),
        {
          label: t("workspace.workspaceMenuAndroid.viewChanges"),
          disabled: value.mode === "worktree",
          onPress: onOpenChanges,
        },
      ]}
    >
      <View style={{ padding: 8, maxWidth: "100%" }}>
        <WorkspaceLine
          current={value.mode === "current"}
          branch={branch}
          files={files}
          status={status}
        />
      </View>
    </ChoiceMenu>
  );
}
export function WorkspaceLine({
  current,
  branch,
  files,
  status,
}: {
  current: boolean;
  branch: string;
  files: ChangedFile[];
  status: ChangeStatus;
}) {
  const t = useT();
  const colors = useColors();
  const diff = useDiffTheme();
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 6,
        flexShrink: 1,
        maxWidth: "100%",
        minWidth: 0,
      }}
    >
      <Icon
        name={current ? "folder" : "branch"}
        size={14}
        color={colors.muted}
      />
      <Text
        numberOfLines={1}
        ellipsizeMode="middle"
        accessibilityLabel={branch}
        style={{
          color: colors.content,
          flexShrink: 1,
          minWidth: 0,
          maxWidth: 160,
        }}
      >
        {branch}
      </Text>
      <Text numberOfLines={2} style={{ color: colors.content, flexShrink: 1 }}>
        {checkoutSummary(t, status, files.length, current)}
      </Text>
      {status === "changed" && files.length > 0 ? (
        <>
          <Text numberOfLines={1} style={{ color: diff.add.fg, flexShrink: 0 }}>
            +{formatCount(files.reduce((n, f) => n + f.additions, 0))}
          </Text>
          <Text numberOfLines={1} style={{ color: diff.del.fg, flexShrink: 0 }}>
            -{formatCount(files.reduce((n, f) => n + f.deletions, 0))}
          </Text>
        </>
      ) : null}
    </View>
  );
}
