import {
  buildBranchNamePrompt,
  parseBranchName,
} from "../../../../features/source-control/model/gitText";
import { runClaudeTextPrompt } from "./claudeText";

const GIT_TIMEOUT_MS = 90_000;

export async function generateClaudeBranchName(
  cwd: string,
  message: string,
): Promise<string | null> {
  try {
    const output = await runClaudeTextPrompt({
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
