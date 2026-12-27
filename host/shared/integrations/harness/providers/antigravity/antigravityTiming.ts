import type { TurnMetrics } from "../../../../features/sessions/model/session";
import { OutputTiming } from "../../core/outputTiming";

/**
 * How long Antigravity's model wrote. Its protocol reports only a turn's token
 * totals; agy's own record of the conversation also times every generation.
 * `gen_metadata.data` is a protobuf message with the usage at `1.4` (field 2
 * is input tokens, 3 output tokens with thinking, 5 cache-read tokens) and the
 * streaming time at `1.12`, in seconds (field 1) and nanoseconds (field 2).
 * The schema is not published, so anything unexpected yields no timing.
 */
const STEP_USER_INPUT = 14;
const STEP_MODEL_RESPONSE = 15;

export type AntigravityGeneration = { outputTokens: number; streamMs: number };

/** Null for a generation without usage, which has no response step either. */
export function antigravityGeneration(
  data: Uint8Array,
): AntigravityGeneration | null {
  const generation = messageField(data, 1);
  const usage = generation && messageField(generation, 4);
  if (!usage) return null;
  if ([2, 3, 5].every((number) => varintField(usage, number) === undefined))
    return null;
  const time = messageField(generation, 12);
  const part = (number: number) => (time && varintField(time, number)) || 0;
  return {
    outputTokens: varintField(usage, 3) ?? 0,
    streamMs: part(1) * 1000 + Math.floor(part(2) / 1_000_000),
  };
}

/**
 * The timing of the conversation's last turn. It is the turn that just ended
 * only when it counts the same output, and generations belong to responses
 * only when there are as many of one as of the other.
 */
export function antigravityTurnTiming(
  steps: readonly number[],
  generations: readonly (AntigravityGeneration | null)[],
  outputTokens: number | undefined,
): Pick<TurnMetrics, "timedOutputTokens" | "timedOutputMs"> {
  const reported = generations.filter((generation) => generation !== null);
  const responses = (from: number) =>
    steps.slice(from).filter((step) => step === STEP_MODEL_RESPONSE).length;
  const start = steps.lastIndexOf(STEP_USER_INPUT);
  if (start < 0 || responses(0) !== reported.length) return {};
  const turn = reported.slice(reported.length - responses(start));
  const written = turn.reduce((sum, call) => sum + call.outputTokens, 0);
  if (written !== outputTokens) return {};
  const timing = new OutputTiming();
  timing.setCalls(
    turn.map((call) => ({ tokens: call.outputTokens, ms: call.streamMs })),
  );
  return timing.metrics();
}

function messageField(
  buffer: Uint8Array,
  number: number,
): Uint8Array | undefined {
  const value = field(buffer, number);
  return value instanceof Uint8Array ? value : undefined;
}

function varintField(buffer: Uint8Array, number: number): number | undefined {
  const value = field(buffer, number);
  return typeof value === "number" ? value : undefined;
}

/**
 * The last occurrence of `wanted`, as protobuf readers resolve repeats. A
 * malformed message ends the scan with whatever was read before it.
 */
function field(
  buffer: Uint8Array,
  wanted: number,
): number | Uint8Array | undefined {
  let position = 0;
  let found: number | Uint8Array | undefined;
  const varint = (): number | undefined => {
    let value = 0;
    for (let index = 0; index < 10; index += 1) {
      const byte = buffer[position];
      if (byte === undefined) return undefined;
      position += 1;
      value += (byte & 0x7f) * 2 ** (7 * index);
      if (byte < 0x80) return value;
    }
    return undefined;
  };
  while (position < buffer.length) {
    const key = varint();
    if (key === undefined) break;
    const number = Math.floor(key / 8);
    const wire = key % 8;
    if (wire === 1 || wire === 5) {
      position += wire === 1 ? 8 : 4;
      continue;
    }
    if (wire !== 0 && wire !== 2) break;
    const value = varint();
    if (value === undefined) break;
    if (wire === 0) {
      if (number === wanted) found = value;
      continue;
    }
    if (position + value > buffer.length) break;
    if (number === wanted) found = buffer.subarray(position, position + value);
    position += value;
  }
  return found;
}
