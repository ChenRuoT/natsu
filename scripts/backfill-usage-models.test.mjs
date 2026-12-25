import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { test } from "node:test";
import {
  backfill,
  modelFromName,
  parseLog,
  planBlocks,
  totals,
} from "./backfill-usage-models.mjs";

const time = (at) => new Date(at).toISOString();
const request = (id, at, output, model = "claude-opus-5-5", more = {}) =>
  JSON.stringify({
    type: "assistant",
    timestamp: time(at),
    message: {
      id,
      model,
      usage: {
        input_tokens: 1,
        output_tokens: output,
        cache_read_input_tokens: 70,
        cache_creation_input_tokens: 29,
      },
    },
    ...more,
  });
const message = (at, content = "hello") =>
  JSON.stringify({
    type: "user",
    uuid: `u${at}`,
    timestamp: time(at),
    message: { content },
  });
const usage = (requests, output) => ({
  inputTokens: requests,
  outputTokens: output,
  cacheReadTokens: 70 * requests,
  cacheWriteTokens: 29 * requests,
  cacheHitPercent: 70,
});
const turn = (startedAt, name, metrics, more = {}) => ({
  id: `b${startedAt}`,
  role: "user",
  text: "caf\u00e9 \ud83d\ude00",
  startedAt,
  durationMs: 6000,
  turnModel: { harness: "claude", id: "claude:opus", name },
  ...(metrics && { turnMetrics: metrics }),
  ...more,
});
const LOG = [
  message(100_000),
  request("m1", 101_000, 1),
  // A later row of the same request holds its final usage.
  request("m1", 101_500, 10),
  request("side", 101_600, 999, "claude-haiku-5-5", { isSidechain: true }),
  message(101_700, [{ type: "tool_result" }]),
  request("m2", 102_000, 20),
  message(103_000),
  request("m3", 104_000, 30),
  request("m4", 105_000, 40),
  request("note", 105_500, 0, "<synthetic>"),
  // The next turn.
  message(110_000),
  request("m5", 111_000, 50, "claude-opus-5-6"),
  "{broken",
].join("\n");

test("only a name with an explicit version names a model", () => {
  assert.equal(modelFromName("Opus 5.5"), "claude-opus-5-5");
  assert.equal(modelFromName("Claude Fable 5.2"), "claude-fable-5-2");
  for (const name of [
    "Opus",
    "Claude Opus",
    "Claude Fable 5",
    "GPT-6.1-Sol",
    "",
    undefined,
  ])
    assert.equal(modelFromName(name), null);
});

test("the log names the model and restores usage a later result replaced", () => {
  const blocks = [
    turn(100_000, "Claude Opus", usage(2, 70)),
    { role: "assistant", text: "ok" },
    turn(110_000, "Opus 5.5", usage(1, 50)),
  ];
  const { edits, turns } = planBlocks(blocks, "claude", parseLog([LOG]));
  assert.deepEqual(turns, [
    { metered: true, source: "log", usage: "repaired" },
    { metered: true, source: "log", usage: "exact" },
  ]);
  const [first, second] = edits.map((edit) => Object.fromEntries(edit.set));
  assert.equal(first[".turnModel.resolvedId"], "claude:claude-opus-5-5");
  assert.equal(first[".turnModel.resolvedFrom"], "log");
  assert.equal(first[".turnMetrics.outputTokens"], 100n);
  assert.equal(first[".turnMetrics.cacheReadTokens"], 280n);
  assert.equal(first[".turnMetrics.cacheHitPercent"], 70);
  // The log wins over the saved name.
  assert.deepEqual(second, {
    ".turnModel.resolvedId": "claude:claude-opus-5-6",
    ".turnModel.resolvedFrom": "log",
  });
});

test("usage that is not the end of the turn after a message stays as saved", () => {
  const log = parseLog([LOG]);
  for (const saved of [
    usage(1, 40), // the last request, but no message came before it
    usage(2, 30), // the start of the turn
    usage(3, 77), // nothing in the log
  ]) {
    const { edits, turns } = planBlocks(
      [turn(100_000, "Opus 5.5", saved)],
      "claude",
      log,
    );
    assert.equal(turns[0].usage, "unexplained");
    assert.ok(edits[0].set.every(([path]) => path.startsWith(".turnModel.")));
  }
});

test("without a log a model is inferred from its version or left alone", () => {
  const blocks = [
    turn(1, "Opus 5.6", usage(1, 1)),
    turn(2, "Claude Opus", usage(1, 1)),
    turn(3, "Opus 5.5", null, {
      turnModel: {
        harness: "codex",
        id: "codex:gpt-6.1-sol",
        name: "Opus 5.5",
      },
    }),
    turn(4, "Opus 5.5", null, {
      turnModel: {
        harness: "claude",
        id: "claude:opus",
        name: "Opus 5.5",
        resolvedId: "claude:claude-opus-5-6",
      },
    }),
  ];
  const { edits, turns } = planBlocks(blocks, "claude", null);
  assert.deepEqual(
    turns.map(({ source }) => source),
    ["name", "unknown", "saved"],
  );
  assert.deepEqual(edits, [
    {
      index: 0,
      set: [
        [".turnModel.resolvedId", "claude:claude-opus-5-6"],
        [".turnModel.resolvedFrom", "name"],
      ],
    },
  ]);
});

test("two models in one turn name neither", () => {
  const log = parseLog([
    [request("a", 1000, 1), request("b", 2000, 1, "claude-opus-5-6")].join(
      "\n",
    ),
  ]);
  const { edits, turns } = planBlocks(
    [turn(500, "Opus 5.5", null)],
    "claude",
    log,
  );
  assert.equal(turns[0].source, "mixed");
  assert.deepEqual(edits, []);
});

test("subagents count once, by model, on the turn they ran in", () => {
  const directory = mkdtempSync(join(tmpdir(), "natsu-backfill-"));
  const db = new DatabaseSync(join(directory, "natsu.db"));
  try {
    const project = join(directory, "logs", "project");
    const agents = join(project, "provider-1", "subagents");
    const workflow = join(agents, "workflows", "wf_1");
    mkdirSync(workflow, { recursive: true });
    const agent = (id, at, output, model) =>
      request(id, at, output, model, { isSidechain: true, agentId: "a" });
    writeFileSync(join(project, "provider-1.jsonl"), LOG);
    writeFileSync(
      join(agents, "agent-a.jsonl"),
      [
        agent("s1", 101_000, 5, "claude-haiku-5-5"),
        agent("s1", 101_100, 5, "claude-haiku-5-5"),
        agent("late", 900_000, 5, "claude-haiku-5-5"),
      ].join("\n"),
    );
    writeFileSync(
      join(workflow, "agent-b.jsonl"),
      [
        // A fork repeats the conversation and the agent it came from.
        agent("m1", 101_000, 10),
        agent("s1", 101_000, 5, "claude-haiku-5-5"),
        agent("s2", 102_000, 6, "claude-haiku-5-5"),
        agent("s3", 102_500, 7),
      ].join("\n"),
    );
    writeFileSync(join(workflow, "journal.jsonl"), agent("j", 102_000, 9));
    db.exec(
      "CREATE TABLE sessions(id TEXT PRIMARY KEY, harness TEXT, provider_session_id TEXT, blocks_json TEXT)",
    );
    const known = [{ model: "claude:claude-haiku-5-5", outputTokens: 1 }];
    db.prepare("INSERT INTO sessions VALUES('a','claude','provider-1',?)").run(
      JSON.stringify([
        turn(100_000, "Opus 5.5", usage(4, 100)),
        turn(899_000, "Opus 5.5", null, { subagentMetrics: known }),
      ]),
    );
    const logs = [join(directory, "logs")];
    assert.equal(backfill(db, logs, true).subagents, 1);
    const saved = db
      .prepare("SELECT blocks_json AS raw FROM sessions")
      .get().raw;
    const [first, second] = JSON.parse(saved);
    const { cacheHitPercent: _, ...one } = usage(1, 7);
    const { cacheHitPercent: __, ...two } = usage(2, 11);
    assert.deepEqual(first.subagentMetrics, [
      { model: "claude:claude-haiku-5-5", ...two },
      { model: "claude:claude-opus-5-5", ...one },
    ]);
    assert.deepEqual(first.turnMetrics, usage(4, 100));
    // What the app saved itself stays.
    assert.deepEqual(second.subagentMetrics, known);
    const models = totals(db);
    assert.equal(models["claude:claude-haiku-5-5"].turns, 0);
    assert.equal(models["claude:claude-haiku-5-5"].outputTokens, 12);
    assert.equal(models["claude:claude-opus-5-5"].outputTokens, 107);
    assert.equal(backfill(db, logs, true).changed, 0);
  } finally {
    db.close();
    rmSync(directory, { recursive: true, force: true });
  }
});

test("saving changes only the planned fields, once, and a dry run nothing", () => {
  const directory = mkdtempSync(join(tmpdir(), "natsu-backfill-"));
  const db = new DatabaseSync(join(directory, "natsu.db"));
  try {
    const project = join(directory, "logs", "project");
    mkdirSync(project, { recursive: true });
    writeFileSync(join(project, "provider-1.jsonl"), LOG);
    db.exec(`CREATE TABLE sessions(id TEXT PRIMARY KEY, harness TEXT, provider_session_id TEXT,
        blocks_json TEXT, updated_at INTEGER);
      CREATE TABLE mono_blocks(session_id TEXT, seq INTEGER, block_json TEXT)`);
    const add = db.prepare("INSERT INTO sessions VALUES(?,?,?,?,7)");
    // More turns than one UPDATE takes.
    const many = Array.from({ length: 60 }, (_, n) =>
      turn(n + 1, "Opus 5.6", usage(1, 1)),
    );
    add.run(
      "a",
      "claude",
      "provider-1",
      JSON.stringify([turn(100_000, "Opus 5.5", usage(2, 70))]),
    );
    add.run("b", "claude", null, JSON.stringify(many));
    add.run("mono", "claude", null, "[]");
    add.run(
      "c",
      "codex",
      null,
      JSON.stringify([{ role: "user", turnModel: { harness: "codex" } }]),
    );
    db.prepare("INSERT INTO mono_blocks VALUES('mono', 5, ?)").run(
      JSON.stringify(turn(9, "Sonnet 5.5", usage(1, 1))),
    );
    const dump = () =>
      JSON.stringify([
        db.prepare("SELECT * FROM sessions").all(),
        db.prepare("SELECT * FROM mono_blocks").all(),
      ]);
    const logs = [join(directory, "logs")];

    const original = dump();
    assert.equal(backfill(db, logs, false).changed, 62);
    assert.equal(dump(), original);

    assert.equal(backfill(db, logs, true).changed, 62);
    const saved = dump();
    const [block] = JSON.parse(
      db.prepare("SELECT blocks_json AS raw FROM sessions WHERE id='a'").get()
        .raw,
    );
    assert.deepEqual(block, {
      ...turn(100_000, "Opus 5.5", usage(4, 100)),
      turnModel: {
        harness: "claude",
        id: "claude:opus",
        name: "Opus 5.5",
        resolvedId: "claude:claude-opus-5-5",
        resolvedFrom: "log",
      },
      turnMetricsFrom: "log",
    });
    // Natsu reads token counts as integers.
    assert.match(saved, /outputTokens\\":100[,}]/);
    assert.deepEqual(
      Object.fromEntries(
        Object.entries(totals(db)).map(([model, row]) => [model, row.turns]),
      ),
      {
        "claude:claude-opus-5-5": 1,
        "claude:claude-opus-5-6": 60,
        "claude:claude-sonnet-5-5": 1,
      },
    );
    assert.equal(
      db.prepare("SELECT max(updated_at) AS at FROM sessions").get().at,
      7,
    );

    assert.equal(backfill(db, logs, true).changed, 0);
    assert.equal(dump(), saved);
  } finally {
    db.close();
    rmSync(directory, { recursive: true, force: true });
  }
});
