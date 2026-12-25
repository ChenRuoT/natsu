// Bundle the arcade games and composer runner for GPUI's bounded interpreter.

import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const root = fileURLToPath(new URL("../..", import.meta.url));
await build({
  absWorkingDir: root,
  entryPoints: ["scripts/native-settings/arcade/index.js"],
  bundle: true,
  format: "iife",
  globalName: "NativeArcade",
  platform: "neutral",
  target: "es2020",
  minify: true,
  outfile: "crates/natsu-gpui/assets/settings-arcade.js",
});
