import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { afterEach, describe, expect, it } from "vitest";
import { readAntigravityConversation } from "../../../../platform/antigravityConversation";
import {
  antigravityGeneration,
  antigravityTurnTiming,
} from "./antigravityTiming";

const varint = (value: number): number[] =>
  value < 128
    ? [value]
    : [(value % 128) + 128, ...varint(Math.floor(value / 128))];
const number = (field: number, value: number) => [
  ...varint(field * 8),
  ...varint(value),
];
const message = (field: number, ...parts: number[][]) => {
  const body = parts.flat();
  return [...varint(field * 8 + 2), ...varint(body.length), ...body];
};
const generation = (output: number, seconds: number, nanos = 0) =>
  Uint8Array.from(
    message(
      1,
      // A field this reader does not know, of a fixed size.
      [9 * 8 + 1, 0, 0, 0, 0, 0, 0, 0, 0],
      message(4, number(2, 9000), number(3, output)),
      message(12, number(1, seconds), number(2, nanos)),
    ),
  );
const EMPTY = Uint8Array.from(message(1, number(2, 1)));

const homes: string[] = [];
afterEach(() => {
  for (const home of homes.splice(0))
    rmSync(home, { recursive: true, force: true });
});

function conversation(steps: number[], generations: Uint8Array[]): string {
  const home = mkdtempSync(join(tmpdir(), "natsu-agy-"));
  homes.push(home);
  const directory = join(home, ".gemini", "antigravity-cli", "conversations");
  mkdirSync(directory, { recursive: true });
  const db = new DatabaseSync(join(directory, "chat-1.db"));
  db.exec(
    "CREATE TABLE steps (idx INTEGER, step_type INTEGER); CREATE TABLE gen_metadata (idx INTEGER, data BLOB)",
  );
  const step = db.prepare("INSERT INTO steps VALUES (?, ?)");
  steps.forEach((type, index) => {
    step.run(index, type);
  });
  const row = db.prepare("INSERT INTO gen_metadata VALUES (?, ?)");
  generations.forEach((data, index) => {
    row.run(index, data);
  });
  db.close();
  return home;
}

describe("antigravity turn timing", () => {
  const steps = [14, 15, 14, 15, 7, 15, 15];
  const generations = [
    generation(999, 9),
    generation(300, 2, 500_000_000),
    EMPTY,
    generation(100, 0, 100_000_000),
    generation(200, 1),
  ];

  it("times the last turn from agy's record", async () => {
    const home = conversation(steps, generations);
    const record = await readAntigravityConversation(
      "chat-1",
      antigravityGeneration,
      home,
    );
    expect(record?.generations[1]).toEqual({
      outputTokens: 300,
      streamMs: 2500,
    });
    // The 100 ms generation came in one piece.
    if (!record) throw new Error("The record was not read");
    expect(
      antigravityTurnTiming(record.steps, record.generations, 600),
    ).toEqual({ timedOutputTokens: 500, timedOutputMs: 3500 });
  });

  it("gives nothing when the record is not that of the turn", () => {
    const read = generations.map(antigravityGeneration);
    expect(antigravityTurnTiming(steps, read, 601)).toEqual({});
    expect(antigravityTurnTiming(steps, read, undefined)).toEqual({});
    expect(antigravityTurnTiming([...steps, 15], read, 600)).toEqual({});
    expect(antigravityTurnTiming([], [], 0)).toEqual({});
  });

  it("reads no missing, foreign or malformed record", async () => {
    const home = conversation([], []);
    for (const id of ["missing", "../chat-1", ""])
      expect(
        await readAntigravityConversation(id, antigravityGeneration, home),
      ).toBeNull();
    expect(antigravityGeneration(Uint8Array.from([10, 200, 1]))).toBeNull();
    expect(antigravityGeneration(new Uint8Array())).toBeNull();
  });
});
