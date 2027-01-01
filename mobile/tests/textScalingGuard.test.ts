import { createRequire } from "node:module";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it, vi } from "vitest";

vi.mock("@/ui/theme", () => ({
  radii: { pill: 999, card: 22, row: 12 },
}));

const mobileRoot = path.resolve(__dirname, "..");
const require = createRequire(path.join(mobileRoot, "package.json"));
const { Linter } = require("eslint");
const eslintConfig = require("./eslint.config.js") as {
  languageOptions?: { parser?: unknown };
}[];
const tsParser = eslintConfig.find((entry) => entry.languageOptions?.parser)?.languageOptions?.parser;
const noFixedHeightTextContainer = require("./eslint-rules/no-fixed-height-text-container.js");

function lintSnippet(code: string) {
  const linter = new Linter({ configType: "flat" });
  return linter.verify(code, [
    {
      files: ["**/*.tsx"],
      languageOptions: {
        parser: tsParser,
        parserOptions: {
          ecmaVersion: "latest",
          sourceType: "module",
          ecmaFeatures: { jsx: true },
        },
      },
      plugins: {
        "natsu-a11y": {
          rules: {
            "no-fixed-height-text-container": noFixedHeightTextContainer,
          },
        },
      },
      rules: {
        "natsu-a11y/no-fixed-height-text-container": "error",
      },
    },
  ], { filename: "Sample.tsx" });
}

function collectSourceFiles(dir: string): string[] {
  const results: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...collectSourceFiles(full));
    } else if (entry.name.endsWith(".ts") || entry.name.endsWith(".tsx")) {
      results.push(full);
    }
  }
  return results;
}

describe("shared pill primitives", () => {
  it("builds minHeight capsule styles reusing radii.pill (999)", async () => {
    const { PILL_RADIUS, pillLayout, pillStyles } = await import("@/ui/pills");

    expect(PILL_RADIUS).toBe(999);
    expect(pillLayout(52, 12)).toEqual({
      minHeight: 52,
      paddingVertical: 12,
      justifyContent: "center",
      borderRadius: 999,
    });
    for (const preset of Object.values(pillStyles)) {
      expect(preset.minHeight).toBeGreaterThanOrEqual(20);
      expect(preset.paddingVertical).toBeGreaterThan(0);
      expect(preset.justifyContent).toBe("center");
      expect(preset.borderRadius).toBe(999);
      expect("height" in preset).toBe(false);
    }
  });
});

describe("natsu-a11y/no-fixed-height-text-container static guard", () => {
  it("flags fixed height on text containers and TextInput without minHeight", () => {
    const pressableViolations = lintSnippet(`
      import { Pressable, Text } from "react-native";
      export function Action() {
        const styles = useStyles();
        return <Pressable style={styles.button}><Text>Allow</Text></Pressable>;
      }
      const useStyles = themedStyles(() => ({
        button: { height: 34, borderRadius: 17, justifyContent: "center" },
      }));
    `);
    expect(pressableViolations).toHaveLength(1);
    expect(pressableViolations[0].ruleId).toBe("natsu-a11y/no-fixed-height-text-container");

    const inputViolations = lintSnippet(`
      import { TextInput } from "react-native";
      export function Field() {
        const styles = useStyles();
        return <TextInput style={styles.input} />;
      }
      const useStyles = themedStyles(() => ({
        input: { height: 56, fontSize: 20 },
      }));
    `);
    expect(inputViolations).toHaveLength(1);

    const liquidViolations = lintSnippet(`
      import { Text } from "react-native";
      export function Status() {
        const styles = useStyles();
        return <LiquidView innerStyle={styles.pill}><Text>Offline</Text></LiquidView>;
      }
      const useStyles = themedStyles(() => ({
        pill: { height: 22, paddingHorizontal: 10 },
      }));
    `);
    expect(liquidViolations).toHaveLength(1);
  });

  it("allows minHeight, pill primitives, icon-only boxes, dividers, and explicit exemptions", () => {
    const allowed = lintSnippet(`
      import { Pressable, StyleSheet, Text, TextInput, View } from "react-native";
      export function Valid() {
        const styles = useStyles();
        return (
          <View>
            <View style={styles.divider} />
            <View style={styles.handle} />
            <Pressable style={styles.iconBtn}><Icon name="close" /></Pressable>
            <Pressable style={styles.pillBtn}><Text>Save</Text></Pressable>
            <Pressable style={styles.minHeightBtn}><Text>Continue</Text></Pressable>
            <TextInput style={styles.input} />
            <View style={styles.exempt}><Text>Decorative</Text></View>
          </View>
        );
      }
      const useStyles = themedStyles(() => ({
        divider: { height: StyleSheet.hairlineWidth },
        handle: { width: 40, height: 4 },
        iconBtn: { width: 44, height: 44 },
        pillBtn: { ...pillStyles.primary, paddingHorizontal: 20 },
        minHeightBtn: { minHeight: 34, paddingVertical: 7 },
        input: { minHeight: 56, paddingVertical: 12, fontSize: 20 },
        exempt: {
          // allow-fixed-height: decorative matrix
          height: 24,
        },
      }));
    `);
    expect(allowed).toEqual([]);
  });

  it("reports zero fixed-height text container violations across mobile/src", () => {
    const files = collectSourceFiles(path.join(mobileRoot, "src"));
    const linter = new Linter({ configType: "flat" });
    const config = [
      {
        files: ["**/*.{ts,tsx}"],
        languageOptions: {
          parser: tsParser,
          parserOptions: {
            ecmaVersion: "latest",
            sourceType: "module",
            ecmaFeatures: { jsx: true },
          },
        },
        plugins: {
          "natsu-a11y": {
            rules: {
              "no-fixed-height-text-container": noFixedHeightTextContainer,
            },
          },
        },
        rules: {
          "natsu-a11y/no-fixed-height-text-container": "error",
        },
      },
    ];

    const violations: string[] = [];
    for (const file of files) {
      const code = readFileSync(file, "utf8");
      const messages = linter.verify(code, config, {
        filename: file,
        allowInlineConfig: false,
      });
      for (const msg of messages) {
        violations.push(`${path.relative(mobileRoot, file)}:${msg.line} ${msg.message}`);
      }
    }
    expect(violations).toEqual([]);
  });
});
