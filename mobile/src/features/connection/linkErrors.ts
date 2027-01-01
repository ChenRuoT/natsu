/**
 * What a failed native call says about the request. The native link
 * (crates/mobile-link) reports its own failures and the computer's refusals
 * alike, as plain text, so its own are told apart here by the texts it and
 * its QUIC library use. Anything else came from the computer: a refusal.
 */
export class LinkError extends Error {
  constructor(
    message: string,
    /** The native module itself failed, so nothing is known of the request. */
    readonly crashed = false,
  ) {
    super(message);
    this.name = "LinkError";
  }
}

/** The peer cannot verify a command that may already have taken effect. */
export class UnconfirmedCommandError extends Error {
  constructor(message: string, readonly commandId?: string) {
    super(message);
  }
}

export type LinkProblem =
  /** No address completed a connection. */
  | "unreachable"
  /** Connected, but no answer came in time. */
  | "timeout"
  /** Connected, then the connection ended without an answer. */
  | "dropped"
  /** The host's relay answered, but the host behind it did not. */
  | "hostSilent";

const TEXTS: Record<string, LinkProblem> = {
  "Desktop request timed out": "timeout",
  "Desktop did not answer": "timeout",
  "Desktop is unavailable": "timeout",
  "Host is unavailable": "hostSilent",
  "Host did not answer": "hostSilent",
  "Invalid host response": "hostSilent",
  "Invalid connection message": "dropped",
  "Native connection failed": "dropped",
  // quinn and tokio, by the text of their errors.
  "connection lost": "dropped",
  closed: "dropped",
  "closed stream": "dropped",
  "reset by peer": "dropped",
  "timed out": "dropped",
  "early eof": "dropped",
  "0-RTT rejected": "dropped",
};
const PREFIXES: [string, LinkProblem][] = [
  ["Cannot reach your desktop", "unreachable"],
  ["closed by peer: ", "dropped"],
  ["aborted by peer: ", "dropped"],
  ["stream reset by peer: ", "dropped"],
  ["sending stopped by peer: ", "dropped"],
  ["stream finished early", "dropped"],
  ["read error: ", "dropped"],
];

export function errorText(reason: unknown): string {
  return reason instanceof Error ? reason.message : String(reason);
}

/** The link's own failure, or null when the computer answered. */
export function linkProblem(reason: unknown): LinkProblem | null {
  if (reason instanceof LinkError && reason.crashed) return "dropped";
  const text = errorText(reason);
  if (Object.prototype.hasOwnProperty.call(TEXTS, text)) return TEXTS[text];
  return PREFIXES.find(([prefix]) => text.startsWith(prefix))?.[1] ?? null;
}

/**
 * Whether a command may have run although no answer came. That includes
 * "Cannot reach your desktop": the link first tries a connection it kept
 * open, and reports only that a new one could not be made.
 */
export function replyLost(reason: unknown): boolean {
  return linkProblem(reason) !== null;
}
