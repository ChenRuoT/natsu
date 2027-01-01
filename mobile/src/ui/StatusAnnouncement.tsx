import { useEffect, useRef, type ReactNode } from "react";
import * as RN from "react-native";
import { View, type ViewProps } from "react-native";

export type StatusPoliteness = "polite" | "assertive";

export type AnnounceStatusOptions = {
  /**
   * Set true when the same status text is rendered inside a node with
   * `accessibilityLiveRegion` so Android TalkBack does not speak it twice.
   */
  hasLiveRegion?: boolean;
};

function getPlatformOS(): string | undefined {
  try {
    return RN.Platform?.OS;
  } catch {
    return undefined;
  }
}

function announceImperatively(message: string) {
  try {
    RN.AccessibilityInfo?.announceForAccessibility?.(message);
  } catch {
    // Partial react-native mocks in unit tests may omit AccessibilityInfo.
  }
}

/**
 * Announces status text changes to screen readers without moving focus.
 *
 * React Native's `accessibilityLiveRegion` works on Android TalkBack but is
 * ignored on iOS VoiceOver. When `hasLiveRegion` is true, Android is left to
 * the live-region node while iOS announces imperatively via
 * `AccessibilityInfo.announceForAccessibility`. When `hasLiveRegion` is false,
 * both platforms announce imperatively.
 *
 * Tracks the last announced message so re-renders do not repeat speech, and
 * clears when the message becomes empty so a subsequent identical status can
 * be announced again.
 */
export function useAnnounceStatus(
  message: string | null | undefined,
  options?: AnnounceStatusOptions,
) {
  const hasLiveRegion = options?.hasLiveRegion ?? false;
  const lastAnnounced = useRef<string | null>(null);
  const normalized = message?.trim() || null;

  useEffect(() => {
    if (!normalized) {
      lastAnnounced.current = null;
      return;
    }
    if (lastAnnounced.current === normalized) return;
    lastAnnounced.current = normalized;

    if (hasLiveRegion && getPlatformOS() === "android") return;
    announceImperatively(normalized);
  }, [normalized, hasLiveRegion]);
}

export type StatusBannerProps = Omit<ViewProps, "accessibilityLiveRegion"> & {
  /** Status text announced on iOS when it changes to a new non-empty string. */
  message?: string | null;
  politeness?: StatusPoliteness;
  children: ReactNode;
};

/**
 * Live-region container for dynamic status and error banners. Applies
 * `accessibilityLiveRegion` for Android TalkBack and pairs it with
 * `useAnnounceStatus` so iOS VoiceOver announces changes without double speech
 * on Android.
 */
export function StatusBanner({
  message,
  politeness = "polite",
  children,
  ...rest
}: StatusBannerProps) {
  useAnnounceStatus(message, { hasLiveRegion: true });
  return (
    <View {...rest} accessibilityLiveRegion={politeness}>
      {children}
    </View>
  );
}
