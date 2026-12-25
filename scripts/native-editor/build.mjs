import { readdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import vm from "node:vm";
import { build } from "esbuild";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "../..");
const asset = path.join(root, "crates/natsu-gpui/assets/native-editor.js");
const options = {
  absWorkingDir: here,
  entryPoints: ["index.ts"],
  outfile: asset,
  bundle: true,
  format: "iife",
  platform: "neutral",
  target: "es2020",
  minify: true,
};
await build(options);
await build({
  ...options,
  entryPoints: ["format.ts"],
  outfile: asset.replace("native-editor.js", "native-format.js"),
});
// No DOM, Node or external services are available in the native interpreter.
const sandbox = vm.createContext({});
vm.runInContext(await readFile(asset, "utf8"), sandbox);
const sample = JSON.parse(
  await sandbox.natsuAnalyze("test.json", '{"bad": }', "{}"),
);
if (!sample.diagnostics.length || !sample.changes.length)
  throw new Error("Native analysis smoke check failed");
const largeSource = Array.from(
  { length: 1_800 },
  (_, i) => `export function Panel${i}({ label }: { label: string }) {
  const [count, setCount] = useState<number>(${i});
  // Zähler 漢字 🙂
  return <button className="panel-${i}" onClick={() => setCount(count + 1)}>{label} · {count} 🙂</button>;
}
`,
).join("");
const largeAnalysis = JSON.parse(
  await sandbox.natsuAnalyze(
    "App.tsx",
    largeSource,
    `${largeSource}\nexport const previousHighlightTail = "tail";\n`,
  ),
);
if (!largeAnalysis.tokens.some((token) => token.to > largeSource.length - 1024))
  throw new Error("Large-file highlighting stops before the end of the file");
if (
  !largeAnalysis.changes.some(
    (change) =>
      change.original.includes("previousHighlightTail") &&
      change.tokens.some((token) => token.kind === "var(--syntax-string)"),
  )
)
  throw new Error(
    "Large-file baseline highlighting stops before its final change",
  );
const completion = JSON.parse(
  await sandbox.natsuComplete("test.js", "cons", 4, true),
);
if (!completion.some((option) => option.label === "const"))
  throw new Error("Completion smoke check failed");
const search = JSON.parse(
  sandbox.natsuSearch("hello HELLO", "(hello)", "$1!", false, false, true),
);
if (search.matches.length !== 2 || search.matches[0].insert !== "hello!")
  throw new Error("Search smoke check failed");
const formatter = vm.createContext({});
vm.runInContext(
  await readFile(asset.replace("native-editor.js", "native-format.js"), "utf8"),
  formatter,
);
if (
  JSON.parse(await formatter.natsuFormat("a.json", '{"a":1}', 0)).formatted !==
  '{ "a": 1 }\n'
)
  throw new Error("Format smoke check failed");
const notices = [
  await readFile(
    path.join(here, "node_modules/prettier/THIRD-PARTY-NOTICES.md"),
    "utf8",
  ),
];
for (const scope of ["@codemirror", "@lezer", "@replit"]) {
  for (const name of (
    await readdir(path.join(here, "node_modules", scope))
  ).sort()) {
    const folder = path.join(here, "node_modules", scope, name);
    const pkg = JSON.parse(
      await readFile(path.join(folder, "package.json"), "utf8"),
    );
    notices.push(
      `${pkg.name} ${pkg.version}\n${await readFile(path.join(folder, "LICENSE"), "utf8")}`,
    );
  }
}
for (const name of ["crelt", "style-mod", "w3c-keyname", "prettier"]) {
  const folder = path.join(here, "node_modules", name);
  const pkg = JSON.parse(
    await readFile(path.join(folder, "package.json"), "utf8"),
  );
  notices.push(
    `${pkg.name} ${pkg.version}\n${await readFile(path.join(folder, "LICENSE"), "utf8")}`,
  );
}
await writeFile(asset.replace(/\.js$/, ".LICENSE.txt"), notices.join("\n\n"));
console.log(
  `Built ${path.relative(root, asset)} (${(await readFile(asset)).length} bytes)`,
);
