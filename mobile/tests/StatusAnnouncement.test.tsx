import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  LoadingIndicator,
  StatusBanner,
  StatusMessage,
  useAnnounceStatus,
  type StatusPoliteness,
} from "@/ui/StatusAnnouncement";

const runtime = vi.hoisted(() => ({
  os: "ios" as "ios" | "android",
  announce: vi.fn(),
  viewProps: {} as { accessibilityLiveRegion?: string; style?: unknown },
  textProps: {} as { accessibilityLiveRegion?: string; style?: unknown },
  indicatorProps: {} as {
    accessible?: boolean;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityLiveRegion?: string;
    color?: string;
  },
}));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return runtime.os;
    },
  },
  AccessibilityInfo: {
    announceForAccessibility: (message: string) => runtime.announce(message),
  },
  View: (props: {
    children?: ReactNode;
    accessibilityLiveRegion?: string;
    style?: unknown;
  }) => {
    runtime.viewProps = {
      accessibilityLiveRegion: props.accessibilityLiveRegion,
      style: props.style,
    };
    return (
      <div data-live-region={props.accessibilityLiveRegion}>{props.children}</div>
    );
  },
  Text: (props: {
    children?: ReactNode;
    accessibilityLiveRegion?: string;
    style?: unknown;
  }) => {
    runtime.textProps = {
      accessibilityLiveRegion: props.accessibilityLiveRegion,
      style: props.style,
    };
    return (
      <span data-live-region={props.accessibilityLiveRegion}>{props.children}</span>
    );
  },
  ActivityIndicator: (props: {
    accessible?: boolean;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityLiveRegion?: string;
    color?: string;
  }) => {
    runtime.indicatorProps = {
      accessible: props.accessible,
      accessibilityRole: props.accessibilityRole,
      accessibilityLabel: props.accessibilityLabel,
      accessibilityLiveRegion: props.accessibilityLiveRegion,
      color: props.color,
    };
    return (
      <div
        role={props.accessibilityRole}
        aria-label={props.accessibilityLabel}
        data-live-region={props.accessibilityLiveRegion}
      />
    );
  },
}));

function HookHarness({
  message,
  hasLiveRegion,
  debounceMs,
  delayMs,
  resetKey,
  tick,
}: {
  message: string | null | undefined;
  hasLiveRegion?: boolean;
  debounceMs?: number;
  delayMs?: number;
  resetKey?: unknown;
  tick?: number;
}) {
  useAnnounceStatus(message, { hasLiveRegion, debounceMs, delayMs, resetKey });
  return <span>{tick ?? 0}</span>;
}

describe("StatusAnnouncement", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (
      globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
    ).IS_REACT_ACT_ENVIRONMENT = true;
    runtime.os = "ios";
    runtime.announce.mockReset();
    runtime.viewProps = {};
    runtime.textProps = {};
    runtime.indicatorProps = {};
    container = document.createElement("div");
    root = createRoot(container);
  });

  afterEach(() => {
    vi.useRealTimers();
    act(() => root.unmount());
  });

  it("announces new non-empty messages on iOS without repeating on re-render", () => {
    act(() => root.render(<HookHarness message="Copied" tick={1} />));
    expect(runtime.announce).toHaveBeenCalledTimes(1);
    expect(runtime.announce).toHaveBeenLastCalledWith("Copied");

    // Re-rendering with the same status message must not repeat speech.
    act(() => root.render(<HookHarness message="Copied" tick={2} />));
    expect(runtime.announce).toHaveBeenCalledTimes(1);

    // Clearing resets tracking so a subsequent identical status announces again.
    act(() => root.render(<HookHarness message={null} tick={3} />));
    expect(runtime.announce).toHaveBeenCalledTimes(1);

    act(() => root.render(<HookHarness message="Copied" tick={4} />));
    expect(runtime.announce).toHaveBeenCalledTimes(2);
    expect(runtime.announce).toHaveBeenLastCalledWith("Copied");
  });

  it("ignores empty and whitespace-only messages", () => {
    act(() => root.render(<HookHarness message="   " />));
    expect(runtime.announce).not.toHaveBeenCalled();

    act(() => root.render(<HookHarness message="" />));
    expect(runtime.announce).not.toHaveBeenCalled();
  });

  it("skips imperative announcements on Android when a live region is mounted", () => {
    runtime.os = "android";
    act(() =>
      root.render(<HookHarness message="Network error" hasLiveRegion={true} />),
    );
    expect(runtime.announce).not.toHaveBeenCalled();
  });

  it("announces imperatively on Android when no live region is mounted", () => {
    runtime.os = "android";
    act(() =>
      root.render(<HookHarness message="Copied" hasLiveRegion={false} />),
    );
    expect(runtime.announce).toHaveBeenCalledTimes(1);
    expect(runtime.announce).toHaveBeenLastCalledWith("Copied");
  });

  it("StatusBanner sets accessibilityLiveRegion and announces on iOS only", () => {
    const renderBanner = (message: string, politeness?: StatusPoliteness) =>
      act(() =>
        root.render(
          <StatusBanner message={message} politeness={politeness}>
            <span>{message}</span>
          </StatusBanner>,
        ),
      );

    renderBanner("Connection lost", "assertive");
    expect(runtime.viewProps.accessibilityLiveRegion).toBe("assertive");
    expect(runtime.announce).toHaveBeenCalledTimes(1);
    expect(runtime.announce).toHaveBeenLastCalledWith("Connection lost");

    runtime.os = "android";
    runtime.announce.mockReset();
    renderBanner("Reconnecting…");
    expect(runtime.viewProps.accessibilityLiveRegion).toBe("polite");
    expect(runtime.announce).not.toHaveBeenCalled();
  });

  it("debounces rapid updates and resets pending timers when resetKey changes", () => {
    vi.useFakeTimers();

    act(() =>
      root.render(
        <HookHarness message="No matches" debounceMs={400} resetKey="a" />,
      ),
    );
    act(() => vi.advanceTimersByTime(250));
    expect(runtime.announce).not.toHaveBeenCalled();

    // Continued typing keeps the same empty-state text but updates resetKey.
    act(() =>
      root.render(
        <HookHarness message="No matches" debounceMs={400} resetKey="ab" />,
      ),
    );
    act(() => vi.advanceTimersByTime(250));
    expect(runtime.announce).not.toHaveBeenCalled();

    act(() => vi.advanceTimersByTime(150));
    expect(runtime.announce).toHaveBeenCalledTimes(1);
    expect(runtime.announce).toHaveBeenLastCalledWith("No matches");

    // Once announced, further renders with the same message do not repeat speech.
    act(() =>
      root.render(
        <HookHarness message="No matches" debounceMs={400} resetKey="abc" />,
      ),
    );
    act(() => vi.advanceTimersByTime(500));
    expect(runtime.announce).toHaveBeenCalledTimes(1);
  });

  it("cancels pending debounced or delayed announcements when cleared or unmounted", () => {
    vi.useFakeTimers();

    act(() => root.render(<HookHarness message="Loading" delayMs={300} />));
    act(() => vi.advanceTimersByTime(150));
    act(() => root.render(<HookHarness message={null} delayMs={300} />));
    act(() => vi.advanceTimersByTime(300));
    expect(runtime.announce).not.toHaveBeenCalled();

    act(() => root.render(<HookHarness message="Loading again" delayMs={300} />));
    act(() => vi.advanceTimersByTime(200));
    act(() => root.unmount());
    act(() => vi.advanceTimersByTime(300));
    expect(runtime.announce).not.toHaveBeenCalled();
  });

  it("StatusMessage defaults to assertive, avoids Android double speech, and supports debounced polite mode", () => {
    vi.useFakeTimers();

    act(() => root.render(<StatusMessage>Save failed</StatusMessage>));
    expect(runtime.textProps.accessibilityLiveRegion).toBe("assertive");
    expect(runtime.announce).toHaveBeenCalledTimes(1);
    expect(runtime.announce).toHaveBeenLastCalledWith("Save failed");

    runtime.os = "android";
    runtime.announce.mockReset();
    act(() => root.render(<StatusMessage>Network error</StatusMessage>));
    expect(runtime.textProps.accessibilityLiveRegion).toBe("assertive");
    expect(runtime.announce).not.toHaveBeenCalled();

    runtime.os = "ios";
    runtime.announce.mockReset();
    act(() =>
      root.render(
        <StatusMessage politeness="polite" debounceMs={400} resetKey="foo">
          No matching models
        </StatusMessage>,
      ),
    );
    expect(runtime.textProps.accessibilityLiveRegion).toBe("polite");
    expect(runtime.announce).not.toHaveBeenCalled();

    act(() => vi.advanceTimersByTime(400));
    expect(runtime.announce).toHaveBeenCalledTimes(1);
    expect(runtime.announce).toHaveBeenLastCalledWith("No matching models");
  });

  it("LoadingIndicator sets progressbar semantics, delays announcement by 300ms, and cancels on early unmount", () => {
    vi.useFakeTimers();

    // Unmounting before 300ms cancels speech on iOS.
    act(() => root.render(<LoadingIndicator />));
    expect(runtime.indicatorProps.accessible).toBe(true);
    expect(runtime.indicatorProps.accessibilityRole).toBe("progressbar");
    expect(runtime.indicatorProps.accessibilityLabel).toBe("Loading");
    expect(runtime.indicatorProps.accessibilityLiveRegion).toBeUndefined();

    act(() => vi.advanceTimersByTime(200));
    expect(runtime.announce).not.toHaveBeenCalled();
    act(() => root.render(<div />));
    act(() => vi.advanceTimersByTime(200));
    expect(runtime.announce).not.toHaveBeenCalled();

    // Staying mounted >= 300ms announces once with custom localized label on Android too
    // without setting accessibilityLiveRegion (preventing double speech).
    runtime.os = "android";
    act(() => root.render(<LoadingIndicator label="Loading models" />));
    expect(runtime.indicatorProps.accessibilityLabel).toBe("Loading models");
    expect(runtime.indicatorProps.accessibilityLiveRegion).toBeUndefined();

    act(() => vi.advanceTimersByTime(299));
    expect(runtime.announce).not.toHaveBeenCalled();
    act(() => vi.advanceTimersByTime(1));
    expect(runtime.announce).toHaveBeenCalledTimes(1);
    expect(runtime.announce).toHaveBeenLastCalledWith("Loading models");

    // announce={false} suppresses speech when adjacent live text owns the announcement.
    runtime.announce.mockReset();
    act(() =>
      root.render(<LoadingIndicator label="Reading branch" announce={false} />),
    );
    act(() => vi.advanceTimersByTime(500));
    expect(runtime.announce).not.toHaveBeenCalled();
  });
});
