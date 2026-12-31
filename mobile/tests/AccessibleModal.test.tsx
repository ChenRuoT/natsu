import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { AccessibleModal } from "@/ui/AccessibleModal";

const captured = vi.hoisted(() => ({
  modalProps: {} as {
    visible?: boolean;
    animationType?: string;
    transparent?: boolean;
    statusBarTranslucent?: boolean;
    onRequestClose?: () => void;
  },
}));

vi.mock("react-native", () => ({
  Modal: ({
    visible,
    animationType,
    transparent,
    statusBarTranslucent,
    onRequestClose,
    children,
  }: {
    visible?: boolean;
    animationType?: string;
    transparent?: boolean;
    statusBarTranslucent?: boolean;
    onRequestClose?: () => void;
    children?: ReactNode;
  }) => {
    captured.modalProps = {
      visible,
      animationType,
      transparent,
      statusBarTranslucent,
      onRequestClose,
    };
    return visible ? <section role="dialog">{children}</section> : null;
  },
  View: ({
    children,
    accessibilityViewIsModal,
    style,
  }: {
    children?: ReactNode;
    accessibilityViewIsModal?: boolean;
    style?: object;
  }) => (
    <div
      data-modal-view={accessibilityViewIsModal ? "true" : undefined}
      style={style}
    >
      {children}
    </div>
  ),
  Pressable: ({
    children,
    onPress,
    accessibilityRole,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityRole?: string;
    accessibilityLabel?: string;
  }) => (
    <button
      data-role={accessibilityRole}
      aria-label={accessibilityLabel}
      onClick={onPress}
    >
      {children}
    </button>
  ),
}));

describe("AccessibleModal", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (
      globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
    ).IS_REACT_ACT_ENVIRONMENT = true;
    captured.modalProps = {};
    container = document.createElement("div");
    root = createRoot(container);
  });

  afterEach(() => act(() => root.unmount()));

  it("forwards Modal props and sets accessibilityViewIsModal on full-screen overlays", () => {
    const onClose = vi.fn();
    act(() =>
      root.render(
        <AccessibleModal
          visible
          animationType="slide"
          statusBarTranslucent
          onRequestClose={onClose}
          contentStyle={{ flex: 1 }}
        >
          <span>Scanner</span>
        </AccessibleModal>,
      ),
    );

    expect(captured.modalProps).toEqual({
      visible: true,
      animationType: "slide",
      transparent: undefined,
      statusBarTranslucent: true,
      onRequestClose: onClose,
    });
    const modalView = container.querySelector('[data-modal-view="true"]');
    expect(modalView).not.toBeNull();
    expect(modalView?.textContent).toBe("Scanner");
  });

  it("supports transparent dialogs with an optional labeled backdrop close button", () => {
    const onClose = vi.fn();
    act(() =>
      root.render(
        <AccessibleModal
          visible
          transparent
          animationType="fade"
          onRequestClose={onClose}
          overlayStyle={{ flex: 1 }}
          contentStyle={{ padding: 16 }}
          backdropAccessibilityLabel="Close dialog"
        >
          <span>Rename dialog</span>
        </AccessibleModal>,
      ),
    );

    expect(captured.modalProps.transparent).toBe(true);
    const modalView = container.querySelector('[data-modal-view="true"]');
    expect(modalView?.textContent).toBe("Rename dialog");

    const backdrop = container.querySelector(
      'button[aria-label="Close dialog"]',
    ) as HTMLButtonElement | null;
    expect(backdrop).not.toBeNull();
    expect(backdrop?.dataset.role).toBe("button");

    act(() => backdrop?.click());
    expect(onClose).toHaveBeenCalledOnce();
  });
});
