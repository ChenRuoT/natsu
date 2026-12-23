import type {
  ComponentPropsWithoutRef,
  KeyboardEvent as ReactKeyboardEvent,
  ReactNode,
} from "react";

const DEFAULT_STEP = 16;
const DEFAULT_LARGE_STEP = 64;

export type ResizeHandleProps = Omit<
  ComponentPropsWithoutRef<"div">,
  "role" | "tabIndex" | "aria-orientation" | "aria-label" | "aria-valuenow" | "aria-valuemin" | "aria-valuemax" | "aria-valuetext"
> & {
  orientation: "vertical" | "horizontal";
  label: string;
  value: number;
  min?: number;
  max?: number;
  valueText?: string;
  /** Invert arrow direction (e.g. left-edge or bottom-edge panes that grow toward negative screen coordinates). */
  reverse?: boolean;
  step?: number;
  largeStep?: number;
  /** Called with the next numeric value when adjusted via Arrow, Shift+Arrow, PageUp, PageDown, Home, or End. */
  onAdjust?: (next: number) => void;
  /** Called when Enter is pressed to reset to the default size. */
  onReset?: () => void;
  children?: ReactNode;
};

/**
 * Keyboard-accessible `role="separator"` resize handle.
 * Supports either a caller-supplied `onKeyDown` (e.g. from `useDragResize`)
 * or declarative `onAdjust` / `onReset` callbacks.
 */
export function ResizeHandle({
  orientation,
  label,
  value,
  min,
  max,
  valueText,
  reverse = false,
  step = DEFAULT_STEP,
  largeStep = DEFAULT_LARGE_STEP,
  onAdjust,
  onReset,
  onKeyDown,
  className = "",
  children,
  ...rest
}: ResizeHandleProps) {
  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (onKeyDown) {
      onKeyDown(event);
      return;
    }
    if (event.altKey || event.ctrlKey || event.metaKey) return;

    const delta = event.shiftKey ? largeStep : step;
    const sign = reverse ? -1 : 1;
    const decreaseKey = orientation === "vertical" ? "ArrowLeft" : "ArrowUp";
    const increaseKey =
      orientation === "vertical" ? "ArrowRight" : "ArrowDown";

    if (event.key === increaseKey) {
      event.preventDefault();
      onAdjust?.(value + delta * sign);
    } else if (event.key === decreaseKey) {
      event.preventDefault();
      onAdjust?.(value - delta * sign);
    } else if (event.key === "PageUp") {
      event.preventDefault();
      onAdjust?.(value + largeStep);
    } else if (event.key === "PageDown") {
      event.preventDefault();
      onAdjust?.(value - largeStep);
    } else if (event.key === "Home") {
      event.preventDefault();
      if (min !== undefined) onAdjust?.(min);
    } else if (event.key === "End") {
      event.preventDefault();
      if (max !== undefined) onAdjust?.(max);
    } else if (event.key === "Enter") {
      event.preventDefault();
      onReset?.();
    }
  };

  return (
    <div
      {...rest}
      role="separator"
      tabIndex={0}
      aria-orientation={orientation}
      aria-label={label}
      aria-valuenow={Math.round(value)}
      aria-valuemin={min !== undefined ? Math.round(min) : undefined}
      aria-valuemax={max !== undefined ? Math.round(max) : undefined}
      aria-valuetext={valueText}
      onKeyDown={handleKeyDown}
      className={`focus-visible:outline-none focus-visible:bg-accent/70 focus-visible:ring-2 focus-visible:ring-accent ${className}`}
    >
      {children}
    </div>
  );
}
