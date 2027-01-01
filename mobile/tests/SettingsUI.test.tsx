import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { SettingsRow, SettingsToggle } from "@/features/settings/SettingsUI";

type Children = { children?: ReactNode };
vi.mock("expo-router/react-navigation", () => ({ useHeaderHeight: () => 56 }));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("@/ui/Icon", () => ({ Icon: () => null }));
vi.mock("@/ui/theme", () => ({ useColors: () => ({}), radii: {}, themedStyles: () => () => ({}) }));
vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  StyleSheet: { hairlineWidth: 1 },
  View: ({ children }: Children) => <div>{children}</div>,
  Text: ({ children, numberOfLines }: Children & { numberOfLines?: number }) =>
    <span data-lines={numberOfLines}>{children}</span>,
  Pressable: ({ children, onPress, accessibilityRole, accessibilityLabel, accessibilityValue, accessibilityState }: Children & {
    onPress?: () => void; accessibilityRole: string; accessibilityLabel: string; accessibilityValue?: { text: string };
    accessibilityState?: { checked?: boolean; selected?: boolean };
  }) => <button role={accessibilityRole} aria-label={accessibilityLabel} aria-valuetext={accessibilityValue?.text}
    aria-checked={accessibilityState?.checked} aria-selected={accessibilityState?.selected}
    onClick={onPress}>{children}</button>,
  Switch: ({ accessible, importantForAccessibility, value, onValueChange }: {
    accessible: boolean; importantForAccessibility: string; value: boolean; onValueChange: (v: boolean) => void;
  }) => <input aria-hidden={!accessible && importantForAccessibility === "no"} type="checkbox"
    checked={value} onChange={() => onValueChange(!value)} />,
}));

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

it("updates the current value without replacing the row name or truncating long text", () => {
  const label = "Default model for new sessions";
  const long = "code/reasoning-long-context-experimental-2027";
  for (const value of ["Initial", long]) {
    act(() => root.render(<SettingsRow label={label} value={value} />));
    const row = container.querySelector("button")!;
    expect(row.getAttribute("aria-label")).toBe(label);
    expect(row.getAttribute("aria-valuetext")).toBe(value);
    expect(row.textContent).toBe(label + value);
    expect(row.querySelector("[data-lines]")).toBeNull();
  }
});

it("provides one accessible switch and invokes exactly one callback on either touch target", () => {
  const change = vi.fn();
  const render = (checked: boolean) => act(() => root.render(
    <SettingsToggle icon="chat" label="Replies" checked={checked} change={change} />,
  ));
  render(false);
  const row = container.querySelector<HTMLButtonElement>("[role=switch]")!;
  expect(row.getAttribute("aria-checked")).toBe("false");
  const thumb = container.querySelector("input")!;
  expect(thumb.getAttribute("aria-hidden")).toBe("true");
  expect(row.contains(thumb)).toBe(false);
  act(() => row.click());
  expect(change).toHaveBeenCalledExactlyOnceWith(true);
  render(true);
  expect(row.getAttribute("aria-checked")).toBe("true");
  act(() => thumb.click());
  expect(change.mock.calls).toEqual([[true], [false]]);
});
