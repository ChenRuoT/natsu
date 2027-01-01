import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { GradualBlur } from "@/ui/GradualBlur";

const device = vi.hoisted(() => ({ OS: "android" }));
vi.mock("react-native", () => ({
  Platform: device,
  View: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  StyleSheet: { create: (value: unknown) => value },
}));
vi.mock("@/ui/theme", () => ({
  useScheme: () => "dark",
  withAlpha: (color: string, alpha: number) => color + "/" + alpha,
}));
vi.mock("expo-linear-gradient", () => ({
  LinearGradient: ({ colors, locations, pointerEvents }: {
    colors: string[]; locations: number[]; pointerEvents: string;
  }) => <div data-gradient={colors.join(",")} data-stops={locations.join(",")} data-pointer={pointerEvents} />,
}));
vi.mock("expo-blur", () => ({ BlurView: () => <div data-blur /> }));
vi.mock("@react-native-masked-view/masked-view", () => ({
  default: ({ children }: { children: ReactNode }) => <div data-mask>{children}</div>,
}));

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  device.OS = "android";
  container = document.createElement("div");
  root = createRoot(container);
});
afterEach(() => act(() => root.unmount()));

it.each([
  ["top", 80, 16, "#fff,#fff,#fff/0", "0,0.8,1"],
  ["bottom", 160, 40, "#fff/0,#fff,#fff", "0,0.25,1"],
  ["bottom", 12, 24, "#fff/0,#fff,#fff", "0,1,1"],
] as const)("keeps Android %s controls opaque within %i dp", (edge, height, fadeHeight, colors, stops) => {
  act(() => root.render(<GradualBlur edge={edge} height={height} fadeHeight={fadeHeight} color="#fff" />));
  const overlay = container.querySelector("[data-gradient]")!;
  expect(overlay.getAttribute("data-gradient")).toBe(colors);
  expect(overlay.getAttribute("data-stops")).toBe(stops);
  expect(overlay.getAttribute("data-pointer")).toBe("none");
  expect(container.querySelector("[data-blur],[data-mask]")).toBeNull();
});

it("waits for an Android footer measurement and retains the native iOS layers", () => {
  act(() => root.render(<GradualBlur edge="bottom" height={0} color="#111" />));
  expect(container.firstChild).toBeNull();
  device.OS = "ios";
  act(() => root.render(<GradualBlur edge="top" height={100} color="#111" />));
  expect(container.querySelectorAll("[data-blur]")).toHaveLength(3);
  expect(container.querySelectorAll("[data-mask]")).toHaveLength(3);
});
