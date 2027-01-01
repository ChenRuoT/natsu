import * as Haptics from "expo-haptics";
import { router, Stack } from "expo-router";
import { usePreventRemove } from "expo-router/react-navigation";
import { useEffect, useRef, useState } from "react";
import {
  ActivityIndicator,
  Pressable,
  ScrollView,
  Text,
  TextInput,
  View,
} from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { useConnectionActions, useConnectionState } from "@/features/connection/ConnectionProvider";
import { PixelMascot } from "@/features/mascots/PixelMascot";
import { PIXEL_MASCOT_NAMES } from "@/features/mascots/pixelMascots";
import { SWATCHES, SWATCH_NAMES } from "@/features/workspace/monoLook";
import { finishMonoCreation, pendingMonoCreation } from "@/features/workspace/monoCreation";
import { monoCreated } from "@/features/workspace/newMono";
import { HeaderBlur, HeaderButton } from "@/features/files/codeScreen";
import { useT } from "@/i18n/i18n";
import { GradualBlur } from "@/ui/GradualBlur";
import { pillLayout } from "@/ui/pills";
import { StatusMessage } from "@/ui/StatusAnnouncement";
import { radii, themedStyles, useColors, useScheme } from "@/ui/theme";

const COLUMNS = 5;
const TILE_GAP = 8;
const BUTTON_HEIGHT = 54;
/** How far the blur under the Create button keeps fading above it. */
const FOOT_FADE = 24;

const pick = <T,>(items: readonly T[]) => items[Math.floor(Math.random() * items.length)];

// A new Mono, made in one go as a messaging app makes a contact: its look
// picked here, a name given, then Create makes it on the desktop with that
// look and opens its chat. Opened from + on the Mono list and in the drawer.
export default function NewMonoScreen() {
  const { pairing } = useConnectionState();
  const owner = pairing?.desktop.fingerprint ?? "";
  return <MonoForm key={owner} owner={owner} />;
}

function MonoForm({ owner }: { owner: string }) {
  const { pairing, selection } = useConnectionState();
  const { isCurrent, command, select, confirmMono } = useConnectionActions();
  const job = pendingMonoCreation(owner);
  const insets = useSafeAreaInsets();
  const styles = useStyles();
  const colors = useColors();
  const scheme = useScheme();
  const t = useT();
  const [name, setName] = useState(() => job?.look.name ?? "");
  // A fresh look each time, for the user to keep or change.
  const [mascot, setMascot] = useState(() => job?.look.mascot ?? pick(PIXEL_MASCOT_NAMES));
  const [color, setColor] = useState(() => job?.look.color ?? pick(SWATCHES));
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState("");
  const [completed, setCompleted] = useState<string>();
  const submitting = useRef(false);
  const locked = creating || !!completed || (!!job && job.stage !== "configure");
  usePreventRemove(creating, () => {});
  useEffect(() => {
    if (!completed || creating || !submitting.current) return;
    submitting.current = false;
    void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
    router.back();
    monoCreated(completed);
  }, [completed, creating]);
  // Five square tiles to a row, sized to the grid's width.
  const [gridWidth, setGridWidth] = useState(0);
  const [footHeight, setFootHeight] = useState(0);
  const footerSpace = Math.max(footHeight, BUTTON_HEIGHT + Math.max(insets.bottom, 16) + 12);
  const tile = gridWidth > 0 ? Math.floor((gridWidth - TILE_GAP * (COLUMNS - 1)) / COLUMNS) : 0;
  const ready = !!owner && name.trim().length > 0 && !creating && !completed;
  const action = job?.stage === "verify" ? t("app.monoNew.verify")
    : job ? t("app.monoNew.retry") : t("app.monoNew.create");
  const problem = job?.stage === "verify" ? t("app.monoNew.unknown")
    : job?.stage === "configure" ? t("app.monoNew.configureFailed")
    : job?.stage === "select" ? t("app.monoNew.selectFailed")
    : job?.stage === "refresh" ? t("app.monoNew.refreshFailed")
    : error ? t("app.monoNew.createFailedTitle") : "";

  const create = async () => {
    if (!ready || submitting.current) return;
    submitting.current = true;
    setCreating(true);
    setError("");
    let id: string | undefined;
    try {
      id = await finishMonoCreation(
        { pairing, selection, isCurrent, command, select, confirmMono },
        { name: name.trim(), mascot, color },
      );
      if (id) setCompleted(id);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      if (!id) submitting.current = false;
      setCreating(false);
    }
  };

  return (
    <View style={styles.container}>
      <ScrollView
        // Clear of the native header, which it scrolls under.
        contentInsetAdjustmentBehavior="automatic"
        contentContainerStyle={[
          styles.content,
          { paddingBottom: footerSpace + 20 },
        ]}
        keyboardShouldPersistTaps="handled"
        keyboardDismissMode="on-drag"
        showsVerticalScrollIndicator={false}
      >
        <View style={styles.preview}>
          <PixelMascot name={mascot} color={color} size={120} centered />
        </View>

        {!creating && !completed && problem ? (
          <StatusMessage style={styles.error}>
            {[problem, error].filter(Boolean).join("\n")}
          </StatusMessage>
        ) : null}
        <TextInput
          value={name}
          onChangeText={(value) => { if (!submitting.current && !locked) setName(value); }}
          maxLength={40}
          placeholder={t("app.monoNew.namePlaceholder")}
          placeholderTextColor={colors.muted}
          keyboardAppearance={scheme}
          returnKeyType="done"
          onSubmitEditing={() => void create()}
          editable={!locked}
          accessibilityState={{ disabled: locked }}
          accessibilityLabel={t("app.monoNew.namePlaceholder")}
          style={styles.input}
        />

        <View
          style={styles.grid}
          onLayout={(event) => setGridWidth(event.nativeEvent.layout.width)}
        >
          {tile > 0 &&
            PIXEL_MASCOT_NAMES.map((option) => {
              const selected = option === mascot;
              return (
                <Pressable
                  key={option}
                  accessibilityRole="radio"
                  accessibilityLabel={option}
                  accessibilityState={{ checked: selected, disabled: locked }}
                  disabled={locked}
                  onPress={() => {
                    if (selected || submitting.current || locked) return;
                    void Haptics.selectionAsync();
                    setMascot(option);
                  }}
                  style={[
                    styles.tile,
                    { width: tile, height: tile },
                    selected && { borderColor: colors.muted },
                  ]}
                >
                  <PixelMascot name={option} color={color} size={Math.round(tile * 0.6)} centered />
                </Pressable>
              );
            })}
        </View>

        <View style={styles.swatches}>
          {SWATCHES.map((swatch) => {
            const selected = swatch === color;
            return (
              <Pressable
                key={swatch}
                accessibilityRole="radio"
                accessibilityLabel={t(SWATCH_NAMES[swatch])}
                accessibilityState={{ checked: selected, disabled: locked }}
                disabled={locked}
                onPress={() => {
                  if (selected || submitting.current || locked) return;
                  void Haptics.selectionAsync();
                  setColor(swatch);
                }}
                style={[styles.ring, selected && { borderColor: colors.muted }]}
              >
                <View style={[styles.dot, { backgroundColor: swatch }]} />
              </Pressable>
            );
          })}
        </View>
      </ScrollView>

      {/* The native header, transparent over the sheet as Settings' is,
          with close on the left. */}
      <Stack.Screen
        options={{
          title: t("app.monoNew.title"),
          gestureEnabled: !creating,
          headerLeft: () => creating ? null : (
            <HeaderButton icon="close" label={t("app.monoNew.close")} onPress={() => router.back()} />
          ),
        }}
      />

      {/* The same gradual blur under the header as every sheet, and one
          under the Create button for the content scrolling past it. */}
      <HeaderBlur color={colors.sheet} />
      <GradualBlur
        edge="bottom"
        height={footerSpace + FOOT_FADE}
        color={colors.sheet}
      />

      <View
        style={[styles.foot, { paddingBottom: Math.max(insets.bottom, 16) }]}
        onLayout={(event) => {
          const next = Math.ceil(event.nativeEvent.layout.height);
          setFootHeight((prev) => (prev === next ? prev : next));
        }}
      >
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={action}
          accessibilityState={{ disabled: !ready, busy: creating }}
          disabled={!ready}
          onPress={() => void create()}
          style={({ pressed }) => [
            styles.button,
            { backgroundColor: ready ? colors.content : colors.surface },
            pressed && styles.pressed,
          ]}
        >
          {creating ? (
            <ActivityIndicator color={colors.background} />
          ) : (
            <Text style={[styles.buttonLabel, { color: ready ? colors.background : colors.muted }]}>
              {action}
            </Text>
          )}
        </Pressable>
      </View>
    </View>
  );
}

const useStyles = themedStyles((colors) => ({
  error: { color: colors.deletions, fontSize: 15, lineHeight: 21 },
  container: {
    flex: 1,
    backgroundColor: colors.sheet,
  },
  content: {
    paddingHorizontal: 20,
    gap: 28,
  },
  preview: {
    alignItems: "center",
    paddingTop: 20,
  },
  input: {
    minHeight: 56,
    paddingVertical: 12,
    textAlignVertical: "center",
    borderRadius: radii.card,
    borderCurve: "continuous",
    backgroundColor: colors.surface,
    color: colors.content,
    fontSize: 20,
    textAlign: "center",
    paddingHorizontal: 16,
  },
  grid: {
    flexDirection: "row",
    flexWrap: "wrap",
    gap: TILE_GAP,
  },
  tile: {
    alignItems: "center",
    justifyContent: "center",
    borderRadius: 16,
    borderCurve: "continuous",
    borderWidth: 2,
    borderColor: "transparent",
  },
  swatches: {
    flexDirection: "row",
    flexWrap: "wrap",
    justifyContent: "center",
    gap: 6,
  },
  ring: {
    width: 48,
    height: 48,
    borderRadius: 24,
    borderWidth: 2,
    borderColor: "transparent",
    alignItems: "center",
    justifyContent: "center",
  },
  dot: {
    width: 30,
    height: 30,
    borderRadius: 15,
  },
  foot: {
    position: "absolute",
    left: 0,
    right: 0,
    bottom: 0,
    paddingHorizontal: 24,
    paddingTop: 12,
  },
  button: {
    ...pillLayout(BUTTON_HEIGHT, 12),
    borderCurve: "continuous",
    alignItems: "center",
    paddingHorizontal: 20,
  },
  buttonLabel: {
    fontSize: 17,
    fontWeight: "600",
  },
  pressed: {
    opacity: 0.8,
  },
}));
