import type {
  Attachment,
  Block,
  EditedResendRejection,
  HarnessId,
  Session,
} from "./session";
import { isOperatorUserTurn, operatorUserPrompt } from "./operatorCommand";

/** Harnesses that can rewind provider state before resending an edited prompt. */
export function harnessSupportsEditLastTurn(harness: HarnessId): boolean {
  return (
    harness === "pi" ||
    harness === "omp" ||
    harness === "codex" ||
    harness === "opencode"
  );
}

/** Index of the user block that starts the latest turn. */
export function lastUserTurnStartIndex(blocks: Block[]): number {
  for (let index = blocks.length - 1; index >= 0; index -= 1) {
    const block = blocks[index];
    if (block.role === "user" && !block.internal && !block.draft) return index;
  }
  return -1;
}

/** Index of a specific user block (or the latest user block when omitted). */
export function userTurnStartIndex(
  blocks: Block[],
  targetBlockId?: string,
): number {
  if (!targetBlockId) return lastUserTurnStartIndex(blocks);
  for (let index = 0; index < blocks.length; index += 1) {
    const block = blocks[index];
    if (
      block.id === targetBlockId &&
      block.role === "user" &&
      !block.internal &&
      !block.draft
    ) {
      return index;
    }
  }
  return -1;
}

export function lastUserTurnBlock(blocks: Block[]): Block | undefined {
  const index = lastUserTurnStartIndex(blocks);
  return index >= 0 ? blocks[index] : undefined;
}

export function userTurnBlock(
  blocks: Block[],
  targetBlockId?: string,
): Block | undefined {
  const index = userTurnStartIndex(blocks, targetBlockId);
  return index >= 0 ? blocks[index] : undefined;
}

/** 0-based count of settled visible user turns before `targetIndex`. */
export function userTurnIndexForBlock(
  blocks: Block[],
  targetIndex: number,
): number {
  let count = 0;
  for (let index = 0; index < targetIndex && index < blocks.length; index += 1) {
    const block = blocks[index];
    if (block.role === "user" && !block.internal && !block.draft) {
      count += 1;
    }
  }
  return count;
}

export function lastEditableTurnStartIndex(
  session: Session,
  targetBlockId?: string,
): number {
  const target = userTurnStartIndex(session.blocks, targetBlockId);
  if (target < 0) return -1;
  const providerTurnId = session.blocks[target].providerTurnId;
  if (session.harness !== "codex" || !providerTurnId) return target;

  let start = target;
  for (let index = target - 1; index >= 0; index -= 1) {
    const block = session.blocks[index];
    if (block.role === "user" && block.providerTurnId !== providerTurnId) {
      break;
    }
    if (block.role === "user" && !block.internal && !block.draft) {
      start = index;
    }
  }
  return start;
}

export function truncateBeforeLastEditableTurn(
  session: Session,
  targetBlockId?: string,
): Block[] {
  const start = lastEditableTurnStartIndex(session, targetBlockId);
  return start < 0 ? session.blocks : session.blocks.slice(0, start);
}

export type EditedResendPreparation = {
  blocks: Block[];
  targetBlockId: string;
  userTurnIndex: number;
  providerTurnId?: string;
  checkpointTurnId?: string;
};

export function prepareEditedResend(
  session: Session,
  targetBlockId?: string,
): EditedResendPreparation | null {
  if (!canEditLastTurn(session, targetBlockId)) return null;
  const block = userTurnBlock(session.blocks, targetBlockId);
  if (!block) return null;
  const start = lastEditableTurnStartIndex(session, block.id);
  if (start < 0) return null;
  const startBlock = session.blocks[start];
  const checkpointTurnId = startBlock?.checkpointTurnId ?? block.checkpointTurnId;
  return {
    blocks: session.blocks.slice(0, start),
    targetBlockId: block.id,
    userTurnIndex: userTurnIndexForBlock(session.blocks, start),
    ...(block.providerTurnId ? { providerTurnId: block.providerTurnId } : {}),
    ...(checkpointTurnId ? { checkpointTurnId } : {}),
  };
}

export function replaceEditedResend(
  session: Session,
  targetBlockId?: string,
): Session {
  return {
    ...session,
    blocks: truncateBeforeLastEditableTurn(session, targetBlockId),
  };
}

export type EditedResendAttempt = EditedResendPreparation & {
  markProviderRewound(): void;
  markAccepted(): void;
  isAccepted(): boolean;
  replace(session: Session): Session;
  recoverAfterFailure(session: Session): Session;
  reject(): void;
};

/** State for one edit-and-resend attempt, including its failure recovery. */
export function createEditedResendAttempt(
  session: Session,
  onRejected?: (recovery: EditedResendRejection) => void,
  targetBlockId?: string,
): EditedResendAttempt | null {
  const preparation = prepareEditedResend(session, targetBlockId);
  if (!preparation) return null;

  let providerRewound = false;
  let accepted = false;
  let rejected = false;
  return {
    ...preparation,
    markProviderRewound() {
      providerRewound = true;
    },
    markAccepted() {
      accepted = true;
    },
    isAccepted() {
      return accepted;
    },
    replace: (current) => replaceEditedResend(current, preparation.targetBlockId),
    recoverAfterFailure(current) {
      return providerRewound && !accepted
        ? replaceEditedResend(current, preparation.targetBlockId)
        : current;
    },
    reject() {
      if (accepted || rejected) return;
      rejected = true;
      onRejected?.({ providerRewound });
    },
  };
}

export type EditedResendCoordinator = {
  isActive(sessionId: string): boolean;
  start(sessionId: string): boolean;
  finish(sessionId: string): void;
};

/** Keeps concurrent submissions out while a provider rewind is in progress. */
export function createEditedResendCoordinator(): EditedResendCoordinator {
  const active = new Set<string>();
  return {
    isActive: (sessionId) => active.has(sessionId),
    start(sessionId) {
      if (active.has(sessionId)) return false;
      active.add(sessionId);
      return true;
    },
    finish(sessionId) {
      active.delete(sessionId);
    },
  };
}

export type LastTurnRecall = {
  text: string;
  attachments: Attachment[];
};

export function lastTurnRecall(
  session: Session,
  targetBlockId?: string,
): LastTurnRecall | null {
  const block = userTurnBlock(session.blocks, targetBlockId);
  if (!block?.text.trim() && !block?.attachments?.length) return null;
  return {
    text: isOperatorUserTurn(block)
      ? `/operator ${operatorUserPrompt(block)}`
      : block.text,
    attachments: block.attachments ?? [],
  };
}

/** Whether the user may initiate editing a turn (queued follow-ups require confirmation). */
export function canRequestEditTurn(
  session: Session,
  targetBlockId?: string,
): boolean {
  if (session.inboxAsk || session.busy || session.pendingQuestion) return false;
  if (session.editingQueuedMessageId) return false;
  if (!harnessSupportsEditLastTurn(session.harness)) return false;
  const block = userTurnBlock(session.blocks, targetBlockId);
  if (!block || block.draft) return false;
  if (session.harness === "codex" && !block.providerTurnId) return false;
  if (block.secondOpinion || block.noteCard || block.ciContext) return false;
  if (session.blocks.some((entry) => entry.role === "handoff")) return false;
  return true;
}

export function canEditLastTurn(
  session: Session,
  targetBlockId?: string,
): boolean {
  if ((session.queuedMessages?.length ?? 0) > 0) return false;
  return canRequestEditTurn(session, targetBlockId);
}
