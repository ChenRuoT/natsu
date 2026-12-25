import type {
  ApprovalDecision,
  CompactContextInput,
  SendTurnInput,
} from "../../core/types";
import {
  bindSession,
  cancelTurn,
  compactContext,
  forgetSession,
  respondApproval,
  sendTurn,
} from "./piFamily";
import { PI_FLAVOR } from "./piFlavor";

/**
 * Live Pi adapter. Spawns `pi --mode rpc` with the user's config and extensions
 * loaded (no `--no-extensions`). Todos/subagents packages in `~/.pi/agent`
 * keep working; TUI-only widgets do not appear in Natsu.
 */
export function sendPiTurn(input: SendTurnInput): Promise<void> {
  return sendTurn(PI_FLAVOR, input);
}

export function compactPiContext(input: CompactContextInput): Promise<void> {
  return compactContext(PI_FLAVOR, input);
}

export function respondPiApproval(
  sessionId: string,
  requestId: number,
  decision: ApprovalDecision,
): void {
  respondApproval(PI_FLAVOR, sessionId, requestId, decision);
}

export function cancelPiTurn(sessionId: string): Promise<void> {
  return cancelTurn(PI_FLAVOR, sessionId);
}

export function forgetPiSession(sessionId: string): Promise<void> {
  return forgetSession(PI_FLAVOR, sessionId);
}

export function bindPiSession(
  threadId: string,
  providerSessionId: string,
  cwd: string,
): void {
  bindSession(PI_FLAVOR, threadId, providerSessionId, cwd);
}
