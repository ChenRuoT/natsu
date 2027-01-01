import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { Markdown } from "@/features/sessions/Markdown";
vi.mock("@/features/connection/nativeLink", () => ({ hasTextSelection: undefined }));

const wordColor = vi.hoisted(() => vi.fn((color: string) => color));
const clipboard = vi.hoisted(() => ({ setStringAsync: vi.fn() }));
vi.mock("expo-clipboard", () => clipboard);
vi.mock("@/ui/Icon", () => ({ Icon: ({ name }: { name: string }) => <span>{name}</span> }));
vi.mock("@/features/files/FileTypeIcon", () => ({
  FileTypeIcon: ({ name }: { name: string }) => <span data-file-icon={name} />,
}));
vi.mock("@/ui/theme", () => ({
  themedStyles: () => () => ({}),
  useColors: () => ({ content: "#fff", muted: "#aaa" }),
  withAlpha: wordColor,
}));
vi.mock("react-native", () => ({
  Platform: { OS: "android", select: () => "monospace" },
  StyleSheet: { hairlineWidth: 1 },
  Linking: { openURL: vi.fn() },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  Pressable: ({ children, onPress, accessibilityLabel }: {
    children?: ReactNode; onPress: () => void; accessibilityLabel: string;
  }) => <button onClick={onPress} aria-label={accessibilityLabel}>{children}</button>,
}));

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
const render = (text: string) => act(() => root.render(<Markdown text={text} />));
const buttons = () => Array.from(container.querySelectorAll("button"));
const copy = async (index = 0) => act(async () => { buttons()[index].click(); });

beforeEach(() => {
  vi.useFakeTimers();
  wordColor.mockClear();
  clipboard.setStringAsync.mockReset().mockResolvedValue(true);
  container = document.createElement("div");
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  vi.useRealTimers();
});

it("never builds per-word spans for a settled Android history page, including its first render", () => {
  const page = Array.from({ length: 20 }, () => "test ".repeat(480)).join("\n\n");
  render(page);
  expect(container.querySelectorAll("span")).toHaveLength(20);
  expect(container.textContent?.match(/test/g)).toHaveLength(9600);
  expect(wordColor).not.toHaveBeenCalled();
});

it("keeps an address inside inline code inert and avoids interactive files inside a link label", () => {
  render("`https://sample.test` and [`path.ts`](https://other.test)");
  expect(container.textContent).toBe("https://sample.test and path.ts");
  expect(container.querySelector("[data-file-icon]")).toBeNull();
});

it("bounds a large Android fade without losing any of the reply", () => {
  const text = "word ".repeat(500);
  act(() => root.render(<Markdown text={text} animate />));
  expect(container.textContent?.match(/word/g)).toHaveLength(500);
  expect(wordColor).toHaveBeenCalledTimes(32);
  expect(container.querySelectorAll("span span")).toHaveLength(32);
  act(() => vi.advanceTimersByTime(600));
  expect(container.querySelectorAll("span span")).toHaveLength(0);
});

it("copies only the selected fence body and confirms success temporarily", async () => {
  render("Prose\n\n```md\n# Heading\n\n  **literal** 👋\n```\n\n~~~sh\necho hi\n~~~");
  expect(buttons()).toHaveLength(2);
  await copy();
  expect(clipboard.setStringAsync).toHaveBeenLastCalledWith("# Heading\n\n  **literal** 👋");
  expect(buttons()[0].getAttribute("aria-label")).toBe("Copied");
  expect(buttons()[0].textContent).toBe("check");
  act(() => vi.advanceTimersByTime(2000));
  expect(buttons()[0].getAttribute("aria-label")).toBe("Copy code");
  await copy(1);
  expect(clipboard.setStringAsync).toHaveBeenLastCalledWith("echo hi");
});

it.each([
  ["md", "code.md"], ["markdown", "code.md"], ["typescript", "code.ts"],
  ["python", "code.py"], ["bash", "code.sh"], ["c++", "code.cpp"],
  ["custom", "code.custom"], ["", "code.text"],
])("shows the language and matching file icon for %s", (language, fileName) => {
  render(`\`\`\`${language}\nbody\n\`\`\``);
  expect(container.querySelector("[data-file-icon]")?.getAttribute("data-file-icon")).toBe(fileName);
  expect(container.textContent).toContain(language || "text");
  expect(buttons()[0].getAttribute("aria-label")).toBe("Copy code");
});

it("copies the latest contents of an unfinished fence", async () => {
  render("```\nfirst");
  await copy();
  expect(clipboard.setStringAsync).toHaveBeenLastCalledWith("first");
  render("```\nfirst\nsecond");
  await copy();
  expect(clipboard.setStringAsync).toHaveBeenLastCalledWith("first\nsecond");
});

it("keeps the action available after a clipboard failure", async () => {
  render("```\ntext\n```");
  clipboard.setStringAsync.mockRejectedValueOnce(new Error("Unavailable"));
  await copy();
  expect(buttons()[0].getAttribute("aria-label")).toBe("Copy code");
  await copy();
  expect(buttons()[0].getAttribute("aria-label")).toBe("Copied");
});

it("clears confirmation when the fence body changes", async () => {
  render("```\nfirst");
  await copy();
  expect(buttons()[0].getAttribute("aria-label")).toBe("Copied");
  render("```\nfirst\nsecond");
  expect(buttons()[0].getAttribute("aria-label")).toBe("Copy code");
  expect(vi.getTimerCount()).toBe(0);
});

it("ignores a clipboard completion for an earlier fence body", async () => {
  let complete!: (saved: boolean) => void;
  clipboard.setStringAsync.mockReturnValueOnce(new Promise<boolean>((resolve) => { complete = resolve; }));
  render("```\nfirst");
  await copy();
  render("```\nfirst\nsecond");
  await act(async () => { complete(true); });
  expect(buttons()[0].getAttribute("aria-label")).toBe("Copy code");
  expect(vi.getTimerCount()).toBe(0);
  await copy();
  expect(buttons()[0].getAttribute("aria-label")).toBe("Copied");
});

it("does not confirm when the clipboard resolves false", async () => {
  render("```\ntext\n```");
  clipboard.setStringAsync.mockResolvedValueOnce(false);
  await copy();
  expect(buttons()[0].getAttribute("aria-label")).toBe("Copy code");
  expect(vi.getTimerCount()).toBe(0);
  await copy();
  expect(buttons()[0].getAttribute("aria-label")).toBe("Copied");
});
