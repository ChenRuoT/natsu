/** A small project with a spec that has real edge cases to get wrong. */
export const FIXTURE: Record<string, string> = {
  "package.json": JSON.stringify(
    { name: "durations", private: true, type: "module", scripts: { test: "node --test" } },
    null,
    2,
  ),
  "SPEC.md": `# Durations

Two functions share one canonical format. Implement them exactly as specified.

## parseDuration(input: string): number

Returns an integer number of milliseconds.

- Units: \`d\` (86 400 000 ms), \`h\`, \`m\` (minute), \`s\`, \`ms\`. Units are case-insensitive.
- A component is a non-negative decimal number followed directly by a unit: \`90s\`, \`1.5h\`.
- Components may be separated by whitespace or written together: \`1h30m\` and \`1h 30m\` are equal.
- Leading and trailing whitespace is ignored.
- Units must appear in strictly descending order, each at most once. \`30m 1h\` and \`1h 1h\` are invalid.
- A single leading \`-\` negates the whole duration: \`-1h 30m\` is -5 400 000.
- Fractional results are rounded to the nearest millisecond, halves away from zero.
- Invalid input (empty, a bare number, an unknown unit, misordered or repeated units, any other text) throws a \`RangeError\` whose message starts with \`Invalid duration\`.

## formatDuration(ms: number): string

- \`ms\` must be a finite integer; otherwise throw a \`RangeError\` whose message starts with \`Invalid milliseconds\`.
- \`0\` formats as \`0ms\`.
- Otherwise list the non-zero components from \`d\` down to \`ms\`, separated by single spaces: \`5400000\` is \`1h 30m\`, \`90061001\` is \`1d 1h 1m 1s 1ms\`.
- Negative values get one leading \`-\`: \`-5400000\` is \`-1h 30m\`.

## Contract

For every integer \`x\`, \`parseDuration(formatDuration(x)) === x\`.
`,
  "src/duration.js": `// Owned by the parser member.\nexport function parseDuration(input) {\n  throw new Error("not implemented");\n}\n`,
  "src/format.js": `// Owned by the formatter member.\nexport function formatDuration(ms) {\n  throw new Error("not implemented");\n}\n`,
  "test/smoke.test.js": `import test from "node:test";\nimport assert from "node:assert/strict";\nimport { parseDuration } from "../src/duration.js";\nimport { formatDuration } from "../src/format.js";\n\ntest("smoke", () => {\n  assert.equal(parseDuration("1h 30m"), 5400000);\n  assert.equal(formatDuration(5400000), "1h 30m");\n});\n`,
  ".gitignore": "node_modules\n",
};

/** Hidden acceptance checks the members never see. */
export const HIDDEN_CHECKS = `import { parseDuration } from "./src/duration.js";
import { formatDuration } from "./src/format.js";
const results = [];
const check = (name, fn) => { try { fn(); results.push([name, true]); } catch (e) { results.push([name, false, String(e && e.message || e)]); } };
const eq = (a, b) => { if (a !== b) throw new Error(JSON.stringify(a) + " !== " + JSON.stringify(b)); };
const bad = (fn, prefix) => { try { fn(); } catch (e) { if (e instanceof RangeError && e.message.startsWith(prefix)) return; throw new Error("wrong error: " + e); } throw new Error("did not throw"); };
check("compact", () => eq(parseDuration("1h30m"), 5400000));
check("case", () => eq(parseDuration("2D 3H"), 183600000));
check("decimal", () => eq(parseDuration("1.5h"), 5400000));
check("ms unit", () => eq(parseDuration("5m5ms"), 300005));
check("rounding", () => eq(parseDuration("0.0005s"), 1));
check("negative rounding", () => eq(parseDuration("-0.0005s"), -1));
check("negative whole", () => eq(parseDuration("-1h 30m"), -5400000));
check("trim", () => eq(parseDuration("  45s "), 45000));
check("order", () => bad(() => parseDuration("30m 1h"), "Invalid duration"));
check("repeat", () => bad(() => parseDuration("1h 1h"), "Invalid duration"));
check("bare", () => bad(() => parseDuration("90"), "Invalid duration"));
check("empty", () => bad(() => parseDuration("   "), "Invalid duration"));
check("unknown", () => bad(() => parseDuration("3w"), "Invalid duration"));
check("double minus", () => bad(() => parseDuration("--1h"), "Invalid duration"));
check("inner minus", () => bad(() => parseDuration("1h -30m"), "Invalid duration"));
check("zero", () => eq(formatDuration(0), "0ms"));
check("all units", () => eq(formatDuration(90061001), "1d 1h 1m 1s 1ms"));
check("negative format", () => eq(formatDuration(-5400000), "-1h 30m"));
check("non-integer", () => bad(() => formatDuration(1.5), "Invalid milliseconds"));
check("nan", () => bad(() => formatDuration(NaN), "Invalid milliseconds"));
check("round trip", () => { for (const x of [0, 1, 999, 1000, 59999, 3600000, 86400001, -1, -90061001, 123456789012]) eq(parseDuration(formatDuration(x)), x); });
console.log(JSON.stringify(results));
`;
