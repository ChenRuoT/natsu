import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it, vi } from "vitest";

vi.mock("expo-sqlite/kv-store", () => ({
  default: {
    getItemSync: () => null,
    setItemSync: () => {},
  },
}));

vi.mock("react-native", () => ({
  StyleSheet: {
    create: <T,>(styles: T) => styles,
  },
  useColorScheme: () => "dark",
}));

import {
  ACCENTS,
  type AccentName,
  paletteFor,
  type Scheme,
  THEMES,
  type ThemeName,
} from "@/ui/theme";

const SCHEMES: Scheme[] = ["dark", "light"];
const THEME_NAMES = Object.keys(THEMES) as ThemeName[];
const ACCENT_NAMES: AccentName[] = ["theme", ...(Object.keys(ACCENTS) as AccentName[])];
const SURFACES = [
  "background",
  "sheet",
  "surface",
  "surfaceRaised",
  "bubble",
  "listCard",
] as const;
const TEXT_TOKENS = ["content", "muted", "faint", "accent"] as const;

const MIN_TEXT_CONTRAST = 4.5;
const MIN_NON_TEXT_CONTRAST = 3.0;

function parseHex(hex: string): [number, number, number] {
  const match = /^#([0-9a-f]{6})$/i.exec(hex);
  if (!match) throw new Error(`Expected #rrggbb hex color, got: ${hex}`);
  const value = parseInt(match[1], 16);
  return [(value >> 16) & 255, (value >> 8) & 255, value & 255];
}

function relativeLuminance(hex: string): number {
  const [r, g, b] = parseHex(hex).map((channel) => {
    const s = channel / 255;
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrastRatio(foreground: string, background: string): number {
  const l1 = relativeLuminance(foreground);
  const l2 = relativeLuminance(background);
  const lighter = Math.max(l1, l2);
  const darker = Math.min(l1, l2);
  return (lighter + 0.05) / (darker + 0.05);
}

function blendOver(foreground: string, background: string, alpha: number): string {
  const [fr, fg, fb] = parseHex(foreground);
  const [br, bg, bb] = parseHex(background);
  const channel = (f: number, b: number) =>
    Math.round(f * alpha + b * (1 - alpha))
      .toString(16)
      .padStart(2, "0");
  return `#${channel(fr, br)}${channel(fg, bg)}${channel(fb, bb)}`;
}

function worstAlphaContrast(alpha: number): { ratio: number; context: string } {
  let worst = { ratio: Infinity, context: "" };
  for (const scheme of SCHEMES) {
    for (const theme of THEME_NAMES) {
      const palette = paletteFor(scheme, theme, "theme");
      for (const surface of SURFACES) {
        const bg = palette[surface];
        const ratio = contrastRatio(blendOver(palette.content, bg, alpha), bg);
        if (ratio < worst.ratio) {
          worst = { ratio, context: `${scheme}/${theme}/${surface} (${bg})` };
        }
      }
    }
  }
  return worst;
}

function walkSourceFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const fullPath = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walkSourceFiles(fullPath));
    } else if (/\.(ts|tsx)$/.test(entry.name)) {
      out.push(fullPath);
    }
  }
  return out;
}

type AlphaViolation = {
  file: string;
  line: number;
  kind: "color" | "fill" | "borderColor";
  alpha: number;
  minRatio: number;
  required: number;
  snippet: string;
};

const FOREGROUND_ALPHA_PATTERNS: {
  kind: "color" | "fill" | "borderColor";
  required: number;
  regex: RegExp;
  skip?: (line: string, alpha: number) => boolean;
}[] = [
  {
    kind: "color",
    required: MIN_TEXT_CONTRAST,
    // Matches `color: withAlpha(colors.content, 0.5)`, `color={withAlpha(colors.content, 0.4)}`,
    // and `color: (c) => withAlpha(c.content, 0.45)`.
    regex: /\bcolor\s*(?::|=)\s*(?:\{?\s*)?(?:\([^)]*\)\s*=>\s*)?withAlpha\(\s*\w+\.content\s*,\s*([0-9]*\.?[0-9]+)\s*\)/g,
  },
  {
    kind: "fill",
    required: MIN_TEXT_CONTRAST,
    // Matches `fill: withAlpha(...)`, `fill={withAlpha(...)}`, and `const fill = withAlpha(...)`.
    regex: /\bfill\s*(?::|=)\s*(?:\{?\s*)?withAlpha\(\s*\w+\.content\s*,\s*([0-9]*\.?[0-9]+)\s*\)/g,
    // Ignore 1px decorative chart gridlines (`<Rect ... height={1} fill={withAlpha(..., 0.07)} />`).
    skip: (line, alpha) => alpha <= 0.1 && /<Rect\b/.test(line) && /height=\{1\}/.test(line),
  },
  {
    kind: "borderColor",
    required: MIN_NON_TEXT_CONTRAST,
    // Matches `borderColor: ... withAlpha(colors.content, 0.35)` (including ternaries).
    regex: /\bborderColor\s*(?::|=)[^;\n]*?withAlpha\(\s*\w+\.content\s*,\s*([0-9]*\.?[0-9]+)\s*\)/g,
    // Subtle hairline container strokes (alpha <= 0.2, matching `colors.stroke`) are non-control dividers.
    skip: (_line, alpha) => alpha <= 0.2,
  },
];

function findLowContrastAlphaUsages(file: string, content: string): AlphaViolation[] {
  const violations: AlphaViolation[] = [];
  const lines = content.replace(/\r\n/g, "\n").split("\n");
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (!line.includes("withAlpha(") || !line.includes(".content")) continue;
    for (const rule of FOREGROUND_ALPHA_PATTERNS) {
      rule.regex.lastIndex = 0;
      let match: RegExpExecArray | null;
      while ((match = rule.regex.exec(line)) !== null) {
        const alpha = Number(match[1]);
        if (!Number.isFinite(alpha)) continue;
        if (rule.skip?.(line, alpha)) continue;
        const { ratio } = worstAlphaContrast(alpha);
        if (ratio < rule.required) {
          violations.push({
            file,
            line: i + 1,
            kind: rule.kind,
            alpha,
            minRatio: Number(ratio.toFixed(2)),
            required: rule.required,
            snippet: line.trim(),
          });
        }
      }
    }
  }
  return violations;
}

describe("theme palette WCAG 2.2 AA contrast", () => {
  it("meets >= 4.5:1 for content, muted, faint, and accent on every surface across all themes, accents, and schemes", () => {
    const failures: string[] = [];

    for (const scheme of SCHEMES) {
      for (const theme of THEME_NAMES) {
        for (const accent of ACCENT_NAMES) {
          const palette = paletteFor(scheme, theme, accent);
          for (const surface of SURFACES) {
            const bg = palette[surface];
            for (const token of TEXT_TOKENS) {
              const fg = palette[token];
              const ratio = contrastRatio(fg, bg);
              if (ratio < MIN_TEXT_CONTRAST) {
                failures.push(
                  `${scheme}/${theme}/${accent}: ${token} (${fg}) on ${surface} (${bg}) = ${ratio.toFixed(2)}:1 < ${MIN_TEXT_CONTRAST}:1`,
                );
              }
            }
          }
        }
      }
    }

    expect(failures).toEqual([]);
  });

  it("meets >= 4.5:1 for inverse text on every theme and preset accent in both schemes", () => {
    const failures: string[] = [];

    for (const scheme of SCHEMES) {
      for (const theme of THEME_NAMES) {
        for (const accent of ACCENT_NAMES) {
          const palette = paletteFor(scheme, theme, accent);
          const ratio = contrastRatio(palette.inverse, palette.accent);
          if (ratio < MIN_TEXT_CONTRAST) {
            failures.push(
              `${scheme}/${theme}/${accent}: inverse (${palette.inverse}) on accent (${palette.accent}) = ${ratio.toFixed(2)}:1 < ${MIN_TEXT_CONTRAST}:1`,
            );
          }
        }
      }
    }

    expect(failures).toEqual([]);
  });
});

describe("foreground withAlpha(colors.content, ...) static guard", () => {
  it("has zero low-contrast foreground color, fill, or borderColor alpha usages in mobile/src", () => {
    const srcRoot = path.resolve(__dirname, "..", "src");
    const files = walkSourceFiles(srcRoot);
    const violations: AlphaViolation[] = [];

    for (const file of files) {
      const rel = path.relative(srcRoot, file).replace(/\\/g, "/");
      const source = readFileSync(file, "utf8");
      violations.push(...findLowContrastAlphaUsages(rel, source));
    }

    expect(violations).toEqual([]);
  });

  it("flags low-contrast foreground alpha usages while allowing backgrounds and compliant alphas", () => {
    const sample = [
      `const badText = { color: withAlpha(colors.content, 0.45) };`,
      `const badIcon = <Icon color={withAlpha(colors.content, 0.4)} />;`,
      `const badFill = { fill: withAlpha(colors.content, 0.45) };`,
      `const badBorder = { borderColor: withAlpha(colors.content, 0.35) };`,
      `const okBg = { backgroundColor: withAlpha(colors.content, 0.07) };`,
      `const okText = { color: withAlpha(colors.content, 0.8) };`,
      `const okHairline = { borderColor: withAlpha(colors.content, 0.1) };`,
    ].join("\n");

    const found = findLowContrastAlphaUsages("Sample.tsx", sample);
    expect(found.map((v) => ({ line: v.line, kind: v.kind, alpha: v.alpha }))).toEqual([
      { line: 1, kind: "color", alpha: 0.45 },
      { line: 2, kind: "color", alpha: 0.4 },
      { line: 3, kind: "fill", alpha: 0.45 },
      { line: 4, kind: "borderColor", alpha: 0.35 },
    ]);
  });
});
