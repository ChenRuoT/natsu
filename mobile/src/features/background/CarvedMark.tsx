import MaskedView from "@react-native-masked-view/masked-view";
import { StyleSheet } from "react-native";

import { NATSU_MARK, NATSU_MARK_INVERSE } from "@/ui/brand";
import { DecorativeImage, DecorativeView } from "@/ui/DecorativeImage";

/**
 * The Natsu mark cut into the background image, lit from above: a darker
 * floor where it is cut, a shadow under its top edges, and a faint light along
 * its bottom edges. The mark's own translucency sets how deep each part goes.
 */
export function CarvedMark({ size }: { size: number }) {
  const box = { width: size, height: size };
  return (
    <DecorativeView style={box} accessibilityIgnoresInvertColors>
      {/* The lower lip of the cut catches the light, just below the mark. */}
      <DecorativeImage
        source={NATSU_MARK}
        tintColor="#ffffff"
        style={[StyleSheet.absoluteFill, styles.rim]}
      />
      <DecorativeImage
        source={NATSU_MARK}
        tintColor="#000000"
        style={[StyleSheet.absoluteFill, styles.floor]}
      />
      {/* Everything outside the mark, shifted down and blurred, seen only
          through the mark: the shadow its top edges cast into it. */}
      <MaskedView
        style={StyleSheet.absoluteFill}
        maskElement={<DecorativeImage source={NATSU_MARK} style={box} />}
      >
        <DecorativeImage
          source={NATSU_MARK_INVERSE}
          tintColor="#000000"
          blurRadius={2}
          style={[StyleSheet.absoluteFill, styles.shadow]}
        />
      </MaskedView>
    </DecorativeView>
  );
}

const styles = StyleSheet.create({
  rim: {
    opacity: 0.18,
    transform: [{ translateY: 1.5 }],
  },
  floor: {
    opacity: 0.45,
  },
  shadow: {
    opacity: 0.8,
    transform: [{ translateY: 3 }],
  },
});
