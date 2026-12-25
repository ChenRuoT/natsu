import { spawn, spawnSync } from "node:child_process";
import { availableParallelism, totalmem } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath, pathToFileURL } from "node:url";

const workspace = fileURLToPath(new URL("../", import.meta.url));
const GiB = 1024 ** 3;

// Cargo already runs one job per CPU. Only cap that when the machine has less
// than about 1 GiB of memory per CPU, so a large rustc wave cannot exhaust RAM.
// An explicit CARGO_BUILD_JOBS (or build.jobs in a Cargo config) always wins.
export function cargoEnv(
  env = process.env,
  { cpus = availableParallelism(), memory = totalmem() } = {},
) {
  if (env.CARGO_BUILD_JOBS) return { ...env };
  const jobs = Math.max(1, Math.min(cpus, Math.floor(memory / GiB)));
  return jobs < cpus ? { ...env, CARGO_BUILD_JOBS: String(jobs) } : { ...env };
}

const gpuiManifest = ["--manifest-path", "crates/natsu-gpui/Cargo.toml"];
// nextest looks for .config/nextest.toml in the workspace root, which for the
// native workspace is crates/natsu-gpui, so it needs the repository file named.
const gpuiNextest = ["--config-file", ".config/nextest.toml"];

// The test suites behind links:check and native:test. Doctests are not run by
// nextest; none of these crates has one (their only fenced doc blocks are `text`).
export const testSuites = {
  links: {
    packages: ["natsu-mobile-link", "natsu-host-link"],
    cargoArgs: ["--locked"],
    nextestArgs: [],
    config: [],
    threads: [],
  },
  core: {
    packages: ["natsu-core"],
    cargoArgs: [...gpuiManifest, "--locked"],
    nextestArgs: gpuiNextest,
    config: [],
    profile: "native-dev",
    threads: [],
  },
  // Tests compile natsu-gpui unoptimized: 59 s instead of 158 s from scratch and
  // ~19 s instead of 125 s after an edit, for ~5% slower tests. The app keeps
  // opt-level 1 (Windows' 1 MB main-thread stack). The override touches only
  // natsu-gpui, so dependencies are shared with clippy and native:dev.
  // One process runs every libtest test, and GPUI tests share process state;
  // nextest runs each test in its own process, so it needs no thread limit.
  gpui: {
    packages: ["natsu-gpui"],
    cargoArgs: [...gpuiManifest, "--locked"],
    nextestArgs: gpuiNextest,
    config: ["profile.native-dev.package.natsu-gpui.opt-level=0"],
    profile: "native-dev",
    threads: ["--test-threads=1"],
  },
};

const configArgs = (config) =>
  [...new Set(config)].flatMap((value) => ["--config", value]);

// Returns the cargo invocations for the requested suites. nextest builds suites
// that share a workspace and profile once and runs their tests together.
export function testCommands(names, { nextest, extra = [] } = {}) {
  const suites = names.map((name) => {
    const suite = testSuites[name];
    if (!suite)
      throw new Error(
        `Unknown test suite "${name}". Use ${Object.keys(testSuites).join(", ")}.`,
      );
    return suite;
  });
  const packages = (suite) => suite.packages.flatMap((pkg) => ["-p", pkg]);
  if (!nextest) {
    return suites.map((suite) => [
      "test",
      ...suite.cargoArgs,
      ...configArgs(suite.config),
      ...packages(suite),
      ...(suite.profile ? ["--profile", suite.profile] : []),
      ...extra,
      ...(suite.threads.length ? ["--", ...suite.threads] : []),
    ]);
  }
  const groups = [];
  for (const suite of suites) {
    const key = JSON.stringify([
      suite.cargoArgs,
      suite.nextestArgs,
      suite.profile,
    ]);
    const group = groups.find((group) => group.key === key);
    if (group) group.suites.push(suite);
    else groups.push({ key, suites: [suite] });
  }
  return groups.map(({ suites: [first, ...rest] }) => [
    "nextest",
    "run",
    ...first.nextestArgs,
    ...first.cargoArgs,
    ...configArgs([first, ...rest].flatMap((suite) => suite.config)),
    ...[first, ...rest].flatMap(packages),
    ...(first.profile ? ["--cargo-profile", first.profile] : []),
    ...extra,
  ]);
}

// NATSU_NEXTEST=0 forces cargo test; NATSU_NEXTEST=1 requires cargo-nextest.
export function useNextest(
  env = process.env,
  probe = () =>
    spawnSync("cargo", ["nextest", "--version"], { stdio: "ignore" }).status ===
    0,
) {
  if (env.NATSU_NEXTEST === "0") return false;
  if (env.NATSU_NEXTEST === "1") {
    if (!probe())
      throw new Error(
        "NATSU_NEXTEST=1 but cargo-nextest is not installed (cargo install cargo-nextest --locked).",
      );
    return true;
  }
  return probe();
}

function track(child) {
  // Attach immediately: short-lived processes can exit before a caller awaits them.
  child.done = new Promise((resolve) => {
    child.once("error", (error) => resolve({ code: 1, error }));
    child.once("close", (code, signal) => resolve({ code, signal }));
  });
  return child;
}

export async function startDev({
  root = workspace,
  args = [],
  platform = process.platform,
  spawnProcess = spawn,
  env = process.env,
  log = (message) => console.log(`[dev] ${message}`),
  debounce = 300,
} = {}) {
  const bundle = platform === "darwin";
  const buildEnv = cargoEnv(env);
  const launch = (command, argv, options = {}) =>
    track(
      spawnProcess(command, argv, {
        cwd: root,
        env: buildEnv,
        stdio: "inherit",
        ...options,
      }),
    );
  let app;
  let command;
  let closing = false;
  let closePromise;
  let didClose;
  const closed = new Promise((resolve) => {
    didClose = resolve;
  });
  let building;
  let timer;
  let revision = 0;

  async function stopApp() {
    const previous = app;
    if (!previous) return;
    app = undefined;
    // The opt-in debug hook invokes the app's normal persistence/provider cleanup.
    previous.stdin.end("quit\n");
    const force = setTimeout(() => {
      log("App did not finish shutting down within 10s; terminating it.");
      previous.kill("SIGKILL");
    }, 10_000);
    try {
      await previous.done;
    } finally {
      clearTimeout(force);
    }
  }

  async function run(commandName, argv, capture = false) {
    command = launch(
      commandName,
      argv,
      capture ? { stdio: ["ignore", "pipe", "inherit"] } : {},
    );
    let stdout = "";
    command.stdout?.on("data", (data) => {
      stdout += data;
    });
    const result = await command.done;
    command = undefined;
    if (result.error) log(result.error.message);
    return { ...result, stdout };
  }

  async function rebuild() {
    if (closing || building) return;
    building = (async () => {
      let builtRevision;
      do {
        clearTimeout(timer);
        builtRevision = revision;
        const started = Date.now();
        log("Building… (the current app stays open)");
        const metadataResult = await run(
          "cargo",
          [
            "metadata",
            "--manifest-path",
            "crates/natsu-gpui/Cargo.toml",
            "--locked",
            "--no-deps",
            "--format-version",
            "1",
          ],
          true,
        );
        if (closing) return;
        if (metadataResult.code !== 0) {
          log("Cargo metadata failed. Fix the error, then type r to retry.");
          continue;
        }
        const metadata = JSON.parse(metadataResult.stdout);
        const pkg = metadata.packages.find((pkg) => pkg.name === "natsu-gpui");
        if (!pkg) throw new Error("The natsu-gpui package was not found.");
        const target = buildEnv.CARGO_BUILD_TARGET
          ? join(metadata.target_directory, buildEnv.CARGO_BUILD_TARGET)
          : metadata.target_directory;
        const result = await run("cargo", [
          "build",
          "--manifest-path",
          "crates/natsu-gpui/Cargo.toml",
          "--locked",
          "-p",
          pkg.name,
          "--bin",
          pkg.name,
          "--profile",
          "native-dev",
        ]);
        if (closing) return;
        if (result.code !== 0) {
          log(
            "Build failed. Keeping the current app; type r to retry after fixing the error.",
          );
          continue;
        }
        // Another restart request during compilation gets a fresh build first.
        if (builtRevision !== revision) continue;
        let executable = join(
          target,
          "native-dev",
          platform === "win32" ? "natsu-gpui.exe" : "natsu-gpui",
        );
        if (bundle) {
          const dataMode = args.reduce((mode, arg, index) => {
            if (["--cwd", "--natsu-db"].includes(args[index - 1])) return mode;
            if (arg === "--dev-data") return "dev-data";
            if (arg === "--natsu-data") return "natsu-data";
            return mode;
          }, "dev-data");
          const packaged = await run("bash", [
            "scripts/bundle-native-macos.sh",
            "native-dev",
            target,
            pkg.version,
            dataMode,
          ]);
          if (closing) return;
          if (packaged.code !== 0) {
            log("App packaging failed. Fix the error, then type r to retry.");
            continue;
          }
          executable = join(
            target,
            "native-dev",
            "Natsu Development.app",
            "Contents",
            "MacOS",
            "natsu-gpui",
          );
        }
        if (builtRevision !== revision) continue;
        await stopApp();
        if (closing) return;
        if (builtRevision !== revision) continue;
        const next = launch(executable, args, {
          env: { ...buildEnv, NATSU_DEV_RELOAD: "1" },
          stdio: ["pipe", "inherit", "inherit"],
          // Ctrl+C reaches the runner, which lets the app run its quit hooks.
          detached: platform !== "win32",
        });
        // An app that exits while a restart is being requested may close its pipe first.
        next.stdin.on("error", () => {});
        app = next;
        next.done.then((result) => {
          if (app !== next) return;
          app = undefined;
          log(
            result.error
              ? result.error.message
              : `App exited (${result.signal ?? result.code}). Type r to rebuild and relaunch.`,
          );
        });
        log(
          `Ready in ${((Date.now() - started) / 1000).toFixed(1)}s. Type r then Enter to rebuild and restart.`,
        );
      } while (!closing && builtRevision !== revision);
    })();
    try {
      await building;
    } finally {
      building = undefined;
    }
  }

  function requestBuild() {
    if (closing) return;
    revision++;
    clearTimeout(timer);
    timer = setTimeout(() => {
      log("Rebuilding and restarting…");
      void rebuild().catch(fail);
    }, debounce);
  }

  function close() {
    if (closePromise) return closePromise;
    closing = true;
    clearTimeout(timer);
    closePromise = (async () => {
      // Cargo is a child of this runner; never interrupt another terminal's build.
      command?.kill("SIGTERM");
      await stopApp();
      await building?.catch(() => {});
      didClose();
    })();
    return closePromise;
  }

  function fail(error) {
    log(error.message);
    process.exitCode = 1;
    void close();
  }

  log(
    "Type r then Enter to rebuild and restart; Ctrl+C to stop. File saves do not trigger builds.",
  );
  void rebuild().catch(fail);
  return { requestBuild, close, closed };
}

export function parseDevArgs(argv) {
  const options = { args: [] };
  for (let index = 0; index < argv.length; index++) {
    const arg = argv[index];
    if (arg === "--") {
      options.args.push(...argv.slice(index + 1));
      break;
    }
    if (["--watch", "--bundle"].includes(arg)) {
      throw new Error(
        `${arg} is not supported. Use npm run native:dev, then type r and Enter to rebuild and restart.`,
      );
    } else {
      options.args.push(arg);
      // Preserve values even when an app path happens to match a runner flag.
      if (["--cwd", "--natsu-db"].includes(arg) && index + 1 < argv.length) {
        options.args.push(argv[++index]);
      }
    }
  }
  return options;
}

async function main() {
  const dev = await startDev(parseDevArgs(process.argv.slice(2)));
  const input = createInterface({ input: process.stdin });
  void dev.closed.then(() => {
    input.close();
    process.stdin.pause();
  });
  input.on("line", (line) => {
    if (line.trim().toLowerCase() === "r") dev.requestBuild();
  });
  let stopping = false;
  const stop = async () => {
    if (stopping) return;
    stopping = true;
    input.close();
    process.stdin.pause();
    await dev.close();
  };
  process.on("SIGINT", stop);
  process.on("SIGTERM", stop);
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  main().catch((error) => {
    console.error(`[dev] ${error.message}`);
    process.exitCode = 1;
  });
}
