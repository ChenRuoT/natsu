import { registerHarness, type HarnessAdapter } from "../../core/registry";
import {
  bindDshSession,
  cancelDshTurn,
  forgetDshSession,
  respondDshApproval,
  sendDshTurn,
  steerDshTurn,
  stopDshSession,
} from "./dsh";
import { refreshDshCatalog } from "./dshCatalog";
import { generateDshSessionTitle, stopDshTextPrompt } from "./dshText";

/**
 * DeepSeek Harness over ACP. No `runTextPrompt`: dsh has no read-only mode,
 * so it stays out of side conversations; titles use an isolated scratch run.
 */
export const dshAdapter: HarnessAdapter = {
  id: "dsh",
  live: true,
  canSteer: false,
  sendTurn: sendDshTurn,
  steerTurn: steerDshTurn,
  cancelTurn: cancelDshTurn,
  respondApproval: respondDshApproval,
  stopSession: stopDshSession,
  forgetSession: forgetDshSession,
  bindSession: bindDshSession,
  refreshCatalog: refreshDshCatalog,
  generateTitle: generateDshSessionTitle,
  stopTextPrompt: stopDshTextPrompt,
};

let registered = false;

export function ensureDshRegistered(): void {
  if (registered) return;
  registerHarness(dshAdapter);
  registered = true;
}
