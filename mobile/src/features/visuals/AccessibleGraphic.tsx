import type { ReactNode } from "react";
import {
  type AccessibilityRole,
  type AccessibilityValue,
  type LayoutChangeEvent,
  type StyleProp,
  View,
  type ViewStyle,
} from "react-native";

export type AccessibleGraphicProps = {
  accessibilityLabel: string;
  accessibilityRole?: AccessibilityRole;
  accessibilityValue?: AccessibilityValue;
  style?: StyleProp<ViewStyle>;
  innerStyle?: StyleProp<ViewStyle>;
  onLayout?: (event: LayoutChangeEvent) => void;
  children: ReactNode;
};

/**
 * Exposes an SVG chart or vector graphic as one accessible element with a
 * localized summary while hiding its internal SVG primitives and axis ticks
 * from VoiceOver and TalkBack.
 */
export function AccessibleGraphic({
  accessibilityLabel,
  accessibilityRole = "image",
  accessibilityValue,
  style,
  innerStyle,
  onLayout,
  children,
}: AccessibleGraphicProps) {
  return (
    <View
      accessible={true}
      accessibilityRole={accessibilityRole}
      accessibilityLabel={accessibilityLabel}
      accessibilityValue={accessibilityValue}
      style={style}
      onLayout={onLayout}
    >
      <View
        importantForAccessibility="no-hide-descendants"
        accessibilityElementsHidden
        style={innerStyle}
      >
        {children}
      </View>
    </View>
  );
}
