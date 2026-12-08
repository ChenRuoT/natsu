import { HARNESSES } from "../../sessions/model/session";
import { modelsFor } from "../../sessions/model/models";
import {
  isHarnessAvailable,
  probeHarnessAvailability,
} from "../../../integrations/harness/core/availability";
import { refreshHarnessCatalogs } from "../../../integrations/harness/core/registry";
import {
  validateOrchestrationSettings,
  type OrchestrationChoice,
} from "./orchestrationPlan";

/** Currently available harness/model pairs, deduplicated by harness and model id. */
export function currentChoices(): OrchestrationChoice[] {
  const seen = new Set<string>();
  const choices: OrchestrationChoice[] = [];
  for (const harness of HARNESSES) {
    if (!isHarnessAvailable(harness)) continue;
    for (const { id, name } of modelsFor(harness)) {
      const key = `${harness}\0${id}`;
      if (seen.has(key)) continue;
      seen.add(key);
      choices.push({ harness, model: id, name });
    }
  }
  return choices;
}

/** Discover worker choices only when the user sends an orchestration request. */
export async function discoverOrchestrationSettings() {
  await probeHarnessAvailability();
  const installed = HARNESSES.filter(isHarnessAvailable);
  await refreshHarnessCatalogs(installed);
  return validateOrchestrationSettings({
    maxWorkers: 2,
    choices: currentChoices(),
  });
}
