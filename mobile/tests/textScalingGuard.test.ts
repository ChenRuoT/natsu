import { createRequire } from "node:module";
import path from "node:path";
import { describe, expect, it } from "vitest";

const mobileRoot = path.resolve(__dirname, "..");
const require = createRequire(path.join(mobileRoot, "package.json"));
const { Linter } = require("eslint");
const { blocksCommit } = require("./lint.cjs");
const eslintConfig = [
  ...require("./eslint.config.js"),
  // Vitest runs from the repository root. Resolve React from the mobile app.
  { settings: { react: { version: require("react/package.json").version } } },
];

function lintSnippet(code: string) {
  const linter = new Linter({ cwd: mobileRoot });
  return linter.verify(code, eslintConfig, { filename: path.join(mobileRoot, "src/Sample.tsx") })
    .filter((message: { ruleId: string | null; fatal?: boolean }) =>
      message.fatal || message.ruleId === "natsu-a11y/no-fixed-height-text-container");
}

describe("natsu-a11y/no-fixed-height-text-container static guard", () => {
  it("keeps every other warning and all errors blocking", () => {
    expect(blocksCommit({ severity: 1, ruleId: "@typescript-eslint/no-unused-vars" })).toBe(true);
    expect(blocksCommit({ severity: 1, ruleId: null })).toBe(true);
    expect(blocksCommit({ severity: 2, ruleId: "natsu-a11y/no-fixed-height-text-container" })).toBe(true);
  });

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
    expect(blocksCommit(pressableViolations[0])).toBe(false);
    expect(pressableViolations[0].severity).toBe(1);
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

  it("allows minHeight, icon-only boxes, dividers, and explicit exemptions", () => {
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
        pillBtn: { minHeight: 50, paddingHorizontal: 20 },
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
});
