import { useEffect, useState } from "react";
import { Pressable, Text, View } from "react-native";
import Animated, {
  Easing,
  useAnimatedStyle,
  useSharedValue,
  withRepeat,
  withTiming,
} from "react-native-reanimated";

import { useSessionLayout } from "@/features/sessions/SessionScreen";
import { useT } from "@/i18n/i18n";
import { LiquidView } from "@/ui/LiquidView";
import { pillStyles } from "@/ui/pills";
import { StatusBanner, useAnnounceStatus } from "@/ui/StatusAnnouncement";
import { withAlpha, themedStyles, useColors } from "@/ui/theme";

import type { SyncState } from "@/features/workspace/watchRecovery";
import { useConnectionActions, useConnectionState } from "./ConnectionProvider";

/** The desktop can't be reached: a poll failed and none has since succeeded. */
export function useOffline() {
  const connection = useConnectionState();
  // `connected` starts false before the first poll; only a failed one counts.
  return !!connection.pairing && !connection.connected && !!connection.error;
}

/**
 * Errors other than losing the desktop, like a conversation that failed to
 * load, as a quiet line under the header. Losing the desktop shows in the
 * composer instead, and under the project's worktree line.
 */
export function ConnectionNotice({
  error, sync, retry,
}: {
  error?: string | null;
  sync?: SyncState;
  retry?: () => void;
}) {
  const styles = useStyles();
  const offline = useOffline();
  const { top, notice } = useSessionLayout();
  const t = useT();
  const stale = sync === "stale";
  const message = error || (stale ? t("workspace.connectionNotice.stale") : null);
  const checking = sync === "checking" && !error;
  useAnnounceStatus(offline ? null : message, { hasLiveRegion: true });
  // Keep the Android measurement view mounted. It reports zero height when
  // the notice goes away, including when the composer takes over offline.
  const visible = !offline && (!!message || checking);
  if (!notice && !visible) return null;
  const actionable = retry && (stale || !!error);
  return (
    <View
      pointerEvents="box-none"
      style={[
        styles.region,
        { top: notice?.top ?? top },
        notice && visible && styles.androidRegion,
        notice && visible && { paddingTop: notice.fade },
      ]}
      onLayout={notice ? (event) => notice.setHeight(event.nativeEvent.layout.height) : undefined}
    >
      {offline ? null : checking ? (
        <Checking compact={!!notice} />
      ) : message ? (
        <Pressable
          style={[styles.inline, notice && styles.androidRetry]}
          disabled={!actionable}
          accessibilityRole={actionable ? "button" : "text"}
          accessibilityLiveRegion={error ? "assertive" : "polite"}
          onPress={retry}
        >
          <Text style={styles.inlineText} numberOfLines={2}>{message}</Text>
          {actionable ? <Text style={styles.retry}>{t("workspace.connectionNotice.retry")}</Text> : null}
        </Pressable>
      ) : null}
    </View>
  );
}

// Android may reveal a cached page before a delayed notice could mark it.
function Checking({ compact }: { compact: boolean }) {
  const [delayed, setDelayed] = useState(false);
  const styles = useStyles();
  const t = useT();
  const checkingLabel = t("workspace.connectionNotice.checking");
  useEffect(() => {
    if (compact) return;
    const timer = setTimeout(() => setDelayed(true), 300);
    return () => clearTimeout(timer);
  }, [compact]);
  return compact || delayed ? (
    <StatusBanner
      message={checkingLabel}
      politeness="polite"
      pointerEvents="none"
      style={[styles.inline, compact && styles.compact]}
    >
      <Text style={styles.inlineText}>{checkingLabel}</Text>
    </StatusBanner>
  ) : null;
}

/** How long one pulse of the reconnecting dot takes. */
const PULSE_MS = 1400;

/**
 * A small capsule in place of the worktree line while the desktop can't be
 * reached: a red dot pulsing out like a recording light, and that the app
 * keeps trying. Tapping it tries again at once. Nothing when connected.
 */
export function ReconnectingStatus() {
  const colors = useColors();
  const styles = useStyles();
  const offline = useOffline();
  const { refresh } = useConnectionActions();
  const t = useT();
  const reconnectingLabel = t("workspace.connectionNotice.reconnectingLabel");
  useAnnounceStatus(offline ? reconnectingLabel : null, { hasLiveRegion: true });
  if (!offline) return null;
  return (
    // Glass, as the header's buttons are, faintly red.
    <LiquidView
      accessibilityLabel={reconnectingLabel}
      accessibilityLiveRegion="polite"
      // A failed try shows as staying offline.
      onPress={() => void refresh().catch(() => {})}
      pressedScale={1.04}
      tintColor={withAlpha(colors.deletions, 0.12)}
      innerStyle={styles.status}
    >
      <PulsingDot />
      <Text style={styles.statusLabel} numberOfLines={1}>
        {t("workspace.connectionNotice.reconnecting")}
      </Text>
    </LiquidView>
  );
}

/** A red dot pulsing out like a recording light. */
export function PulsingDot() {
  const styles = useStyles();
  const pulse = useSharedValue(0);
  useEffect(() => {
    pulse.set(
      withRepeat(
        withTiming(1, { duration: PULSE_MS, easing: Easing.out(Easing.cubic) }),
        -1,
      ),
    );
  }, [pulse]);
  // A ring grows out of the dot and fades, while the dot dims and comes back.
  const ring = useAnimatedStyle(() => ({
    opacity: 0.6 * (1 - pulse.get()),
    transform: [{ scale: 1 + pulse.get() * 1.6 }],
  }));
  const dot = useAnimatedStyle(() => ({
    opacity: 0.55 + 0.45 * Math.abs(Math.cos(pulse.get() * Math.PI)),
  }));
  return (
    <View style={styles.dotBox}>
      <Animated.View style={[styles.dot, ring]} />
      <Animated.View style={[styles.dot, dot]} />
    </View>
  );
}

const DOT = 7;

const useStyles = themedStyles((colors) => ({
  // Matches the compact line under the header at 100% scale, while expanding
  // smoothly under larger system font sizes without clipping text.
  status: {
    ...pillStyles.compact,
    gap: 7,
    paddingLeft: 9,
    paddingRight: 11,
  },
  statusLabel: {
    color: colors.deletions,
    fontSize: 12,
    lineHeight: 15,
    fontWeight: "600",
  },
  dotBox: {
    width: DOT,
    height: DOT,
  },
  dot: {
    position: "absolute",
    width: DOT,
    height: DOT,
    borderRadius: DOT / 2,
    backgroundColor: colors.deletions,
  },
  region: {
    position: "absolute",
    zIndex: 5,
    left: 20,
    right: 20,
  },
  // Scrolled text continues behind the header. Cover it all the way to
  // the sides of the notice, including when larger type wraps to two lines.
  androidRegion: {
    left: 0,
    right: 0,
    paddingHorizontal: 20,
    backgroundColor: colors.background,
  },
  inline: {
    paddingHorizontal: 12,
    paddingVertical: 8,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    borderRadius: 12,
    backgroundColor: colors.sheet,
  },
  compact: {
    alignSelf: "center",
    paddingVertical: 0,
    minHeight: 20,
  },
  androidRetry: { minHeight: 48 },
  retry: { color: colors.accent, fontWeight: "600", fontSize: 13 },
  inlineText: {
    flexShrink: 1,
    color: colors.muted,
    fontSize: 13,
  },
}));
