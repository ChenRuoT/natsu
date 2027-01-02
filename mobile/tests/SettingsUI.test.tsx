import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { SettingsRow, SettingsToggle } from "@/features/settings/SettingsUI";
import PermissionsScreen from "@/app/settings/permissions";
import ProvidersScreen from "@/app/settings/providers";

type Children = { children?: ReactNode };
const device = vi.hoisted(() => ({
  os: "android" as "ios" | "android",
  projectId: undefined as string | undefined,
  connected: true,
  pairing: { desktop: { name: "Office", fingerprint: "office", deviceId: "same" } },
  writes: vi.fn(),
  catalog: vi.fn(() => ({ catalog: null, error: null })),
}));
vi.mock("expo-haptics", () => ({ selectionAsync: vi.fn() }));
vi.mock("expo-sqlite/kv-store", () => ({ default: { getItemSync: () => null, setItem: device.writes } }));
vi.mock("expo-router", () => ({ useLocalSearchParams: () => ({ projectId: device.projectId }) }));
vi.mock("@/features/sessions/ProviderLogo", () => ({ ProviderLogo: () => null }));
vi.mock("@/features/models/useModelCatalog", () => ({ useModelCatalog: device.catalog }));
vi.mock("@/features/connection/ConnectionProvider", () => {
  const connection = () => ({
    pairing: device.pairing,
    connected: device.connected,
    isCurrent: (p: unknown) => p === device.pairing,
  });
  return {
    useConnection: connection,
    useConnectionState: connection,
    useConnectionActions: connection,
  };
});
vi.mock("@/features/workspace/WorkspaceProvider", () => {
  const workspace = () => ({ projects: [
    { id: "a", path: "/a", name: "First", defaultRuntimeMode: "full-access", defaultModelName: "First-model" },
    { id: "b", path: "/b", name: "Other", defaultRuntimeMode: "supervised", defaultModelName: "Other-model" },
    { id: "c", path: "/c", name: "Legacy" },
    { id: "d", path: "/d", name: "Future", defaultRuntimeMode: "new-mode" },
  ] });
  return {
    useWorkspace: workspace,
    useWorkspaceProjects: workspace,
  };
});
vi.mock("@/ui/SectionHeading", () => ({ SectionHeading: ({ children }: Children) => <h1>{children}</h1> }));
vi.mock("expo-router/react-navigation", () => ({ useHeaderHeight: () => 56 }));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("@/ui/Icon", () => ({ Icon: () => null }));
vi.mock("@/ui/theme", () => ({ useColors: () => ({}), radii: {}, themedStyles: () => () => ({}) }));
vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return device.os;
    },
  },
  StyleSheet: { hairlineWidth: 1 },
  ActivityIndicator: () => <span role="progressbar" />,
  ScrollView: ({ children }: Children) => <section>{children}</section>,
  View: ({ children, accessibilityLabel, accessibilityValue }: Children & {
    accessibilityLabel?: string; accessibilityValue?: { text: string };
  }) => <div aria-label={accessibilityLabel} aria-valuetext={accessibilityValue?.text}>{children}</div>,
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
  device.os = "android";
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

it("shows the routed project's access or an inherited setting, with separate overrides per paired computer", async () => {
  const render = (projectId?: string) => {
    device.projectId = projectId;
    act(() => root.render(<PermissionsScreen />));
  };
  const note = () => container.querySelector("section")!.lastElementChild!.textContent;
  const click = async (label: string) => {
    const action = Array.from(container.querySelectorAll("button")).find(button =>
      button.getAttribute("aria-label") === label || button.textContent === label);
    await act(async () => action!.click());
  };
  for (const route of [undefined, "gone", "c", "d"]) {
    render(route);
    expect(container.textContent).toContain("Access follows each project’s settings on the computer.");
    expect(container.textContent).not.toContain("New sessions in");
  }
  render("/b");
  expect(container.textContent).toContain("New sessions in Other use Supervised.");
  expect(note()).toContain("already started");
  device.connected = false;
  render("a");
  expect(container.textContent).not.toContain("New sessions in First");
  device.connected = true;
  render("a");
  expect(container.textContent).toContain("New sessions in First use Full access.");
  await click("Auto");
  expect(container.querySelector("[aria-selected=true]")?.getAttribute("aria-label")).toBe("Auto");
  expect(container.textContent).toContain("already started");
  expect(container.textContent).not.toContain("New sessions in First");
  const office = device.pairing;
  device.pairing = { desktop: { name: "Home", fingerprint: "home", deviceId: "same" } };
  render("a");
  expect(container.textContent).toContain("Home");
  expect(container.textContent).toContain("New sessions in First use Full access.");
  await click("Supervised");
  device.pairing = office;
  render("b");
  expect(container.querySelector("[aria-selected=true]")?.getAttribute("aria-label")).toBe("Auto");
  await click("Use desktop default");
  expect(container.textContent).toContain("New sessions in Other use Supervised.");
  expect(device.writes.mock.calls.map(([key, raw]) => [JSON.parse(key.split(":")[1])[0], JSON.parse(raw).runtimeMode]))
    .toEqual([["office", "auto"], ["home", "supervised"], ["office", null]]);
});

it("never presents a catalog used for discovery as the default for all projects", () => {
  const render = (projectId?: string) => {
    device.projectId = projectId;
    act(() => root.render(<ProvidersScreen />));
  };
  render();
  expect(device.catalog).toHaveBeenLastCalledWith("a");
  expect(container.textContent).not.toContain("First-model");
  render("/b");
  expect(container.textContent).toContain("New sessions in Other use Other-model.");
  render("gone");
  expect(device.catalog).toHaveBeenLastCalledWith(undefined);
  expect(container.textContent).toContain("Select a visible project");
  expect(container.querySelector("[role=progressbar]")).toBeNull();
});

it("updates the current value without replacing the row name or truncating long text", () => {
  const label = "Default model for new sessions";
  const long = "code/reasoning-long-context-experimental-2027";
  for (const value of ["Initial", long]) {
    act(() => root.render(<SettingsRow label={label} value={value} onPress={() => {}} />));
    const row = container.querySelector("button")!;
    expect(row.getAttribute("aria-label")).toBe(label);
    expect(row.getAttribute("aria-valuetext")).toBe(value);
    expect(row.textContent).toBe(label + value);
    expect(row.querySelector("[data-lines]")).toBeNull();
  }
});

it("renders a non-pressable View when SettingsRow has no onPress", () => {
  act(() => root.render(<SettingsRow label="Assigned project" showChevron={false} />));
  expect(container.querySelector("button")).toBeNull();
  const row = container.querySelector("[aria-label='Assigned project']");
  expect(row).not.toBeNull();
  expect(row?.textContent).toBe("Assigned project");
});

it.each(["android", "ios"] as const)(
  "provides one accessible switch without nesting Switch inside Pressable on %s",
  (os) => {
    device.os = os;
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
  },
);
