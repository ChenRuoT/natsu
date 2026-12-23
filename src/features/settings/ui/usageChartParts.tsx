import { useLayoutEffect, useState, type ReactNode } from "react";
import { useRovingTabIndex } from "../../../shared/hooks/useRovingTabIndex";
import { HARNESSES, HARNESS_TITLE } from "../../sessions/model/session";
import { HarnessIcon } from "../../sessions/ui/HarnessIcon";

/** The settings card surface, shared with `Group` in SettingsView. */
export const CARD =
  "min-w-0 overflow-hidden rounded-xl border border-content/10 bg-content/3";

/** A titled card, laid out like a settings `Group`. */
export function Section({
  id,
  title,
  description,
  action,
  children,
}: {
  id?: string;
  title: string;
  description?: ReactNode;
  action?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section id={id} aria-label={title} className="min-w-0 pt-8">
      <div className="flex flex-wrap items-end gap-x-4 gap-y-2 pb-2.5">
        <div className="min-w-0 flex-1 basis-64">
          <h2 className="text-[13px] font-semibold text-content">{title}</h2>
          {description ? (
            <p className="mt-1 max-w-2xl text-[12px] leading-relaxed text-content/45">
              {description}
            </p>
          ) : null}
        </div>
        {action ? <div className="shrink-0 pb-0.5">{action}</div> : null}
      </div>
      <div className={CARD}>{children}</div>
    </section>
  );
}

/** The settings segmented control. */
export function Segmented<T extends string>({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: T;
  options: { value: T; label: ReactNode; name?: string }[];
  onChange: (value: T) => void;
}) {
  const roving = useRovingTabIndex({
    items: options.map((option) => option.value),
    activeId: value,
    onSelect: onChange,
    orientation: "both",
  });
  return (
    <div
      role="radiogroup"
      aria-label={label}
      className="inline-flex max-w-full shrink-0 gap-0.5 rounded-md border border-content/10 p-0.5 text-[12px]"
    >
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          role="radio"
          aria-checked={value === option.value}
          aria-label={option.name}
          title={option.name}
          {...roving.getItemProps(option.value)}
          onClick={() => onChange(option.value)}
          className={`inline-flex min-w-0 items-center gap-1.5 whitespace-nowrap rounded-[5px] px-2.5 py-1 transition-colors focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent ${
            value === option.value
              ? "bg-selection text-content"
              : "text-content/50 hover:text-content"
          }`}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}

export function providerTitle(provider: string) {
  const harness = HARNESSES.find((id) => id === provider);
  return harness ? HARNESS_TITLE[harness] : provider;
}

export function ProviderMark({
  provider,
  className,
}: {
  provider: string;
  className?: string;
}) {
  const harness = HARNESSES.find((id) => id === provider);
  return harness ? (
    <HarnessIcon harness={harness} className={className} />
  ) : null;
}

/**
 * Tracks an element's content width so an SVG can draw at 1:1 pixels. The
 * element may mount later than the component, so it is held as state.
 */
export function useWidth<E extends HTMLElement>(
  fallback: number,
): [(element: E | null) => void, number] {
  const [element, ref] = useState<E | null>(null);
  const [width, setWidth] = useState(fallback);
  useLayoutEffect(() => {
    if (!element) return;
    setWidth(Math.max(160, element.clientWidth));
    const observer = new ResizeObserver(([entry]) =>
      setWidth(Math.max(160, entry.contentRect.width)),
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, [element]);
  return [ref, width];
}

/**
 * A readout beside a point of its positioned parent. It opens toward whichever
 * side has more room, so it never leaves the parent or covers the point.
 */
export function ChartTooltip({
  x,
  y,
  width,
  above = false,
  children,
}: {
  x: number;
  y: number;
  /** Width of the positioned parent. */
  width: number;
  /** Sit above the point instead of level with it. */
  above?: boolean;
  children: ReactNode;
}) {
  const flip = x > width / 2;
  const room = Math.max(120, (flip ? x : width - x) - 12);
  return (
    <div
      role="tooltip"
      className={`pointer-events-none absolute z-10 w-max rounded-lg border border-content/10 bg-background-base px-2.5 py-2 text-[12px] leading-snug text-content shadow-xl ${above ? "-translate-y-full" : ""}`}
      style={{
        maxWidth: Math.min(room, 304),
        top: y,
        ...(flip ? { right: width - x + 12 } : { left: x + 12 }),
      }}
    >
      {children}
    </div>
  );
}

/** One line of a tooltip: the value leads, the name follows. */
export function TooltipRow({
  mark,
  name,
  value,
}: {
  mark?: ReactNode;
  name: ReactNode;
  value: ReactNode;
}) {
  return (
    <div className="flex items-center gap-2">
      {mark}
      <span className="min-w-0 flex-1 truncate text-content/60">{name}</span>
      <span className="pl-3 font-medium tabular-nums">{value}</span>
    </div>
  );
}
