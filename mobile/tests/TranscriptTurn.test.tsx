import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { TranscriptTurn } from "@/features/sessions/TranscriptTurn";
import type { WorkPhase } from "@/features/workspace/types";

type Children = { children?: ReactNode };
vi.mock("react-native", () => ({
  View: ({ children }: Children) => <div>{children}</div>,
  Text: ({ children }: Children) => <span>{children}</span>,
  StyleSheet: { hairlineWidth: 1 },
  Pressable: ({ children, onPress, disabled, accessibilityLabel }: Children & {
    onPress: () => void; disabled: boolean; accessibilityLabel: string;
  }) => <button disabled={disabled} aria-label={accessibilityLabel} onClick={onPress}>{children}</button>,
}));
vi.mock("expo-haptics", () => ({ selectionAsync: vi.fn() }));
vi.mock("expo-clipboard", () => ({}));
vi.mock("@/features/settings/toolCalls", () => ({ useCollapsedToolCalls: () => [true] }));
vi.mock("@/features/mascots/PixelMascot", () => ({ PixelMascot: () => null }));
vi.mock("@/features/sessions/Markdown", () => ({ Markdown: ({ text }: {text: string}) => <p>{text}</p> }));
vi.mock("@/features/sessions/MonoCards", () => ({}));
vi.mock("@/features/sessions/LaunchedSessionCard", () => ({}));
vi.mock("@/features/sessions/TurnMetricsSheet", () => ({}));
vi.mock("@/features/sessions/ProviderLogo", () => ({ ProviderLogo: () => null }));
vi.mock("@/ui/StatusAnnouncement", () => ({ useAnnounceStatus: () => vi.fn() }));
vi.mock("@/ui/Collapsible", () => ({
  Collapsible: ({ children, open }: Children & {open: boolean}) => open ? children : null,
}));
vi.mock("@/ui/Icon", () => ({ Icon: () => null }));
vi.mock("@/ui/Shimmer", () => ({ Shimmer: ({ children }: Children) => children }));
vi.mock("@/ui/theme", () => ({
  useColors: () => ({}), withAlpha: () => "",
  themedStyles: () => () => ({}),
}));

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  root = createRoot(container);
});
afterEach(() => act(() => root.unmount()));

function render(phase: Partial<WorkPhase>) {
  act(() => root.render(<TranscriptTurn turn={{ id: "one", items: [
    { type: "header", id: "h", live: false, label: "Finished", entries: [
      { type: "phase", id: "p", kind: "research", title: "Reading", steps: [], ...phase },
    ] },
    { type: "text", id: "a", text: "Fallback answer" },
  ] }} onError={vi.fn()} />));
}

it.each([
  [undefined, "Tool failed"],
  ["failed", "Tool failed"],
  ["cancelled", "Tool cancelled"],
  ["rejected", "Tool rejected"],
] as const)("keeps %s visible in both folds and beside the affected tool", (issue, label) => {
  render({ steps: [{id: "t", label: "Read file", failed: true, issue}] });
  const fold = container.querySelector("button")!;
  expect(fold.textContent).toContain(label);
  expect(fold.getAttribute("aria-label")).toContain(label);
  expect(container.textContent).toContain("Fallback answer");
  act(() => fold.click());
  const phase = container.querySelectorAll("button")[1];
  expect(phase.textContent).toContain(label);
  expect(phase.getAttribute("aria-label")).toContain(label);
  expect(container.textContent).not.toContain("Read file");
  act(() => phase.click());
  expect(container.textContent).toContain(`${label} · Read file`);
});

it("keeps a clipped failure and never fabricates a result for a legacy title", () => {
  render({ issues: ["failed"], omittedSteps: 1 });
  expect(container.textContent).toContain("Tool failed");
  act(() => container.querySelector("button")!.click());
  expect(container.textContent).toContain("Some step details are unavailable");
  render({});
  expect(container.textContent).not.toMatch(/Tool|unavailable|success/i);
});
