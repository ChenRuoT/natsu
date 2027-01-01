import { useCallback, useEffect, useRef, type ReactNode, type RefObject } from "react";
import {
  AccessibilityInfo,
  Platform,
  Modal,
  Pressable,
  View,
  type ModalProps,
  type StyleProp,
  type ViewStyle,
} from "react-native";

import { useLocale } from "@/i18n/i18n";

const BACKDROP_FILL: ViewStyle = {
  position: "absolute",
  top: 0,
  right: 0,
  bottom: 0,
  left: 0,
};

export type AccessibleModalProps = Pick<
  ModalProps,
  | "visible"
  | "animationType"
  | "transparent"
  | "statusBarTranslucent"
  | "onRequestClose"
> & {
  returnFocusRef?: RefObject<View | null>;
  /** Keeps screen-reader focus contained inside the modal content. Defaults to true. */
  accessibilityViewIsModal?: boolean;
  /** BCP 47 language tag for screen readers inside the modal. Defaults to the active app locale. */
  accessibilityLanguage?: string;
  /** Outer overlay container style for transparent dialogs or sheets. */
  overlayStyle?: StyleProp<ViewStyle>;
  /** Modal content container style; receives `accessibilityViewIsModal`. */
  contentStyle?: StyleProp<ViewStyle>;
  /** When set, renders a labeled backdrop close button behind the modal content. */
  backdropAccessibilityLabel?: string;
  /** Style for the optional backdrop button (defaults to absolute fill). */
  backdropStyle?: StyleProp<ViewStyle>;
  /** Handler for tapping the optional backdrop (defaults to `onRequestClose`). */
  onBackdropPress?: () => void;
  children: ReactNode;
};

/**
 * Shared modal wrapper that enforces `accessibilityViewIsModal` on its content
 * container so VoiceOver and TalkBack keep focus inside active dialogs and
 * full-screen overlays until dismissed.
 */
export function AccessibleModal({
  visible,
  returnFocusRef,
  animationType,
  transparent,
  statusBarTranslucent,
  onRequestClose,
  accessibilityViewIsModal = true,
  accessibilityLanguage,
  overlayStyle,
  contentStyle,
  backdropAccessibilityLabel,
  backdropStyle,
  onBackdropPress,
  children,
}: AccessibleModalProps) {
  // iOS keeps the native modal up through its dismissal animation.
  // Android removes its Dialog on commit and does not emit onDismiss.
  const wasOpen = useRef(false);
  const restoreFocus = useCallback(() => {
    if (visible || !wasOpen.current) return;
    wasOpen.current = false;
    const trigger = returnFocusRef?.current;
    if (trigger) AccessibilityInfo.sendAccessibilityEvent(trigger, "focus");
  }, [visible, returnFocusRef]);
  useEffect(() => {
    if (visible) wasOpen.current = true;
    else if (wasOpen.current && Platform.OS === "android") {
      const frame = requestAnimationFrame(restoreFocus);
      return () => cancelAnimationFrame(frame);
    }
  }, [visible, restoreFocus]);

  const locale = useLocale();
  const resolvedLanguage = accessibilityLanguage ?? locale;
  const hasOverlay = overlayStyle !== undefined || !!backdropAccessibilityLabel;
  const content = (
    <View
      accessibilityViewIsModal={accessibilityViewIsModal}
      accessibilityLanguage={hasOverlay ? undefined : resolvedLanguage}
      style={contentStyle}
    >
      {children}
    </View>
  );

  return (
    <Modal
      visible={visible}
      onDismiss={restoreFocus}
      animationType={animationType}
      transparent={transparent}
      statusBarTranslucent={statusBarTranslucent}
      onRequestClose={onRequestClose}
    >
      {hasOverlay ? (
        <View style={overlayStyle} accessibilityLanguage={resolvedLanguage}>
          {backdropAccessibilityLabel ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={backdropAccessibilityLabel}
              onPress={onBackdropPress ?? onRequestClose}
              style={backdropStyle ?? BACKDROP_FILL}
            />
          ) : null}
          {content}
        </View>
      ) : (
        content
      )}
    </Modal>
  );
}
