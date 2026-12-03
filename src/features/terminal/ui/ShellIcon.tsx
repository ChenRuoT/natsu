import type { TerminalShell } from "../model/terminalShell";

/**
 * Neutral stand-ins for the two shells. They follow `currentColor` like the
 * provider marks, and avoid the vendors' own logos.
 */
export function ShellIcon({
  shell,
  className = "size-4",
}: {
  shell: TerminalShell;
  className?: string;
}) {
  return (
    <svg
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.35}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
      className={`block ${className}`}
    >
      {shell === "cmd" ? (
        <>
          <rect x="1.75" y="2.75" width="12.5" height="10.5" rx="2" />
          <path d="M4.75 6.25 7 8.25l-2.25 2" />
          <path d="M8.5 10.25h2.75" />
        </>
      ) : (
        <>
          <path d="M4.6 2.75h9.4a.6.6 0 0 1 .58.75l-2.1 8.5a1.2 1.2 0 0 1-1.16.9H2.1a.6.6 0 0 1-.58-.75l2-8.2a1.2 1.2 0 0 1 1.08-1.2Z" />
          <path d="M5.9 6.4 8.1 8.4l-2.2 2" />
          <path d="M8.9 10.4h2.2" />
        </>
      )}
    </svg>
  );
}
