// The desktop fills gaps in Cursor's ACP stream from Cursor's own database.
// The host does not read that database yet, so there is nothing to add.

export type StoredCursorToolCall = {
  toolCallId: string;
  toolName: string;
  args: unknown;
};

export type StoredCursorSubagentRun = {
  toolCallId: string;
  agentId: string;
  revision: string;
  agentType?: string | null;
  model?: string | null;
  prompt?: string | null;
  steps: Array<{
    id: string;
    kind: "message" | "reasoning" | "tool";
    text: string;
    toolName?: string;
    args?: unknown;
    status?: string;
    output?: string;
  }>;
};

export async function readStoredCursorSubagentRuns(
  _sessionId: string,
  _toolCallIds: string[],
  _knownRevisions: Record<string, string> = {},
): Promise<StoredCursorSubagentRun[]> {
  return [];
}

export async function readStoredCursorToolCalls(
  _sessionId: string,
  _toolCallIds: string[],
): Promise<StoredCursorToolCall[]> {
  return [];
}
