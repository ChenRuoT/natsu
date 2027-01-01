import { act, StrictMode, useState, type ReactNode } from "react";
import { forwardRef, use } from "react";
import { GlassBlurTarget } from "@/ui/LiquidView";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import {
  SessionFrame,
  SessionContent,
  SessionScreen,
  useSessionLayout,
  useKeyboardLift,
} from "@/features/sessions/SessionScreen";
const layout = vi.hoisted(() => ({
  OS: "ios",
  windowHeight: 1000,
  sample: undefined as undefined | ReturnType<typeof vi.fn>,
  listeners: new Map<string, (value?: string) => void>(),
  frameHandler: undefined as undefined | ((event: { endCoordinates: { screenY: number; height: number } }) => void),
  keyboardHandler: undefined as undefined | {
    onStart: (event: { height: number; progress: number; target?: number }) => void;
    onMove: (event: { height: number; progress: number }) => void;
    onEnd: (event: { height: number; progress: number }) => void;
  },
  onTargetLayout: undefined as undefined | (() => void),
  onBelowLayout: undefined as undefined | ((event: { nativeEvent: { layout: { height: number } } }) => void),
}));
vi.mock("expo-sqlite/kv-store", () => ({ default: { getItemSync: () => null } }));
vi.mock("react-native-worklets", () => ({ scheduleOnRN: (fn: (delay: number) => void, delay: number) => fn(delay) }));
vi.mock("@/features/connection/nativeLink", () => ({ get keyboardWindow() { return layout.sample; } }));
vi.mock("expo-blur", () => ({
  BlurTargetView: forwardRef<HTMLDivElement, { children?: ReactNode; onLayout?: () => void }>(({ children, onLayout }, ref) => {
    layout.onTargetLayout = onLayout;
    return <div ref={ref} data-blur-target>{children}</div>;
  }),
}));

vi.mock("react-native", () => {
  const subscribe = (name: string, fn: (event?: string) => void) => {
    layout.listeners.set(name, fn);
    return { remove: () => layout.listeners.delete(name) };
  };
  const View = ({ children, onLayout, style }: {
    children?: ReactNode;
    onLayout?: typeof layout.onBelowLayout;
    style?: unknown;
  }) => {
    if (onLayout && Array.isArray(style) && style.some((entry) => entry?.minHeight === 22)) {
      layout.onBelowLayout = onLayout;
    }
    return <div>{children}</div>;
  };
  return {
    Platform: { get OS() { return layout.OS; } },
    findNodeHandle: () => 42,
    AppState: { currentState: "active", addEventListener: subscribe },
    Dimensions: { get: () => ({ height: layout.windowHeight }), addEventListener: (name: string, fn: () => void) => subscribe("geometry", fn) },
    Keyboard: { addListener: (_name: string, handler: typeof layout.frameHandler) => {
      layout.frameHandler = handler;
      return { remove: () => { layout.frameHandler = undefined; } };
    } },
    View,
    Text: View,
    StyleSheet: { create: (styles: unknown) => styles },
    useColorScheme: () => "dark",
  };
});
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardGestureArea: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  useKeyboardHandler: (handler: typeof layout.keyboardHandler) => { layout.keyboardHandler = handler; },
}));
vi.mock("react-native-reanimated", () => ({
  default: { View: ({ children }: { children?: ReactNode }) => <div>{children}</div> },
  Easing: { out: () => {}, cubic: () => {} },
  interpolate: (progress: number, _: number[], range: number[]) => progress * range[1],
  useAnimatedStyle: (read: () => object) => read(),
  useSharedValue: (initial: number) =>
    useState(() => {
      let value = initial;
      return { get: () => value, set: (next: number) => { value = next; } };
    })[0],
  withTiming: (value: number) => value,
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 20, bottom: 0, left: 0, right: 0 }),
}));
vi.mock("@/ui/CircleButton", () => ({ CircleButton: () => null }));
vi.mock("@/ui/GradualBlur", () => ({ GradualBlur: () => null }));
// The drawer's pager and its loading cover reach native modules; here the
// drawer is shut and no screen switch is under way.
vi.mock("@/ui/ScenePager", () => ({
  useDrawerActions: () => ({
    open: vi.fn(),
    close: vi.fn(),
    closeThen: (change: () => void) => change(),
    allowSwipe: () => () => {},
  }),
  useDrawerSwipe: vi.fn(),
  useSceneSwapping: () => false,
  useSceneSwitching: () => false,
}));
vi.mock("@/ui/DitherLoading", () => ({ DitherLoading: () => null }));
vi.mock("@/features/workspace/UnreadDot", () => ({
  UnreadDot: () => null,
  useAnyUnread: () => false,
}));
vi.mock("@/ui/Icon", () => ({ Icon: () => null }));
vi.mock("@/ui/LiquidView", async () => ({
  GlassBlurTarget: (await import("react")).createContext<unknown>(undefined),
  LiquidView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  GlassPresence: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("@/ui/SceneFade", () => ({
  SceneFadeView: ({ children }: { children: unknown }) => children,
  useHeaderPush: () => ({}),
  useSceneKey: () => "/",
  hasNativeHeader: () => false,
  isModalRoute: () => false,
  HEADER_PUSH_TOTAL: 350,
  GLASS_PUSH_DURATION: 0.36,
  PUSH_DONE_AFTER: 630,
}));
vi.mock("expo-router", () => ({
  usePathname: () => "/",
  useIsFocused: () => true,
  useGlobalSearchParams: () => ({}),
  router: { push: () => {} },
}));

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;
vi.stubGlobal("__DEV__", false);

describe("persistent session frame", () => {
  it("samples Android page content without including the composer in its blur target", () => {
    layout.OS = "android";
    let target: unknown;
    let pageTarget: unknown;
    function Page() {
      pageTarget = use(GlassBlurTarget);
      return <span>Transcript</span>;
    }
    function Composer() {
      target = use(GlassBlurTarget);
      return <span data-composer>Composer</span>;
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() => root.render(
        <SessionFrame>
          <SessionFrame nativeHeaderHeight={80}>
            <SessionScreen composer={<Composer />}>
              <span data-header>Header declarations</span>
              <SessionContent><Page /></SessionContent>
            </SessionScreen>
          </SessionFrame>
        </SessionFrame>,
      ));
      const background = container.querySelector("[data-blur-target]")!;
      // The navigator's outer frame must not become a second recording target.
      expect(container.querySelectorAll("[data-blur-target]")).toHaveLength(1);
      expect(target).toBeUndefined();
      act(() => layout.onTargetLayout!());
      expect(background.textContent).toContain("Transcript");
      expect(background.querySelector("[data-composer]")).toBeNull();
      expect(background.querySelector("[data-header]")).toBeNull();
      expect((target as { current: unknown }).current).toBe(background);
      expect(pageTarget).toBeUndefined();
    } finally {
      act(() => root.unmount());
      layout.OS = "ios";
    }
  });
  it("reserves the full Android workspace line height below the native header", () => {
    layout.OS = "android";
    function Screen() {
      const { top, pageTop } = useSessionLayout();
      return (
        <SessionScreen below={<span>Workspace and changes</span>}>
          <output>{`${top}:${pageTop}`}</output>
        </SessionScreen>
      );
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() => root.render(<SessionFrame nativeHeaderHeight={80}><Screen /></SessionFrame>));
      expect(layout.onBelowLayout).toBeDefined();
      act(() => layout.onBelowLayout!({ nativeEvent: { layout: { height: 38 } } }));
      expect(container.textContent).toContain("Workspace and changes");
      expect(container.querySelector("output")?.textContent).toBe("156:128");
      // Larger font metrics must also move both content insets down.
      act(() => layout.onBelowLayout!({ nativeEvent: { layout: { height: 50 } } }));
      expect(container.querySelector("output")?.textContent).toBe("168:140");
    } finally {
      act(() => root.unmount());
      layout.OS = "ios";
      layout.onBelowLayout = undefined;
    }
  });

  it("fits an Android notice below the fade and grows only the current route for a taller retry", () => {
    layout.OS = "android";
    let measure: ((height: number) => void) | undefined;
    function Probe({ name }: { name: string }) {
      const { top, notice } = useSessionLayout();
      if (name === "chat") measure = notice?.setHeight;
      return <output>{name}:{notice && notice.top + notice.fade}:{top}</output>;
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() => root.render(
        <SessionFrame nativeHeaderHeight={80}>
          <SessionScreen><Probe name="chat" /></SessionScreen>
          <Probe name="outside" />
        </SessionFrame>,
      ));
      expect(container.textContent).toBe("chat:96:116outside::116");
      act(() => measure!(36));
      expect(container.textContent).toBe("chat:96:116outside::116");
      act(() => measure!(67.5));
      expect(container.textContent).toBe("chat:96:148outside::116");
      act(() => measure!(0));
      expect(container.textContent).toBe("chat:96:116outside::116");
    } finally {
      act(() => root.unmount());
      layout.OS = "ios";
    }
  });

  it("opens a screen reading its own insets and updates its header without a render loop", () => {
    let renders = 0;
    function Screen({ title, compose }: { title: string; compose: boolean }) {
      renders += 1;
      const { top, bottom } = useSessionLayout();
      return (
        <SessionScreen
          title={title}
          action={{ icon: "list", label: "Sessions", onPress: () => {} }}
          composer={compose ? <span>Composer</span> : undefined}
        >
          <output>{`${top}:${bottom}`}</output>
        </SessionScreen>
      );
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    const render = (title: string, compose: boolean) => act(() => root.render(
      <StrictMode>
        <SessionFrame><Screen title={title} compose={compose} /></SessionFrame>
      </StrictMode>,
    ));
    try {
      render("Settings", false);
      expect(container.textContent).toContain("Settings");
      expect(container.querySelector("output")?.textContent).toBe("108:12");
      render("Project", true);
      expect(container.textContent).toContain("Project");
      expect(container.textContent).toContain("Composer");
      expect(container.querySelector("output")?.textContent).toBe("108:28");
      render("Settings", false);
      expect(container.textContent).toContain("Settings");
      expect(container.textContent).not.toContain("Composer");
      expect(container.querySelector("output")?.textContent).toBe("108:12");
      expect(renders).toBeLessThan(20);
    } finally {
      act(() => root.unmount());
    }
  });
});

describe("settled Android keyboard windows", () => {
  const open = { visible: true, bottom: 322, width: 400, height: 830, target: 42, composer: true };
  const closed = { ...open, visible: false, bottom: 0 };
  const show = { height: 322, progress: 1, target: 42 };
  const hide = { height: 0, progress: 0, target: 42 };
  const owner = { current: null };
  const check = async (test: (tools: {
    sample: ReturnType<typeof vi.fn>; render: (scene?: string, offset?: number) => number;
    tick: (ms?: number) => Promise<void>; events: NonNullable<typeof layout.keyboardHandler>;
  }) => Promise<void>, scoped = false) => {
    vi.useFakeTimers();
    layout.OS = "android";
    layout.sample = vi.fn().mockResolvedValue(open);
    const container = document.createElement("div");
    const root = createRoot(container);
    function Probe({ scene, offset }: { scene: string; offset: number }) {
      const style = useKeyboardLift(offset, scoped ? owner : undefined, scene) as unknown as { transform: { translateY: number }[] };
      return <span data-lift={style.transform[0].translateY} />;
    }
    const render = (scene = "one", offset = 16) => {
      act(() => root.render(<Probe scene={scene} offset={offset} />));
      return Number(container.querySelector("[data-lift]")!.getAttribute("data-lift"));
    };
    try {
      render();
      await test({
        sample: layout.sample, render, events: layout.keyboardHandler!,
        tick: async (ms = 80) => { await act(async () => { await vi.advanceTimersByTimeAsync(ms); }); },
      });
    } finally {
      act(() => root.unmount());
      layout.sample = undefined;
      layout.OS = "ios";
      vi.useRealTimers();
    }
  };
  it("repairs an interrupted dismissal and rejects a late old end, without moving a legitimately visible IME", () =>
    check(async ({ sample, render, tick, events }) => {
      events.onStart(show);
      events.onMove(show);
      events.onEnd(show);
      expect(render()).toBe(-306);
      await tick();
      layout.listeners.get("change")!("background");
      events.onStart(hide);
      await tick(500);
      expect(render()).toBe(-306);
      layout.listeners.get("change")!("active");
      await tick();
      expect(render()).toBe(-306);
      sample.mockResolvedValue(closed);
      events.onStart(hide);
      events.onMove({ height: 146, progress: 0.45 });
      expect(render()).toBeCloseTo(-138.8);
      await tick(520);
      expect(render()).toBe(0);
      events.onEnd(show);
      expect(render()).toBe(0);
      expect(sample).toHaveBeenCalledWith("composer-input");
    }));
  it("ignores stale reads from an old chat, a rotating window or a blurred app", () =>
    check(async ({ sample, render, tick, events }) => {
      let finish!: (state: object) => void;
      sample.mockReturnValueOnce(new Promise(done => { finish = done; })).mockResolvedValue(closed);
      await tick();
      render("two");
      await tick();
      finish(open);
      await tick();
      expect(render("two")).toBe(0);
      sample.mockResolvedValue({ ...open, height: 390, bottom: 180 });
      layout.listeners.get("geometry")!();
      await tick();
      expect(render("two", 4)).toBe(-176);
      layout.listeners.get("blur")!();
      sample.mockResolvedValue(closed);
      events.onStart(hide);
      await tick(450);
      expect(render("two", 4)).toBe(-176);
      layout.listeners.get("focus")!();
      await tick();
      expect(render("two", 4)).toBe(0);
    }));
  it("uses the current search owner and ignores a floating keyboard with zero inset", () =>
    check(async ({ sample, render, tick }) => {
      sample.mockResolvedValue({ ...open, composer: false, target: 7 });
      await tick();
      expect(render()).toBe(0);
      sample.mockResolvedValue({ ...open, composer: false });
      layout.listeners.get("focus")!();
      await tick();
      expect(render()).toBe(-306);
      sample.mockResolvedValue({ ...open, bottom: 0 });
      layout.listeners.get("geometry")!();
      await tick();
      expect(render()).toBe(0);
    }, true));
  it("does not let a slow sample interrupt a new animation or re-lift a covered composer", () =>
    check(async ({ sample, render, tick, events }) => {
      let finish!: (state: object) => void;
      sample.mockReturnValueOnce(new Promise(done => { finish = done; }));
      await tick();
      events.onStart(show);
      events.onMove({ height: 120, progress: 0.5 });
      finish(closed);
      await tick();
      expect(render()).toBe(-112);
      sample.mockResolvedValue({ ...open, composer: false });
      events.onEnd(show);
      await tick();
      expect(render()).toBe(0);
    }));
});

it("keeps the composer above the settled iOS keyboard through rotation and stale animation completions", () => {
  layout.OS = "ios";
  layout.windowHeight = 1000;
  const container = document.createElement("div");
  const root = createRoot(container);
  function Probe() {
    const style = useKeyboardLift(0) as unknown as { transform: { translateY: number }[] };
    return <span data-lift={style.transform[0].translateY} />;
  }
  const render = () => act(() => root.render(<Probe />));
  const lift = () => container.querySelector("[data-lift]")!.getAttribute("data-lift");
  try {
    render();
    act(() => layout.frameHandler!({ endCoordinates: { screenY: 600, height: 400 } }));
    render();
    expect(lift()).toBe("-400");
    layout.windowHeight = 600;
    act(() => layout.frameHandler!({ endCoordinates: { screenY: 400, height: 200 } }));
    act(() => layout.keyboardHandler!.onEnd({ height: 0, progress: 0 }));
    render();
    expect(lift()).toBe("-200");
    // A real dismissal still wins, even if an old show animation ends later.
    act(() => layout.frameHandler!({ endCoordinates: { screenY: 600, height: 200 } }));
    act(() => layout.keyboardHandler!.onEnd({ height: 400, progress: 1 }));
    render();
    expect(lift()).toBe("0");
  } finally {
    act(() => root.unmount());
  }
});

it("does not apply a previous transition's settled iOS keyboard when onEnd beats the frame event", () => {
  layout.OS = "ios";
  layout.windowHeight = 1000;
  const container = document.createElement("div");
  const root = createRoot(container);
  function Probe() {
    const style = useKeyboardLift(0) as unknown as { transform: { translateY: number }[] };
    return <span data-lift={style.transform[0].translateY} />;
  }
  const render = () => act(() => root.render(<Probe />));
  const lift = () => container.querySelector("[data-lift]")!.getAttribute("data-lift");
  try {
    render();
    act(() => layout.frameHandler!({ endCoordinates: { screenY: 600, height: 400 } }));
    // Dismissal: onEnd lands before UIKit's settled frame.
    act(() => layout.keyboardHandler!.onStart({ height: 0, progress: 0 }));
    act(() => layout.keyboardHandler!.onEnd({ height: 0, progress: 0 }));
    render();
    expect(lift()).toBe("0");
    act(() => layout.frameHandler!({ endCoordinates: { screenY: 1000, height: 400 } }));
    render();
    expect(lift()).toBe("0");
    // Show again: the dismissed overlap must not hold the composer down.
    act(() => layout.keyboardHandler!.onStart({ height: 0, progress: 0 }));
    act(() => layout.keyboardHandler!.onEnd({ height: 300, progress: 1 }));
    render();
    expect(lift()).toBe("-300");
    act(() => layout.frameHandler!({ endCoordinates: { screenY: 700, height: 300 } }));
    render();
    expect(lift()).toBe("-300");
  } finally {
    act(() => root.unmount());
  }
});

it("ignores another input's settled keyboard frame and still corrects its owner's rotation", () => {
  layout.OS = "ios";
  layout.windowHeight = 1000;
  const container = document.createElement("div");
  const root = createRoot(container);
  // The native-view mock assigns this input tag 42.
  const owner = { current: null };
  function Probe() {
    const style = useKeyboardLift(0, owner) as unknown as { transform: { translateY: number }[] };
    return <span data-lift={style.transform[0].translateY} />;
  }
  const render = () => act(() => root.render(<Probe />));
  const lift = () => container.querySelector("[data-lift]")!.getAttribute("data-lift");
  try {
    render();
    act(() => layout.keyboardHandler!.onStart({ height: 400, progress: 1, target: 7 }));
    act(() => layout.frameHandler!({ endCoordinates: { screenY: 600, height: 400 } }));
    act(() => layout.keyboardHandler!.onEnd({ height: 400, progress: 1 }));
    render();
    expect(lift()).toBe("0");

    act(() => layout.keyboardHandler!.onStart({ height: 400, progress: 1, target: 42 }));
    layout.windowHeight = 600;
    act(() => layout.frameHandler!({ endCoordinates: { screenY: 400, height: 200 } }));
    act(() => layout.keyboardHandler!.onEnd({ height: 400, progress: 1 }));
    render();
    expect(lift()).toBe("-200");
  } finally {
    act(() => root.unmount());
  }
});
