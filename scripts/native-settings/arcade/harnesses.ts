/** Providers whose logos the games show as pickups. */
export const HARNESSES = [
  "claude",
  "codex",
  "cursor",
  "grok",
  "opencode",
  "pi",
  "omp",
  "fx",
  "hermes",
  "antigravity",
  "devin",
] as const;
export type HarnessId = (typeof HARNESSES)[number];
