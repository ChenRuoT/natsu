import { View } from "react-native";

import { MonoStatusBadge, type MonoStatus } from "@/ui/StatusIndicator";
import { themedStyles } from "@/ui/theme";

import { BULB, PIXEL_GRID, pixelLayers, pixelOffset, type PixelRect } from "./pixelMascots";
import { useFrameToggle } from "./useFrameToggle";

/** What a mascot's agent is doing, as on desktop. */
export type MascotStatus = MonoStatus;

function Rects({ rects, unit }: { rects: readonly PixelRect[]; unit: number }) {
  return (
    <>
      {rects.map(({ x, y, w, h, fill }, i) => (
        <View
          key={i}
          style={{
            position: "absolute",
            left: x * unit,
            top: y * unit,
            width: w * unit,
            height: h * unit,
            backgroundColor: fill,
          }}
        />
      ))}
    </>
  );
}

/**
 * Shaded pixel mascot used for monos, the native take on the desktop PixelMascot.
 * Drawn with Views from the same rects, so there is no SVG dependency. Swaps
 * frames while working and shows the bulb when the mono needs you.
 */
export function PixelMascot({
  name,
  color,
  status = "idle",
  size = 22,
  centered = false,
}: {
  name: string;
  color: string;
  status?: MascotStatus;
  size?: number;
  /** Centres the figure itself in its square, as a picker's tiles want. */
  centered?: boolean;
}) {
  const talking = useFrameToggle(status === "working");
  const layers = pixelLayers(name, color, talking);
  const unit = size / PIXEL_GRID;
  const offset = centered ? pixelOffset(name) : { x: 0, y: 0 };

  return (
    <View style={{ width: size, height: size }} accessibilityElementsHidden>
      <View style={{ position: "absolute", left: offset.x * unit, top: offset.y * unit, width: size, height: size }}>
        <Rects rects={layers.body} unit={unit} />
        <Rects rects={layers.open} unit={unit} />
      </View>
      {status === "needs-you" ? (
        <View style={{ position: "absolute", left: 12.5 * unit, top: -2.5 * unit }}>
          <Rects rects={BULB} unit={unit} />
        </View>
      ) : null}
    </View>
  );
}

/** Mascot plus the desktop's status badge in the top-right corner. */
export function MonoMascot({
  name,
  color,
  status = "idle",
  size = 22,
}: {
  name: string;
  color: string;
  status?: MascotStatus;
  size?: number;
}) {
  const styles = useStyles();
  return (
    <View style={{ width: size, height: size }}>
      <PixelMascot name={name} color={color} status={status} size={size} />
      <MonoStatusBadge status={status} color={color} size={9} style={styles.badge} />
    </View>
  );
}

const useStyles = themedStyles(() => ({
  badge: {
    position: "absolute",
    top: -2,
    right: -2,
  },
}));
