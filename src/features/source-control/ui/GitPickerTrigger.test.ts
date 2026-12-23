// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { GitPickerTrigger } from "./GitPickerTrigger";
import { setLocale, t } from "../../../shared/i18n/i18n";

function accessibleButtonName(button: HTMLButtonElement): string {
  const ariaLabel = button.getAttribute("aria-label");
  if (ariaLabel != null) return ariaLabel.trim();
  const parts: string[] = [];
  const walk = (node: Node) => {
    if (node.nodeType === Node.TEXT_NODE) {
      const text = node.textContent?.trim();
      if (text) parts.push(text);
      return;
    }
    if (node.nodeType === Node.ELEMENT_NODE) {
      const el = node as Element;
      if (
        el.getAttribute("aria-hidden") === "true" ||
        (el.hasAttribute("aria-hidden") &&
          el.getAttribute("aria-hidden") !== "false")
      ) {
        return;
      }
      for (const child of el.childNodes) walk(child);
    }
  };
  walk(button);
  return parts.join(" ");
}

afterEach(() => {
  setLocale("en");
  localStorage.clear();
  vi.unstubAllGlobals();
});

it.each(["en", "zh-CN"] as const)(
  "exposes visible label as accessible name and links contextDescription via aria-describedby in %s",
  (locale) => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    setLocale(locale);
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    try {
      const noRepo = t("scm.branchPicker.noRepo");
      const noGitRepo = t("scm.branchPicker.noGitRepository");
      const chooseWorkingCopy = t("scm.worktreePicker.chooseWorkingCopy");
      const worktreeBadge = t("scm.gitPickerTrigger.worktreeBadge");

      act(() =>
        root.render(
          createElement(
            "div",
            null,
            createElement(GitPickerTrigger, {
              label: noRepo,
              contextDescription: noGitRepo,
              disabled: true,
            }),
            createElement(GitPickerTrigger, {
              label: "feat/accessible",
              worktree: true,
              contextDescription: chooseWorkingCopy,
            }),
          ),
        ),
      );

      const [noRepoButton, worktreeButton] = [
        ...container.querySelectorAll<HTMLButtonElement>("button"),
      ];

      expect(noRepoButton.getAttribute("aria-label")).toBeNull();
      expect(accessibleButtonName(noRepoButton)).toBe(noRepo);
      const noRepoDescId = noRepoButton.getAttribute("aria-describedby");
      expect(noRepoDescId).toBeTruthy();
      expect(document.getElementById(noRepoDescId!)?.textContent).toBe(
        noGitRepo,
      );

      expect(worktreeButton.getAttribute("aria-label")).toBeNull();
      expect(accessibleButtonName(worktreeButton)).toBe(
        `feat/accessible ${worktreeBadge}`,
      );
      expect(
        accessibleButtonName(worktreeButton).startsWith("feat/accessible"),
      ).toBe(true);
      const worktreeDescId = worktreeButton.getAttribute("aria-describedby");
      expect(worktreeDescId).toBeTruthy();
      expect(document.getElementById(worktreeDescId!)?.textContent).toBe(
        chooseWorkingCopy,
      );
    } finally {
      act(() => root.unmount());
      container.remove();
    }
  },
);

it.each(["en", "zh-CN"] as const)(
  "uses aria-label only during loading state when no visible label renders in %s",
  (locale) => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    setLocale(locale);
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    try {
      const loadingLabel = t("scm.branchPicker.loadingBranchLabel");
      act(() =>
        root.render(
          createElement(GitPickerTrigger, {
            label: t("scm.branchPicker.noRepo"),
            loading: true,
            loadingLabel,
            disabled: true,
          }),
        ),
      );
      const button = container.querySelector<HTMLButtonElement>("button")!;
      expect(button.getAttribute("aria-label")).toBe(loadingLabel);
      expect(accessibleButtonName(button)).toBe(loadingLabel);
      expect(
        button.querySelector("span.invisible")?.getAttribute("aria-hidden"),
      ).toBe("true");
    } finally {
      act(() => root.unmount());
      container.remove();
    }
  },
);
