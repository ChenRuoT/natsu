import { execFileSync } from "node:child_process";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  createHostWorktree,
  hostWorktrees,
  removeHostWorktree,
} from "./git-worktrees";
import {
  buildHookSpawnSpec,
  hookContentHash,
  loadWorktreeConfig,
  parseWorktreeInclude,
  runSingleHookCommand,
  validateRelativePath,
} from "./worktree-hooks";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
});

function createRepo(): string {
  const cwd = mkdtempSync(join(tmpdir(), "natsu-host-hooks-"));
  const git = (...args: string[]) => execFileSync("git", args, { cwd });
  git("init", "-q");
  git("checkout", "-q", "-b", "main");
  writeFileSync(join(cwd, ".gitignore"), ".env\nnode_modules/\nignored.txt\n");
  writeFileSync(join(cwd, "README.md"), "hello\n");
  git("add", ".");
  git(
    "-c",
    "user.name=Test",
    "-c",
    "user.email=test@example.com",
    "commit",
    "-q",
    "-m",
    "initial",
  );
  cleanups.push(async () => {
    const root = join(cwd, "..", `${cwd.split(/[\\/]/).pop()}-worktrees`);
    rmSync(root, { recursive: true, force: true });
    rmSync(cwd, { recursive: true, force: true });
  });
  return cwd;
}

describe("host worktree lifecycle hooks", () => {
  it("validates relative paths and rejects traversal", () => {
    expect(validateRelativePath(".env")).toBe(".env");
    expect(validateRelativePath("apps/web/.env.local")).toBe(
      "apps/web/.env.local",
    );
    expect(validateRelativePath(".\\node_modules")).toBe("node_modules");
    expect(() => validateRelativePath("")).toThrow();
    expect(() => validateRelativePath("../secret")).toThrow();
    expect(() => validateRelativePath("a/../../secret")).toThrow();
    expect(() => validateRelativePath("/etc/passwd")).toThrow();
    expect(() => validateRelativePath("C:\\Windows\\System32")).toThrow();
    expect(() => validateRelativePath(".git/config")).toThrow();
    expect(() => validateRelativePath("foo\0bar")).toThrow();
  });

  it("parses .natsu/worktree.json with .worktreeinclude fallback", async () => {
    const cwd = createRepo();
    mkdirSync(join(cwd, ".natsu"), { recursive: true });
    writeFileSync(
      join(cwd, ".natsu/worktree.json"),
      JSON.stringify({
        copyPaths: [".env"],
        linkPaths: ["node_modules"],
        setup: ["echo ready"],
        cleanup: ["echo bye"],
      }),
    );
    writeFileSync(
      join(cwd, ".worktreeinclude"),
      "# comment\n\n.env\nnode_modules\nignored.txt\n",
    );

    const loaded = await loadWorktreeConfig(cwd);
    expect(loaded.hasJsonConfig).toBe(true);
    expect(loaded.hasWorktreeInclude).toBe(true);
    expect(loaded.effectiveLinkPaths).toEqual(["node_modules"]);
    expect(loaded.effectiveCopyPaths).toEqual([".env", "ignored.txt"]);
    expect(parseWorktreeInclude("# a\n.env\n.env\n")).toEqual([".env"]);
  });

  it("skips untrusted setup hooks while still copying and linking", async () => {
    const cwd = createRepo();
    writeFileSync(join(cwd, ".env"), "KEY=1\n");
    mkdirSync(join(cwd, "node_modules/pkg"), { recursive: true });
    writeFileSync(join(cwd, "node_modules/pkg/index.js"), "ok");
    mkdirSync(join(cwd, ".natsu"), { recursive: true });
    writeFileSync(
      join(cwd, ".natsu/worktree.json"),
      JSON.stringify({
        copyPaths: [".env"],
        linkPaths: ["node_modules"],
        setup: ["echo ran > setup-ran.txt"],
      }),
    );

    const tree = await createHostWorktree(cwd, "untrusted-wt", "HEAD", false);
    expect(readFileSync(join(tree.path, ".env"), "utf8")).toBe("KEY=1\n");
    expect(lstatSync(join(tree.path, "node_modules")).isSymbolicLink()).toBe(
      true,
    );
    expect(existsSync(join(tree.path, "setup-ran.txt"))).toBe(false);
    expect(tree.hookStatus?.skippedUntrusted).toBe(true);

    await removeHostWorktree(cwd, tree.path);
    expect(existsSync(tree.path)).toBe(false);
    expect(readFileSync(join(cwd, "node_modules/pkg/index.js"), "utf8")).toBe(
      "ok",
    );
  });

  it("runs trusted setup and cleanup hooks and preserves linked targets on removal", async () => {
    const cwd = createRepo();
    const markerDir = mkdtempSync(join(tmpdir(), "natsu-host-marker-"));
    cleanups.push(() => rmSync(markerDir, { recursive: true, force: true }));
    const marker = join(markerDir, "cleanup.txt");

    writeFileSync(join(cwd, ".env"), "TRUSTED=1\n");
    mkdirSync(join(cwd, "node_modules/demo"), { recursive: true });
    writeFileSync(join(cwd, "node_modules/demo/keep.txt"), "intact");
    mkdirSync(join(cwd, ".natsu"), { recursive: true });
    writeFileSync(
      join(cwd, ".natsu/worktree.json"),
      JSON.stringify({
        copyPaths: [".env"],
        linkPaths: ["node_modules"],
        setup: ["echo done > setup-done.txt"],
        cleanup: [`echo cleaned > "${marker}"`],
      }),
    );

    const loaded = await loadWorktreeConfig(cwd);
    const hash = hookContentHash(loaded.config);

    const tree = await createHostWorktree(
      cwd,
      "trusted-wt",
      "HEAD",
      false,
      cwd,
      { trustedHookHash: hash },
    );
    expect(existsSync(join(tree.path, "setup-done.txt"))).toBe(true);
    expect(tree.hookStatus?.skippedUntrusted).toBe(false);
    expect(tree.hookStatus?.copiedPaths).toEqual([".env"]);
    expect(tree.hookStatus?.linkedPaths).toEqual(["node_modules"]);

    await removeHostWorktree(cwd, tree.path, { trustedHookHash: hash });
    expect(existsSync(tree.path)).toBe(false);
    expect(existsSync(marker)).toBe(true);
    expect(readFileSync(join(cwd, "node_modules/demo/keep.txt"), "utf8")).toBe(
      "intact",
    );
    const listed = await hostWorktrees(cwd);
    expect(listed.worktrees.some((t) => t.path === tree.path)).toBe(false);
  });

  it("enforces bounded timeout on hung hook commands", async () => {
    const cwd = createRepo();
    const script =
      process.platform === "win32" ? "ping -n 30 127.0.0.1 >nul" : "sleep 30";
    const out = await runSingleHookCommand(script, cwd, cwd, "main", 250);
    expect(out.timedOut).toBe(true);
    expect(out.success).toBe(false);
  });

  it("builds verbatim cmd.exe arguments on Windows so embedded quotes are preserved", () => {
    const script =
      'echo cleaned > "C:\\Users\\RUNNER~1\\AppData\\Local\\Temp\\natsu-host-marker\\cleanup.txt"';
    const winSpec = buildHookSpawnSpec(
      script,
      { ComSpec: "C:\\Windows\\System32\\cmd.exe" },
      "win32",
    );
    expect(winSpec).toEqual({
      command: "C:\\Windows\\System32\\cmd.exe",
      args: ["/D", "/S", "/C", `"${script}"`],
      windowsVerbatimArguments: true,
      detached: false,
    });

    const fallbackWinSpec = buildHookSpawnSpec(script, {}, "win32");
    expect(fallbackWinSpec.command).toBe("cmd.exe");
    expect(fallbackWinSpec.windowsVerbatimArguments).toBe(true);

    const unixSpec = buildHookSpawnSpec("echo ok", {}, "linux");
    expect(unixSpec).toEqual({
      command: "/bin/sh",
      args: ["-c", "echo ok"],
      windowsVerbatimArguments: false,
      detached: true,
    });
  });
});
