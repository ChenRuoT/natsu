import { useEffect, useRef, useState } from "react";
import { KeyboardAvoidingView, Modal, Pressable, ScrollView, Text, TextInput, View } from "react-native";

import { useLocale, useT } from "@/i18n/i18n";
import { themedStyles } from "@/ui/theme";

/** Android's Alert has no text input. Mount once per selected list row,
 * outside the recycled cells, so reordering the list cannot retarget a draft. */
export function SessionRenameDialog({
  title,
  onFinish,
}: {
  title: string;
  onFinish: (title?: string) => void;
}) {
  const locale = useLocale();
  const t = useT();
  const styles = useStyles();
  const [value, setValue] = useState(title);
  const finished = useRef(false);
  const input = useRef<TextInput>(null);
  const focus = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(focus.current), []);
  const finish = (name?: string) => {
    if (finished.current) return;
    finished.current = true;
    clearTimeout(focus.current);
    onFinish(name);
  };
  const disabled = !value.trim() || value.trim() === title;
  const submit = () => {
    if (!disabled) finish(value.trim());
  };
  return (
    <Modal
      transparent
      visible
      animationType="fade"
      onRequestClose={() => finish()}
      // onShow can precede the dialog taking input focus. Android then
      // selects the text but rejects showSoftInput for the unfocused window.
      onShow={() => {
        clearTimeout(focus.current);
        focus.current = setTimeout(() => input.current?.focus(), 250);
      }}
    >
      <KeyboardAvoidingView
        behavior="padding"
        style={styles.backdrop}
        accessibilityLanguage={locale}
      >
        <ScrollView
          contentContainerStyle={styles.center}
          keyboardShouldPersistTaps="handled"
          showsVerticalScrollIndicator={false}
        >
          <View style={styles.dialog} accessibilityViewIsModal>
            <Text style={styles.heading} accessibilityRole="header">
              {t("sessions.useSessionActions.renameTitle")}
            </Text>
            <TextInput
              accessibilityLabel={t("sessions.sessionToolbar.sessionName")}
              style={styles.input}
              ref={input}
              selectTextOnFocus
              value={value}
              onChangeText={setValue}
              returnKeyType="done"
              onSubmitEditing={submit}
            />
            <View style={styles.buttons}>
              <Pressable style={styles.button} accessibilityRole="button" onPress={() => finish()}>
                <Text style={styles.cancel}>{t("sessions.useSessionActions.cancelButton")}</Text>
              </Pressable>
              <Pressable
                accessibilityRole="button"
                accessibilityState={{ disabled }}
                disabled={disabled}
                onPress={submit}
                style={styles.button}
              >
                <Text style={disabled ? styles.disabled : styles.submit}>
                  {t("sessions.useSessionActions.renameButton")}
                </Text>
              </Pressable>
            </View>
          </View>
        </ScrollView>
      </KeyboardAvoidingView>
    </Modal>
  );
}

const useStyles = themedStyles((colors) => ({
  backdrop: {
    flex: 1,
    backgroundColor: "rgba(0,0,0,0.4)",
  },
  center: {
    flexGrow: 1,
    justifyContent: "center",
    alignItems: "center",
    padding: 24,
  },
  dialog: {
    width: "100%",
    maxWidth: 440,
    borderRadius: 20,
    padding: 20,
    gap: 16,
    backgroundColor: colors.sheet,
  },
  heading: { color: colors.content, fontSize: 17, fontWeight: "700" },
  input: {
    minHeight: 48,
    color: colors.content,
    backgroundColor: colors.fill,
    borderRadius: 8,
    paddingHorizontal: 12,
    fontSize: 16,
  },
  buttons: { flexDirection: "row", flexWrap: "wrap", justifyContent: "flex-end", gap: 8 },
  button: { minHeight: 48, minWidth: 48, justifyContent: "center", paddingHorizontal: 12 },
  cancel: { color: colors.content, fontSize: 16 },
  disabled: { color: colors.muted, fontSize: 16 },
  submit: { color: colors.accent, fontSize: 16, fontWeight: "600" },
}));
