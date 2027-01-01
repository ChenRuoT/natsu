import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { WorkspacePicker } from "@/features/connection/WorkspacePicker";

const app = vi.hoisted(() => ({
  select: vi.fn(),
  os: "ios",
  monos: [] as { id: string; name: string; mascot: string; color: string; status: "idle" | "working" | "needs-you" }[],
  monoIds: [] as string[],
}));
vi.mock("expo-haptics", () => ({ selectionAsync: vi.fn() }));
vi.mock("react-native", () => ({
  Platform: { get OS() { return app.os; } },
  StyleSheet: { create: (styles: object) => styles, hairlineWidth: 1 },
  View: ({ children, style }: { children: ReactNode; style?: object }) => <div data-view style={style}>{children}</div>,
  Text: ({ children }: { children: ReactNode }) => <span>{children}</span>,
  ScrollView: ({ children, contentContainerStyle, contentInsetAdjustmentBehavior }: {
    children: ReactNode; contentContainerStyle: object; contentInsetAdjustmentBehavior: string;
  }) => <main style={contentContainerStyle} data-insets={contentInsetAdjustmentBehavior}>{children}</main>,
  Pressable: ({
    children,
    onPress,
    accessibilityRole,
    accessibilityLabel,
    accessibilityState,
  }: {
    children: ReactNode;
    onPress: () => void;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityState?: { checked?: boolean; disabled?: boolean };
  }) => (
    <button
      role={accessibilityRole}
      aria-label={accessibilityLabel}
      aria-checked={accessibilityState?.checked}
      disabled={accessibilityState?.disabled}
      onClick={onPress}
    >
      {children}
    </button>
  ),
  ActivityIndicator: () => null,
}));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 24, bottom: 16 }) }));
vi.mock("@/features/connection/ConnectionProvider", () => ({
  useConnection: () => ({
    connected: true,
    selection: { projectIds: [], monoIds: app.monoIds },
    catalog: { projects: [], monos: app.monos },
    select: app.select,
    refresh: vi.fn(),
  }),
}));
vi.mock("@/features/connection/ConnectScreen", () => ({ connectionStyleSheet: () => ({}) }));
vi.mock("@/features/mascots/PixelMascot", () => ({ MonoMascot: () => null }));
vi.mock("@/features/mascots/ProjectMascot", () => ({ ProjectMascot: () => null }));
vi.mock("@/features/settings/SettingsUI", () => ({
  SettingsRow: ({
    label,
    value,
    accessibilityRole,
    accessibilityLabel,
    accessibilityState,
  }: {
    label: string;
    value?: string;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityState?: { checked?: boolean };
  }) => (
    <div
      data-settings-row
      data-value={value}
      role={accessibilityRole}
      aria-label={accessibilityLabel ?? label}
      aria-checked={accessibilityState?.checked}
    >
      {label}
    </div>
  ),
}));
vi.mock("@/ui/GradualBlur", () => ({ GradualBlur: () => null }));
vi.mock("@/ui/Icon", () => ({ Icon: () => null }));
vi.mock("@/ui/LiquidView", () => ({ LiquidView: ({ children, onPress, disabled, accessibilityLabel }: {
  children: ReactNode; onPress: () => void; disabled: boolean; accessibilityLabel: string;
}) => <button data-save aria-label={accessibilityLabel} disabled={disabled} onClick={onPress}>{children}</button> }));
vi.mock("@/ui/theme", () => ({
  themedStyles: (create: (colors: object) => object) => () => create({}),
  useColors: () => ({ sheet: "black" }), withAlpha: () => "black", radii: { card: 20 },
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let root: ReturnType<typeof createRoot>;
afterEach(() => {
  act(() => root.unmount());
  app.os = "ios";
  app.monos = [];
  app.monoIds = [];
});
function render(editing: boolean) {
  const container = document.createElement("div");
  root = createRoot(container);
  act(() => root.render(<WorkspacePicker editing={editing} headerHeight={80} />));
  return container;
}
it("prevents a selection from drifting while its save is pending", async () => {
  app.os = "android";
  app.monos = [{ id: "m1", name: "Mochi", mascot: "cat", color: "#34d399", status: "working" }];
  let finish!: () => void;
  app.select.mockReturnValueOnce(new Promise<void>((done) => { finish = done; }));
  const container = render(false);
  const row = container.querySelector<HTMLButtonElement>("[role=checkbox]")!;
  const save = container.querySelector<HTMLButtonElement>("[data-save]")!;
  expect(save.getAttribute("aria-label")).toBe("Choose later");
  expect(save.textContent).toBe(save.getAttribute("aria-label"));
  act(() => row.click());
  expect(save.getAttribute("aria-label")).toBe("Continue with 1 item");
  expect(save.textContent).toBe(save.getAttribute("aria-label"));
  act(() => { save.click(); row.click(); save.click(); });
  expect(row.disabled).toBe(true);
  expect(row.getAttribute("aria-checked")).toBe("true");
  expect(app.select).toHaveBeenCalledExactlyOnceWith({ monoIds: ["m1"], projectIds: [] });
  await act(async () => finish());
  expect(row.disabled).toBe(false);
});

it("puts the iOS editing scroll view at the screen root, like Settings", () => {
  const container = render(true);
  expect(container.firstElementChild?.tagName).toBe("MAIN");
  expect(container.querySelector("main")?.dataset.insets).toBe("automatic");
  expect(container.querySelector("main")?.style.paddingTop).toBe("4px");
});
it("reserves Android's transparent header height before project rows", () => {
  app.os = "android";
  const container = render(true);
  expect(container.querySelector("[data-save]")!.getAttribute("aria-label")).toBe("Save");
  expect(container.querySelector("main")?.dataset.insets).toBe("never");
  expect(container.querySelector("main")?.style.paddingTop).toBe("92px");
});
it("retains the standalone workspace screen wrapper and safe-area spacing", () => {
  const container = render(false);
  expect(container.firstElementChild?.tagName).toBe("DIV");
  expect(container.querySelector("main")?.style.paddingTop).toBe("72px");
});
it("includes localized Mono status in PickCard accessibilityLabel in standalone and editing modes", () => {
  app.monos = [
    { id: "m1", name: "Mochi", mascot: "cat", color: "#34d399", status: "working" },
    { id: "m2", name: "Kuma", mascot: "robot", color: "#60a5fa", status: "needs-you" },
    { id: "m3", name: "Sora", mascot: "ghost", color: "#a78bfa", status: "idle" },
  ];
  app.monoIds = ["m1"];

  const standalone = render(false);
  const cards = Array.from(standalone.querySelectorAll("button[role='checkbox']"));
  expect(cards.map((el) => el.getAttribute("aria-label"))).toEqual([
    "Mochi, Working",
    "Kuma, Needs you",
    "Sora, Idle",
  ]);
  expect(cards.map((el) => el.getAttribute("aria-checked"))).toEqual(["true", "false", "false"]);
  act(() => root.unmount());

  const editing = render(true);
  const rows = Array.from(editing.querySelectorAll("[data-settings-row]"));
  expect(rows.map((el) => el.getAttribute("aria-label"))).toEqual([
    "Mochi, Working",
    "Kuma, Needs you",
    "Sora, Idle",
  ]);
  expect(rows.map((el) => el.getAttribute("data-value"))).toEqual([
    "Working",
    "Needs you",
    "Idle",
  ]);
  expect(rows.map((el) => el.getAttribute("aria-checked"))).toEqual(["true", "false", "false"]);
});
