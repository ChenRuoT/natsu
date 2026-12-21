import { build } from "esbuild";
import { copyFile } from "node:fs/promises";

await build({
  entryPoints: ["host/cli.ts"],
  outfile: "build/host/natsu-host.mjs",
  bundle: true,
  platform: "node",
  format: "esm",
  target: "node24",
  loader: { ".ps1": "text" },
  define: {
    "import.meta.hot": "undefined",
    // A release names the host after the desktop it ships with (native-v*
    // tags differ from package.json); unset, the bundle uses package.json's.
    "process.env.NATSU_HOST_VERSION": JSON.stringify(process.env.NATSU_HOST_VERSION ?? ""),
  },
  sourcemap: true,
});
await copyFile("host/provider-guard.mjs", "build/host/provider-guard.mjs");
