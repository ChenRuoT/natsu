import { describe, expect, it, vi } from "vitest";
import type { MobileTurn } from "./mobileTranscript";
import { turnsBefore, watchUpdate, watchWindow } from "./mobileWatch";

const turn = (id: string, text: string): MobileTurn => ({
  id,
  items: [{ type: "text", id: `${id}:a`, text }],
});

describe("mobile watch frames", () => {
  it("names the running turn, and clears it when the turn ends", () => {
    const base = { older: false, turns: [turn("a", "text")] };
    const first = watchUpdate(null, { ...base, busy: true, runId: "one" })!;
    expect(first.update).toMatchObject({ runId: "one" });
    const next = watchUpdate(first.baseline, {
      ...base,
      busy: true,
      runId: "two",
    })!;
    expect(next.update).toMatchObject({ runId: "two" });
    const ended = watchUpdate(next.baseline, {
      ...base,
      busy: false,
      runId: null,
    })!;
    expect(ended.update).toMatchObject({ runId: null });
  });

  it("sends waiting approvals when they change, and none from a node that cannot decide", () => {
    const base = { busy: true, older: false, turns: [turn("a", "text")] };
    expect(watchUpdate(null, base)!.update).not.toHaveProperty("approvals");
    const approvals = [
      {
        instance: "r:1:h",
        title: "Run",
        detail: "make",
        complete: true,
        allowOnce: true,
      },
    ];
    const first = watchUpdate(null, { ...base, approvals })!;
    expect(first.update).toMatchObject({ approvals });
    expect(
      watchUpdate(first.baseline, { ...base, approvals: [...approvals] }),
    ).toBeNull();
    const decided = watchUpdate(first.baseline, { ...base, approvals: [] })!;
    expect(decided.update).toMatchObject({ approvals: [], turns: [] });
  });

  it("keeps snapshots for new turns, small replacements, and phones without incremental support", () => {
    const previous = turn("a", "before");
    const first = watchUpdate(
      null,
      { busy: true, older: false, turns: [previous] },
      true,
    )!;
    const turns = [turn("a", "replacement"), turn("b", "new")];
    for (const incremental of [false, true]) {
      const next = watchUpdate(
        first.baseline,
        { busy: true, older: false, turns },
        incremental,
      )!;
      expect(next.update).toEqual({
        busy: true,
        older: false,
        order: ["a", "b"],
        turns,
      });
    }
  });

  it("sends the pending question first and when it changes, null once answered", () => {
    const question = {
      requestId: 3,
      questions: [
        {
          id: "q",
          prompt: "Which?",
          multiSelect: false,
          allowCustom: true,
          options: [{ id: "a", label: "A" }],
        },
      ],
    };
    const turns = [turn("a", "text")];
    const first = watchUpdate(null, { busy: true, older: false, turns });
    expect(first!.update).toMatchObject({ question: null });
    const asked = watchUpdate(first!.baseline, {
      busy: true,
      older: false,
      turns,
      question,
    });
    expect(asked!.update).toEqual({
      busy: true,
      older: false,
      order: ["a"],
      turns: [],
      question,
    });
    expect(
      watchUpdate(asked!.baseline, {
        busy: true,
        older: false,
        turns,
        question,
      }),
    ).toBeNull();
    const answered = watchUpdate(asked!.baseline, {
      busy: true,
      older: false,
      turns,
      question: null,
    });
    expect(answered!.update).toMatchObject({ question: null });
  });

  it("sends everything first, then only the turn that changed", () => {
    const first = watchUpdate(null, {
      busy: true,
      older: false,
      turns: [turn("a", "done"), turn("b", "Wor")],
    })!;
    expect(first.update).toMatchObject({
      order: ["a", "b"],
      turns: { length: 2 },
    });

    const next = watchUpdate(first.baseline, {
      busy: true,
      older: false,
      turns: [turn("a", "done"), turn("b", "Working")],
    })!;
    expect(next.update).toEqual({
      busy: true,
      older: false,
      order: ["a", "b"],
      turns: [turn("b", "Working")],
    });

    expect(
      watchUpdate(next.baseline, {
        busy: true,
        older: false,
        turns: [turn("a", "done"), turn("b", "Working")],
      }),
    ).toBeNull();
    expect(
      watchUpdate(next.baseline, {
        busy: false,
        older: false,
        turns: [turn("a", "done"), turn("b", "Working")],
      })?.update,
    ).toEqual({ busy: false, older: false, order: ["a", "b"], turns: [] });
  });

  it("opens on the latest turns and grows from there", () => {
    const ids = ["a", "b", "c", "d", "e"];
    const opened = watchWindow(ids, null, 2);
    expect(opened).toEqual({ start: 3, from: "d", older: true });
    expect(watchWindow([...ids, "f"], opened.from, 2).start).toBe(3);
    expect(watchWindow(ids, "gone", 10)).toEqual({
      start: 0,
      from: "a",
      older: false,
    });
  });

  it("pages in the turns before the window", () => {
    const ids = ["a", "b", "c", "d", "e"];
    expect(turnsBefore(ids, "d", 2)).toEqual({ start: 1, end: 3, older: true });
    expect(turnsBefore(ids, "b", 5)).toEqual({
      start: 0,
      end: 1,
      older: false,
    });
    expect(() => turnsBefore(ids, "gone", 2)).toThrow();
  });
});

it("propagates reset metadata, automatic preference changes and clearing with unchanged turns", () => {
  const conversation = { busy: false, older: false, turns: [] };
  const usageLimit = {
    token: "a",
    resetsAt: 123456,
    resumeAtReset: false,
    canResume: false,
    canAutoResume: true,
    resetLabel: "Resets tomorrow",
    limitation: "Keep desktop open",
  };
  const initial = watchUpdate(null, { ...conversation, usageLimit })!;
  expect(initial.update).toMatchObject({ usageLimit });
  expect(
    watchUpdate(initial.baseline, { ...conversation, usageLimit }),
  ).toBeNull();
  const armed = { ...usageLimit, token: "b", resumeAtReset: true };
  const next = watchUpdate(initial.baseline, {
    ...conversation,
    usageLimit: armed,
  })!;
  expect(next.update).toMatchObject({ usageLimit: armed, turns: [] });
  const cleared = watchUpdate(next.baseline, conversation)!;
  expect(cleared.update).toMatchObject({ usageLimit: null });
});

describe("structured baseline diffing and reference short-circuiting", () => {
  it("skips JSON.stringify and JSON.parse for unchanged historical turn references", () => {
    const history = Array.from({ length: 50 }, (_, i) =>
      turn(`h-${i}`, `Historical turn ${i} `.repeat(20)),
    );
    const liveBefore = turn("live", "Streaming prefix ".repeat(100));
    const first = watchUpdate(
      null,
      { busy: true, older: false, turns: [...history, liveBefore] },
      true,
    )!;

    const stringifySpy = vi.spyOn(JSON, "stringify");
    const parseSpy = vi.spyOn(JSON, "parse");

    const liveAfter = turn(
      "live",
      `${liveBefore.items[0].type === "text" ? liveBefore.items[0].text : ""}delta`,
    );
    const next = watchUpdate(
      first.baseline,
      { busy: true, older: false, turns: [...history, liveAfter] },
      true,
    )!;

    expect(parseSpy).not.toHaveBeenCalled();
    // Ensure none of the 50 historical turns were passed to JSON.stringify
    for (const call of stringifySpy.mock.calls) {
      expect(history).not.toContain(call[0]);
    }
    expect(next.update).toMatchObject({
      turns: [],
      patches: [
        {
          id: "live",
          edits: [
            expect.objectContaining({
              path: ["items", 0, "text"],
              append: "delta",
            }),
          ],
        },
      ],
    });
    stringifySpy.mockRestore();
    parseSpy.mockRestore();
  });

  it("handles freshly constructed equal turns and undefined properties identically to JSON", () => {
    const before: MobileTurn = {
      id: "a",
      items: [
        {
          type: "header",
          id: "a:header",
          live: true,
          model: "Claude",
          startedAt: undefined,
          entries: [],
        },
      ],
    };
    for (const incremental of [false, true]) {
      const first = watchUpdate(
        null,
        { busy: true, older: false, turns: [before] },
        incremental,
      )!;
      // Structurally equal fresh object with omitted undefined field -> no update
      const equalFresh: MobileTurn = {
        id: "a",
        items: [
          {
            type: "header",
            id: "a:header",
            live: true,
            model: "Claude",
            entries: [],
          },
        ],
      };
      expect(
        watchUpdate(
          first.baseline,
          { busy: true, older: false, turns: [equalFresh] },
          incremental,
        ),
      ).toBeNull();
    }

    // Defined property becoming undefined emits a remove edit in incremental mode
    const longBefore: MobileTurn = {
      id: "a",
      items: [
        { type: "text", id: "t", text: "stable ".repeat(500) },
        {
          type: "header",
          id: "a:header",
          live: true,
          model: "Claude",
          entries: [],
        },
      ],
    };
    const first = watchUpdate(
      null,
      { busy: true, older: false, turns: [longBefore] },
      true,
    )!;
    const longAfter: MobileTurn = {
      id: "a",
      items: [
        longBefore.items[0],
        {
          type: "header",
          id: "a:header",
          live: false,
          model: undefined,
          entries: [],
        },
      ],
    };
    const settled = watchUpdate(
      first.baseline,
      { busy: false, older: false, turns: [longAfter] },
      true,
    )!;
    expect(settled.update).toMatchObject({
      turns: [],
      patches: [
        {
          id: "a",
          edits: expect.arrayContaining([
            { path: ["items", 1, "model"], remove: true },
            { path: ["items", 1, "live"], value: false },
          ]),
        },
      ],
    });
  });
});
