import { nativeModelId } from "../../../../features/sessions/model/models";
import {
  buildThreadTitlePrompt,
  parseGeneratedSessionTitle,
  type GeneratedSessionTitle,
} from "../../../../features/sessions/model/sessionTitle";
import { abortTextPromptRace } from "../../core/abortTextPrompt";
import { AcpClient } from "../../core/acp";
import { harnessScratchDir, killChild, unwatchChild, watchChild } from "../../core/child";
import type { TitleInput } from "../../core/registry";
import {
  asRecord,
  extractModelConfigId,
  permissionOptionId,
  permissionRequestFromAcp,
  readConfigOptions,
  sessionIdFromResult,
} from "../antigravity/antigravityProtocol";
import { startDshAcp } from "./dsh";
import { dshModelValue } from "./dshProtocol";

const TEXT_CHILD_PREFIX = "natsu-dsh-text-";
const REQUEST_TIMEOUT_MS = 30_000;
const CLOSE_TIMEOUT_MS = 5_000;
const PROMPT_TIMEOUT_MS = 2 * 60_000;
const TITLE_TIMEOUT_MS = 90_000;

const activeClients = new Map<string, AcpClient>();
let turns: Promise<void> = Promise.resolve();

export type DshTextInput = {
  prompt: string;
  model?: string;
  timeoutMs?: number;
  signal?: AbortSignal;
};

/**
 * One isolated prompt in a fresh dsh session. dsh has no read-only mode and
 * edits its workspace without asking, so the session runs in an empty scratch
 * directory, not the user's project, every permission it asks for is refused,
 * and reasoning is turned off. Only used for short text such as titles.
 */
export function runDshTextPrompt(input: DshTextInput): Promise<string> {
  const run = turns.catch(() => undefined).then(() => promptOnce(input));
  turns = run.then(
    () => undefined,
    () => undefined,
  );
  return run;
}

export async function stopDshTextPrompt(): Promise<void> {
  await Promise.all(
    [...activeClients.entries()].map(async ([childId, acp]) => {
      activeClients.delete(childId);
      acp.close(new Error("DeepSeek Harness text prompt stopped"));
      unwatchChild(childId);
      await killChild(childId).catch(() => undefined);
    }),
  );
}

export async function generateDshSessionTitle(
  input: TitleInput & { model?: string },
): Promise<GeneratedSessionTitle | null> {
  try {
    const output = await runDshTextPrompt({
      prompt: buildThreadTitlePrompt(input.message),
      model: input.model,
      timeoutMs: TITLE_TIMEOUT_MS,
    });
    return parseGeneratedSessionTitle(output, input.message);
  } catch (error) {
    console.debug("[natsu] dsh session title", error);
    return null;
  }
}

async function promptOnce(input: DshTextInput): Promise<string> {
  input.signal?.throwIfAborted();
  const cwd = await harnessScratchDir();
  const childId = `${TEXT_CHILD_PREFIX}${crypto.randomUUID()}`;
  let output = "";
  let collecting = false;
  let closed = false;
  const acp: AcpClient = new AcpClient(childId, {
    onNotification: (method, params) => {
      if (method !== "session/update" || !collecting) return;
      const update = asRecord(asRecord(params)?.update);
      if (update?.sessionUpdate !== "agent_message_chunk") return;
      const text = asRecord(update.content)?.text;
      if (typeof text === "string") output += text;
    },
    onRequest: (id, method, params) => {
      const response =
        method === "session/request_permission"
          ? (() => {
              const request = permissionRequestFromAcp(params);
              const optionId = permissionOptionId("deny", request.optionIds, request.optionKinds);
              return acp.respond(id, {
                outcome: optionId ? { outcome: "selected", optionId } : { outcome: "cancelled" },
              });
            })()
          : acp.respondError(id, { code: -32601, message: `Method not found: ${method}` });
      void response.catch(() => undefined);
    },
  });
  activeClients.set(childId, acp);
  watchChild(
    childId,
    (line) => acp.pushLine(line),
    () => {
      closed = true;
      acp.close(new Error("DeepSeek Harness text prompt exited"));
    },
  );

  let sessionId: string | undefined;
  const abort = abortTextPromptRace(input.signal, () =>
    sessionId
      ? acp.notify("session/cancel", { sessionId }).catch(() => undefined)
      : undefined,
  );
  try {
    const run = async () => {
      await startDshAcp(childId, cwd, acp);
      const created = await acp.request(
        "session/new",
        { cwd, mcpServers: [] },
        REQUEST_TIMEOUT_MS,
      );
      sessionId = sessionIdFromResult(created);
      if (!sessionId) throw new Error("DeepSeek Harness did not return a session id");
      const options = readConfigOptions(asRecord(created)?.configOptions);
      const modelConfigId = extractModelConfigId(options);
      const model = options.find((option) => option.id === modelConfigId);
      const key = input.model ? nativeModelId(input.model).trim() : "";
      if (model && key && key !== "default") {
        const value = dshModelValue(key, model.choices);
        if (value !== model.currentValue && (!model.choices || model.choices.includes(value))) {
          await acp
            .request(
              "session/set_config_option",
              { sessionId, configId: modelConfigId, value },
              REQUEST_TIMEOUT_MS,
            )
            .catch(() => undefined);
        }
      }
      const effort = options.find((option) => option.category === "thought_level");
      const low = ["off", "low"].find((value) => effort?.choices?.includes(value));
      if (effort && low && effort.currentValue !== low) {
        await acp
          .request(
            "session/set_config_option",
            { sessionId, configId: effort.id, value: low },
            REQUEST_TIMEOUT_MS,
          )
          .catch(() => undefined);
      }
      collecting = true;
      await acp.request(
        "session/prompt",
        { sessionId, prompt: [{ type: "text", text: input.prompt }] },
        input.timeoutMs ?? PROMPT_TIMEOUT_MS,
      );
      collecting = false;
      return output;
    };
    return await Promise.race([run(), ...(abort.promise ? [abort.promise] : [])]);
  } finally {
    collecting = false;
    if (sessionId && !closed && !input.signal?.aborted && activeClients.has(childId)) {
      await acp
        .request("session/close", { sessionId }, CLOSE_TIMEOUT_MS)
        .catch(() => undefined);
    }
    abort.detach();
    activeClients.delete(childId);
    acp.close();
    unwatchChild(childId);
    await killChild(childId).catch(() => undefined);
  }
}
