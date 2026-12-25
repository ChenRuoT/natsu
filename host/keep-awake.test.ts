import { EventEmitter } from "node:events";
import { afterEach, describe, expect, it, vi } from "vitest";
import { KeepAwakeGuard, type KeepAwakeChild } from "./keep-awake";

function fakeChild(): KeepAwakeChild & EventEmitter & { killed: boolean } {
  const emitter = new EventEmitter() as KeepAwakeChild &
    EventEmitter & { killed: boolean };
  emitter.killed = false;
  emitter.kill = vi.fn(() => {
    emitter.killed = true;
    emitter.emit("exit", 0, "SIGTERM");
    return true;
  });
  emitter.unref = vi.fn(() => emitter);
  return emitter;
}

describe("KeepAwakeGuard", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("spawns caffeinate on macOS with -i -w <pid> and refcounts runs", () => {
    const child = fakeChild();
    const spawn = vi.fn(() => child);
    const guard = new KeepAwakeGuard({
      platform: "darwin",
      pid: 4242,
      graceMs: 0,
      spawn,
    });

    guard.acquire();
    expect(spawn).toHaveBeenCalledTimes(1);
    expect(spawn).toHaveBeenCalledWith(
      "caffeinate",
      ["-i", "-w", "4242"],
      { stdio: "ignore" },
    );
    expect(guard.active).toBe(true);

    // Second concurrent run reuses the same inhibitor.
    guard.acquire();
    expect(spawn).toHaveBeenCalledTimes(1);
    expect(guard.count).toBe(2);

    // Releasing one keeps it active.
    guard.release();
    expect(guard.active).toBe(true);
    expect(child.kill).not.toHaveBeenCalled();

    // Releasing the last stops it when graceMs is 0.
    guard.release();
    expect(guard.active).toBe(false);
    expect(child.kill).toHaveBeenCalledTimes(1);
  });

  it("spawns systemd-inhibit on Linux and SetThreadExecutionState via PowerShell on Windows", () => {
    const linuxSpawn = vi.fn(() => fakeChild());
    const linux = new KeepAwakeGuard({
      platform: "linux",
      graceMs: 0,
      spawn: linuxSpawn,
    });
    linux.acquire();
    expect(linuxSpawn).toHaveBeenCalledWith(
      "systemd-inhibit",
      expect.arrayContaining(["--what=idle", "cat"]),
      { stdio: ["pipe", "ignore", "ignore"] },
    );
    linux.dispose();

    const winSpawn = vi.fn(() => fakeChild());
    const win = new KeepAwakeGuard({
      platform: "win32",
      graceMs: 0,
      spawn: winSpawn,
    });
    win.acquire();
    expect(winSpawn).toHaveBeenCalledWith(
      "powershell.exe",
      expect.arrayContaining(["-NoProfile", "-NonInteractive", "-Command"]),
      expect.objectContaining({ windowsHide: true }),
    );
    win.dispose();
  });

  it("holds the inhibitor during the 60s grace period and cancels release on rapid restart", () => {
    vi.useFakeTimers();
    const child = fakeChild();
    const spawn = vi.fn(() => child);
    const guard = new KeepAwakeGuard({
      platform: "darwin",
      pid: 100,
      graceMs: 60_000,
      spawn,
    });

    guard.acquire();
    guard.release();
    expect(guard.active).toBe(true);
    expect(child.kill).not.toHaveBeenCalled();

    // Rapid restart at 30s cancels the grace timer without respawning.
    vi.advanceTimersByTime(30_000);
    guard.acquire();
    vi.advanceTimersByTime(60_000);
    expect(guard.active).toBe(true);
    expect(spawn).toHaveBeenCalledTimes(1);
    expect(child.kill).not.toHaveBeenCalled();

    // Release again and let the full 60s elapse.
    guard.release();
    vi.advanceTimersByTime(59_999);
    expect(guard.active).toBe(true);
    vi.advanceTimersByTime(1);
    expect(guard.active).toBe(false);
    expect(child.kill).toHaveBeenCalledTimes(1);
  });

  it("dispose kills active inhibitor immediately and cancels pending grace timer", () => {
    vi.useFakeTimers();
    const child = fakeChild();
    const guard = new KeepAwakeGuard({
      platform: "darwin",
      graceMs: 60_000,
      spawn: () => child,
    });
    guard.acquire();
    guard.release();
    guard.dispose();
    expect(guard.active).toBe(false);
    expect(child.kill).toHaveBeenCalledTimes(1);
  });

  it("treats missing binaries and spawn errors as non-fatal warnings", () => {
    const warn = vi.fn();
    const child = fakeChild();
    const guard = new KeepAwakeGuard({
      platform: "linux",
      graceMs: 0,
      spawn: () => child,
      onWarn: warn,
    });

    guard.acquire();
    child.emit("error", new Error("ENOENT"));
    expect(guard.active).toBe(false);
    expect(warn).toHaveBeenCalledTimes(1);
  });
});
