/**
 * ESLint rule: `natsu-a11y/no-fixed-height-text-container`
 *
 * Prevents WCAG 2.2 SC 1.4.4 / F69 / F80 regressions by disallowing fixed
 * `height` (without `minHeight`) on React Native `TextInput`s, `Text`s, and
 * containers that wrap text elements.
 *
 * Pure icon containers, hairline dividers, small decorative handles (<= 8pt),
 * and lines/blocks annotated with `allow-fixed-height` are permitted.
 */

const TEXT_ELEMENTS = new Set(["Text", "TextInput", "Ticker"]);
const CONTAINER_ELEMENTS = new Set([
  "View",
  "Pressable",
  "LiquidView",
  "TouchableOpacity",
  "TouchableHighlight",
  "TouchableWithoutFeedback",
]);
const STYLE_PROPS = new Set(["style", "innerStyle", "contentContainerStyle"]);
const EXEMPT_MARKER = "allow-fixed-height";

function getJsxElementName(node) {
  if (!node) return null;
  if (node.type === "JSXIdentifier") return node.name;
  if (node.type === "JSXMemberExpression") {
    return node.property && node.property.name ? node.property.name : null;
  }
  return null;
}

function getPropertyKeyName(prop) {
  if (!prop || prop.type !== "Property") return null;
  if (prop.key.type === "Identifier" && !prop.computed) return prop.key.name;
  if (prop.key.type === "Literal" && typeof prop.key.value === "string") {
    return prop.key.value;
  }
  return null;
}

function isIgnorableHeightValue(valueNode) {
  if (!valueNode) return true;
  if (valueNode.type === "Identifier" && valueNode.name === "undefined") return true;
  if (valueNode.type === "Literal") {
    if (typeof valueNode.value === "string") return true; // e.g. "100%", "auto"
    if (typeof valueNode.value === "number") return valueNode.value <= 8;
  }
  if (
    valueNode.type === "MemberExpression" &&
    valueNode.property &&
    valueNode.property.type === "Identifier" &&
    valueNode.property.name === "hairlineWidth"
  ) {
    return true;
  }
  return false;
}

function hasExemptComment(sourceCode, node) {
  if (!node || !node.loc) return false;
  const line = node.loc.start.line;
  const comments = sourceCode.getAllComments();
  for (const comment of comments) {
    if (!comment.value.includes(EXEMPT_MARKER)) continue;
    if (
      comment.loc.end.line === line ||
      comment.loc.end.line === line - 1 ||
      comment.loc.start.line === line
    ) {
      return true;
    }
  }
  return false;
}

function collectStyleKeysFromExpr(expr, out) {
  if (!expr) return;
  switch (expr.type) {
    case "MemberExpression":
      if (
        !expr.computed &&
        expr.object.type === "Identifier" &&
        expr.object.name === "styles" &&
        expr.property.type === "Identifier"
      ) {
        out.add(expr.property.name);
      }
      break;
    case "ArrayExpression":
      for (const el of expr.elements) collectStyleKeysFromExpr(el, out);
      break;
    case "LogicalExpression":
      collectStyleKeysFromExpr(expr.left, out);
      collectStyleKeysFromExpr(expr.right, out);
      break;
    case "ConditionalExpression":
      collectStyleKeysFromExpr(expr.consequent, out);
      collectStyleKeysFromExpr(expr.alternate, out);
      break;
    case "ArrowFunctionExpression":
    case "FunctionExpression":
      if (expr.body.type !== "BlockStatement") {
        collectStyleKeysFromExpr(expr.body, out);
      }
      break;
    case "TSAsExpression":
    case "TSTypeAssertion":
    case "ParenthesizedExpression":
      collectStyleKeysFromExpr(expr.expression, out);
      break;
    default:
      break;
  }
}

function subtreeHasText(jsxElement) {
  if (!jsxElement || !jsxElement.children) return false;
  const stack = [...jsxElement.children];
  while (stack.length > 0) {
    const child = stack.pop();
    if (!child) continue;
    if (child.type === "JSXElement") {
      const name = getJsxElementName(child.openingElement.name);
      if (name && TEXT_ELEMENTS.has(name)) return true;
      if (child.children) {
        for (const grand of child.children) stack.push(grand);
      }
    } else if (child.type === "JSXFragment") {
      if (child.children) {
        for (const grand of child.children) stack.push(grand);
      }
    } else if (child.type === "JSXExpressionContainer") {
      const expr = child.expression;
      if (!expr) continue;
      if (expr.type === "JSXElement" || expr.type === "JSXFragment") {
        stack.push(expr);
      } else if (expr.type === "ConditionalExpression") {
        stack.push(
          { type: "JSXExpressionContainer", expression: expr.consequent },
          { type: "JSXExpressionContainer", expression: expr.alternate },
        );
      } else if (expr.type === "LogicalExpression") {
        stack.push(
          { type: "JSXExpressionContainer", expression: expr.left },
          { type: "JSXExpressionContainer", expression: expr.right },
        );
      }
    }
  }
  return false;
}

function extractStyleObjectFromBuilder(callNode) {
  const callee = callNode.callee;
  if (
    callee.type === "MemberExpression" &&
    callee.object.type === "Identifier" &&
    callee.object.name === "StyleSheet" &&
    callee.property.type === "Identifier" &&
    callee.property.name === "create"
  ) {
    const arg = callNode.arguments[0];
    return arg && arg.type === "ObjectExpression" ? arg : null;
  }
  if (callee.type === "Identifier" && callee.name === "themedStyles") {
    const fn = callNode.arguments[0];
    if (!fn || (fn.type !== "ArrowFunctionExpression" && fn.type !== "FunctionExpression")) {
      return null;
    }
    if (fn.body.type === "ObjectExpression") return fn.body;
    if (fn.body.type === "BlockStatement") {
      for (const stmt of fn.body.body) {
        if (stmt.type === "ReturnStatement" && stmt.argument && stmt.argument.type === "ObjectExpression") {
          return stmt.argument;
        }
      }
    }
  }
  return null;
}

/** @type {import("eslint").Rule.RuleModule} */
const noFixedHeightTextContainer = {
  meta: {
    type: "problem",
    docs: {
      description:
        "Disallow fixed `height` without `minHeight` on text inputs and text-containing controls (WCAG 2.2 SC 1.4.4 / F69 / F80).",
    },
    schema: [],
    messages: {
      fixedHeight:
        "Avoid fixed `height` on text container style `{{name}}`; use `minHeight` with vertical padding (or `pillLayout`/`pillStyles` from `@/ui/pills`) so text scales to 200% without clipping. Add `// allow-fixed-height` if intentionally exempt.",
    },
  },
  create(context) {
    const sourceCode = context.sourceCode;
    const styleDefs = new Map();
    const textStyleRefs = new Set();

    return {
      CallExpression(node) {
        const obj = extractStyleObjectFromBuilder(node);
        if (!obj) return;
        for (const prop of obj.properties) {
          if (prop.type !== "Property") continue;
          const styleName = getPropertyKeyName(prop);
          if (!styleName || prop.value.type !== "ObjectExpression") continue;
          let heightProp = null;
          let hasMinHeight = false;
          let hasFontSize = false;
          for (const inner of prop.value.properties) {
            if (inner.type === "SpreadElement") {
              // Spreads like `...pillLayout(...)` or `...pillStyles.badge` provide minHeight.
              const src = sourceCode.getText(inner.argument);
              if (src.includes("pillLayout") || src.includes("pillStyles")) {
                hasMinHeight = true;
              }
              continue;
            }
            const key = getPropertyKeyName(inner);
            if (key === "height") heightProp = inner;
            else if (key === "minHeight") hasMinHeight = true;
            else if (key === "fontSize") hasFontSize = true;
          }
          if (heightProp && !hasMinHeight && !isIgnorableHeightValue(heightProp.value)) {
            if (!hasExemptComment(sourceCode, prop) && !hasExemptComment(sourceCode, heightProp)) {
              styleDefs.set(styleName, { heightProp, hasFontSize });
            }
          }
        }
      },
      JSXElement(node) {
        const name = getJsxElementName(node.openingElement.name);
        if (!name) return;
        const isTextEl = TEXT_ELEMENTS.has(name);
        const isTextContainer = CONTAINER_ELEMENTS.has(name) && subtreeHasText(node);
        if (!isTextEl && !isTextContainer) return;

        for (const attr of node.openingElement.attributes) {
          if (attr.type !== "JSXAttribute" || !attr.name || !STYLE_PROPS.has(attr.name.name)) {
            continue;
          }
          if (attr.value && attr.value.type === "JSXExpressionContainer") {
            collectStyleKeysFromExpr(attr.value.expression, textStyleRefs);
          }
        }
      },
      "Program:exit"() {
        for (const [styleName, { heightProp, hasFontSize }] of styleDefs.entries()) {
          if (hasFontSize || textStyleRefs.has(styleName)) {
            context.report({
              node: heightProp,
              messageId: "fixedHeight",
              data: { name: styleName },
            });
          }
        }
      },
    };
  },
};

module.exports = noFixedHeightTextContainer;
