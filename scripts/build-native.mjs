import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { cargoEnv, testCommands, useNextest } from "./dev-native.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));
const env = cargoEnv(process.env);

function run(command, args, capture = false) {
  const result = spawnSync(command, args, {
    cwd: root,
    env,
    encoding: "utf8",
    stdio: capture ? ["ignore", "pipe", "inherit"] : "inherit",
  });
  if (result.error) {
    console.error(result.error.message);
    process.exit(1);
  }
  if (result.status !== 0) process.exit(result.status ?? 1);
  return result.stdout;
}

// `node scripts/build-native.mjs test SUITE... [-- FILTER...]` runs the Rust
// tests with cargo-nextest when it is installed and cargo test otherwise.
if (process.argv[2] === "test") {
  const rest = process.argv.slice(3);
  const split = rest.indexOf("--");
  const names = split < 0 ? rest : rest.slice(0, split);
  const extra = split < 0 ? [] : rest.slice(split + 1);
  let nextest;
  let commands;
  try {
    if (!names.length)
      throw new Error("Name at least one test suite: links, core, gpui.");
    nextest = useNextest(env);
    commands = testCommands(names, { nextest, extra });
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
  if (!nextest)
    console.log(
      "[test] Using cargo test; install cargo-nextest (cargo install cargo-nextest --locked) to run tests in parallel.",
    );
  for (const args of commands) run("cargo", args);
  process.exit(0);
}

const metadata = JSON.parse(
  run(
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
  ),
);
const app = metadata.packages.find((pkg) => pkg.name === "natsu-gpui");
if (!app) throw new Error("The natsu-gpui package was not found.");

run("cargo", [
  "build",
  "--manifest-path",
  "crates/natsu-gpui/Cargo.toml",
  "--locked",
  "-p",
  app.name,
  "--release",
]);
const target = process.env.CARGO_BUILD_TARGET
  ? join(metadata.target_directory, process.env.CARGO_BUILD_TARGET)
  : metadata.target_directory;
if (process.platform === "darwin") {
  run("bash", [
    "scripts/bundle-native-macos.sh",
    "release",
    target,
    app.version,
    "natsu-data",
  ]);
} else {
  const executable =
    process.platform === "win32" ? "natsu-gpui.exe" : "natsu-gpui";
  console.log(`Executable: ${join(target, "release", executable)}`);
}
