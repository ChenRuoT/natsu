import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { CarvedMark } from "@/features/background/CarvedMark";
import { FadingBackground } from "@/features/background/FadingBackground";
import { ConnectScreen } from "@/features/connection/ConnectScreen";
import { EmptySession } from "@/features/sessions/EmptySession";
import { WorkspaceDrawer } from "@/features/workspace/WorkspaceDrawer";
import { DecorativeImage, DecorativeView } from "@/ui/DecorativeImage";

vi.mock("react-native", () => ({
  Platform: { OS: "ios", select: (obj: Record<string, unknown>) => obj.ios ?? obj.default },
  View: ({
    children,
    accessible,
    accessibilityElementsHidden,
    importantForAccessibility,
  }: {
    children?: ReactNode;
    accessible?: boolean;
    accessibilityElementsHidden?: boolean;
    importantForAccessibility?: string;
  }) => (
    <div
      data-view="true"
      data-accessible={accessible === undefined ? undefined : String(accessible)}
      data-hidden={
        accessibilityElementsHidden === undefined
          ? undefined
          : String(accessibilityElementsHidden)
      }
      data-important={importantForAccessibility}
    >
      {children}
    </div>
  ),
  Image: ({
    accessible,
    accessibilityRole,
    accessibilityLabel,
    accessibilityElementsHidden,
    importantForAccessibility,
  }: {
    accessible?: boolean;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityElementsHidden?: boolean;
    importantForAccessibility?: string;
  }) => (
    <img
      data-accessible={accessible === undefined ? undefined : String(accessible)}
      data-role={accessibilityRole}
      data-label={accessibilityLabel}
      data-hidden={
        accessibilityElementsHidden === undefined
          ? undefined
          : String(accessibilityElementsHidden)
      }
      data-important={importantForAccessibility}
    />
  ),
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  TextInput: () => <input />,
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Pressable: ({ children }: { children?: ReactNode }) => <button>{children}</button>,
  Modal: ({ visible, children }: { visible?: boolean; children?: ReactNode }) =>
    visible ? <div>{children}</div> : null,
  ActivityIndicator: () => null,
  StyleSheet: {
    create: <T,>(styles: T) => styles,
    hairlineWidth: 1,
    absoluteFill: {},
  },
}));

vi.mock("@react-native-masked-view/masked-view", () => ({
  default: ({
    maskElement,
    children,
  }: {
    maskElement: ReactNode;
    children?: ReactNode;
  }) => (
    <div data-masked="true">
      {maskElement}
      {children}
    </div>
  ),
}));

vi.mock("react-native-reanimated", () => {
  const chain = {
    duration: () => chain,
    delay: () => chain,
    easing: () => chain,
  };
  return {
    default: {
      View: ({
        children,
        accessible,
        accessibilityElementsHidden,
        importantForAccessibility,
      }: {
        children?: ReactNode;
        accessible?: boolean;
        accessibilityElementsHidden?: boolean;
        importantForAccessibility?: string;
      }) => (
        <div
          data-animated-view="true"
          data-accessible={accessible === undefined ? undefined : String(accessible)}
          data-hidden={
            accessibilityElementsHidden === undefined
              ? undefined
              : String(accessibilityElementsHidden)
          }
          data-important={importantForAccessibility}
        >
          {children}
        </div>
      ),
    },
    Easing: { out: () => () => 0, quad: () => 0, cubic: () => 0 },
    FadeIn: chain,
    FadeInDown: chain,
    useAnimatedStyle: () => ({}),
    useSharedValue: <T,>(value: T) => ({ value, get: () => value, set: () => {} }),
  };
});

vi.mock("react-native-keyboard-controller", () => ({
  useReanimatedKeyboardAnimation: () => ({
    progress: { get: () => 0 },
    height: { get: () => 0 },
  }),
}));

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));

vi.mock("expo-camera", () => ({
  CameraView: () => null,
  useCameraPermissions: () => [{ granted: true }, vi.fn()],
}));

vi.mock("@expo/ui/swift-ui", () => ({
  Host: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  HStack: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Label: () => null,
  Menu: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Picker: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Spacer: () => null,
}));
vi.mock("@expo/ui/swift-ui/modifiers", () => ({
  accessibilityLabel: () => ({}),
  contentShape: () => ({}),
  frame: () => ({}),
  pickerStyle: () => ({}),
  shapes: { circle: () => ({}) },
  tag: () => ({}),
}));

vi.mock("expo-router", () => ({
  router: { push: vi.fn(), replace: vi.fn(), back: vi.fn() },
  useRouter: () => ({ push: vi.fn(), replace: vi.fn(), back: vi.fn() }),
  usePathname: () => "/",
  useGlobalSearchParams: () => ({}),
}));

vi.mock("@/ui/brand", () => ({
  NATSU_MARK: 1,
  NATSU_MARK_INVERSE: 2,
}));

vi.mock("@/ui/theme", () => ({
  radii: { row: 12 },
  useColors: () => ({
    content: "#ffffff",
    muted: "#999999",
    mark: "#ffffff",
    drawer: "#111111",
    background: "#000000",
    accent: "#4c9ef5",
  }),
  useScheme: () => "dark",
  withAlpha: (color: string) => color,
  themedStyles:
    <T,>(factory: (colors: Record<string, string>) => T) =>
    () =>
      factory({
        content: "#ffffff",
        muted: "#999999",
        mark: "#ffffff",
        drawer: "#111111",
        background: "#000000",
        accent: "#4c9ef5",
      }),
}));

vi.mock("@/ui/AnimationsPaused", () => ({
  AnimationsPaused: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));
vi.mock("@/ui/CircleButton", () => ({ CircleButton: () => null }));
vi.mock("@/ui/DitherLoading", () => ({ useWarmDitherLoading: () => {} }));
vi.mock("@/ui/GradualBlur", () => ({ GradualBlur: () => null }));
vi.mock("@/ui/Icon", () => ({ Icon: () => null }));
vi.mock("@/ui/LiquidView", () => ({
  LiquidView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("@/ui/SceneFade", () => ({ isModalRoute: () => false }));
vi.mock("@/ui/ScenePager", () => ({
  useDrawerActions: () => ({ close: vi.fn(), open: vi.fn() }),
  useDrawerOpen: () => true,
}));
vi.mock("@/ui/Shimmer", () => ({ Shimmer: () => null }));
vi.mock("@/ui/StatusIndicator", () => ({ MonoStatusBadge: () => null }));
vi.mock("@/ui/ChoiceMenu", () => ({ ChoiceMenu: () => null }));

vi.mock("@/features/background/AsciiField", () => ({ AsciiField: () => null }));
vi.mock("@/features/mascots/MascotRain", () => ({ MascotRain: () => null }));
vi.mock("@/features/mascots/PixelMascot", () => ({
  PixelMascot: () => null,
  MonoMascot: () => null,
}));
vi.mock("@/features/mascots/ProjectMascot", () => ({ ProjectMascot: () => null }));
vi.mock("@/features/connection/ConnectionProvider", () => {
  const value = () => ({
    pairing: null,
    adding: false,
    working: false,
    error: null,
    pairWithUri: vi.fn(),
    cancelPairing: vi.fn(),
    clearError: vi.fn(),
  });
  return {
    useConnection: value,
    useConnectionState: value,
    useConnectionActions: value,
    useCatalog: () => ({ projects: [], monos: [], sessions: [] }),
    useMonoTools: () => false,
  };
});
vi.mock("@/features/connection/PairingLinkSheet", () => ({
  PairingLinkSheet: () => null,
}));
vi.mock("@/features/sessions/SessionScreen", () => ({
  COMPOSER_FADE: 24,
  HEADER_GAP: 8,
  HEADER_HEIGHT: 44,
  useKeyboardLift: () => ({}),
  useSessionLayout: () => ({ top: 0, bottom: 0, settled: true }),
}));
vi.mock("@/features/workspace/monoSeen", () => ({
  useUnreadMonos: () => new Set<string>(),
}));
vi.mock("@/features/workspace/newMono", () => ({
  onMonoCreated: () => () => {},
}));
vi.mock("@/features/workspace/projectPick", () => ({
  pickProject: vi.fn(),
}));
vi.mock("@/features/workspace/WorkspaceProvider", () => {
  const value = () => ({
    projects: [],
    monos: [],
    selectedProjects: null,
    selectedMonos: null,
    capabilities: { monoTools: false },
  });
  return {
    useWorkspace: value,
    useWorkspaceProjects: value,
    useWorkspaceMonos: value,
    useMonos: () => [],
  };
});

describe("decorative image primitive and brand mark accessibility", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("DecorativeImage and DecorativeView apply cross-platform hiding props", () => {
    act(() => {
      root.render(
        <DecorativeView>
          <DecorativeImage source={1} />
        </DecorativeView>,
      );
    });
    const view = container.querySelector('[data-view="true"]')!;
    expect(view.getAttribute("data-accessible")).toBe("false");
    expect(view.getAttribute("data-hidden")).toBe("true");
    expect(view.getAttribute("data-important")).toBe("no-hide-descendants");

    const img = container.querySelector("img")!;
    expect(img.getAttribute("data-accessible")).toBe("false");
    expect(img.getAttribute("data-hidden")).toBe("true");
    expect(img.getAttribute("data-important")).toBe("no");
  });

  it("hides FadingBackground and CarvedMark layers from VoiceOver and TalkBack", () => {
    act(() => {
      root.render(
        <>
          <FadingBackground source={1} opacity={0.6} />
          <CarvedMark size={64} />
        </>,
      );
    });
    const imgs = [...container.querySelectorAll("img")];
    // 1 from FadingBackground + 4 from CarvedMark
    expect(imgs).toHaveLength(5);
    for (const img of imgs) {
      expect(img.getAttribute("data-accessible")).toBe("false");
      expect(img.getAttribute("data-hidden")).toBe("true");
      expect(img.getAttribute("data-important")).toBe("no");
    }
    const carvedContainer = container.querySelector(
      '[data-view="true"][data-important="no-hide-descendants"]',
    );
    expect(carvedContainer).not.toBeNull();
  });

  it("hides decorative background and NATSU_MARK in EmptySession", () => {
    act(() => {
      root.render(<EmptySession background={{ source: 1, opacity: 0.5 }} />);
    });
    const imgs = [...container.querySelectorAll("img")];
    expect(imgs).toHaveLength(2);
    for (const img of imgs) {
      expect(img.getAttribute("data-accessible")).toBe("false");
      expect(img.getAttribute("data-hidden")).toBe("true");
      expect(img.getAttribute("data-important")).toBe("no");
    }
  });

  it("hides redundant NATSU_MARK beside the wordmark in ConnectScreen", () => {
    act(() => {
      root.render(<ConnectScreen />);
    });
    const img = container.querySelector("img")!;
    expect(img.getAttribute("data-accessible")).toBe("false");
    expect(img.getAttribute("data-hidden")).toBe("true");
    expect(img.getAttribute("data-important")).toBe("no");
    expect(container.textContent).toContain("Natsu");
  });

  it("labels standalone header mark as Natsu in WorkspaceDrawer", () => {
    act(() => {
      root.render(<WorkspaceDrawer />);
    });
    const img = container.querySelector("img")!;
    expect(img.getAttribute("data-accessible")).toBe("true");
    expect(img.getAttribute("data-role")).toBe("image");
    expect(img.getAttribute("data-label")).toBe("Natsu");
  });
});
