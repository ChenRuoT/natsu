import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { UnconfirmedCommandError } from "@/features/connection/linkErrors";
import { resolveChoices, type Unsettled } from "@/features/connection/receipts";
import { MonoChoose, MonoChoices } from "@/features/sessions/MonoCards";

type Box = { children?: ReactNode };
vi.mock("react-native", () => ({
  View: ({ children }: Box) => <div>{children}</div>,
  Text: ({ children }: Box) => <span>{children}</span>,
  Pressable: ({ children, onPress, disabled, accessibilityState }: Box & {
    onPress: () => void; disabled: boolean; accessibilityState: { checked: boolean; busy: boolean };
  }) => (
    <button disabled={disabled} aria-checked={accessibilityState.checked}
      aria-busy={accessibilityState.busy} onClick={onPress}>{children}</button>
  ),
}));
vi.mock("@/features/connection/nativeLink", () => ({}));
vi.mock("expo-sqlite/kv-store", () => ({}));
vi.mock("expo-haptics", () => ({ selectionAsync: vi.fn() }));
vi.mock("expo-router", () => ({}));
vi.mock("@/ui/Icon", () => ({ Icon: () => null }));
vi.mock("@/ui/theme", () => ({
  useColors: () => ({}), withAlpha: () => "",
  themedStyles: () => () => ({}),
}));

const send = vi.fn<() => Promise<void>>();
let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
const scope = "computer\nmono:a";
function render(prompt = "card", chosen?: string, receipts: Unsettled[] = [], ready = true, owner = scope) {
  act(() => root.render(
    <MonoChoose value={{ scope: owner, ready, send, receipts }}>
      <MonoChoices prompt={prompt} options={["Review", "Wait"]} chosen={chosen} />
    </MonoChoose>,
  ));
}
const button = (n: number) => container.querySelectorAll("button")[n];
const checked = (n: number) => button(n).getAttribute("aria-checked");
beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  send.mockReset().mockResolvedValue(undefined);
  container = document.createElement("div");
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  resolveChoices(scope);
  resolveChoices("other\nmono:a");
});

it("locks synchronously without claiming success, survives remount and lets the user retry a refusal", async () => {
  let reject!: (reason: Error) => void;
  send.mockReturnValueOnce(new Promise((_, fail) => { reject = fail; }));
  render();
  act(() => { button(0).click(); button(1).click(); });
  expect(send).toHaveBeenCalledExactlyOnceWith("Review", "card");
  expect(checked(0)).toBe("false");
  expect(button(1).disabled).toBe(true);
  act(() => root.render(null));
  render();
  expect(container.textContent).toContain("Sending reply");
  await act(async () => reject(new Error("Refused")));
  expect(container.textContent).toContain("Refused");
  expect(checked(0)).toBe("false");
  expect(button(0).disabled || button(1).disabled).toBe(false);
  await act(async () => button(1).click());
  expect(send).toHaveBeenLastCalledWith("Wait", "card");
  expect(checked(1)).toBe("true");
  expect(button(0).disabled).toBe(true);
});

it("accepts the authoritative choice and ignores a late rejection even with the same labels", async () => {
  let reject!: (e: Error) => void;
  send.mockReturnValueOnce(new Promise((_, fail) => { reject = fail; }));
  render();
  act(() => button(0).click());
  render("card", "Wait");
  await act(async () => reject(new Error("Late")));
  expect(checked(0)).toBe("false");
  expect(checked(1)).toBe("true");
  expect(container.textContent).not.toContain("Late");
  render("next");
  expect(button(0).disabled).toBe(false);
  expect(checked(1)).toBe("false");
});

it("does not replay a choice with a pending or indeterminate receipt", async () => {
  render("card", undefined, [], false);
  expect(button(0).disabled).toBe(true);
  const receipt = { id: "command", scope, computer: "computer", state: "checking", prompt: "card" } as const;
  render("card", undefined, [receipt]);
  expect(container.textContent).toContain("Checking delivery");
  expect(button(0).disabled).toBe(true);
  render("other", undefined, [receipt]);
  expect(button(0).disabled).toBe(false);
  render();
  send.mockRejectedValueOnce(new UnconfirmedCommandError("Unknown"));
  await act(async () => button(0).click());
  act(() => root.render(null));
  render();
  expect(button(0).disabled).toBe(true);
  expect(checked(0)).toBe("false");
  expect(container.textContent).toContain("uncertain");
  render("card", undefined, [], true, "other\nmono:a");
  expect(button(0).disabled).toBe(false);
  expect(send).toHaveBeenCalledOnce();
});

it("revokes an in-flight choice on reset before reusing an item ID", async () => {
  let finish!: () => void;
  send.mockReturnValueOnce(new Promise((done) => { finish = done; }));
  render();
  act(() => button(0).click());
  act(() => resolveChoices(scope));
  await act(async () => finish());
  expect(button(0).disabled).toBe(false);
  expect(checked(0)).toBe("false");
});
