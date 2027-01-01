import { useRef, useState } from "react";
import { Alert, Platform, Pressable, ScrollView, StyleSheet, Text, useWindowDimensions, View } from "react-native";
import Animated, { FadeIn, FadeOut } from "react-native-reanimated";

import { useOffline } from "@/features/connection/ConnectionNotice";
import { errorText } from "@/features/connection/linkErrors";
import type { ApprovalDecision, ApprovalPrompt } from "@/features/workspace/types";
import { useWorkspaceActions } from "@/features/workspace/WorkspaceProvider";
import { t as tNow, useT } from "@/i18n/i18n";
import { Icon } from "@/ui/Icon";
import { LiquidView } from "@/ui/LiquidView";
import { radii, themedStyles, useColors } from "@/ui/theme";

/** As the question card's, so the two line up over the composer. */
const MARGIN = 12;
const BODY_MAX = 320;
const BODY_SHARE = 0.35;

/**
 * What an agent waits to be allowed to do, over the composer: all of it, then
 * Allow once or Deny. Allow is there only when the whole request reached the
 * phone and the computer can allow it just once, and works only once its end
 * has been on screen. Denying one doesn't stop the turn.
 * Several waiting requests show one at a time, and any can be decided first.
 */
export function ApprovalCard({
  conversationId,
  approvals,
}: {
  conversationId: string;
  approvals: ApprovalPrompt[];
}) {
  const styles = useStyles();
  const colors = useColors();
  const t = useT();
  const offline = useOffline();
  const { height } = useWindowDimensions();
  const { decideApproval } = useWorkspaceActions();
  // By instance, so the card stays on its request as others come and go.
  const [shown, setShown] = useState<string | null>(null);
  const [sending, setSending] = useState<ReadonlySet<string>>(new Set());
  // Read at once by a second tap, before the disabled buttons are drawn.
  const sent = useRef(new Set<string>());
  // How each request is laid out, and the layout its end was seen in. A new
  // layout, as after a rotation or a font change, can hide the end again.
  const [layouts, setLayouts] = useState<Record<string, { now: string; read?: string }>>({});

  const index = Math.max(0, approvals.findIndex((entry) => entry.instance === shown));
  const approval = approvals[index];
  if (!approval) return null;
  const { instance, complete, allowOnce } = approval;
  const allowable = complete === true && allowOnce === true;
  const disabled = offline || sending.has(instance);
  const layout = layouts[instance];
  const read = !!layout && layout.read === layout.now;
  const allowDisabled = disabled || !read;

  const decide = async (decision: ApprovalDecision) => {
    if (sent.current.has(instance)) return;
    sent.current.add(instance);
    setSending(new Set(sent.current));
    try {
      await decideApproval(conversationId, instance, decision);
    } catch (reason) {
      Alert.alert(tNow("sessions.approvalCard.notApplied"), errorText(reason));
    } finally {
      sent.current.delete(instance);
      setSending(new Set(sent.current));
    }
  };

  return (
    <Animated.View entering={FadeIn.duration(180)} exiting={FadeOut.duration(180)} style={styles.card}>
      <LiquidView fill row={false} borderRadius={radii.card} style={StyleSheet.absoluteFill}>
        <View />
      </LiquidView>
      <View style={styles.header}>
        <Icon name="lock" size={14} color={colors.muted} />
        <Text style={styles.heading} numberOfLines={1}>
          {t("sessions.approvalCard.heading")}
        </Text>
        {approvals.length > 1 ? (
          <>
            <Text style={styles.meta}>
              {t("sessions.approvalCard.progress", { current: index + 1, total: approvals.length })}
            </Text>
            <Pressable
              accessibilityRole="button"
              hitSlop={8}
              onPress={() => setShown(approvals[(index + 1) % approvals.length].instance)}
              style={({ pressed }) => pressed && styles.pressed}
            >
              <Text style={styles.next}>{t("sessions.approvalCard.next")}</Text>
            </Pressable>
          </>
        ) : null}
      </View>
      <ApprovalBody
        key={instance}
        approval={approval}
        maxHeight={Math.min(BODY_MAX, height * BODY_SHARE)}
        onView={(now, atEnd) =>
          setLayouts((previous) => {
            const before = previous[instance];
            const next = { now, read: atEnd ? now : before?.read };
            return before?.now === next.now && before.read === next.read
              ? previous
              : { ...previous, [instance]: next };
          })
        }
      />
      {allowable ? (
        layout && !read ? <Text style={styles.meta}>{t("sessions.approvalCard.scrollToEnd")}</Text> : null
      ) : (
        <Text style={styles.meta}>
          {t(complete === true ? "sessions.approvalCard.noAllowOnce" : "sessions.approvalCard.incomplete")}
        </Text>
      )}
      <View style={styles.footer}>
        <Pressable
          accessibilityRole="button"
          accessibilityState={{ disabled }}
          disabled={disabled}
          onPress={() => void decide("deny")}
          style={({ pressed }) => [styles.button, styles.deny, disabled && styles.disabled, pressed && styles.pressed]}
        >
          <Text style={styles.denyLabel}>{t("sessions.approvalCard.deny")}</Text>
        </Pressable>
        {allowable ? (
          <Pressable
            accessibilityRole="button"
            accessibilityState={{ disabled: allowDisabled }}
            disabled={allowDisabled}
            onPress={() => void decide("allow")}
            style={({ pressed }) => [styles.button, styles.allow, allowDisabled && styles.disabled, pressed && styles.pressed]}
          >
            <Text style={styles.allowLabel}>{t("sessions.approvalCard.allowOnce")}</Text>
          </Pressable>
        ) : null}
      </View>
    </Animated.View>
  );
}

/** The request itself. Says how it is laid out, and whether its end shows. */
function ApprovalBody({
  approval,
  maxHeight,
  onView,
}: {
  approval: ApprovalPrompt;
  maxHeight: number;
  onView: (layout: string, atEnd: boolean) => void;
}) {
  const styles = useStyles();
  const view = useRef({ height: 0, content: 0, offset: 0 });
  const update = (change: Partial<typeof view.current>) => {
    const { height, content, offset } = Object.assign(view.current, change);
    // Both are needed: until then nothing says the end is on screen.
    if (height > 0 && content > 0)
      onView(`${Math.round(height)}/${Math.round(content)}`, offset + height >= content - 1);
  };
  return (
    <ScrollView
      style={[styles.body, { maxHeight }]}
      contentContainerStyle={styles.bodyContent}
      keyboardShouldPersistTaps="handled"
      scrollEventThrottle={16}
      onLayout={({ nativeEvent }) => update({ height: nativeEvent.layout.height })}
      onContentSizeChange={(_, content) => update({ content })}
      onScroll={({ nativeEvent }) => update({ offset: nativeEvent.contentOffset.y })}
    >
      <Text style={styles.title}>{approval.title}</Text>
      {approval.detail ? (
        <Text style={styles.detail} selectable>
          {approval.detail}
        </Text>
      ) : null}
    </ScrollView>
  );
}

const useStyles = themedStyles((colors) => ({
  card: {
    marginHorizontal: MARGIN,
    marginBottom: 8,
    paddingHorizontal: 16,
    paddingVertical: 12,
    gap: 8,
  },
  header: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  heading: {
    flex: 1,
    color: colors.muted,
    fontSize: 13,
  },
  meta: {
    color: colors.muted,
    fontSize: 12,
    lineHeight: 16,
  },
  next: {
    marginLeft: 6,
    color: colors.content,
    fontSize: 13,
  },
  body: {
    flexGrow: 0,
  },
  bodyContent: {
    gap: 6,
  },
  title: {
    color: colors.content,
    fontSize: 15,
    fontWeight: "500",
    lineHeight: 20,
  },
  detail: {
    color: colors.content,
    fontFamily: Platform.select({ ios: "Menlo", default: "monospace" }),
    fontSize: 12,
    lineHeight: 17,
  },
  footer: {
    flexDirection: "row",
    justifyContent: "flex-end",
    gap: 10,
  },
  button: {
    minHeight: 34,
    paddingHorizontal: 16,
    borderRadius: radii.pill,
    alignItems: "center",
    justifyContent: "center",
  },
  deny: {
    borderWidth: StyleSheet.hairlineWidth,
    borderColor: colors.stroke,
  },
  denyLabel: {
    color: colors.content,
    fontSize: 14,
  },
  allow: {
    backgroundColor: colors.content,
  },
  allowLabel: {
    color: colors.inverse,
    fontSize: 14,
    fontWeight: "600",
  },
  disabled: {
    opacity: 0.4,
  },
  pressed: {
    opacity: 0.6,
  },
}));
