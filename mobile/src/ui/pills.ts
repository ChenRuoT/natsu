import type { ViewStyle } from "react-native";

import * as theme from "./theme";

/** Full capsule corner radius, reusing `radii.pill` from theme.ts. */
export const PILL_RADIUS =
  "radii" in theme && theme.radii?.pill ? theme.radii.pill : 999;

/**
 * Shared capsule layout primitive: scales smoothly under iOS Dynamic Type and
 * Android Font Scale without clipping text, while preserving pill rounding.
 */
export function pillLayout(minHeight: number, paddingVertical: number): ViewStyle {
  return {
    minHeight,
    paddingVertical,
    justifyContent: "center",
    borderRadius: PILL_RADIUS,
  };
}

/** Standard pill, badge, choice, action, and primary button base layouts. */
export const pillStyles = {
  badge: {
    ...pillLayout(20, 2),
    alignItems: "center",
  },
  compact: {
    ...pillLayout(22, 3),
    alignItems: "center",
  },
  choice: {
    ...pillLayout(30, 5),
    flexDirection: "row",
    alignItems: "center",
  },
  action: {
    ...pillLayout(34, 7),
    alignItems: "center",
  },
  primary: {
    ...pillLayout(50, 12),
    flexDirection: "row",
    alignItems: "center",
    borderCurve: "continuous",
  },
} as const satisfies Record<string, ViewStyle>;
