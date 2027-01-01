import { act, useLayoutEffect, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import NewMonoScreen from "@/app/mono-new";
import { forgetMonoCreation } from "@/features/workspace/monoCreation";

const app = vi.hoisted(() => ({
  footer: 82, padding: 0, mask: 0, input: {} as object,
  owner: "desktop", current: true, blocked: false, back: vi.fn(), opened: vi.fn(),
  command: vi.fn(), select: vi.fn(), confirmMono: vi.fn(), haptic: vi.fn(),
}));
vi.mock("expo-router", () => ({ router: { back: app.back }, Stack: { Screen: () => null } }));
vi.mock("expo-router/react-navigation", () => ({
  usePreventRemove: (value: boolean) => { app.blocked = value; },
}));
vi.mock("@/features/connection/nativeLink", () => ({ makeCommandId: () => "same-id" }));
vi.mock("@/features/connection/ConnectionProvider", () => {
  const state = () => ({
    pairing: { desktop: { fingerprint: app.owner } },
    selection: { monoIds: ["old"], projectIds: ["work"] },
  });
  const actions = () => ({
    isCurrent: () => app.current,
    command: app.command, select: app.select, confirmMono: app.confirmMono,
  });
  return {
    useConnection: () => ({ ...state(), ...actions() }),
    useConnectionState: state,
    useConnectionActions: actions,
  };
});
vi.mock("@/features/workspace/newMono", () => ({ monoCreated: app.opened }));
vi.mock("expo-haptics", () => ({
  selectionAsync: app.haptic, notificationAsync: vi.fn(), NotificationFeedbackType: { Success: "ok" },
}));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("@/features/mascots/PixelMascot", () => ({ PixelMascot: () => null }));
vi.mock("@/features/mascots/pixelMascots", () => ({ PIXEL_MASCOT_NAMES: ["fox", "cat"] }));
vi.mock("@/features/files/codeScreen", () => ({ HeaderBlur: () => null, HeaderButton: () => null }));
vi.mock("@/ui/GradualBlur", () => ({ GradualBlur: ({ height }: { height: number }) => { app.mask = height; return null; } }));
vi.mock("@/ui/theme", () => ({
  useColors: () => ({}), useScheme: () => "light", radii: { card: 22 }, themedStyles: (build: (colors: object) => object) => () => build({}),
}));
type Children = { children: ReactNode };
vi.mock("react-native", () => ({
  View: function View({children, onLayout}: Children & {onLayout?: (e: unknown) => void}) {
    useLayoutEffect(() => { onLayout?.({nativeEvent:{layout:{width:320, height:app.footer}}}); }, [onLayout]);
    return <div>{children}</div>;
  },
  ScrollView: ({children, contentContainerStyle}: Children & { contentContainerStyle: {paddingBottom: number}[] }) => {
    app.padding = contentContainerStyle[1].paddingBottom;
    return <main>{children}</main>;
  },
  Text: ({children}: Children) => <span>{children}</span>,
  TextInput: ({value, onChangeText, editable, style}: {
    style: object;
    value: string; onChangeText: (s: string) => void; editable: boolean;
  }) => {
    app.input = style;
    return <input disabled={!editable} value={value} onInput={(e) => onChangeText(e.currentTarget.value)} />;
  },
  Pressable: ({children, onPress, disabled, accessibilityLabel, accessibilityState}: Children & {
    onPress: () => void; disabled: boolean; accessibilityLabel: string;
    accessibilityState: {checked?: boolean; disabled?: boolean};
  }) => <button onClick={onPress} disabled={disabled} aria-label={accessibilityLabel}
    aria-disabled={accessibilityState.disabled} aria-checked={accessibilityState.checked}>{children}</button>,
  ActivityIndicator: () => null,
}));

let root: ReturnType<typeof createRoot>;
let container: HTMLDivElement;
const render = () => act(() => root.render(<NewMonoScreen />));
const button = (label: string) => container.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)!;
const tap = (label: string) => act(async () => button(label).click());
const methods = () => app.command.mock.calls.map(([method]) => method);
beforeEach(() => {
  (globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;
  vi.resetAllMocks();
  app.footer = 82;
  app.current = true;
  app.command.mockResolvedValue({monoId:"m1"});
  app.confirmMono.mockResolvedValue(true);
  container = document.createElement("div");
  root = createRoot(container);
  render();
  act(() => {
    const input = container.querySelector("input")!;
    input.value = "Nina";
    input.dispatchEvent(new Event("input", {bubbles:true}));
  });
});
afterEach(() => {
  act(() => root.unmount());
  forgetMonoCreation("desktop");
});

it("keeps the name field flexible and reserves the measured Create footer at both sizes", () => {
  expect(app.input).toMatchObject({ minHeight: 56, paddingVertical: 12, textAlignVertical: "center" });
  expect(app.input).not.toHaveProperty("height");
  expect([app.padding, app.mask]).toEqual([102, 106]);
  app.footer = 110.5;
  render();
  expect([app.padding, app.mask]).toEqual([131, 135]);
  app.footer = 82;
  render();
  expect([app.padding, app.mask]).toEqual([102, 106]);
});

it("freezes the submitted look including gestures and submits once", async () => {
  let finish!: (result: { monoId: string }) => void;
  app.command.mockReturnValueOnce(new Promise((done) => { finish = done; }));
  await tap("Blue");
  await tap("fox");
  app.haptic.mockClear();
  act(() => { button("Create").click(); button("Create").click(); button("Orange").click(); });
  expect(app.blocked).toBe(true);
  expect(button("Orange").disabled).toBe(true);
  expect(button("cat").getAttribute("aria-disabled")).toBe("true");
  expect(button("Blue").getAttribute("aria-checked")).toBe("true");
  expect(container.querySelector("input")?.disabled).toBe(true);
  expect(app.haptic).not.toHaveBeenCalled();
  await act(async () => finish({monoId:"m1"}));
  expect(methods()).toEqual(["mono.create", "mono.update"]);
  expect(app.command).toHaveBeenLastCalledWith("mono.update", {
    monoId:"m1", name:"Nina", color:"#459cf7", mascot:"fox",
  });
  expect(app.blocked).toBe(false);
  expect(app.opened).toHaveBeenCalledExactlyOnceWith("m1");
});

it.each(["configure", "select", "refresh"])("resumes only the failed %s step after reopening", async (stage) => {
  if (stage === "configure") app.command.mockResolvedValueOnce({monoId:"m1"}).mockRejectedValueOnce(new Error("Refused"));
  if (stage === "select") app.select.mockRejectedValueOnce(new Error("Full"));
  if (stage === "refresh") app.confirmMono.mockResolvedValueOnce(false);
  await tap("Create");
  expect(container.textContent).toContain("Mono created");
  expect(app.opened).not.toHaveBeenCalled();
  act(() => root.render(null));
  render();
  expect(container.querySelector("input")?.value).toBe("Nina");
  await tap("Retry this step");
  expect(methods()).toEqual(stage === "configure" ? ["mono.create","mono.update","mono.update"] : ["mono.create","mono.update"]);
  expect(app.select).toHaveBeenCalledTimes(stage === "select" ? 2 : 1);
  expect(app.select).toHaveBeenLastCalledWith({monoIds:["old","m1"],projectIds:["work"]});
  expect(app.opened).toHaveBeenCalledExactlyOnceWith("m1");
});

it("only queries the original command after a lost response, even if the desktop forgot it", async () => {
  app.command.mockRejectedValueOnce(new Error("connection lost"))
    .mockResolvedValueOnce({state:"unknown"})
    .mockResolvedValueOnce({state:"done",result:{monoId:"recovered"}});
  await tap("Create");
  expect(app.opened).not.toHaveBeenCalled();
  await tap("Check creation status");
  expect(methods()).toEqual(["mono.create","command.status","command.status","mono.update"]);
  expect(app.command.mock.calls[2][1]).toEqual({commandId:"same-id"});
  expect(app.opened).toHaveBeenCalledExactlyOnceWith("recovered");
});

it("does not update the wrong computer after a switch", async () => {
  app.command.mockImplementationOnce(async () => { app.current = false; return {monoId:"m1"}; });
  await tap("Create");
  expect(methods()).toEqual(["mono.create"]);
  expect(app.opened).not.toHaveBeenCalled();
});
