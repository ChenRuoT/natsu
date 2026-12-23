import fs from "node:fs";
import path from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";

const PROHIBITED_NAMING_ATTRS = new Set(["aria-label", "aria-labelledby"]);
const GENERIC_ROLES = new Set(["", "generic", "none", "presentation"]);
const COMBOBOX_ATTRS = new Set([
  "aria-autocomplete",
  "aria-activedescendant",
  "aria-expanded",
  "aria-controls",
  "aria-haspopup",
]);

type AriaViolation = {
  file: string;
  line: number;
  tag: string;
  rule: "aria-prohibited-attr" | "aria-allowed-attr";
  detail: string;
};

function unwrapExpression(expr: ts.Expression): ts.Expression {
  let current = expr;
  while (ts.isParenthesizedExpression(current)) {
    current = current.expression;
  }
  return current;
}

function getStaticRoleValue(
  attr: ts.JsxAttribute | undefined,
): { present: boolean; staticValue?: string; explicitlyUndefined?: boolean } {
  if (!attr) return { present: false };
  if (!attr.initializer) return { present: true, staticValue: "" };
  if (ts.isStringLiteral(attr.initializer)) {
    return { present: true, staticValue: attr.initializer.text.trim() };
  }
  if (ts.isJsxExpression(attr.initializer) && attr.initializer.expression) {
    const expr = unwrapExpression(attr.initializer.expression);
    if (ts.isStringLiteral(expr) || ts.isNoSubstitutionTemplateLiteral(expr)) {
      return { present: true, staticValue: expr.text.trim() };
    }
    if (
      (ts.isIdentifier(expr) && expr.text === "undefined") ||
      expr.kind === ts.SyntaxKind.NullKeyword
    ) {
      return { present: true, explicitlyUndefined: true };
    }
  }
  return { present: true };
}

function isExplicitlyNullish(attr: ts.JsxAttribute): boolean {
  if (!attr.initializer || !ts.isJsxExpression(attr.initializer)) return false;
  const expr = attr.initializer.expression
    ? unwrapExpression(attr.initializer.expression)
    : undefined;
  if (!expr) return true;
  return (
    (ts.isIdentifier(expr) && expr.text === "undefined") ||
    expr.kind === ts.SyntaxKind.NullKeyword
  );
}

/**
 * Scans a TSX source string for WCAG 4.1.2 / ARIA attribute violations:
 * 1. `aria-label` or `aria-labelledby` on generic `<div>` / `<span>` without a semantic `role`.
 * 2. Combobox ARIA attributes on `<textarea>` / `<input>` without `role="combobox"`.
 */
export function findAriaAttributeViolations(
  code: string,
  file: string,
): AriaViolation[] {
  const sf = ts.createSourceFile(
    file,
    code,
    ts.ScriptTarget.Latest,
    true,
    ts.ScriptKind.TSX,
  );
  const violations: AriaViolation[] = [];

  const visit = (node: ts.Node) => {
    if (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) {
      const tag = node.tagName.getText(sf);
      if (
        tag === "div" ||
        tag === "span" ||
        tag === "textarea" ||
        tag === "input"
      ) {
        const attrs = new Map<string, ts.JsxAttribute>();
        for (const prop of node.attributes.properties) {
          if (ts.isJsxAttribute(prop)) {
            attrs.set(prop.name.getText(sf), prop);
          }
        }
        const line =
          sf.getLineAndCharacterOfPosition(node.getStart(sf)).line + 1;

        if (tag === "div" || tag === "span") {
          const namingAttrs = [...PROHIBITED_NAMING_ATTRS].filter((name) => {
            const attr = attrs.get(name);
            return attr && !isExplicitlyNullish(attr);
          });
          if (namingAttrs.length > 0) {
            const role = getStaticRoleValue(attrs.get("role"));
            const invalidRole =
              !role.present ||
              role.explicitlyUndefined ||
              (role.staticValue !== undefined &&
                GENERIC_ROLES.has(role.staticValue));
            if (invalidRole) {
              violations.push({
                file,
                line,
                tag,
                rule: "aria-prohibited-attr",
                detail: `<${tag}> uses ${namingAttrs.join(", ")} without a semantic role`,
              });
            }
          }
        }

        if (tag === "textarea" || tag === "input") {
          const comboboxAttrs = [...COMBOBOX_ATTRS].filter((name) => {
            const attr = attrs.get(name);
            return attr && !isExplicitlyNullish(attr);
          });
          if (comboboxAttrs.length > 0) {
            const role = getStaticRoleValue(attrs.get("role"));
            if (role.staticValue !== "combobox") {
              violations.push({
                file,
                line,
                tag,
                rule: "aria-allowed-attr",
                detail: `<${tag}> uses ${comboboxAttrs.join(", ")} without role="combobox"`,
              });
            }
          }
        }
      }
    }
    ts.forEachChild(node, visit);
  };

  visit(sf);
  return violations;
}

function collectTsxFiles(dir: string): string[] {
  const results: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const fullPath = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...collectTsxFiles(fullPath));
    } else if (entry.name.endsWith(".tsx")) {
      results.push(fullPath);
    }
  }
  return results;
}

describe("ARIA attribute guard", () => {
  it("flags roleless div and span elements with aria-label or aria-labelledby", () => {
    const fixture = `
      export function Bad() {
        return (
          <>
            <div aria-label="Agent list" />
            <span aria-labelledby="heading-id" />
            <div role="presentation" aria-label="Hidden" />
            <span role={undefined} aria-label="Status" />
          </>
        );
      }
    `;
    const violations = findAriaAttributeViolations(fixture, "fixture.tsx");
    expect(violations).toHaveLength(4);
    expect(violations.every((v) => v.rule === "aria-prohibited-attr")).toBe(
      true,
    );
  });

  it("flags textarea and input elements using combobox attributes without role='combobox'", () => {
    const fixture = `
      export function BadInputs() {
        return (
          <>
            <textarea aria-autocomplete="list" aria-expanded={false} />
            <input aria-haspopup="listbox" aria-controls="menu" />
            <input role="textbox" aria-activedescendant="opt-1" />
          </>
        );
      }
    `;
    const violations = findAriaAttributeViolations(fixture, "fixture.tsx");
    expect(violations).toHaveLength(3);
    expect(violations.every((v) => v.rule === "aria-allowed-attr")).toBe(true);
  });

  it("allows valid semantic roles, sr-only patterns, and comboboxes", () => {
    const fixture = `
      export function Good({ open }: { open: boolean }) {
        return (
          <nav aria-label="Settings">
            <div role="list" aria-label="Agents">
              <div role="listitem">
                <span role="img" aria-label="Completed" />
                <span>
                  <span aria-hidden="true">3</span>
                  <span className="sr-only">3 open tabs</span>
                </span>
              </div>
            </div>
            <div
              role={open ? "region" : undefined}
              aria-label={open ? "Preview" : undefined}
            />
            <textarea
              role="combobox"
              aria-autocomplete="list"
              aria-expanded={open}
              aria-controls={open ? "popup" : undefined}
              aria-activedescendant={open ? "opt-0" : undefined}
            />
            <input
              role="combobox"
              aria-haspopup="listbox"
              aria-expanded={open}
            />
          </nav>
        );
      }
    `;
    expect(findAriaAttributeViolations(fixture, "fixture.tsx")).toEqual([]);
  });

  it("passes with zero violations across all src/**/*.tsx files", () => {
    const srcRoot = path.resolve(process.cwd(), "src");
    const files = collectTsxFiles(srcRoot);
    expect(files.length).toBeGreaterThan(0);

    const violations: AriaViolation[] = [];
    for (const file of files) {
      const relative = path.relative(process.cwd(), file).replace(/\\/g, "/");
      const code = fs.readFileSync(file, "utf8");
      violations.push(...findAriaAttributeViolations(code, relative));
    }

    expect(
      violations,
      violations
        .map((v) => `${v.file}:${v.line} [${v.rule}] ${v.detail}`)
        .join("\n"),
    ).toEqual([]);
  });
});
