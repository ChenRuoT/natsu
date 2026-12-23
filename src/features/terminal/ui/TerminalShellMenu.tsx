import { useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { Check } from "../../../shared/ui/icons";
import { useT } from "../../../shared/i18n/i18n";
import { Popover } from "../../../shared/ui/Popover";
import { TERMINAL_SHELLS, type TerminalShell } from "../model/terminalShell";
import { ShellIcon } from "./ShellIcon";

type Props = {
  x: number;
  y: number;
  /** The shell new terminals open with, marked with a check. */
  current: TerminalShell;
  /** Open one terminal in this shell. */
  onOpen: (shell: TerminalShell) => void;
  /** Open one in this shell and make it the default. */
  onSetDefault: (shell: TerminalShell) => void;
  onClose: () => void;
};

/**
 * The right-click menu on a terminal's + button. Rows follow the model
 * picker: click opens a terminal, right click also makes the shell the default.
 */
export function TerminalShellMenu({
  x,
  y,
  current,
  onOpen,
  onSetDefault,
  onClose,
}: Props) {
  const t = useT();
  const [active, setActive] = useState(() =>
    Math.max(
      0,
      TERMINAL_SHELLS.findIndex((shell) => shell.id === current),
    ),
  );

  const onKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    const last = TERMINAL_SHELLS.length - 1;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActive((index) => (index >= last ? 0 : index + 1));
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setActive((index) => (index <= 0 ? last : index - 1));
    } else if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      onOpen(TERMINAL_SHELLS[active].id);
    } else if (
      event.key === "ContextMenu" ||
      (event.shiftKey && event.key === "F10")
    ) {
      event.preventDefault();
      onSetDefault(TERMINAL_SHELLS[active].id);
    }
  };

  return (
    <Popover
      anchor={{ x, y }}
      width={200}
      autoFocus
      onDismiss={onClose}
      role="menu"
      aria-label={t("terminal.shellMenu.label")}
      aria-activedescendant={`terminal-shell-${TERMINAL_SHELLS[active].id}`}
      tabIndex={-1}
      onKeyDown={onKeyDown}
      onContextMenu={(event) => event.preventDefault()}
      className="p-1 font-sans"
    >
      <div className="px-2 pb-1 pt-1.5 text-[11px] leading-none text-content-muted">
        {t("terminal.shellMenu.defaultHint")}
      </div>
      {TERMINAL_SHELLS.map((shell, index) => (
        <button
          key={shell.id}
          id={`terminal-shell-${shell.id}`}
          type="button"
          role="menuitemradio"
          aria-checked={shell.id === current}
          onMouseDown={(event) => event.preventDefault()}
          onMouseEnter={() => setActive(index)}
          onClick={() => onOpen(shell.id)}
          onContextMenu={(event) => {
            event.preventDefault();
            event.stopPropagation();
            onSetDefault(shell.id);
          }}
          className={`flex h-9 w-full items-center gap-2 rounded-lg px-2 text-left text-[13px] ${
            index === active
              ? "bg-selection text-content"
              : "text-content hover:bg-content/5"
          }`}
        >
          <ShellIcon shell={shell.id} className="size-4 text-content/70" />
          <span className="min-w-0 flex-1 truncate">{shell.label}</span>
          {shell.id === current ? (
            <Check className="size-3.5 shrink-0" strokeWidth={2.25} />
          ) : null}
        </button>
      ))}
    </Popover>
  );
}
