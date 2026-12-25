import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  acquireHarnessBridge: vi.fn(),
  close: vi.fn(),
  frames: [] as Array<(record: Record<string, unknown>) => void>,
  killChild: vi.fn(),
  onExit: undefined as ((code: number | null) => void) | undefined,
  pushLine: vi.fn(),
  releaseBridge: vi.fn(),
  request: vi.fn(),
  resolveBinary: vi.fn(),
  resolveOmpBinary: vi.fn(),
  spawnChild: vi.fn(),
  unwatchChild: vi.fn(),
  watchChild: vi.fn(),
  writeChild: vi.fn(),
}));

vi.mock("../../core/child", () => ({
  acquireHarnessBridge: mocks.acquireHarnessBridge,
  killChild: mocks.killChild,
  resolveOmpBinary: mocks.resolveOmpBinary,
  resolvePiBinary: mocks.resolveBinary,
  spawnChild: mocks.spawnChild,
  unwatchChild: mocks.unwatchChild,
  watchChild: mocks.watchChild,
  writeChild: mocks.writeChild,
}));

vi.mock("./piClient", () => ({
  PiRpc: class {
    pushLine = mocks.pushLine;
    request = mocks.request;
    close = mocks.close;

    constructor(
      _sessionId: string,
      onFrame: (record: Record<string, unknown>) => void,
    ) {
      mocks.frames.push(onFrame);
    }
  },
}));

import { ompCommandsFromRpcData } from "./piSkills";

beforeEach(() => {
  for (const value of Object.values(mocks)) {
    if (typeof value === "function" && "mockReset" in value) {
      value.mockReset();
    }
  }
  mocks.frames.length = 0;
  mocks.onExit = undefined;
  mocks.acquireHarnessBridge.mockResolvedValue(mocks.releaseBridge);
  mocks.resolveBinary.mockResolvedValue({ path: "/bin/pi" });
  mocks.resolveOmpBinary.mockResolvedValue({ path: "/bin/omp" });
  mocks.spawnChild.mockResolvedValue(undefined);
  mocks.killChild.mockResolvedValue(undefined);
  mocks.writeChild.mockResolvedValue(undefined);
  mocks.request.mockResolvedValue({ data: { commands: [] } });
  mocks.watchChild.mockImplementation(
    (
      _id: string,
      _onLine: (line: string) => void,
      onExit: (code: number | null) => void,
    ) => {
      mocks.onExit = onExit;
    },
  );
});

describe("OMP native commands", () => {
  it("preserves metadata from all command origins and escapes reserved Natsu commands", () => {
    expect(
      ompCommandsFromRpcData({
        commands: [
          { name: "plan", source: "builtin" },
          { name: "compact", source: "builtin" },
          { name: "new", source: "builtin" },
          { name: "new-session", source: "builtin" },
          { name: "add-to-folder", source: "builtin" },
          {
            name: "Review_Code",
            source: "custom",
            aliases: ["review", null],
            description: "Choose reviewer",
            input: { hint: "<reviewer> [path]" },
            subcommands: [
              {
                name: "list",
                description: "List reviewers",
                usage: "list --all",
              },
              null,
            ],
          },
          { name: "Review_Code", description: "duplicate" },
          { name: "skill:design", source: "skill" },
          { name: "mcp:search", source: "mcp" },
          { name: "file", source: "file" },
          { name: "extension", source: "extension" },
          { name: "" },
          { name: "bad command" },
          null,
        ],
      }),
    ).toEqual([
      {
        name: "plan",
        invocation: "omp:plan",
        description: "",
        source: "omp",
        origin: "builtin",
      },
      {
        name: "compact",
        invocation: "omp:compact",
        description: "",
        source: "omp",
        origin: "builtin",
      },
      {
        name: "new",
        invocation: "new",
        description: "",
        source: "omp",
        origin: "builtin",
      },
      {
        name: "new-session",
        invocation: "new-session",
        description: "",
        source: "omp",
        origin: "builtin",
      },
      {
        name: "add-to-folder",
        invocation: "omp:add-to-folder",
        description: "",
        source: "omp",
        origin: "builtin",
      },
      {
        name: "Review_Code",
        invocation: "Review_Code",
        source: "omp",
        origin: "custom",
        description: "Choose reviewer",
        aliases: ["review"],
        inputHint: "<reviewer> [path]",
        subcommands: [
          { name: "list", description: "List reviewers", usage: "list --all" },
        ],
      },
      {
        name: "skill:design",
        invocation: "skill:design",
        description: "",
        source: "omp",
        origin: "skill",
      },
      {
        name: "mcp:search",
        invocation: "mcp:search",
        description: "",
        source: "omp",
        origin: "mcp",
      },
      {
        name: "file",
        invocation: "file",
        description: "",
        source: "omp",
        origin: "file",
      },
      {
        name: "extension",
        invocation: "extension",
        description: "",
        source: "omp",
        origin: "extension",
      },
    ]);
  });

  it.each([undefined, {}, { commands: null }])(
    "rejects malformed inventories: %j",
    (value) => {
      expect(() => ompCommandsFromRpcData(value)).toThrow(/commands/);
    },
  );
});
