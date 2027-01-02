import { act, createRef, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CircleButton } from "@/ui/CircleButton";
import { GlassBlurTarget, LiquidView } from "@/ui/LiquidView";
import type { AccessibilityState, View } from "react-native";

const runtime = vi.hoisted(() => ({
  os: "android",
  blur: {} as {
    blurTarget?: unknown;
    blurMethod?: string;
    intensity?: number;
    style?: unknown[];
  },
  pressable: null as null | {
    accessibilityLabel?: string;
    accessibilityRole?: string;
    accessibilityState?: AccessibilityState;
    disabled?: boolean;
  },
}));
vi.mock("expo-blur", () => ({
  BlurView: (props: typeof runtime.blur & { children?: ReactNode }) => {
    runtime.blur = props;
    return <div>{props.children}</div>;
  },
}));
vi.mock("expo-glass-effect", () => ({
  isLiquidGlassAvailable: () => false,
  GlassView: () => null,
}));
vi.mock("expo-haptics", () => ({ impactAsync: vi.fn() }));
vi.mock("expo-linear-gradient", () => ({
  LinearGradient: ({ children }: { children?: ReactNode }) => (
    <div>{children}</div>
  ),
}));
vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return runtime.os;
    },
  },
  StyleSheet: { hairlineWidth: 1, create: <T,>(styles: T) => styles },
  Pressable: (props: NonNullable<typeof runtime.pressable> & { children?: ReactNode }) => {
    runtime.pressable = props;
    return <button>{props.children}</button>;
  },
}));
vi.mock("@/ui/Icon", () => ({
  Icon: () => null,
}));
vi.mock("react-native-reanimated", () => ({
  default: {
    View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  },
  Easing: { out: vi.fn(), cubic: vi.fn() },
  useSharedValue: (value: number) => ({ get: () => value }),
  useAnimatedStyle: () => ({}),
}));
vi.mock("@/ui/theme", () => ({
  useColors: () => ({ accent: "#459cf7" }),
  useScheme: () => "dark",
  withAlpha: (color: string, alpha: number) => `${color}:${alpha}`,
  themedStyles: (fn: (colors: { surface: string }) => object) => () =>
    fn({ surface: "surface" }),
}));
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  (
    globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
  ).IS_REACT_ACT_ENVIRONMENT = true;
  runtime.os = "android";
  runtime.pressable = null;
  root = createRoot(document.createElement("div"));
});
afterEach(() => act(() => root.unmount()));
it("enables Android blur against an explicit target and lightens the surface overlay", () => {
  const target = createRef<View>();
  act(() =>
    root.render(
      <GlassBlurTarget value={target}>
        <LiquidView>
          <span>Input</span>
        </LiquidView>
      </GlassBlurTarget>,
    ),
  );
  expect(runtime.blur.blurTarget).toBe(target);
  expect(runtime.blur.blurMethod).toBe("dimezisBlurViewSdk31Plus");
  expect(runtime.blur.intensity).toBe(30);
  expect(runtime.blur.style).toContainEqual({
    backgroundColor: "surface:0.45",
  });
});
it("preserves the untargeted fallback and iOS blur settings", () => {
  act(() =>
    root.render(
      <LiquidView>
        <span>Input</span>
      </LiquidView>,
    ),
  );
  expect(runtime.blur.blurMethod).toBeUndefined();
  expect(runtime.blur.style).not.toContainEqual({
    backgroundColor: "surface:0.45",
  });
  runtime.os = "ios";
  act(() =>
    root.render(
      <GlassBlurTarget value={createRef<View>()}>
        <LiquidView>
          <span>Input</span>
        </LiquidView>
      </GlassBlurTarget>,
    ),
  );
  expect(runtime.blur.blurMethod).toBeUndefined();
  expect(runtime.blur.blurTarget).toBeUndefined();
});

it("merges accessibilityState with disabled and busy on interactive LiquidView", () => {
  act(() =>
    root.render(
      <LiquidView
        onPress={() => {}}
        accessibilityLabel="Filter"
        accessibilityState={{ selected: true }}
        disabled
        busy
      >
        <span>Filter</span>
      </LiquidView>,
    ),
  );
  expect(runtime.pressable?.accessibilityRole).toBe("button");
  expect(runtime.pressable?.accessibilityLabel).toBe("Filter");
  expect(runtime.pressable?.accessibilityState).toEqual({
    selected: true,
    disabled: true,
    busy: true,
  });
});

it("forwards selected state from CircleButton through LiquidView when on is provided", () => {
  act(() =>
    root.render(<CircleButton icon="filter" label="Filter" on={true} onPress={() => {}} />),
  );
  expect(runtime.pressable?.accessibilityLabel).toBe("Filter");
  expect(runtime.pressable?.accessibilityState).toEqual({
    selected: true,
    disabled: false,
  });

  act(() =>
    root.render(<CircleButton icon="filter" label="Filter" on={false} onPress={() => {}} />),
  );
  expect(runtime.pressable?.accessibilityState).toEqual({
    selected: false,
    disabled: false,
  });

  act(() =>
    root.render(<CircleButton icon="settings" label="Settings" onPress={() => {}} />),
  );
  expect(runtime.pressable?.accessibilityState).toEqual({
    disabled: false,
  });
});
