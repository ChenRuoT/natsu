// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { SwarmRun } from "../model/types";
import { SwarmBoard } from "./SwarmBoard";

function sampleRun(): SwarmRun {
  const now = Date.parse("2026-04-12T10:00:00Z");
  return {
    version: 1,
    id: "swarm-1",
    leadId: "lead-session",
    title: "Refactor API",
    goal: "Refactor API and add tests",
    workspace: {
      id: "ws-1",
      projectCwd: "/tmp/project",
      checkoutCwd: "/tmp/project",
      kind: "main",
    },
    status: "active",
    limits: { active: 2, turns: 12 },
    choices: [],
    members: [
      {
        name: "api",
        sessionId: "s-api",
        role: "Implements API endpoints",
        harness: "codex",
        model: "gpt-5.4",
        files: ["src/api/**"],
        scopes: ["src/api/**"],
        watches: [],
        state: "idle",
        seen: 4,
        turns: 2,
      },
      {
        name: "tests",
        sessionId: "s-tests",
        role: "Writes integration tests",
        harness: "claude",
        model: "claude-sonnet-4-6",
        files: ["src/tests/**"],
        scopes: ["src/tests/**"],
        watches: ["api"],
        state: "idle",
        seen: 4,
        turns: 1,
      },
      {
        name: "docs",
        sessionId: "s-docs",
        role: "Updates docs",
        harness: "codex",
        model: "gpt-5.4",
        files: [],
        scopes: [],
        watches: [],
        state: "idle",
        seen: 0,
        turns: 0,
      },
    ],
    posts: [
      {
        n: 1,
        from: "lead",
        to: ["api"],
        text: "Please update the API contract.",
        at: now,
      },
      {
        n: 2,
        from: "api",
        to: ["tests"],
        text: "Done! @tests please verify.",
        at: now + 60_000,
      },
      {
        n: 3,
        from: "tests",
        to: ["lead"],
        text: "All tests pass @lead.",
        at: now + 120_000,
      },
      {
        n: 4,
        from: "lead",
        to: ["api"],
        text: "Round 2 follow-up for @api.",
        at: now + 180_000,
      },
    ],
    turns: 4,
    leadSeen: 4,
    announced: [],
    startedAt: now,
    cli: "natsu",
    epoch: "1",
    requests: {},
  };
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("matchMedia", () => ({ matches: true }));
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

async function render(run: SwarmRun = sampleRun()) {
  await act(async () => {
    root.render(createElement(SwarmBoard, { run }));
  });
}

it("groups posts by round into sections and valid ordered lists without separator list items", async () => {
  await render();

  const roundSections = Array.from(
    container.querySelectorAll('section[aria-label^="Round "]'),
  );
  expect(roundSections.map((s) => s.getAttribute("aria-label"))).toEqual([
    "Round 1",
    "Round 2",
  ]);

  const lists = Array.from(container.querySelectorAll("ol"));
  expect(lists.map((ol) => ol.getAttribute("aria-label"))).toEqual([
    "Round 1 posts",
    "Round 2 posts",
  ]);

  // Every <ol> contains only <li> post children and never role="separator".
  expect(container.querySelector('ol [role="separator"]')).toBeNull();
  for (const ol of lists) {
    const children = Array.from(ol.children);
    expect(children.length).toBeGreaterThan(0);
    for (const child of children) {
      expect(child.tagName).toBe("LI");
      expect(child.getAttribute("role")).toBeNull();
      expect(child.hasAttribute("data-post")).toBe(true);
    }
  }

  expect(lists[0].children).toHaveLength(3);
  expect(lists[1].children).toHaveLength(1);
  expect(roundSections[0].querySelector(".swarm-round")?.textContent).toContain(
    "3 posts",
  );
  expect(roundSections[1].querySelector(".swarm-round")?.textContent).toContain(
    "1 post",
  );
});

it("renders only the empty-state paragraph without empty round sections or lists when filtered", async () => {
  await render();

  const nav = container.querySelector('nav[aria-label="Members"]')!;
  const docsButton = Array.from(nav.querySelectorAll("button")).find((btn) =>
    btn.textContent?.includes("docs"),
  )!;
  await act(async () => {
    docsButton.click();
  });

  expect(container.textContent).toContain("No posts from or to docs");
  expect(
    container.querySelectorAll('section[aria-label^="Round "]'),
  ).toHaveLength(0);
  expect(container.querySelectorAll("ol")).toHaveLength(0);
});

it("scrolls to and flashes the target post on mention jump, clearing a hiding filter", async () => {
  await render();

  const scrollIntoView = vi.fn();
  const nav = container.querySelector('nav[aria-label="Members"]')!;
  const testsButton = Array.from(nav.querySelectorAll("button")).find((btn) =>
    btn.textContent?.includes("tests"),
  )!;

  // Filter by "tests", which hides post #4 (lead -> api).
  await act(async () => {
    testsButton.click();
  });
  expect(container.querySelector('[data-post="4"]')).toBeNull();

  // Click @lead in post #3 (tests -> lead) which jumps to post #4 (or lead's latest post).
  const leadMention = Array.from(
    container.querySelectorAll<HTMLButtonElement>("button.swarm-mention-link"),
  ).find((btn) => btn.textContent === "@lead")!;

  // Stub scrollIntoView on Element.prototype so newly mounted target receives it.
  const protoSpy = vi
    .spyOn(HTMLElement.prototype, "scrollIntoView")
    .mockImplementation(scrollIntoView);

  await act(async () => {
    leadMention.click();
  });

  const target = container.querySelector('[data-post="4"]');
  expect(target).not.toBeNull();
  expect(target?.getAttribute("data-flash")).toBe("");
  expect(scrollIntoView).toHaveBeenCalledWith({
    block: "nearest",
    behavior: "auto",
  });
  protoSpy.mockRestore();
});
