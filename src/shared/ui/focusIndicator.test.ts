import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, it } from "vitest";

// WCAG 2.2 SC 2.4.7 (Focus Visible) / Failure F78: stripping focus outlines
// without a visible :focus-visible replacement leaves keyboard users unable to
// track focus. The global @layer base :focus-visible rule in src/styles/index.css
// provides the default indicator; components should not add bare outline-none,
// focus:outline-none, outline-0, or CSS `outline: none` / `outline: 0` unless
// they provide a `focus-visible:` replacement or an explicit
// `focus-visible-allow:` justification comment (e.g. programmatic tabIndex=-1
// targets or inputs whose parent container draws a focus-within indicator).
const SRC_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

const OUTLINE_STRIP_TSX = /\b(?:focus-visible:|focus:)?outline-(?:none|0)\b/;
const OUTLINE_STRIP_CSS = /\boutline\s*:\s*(?:none|0)\b/i;
const FOCUS_VISIBLE_REPLACEMENT =
  /\bfocus-visible:(?!outline-(?:none|0)\b)[a-z0-9-[\]]/i;
const ALLOW_ANNOTATION = /\bfocus-visible-allow:/;

function collectSourceFiles(dir: string, out: string[] = []): string[] {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const fullPath = join(dir, entry.name);
    if (entry.isDirectory()) {
      collectSourceFiles(fullPath, out);
    } else if (
      /\.(?:ts|tsx|css)$/.test(entry.name) &&
      !/\.test\.(?:ts|tsx)$/.test(entry.name)
    ) {
      out.push(fullPath);
    }
  }
  return out;
}

function isCommentOnlyLine(line: string): boolean {
  const trimmed = line.trim();
  return (
    trimmed.startsWith("//") ||
    trimmed.startsWith("/*") ||
    trimmed.startsWith("*") ||
    trimmed.startsWith("*/")
  );
}

function findBareOutlineViolations(filePath: string, content: string): string[] {
  const isCss = filePath.endsWith(".css");
  const pattern = isCss ? OUTLINE_STRIP_CSS : OUTLINE_STRIP_TSX;
  const lines = content.split(/\r?\n/);
  const offenders: string[] = [];

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (isCommentOnlyLine(line)) continue;
    if (!pattern.test(line)) continue;

    const prevLine = i > 0 ? lines[i - 1] : "";
    if (ALLOW_ANNOTATION.test(line) || ALLOW_ANNOTATION.test(prevLine)) {
      continue;
    }

    if (!isCss && FOCUS_VISIBLE_REPLACEMENT.test(line)) {
      continue;
    }

    offenders.push(`${filePath}:${i + 1}: ${line.trim()}`);
  }

  return offenders;
}

it("blocks bare outline-none, focus:outline-none, outline-0, and outline: none without focus-visible replacement", () => {
  const files = collectSourceFiles(SRC_ROOT);
  const offenders: string[] = [];

  for (const file of files) {
    const rel = relative(SRC_ROOT, file).replace(/\\/g, "/");
    const content = readFileSync(file, "utf8");
    offenders.push(...findBareOutlineViolations(rel, content));
  }

  expect(files.length).toBeGreaterThan(100);
  expect(files.some((f) => f.endsWith(".css"))).toBe(true);
  expect(offenders).toEqual([]);
});

it("flags synthetic bare outline removals while allowing focus-visible replacements and allowlist comments", () => {
  expect(
    findBareOutlineViolations(
      "Example.tsx",
      `<button className="rounded outline-none hover:bg-content/10" />`,
    ),
  ).toHaveLength(1);
  expect(
    findBareOutlineViolations(
      "Example.tsx",
      `<input className="focus:outline-none" />\n<input className="outline-0" />`,
    ),
  ).toHaveLength(2);
  expect(
    findBareOutlineViolations("Example.css", `.slider { outline: none; }`),
  ).toHaveLength(1);
  expect(
    findBareOutlineViolations(
      "Example.tsx",
      `<button className="focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent" />`,
    ),
  ).toEqual([]);
  expect(
    findBareOutlineViolations(
      "Example.css",
      `/* focus-visible-allow: programmatic target */\noutline: none;`,
    ),
  ).toEqual([]);
});

it("defines the global @layer base :focus-visible baseline and slider focus ring in index.css", () => {
  const indexCss = readFileSync(join(SRC_ROOT, "styles/index.css"), "utf8");
  expect(indexCss).toMatch(/@layer base\s*\{[\s\S]*:focus-visible\s*\{/);
  expect(indexCss).toMatch(/\.sidebar-opacity-slider:focus-visible\s*\{/);
  expect(indexCss).toMatch(
    /\.sidebar-opacity-slider:focus-visible::-webkit-slider-thumb\s*\{/,
  );
});
