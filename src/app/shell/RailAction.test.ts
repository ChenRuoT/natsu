// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { RailAction, RailSearch } from "./RailAction";
import { Inbox, Search, Settings } from "../../shared/ui/icons";
import { setLocale, t } from "../../shared/i18n/i18n";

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
      if (el.getAttribute("aria-hidden") === "true" || el.hasAttribute("aria-hidden") && el.getAttribute("aria-hidden") !== "false") {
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

it("opens Inbox context actions from the keyboard without navigating", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const onClick = vi.fn();
  const onOpenContextMenu = vi.fn();
  try {
    act(() =>
      root.render(
        createElement(RailAction, {
          label: "Inbox",
          icon: Inbox,
          onClick,
          onOpenContextMenu,
        }),
      ),
    );
    const button = container.querySelector("button")!;
    act(() =>
      button.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "F10",
          shiftKey: true,
          bubbles: true,
          cancelable: true,
        }),
      ),
    );
    expect(onOpenContextMenu).toHaveBeenCalled();
    expect(onClick).not.toHaveBeenCalled();
  } finally {
    act(() => root.unmount());
    container.remove();
  }
});

it.each(["en", "zh-CN"] as const)(
  "keeps visible label as the accessible name for RailAction and RailSearch in %s",
  (locale) => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    setLocale(locale);
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    try {
      const settingsLabel = t("shell.projectRail.settings");
      const searchLabel = t("shell.projectRail.search");
      const inboxLabel = t("shell.projectRail.inbox");
      const inboxUnseen = t("shell.projectRail.inboxNewItems");

      act(() =>
        root.render(
          createElement(
            "div",
            null,
            createElement(RailSearch, {
              label: searchLabel,
              icon: Search,
              onClick: vi.fn(),
              shortcut: "Ctrl+K",
            }),
            createElement(RailAction, {
              label: settingsLabel,
              icon: Settings,
              onClick: vi.fn(),
              shortcut: "⌘,",
            }),
            createElement(RailAction, {
              label: inboxLabel,
              icon: Inbox,
              onClick: vi.fn(),
              dot: true,
              description: inboxUnseen,
            }),
          ),
        ),
      );

      const [searchButton, settingsButton, inboxButton] = [
        ...container.querySelectorAll<HTMLButtonElement>("button"),
      ];

      expect(searchButton.getAttribute("aria-label")).toBeNull();
      expect(accessibleButtonName(searchButton)).toBe(searchLabel);
      expect(searchButton.getAttribute("aria-keyshortcuts")).toBe("Control+K");

      expect(settingsButton.getAttribute("aria-label")).toBeNull();
      expect(accessibleButtonName(settingsButton)).toBe(settingsLabel);
      expect(settingsButton.getAttribute("aria-keyshortcuts")).toBe("Meta+,");

      expect(inboxButton.getAttribute("aria-label")).toBeNull();
      expect(accessibleButtonName(inboxButton)).toBe(inboxLabel);
      const descId = inboxButton.getAttribute("aria-describedby");
      expect(descId).toBeTruthy();
      expect(document.getElementById(descId!)?.textContent).toBe(inboxUnseen);
    } finally {
      act(() => root.unmount());
      container.remove();
    }
  },
);
