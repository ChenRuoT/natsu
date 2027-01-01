import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  StatusBanner,
  useAnnounceStatus,
  type StatusPoliteness,
} from "@/ui/StatusAnnouncement";

const runtime = vi.hoisted(() => ({
  os: "ios" as "ios" | "android",
  announce: vi.fn(),
  viewProps: {} as { accessibilityLiveRegion?: string; style?: unknown },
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
}));

function HookHarness({
  message,
  hasLiveRegion,
  tick,
}: {
  message: string | null | undefined;
  hasLiveRegion?: boolean;
  tick?: number;
}) {
  useAnnounceStatus(message, { hasLiveRegion });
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
    container = document.createElement("div");
    root = createRoot(container);
  });

  afterEach(() => act(() => root.unmount()));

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
});
