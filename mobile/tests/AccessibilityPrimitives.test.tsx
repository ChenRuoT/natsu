import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  ConnectionNotice,
  ReconnectingStatus,
} from "@/features/connection/ConnectionNotice";
import { ConnectScreen } from "@/features/connection/ConnectScreen";
import { DictationBar } from "@/features/sessions/DictationBar";
import { SessionErrorSheet } from "@/features/sessions/SessionErrorSheet";
import { LiquidView } from "@/ui/LiquidView";

const runtime = vi.hoisted(() => ({
  os: "ios" as "ios" | "android",
  announce: vi.fn(),
  connection: {
    pairing: { desktop: { fingerprint: "fp" } },
    connected: true,
    error: null as string | null,
    working: false,
    adding: false,
    refresh: vi.fn(async () => {}),
    pair: vi.fn(async () => {}),
    setAdding: vi.fn(),
  },
  durationMillis: 0,
  recorderStop: vi.fn(async () => {}),
  transcribe: vi.fn(async () => "hello world"),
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
  ActivityIndicator: () => null,
  Alert: { alert: vi.fn() },
  AppState: { addEventListener: () => ({ remove: () => {} }) },
  Image: () => null,
  Linking: { openSettings: vi.fn() },
  StyleSheet: {
    hairlineWidth: 1,
    absoluteFill: {},
    create: (styles: unknown) => styles,
  },
  useWindowDimensions: () => ({ width: 390, height: 844 }),
  View: ({
    children,
    accessibilityLiveRegion,
    accessibilityViewIsModal,
  }: {
    children?: ReactNode;
    accessibilityLiveRegion?: string;
    accessibilityViewIsModal?: boolean;
  }) => (
    <div
      data-live-region={accessibilityLiveRegion}
      data-modal-view={accessibilityViewIsModal ? "true" : undefined}
    >
      {children}
    </div>
  ),
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({
    children,
    accessibilityLiveRegion,
  }: {
    children?: ReactNode;
    accessibilityLiveRegion?: string;
  }) => <span data-live-region={accessibilityLiveRegion}>{children}</span>,
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityRole,
    accessibilityLabel,
    accessibilityLiveRegion,
    accessibilityState,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityLiveRegion?: string;
    accessibilityState?: { disabled?: boolean; busy?: boolean };
  }) => (
    <button
      onClick={onPress}
      disabled={disabled}
      data-role={accessibilityRole}
      aria-label={accessibilityLabel}
      aria-busy={accessibilityState?.busy}
      data-live-region={accessibilityLiveRegion}
    >
      {children}
    </button>
  ),
  Modal: ({
    visible,
    children,
  }: {
    visible?: boolean;
    children?: ReactNode;
  }) => (visible ? <section role="dialog">{children}</section> : null),
}));

vi.mock("react-native-reanimated", () => ({
  default: {
    View: ({
      children,
      accessibilityLiveRegion,
    }: {
      children?: ReactNode;
      accessibilityLiveRegion?: string;
    }) => <div data-live-region={accessibilityLiveRegion}>{children}</div>,
  },
  Easing: { out: () => () => 0, cubic: () => 0, quad: () => 0 },
  FadeIn: { duration: () => ({ delay: () => ({ easing: () => ({}) }), easing: () => ({}) }) },
  FadeInDown: { duration: () => ({ delay: () => ({ easing: () => ({}) }) }) },
  useSharedValue: <T,>(initial: T) => {
    let current = initial;
    return {
      get: () => current,
      set: (next: T) => {
        current = next;
      },
    };
  },
  useAnimatedStyle: () => ({}),
  withRepeat: (v: unknown) => v,
  withSpring: (v: unknown) => v,
  withTiming: (v: unknown) => v,
}));

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
}));

vi.mock("expo-blur", () => ({
  BlurView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("expo-glass-effect", () => ({
  isLiquidGlassAvailable: () => false,
  GlassView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("expo-haptics", () => ({
  impactAsync: vi.fn(),
  ImpactFeedbackStyle: { Light: "light" },
}));
vi.mock("expo-linear-gradient", () => ({
  LinearGradient: ({ children }: { children?: ReactNode }) => (
    <div>{children}</div>
  ),
}));
vi.mock("@expo/ui", () => ({
  BottomSheet: ({
    isPresented,
    children,
  }: {
    isPresented: boolean;
    children?: ReactNode;
  }) => (isPresented ? <div data-bottom-sheet>{children}</div> : null),
  RNHostView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("expo-camera", () => ({
  CameraView: () => <div data-camera />,
  useCameraPermissions: () => [{ granted: true }, vi.fn(async () => ({ granted: true }))],
}));
vi.mock("expo-audio", () => ({
  RecordingPresets: { HIGH_QUALITY: {} },
  requestRecordingPermissionsAsync: vi.fn(async () => ({
    granted: true,
    canAskAgain: true,
  })),
  setAudioModeAsync: vi.fn(async () => {}),
  setIsAudioActiveAsync: vi.fn(async () => {}),
  AudioModule: {
    AudioRecorder: class {
      uri = "file:///recording.m4a";
      addListener() {}
      async prepareToRecordAsync() {}
      record() {}
      getStatus() {
        return { metering: -20, durationMillis: runtime.durationMillis };
      }
      async stop() {
        await runtime.recorderStop();
      }
      release() {}
    },
  },
}));
vi.mock("expo-file-system", () => ({
  File: class {
    async arrayBuffer() {
      return new ArrayBuffer(8);
    }
    delete() {}
  },
}));
vi.mock("@/features/sessions/dictation", () => ({
  formatElapsed: (ms: number) => `0:${String(Math.floor(ms / 1000)).padStart(2, "0")}`,
  meterLevel: () => 0.5,
  prepareDictation: vi.fn(async () => {}),
  transcribe: () => runtime.transcribe(),
}));
vi.mock("@/features/sessions/SessionScreen", () => ({
  useSessionLayout: () => ({ top: 44, bottom: 0 }),
}));
vi.mock("@/features/connection/ConnectionProvider", () => ({
  useConnection: () => runtime.connection,
  useConnectionState: () => runtime.connection,
  useConnectionActions: () => runtime.connection,
}));
vi.mock("@/features/connection/PairingLinkSheet", () => ({
  PairingLinkSheet: () => null,
}));
vi.mock("@/features/background/AsciiField", () => ({
  AsciiField: () => null,
}));
vi.mock("@/features/mascots/MascotRain", () => ({
  MascotRain: () => null,
}));
vi.mock("@/ui/brand", () => ({ NATSU_MARK: 1 }));
vi.mock("@/ui/Icon", () => ({ Icon: () => null }));
vi.mock("@/ui/theme", () => {
  const colors = {
    surface: "surface",
    content: "content",
    muted: "muted",
    deletions: "red",
    accent: "blue",
    sheet: "sheet",
    stroke: "stroke",
    background: "bg",
    inverse: "inverse",
    inverseSurface: "inverseSurface",
    fill: "fill",
  };
  return {
    useScheme: () => "dark",
    useColors: () => colors,
    withAlpha: (color: string, alpha: number) => `${color}:${alpha}`,
    themedStyles: (fn: (palette: typeof colors) => object) => () => fn(colors),
  };
});

describe("Accessibility primitives integration", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (
      globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
    ).IS_REACT_ACT_ENVIRONMENT = true;
    runtime.os = "ios";
    runtime.announce.mockReset();
    runtime.connection.connected = true;
    runtime.connection.error = null;
    runtime.durationMillis = 0;
    container = document.createElement("div");
    root = createRoot(container);
  });

  afterEach(() => {
    vi.useRealTimers();
    act(() => root.unmount());
  });

  it("LiquidView forwards accessibilityLiveRegion to Pressable and Animated.View", () => {
    act(() =>
      root.render(
        <>
          <LiquidView accessibilityLiveRegion="polite">
            <span>Static</span>
          </LiquidView>
          <LiquidView
            accessibilityLiveRegion="assertive"
            accessibilityLabel="Retry"
            onPress={() => {}}
          >
            <span>Button</span>
          </LiquidView>
        </>,
      ),
    );
    expect(
      container.querySelector('div[data-live-region="polite"]'),
    ).not.toBeNull();
    expect(
      container.querySelector('button[data-live-region="assertive"]'),
    ).not.toBeNull();
  });

  it("LiquidView forwards busy to Pressable accessibilityState", () => {
    act(() =>
      root.render(
        <LiquidView
          accessibilityLabel="Save"
          disabled={true}
          busy={true}
          onPress={() => {}}
        >
          <span>Saving</span>
        </LiquidView>,
      ),
    );
    const button = container.querySelector('button[aria-label="Save"]');
    expect(button).not.toBeNull();
    expect(button?.getAttribute("aria-busy")).toBe("true");
    expect(button?.hasAttribute("disabled")).toBe(true);
  });

  it("ConnectionNotice and ReconnectingStatus announce on iOS and use live regions without double speech on Android", () => {
    runtime.connection.connected = true;
    runtime.connection.error = null;
    act(() => root.render(<ConnectionNotice error="Session failed to load" />));
    expect(
      container.querySelector('[data-live-region="assertive"]'),
    ).not.toBeNull();
    expect(runtime.announce).toHaveBeenCalledWith("Session failed to load");

    runtime.announce.mockReset();
    runtime.connection.connected = false;
    runtime.connection.error = "offline";
    act(() => root.render(<ReconnectingStatus />));
    expect(
      container.querySelector('button[data-live-region="polite"]'),
    ).not.toBeNull();
    expect(runtime.announce).toHaveBeenCalledTimes(1);

    runtime.os = "android";
    runtime.announce.mockReset();
    act(() => root.render(<ReconnectingStatus />));
    expect(runtime.announce).not.toHaveBeenCalled();
  });

  it("SessionErrorSheet announces title and message when presented", () => {
    act(() =>
      root.render(
        <SessionErrorSheet
          message="Rate limit exceeded"
          isPresented={false}
          onDismiss={() => {}}
        />,
      ),
    );
    expect(runtime.announce).not.toHaveBeenCalled();

    act(() =>
      root.render(
        <SessionErrorSheet
          message="Rate limit exceeded"
          isPresented={true}
          onDismiss={() => {}}
        />,
      ),
    );
    expect(runtime.announce).toHaveBeenCalledTimes(1);
    expect(runtime.announce.mock.calls[0][0]).toContain("Rate limit exceeded");
  });

  it("DictationBar announces phase changes only and never announces per-second elapsed time", async () => {
    vi.useFakeTimers();
    const onClose = vi.fn();

    await act(async () => {
      root.render(<DictationBar onClose={onClose} />);
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });

    // Announced "Starting…" then "Recording" as startup completed.
    expect(runtime.announce).toHaveBeenCalledWith("Starting…");
    expect(runtime.announce).toHaveBeenCalledWith("Recording");
    const callsAfterRecordingStart = runtime.announce.mock.calls.length;

    // Timer text must not carry a live region.
    const timerSpan = [...container.querySelectorAll("span")].find((el) =>
      /^0:\d{2}$/.test(el.textContent ?? ""),
    );
    expect(timerSpan).toBeDefined();
    expect(timerSpan?.dataset.liveRegion).toBeUndefined();

    // Advancing elapsed seconds must not trigger new announcements.
    runtime.durationMillis = 1000;
    await act(async () => {
      vi.advanceTimersByTime(100);
    });
    runtime.durationMillis = 2000;
    await act(async () => {
      vi.advanceTimersByTime(100);
    });
    expect(runtime.announce.mock.calls.length).toBe(callsAfterRecordingStart);

    // Finishing transitions to transcribing and announces once.
    const finishBtn = container.querySelector(
      'button[aria-label="Finish dictation"]',
    ) as HTMLButtonElement;
    await act(async () => {
      finishBtn.click();
      await Promise.resolve();
    });
    expect(runtime.announce).toHaveBeenCalledWith("Transcribing…");
  });

  it("ConnectScreen QR scanner modal sets accessibilityViewIsModal and Cancel exposes button role", async () => {
    act(() => root.render(<ConnectScreen />));
    const connectBtn = container.querySelector(
      'button[aria-label="Connect to desktop"]',
    ) as HTMLButtonElement;
    expect(connectBtn).not.toBeNull();

    await act(async () => {
      connectBtn.click();
      await Promise.resolve();
    });

    const modalView = container.querySelector('[data-modal-view="true"]');
    expect(modalView).not.toBeNull();
    const cancelBtn = [...container.querySelectorAll("button")].find(
      (btn) => btn.textContent === "Cancel",
    );
    expect(cancelBtn).toBeDefined();
    expect(cancelBtn?.dataset.role).toBe("button");
  });
});
