import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import {
  appendFile,
  mkdir,
  mkdtemp,
  readFile,
  realpath,
  rm,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import {
  cargoEnv,
  parseDevArgs,
  startDev,
  testCommands,
  useNextest,
} from "./dev-native.mjs";

const GiB = 1024 ** 3;

test("builds with every CPU unless memory is short, and never overrides an explicit job count", () => {
  assert.equal(
    cargoEnv({}, { cpus: 32, memory: 64 * GiB }).CARGO_BUILD_JOBS,
    undefined,
  );
  assert.equal(
    cargoEnv({}, { cpus: 16, memory: 16 * GiB }).CARGO_BUILD_JOBS,
    undefined,
  );
  assert.equal(
    cargoEnv({}, { cpus: 16, memory: 8 * GiB }).CARGO_BUILD_JOBS,
    "8",
  );
  assert.equal(
    cargoEnv({}, { cpus: 4, memory: 0.5 * GiB }).CARGO_BUILD_JOBS,
    "1",
  );
  assert.equal(
    cargoEnv({ CARGO_BUILD_JOBS: "2" }, { cpus: 32, memory: 64 * GiB })
      .CARGO_BUILD_JOBS,
    "2",
  );
  assert.equal(
    cargoEnv({ CARGO_BUILD_JOBS: "24" }, { cpus: 16, memory: 4 * GiB })
      .CARGO_BUILD_JOBS,
    "24",
  );
  assert.equal(
    cargoEnv({ PATH: "x" }, { cpus: 8, memory: 64 * GiB }).PATH,
    "x",
  );
});

const gpuiOptLevel = [
  "--config",
  "profile.native-dev.package.natsu-gpui.opt-level=0",
];

test("cargo test keeps the original commands, including serial GPUI tests", () => {
  assert.deepEqual(testCommands(["links"], { nextest: false }), [
    ["test", "--locked", "-p", "natsu-mobile-link", "-p", "natsu-host-link"],
  ]);
  assert.deepEqual(testCommands(["core", "gpui"], { nextest: false }), [
    [
      "test",
      "--manifest-path",
      "crates/natsu-gpui/Cargo.toml",
      "--locked",
      "-p",
      "natsu-core",
      "--profile",
      "native-dev",
    ],
    [
      "test",
      "--manifest-path",
      "crates/natsu-gpui/Cargo.toml",
      "--locked",
      ...gpuiOptLevel,
      "-p",
      "natsu-gpui",
      "--profile",
      "native-dev",
      "--",
      "--test-threads=1",
    ],
  ]);
  assert.deepEqual(
    testCommands(["gpui"], { nextest: false, extra: ["terminal"] })
      .at(-1)
      .slice(-3),
    ["terminal", "--", "--test-threads=1"],
  );
});

test("nextest builds the native suites once and runs them in parallel", () => {
  assert.deepEqual(testCommands(["links"], { nextest: true }), [
    [
      "nextest",
      "run",
      "--locked",
      "-p",
      "natsu-mobile-link",
      "-p",
      "natsu-host-link",
    ],
  ]);
  assert.deepEqual(
    testCommands(["core", "gpui"], { nextest: true, extra: ["terminal"] }),
    [
      [
        "nextest",
        "run",
        "--config-file",
        ".config/nextest.toml",
        "--manifest-path",
        "crates/natsu-gpui/Cargo.toml",
        "--locked",
        ...gpuiOptLevel,
        "-p",
        "natsu-core",
        "-p",
        "natsu-gpui",
        "--cargo-profile",
        "native-dev",
        "terminal",
      ],
    ],
  );
  assert.equal(
    testCommands(["core"], { nextest: true })[0].includes("--config"),
    false,
  );
  assert.equal(
    testCommands(["links", "core", "gpui"], { nextest: true }).length,
    2,
  );
  assert.throws(
    () => testCommands(["web"], { nextest: true }),
    /Unknown test suite "web"/,
  );
});

test("uses nextest when installed unless NATSU_NEXTEST says otherwise", () => {
  assert.equal(
    useNextest({}, () => true),
    true,
  );
  assert.equal(
    useNextest({}, () => false),
    false,
  );
  assert.equal(
    useNextest({ NATSU_NEXTEST: "0" }, () => {
      throw new Error("not probed");
    }),
    false,
  );
  assert.equal(
    useNextest({ NATSU_NEXTEST: "1" }, () => true),
    true,
  );
  assert.throws(
    () => useNextest({ NATSU_NEXTEST: "1" }, () => false),
    /cargo-nextest is not installed/,
  );
});

test("forwards app options and rejects the retired runner flags", () => {
  assert.deepEqual(parseDevArgs([]), { args: [] });
  assert.deepEqual(parseDevArgs(["--natsu-data", "--cwd", "a project"]), {
    args: ["--natsu-data", "--cwd", "a project"],
  });
  assert.deepEqual(
    parseDevArgs(["--dev-data", "--cwd", "--watch", "--natsu-db", "--bundle"]),
    {
      args: ["--dev-data", "--cwd", "--watch", "--natsu-db", "--bundle"],
    },
  );
  assert.deepEqual(parseDevArgs(["--", "--cwd", "a project"]), {
    args: ["--cwd", "a project"],
  });
  for (const arg of ["--watch", "--bundle"]) {
    assert.throws(
      () => parseDevArgs([arg]),
      /not supported.*rebuild and restart/,
    );
  }
});

async function fixture(t, env = {}, options = {}) {
  const root = await realpath(await mkdtemp(join(tmpdir(), "natsu-dev-test-")));
  const messages = [];
  const children = [];
  const calls = [];
  let dev;
  // Register cleanup before setup so failed assertions never leave child processes.
  t.after(async () => {
    await dev?.close();
    for (const child of children)
      if (child.exitCode === null && child.signalCode === null)
        child.kill("SIGKILL");
    await rm(root, { recursive: true, force: true });
  });
  await mkdir(join(root, "crates/app/src"), { recursive: true });
  await writeFile(join(root, "crates/app/src/main.rs"), "initial");
  const helper = join(root, "fake-process.mjs");
  await writeFile(
    helper,
    `
    import { appendFileSync, existsSync } from "node:fs";
    import { join } from "node:path";
    const root = process.cwd();
    const event = (name) => appendFileSync(join(root, "events"), name + "\\n");
    if (process.argv[2] === "metadata") {
      console.log(JSON.stringify({ target_directory: join(root, "custom-target"), packages: [{name: "natsu-gpui", version: "0.15.0"}] }));
    } else if (process.argv[2] === "build") {
      event("build");
      await new Promise((resolve) => setTimeout(resolve, Number(process.env.TEST_BUILD_DELAY || 30)));
      if (existsSync(join(root, "fail-build"))) { event("failed"); process.exit(1); }
      event("built");
    } else if (process.argv[2] === "package") {
      event("package");
      if (existsSync(join(root, "fail-package"))) { event("package-failed"); process.exit(1); }
    } else {
      event("start:" + JSON.stringify(process.argv.slice(3)));
      process.stdin.once("data", () => { event("quit"); process.exit(0); });
      process.stdin.once("end", () => process.exit(0));
      process.stdin.resume();
    }
  `,
  );
  dev = await startDev({
    root,
    platform: "linux",
    args: ["--dev-data", "--cwd", "a project with spaces"],
    debounce: 40,
    ...options,
    env: { ...process.env, ...env },
    log: (message) => messages.push(message),
    spawnProcess(command, args, options) {
      calls.push({ command, args, options });
      const task =
        command === "cargo" ? args[0] : command === "bash" ? "package" : "app";
      const child = spawn(
        process.execPath,
        [helper, task, ...(task === "app" ? args : [])],
        {
          ...options,
          stdio:
            command === "cargo" && args[0] === "metadata"
              ? ["ignore", "pipe", "pipe"]
              : ["pipe", "pipe", "pipe"],
        },
      );
      children.push(child);
      return child;
    },
  });
  const events = async () =>
    (await readFile(join(root, "events"), "utf8").catch(() => ""))
      .trim()
      .split("\n")
      .filter(Boolean);
  const until = async (predicate) => {
    const deadline = Date.now() + 10_000;
    while (Date.now() < deadline) {
      if (await predicate(await events())) return;
      await delay(20);
    }
    assert.fail(
      `Timed out. Events: ${JSON.stringify(await events())}. Logs: ${messages.join("; ")}`,
    );
  };
  const starts = (events) =>
    events.filter((event) => event.startsWith("start:")).length;
  return { root, dev, calls, messages, events, until, starts };
}

test("file saves never rebuild, including edits during a requested build", {
  timeout: 20_000,
}, async (t) => {
  const f = await fixture(t, { TEST_BUILD_DELAY: "250" });
  await f.until((events) => f.starts(events) === 1);
  for (let edit = 0; edit < 3; edit++) {
    await appendFile(join(f.root, "crates/app/src/main.rs"), `edit ${edit}`);
    await delay(75);
  }
  await delay(600);
  assert.equal(
    (await f.events()).filter((event) => event === "build").length,
    1,
  );

  f.dev.requestBuild();
  await f.until(
    (events) => events.filter((event) => event === "build").length === 2,
  );
  await appendFile(
    join(f.root, "crates/app/src/main.rs"),
    "edit during manual build",
  );
  await f.until((events) => f.starts(events) === 2);
  await delay(600);
  const events = await f.events();
  assert.equal(events.filter((event) => event === "build").length, 2);
  assert.equal(events.filter((event) => event === "quit").length, 1);
});

test("manual restart keeps the app on a failed build and shuts it down after a successful retry", {
  timeout: 20_000,
}, async (t) => {
  const f = await fixture(t);
  await f.until((events) => f.starts(events) === 1);
  assert.deepEqual(f.calls.find((call) => call.args[0] === "build").args, [
    "build",
    "--manifest-path",
    "crates/natsu-gpui/Cargo.toml",
    "--locked",
    "-p",
    "natsu-gpui",
    "--bin",
    "natsu-gpui",
    "--profile",
    "native-dev",
  ]);
  const launch = f.calls.find((call) => call.command !== "cargo");
  assert.ok(launch.command.startsWith(join(f.root, "custom-target")));
  assert.equal(launch.options.env.NATSU_DEV_RELOAD, "1");
  assert.deepEqual(launch.args, [
    "--dev-data",
    "--cwd",
    "a project with spaces",
  ]);

  await writeFile(join(f.root, "fail-build"), "");
  f.dev.requestBuild();
  await f.until((events) => events.includes("failed"));
  assert.equal(f.starts(await f.events()), 1);
  assert.equal((await f.events()).includes("quit"), false);

  await rm(join(f.root, "fail-build"));
  f.dev.requestBuild();
  await f.until((events) => f.starts(events) === 2);
  const events = await f.events();
  assert.ok(
    events.lastIndexOf("built") < events.indexOf("quit"),
    events.join(", "),
  );
  assert.ok(
    events.indexOf("quit") <
      events.findLastIndex((event) => event.startsWith("start:")),
  );
  await f.dev.close();
  assert.equal(
    (await f.events()).filter((event) => event === "quit").length,
    2,
  );
});

test("coalesces restart requests during a build without launching stale code or overlapping Cargo", {
  timeout: 20_000,
}, async (t) => {
  const f = await fixture(t, { TEST_BUILD_DELAY: "900" });
  await f.until((events) => f.starts(events) === 1);
  f.dev.requestBuild();
  await f.until(
    (events) => events.filter((event) => event === "build").length === 2,
  );
  f.dev.requestBuild();
  await delay(100);
  f.dev.requestBuild();
  await f.until((events) => f.starts(events) === 2);
  const events = await f.events();
  assert.equal(
    events.filter((event) => event === "build").length,
    3,
    events.join(", "),
  );
  assert.equal(events.filter((event) => event === "quit").length, 1);
  assert.ok(events.indexOf("quit") > events.lastIndexOf("built"));
});

test("macOS bundles automatically and preserves the selected data mode for Finder", async (t) => {
  for (const [args, mode] of [
    [[], "dev-data"],
    [["--natsu-data"], "natsu-data"],
    [["--natsu-data", "--dev-data", "--cwd", "--natsu-data"], "dev-data"],
  ]) {
    await t.test(`${mode}: ${JSON.stringify(args)}`, async (t) => {
      const f = await fixture(t, {}, { platform: "darwin", args });
      await f.until((events) => f.starts(events) === 1);
      const packaged = f.calls.find((call) => call.command === "bash");
      assert.deepEqual(packaged.args, [
        "scripts/bundle-native-macos.sh",
        "native-dev",
        join(f.root, "custom-target"),
        "0.15.0",
        mode,
      ]);
      const app = f.calls.find(
        (call) => !["cargo", "bash"].includes(call.command),
      );
      assert.equal(
        app.command,
        join(
          f.root,
          "custom-target/native-dev/Natsu Development.app/Contents/MacOS/natsu-gpui",
        ),
      );
      assert.deepEqual(app.args, args);
      const events = await f.events();
      assert.ok(events.indexOf("built") < events.indexOf("package"));
      assert.ok(
        events.indexOf("package") <
          events.findIndex((event) => event.startsWith("start:")),
      );
    });
  }
});

test("failed macOS packaging keeps the current app running", async (t) => {
  const f = await fixture(t, {}, { platform: "darwin" });
  await f.until((events) => f.starts(events) === 1);
  await writeFile(join(f.root, "fail-package"), "");
  f.dev.requestBuild();
  await f.until((events) => events.includes("package-failed"));
  assert.equal(f.starts(await f.events()), 1);
  assert.equal((await f.events()).includes("quit"), false);
});

test("Windows launches the executable from the configured build target", async (t) => {
  const f = await fixture(
    t,
    { CARGO_BUILD_TARGET: "x86_64-pc-windows-msvc" },
    { platform: "win32" },
  );
  await f.until((events) => f.starts(events) === 1);
  assert.equal(
    f.calls.some((call) => call.command === "bash"),
    false,
  );
  const app = f.calls.find((call) => call.command !== "cargo");
  assert.equal(
    app.command,
    join(
      f.root,
      "custom-target/x86_64-pc-windows-msvc/native-dev/natsu-gpui.exe",
    ),
  );
  assert.equal(app.options.detached, false);
});

test("closing during compilation terminates Cargo and never launches an app", {
  timeout: 10_000,
}, async (t) => {
  const f = await fixture(t, { TEST_BUILD_DELAY: "5000" });
  await f.until((events) => events.includes("build"));
  await f.dev.close();
  assert.equal(f.starts(await f.events()), 0);
  assert.ok(f.calls.every((call) => call.command === "cargo"));
});
