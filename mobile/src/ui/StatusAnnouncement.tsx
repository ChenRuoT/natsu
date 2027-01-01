import { useEffect, useRef, type ReactNode } from "react";
import * as RN from "react-native";
import type {
  ActivityIndicatorProps,
  TextProps,
  ViewProps,
} from "react-native";

import { useT } from "@/i18n/i18n";

export type StatusPoliteness = "polite" | "assertive";

export type AnnounceStatusOptions = {
  /**
   * Set true when the same status text is rendered inside a node with
   * `accessibilityLiveRegion` so Android TalkBack does not speak it twice.
   */
  hasLiveRegion?: boolean;
  /**
   * Debounce imperative announcements (e.g. search/filter empty states) so
   * rapid typing does not interrupt keyboard echo. Defaults to `0`.
   */
  debounceMs?: number;
  /**
   * Delay imperative announcements (e.g. loading indicators) so brief
   * transient states that unmount quickly do not speak stale status.
   * Defaults to `0`.
   */
  delayMs?: number;
  /**
   * Optional key that resets a pending debounce/delay timer even when the
   * rendered status message string itself stays identical (e.g. continued
   * typing while a search result remains empty).
   */
  resetKey?: unknown;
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
  const debounceMs = options?.debounceMs ?? 0;
  const delayMs = options?.delayMs ?? 0;
  const waitMs = Math.max(0, debounceMs, delayMs);
  const resetKey = options?.resetKey;
  const lastAnnounced = useRef<string | null>(null);
  const normalized = message?.trim() || null;

  useEffect(() => {
    if (!normalized) {
      lastAnnounced.current = null;
      return;
    }
    if (lastAnnounced.current === normalized) return;

    if (hasLiveRegion && getPlatformOS() === "android") {
      lastAnnounced.current = normalized;
      return;
    }

    if (waitMs > 0) {
      const timer = setTimeout(() => {
        lastAnnounced.current = normalized;
        announceImperatively(normalized);
      }, waitMs);
      return () => clearTimeout(timer);
    }

    lastAnnounced.current = normalized;
    announceImperatively(normalized);
  }, [normalized, hasLiveRegion, waitMs, resetKey]);
}

export type StatusBannerProps = Omit<ViewProps, "accessibilityLiveRegion"> & {
  /** Status text announced on iOS when it changes to a new non-empty string. */
  message?: string | null;
  politeness?: StatusPoliteness;
  debounceMs?: number;
  delayMs?: number;
  resetKey?: unknown;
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
  debounceMs,
  delayMs,
  resetKey,
  children,
  ...rest
}: StatusBannerProps) {
  useAnnounceStatus(message, {
    hasLiveRegion: true,
    debounceMs,
    delayMs,
    resetKey,
  });
  const NativeView = RN.View;
  return (
    <NativeView {...rest} accessibilityLiveRegion={politeness}>
      {children}
    </NativeView>
  );
}

export type StatusMessageProps = Omit<TextProps, "accessibilityLiveRegion"> & {
  /**
   * Explicit announcement text. Defaults to `children` when it is a string or
   * number so inline error and empty-state `<Text>` nodes can migrate in place.
   */
  message?: string | null;
  /**
   * Defaults to `"assertive"` (ARIA19) for inline errors; pass `"polite"`
   * (ARIA22) for search empty states and non-blocking status hints.
   */
  politeness?: StatusPoliteness;
  debounceMs?: number;
  delayMs?: number;
  resetKey?: unknown;
};

/**
 * Live-region text primitive for inline errors and empty search/filter states.
 * Preserves the exact `Text` layout and style without adding wrapper views,
 * uses `accessibilityLiveRegion` on Android, and pairs with `useAnnounceStatus`
 * on iOS without double speech.
 */
export function StatusMessage({
  message,
  politeness = "assertive",
  debounceMs,
  delayMs,
  resetKey,
  children,
  ...rest
}: StatusMessageProps) {
  const announced =
    message !== undefined
      ? message
      : typeof children === "string" || typeof children === "number"
        ? String(children)
        : null;
  useAnnounceStatus(announced, {
    hasLiveRegion: true,
    debounceMs,
    delayMs,
    resetKey,
  });
  const NativeText = RN.Text;
  return (
    <NativeText {...rest} accessibilityLiveRegion={politeness}>
      {children}
    </NativeText>
  );
}

export type LoadingIndicatorProps = ActivityIndicatorProps & {
  /** Localized accessible label; defaults to `t("common.loading")`. */
  label?: string;
  /**
   * Whether to politely announce loading progress after `delayMs`. Defaults to
   * `true`; set `false` when adjacent live text already announces the status.
   */
  announce?: boolean;
  /** Delay in ms before announcing loading progress. Defaults to `300`. */
  delayMs?: number;
};

/**
 * Accessible standalone loading spinner. Sets `accessibilityRole="progressbar"`
 * with a localized label and politely announces progress after `delayMs` (300ms
 * by default) so brief loads that unmount quickly do not speak stale status.
 */
export function LoadingIndicator({
  label,
  announce = true,
  delayMs = 300,
  accessible = true,
  accessibilityLabel,
  accessibilityRole = "progressbar",
  ...rest
}: LoadingIndicatorProps) {
  const t = useT();
  const resolvedLabel = accessibilityLabel ?? label ?? t("common.loading");
  useAnnounceStatus(announce ? resolvedLabel : null, {
    hasLiveRegion: false,
    delayMs,
  });
  const NativeActivityIndicator = RN.ActivityIndicator;
  return (
    <NativeActivityIndicator
      {...rest}
      accessible={accessible}
      accessibilityRole={accessibilityRole}
      accessibilityLabel={resolvedLabel}
    />
  );
}
