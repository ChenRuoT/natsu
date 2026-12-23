// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { SwitchBranchDialog } from "./SwitchBranchDialog";
import { generateCommitMessage } from "../../../integrations/harness";

vi.mock("../../../integrations/harness", () => ({
  generateCommitMessage: vi.fn(),
}));

afterEach(() => {
  vi.mocked(generateCommitMessage).mockReset();
  vi.unstubAllGlobals();
});

it("lets the switch dialog cancel generation and ignores its late result", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  let resolveGeneration!: (message: string) => void;
  vi.mocked(generateCommitMessage).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        resolveGeneration = resolve;
      }),
  );
  const mount = document.createElement("div");
  document.body.append(mount);
  const root = createRoot(mount);
  const onCancel = vi.fn();
  try {
    await act(async () =>
      root.render(
        createElement(SwitchBranchDialog, {
          cwd: "/repo",
          branch: "other",
          busy: null,
          onStash: vi.fn(),
          onCommit: vi.fn(),
          onCancel,
        }),
      ),
    );

    await act(async () => {
      document
        .querySelector<HTMLButtonElement>(
          '[aria-label="Generate commit message"]',
        )!
        .click();
    });
    const signal = vi.mocked(generateCommitMessage).mock.calls[0]?.[2];
    expect(signal?.aborted).toBe(false);

    await act(async () => {
      document
        .querySelector<HTMLButtonElement>(
          '[aria-label="Cancel commit message generation"]',
        )!
        .click();
    });
    expect(signal?.aborted).toBe(true);
    expect(
      document.querySelector<HTMLButtonElement>(
        '[aria-label="Generate commit message"]',
      )?.disabled,
    ).toBe(false);

    await act(async () => resolveGeneration("Late message"));
    expect(document.querySelector("textarea")?.value).toBe("");
    expect(onCancel).not.toHaveBeenCalled();
  } finally {
    act(() => root.unmount());
    mount.remove();
  }
});

it("focuses commit message, traps Tab, blocks Escape while busy, and restores focus on close", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const mount = document.createElement("div");
  document.body.append(mount);
  const root = createRoot(mount);
  const onCancel = vi.fn();

  function Harness({
    open,
    busy,
  }: {
    open: boolean;
    busy: "stash" | "commit" | null;
  }) {
    return createElement(
      "div",
      null,
      createElement(
        "button",
        { type: "button", id: "trigger" },
        "Switch branch",
      ),
      open
        ? createElement(SwitchBranchDialog, {
            cwd: "/repo",
            branch: "feature",
            busy,
            onStash: vi.fn(),
            onCommit: vi.fn(),
            onCancel,
          })
        : null,
    );
  }

  try {
    act(() =>
      root.render(createElement(Harness, { open: false, busy: null })),
    );
    const trigger = mount.querySelector<HTMLButtonElement>("#trigger")!;
    trigger.focus();

    await act(async () =>
      root.render(createElement(Harness, { open: true, busy: "stash" })),
    );

    const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(dialog.getAttribute("aria-modal")).toBe("true");
    expect(dialog.getAttribute("aria-busy")).toBe("true");
    expect(mount.inert).toBe(true);

    // Escape is blocked while busy.
    act(() => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", cancelable: true }),
      );
    });
    expect(onCancel).not.toHaveBeenCalled();

    // Unblock busy state and verify Tab wrapping + Escape + focus restoration.
    await act(async () =>
      root.render(createElement(Harness, { open: true, busy: null })),
    );
    const textarea = dialog.querySelector<HTMLTextAreaElement>("textarea")!;
    textarea.focus();
    const stashBtn = [
      ...dialog.querySelectorAll<HTMLButtonElement>("button"),
    ].find((btn) => !btn.disabled && btn.textContent?.includes("Stash"))!;

    act(() => {
      textarea.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Tab",
          shiftKey: true,
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    expect(document.activeElement).toBe(stashBtn);

    act(() => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", cancelable: true }),
      );
    });
    expect(onCancel).toHaveBeenCalledOnce();

    act(() =>
      root.render(createElement(Harness, { open: false, busy: null })),
    );
    expect(mount.inert).toBe(false);
    expect(document.activeElement).toBe(trigger);
  } finally {
    act(() => root.unmount());
    mount.remove();
  }
});
