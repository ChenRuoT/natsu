import type { TurnMetrics } from "../../../features/sessions/model/session";

/** A shorter window means the output arrived in one piece. */
export const SHORTEST_TIMED_MS = 250;

type Call = {
  from: number;
  to: number;
  /** A tool runs now, so nothing later belongs to the window. */
  ended: boolean;
  /** Some of its output falls outside the window. */
  partial: boolean;
  thought: boolean;
};

/**
 * Times the main conversation's model output in one turn, by the same rules as
 * the desktop's `crates/natsu-core/src/provider/timing.rs`.
 *
 * A model call's window runs from its first output, thinking included, to its
 * last. Its tokens count only together with that window, and only when the
 * window covers all of them. A provider that does not say when a call wrote
 * what gets no speed rather than a wrong one.
 */
export class OutputTiming {
  call: Call | null = null;
  private first: number | null = null;
  private announced = false;
  private tokens = 0;
  private ms = 0;

  constructor(private readonly shortestMs = SHORTEST_TIMED_MS) {}

  /** The model has written something. */
  seen(at: number): void {
    this.first ??= at;
  }

  wrote(at: number): Call {
    this.seen(at);
    this.call ??= {
      from: at,
      to: at,
      ended: false,
      partial: false,
      thought: false,
    };
    if (!this.call.ended) this.call.to = Math.max(this.call.to, at);
    return this.call;
  }

  /** The call wrote `tokens`; the next output starts another one. */
  billed(tokens: number): void {
    const call = this.call;
    this.call = null;
    if (call && !call.partial) this.add(tokens, call.to - call.from);
  }

  /** Replace what was timed, for a provider that repeats its messages. */
  setCalls(calls: Iterable<{ tokens: number; ms: number }>): void {
    this.tokens = 0;
    this.ms = 0;
    for (const { tokens, ms } of calls) this.add(tokens, ms);
  }

  /** When the first output came, once: the event that records the wait. */
  takeFirst(): { type: "output.started"; at: number } | null {
    if (this.first === null || this.announced) return null;
    this.announced = true;
    return { type: "output.started", at: this.first };
  }

  metrics(): Pick<TurnMetrics, "timedOutputTokens" | "timedOutputMs"> {
    return this.ms > 0
      ? { timedOutputTokens: this.tokens, timedOutputMs: this.ms }
      : {};
  }

  private add(tokens: number, ms: number): void {
    if (tokens > 0 && ms >= this.shortestMs) {
      this.tokens += tokens;
      this.ms += ms;
    }
  }
}
