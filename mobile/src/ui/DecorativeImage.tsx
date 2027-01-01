import { Image, type ImageProps, View, type ViewProps } from "react-native";

/**
 * React Native equivalent of WCAG 2.2 SC 1.1.1 Techniques H67 and C9 for a
 * single purely decorative image or graphic leaf.
 */
export const DECORATIVE_IMAGE_PROPS = {
  accessible: false,
  accessibilityElementsHidden: true,
  importantForAccessibility: "no",
} as const;

/**
 * Hides a multi-layer decorative container and all of its descendants from
 * VoiceOver (iOS) and TalkBack (Android).
 */
export const DECORATIVE_CONTAINER_PROPS = {
  accessible: false,
  accessibilityElementsHidden: true,
  importantForAccessibility: "no-hide-descendants",
} as const;

/** An `<Image>` that assistive technology skips on both iOS and Android. */
export function DecorativeImage(props: ImageProps) {
  return <Image {...props} {...DECORATIVE_IMAGE_PROPS} />;
}

/** A `<View>` container whose decorative layers are hidden from assistive tech. */
export function DecorativeView(props: ViewProps) {
  return <View {...props} {...DECORATIVE_CONTAINER_PROPS} />;
}
