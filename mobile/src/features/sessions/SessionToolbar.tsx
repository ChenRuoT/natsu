import * as Clipboard from "expo-clipboard";
import * as Haptics from "expo-haptics";
import { router, Stack } from "expo-router";
import { useRef, useState } from "react";
import {
  Alert,
  Platform,
  Pressable,
  Text,
  TextInput,
  View,
} from "react-native";
import Svg, { Circle, Path } from "react-native-svg";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { checkoutSummary } from "@/features/workspace/checkoutSummary";
import type { SessionSummary } from "@/features/workspace/types";
import { useWorkspaceActions } from "@/features/workspace/WorkspaceProvider";
import { useT } from "@/i18n/i18n";
import { AccessibleModal } from "@/ui/AccessibleModal";
import { LiquidView } from "@/ui/LiquidView";
import { ChoiceMenu } from "@/ui/ChoiceMenu";
import { useContentWidth } from "@/ui/ContentPane";
import { themedStyles, useColors } from "@/ui/theme";

import { useSessionActions } from "./useSessionActions";

const failed = (title: string) => (reason: unknown) =>
  Alert.alert(title, reason instanceof Error ? reason.message : String(reason));

/** What the back button and the buttons on the right take of the header's
 *  width, with a little gap before them; the changes count's badge overlaps
 *  its button and takes none. Too little left for them and iOS drops a
 *  button rather than squeeze them. */
const HEADER_ITEMS = 210;
// A toolbar custom view cannot shrink when UIKit shares the bar with the
// system status controls. Keep long titles bounded even in a wide pane.
const MAX_TITLE_WIDTH = 280;

/**
 * A session's title on the left of the stack's header, beside the back button
 * rather than centred: its title over its project and branch, each cut short
 * before the buttons on the right.
 */
export function SessionTitle({
  title,
  subtitle,
  onClose,
}: {
  title: string;
  subtitle: string;
  /** Presented as a sheet: a close button before the title, in place of back. */
  onClose?: () => void;
}) {
  const styles = useStyles();
  const t = useT();
  const width = useContentWidth();
  const insets = useSafeAreaInsets();
  const titleWidth = Math.max(
    // Side controls already occupy the horizontal safe area. Reserve the
    // larger of that inset and the top-bar budget, rather than adding both.
    Math.min(
      width - Math.max(insets.left + insets.right, HEADER_ITEMS),
      MAX_TITLE_WIDTH,
    ),
    80,
  );
  if (Platform.OS === "android")
    return (
      <View style={styles.androidTitle}>
        <Text style={styles.name} numberOfLines={1} ellipsizeMode="tail">
          {title}
        </Text>
        <Text style={styles.meta} numberOfLines={1} ellipsizeMode="middle">
          {subtitle}
        </Text>
      </View>
    );
  return (
    <Stack.Toolbar placement="left">
      {onClose ? (
        <Stack.Toolbar.Button
          icon="xmark"
          accessibilityLabel={t("sessions.sessionToolbar.close")}
          onPress={onClose}
        />
      ) : null}
      <Stack.Toolbar.View hidesSharedBackground>
        <View style={[styles.title, { width: titleWidth }]}>
          <Text style={styles.name} numberOfLines={1}>
            {title}
          </Text>
          <Text style={styles.meta} numberOfLines={1}>
            {subtitle}
          </Text>
        </View>
      </Stack.Toolbar.View>
    </Stack.Toolbar>
  );
}

/**
 * A session's buttons on the right of the stack's header: its changes, which
 * open in a sheet to stage and commit, counted on the button as the desktop's
 * Changes tab is; then a menu with the desktop sidebar's actions for it.
 */
export function SessionToolbar({
  projectId,
  sessionId,
  session,
  worktreePath,
  harness,
  changed,
  changeStatus,
  unresolved = false,
  onSettings,
}: {
  projectId: string;
  sessionId: string;
  /** Unset until the session is in the catalog; its actions wait for it. */
  session: SessionSummary | undefined;
  worktreePath?: string;
  /** The composer's harness, which writes commit messages and pull requests. */
  harness?: string;
  /** Files changed in the session's working copy. */
  changed: number;
  changeStatus?: import("@/features/connection/useProjectChanges").ChangeStatus;
  unresolved?: boolean;
  onSettings: () => void;
}) {
  const { archiveSession, deleteSession, renameSession } = useWorkspaceActions();
  const { rename } = useSessionActions(() => {});
  const styles = useStyles();
  const colors = useColors();
  const t = useT();
  const menuTrigger = useRef<View>(null);
  const [renaming, setRenaming] = useState(false);
  const [name, setName] = useState("");
  const changesLabel =
    changed === 1
      ? t("sessions.sessionToolbar.changesOne", { count: changed })
      : t("sessions.sessionToolbar.changesOther", { count: changed });

  const openChanges = () =>
    router.push({
      pathname: "/changes",
      params: {
        projectId,
        ...(worktreePath ? { worktreePath } : {}),
        ...(harness ? { harness } : {}),
      },
    });

  const copyId = async () => {
    await Clipboard.setStringAsync(sessionId);
    void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
  };

  // Back to the project first, so the session isn't left on screen as it goes.
  const leaveAnd = (
    remove: (id: string) => Promise<void>,
    title: string,
    target: SessionSummary,
  ) => {
    router.back();
    remove(target.id).catch(failed(title));
  };
  const archive = (target: SessionSummary) =>
    Alert.alert(
      t("sessions.sessionToolbar.archiveTitle", { title: target.title }),
      t("sessions.sessionToolbar.archiveMessage"),
      [
        { text: t("sessions.sessionToolbar.cancel"), style: "cancel" },
        {
          text: t("sessions.sessionToolbar.archive"),
          isPreferred: true,
          onPress: () =>
            leaveAnd(
              archiveSession,
              t("sessions.sessionToolbar.archiveFailed"),
              target,
            ),
        },
      ],
    );
  const remove = (target: SessionSummary) =>
    Alert.alert(
      t("sessions.sessionToolbar.deleteTitle", { title: target.title }),
      t("sessions.sessionToolbar.deleteMessage"),
      [
        { text: t("sessions.sessionToolbar.cancel"), style: "cancel" },
        {
          text: t("sessions.sessionToolbar.delete"),
          style: "destructive",
          onPress: () =>
            leaveAnd(
              deleteSession,
              t("sessions.sessionToolbar.deleteFailed"),
              target,
            ),
        },
      ],
    );

  if (Platform.OS === "android")
    return (
      <View style={styles.androidToolbar}>
        <LiquidView borderRadius={24} innerStyle={styles.androidActions}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={changeStatus ? checkoutSummary(t, changeStatus, changed, !worktreePath && !unresolved) : changesLabel}
            accessibilityState={{ disabled: unresolved }}
            disabled={unresolved}
            onPress={openChanges}
            style={styles.androidButton}
          >
            <Svg width={24} height={24} viewBox="0 0 24 24">
              <Path
                d="M3 7h8M7 3v8M5 21 19 3M15 17h6"
                stroke={colors.content}
                strokeWidth={1.8}
                strokeLinecap="round"
              />
            </Svg>
          </Pressable>
          <ChoiceMenu
            triggerRef={menuTrigger}
            label={t("sessions.sessionToolbar.sessionActions")}
            title={t("sessions.sessionToolbar.sessionTitle")}
            sections={[
              [
                {
                  label: t("sessions.sessionToolbar.rename"),
                  icon: "edit",
                  disabled: !session,
                  onPress: () => {
                    if (session) {
                      setName(session.title);
                      setRenaming(true);
                    }
                  },
                },
                { label: t("sessions.sessionToolbar.copySessionId"), icon: "copy", onPress: () => void copyId() },
                { label: t("sessions.sessionToolbar.settings"), icon: "settings", onPress: onSettings },
              ],
              [
                {
                  label: t("sessions.sessionToolbar.archive"),
                  icon: "archive",
                  disabled: !session,
                  onPress: () => session && archive(session),
                },
                {
                  label: t("sessions.sessionToolbar.delete"),
                  icon: "trash",
                  destructive: true,
                  disabled: !session,
                  onPress: () => session && remove(session),
                },
              ],
            ]}
          >
            <View style={styles.androidButton}>
              <Svg width={24} height={24} viewBox="0 0 24 24">
                {[4, 12, 20].map((cx) => (
                  <Circle
                    key={cx}
                    cx={cx}
                    cy={12}
                    r={2}
                    fill={colors.content}
                  />
                ))}
              </Svg>
            </View>
          </ChoiceMenu>
        </LiquidView>
        {/* Keep the overhang outside both the pill and the button's clip bounds. */}
        {changed > 0 ? (
          <View pointerEvents="none" style={styles.badge}>
            <Text style={styles.badgeText}>{changed}</Text>
          </View>
        ) : null}
        {/* Alert.prompt is iOS-only; keep Android's restored Rename action usable. */}
        <AccessibleModal
          visible={renaming}
          returnFocusRef={menuTrigger}
          transparent
          animationType="fade"
          onRequestClose={() => setRenaming(false)}
          overlayStyle={styles.renameBackdrop}
          contentStyle={styles.renameDialog}
        >
          <Text accessibilityRole="header" style={styles.name}>
            {t("sessions.sessionToolbar.renameDialogTitle")}
          </Text>
          <TextInput
            accessibilityLabel={t("sessions.sessionToolbar.sessionName")}
            value={name}
            onChangeText={setName}
            autoFocus
            selectTextOnFocus
            style={styles.renameInput}
          />
          <View style={styles.renameActions}>
            <Pressable
              accessibilityRole="button"
              onPress={() => setRenaming(false)}
              style={styles.dialogButton}
            >
              <Text style={styles.name}>{t("sessions.sessionToolbar.cancel")}</Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityState={{ disabled: !name.trim() }}
              disabled={!name.trim()}
              style={styles.dialogButton}
              onPress={() => {
                setRenaming(false);
                if (session && name.trim() && name.trim() !== session.title)
                  void renameSession(session, name.trim()).catch(
                    failed(t("sessions.sessionToolbar.renameFailed")),
                  );
              }}
            >
              <Text style={styles.name}>{t("sessions.sessionToolbar.rename")}</Text>
            </Pressable>
          </View>
        </AccessibleModal>
      </View>
    );

  return (
    <Stack.Toolbar placement="right">
      <Stack.Toolbar.Button
        icon="plus.forwardslash.minus"
        accessibilityLabel={changesLabel}
        onPress={openChanges}
      >
        {changed > 0 ? (
          <Stack.Toolbar.Badge>{String(changed)}</Stack.Toolbar.Badge>
        ) : null}
      </Stack.Toolbar.Button>
      <Stack.Toolbar.Menu icon="ellipsis" accessibilityLabel={t("sessions.sessionToolbar.sessionActions")}>
        <Stack.Toolbar.MenuAction
          icon="pencil"
          disabled={!session}
          onPress={() => session && rename(session)}
        >
          {t("sessions.sessionToolbar.rename")}
        </Stack.Toolbar.MenuAction>
        <Stack.Toolbar.MenuAction
          icon="doc.on.doc"
          onPress={() => void copyId()}
        >
          {t("sessions.sessionToolbar.copySessionId")}
        </Stack.Toolbar.MenuAction>
        <Stack.Toolbar.MenuAction icon="gearshape" onPress={onSettings}>
          {t("sessions.sessionToolbar.settings")}
        </Stack.Toolbar.MenuAction>
        <Stack.Toolbar.Menu inline>
          <Stack.Toolbar.MenuAction
            icon="archivebox"
            disabled={!session}
            onPress={() => session && archive(session)}
          >
            {t("sessions.sessionToolbar.archive")}
          </Stack.Toolbar.MenuAction>
          <Stack.Toolbar.MenuAction
            icon="trash"
            destructive
            disabled={!session}
            onPress={() => session && remove(session)}
          >
            {t("sessions.sessionToolbar.delete")}
          </Stack.Toolbar.MenuAction>
        </Stack.Toolbar.Menu>
      </Stack.Toolbar.Menu>
    </Stack.Toolbar>
  );
}

const useStyles = themedStyles((colors) => ({
  androidTitle: {
    flexShrink: 1,
    minWidth: 0,
    maxWidth: "100%",
  },
  // Reserve the badge's overhang inside the native header's measured bounds.
  androidToolbar: { paddingTop: 6 },
  androidActions: {
    flexDirection: "row",
    alignItems: "center",
    flexShrink: 0,
    borderRadius: 24,
  },
  androidButton: {
    width: 40,
    height: 44,
    alignItems: "center",
    justifyContent: "center",
  },
  badge: {
    position: "absolute",
    top: 0,
    right: 40,
    minWidth: 20,
    minHeight: 20,
    paddingHorizontal: 4,
    borderRadius: 10,
    backgroundColor: "#ff3b30",
    alignItems: "center",
    justifyContent: "center",
  },
  badgeText: { color: "#ffffff", fontSize: 12, fontWeight: "600" },
  renameBackdrop: {
    flex: 1,
    justifyContent: "center",
    padding: 24,
    backgroundColor: "rgba(0,0,0,0.4)",
  },
  renameDialog: {
    borderRadius: 20,
    padding: 20,
    gap: 16,
    backgroundColor: colors.sheet,
  },
  renameInput: {
    color: colors.content,
    backgroundColor: colors.fill,
    borderRadius: 8,
    padding: 12,
    fontSize: 16,
  },
  renameActions: { flexDirection: "row", justifyContent: "flex-end", gap: 8 },
  dialogButton: { padding: 12 },
  // Pulled back over the gap iOS leaves between bar items, to sit close to
  // the back button.
  title: {
    marginLeft: -8,
  },
  name: {
    color: colors.content,
    fontSize: 17,
    fontWeight: "700",
  },
  meta: {
    color: colors.muted,
    fontSize: 13,
  },
}));
