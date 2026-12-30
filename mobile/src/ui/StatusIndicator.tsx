import { View, type StyleProp, type ViewStyle } from "react-native";

import type { MessageKey } from "@/i18n/i18n";
import { useColors, withAlpha } from "@/ui/theme";

/** What a Mono agent is doing, matching desktop GPUI's `MonoStatus`. */
export type MonoStatus = "idle" | "working" | "needs-you";

/** Distinct non-colour geometry rendered for each Mono status (WCAG 1.4.1). */
export type MonoStatusShape = "solid" | "alert" | "ring";

export function monoStatusShape(status: MonoStatus): MonoStatusShape {
  switch (status) {
    case "working":
      return "solid";
    case "needs-you":
      return "alert";
    default:
      return "ring";
  }
}

export function monoStatusLabelKey(status: MonoStatus): MessageKey {
  switch (status) {
    case "working":
      return "workspace.workspacePicker.monoWorking";
    case "needs-you":
      return "workspace.workspacePicker.monoNeedsYou";
    default:
      return "workspace.workspacePicker.monoIdle";
  }
}

/**
 * Compact Mono status badge combining colour with distinct shapes/outlines so
 * states remain distinguishable in grayscale:
 * - `working`: solid filled circle in the Mono's colour
 * - `needs-you`: rounded-square accent alert badge with a crisp `!` mark
 * - `idle`: hollow outlined ring
 */
export function MonoStatusBadge({
  status = "idle",
  color,
  cutoutColor,
  size = 9,
  style,
}: {
  status?: MonoStatus;
  color: string;
  cutoutColor?: string;
  size?: number;
  style?: StyleProp<ViewStyle>;
}) {
  const colors = useColors();
  const cutout = cutoutColor ?? colors.drawer;
  const shape = monoStatusShape(status);

  if (shape === "solid") {
    return (
      <View
        testID="mono-status-working"
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        style={[
          {
            width: size,
            height: size,
            borderRadius: size / 2,
            borderWidth: 1,
            borderColor: cutout,
            backgroundColor: color,
          },
          style,
        ]}
      />
    );
  }

  if (shape === "alert") {
    const stroke = Math.max(1.25, Math.min(2, size * 0.18));
    const barHeight = Math.max(2.2, Math.min(4, size * 0.34));
    const gap = Math.max(0.75, Math.min(1.5, size * 0.08));
    return (
      <View
        testID="mono-status-needs-you"
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        style={[
          {
            width: size,
            height: size,
            borderRadius: Math.max(1.5, Math.min(3, size * 0.25)),
            borderWidth: 1,
            borderColor: cutout,
            backgroundColor: colors.accent,
            alignItems: "center",
            justifyContent: "center",
            gap,
          },
          style,
        ]}
      >
        <View
          style={{
            width: stroke,
            height: barHeight,
            borderRadius: stroke / 2,
            backgroundColor: colors.inverse,
          }}
        />
        <View
          style={{
            width: stroke,
            height: stroke,
            borderRadius: stroke / 2,
            backgroundColor: colors.inverse,
          }}
        />
      </View>
    );
  }

  return (
    <View
      testID="mono-status-idle"
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      style={[
        {
          width: size,
          height: size,
          borderRadius: size / 2,
          borderWidth: 1.5,
          borderColor: withAlpha(colors.content, 0.45),
          backgroundColor: cutout,
        },
        style,
      ]}
    />
  );
}

/**
 * Accessible radio indicator primitive:
 * - unselected: hollow outlined ring
 * - selected: accent-bordered ring with a solid inner dot
 */
export function RadioIndicator({
  selected,
  size = 14,
  style,
}: {
  selected: boolean;
  size?: number;
  style?: StyleProp<ViewStyle>;
}) {
  const colors = useColors();
  const inner = Math.max(4, Math.round(size * 0.5));
  return (
    <View
      testID={selected ? "radio-indicator-selected" : "radio-indicator-unselected"}
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      style={[
        {
          width: size,
          height: size,
          borderRadius: size / 2,
          borderWidth: 1.5,
          borderColor: selected ? colors.accent : withAlpha(colors.content, 0.35),
          alignItems: "center",
          justifyContent: "center",
        },
        style,
      ]}
    >
      {selected ? (
        <View
          style={{
            width: inner,
            height: inner,
            borderRadius: inner / 2,
            backgroundColor: colors.accent,
          }}
        />
      ) : null}
    </View>
  );
}
