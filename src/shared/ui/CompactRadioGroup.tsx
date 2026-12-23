import { useRef, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";

/** Compact radio group enforcing a 24x24 CSS px minimum hit area (WCAG 2.2 SC 2.5.8). */
export function CompactRadioGroup<T extends string | number>({
  label,
  values,
  value,
  onChange,
  formatValue,
}: {
  label: string;
  values: readonly T[];
  value: T;
  onChange: (value: T) => void;
  formatValue?: (value: T) => ReactNode;
}) {
  const buttonsRef = useRef<Array<HTMLButtonElement | null>>([]);
  const activeIndex = values.indexOf(value);

  const selectIndex = (index: number) => {
    const next = values[index];
    if (next === undefined) return;
    onChange(next);
    buttonsRef.current[index]?.focus();
  };

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLButtonElement>, index: number) => {
    const count = values.length;
    if (count === 0) return;

    let nextIndex: number | null = null;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      nextIndex = (index + 1) % count;
    } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      nextIndex = (index - 1 + count) % count;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = count - 1;
    }

    if (nextIndex !== null) {
      event.preventDefault();
      selectIndex(nextIndex);
    }
  };

  return (
    <div
      role="radiogroup"
      aria-label={label}
      className="flex items-center gap-0.5 rounded-md bg-content/5 p-0.5"
    >
      {values.map((entry, index) => {
        const selected = value === entry;
        const tabIndex = selected || (activeIndex === -1 && index === 0) ? 0 : -1;
        return (
          <button
            key={String(entry)}
            ref={(el) => {
              buttonsRef.current[index] = el;
            }}
            type="button"
            role="radio"
            aria-checked={selected}
            tabIndex={tabIndex}
            onClick={() => onChange(entry)}
            onKeyDown={(event) => handleKeyDown(event, index)}
            className={`grid min-h-6 min-w-6 place-items-center rounded-[5px] px-1 text-[11px] leading-none tabular-nums ${
              selected
                ? "bg-selection-hover font-medium text-content"
                : "text-content/45 hover:bg-content/8 hover:text-content"
            }`}
          >
            {formatValue ? formatValue(entry) : entry}
          </button>
        );
      })}
    </div>
  );
}
