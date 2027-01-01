import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { MessageLink } from "@/features/sessions/MessageLink";

type Touch = { nativeEvent: { pageX: number; pageY: number; timestamp: number } };
type Link = {
  children?: ReactNode;
  onPressIn: (event: Touch) => void;
  onLongPress: () => void;
  onPress: (event: Touch) => void;
  onAccessibilityAction: (event: { nativeEvent: { actionName: string } }) => void;
};
type Action = { text: string; onPress?: () => void };
const native = vi.hoisted(() => ({
  alert: vi.fn(),
  launch: vi.fn(),
  copy: vi.fn(),
  openFile: vi.fn(),
  selected: vi.fn(),
}));
vi.mock("expo-clipboard", () => ({ setStringAsync: native.copy }));
vi.mock("@/features/connection/nativeLink", () => ({ hasTextSelection: native.selected }));
vi.mock("react-native", () => ({
  Alert: { alert: native.alert },
  Linking: { openURL: native.launch },
  Text: (props: Link) => { link = props; return <span>{props.children}</span>; },
}));
let link: Link;
let root: ReturnType<typeof createRoot>;
const url = "HTTPS://example.invalid/a_(b)?s=a%2Fb#part";
const touch = (pageX = 20) => ({ nativeEvent: { pageX, pageY: 12, timestamp: 123 } });
const render = (href = url, project = true) => act(() => root.render(
  <MessageLink href={href} label="Report" openFile={project ? native.openFile : undefined}>Report</MessageLink>,
));
const tap = async () => { link.onPressIn(touch()); await link.onPress(touch()); };
const action = (name: string) => {
  const buttons: Action[] = native.alert.mock.calls.at(-1)![2];
  expect(buttons.length).toBeLessThanOrEqual(3);
  buttons.find(button => button.text === name)!.onPress!();
};
beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.resetAllMocks();
  native.selected.mockReturnValue(false);
  native.copy.mockResolvedValue(true);
  root = createRoot(document.createElement("div"));
  render();
});
afterEach(() => act(() => root.unmount()));

it("offers the original destination when the system cannot dispatch a web link", async () => {
  native.launch.mockRejectedValueOnce(new Error("no receiver"));
  await tap();
  expect(native.launch).toHaveBeenCalledExactlyOnceWith("https://example.invalid/a_(b)?s=a%2Fb#part");
  expect(native.alert.mock.calls[0].slice(0, 2)).toEqual(["No app opened this link", url]);
  action("Copy address");
  expect(native.copy).toHaveBeenCalledExactlyOnceWith(url);
  expect(native.openFile).not.toHaveBeenCalled();
});

it("keeps long press, movement, active selection and a changing link from navigating", async () => {
  link.onPressIn(touch());
  link.onLongPress();
  await link.onPress(touch());
  action("Copy label");
  expect(native.copy).toHaveBeenCalledExactlyOnceWith("Report");
  link.onPressIn(touch());
  await link.onPress(touch(90));
  native.selected.mockReturnValueOnce(true);
  await tap();
  expect(native.selected).toHaveBeenLastCalledWith(123);
  link.onPressIn(touch());
  render("other.md");
  link.onPress(touch());
  expect(native.launch).not.toHaveBeenCalled();
  expect(native.openFile).not.toHaveBeenCalled();
  await tap();
  expect(native.openFile).toHaveBeenCalledExactlyOnceWith("other.md");
});

it("offers copy and retry when the project is unavailable or writing the clipboard fails", async () => {
  render("demo%20file.md", false);
  await tap();
  expect(native.alert.mock.calls[0][1]).toBe("demo%20file.md");
  native.copy.mockResolvedValueOnce(false);
  action("Copy path");
  await Promise.resolve();
  expect(native.alert.mock.calls.at(-1)![0]).toContain("clipboard");
  render("next.md");
  action("Try again");
  expect(native.copy.mock.calls).toEqual([["demo%20file.md"], ["demo%20file.md"]]);
  link.onAccessibilityAction({ nativeEvent: { actionName: "copyAddress" } });
  expect(native.copy).toHaveBeenLastCalledWith("next.md");
  expect(native.launch).not.toHaveBeenCalled();
  expect(native.openFile).not.toHaveBeenCalled();
});

it.each(["intent://app", "https://bad host", "/absolute/text", "../other.ts"])(
  "does not dispatch %s to either handler", async href => {
    render(href);
    await tap();
    expect(native.alert.mock.calls[0][1]).toBe(href);
    expect(native.launch).not.toHaveBeenCalled();
    expect(native.openFile).not.toHaveBeenCalled();
  },
);
