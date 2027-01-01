import type { MessageKey } from "@/i18n/i18n";

/** The desktop's swatches for a Mono (COLORS_MONO). */
export const SWATCH_NAMES: Record<string, MessageKey> = {
  "#459cf7": "app.monoColor.blue",
  "#ea603e": "app.monoColor.redOrange",
  "#f4bf25": "app.monoColor.yellow",
  "#39c363": "app.monoColor.green",
  "#e45a9f": "app.monoColor.pink",
  "#b168d4": "app.monoColor.purple",
  "#37beb4": "app.monoColor.teal",
  "#ef8c39": "app.monoColor.orange",
  "#8b63e9": "app.monoColor.violet",
};
export const SWATCHES = Object.keys(SWATCH_NAMES);
