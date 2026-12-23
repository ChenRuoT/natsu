import { useEffect, useRef, useState, type ReactNode } from "react";
import { useT } from "../../../shared/i18n/i18n";
import {
  useRovingTabIndex,
  type RovingItemProps,
} from "../../../shared/hooks/useRovingTabIndex";

export type MarkdownViewMode = "preview" | "source";

const remembered = new Map<string, MarkdownViewMode>();

export function useMarkdownMode(
  key: string,
  fallback: MarkdownViewMode = "preview",
): [MarkdownViewMode, (mode: MarkdownViewMode) => void] {
  const [mode, setMode] = useState<MarkdownViewMode>(
    () => remembered.get(key) ?? fallback,
  );
  // A changed fallback applies to the next key, not the item already shown.
  const shownKey = useRef(key);

  useEffect(() => {
    if (shownKey.current === key) return;
    shownKey.current = key;
    setMode(remembered.get(key) ?? fallback);
  }, [key, fallback]);

  return [
    mode,
    (next) => {
      remembered.set(key, next);
      setMode(next);
    },
  ];
}

type ToggleProps = {
  mode: MarkdownViewMode;
  onChange: (mode: MarkdownViewMode) => void;
};

const MARKDOWN_MODES: readonly MarkdownViewMode[] = ["preview", "source"];

export function MarkdownModeToggle({ mode, onChange }: ToggleProps) {
  const t = useT();
  const roving = useRovingTabIndex({
    items: MARKDOWN_MODES,
    activeId: mode,
    onSelect: onChange,
    orientation: "horizontal",
  });
  return (
    <div
      role="tablist"
      aria-label={t("sessions.markdownModeToggle.viewLabel")}
      className="flex rounded-md border border-content/10 bg-content/10 p-0.5 backdrop-blur-md"
    >
      <ModeTab
        label={t("sessions.markdownModeToggle.preview")}
        selected={mode === "preview"}
        rovingProps={roving.getItemProps("preview")}
        onSelect={() => onChange("preview")}
      />
      <ModeTab
        label={t("sessions.markdownModeToggle.source")}
        selected={mode === "source"}
        rovingProps={roving.getItemProps("source")}
        onSelect={() => onChange("source")}
      />
    </div>
  );
}

function ModeTab({
  label,
  selected,
  onSelect,
  rovingProps,
}: {
  label: string;
  selected: boolean;
  onSelect: () => void;
  rovingProps?: RovingItemProps;
}) {
  return (
    <button
      type="button"
      role="tab"
      aria-selected={selected}
      {...rovingProps}
      className={`rounded px-2 py-0.5 font-sans text-[11px] focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent ${
        selected
          ? "bg-selection-strong text-content"
          : "text-content/45 hover:text-content/80"
      }`}
      onClick={onSelect}
    >
      {label}
    </button>
  );
}

type ShellProps = {
  mode: MarkdownViewMode;
  onModeChange: (mode: MarkdownViewMode) => void;
  preview: ReactNode;
  source: ReactNode;
  actions?: ReactNode;
};

export function MarkdownViewShell({
  mode,
  onModeChange,
  preview,
  source,
  actions,
}: ShellProps) {
  return (
    <div className="markdown-view-shell relative min-h-0 min-w-0 flex-1">
      <div className="markdown-view-actions pointer-events-none absolute right-2 z-20">
        <div className="pointer-events-auto flex items-center gap-1.5">
          {actions}
          <MarkdownModeToggle mode={mode} onChange={onModeChange} />
        </div>
      </div>
      <div
        data-markdown-view-active={mode === "preview" ? "" : undefined}
        className={
          mode === "preview"
            ? "absolute inset-0"
            : "pointer-events-none invisible absolute inset-0"
        }
      >
        {preview}
      </div>
      <div
        data-markdown-view-active={mode === "source" ? "" : undefined}
        className={
          mode === "source"
            ? "absolute inset-0"
            : "pointer-events-none invisible absolute inset-0"
        }
      >
        {source}
      </div>
    </div>
  );
}
