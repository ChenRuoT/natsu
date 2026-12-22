import { useRef, useState } from "react";
import { Alert, Platform, Pressable, ScrollView, StyleSheet, Text, useWindowDimensions, View } from "react-native";
import Animated, { FadeIn, FadeOut } from "react-native-reanimated";

import { useOffline } from "@/features/connection/ConnectionNotice";
import { errorText } from "@/features/connection/linkErrors";
import type { ApprovalDecision, ApprovalPrompt } from "@/features/workspace/types";
import { useWorkspace } from "@/features/workspace/WorkspaceProvider";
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
 * Allow once or Deny. Allow is there only when the whole request is on screen
 * and the computer can allow it just once. Denying one doesn't stop the turn.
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
  const { decideApproval } = useWorkspace();
  // By instance, so the card stays on its request as others come and go.
  const [shown, setShown] = useState<string | null>(null);
  const [sending, setSending] = useState<ReadonlySet<string>>(new Set());
  // Read at once by a second tap, before the disabled buttons are drawn.
  const sent = useRef(new Set<string>());

  const index = Math.max(0, approvals.findIndex((entry) => entry.instance === shown));
  const approval = approvals[index];
  if (!approval) return null;
  const { instance, complete, allowOnce } = approval;
  const allowable = complete === true && allowOnce === true;
  const disabled = offline || sending.has(instance);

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
      <ScrollView
        key={instance}
        style={[styles.body, { maxHeight: Math.min(BODY_MAX, height * BODY_SHARE) }]}
        contentContainerStyle={styles.bodyContent}
        keyboardShouldPersistTaps="handled"
      >
        <Text style={styles.title}>{approval.title}</Text>
        {approval.detail ? (
          <Text style={styles.detail} selectable>
            {approval.detail}
          </Text>
        ) : null}
      </ScrollView>
      {allowable ? null : (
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
            accessibilityState={{ disabled }}
            disabled={disabled}
            onPress={() => void decide("allow")}
            style={({ pressed }) => [styles.button, styles.allow, disabled && styles.disabled, pressed && styles.pressed]}
          >
            <Text style={styles.allowLabel}>{t("sessions.approvalCard.allowOnce")}</Text>
          </Pressable>
        ) : null}
      </View>
    </Animated.View>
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
    height: 34,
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
