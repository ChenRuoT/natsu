// @vitest-environment happy-dom
import { beforeEach, expect, it } from "vitest";
import {
  loadDefaultTerminalShell,
  parseTerminalShell,
  saveDefaultTerminalShell,
} from "./terminalShell";

beforeEach(() => {
  localStorage.clear();
});

it("parses only known shells", () => {
  expect(parseTerminalShell("cmd")).toBe("cmd");
  expect(parseTerminalShell("pwsh")).toBe("pwsh");
  expect(parseTerminalShell("bash")).toBeUndefined();
  expect(parseTerminalShell(undefined)).toBeUndefined();
});

it("has no default until one is saved", () => {
  expect(loadDefaultTerminalShell()).toBeUndefined();
  saveDefaultTerminalShell("pwsh");
  expect(loadDefaultTerminalShell()).toBe("pwsh");
  expect(localStorage.getItem("natsu.terminalShell")).toBe("pwsh");
});

it("ignores a corrupt stored value", () => {
  localStorage.setItem("natsu.terminalShell", "fish");
  expect(loadDefaultTerminalShell()).toBeUndefined();
});
