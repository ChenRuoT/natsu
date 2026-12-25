import type { HarnessId } from "../../../features/sessions/model/session";

/** Provider-owned commands share a picker, but execute inside their harness. */
export type NativeCommand = {
  name: string;
  description: string;
  invocation: string;
  source: HarnessId;
  origin?: string;
  aliases?: string[];
  inputHint?: string;
  subcommands?: Array<{ name: string; description?: string; usage?: string }>;
};

export type CommandContext = { cwd: string; sessionId?: string };

const RESERVED_COMMANDS = new Set(["plan", "compact", "add-to-folder"]);

export function nativeCommandInvocation(
  harness: HarnessId,
  name: string,
): string {
  return RESERVED_COMMANDS.has(name) ? `${harness}:${name}` : name;
}
