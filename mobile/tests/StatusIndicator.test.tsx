import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import {
  MonoStatusBadge,
  RadioIndicator,
  monoStatusLabelKey,
  monoStatusShape,
} from "@/ui/StatusIndicator";

vi.mock("react-native", () => ({
  View: ({
    children,
    style,
    testID,
    accessibilityElementsHidden,
  }: {
    children?: ReactNode;
    style?: object;
    testID?: string;
    accessibilityElementsHidden?: boolean;
  }) => (
    <div
      data-testid={testID}
      data-a11y-hidden={accessibilityElementsHidden ? "true" : "false"}
      style={Array.isArray(style) ? Object.assign({}, ...style.filter(Boolean)) : style}
    >
      {children}
    </div>
  ),
}));
vi.mock("@/ui/theme", () => ({
  useColors: () => ({
    drawer: "#131313",
    accent: "#4c9ef5",
    content: "#ebebeb",
    inverse: "#0c0c0c",
  }),
  withAlpha: (color: string, alpha: number) => `${color}/${alpha}`,
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => {
  if (root) {
    act(() => root?.unmount());
    root = null;
  }
});

function render(node: ReactNode) {
  const container = document.createElement("div");
  root = createRoot(container);
  act(() => root?.render(node));
  return container;
}

it("maps each Mono status to a distinct non-colour shape and i18n key", () => {
  expect(monoStatusShape("working")).toBe("solid");
  expect(monoStatusShape("needs-you")).toBe("alert");
  expect(monoStatusShape("idle")).toBe("ring");

  expect(monoStatusLabelKey("working")).toBe("workspace.workspacePicker.monoWorking");
  expect(monoStatusLabelKey("needs-you")).toBe("workspace.workspacePicker.monoNeedsYou");
  expect(monoStatusLabelKey("idle")).toBe("workspace.workspacePicker.monoIdle");
});

it("renders distinct geometry for working, needs-you, and idle badges", () => {
  const working = render(<MonoStatusBadge status="working" color="#34d399" size={10} />);
  const workingEl = working.querySelector("[data-testid='mono-status-working']") as HTMLElement;
  expect(workingEl).not.toBeNull();
  expect(workingEl.dataset.a11yHidden).toBe("true");
  expect(workingEl.style.borderRadius).toBe("5px");
  expect(workingEl.children.length).toBe(0);

  const needsYou = render(<MonoStatusBadge status="needs-you" color="#34d399" size={10} />);
  const needsYouEl = needsYou.querySelector("[data-testid='mono-status-needs-you']") as HTMLElement;
  expect(needsYouEl).not.toBeNull();
  // Rounded square with inner exclamation bar + dot
  expect(needsYouEl.style.borderRadius).toBe("2.5px");
  expect(needsYouEl.children.length).toBe(2);

  const idle = render(<MonoStatusBadge status="idle" color="#34d399" size={10} />);
  const idleEl = idle.querySelector("[data-testid='mono-status-idle']") as HTMLElement;
  expect(idleEl).not.toBeNull();
  expect(idleEl.style.borderWidth).toBe("1.5px");
  expect(idleEl.style.backgroundColor).toBe("#131313");
});

it("renders hollow ring vs filled inner dot for RadioIndicator", () => {
  const unselected = render(<RadioIndicator selected={false} size={14} />);
  const off = unselected.querySelector("[data-testid='radio-indicator-unselected']") as HTMLElement;
  expect(off).not.toBeNull();
  expect(off.children.length).toBe(0);

  const selected = render(<RadioIndicator selected size={14} />);
  const on = selected.querySelector("[data-testid='radio-indicator-selected']") as HTMLElement;
  expect(on).not.toBeNull();
  expect(on.children.length).toBe(1);
});
