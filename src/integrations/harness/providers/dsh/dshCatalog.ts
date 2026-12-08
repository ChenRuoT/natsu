import { setHarnessModels } from "../../../../features/sessions/model/models";
import { AcpClient } from "../../core/acp";
import { harnessScratchDir, killChild, unwatchChild, watchChild } from "../../core/child";
import { sessionIdFromResult } from "../antigravity/antigravityProtocol";
import { startDshAcp } from "./dsh";
import { dshModelsFromSession } from "./dshProtocol";

const PROBE_ID = "natsu-dsh-probe";
const REQUEST_TIMEOUT_MS = 20_000;
let inflight: Promise<void> | null = null;

export function refreshDshCatalog(): Promise<void> {
  if (inflight) return inflight;
  inflight = discoverDshModels()
    .then((models) => {
      if (models.length > 0) setHarnessModels("dsh", models);
    })
    .catch((error: unknown) => {
      // Keep the last live catalog (or the startup seed) when dsh is offline.
      console.debug("[natsu] dsh catalog", error);
    })
    .finally(() => {
      inflight = null;
    });
  return inflight;
}

/**
 * Open a throwaway session in an empty scratch directory and read its model
 * list. dsh only lists the models its configured routes can reach, so this
 * also reflects the user's key.
 */
export async function discoverDshModels() {
  const cwd = await harnessScratchDir();
  const probeId = `${PROBE_ID}-${crypto.randomUUID()}`;
  const acp = new AcpClient(probeId, {
    onRequest: (id, method) => {
      const response =
        method === "session/request_permission"
          ? acp.respond(id, { outcome: { outcome: "cancelled" } })
          : acp.respondError(id, { code: -32601, message: `Method not found: ${method}` });
      void response.catch(() => undefined);
    },
  });
  watchChild(
    probeId,
    (line) => acp.pushLine(line),
    () => acp.close(new Error("DeepSeek Harness probe exited")),
  );
  try {
    await startDshAcp(probeId, cwd, acp);
    const created = await acp.request(
      "session/new",
      { cwd, mcpServers: [] },
      REQUEST_TIMEOUT_MS,
    );
    const sessionId = sessionIdFromResult(created);
    if (sessionId) {
      await acp
        .request("session/close", { sessionId }, REQUEST_TIMEOUT_MS)
        .catch(() => undefined);
    }
    return dshModelsFromSession(created);
  } finally {
    acp.close();
    unwatchChild(probeId);
    await killChild(probeId).catch(() => undefined);
  }
}
