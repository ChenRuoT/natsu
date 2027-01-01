import { replyLost } from "@/features/connection/linkErrors";
import type { useConnection } from "@/features/connection/ConnectionProvider";
import { makeCommandId } from "@/features/connection/nativeLink";

type Look = { name: string; mascot: string; color: string };
type Creation = {
  look: Look;
  commandId: string;
  // Reaching a later stage never gives permission to repeat an earlier one.
  stage: "verify" | "configure" | "select" | "refresh";
  monoId?: string;
};

// In-memory only, scoped to the paired computer. A dismissed sheet can
// resume the same operation without guessing an ID from a name or a list.
const unfinished = new Map<string, Creation>();
export const pendingMonoCreation = (fingerprint: string) => unfinished.get(fingerprint);
export const forgetMonoCreation = (fingerprint: string) => unfinished.delete(fingerprint);

type MonoCreationConnection = Pick<
  ReturnType<typeof useConnection>,
  "pairing" | "selection" | "isCurrent" | "command" | "select" | "confirmMono"
>;

export async function finishMonoCreation(connection: MonoCreationConnection, look: Look) {
  const { pairing, isCurrent, command, select, selection, confirmMono } = connection;
  if (!pairing || !isCurrent(pairing)) return;
  const owner = pairing.desktop.fingerprint;
  let job = unfinished.get(owner);
  if (!job) {
    job = { look, stage: "verify", commandId: makeCommandId() };
    unfinished.set(owner, job);
    try {
      const created = await command<{ monoId: string }>("mono.create", {}, job.commandId);
      if (created?.monoId) {
        job.monoId = created.monoId;
        job.stage = "configure";
      }
    } catch (reason) {
      if (!replyLost(reason)) {
        if (unfinished.get(owner) === job) unfinished.delete(owner);
        throw reason;
      }
    }
  }
  const current = () => isCurrent(pairing) && unfinished.get(owner) === job;
  if (!current()) return;
  if (job.stage === "verify") {
    const receipt = await command<{ state: string; result?: { monoId?: string } }>(
      "command.status", { commandId: job.commandId },
    );
    // Older computers and restarted peers may have no record. Never
    // automatically turn an unknown outcome into a second creation.
    if (receipt?.state !== "done" || !receipt.result?.monoId) return;
    job.monoId = receipt.result.monoId;
    job.stage = "configure";
  }
  const monoId = job.monoId;
  if (!current() || !monoId) return;
  if (job.stage === "configure") {
    job.look = look;
    await command("mono.update", { monoId, ...look });
    job.stage = "select";
  }
  if (!current()) return;
  if (job.stage === "select") {
    if (selection && !selection.monoIds.includes(monoId))
      await select({ ...selection, monoIds: [...selection.monoIds, monoId] });
    job.stage = "refresh";
  }
  if (!current() || !(await confirmMono(pairing, monoId)) || !current()) return;
  unfinished.delete(owner);
  return monoId;
}
