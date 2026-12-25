import {
  type ChildProcess,
  spawn as nodeSpawn,
  type SpawnOptions,
} from "node:child_process";

/** Delay before releasing the OS sleep inhibitor after the last run ends. */
export const DEFAULT_GRACE_MS = 60_000;

export type KeepAwakeChild = Pick<ChildProcess, "kill" | "on" | "unref">;

export type KeepAwakeSpawn = (
  command: string,
  args: readonly string[],
  options: SpawnOptions,
) => KeepAwakeChild;

export interface HostKeepAwake {
  acquire(): void;
  release(): void;
  dispose(): void;
}

export interface KeepAwakeOptions {
  platform?: NodeJS.Platform;
  pid?: number;
  graceMs?: number;
  spawn?: KeepAwakeSpawn;
  onWarn?: (message: string, error?: unknown) => void;
}

// PowerShell snippet calling SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)
// and blocking on stdin EOF so Windows clears the execution state if the host exits or crashes.
const WINDOWS_KEEP_AWAKE_SCRIPT = [
  "$sig = '[DllImport(\"kernel32.dll\")] public static extern uint SetThreadExecutionState(uint esFlags);';",
  "$k32 = Add-Type -MemberDefinition $sig -Name 'NatsuKeepAwake' -Namespace 'Win32' -PassThru;",
  "[void]$k32::SetThreadExecutionState(0x80000001);",
  "try { [Console]::In.ReadToEnd() | Out-Null } finally { [void]$k32::SetThreadExecutionState(0x80000000) }",
].join(" ");

function inhibitorCommand(
  platform: NodeJS.Platform,
  pid: number,
): { command: string; args: string[]; options: SpawnOptions } | null {
  if (platform === "darwin") {
    return {
      command: "caffeinate",
      args: ["-i", "-w", String(pid)],
      options: { stdio: "ignore" },
    };
  }
  if (platform === "linux") {
    // `cat` ends when its stdin closes, so the lock goes away with the host
    // even if the host is killed.
    return {
      command: "systemd-inhibit",
      args: [
        "--what=idle",
        "--who=Natsu Host",
        "--why=Agent turn running",
        "--mode=block",
        "cat",
      ],
      options: { stdio: ["pipe", "ignore", "ignore"] },
    };
  }
  if (platform === "win32") {
    return {
      command: "powershell.exe",
      args: [
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        WINDOWS_KEEP_AWAKE_SCRIPT,
      ],
      options: { stdio: ["pipe", "ignore", "ignore"], windowsHide: true },
    };
  }
  return null;
}

/**
 * Refcounted OS idle-sleep inhibitor for the headless host daemon.
 *
 * Holds a platform inhibitor while at least one agent turn is running and waits
 * for a 60-second grace period after the count reaches zero before releasing so
 * back-to-back turns do not thrash OS power state.
 */
export class KeepAwakeGuard implements HostKeepAwake {
  private readonly platform: NodeJS.Platform;
  private readonly pid: number;
  private readonly graceMs: number;
  private readonly spawnFn: KeepAwakeSpawn;
  private readonly onWarn: (message: string, error?: unknown) => void;

  private activeRuns = 0;
  private child: KeepAwakeChild | null = null;
  private releaseTimer: ReturnType<typeof setTimeout> | null = null;
  private disposed = false;

  constructor(options: KeepAwakeOptions = {}) {
    this.platform = options.platform ?? process.platform;
    this.pid = options.pid ?? process.pid;
    this.graceMs = options.graceMs ?? DEFAULT_GRACE_MS;
    this.spawnFn =
      options.spawn ??
      ((command, args, spawnOptions) =>
        nodeSpawn(command, [...args], spawnOptions));
    this.onWarn =
      options.onWarn ??
      ((message, error) =>
        console.warn(`[natsu-host] ${message}`, error ?? ""));
  }

  get active(): boolean {
    return this.child !== null;
  }

  get count(): number {
    return this.activeRuns;
  }

  acquire(): void {
    if (this.disposed) return;
    this.activeRuns += 1;
    if (this.releaseTimer) {
      clearTimeout(this.releaseTimer);
      this.releaseTimer = null;
    }
    if (!this.child) {
      this.startInhibitor();
    }
  }

  release(): void {
    if (this.activeRuns > 0) {
      this.activeRuns -= 1;
    }
    if (this.activeRuns > 0 || !this.child || this.disposed) {
      return;
    }
    if (this.graceMs <= 0) {
      this.stopInhibitor();
      return;
    }
    if (!this.releaseTimer) {
      this.releaseTimer = setTimeout(() => {
        this.releaseTimer = null;
        if (this.activeRuns === 0) {
          this.stopInhibitor();
        }
      }, this.graceMs);
      this.releaseTimer.unref?.();
    }
  }

  dispose(): void {
    this.disposed = true;
    this.activeRuns = 0;
    if (this.releaseTimer) {
      clearTimeout(this.releaseTimer);
      this.releaseTimer = null;
    }
    this.stopInhibitor();
  }

  private startInhibitor(): void {
    const spec = inhibitorCommand(this.platform, this.pid);
    if (!spec) return;
    try {
      const child = this.spawnFn(spec.command, spec.args, spec.options);
      this.child = child;
      child.unref?.();
      child.on("error", (error) => {
        if (this.child === child) this.child = null;
        this.onWarn(
          `keep-awake inhibitor (${spec.command}) unavailable`,
          error,
        );
      });
      child.on("exit", () => {
        if (this.child === child) this.child = null;
      });
    } catch (error) {
      this.child = null;
      this.onWarn(
        `keep-awake inhibitor (${spec.command}) failed to start`,
        error,
      );
    }
  }

  private stopInhibitor(): void {
    const child = this.child;
    this.child = null;
    if (!child) return;
    try {
      child.kill();
    } catch {
      // Child already exited.
    }
  }
}
