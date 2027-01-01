import { describe, expect, it, vi } from "vitest";
import { newSession } from "../../../testSession";
import type { Block } from "../../sessions/model/session";
import { MobileTranscriptCache, mobileTranscript } from "./mobileTranscript";

const at = Date.UTC(2026, 9, 13, 9);

function session(blocks: Block[]) {
  return { ...newSession("claude", "/repo"), blocks };
}

const prompt = (id: string, text: string, extra: Partial<Block> = {}) =>
  ({
    id,
    role: "user",
    text,
    startedAt: at,
    durationMs: 64_000,
    ...extra,
  }) as Block;
const tool = (id: string, title: string) =>
  ({
    id,
    role: "tool",
    text: title,
    tool: { kind: "read", title, status: "completed" },
  }) as Block;
const reply = (id: string, text: string, extra: Partial<Block> = {}) =>
  ({ id, role: "assistant", text, ...extra }) as Block;

describe("mobile transcript", () => {
  const call = (id: string, status: string): Block => {
    const block = tool(id, "Read src/app.ts");
    return { ...block, tool: { ...block.tool, status } };
  };

  it.each([
    ["failed", "failed"],
    ["error", "failed"],
    ["cancelled", "cancelled"],
    ["canceled", "cancelled"],
    ["rejected", "rejected"],
    ["denied", "rejected"],
  ])(
    "keeps a single %s tool after a fallback answer and a reload",
    (status, issue) => {
      const saved = session([
        prompt("u", "Check it"),
        call("t", status),
        reply("a", "Fallback"),
      ]);
      for (const input of [saved, JSON.parse(JSON.stringify(saved))]) {
        const [turn] = mobileTranscript(input, { busy: false });
        expect(turn.items[1]).toMatchObject({
          type: "header",
          entries: [
            {
              type: "phase",
              issues: [issue],
              steps: [{ id: "t", failed: true, issue }],
            },
          ],
        });
        expect(turn.items[2]).toMatchObject({ text: "Fallback" });
      }
    },
  );

  it("keeps exceptional outcomes outside the last 40 steps", () => {
    const [turn] = mobileTranscript(
      session([
        prompt("u", "Read"),
        reply("p", "Checking."),
        call("f", "failed"),
        call("c", "cancelled"),
        ...Array.from({ length: 40 }, (_, i) => call(String(i), "completed")),
        reply("a", "Fallback"),
      ]),
      { busy: false },
    );
    const header = turn.items[1];
    const phase =
      header.type === "header"
        ? header.entries.find((e) => e.type === "phase")
        : undefined;
    expect(phase).toMatchObject({
      issues: ["failed", "cancelled"],
      omittedSteps: 2,
    });
    expect(phase?.steps).toHaveLength(40);
  });

  it("does not infer an error from a missing status", () => {
    const [turn] = mobileTranscript(
      session([prompt("u", "Read"), call("t", ""), reply("a", "Done")]),
      { busy: false },
    );
    const header = turn.items[1];
    const phase = header.type === "header" && header.entries[0];
    expect(phase).toMatchObject({ title: "Read src/app.ts", steps: [] });
    expect(phase).not.toHaveProperty("issues");
  });

  it("folds a settled session turn's work behind its status line", () => {
    const [turn] = mobileTranscript(
      session([
        prompt("u", "Fix the bug"),
        reply("p", "Looking into it."),
        tool("t", "Read src/app.ts"),
        reply("a", "Fixed it."),
      ]),
      { busy: false },
    );
    expect(turn.items.map((item) => item.type)).toEqual([
      "user",
      "header",
      "text",
    ]);
    const header = turn.items[1];
    expect(header).toMatchObject({ live: false, durationMs: 64_000 });
    // Opened, the fold reads as on desktop: the note, then the work after it.
    expect(header.type === "header" && header.entries).toEqual([
      { type: "prose", id: "p", text: "Looking into it." },
      expect.objectContaining({
        type: "phase",
        kind: "research",
        title: "Read src/app.ts",
      }),
    ]);
    expect(turn.items[2]).toMatchObject({ text: "Fixed it." });
    expect(turn).toMatchObject({
      footer: true,
      completedAt: at + 64_000,
      copyText: "Looking into it.\n\nFixed it.",
    });
    expect(turn.stampAt).toBeUndefined();
  });

  it("keeps a running turn live, with its work open", () => {
    const [turn] = mobileTranscript(
      session([
        prompt("u", "Fix the bug", { durationMs: undefined }),
        tool("t", "Read src/app.ts"),
      ]),
      { busy: true },
    );
    expect(turn.items[1]).toMatchObject({
      type: "header",
      live: true,
      startedAt: at,
    });
    expect(turn.items.some((item) => item.type === "work")).toBe(true);
    expect(turn.footer).toBeUndefined();
  });

  it("signs a Mono's turn, hides its work and stamps the day", () => {
    const [turn] = mobileTranscript(
      session([
        prompt("u", "Check the build"),
        tool("t", "Read src/app.ts"),
        reply("a", "All green."),
      ]),
      { busy: false, mono: { name: "Pip" } },
    );
    expect(turn.stampAt).toBe(at);
    expect(turn.items.map((item) => item.type)).toEqual([
      "user",
      "header",
      "text",
    ]);
    expect(turn.items[1]).toMatchObject({ label: "Pip", entries: [] });
  });

  it("pins a Mono's reaction to the message it answers", () => {
    const [turn] = mobileTranscript(
      session([prompt("u", "thanks!"), reply("a", "<reaction>👍</reaction>")]),
      { busy: false, mono: { name: "Pip" } },
    );
    expect(turn.items).toEqual([
      expect.objectContaining({ type: "user", reaction: "👍" }),
    ]);
    expect(turn.footer).toBeUndefined();
  });

  it("puts a session the Mono started on a card after the reply that follows it", () => {
    const launch = {
      sessionId: "app-1",
      cwd: "/repo",
      title: "Fix the build",
      harness: "codex" as const,
      model: "gpt-5",
    };
    const [turn] = mobileTranscript(
      session([
        prompt("u", "Fix the build", { monoSpawnedSessions: [launch] }),
        reply("a", "Started a session on it."),
        reply("b", "It's done."),
      ]),
      {
        busy: false,
        mono: { name: "Pip" },
        launch: (entry) => ({
          id: entry.sessionId,
          projectId: "repo",
          project: "repo",
          title: entry.title,
          harness: entry.harness,
          state: "working",
        }),
      },
    );
    expect(turn.items.map((item) => item.type)).toEqual([
      "user",
      "header",
      "text",
      "sessions",
      "text",
    ]);
    expect(turn.items[3]).toEqual({
      type: "sessions",
      id: "a:launches",
      sessions: [
        {
          id: "app-1",
          projectId: "repo",
          project: "repo",
          title: "Fix the build",
          harness: "codex",
          state: "working",
        },
      ],
    });
  });

  it("reuses historical MobileTurn references and skips turnItems for unchanged turns across streaming flushes", () => {
    const history: Block[] = [];
    for (let i = 0; i < 50; i++) {
      history.push(
        prompt(`u-${i}`, `Prompt ${i}`, { startedAt: at + i * 60_000 }),
        tool(`t-${i}`, `Read src/file_${i}.ts`),
        reply(`a-${i}`, `Reply ${i}`),
      );
    }
    const liveUser = prompt("u-live", "Stream now", {
      startedAt: at + 51 * 60_000,
      durationMs: undefined,
    });
    const liveReply1 = reply("a-live", "Chunk 1", { streaming: true });
    const cache = new MobileTranscriptCache();
    const range = (ids: string[]): [number, number] => [0, ids.length];

    const first = mobileTranscript(
      session([...history, liveUser, liveReply1]),
      { busy: true, cache, range },
    );
    expect(first).toHaveLength(51);

    const turnItemsSpy = vi.spyOn(cache.turnCache, "turnItems");
    const liveReply2 = reply("a-live", "Chunk 1 + Chunk 2", {
      streaming: true,
    });
    const secondSession = session([...history, liveUser, liveReply2]);
    const second = mobileTranscript(secondSession, {
      busy: true,
      cache,
      range,
    });

    // Only the active streaming turn should invoke turnItems; 50 historical turns hit cache
    expect(turnItemsSpy).toHaveBeenCalledTimes(1);
    for (let i = 0; i < 50; i++) expect(second[i]).toBe(first[i]);
    expect(second[50]).not.toBe(first[50]);
    expect(second).toEqual(
      mobileTranscript(secondSession, { busy: true, range }),
    );
  });

  it("invalidates cached MobileTurn when busy, waiting, pendingQuestion, backgroundTasks, model, or cwd changes", () => {
    const cache = new MobileTranscriptCache();
    const blocks: Block[] = [
      prompt("u", "Run check", { durationMs: undefined }),
      tool("t", "Read /repo/src/app.ts"),
      reply("a", "Working...", { streaming: true }),
    ];
    const base = { ...session(blocks), model: "claude-sonnet-4-5" };

    const live1 = mobileTranscript(base, { busy: true, cache })[0];
    expect(live1.footer).toBeUndefined();
    expect(live1.items[1]).toMatchObject({ type: "header", live: true });

    // pendingQuestion changes waiting label on live turn
    const withQuestion = mobileTranscript(base, {
      busy: true,
      pendingQuestion: true,
      cache,
    })[0];
    expect(withQuestion).not.toBe(live1);
    expect(withQuestion.items[1]).toMatchObject({
      type: "header",
      waiting: expect.any(String),
    });

    // model change updates live header model
    const differentModel = mobileTranscript(
      { ...base, model: "claude-opus-4-6" },
      { busy: true, cache },
    )[0];
    expect(differentModel).not.toBe(live1);
    expect(differentModel.items[1]).not.toEqual(live1.items[1]);

    // cwd change updates relative tool labels
    const differentCwd = mobileTranscript(
      { ...base, cwd: "/other" },
      { busy: true, cache },
    )[0];
    expect(differentCwd).not.toBe(live1);

    // Settling (busy: true -> false) updates header.live, footer, and copyText
    const settled = mobileTranscript(base, { busy: false, cache })[0];
    expect(settled).not.toBe(live1);
    expect(settled.items[1]).toMatchObject({ type: "header", live: false });

    // Mono backgroundTasks change updates live header status label
    const mono1 = mobileTranscript(base, {
      busy: true,
      mono: { name: "Pip" },
      backgroundTasks: [],
      cache,
    })[0];
    const mono2 = mobileTranscript(base, {
      busy: true,
      mono: { name: "Pip" },
      backgroundTasks: ["task-1"],
      cache,
    })[0];
    expect(mono2).not.toBe(mono1);
    expect(mono2.items[1]).not.toEqual(mono1.items[1]);
  });
});
