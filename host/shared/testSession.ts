import { resolveModel } from "./features/sessions/model/models";
import {
  HARNESS_LABEL,
  type HarnessId,
  type RuntimeMode,
  type Session,
} from "./features/sessions/model/session";

/** An empty session for tests. */
export function newSession(
  harness: HarnessId = "claude",
  cwd = "~",
  model?: string,
  runtimeMode: RuntimeMode = "supervised",
): Session {
  return {
    id: crypto.randomUUID(),
    harness,
    model: resolveModel(harness, model).id,
    modelSettings: {},
    runtimeMode,
    title: HARNESS_LABEL[harness],
    cwd,
    blocks: [],
  };
}
