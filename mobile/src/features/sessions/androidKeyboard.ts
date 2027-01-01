import { useCallback, useEffect, useRef, type RefObject } from "react";
import { AppState, Dimensions, Keyboard, findNodeHandle, type TextInput } from "react-native";
import type { SharedValue } from "react-native-reanimated";

import { keyboardWindow } from "@/features/connection/nativeLink";

export type KeyboardCover = { lift: number; measuring: boolean };

// Read the current window only at lifecycle boundaries and after transitions.
// A controller event can be missing, late, or for a previous screen. Equally,
// a retained route may still have a real keyboard on return.
export function useAndroidKeyboardWindow(
  composerId: string,
  scene: string | null | undefined,
  owner: RefObject<TextInput | null> | undefined,
  offset: number,
  motion: SharedValue<number>,
  height: SharedValue<number>,
  progress: SharedValue<number>,
  settledHeight: SharedValue<number>,
  ownerTag: SharedValue<number>,
  owned: SharedValue<boolean>,
  report?: (value: number | null) => void,
) {
  const repair = useRef<((delay: number) => void) | null>(null);
  useEffect(() => {
    const sample = keyboardWindow;
    if (!sample || scene === null) return;
    let epoch = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let active = AppState.currentState !== "background";
    let focused = true;
    const invalidate = () => {
      epoch++;
      clearTimeout(timer);
    };
    const schedule = (delay: number) => {
      invalidate();
      if (!active || !focused) return;
      report?.(null);
      const ticket = epoch;
      const before = motion.get();
      timer = setTimeout(async () => {
        if (ticket !== epoch) return;
        // Don't interrupt a real drag or animation, even when it has no end.
        if (before !== motion.get()) return schedule(80);
        const state = await sample(composerId).catch(() => null);
        if (ticket !== epoch) return;
        if (before !== motion.get()) return schedule(80);
        if (!state || state.width <= 0 || state.height <= 0) {
          // A window can briefly lose focus while a system sheet is leaving.
          // Retain its last animation value until the next lifecycle event.
          report?.(Math.max(0, height.get() - offset * progress.get()));
          return;
        }
        const tag = owner ? findNodeHandle(owner.current) ?? -1 : -1;
        if (owner) ownerTag.set(tag);
        const matches = owner ? tag !== -1 && state.target === tag : scene === undefined || state.composer;
        // Natsu draws edge to edge. As in KeyboardProvider the IME inset
        // already includes navigation. A floating IME may cover no bottom area.
        const overlap = state.visible && matches ? Math.min(state.height, Math.max(0, state.bottom)) : 0;
        owned.set(matches);
        settledHeight.set(overlap);
        height.set(overlap);
        progress.set(overlap > 0 ? 1 : 0);
        report?.(Math.max(0, overlap - offset));
      }, delay);
    };
    repair.current = schedule;
    const settle = () => schedule(64);
    const subscriptions = [
      AppState.addEventListener("change", status => {
        active = status === "active";
        if (active) focused = true;
        settle();
      }),
      AppState.addEventListener("blur", () => { focused = false; invalidate(); }),
      AppState.addEventListener("focus", () => { focused = true; settle(); }),
      Dimensions.addEventListener("change", settle),
      Keyboard.addListener("keyboardDidShow", settle),
      Keyboard.addListener("keyboardDidHide", settle),
    ];
    settle();
    return () => {
      invalidate();
      repair.current = null;
      subscriptions.forEach(subscription => subscription.remove());
    };
  }, [composerId, scene, owner, offset, motion, height, progress, settledHeight, ownerTag, owned, report]);
  return useCallback((delay: number) => repair.current?.(delay), []);
}
