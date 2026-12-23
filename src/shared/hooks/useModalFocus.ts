import { useEffect, useRef, type RefObject } from "react";
import { LAYER } from "../lib/layers";

export type UseModalFocusOptions = {
  /** Whether the modal is currently active/open. Defaults to true. */
  active?: boolean;
  /** Optional element to focus on open instead of the first focusable descendant. */
  initialFocusRef?: RefObject<HTMLElement | null>;
  /**
   * Whether to isolate background subtrees under `document.body` with `inert`.
   * Defaults to true. Ancestors containing the modal (such as `#root` for
   * non-portaled sheets), `[data-dialog-popover]` elements, and `LAYER.toast`
   * containers are always excluded.
   */
  isolateBackground?: boolean;
};

type ModalEntry = {
  id: symbol;
  container: HTMLElement;
};

type InertLock = {
  count: number;
  prevInert: boolean;
  prevAriaHidden: string | null;
};

const FOCUSABLE_SELECTOR = [
  "a[href]",
  "area[href]",
  "button:not([disabled])",
  "input:not([disabled]):not([type='hidden'])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  "iframe",
  "object",
  "embed",
  "[contenteditable='true']",
  "[contenteditable='']",
  "summary",
  "[tabindex]:not([tabindex='-1'])",
].join(", ");

const SKIP_TAGS = new Set(["SCRIPT", "STYLE", "LINK", "TEMPLATE", "NOSCRIPT"]);

const modalStack: ModalEntry[] = [];
const inertLocks = new Map<HTMLElement, InertLock>();

function supportsInert(el: HTMLElement): boolean {
  return "inert" in el;
}

function acquireInert(el: HTMLElement): void {
  const existing = inertLocks.get(el);
  if (existing) {
    existing.count += 1;
    return;
  }
  const hasInert = supportsInert(el);
  inertLocks.set(el, {
    count: 1,
    prevInert: hasInert ? Boolean(el.inert) : false,
    prevAriaHidden: el.getAttribute("aria-hidden"),
  });
  if (hasInert) {
    el.inert = true;
  } else {
    el.setAttribute("aria-hidden", "true");
  }
}

function releaseInert(el: HTMLElement): void {
  const lock = inertLocks.get(el);
  if (!lock) return;
  lock.count -= 1;
  if (lock.count > 0) return;
  inertLocks.delete(el);
  if (supportsInert(el)) {
    el.inert = lock.prevInert;
  } else if (lock.prevAriaHidden === null) {
    el.removeAttribute("aria-hidden");
  } else {
    el.setAttribute("aria-hidden", lock.prevAriaHidden);
  }
}

function isExcludedFromInert(el: HTMLElement, container: HTMLElement): boolean {
  if (SKIP_TAGS.has(el.tagName)) return true;
  if (el === container || el.contains(container)) return true;
  if (el.matches("[data-dialog-popover]") || el.querySelector("[data-dialog-popover]")) {
    return true;
  }
  const zIndex = Number(el.style.zIndex);
  if (Number.isFinite(zIndex) && zIndex >= LAYER.toast) return true;
  if (el.matches('[role="status"], [role="alert"], [aria-live]')) return true;
  return false;
}

function isVisible(el: HTMLElement, stopAt: HTMLElement): boolean {
  let node: HTMLElement | null = el;
  while (node) {
    if (node.hidden || node.hasAttribute("hidden") || node.hasAttribute("inert")) {
      return false;
    }
    if (node.style.display === "none" || node.style.visibility === "hidden") {
      return false;
    }
    if (typeof window !== "undefined" && typeof window.getComputedStyle === "function") {
      const style = window.getComputedStyle(node);
      if (style.display === "none" || style.visibility === "hidden") {
        return false;
      }
    }
    if (node === stopAt) break;
    node = node.parentElement;
  }
  return true;
}

function isFocusableElement(el: HTMLElement, root: HTMLElement): boolean {
  if (el.hasAttribute("disabled")) return false;
  if (el.closest("fieldset[disabled]")) return false;
  if (el.tabIndex < 0) return false;
  return isVisible(el, root);
}

/** Returns visible, enabled focusable descendants of `root` in DOM order. */
export function getFocusableElements(root: HTMLElement): HTMLElement[] {
  const candidates = root.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR);
  const result: HTMLElement[] = [];
  for (const el of candidates) {
    if (isFocusableElement(el, root)) {
      result.push(el);
    }
  }
  return result;
}

/** Returns true when `container` is the topmost active modal (or no stack entry exists). */
export function isTopModal(container: HTMLElement | null): boolean {
  if (!container || modalStack.length === 0) return true;
  return modalStack[modalStack.length - 1]?.container === container;
}

function collectTrapFocusables(container: HTMLElement): HTMLElement[] {
  const focusables = getFocusableElements(container);
  const seen = new Set<HTMLElement>(focusables);
  const popovers = document.querySelectorAll<HTMLElement>("[data-dialog-popover]");
  for (const popover of popovers) {
    for (const el of getFocusableElements(popover)) {
      if (!seen.has(el)) {
        seen.add(el);
        focusables.push(el);
      }
    }
  }
  return focusables;
}

function isInsideModalOrPopover(
  target: Element | null,
  container: HTMLElement,
): boolean {
  if (!target) return false;
  if (container.contains(target)) return true;
  return Boolean(target.closest("[data-dialog-popover]"));
}

/**
 * Manages keyboard focus lifecycle for a modal dialog:
 * - Saves `document.activeElement` on open and restores it on close if connected.
 * - Moves initial focus into the dialog when no descendant already has focus.
 * - Traps Tab and Shift+Tab inside the dialog and any open `[data-dialog-popover]`.
 * - Applies reference-counted `inert` isolation to background `document.body` children.
 */
export function useModalFocus(
  containerRef: RefObject<HTMLElement | null>,
  options: UseModalFocusOptions = {},
): void {
  const {
    active = true,
    initialFocusRef,
    isolateBackground = true,
  } = options;
  const initialFocusRefLatest = useRef(initialFocusRef);
  initialFocusRefLatest.current = initialFocusRef;

  useEffect(() => {
    if (!active) return;
    const container = containerRef.current;
    if (!container) return;

    const id = Symbol("modal");
    const previousFocus =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;

    modalStack.push({ id, container });

    // Apply reference-counted inert isolation to non-modal siblings under document.body.
    const lockedElements: HTMLElement[] = [];
    if (isolateBackground && document.body) {
      for (const child of Array.from(document.body.children)) {
        if (!(child instanceof HTMLElement)) continue;
        if (isExcludedFromInert(child, container)) continue;
        acquireInert(child);
        lockedElements.push(child);
      }
    }

    // Move initial focus into the dialog unless a descendant already owns focus.
    const currentActive = document.activeElement;
    const descendantFocused =
      currentActive instanceof HTMLElement &&
      currentActive !== container &&
      container.contains(currentActive);

    if (!descendantFocused) {
      const preferred = initialFocusRefLatest.current?.current ?? null;
      if (
        preferred &&
        container.contains(preferred) &&
        isFocusableElement(preferred, container)
      ) {
        preferred.focus();
      } else {
        const focusables = getFocusableElements(container);
        if (focusables.length > 0) {
          focusables[0].focus();
        } else {
          if (!container.hasAttribute("tabindex")) {
            container.setAttribute("tabindex", "-1");
          }
          container.focus();
        }
      }
    }

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Tab" || event.defaultPrevented) return;
      if (modalStack[modalStack.length - 1]?.id !== id) return;

      const focusables = collectTrapFocusables(container);
      if (focusables.length === 0) {
        event.preventDefault();
        if (!container.hasAttribute("tabindex")) {
          container.setAttribute("tabindex", "-1");
        }
        container.focus();
        return;
      }

      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      const activeEl =
        document.activeElement instanceof HTMLElement
          ? document.activeElement
          : null;

      if (
        !activeEl ||
        activeEl === container ||
        !isInsideModalOrPopover(activeEl, container)
      ) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
        return;
      }

      if (event.shiftKey && activeEl === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && activeEl === last) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener("keydown", onKeyDown);

    return () => {
      document.removeEventListener("keydown", onKeyDown);
      const index = modalStack.findIndex((entry) => entry.id === id);
      if (index !== -1) modalStack.splice(index, 1);

      // Release inert before restoring focus so the previous trigger is focusable again.
      for (const el of lockedElements) {
        releaseInert(el);
      }

      if (previousFocus && previousFocus.isConnected) {
        previousFocus.focus();
      }
    };
  }, [active, containerRef, isolateBackground]);
}
