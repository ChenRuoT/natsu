import { Text, type TextProps } from "react-native";

import { themedStyles } from "./theme";

/** Semantic section heading for settings and profile screens. */
export function SectionHeading({ style, ...props }: TextProps) {
  const styles = useStyles();
  return <Text accessibilityRole="header" {...props} style={[styles.heading, style]} />;
}

const useStyles = themedStyles((colors) => ({
  heading: {
    color: colors.muted,
    fontSize: 15,
  },
}));
