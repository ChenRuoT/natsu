import { IS_WIN } from "../../../platform/tauri/platform";

/** Shells a Windows terminal can start. Other platforms use `$SHELL`. */
export type TerminalShell = "cmd" | "pwsh";

export const TERMINAL_SHELLS: { id: TerminalShell; label: string }[] = [
  { id: "cmd", label: "Cmd.exe" },
  { id: "pwsh", label: "Pwsh.exe" },
];

const KEY = "natsu.terminalShell";

// Holds a choice only while storage failed to keep it, so later terminals in
// this window still honor it when localStorage is unavailable.
let unsaved: TerminalShell | null = null;

export function parseTerminalShell(value: unknown): TerminalShell | undefined {
  return value === "cmd" || value === "pwsh" ? value : undefined;
}

/** The shell new terminals use, or `undefined` while none was ever chosen. */
export function loadDefaultTerminalShell(): TerminalShell | undefined {
  if (unsaved) return unsaved;
  try {
    return parseTerminalShell(localStorage.getItem(KEY));
  } catch {
    return undefined;
  }
}

export function saveDefaultTerminalShell(shell: TerminalShell): void {
  try {
    localStorage.setItem(KEY, shell);
    unsaved = null;
  } catch {
    unsaved = shell;
  }
}

/**
 * Shell to record on a terminal being created: the explicit pick, else the
 * saved default. Always `undefined` off Windows, where `$SHELL` decides.
 */
export function shellForNewTerminal(
  explicit?: TerminalShell,
): TerminalShell | undefined {
  if (!IS_WIN) return undefined;
  return explicit ?? loadDefaultTerminalShell();
}
