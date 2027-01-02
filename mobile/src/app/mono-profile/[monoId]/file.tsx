import * as Clipboard from "expo-clipboard";
import { useHeaderHeight } from "expo-router/react-navigation";
import { router, Stack, useLocalSearchParams, useNavigation } from "expo-router";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  Alert,
  Platform,
  Pressable,
  TextInput,
} from "react-native";
import { KeyboardAvoidingView } from "react-native-keyboard-controller";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { useConnectionActions, useConnectionState } from "@/features/connection/ConnectionProvider";
import { useOffline } from "@/features/connection/ConnectionNotice";
import { HeaderButton } from "@/features/files/codeScreen";
import {
  clearMonoFileDraft,
  getMonoFileDraft,
  setMonoFileDraft,
} from "@/features/workspace/monoFileDrafts";
import { t as tNow, useT, type MessageKey } from "@/i18n/i18n";
import { LoadingIndicator, StatusMessage } from "@/ui/StatusAnnouncement";
import { themedStyles, useColors, useScheme } from "@/ui/theme";

export type MonoFile = "soul" | "memory";

const TITLE_KEYS: Record<MonoFile, MessageKey> = {
  soul: "app.monoProfileFile.soulTitle",
  memory: "app.monoProfileFile.memoryTitle",
};
const PLACEHOLDER_KEYS: Record<MonoFile, MessageKey> = {
  soul: "app.monoProfileFile.soulPlaceholder",
  memory: "app.monoProfileFile.memoryPlaceholder",
};

// A Mono's soul or memory as Markdown, as the desktop's editor has them. It
// saves over the text it opened, so a change the Mono made meanwhile is never
// lost; leaving with changes intercepts navigation so a failed save never
// discards what the user wrote.
export default function MonoFileScreen() {
  const { monoId, file } = useLocalSearchParams<{
    monoId: string;
    file: MonoFile;
  }>();
  const { command } = useConnectionActions();
  const owner = useConnectionState().pairing?.desktop.fingerprint ?? "";
  const offline = useOffline();
  const navigation = useNavigation();
  const styles = useStyles();
  const colors = useColors();
  const scheme = useScheme();
  const headerHeight = useHeaderHeight();
  const t = useT();
  const { bottom } = useSafeAreaInsets();
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  // What was opened or last saved, and its hash: a save must match it on
  // the desktop. Mirrored in refs for beforeRemove interception.
  const input = useRef<TextInput>(null);
  const [base, setBase] = useState<{ text: string; hash: string } | null>(null);
  const opened = useRef(base);
  const latest = useRef(text);
  const savingRef = useRef(false);
  const allowLeaveRef = useRef(false);
  useEffect(() => {
    opened.current = base;
    latest.current = text;
  }, [base, text]);
  const title = t(TITLE_KEYS[file] ?? "app.monoProfileFile.fileTitle");

  const handleChangeText = useCallback((value: string) => {
    latest.current = value;
    setText(value);
  }, []);

  useEffect(() => {
    let cancelled = false;
    command<{ text: string; hash: string }>("mono.file", { monoId, file })
      .then((loaded) => {
        if (cancelled) return;
        opened.current = loaded;
        latest.current = loaded.text;
        setBase(loaded);
        setText(loaded.text);
        const stashed = getMonoFileDraft(owner, monoId, file);
        if (!stashed) return;
        if (stashed.text === loaded.text) {
          clearMonoFileDraft(owner, monoId, file);
          return;
        }
        Alert.alert(
          tNow("app.monoProfileFile.recoverDraftTitle"),
          tNow("app.monoProfileFile.recoverDraftMessage"),
          [
            {
              text: tNow("app.monoProfileFile.discardDraft"),
              style: "destructive",
              onPress: () => clearMonoFileDraft(owner, monoId, file),
            },
            {
              text: tNow("app.monoProfileFile.restoreDraft"),
              onPress: () => {
                latest.current = stashed.text;
                setText(stashed.text);
              },
            },
          ],
        );
      })
      .catch((reason: unknown) => {
        if (!cancelled) {
          setError(reason instanceof Error ? reason.message : String(reason));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [command, owner, monoId, file]);

  // Keep unsaved edits in the workspace-scoped memory cache so a forced
  // teardown that bypasses beforeRemove can still recover on next open.
  useEffect(() => {
    if (allowLeaveRef.current || text === null || base === null) return;
    if (text !== base.text) {
      setMonoFileDraft(owner, monoId, file, {
        text,
        baseHash: base.hash,
        baseText: base.text,
      });
    } else {
      clearMonoFileDraft(owner, monoId, file);
    }
  }, [base, file, monoId, owner, text]);

  const save = useCallback(async (): Promise<boolean> => {
    if (savingRef.current) return false;
    const from = opened.current;
    const next = latest.current;
    if (!from || next === null || next === from.text) return true;
    savingRef.current = true;
    setSaving(true);
    try {
      const { hash } = await command<{ hash: string }>("mono.saveFile", {
        monoId,
        file,
        text: next,
        expectedHash: from.hash,
      });
      opened.current = { text: next, hash };
      setBase(opened.current);
      if (latest.current === next) clearMonoFileDraft(owner, monoId, file);
      return true;
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  }, [command, owner, monoId, file]);

  const copyAll = useCallback(() => {
    const content = latest.current ?? "";
    void Clipboard.setStringAsync(content).catch((reason: unknown) =>
      Alert.alert(
        tNow("app.monoProfileFile.copyFailedTitle"),
        reason instanceof Error ? reason.message : String(reason),
      ),
    );
  }, []);

  const saveAndLeave = useCallback(
    function attempt(leave: () => void) {
      if (savingRef.current) return;
      save()
        .then((saved) => {
          if (!saved) return;
          allowLeaveRef.current = true;
          clearMonoFileDraft(owner, monoId, file);
          leave();
        })
        .catch((reason: unknown) => {
          const from = opened.current;
          const next = latest.current;
          if (from && next !== null && next !== from.text) {
            setMonoFileDraft(owner, monoId, file, {
              text: next,
              baseHash: from.hash,
              baseText: from.text,
            });
          }
          const why = reason instanceof Error ? reason.message : String(reason);
          Alert.alert(
            tNow("app.monoProfileFile.saveFailedTitle", { title: title.toLowerCase() }),
            why,
            [
              {
                text: tNow("app.monoProfileFile.retrySave"),
                onPress: () => attempt(leave),
              },
              {
                text: tNow("app.monoProfileFile.copyAll"),
                onPress: copyAll,
              },
              {
                text: tNow("app.monoProfileFile.discardAndLeave"),
                style: "destructive",
                onPress: () => {
                  allowLeaveRef.current = true;
                  clearMonoFileDraft(owner, monoId, file);
                  leave();
                },
              },
            ],
            { cancelable: true },
          );
        });
    },
    [copyAll, file, monoId, owner, save, title],
  );

  // Intercept navigation before unmount so unsaved edits are saved first and
  // preserved on screen if saving fails.
  useEffect(() => {
    const unsubscribe = navigation.addListener("beforeRemove", (event) => {
      if (allowLeaveRef.current) return;
      const from = opened.current;
      const next = latest.current;
      const isDirty = from !== null && next !== null && next !== from.text;
      if (!isDirty) return;
      event.preventDefault();
      if (savingRef.current) return;
      saveAndLeave(() => navigation.dispatch(event.data.action));
    });
    return unsubscribe;
  }, [navigation, saveAndLeave]);

  const dirty = text !== null && base !== null && text !== base.text;
  return (
    <KeyboardAvoidingView behavior="padding" style={styles.screen}>
      <Stack.Screen
        options={{
          title,
          headerRight: saving
            ? () => (
                <LoadingIndicator
                  color={colors.muted}
                  label={t("app.monoProfileFile.saving")}
                />
              )
            : dirty && !offline
              ? () => (
                  <HeaderButton
                    icon="check"
                    label={t("app.monoProfileFile.save")}
                    onPress={() => saveAndLeave(() => router.back())}
                  />
                )
              : undefined,
        }}
      />
      {text === null ? (
        error ? (
          <StatusMessage style={[styles.note, { marginTop: headerHeight + 24 }]}>
            {error}
          </StatusMessage>
        ) : (
          <LoadingIndicator
            color={colors.muted}
            style={{ marginTop: headerHeight + 32 }}
            label={t("common.loadingFile")}
          />
        )
      ) : (
        // Below the header rather than under it, so iOS adds no inset of its
        // own; a tap anywhere below the text still lands in the editor.
        <Pressable
          accessible={false}
          onPress={() => input.current?.focus()}
          style={[styles.editor, { marginTop: headerHeight }]}
        >
          <TextInput
            ref={input}
            value={text}
            onChangeText={handleChangeText}
            multiline
            autoCorrect={false}
            autoCapitalize="sentences"
            textAlignVertical="top"
            placeholder={t(PLACEHOLDER_KEYS[file])}
            placeholderTextColor={colors.muted}
            keyboardAppearance={scheme}
            editable={!offline && !saving}
            style={[
              styles.input,
              { paddingBottom: bottom + 24 },
              offline && styles.off,
            ]}
          />
        </Pressable>
      )}
    </KeyboardAvoidingView>
  );
}

const useStyles = themedStyles((colors) => ({
  screen: {
    flex: 1,
  },
  editor: {
    flex: 1,
  },
  input: {
    flex: 1,
    paddingTop: 12,
    color: colors.content,
    fontFamily: Platform.select({ ios: "Menlo", default: "monospace" }),
    fontSize: 14,
    lineHeight: 21,
    paddingHorizontal: 20,
  },
  off: {
    opacity: 0.4,
  },
  note: {
    color: colors.muted,
    fontSize: 14,
    textAlign: "center",
    marginHorizontal: 24,
  },
}));
