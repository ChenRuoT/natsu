import {
  buildBranchNamePrompt,
  parseBranchName,
} from "../../../../features/source-control/model/gitText";
import { runCodexTextPrompt } from "./codexText";

const GIT_TIMEOUT_MS = 90_000;

export async function generateCodexBranchName(
  cwd: string,
  message: string,
): Promise<string | null> {
  try {
    const output = await runCodexTextPrompt({
      cwd,
      prompt: buildBranchNamePrompt(message),
      timeoutMs: GIT_TIMEOUT_MS,
    });
    return parseBranchName(output);
  } catch (error) {
    console.debug("[natsu] branch name", error);
    return null;
  }
}
