import { router, Stack } from "expo-router";
import { useEffect, useMemo, useState } from "react";
import { ScrollView, Text, View } from "react-native";
import { GestureHandlerRootView } from "react-native-gesture-handler";

import { useConnectionActions } from "@/features/connection/ConnectionProvider";
import { CodeView, type CodeRow } from "@/features/files/CodeView";
import {
  CodeHeaderTitle,
  HeaderBlur,
  HeaderButton,
  useWrapPreference,
} from "@/features/files/codeScreen";
import type { ChangedFile, FileDiffResponse } from "@/features/workspace/types";
import { useT } from "@/i18n/i18n";
import { LoadingIndicator, StatusMessage } from "@/ui/StatusAnnouncement";
import { themedStyles, useColors } from "@/ui/theme";

import { formatCount, splitPath, STATUS_LETTER, useDiffTheme } from "./diffTheme";

/**
 * One file's unified diff, styled after the desktop UnifiedDiffView, in the
 * desktop's syntax colours when it could highlight the file: a native modal
 * whose transparent header the diff scrolls under. As in the file screen, the
 * line numbers and signs stay put while the code pans sideways, or long lines
 * wrap. Fetches the single-file diff on demand unless lines were already
 * supplied by an older host.
 */
export function DiffScreen({
  file,
  projectId,
  path,
  worktreePath,
  staged,
}: {
  file?: ChangedFile;
  projectId?: string;
  path?: string;
  worktreePath?: string;
  staged?: boolean;
}) {
  const colors = useColors();
  const t = useT();
  const styles = useStyles();
  const { command } = useConnectionActions();
  const preloaded = (file?.lines?.length ?? 0) > 0;
  const targetPath = path ?? file?.relative;
  const canFetch = !preloaded && !!projectId && !!targetPath;
  const requestKey = canFetch
    ? `${projectId}\n${worktreePath ?? ""}\n${targetPath}\n${staged ?? ""}`
    : null;
  const [fetched, setFetched] = useState<{
    key: string;
    value?: FileDiffResponse;
    error?: string;
  } | null>(null);

  useEffect(() => {
    if (!requestKey || !projectId || !targetPath) return;
    let disposed = false;
    command<FileDiffResponse>("project.fileDiff", {
      projectId,
      path: targetPath,
      ...(worktreePath ? { worktreePath } : {}),
      ...(staged !== undefined ? { staged } : {}),
    })
      .then((value) => {
        if (!disposed) setFetched({ key: requestKey, value });
      })
      .catch((reason: unknown) => {
        if (!disposed)
          setFetched({
            key: requestKey,
            error: reason instanceof Error ? reason.message : String(reason),
          });
      });
    return () => {
      disposed = true;
    };
  }, [requestKey, command, projectId, targetPath, worktreePath, staged]);

  const loaded = fetched?.key === requestKey ? (fetched.value ?? null) : null;
  const error = fetched?.key === requestKey ? (fetched.error ?? null) : null;
  const effectivePath = loaded?.relative ?? targetPath ?? "";
  const effectiveStatus = file?.status ?? loaded?.status;
  const { name, dir } = splitPath(effectivePath);
  const diff = useDiffTheme();
  const [wrap, toggleWrap] = useWrapPreference();
  const palette = preloaded ? file?.palette : (loaded?.palette ?? file?.palette);
  const rows = useMemo<CodeRow[] | null>(() => {
    const lines = preloaded ? (file?.lines ?? []) : (loaded?.lines ?? null);
    if (!lines) return null;
    return lines.map((line) =>
      line.kind === "hunk"
        ? { number: null, text: line.text, hunk: true }
        : {
            number: line.kind === "del" ? line.oldNumber : line.newNumber,
            text: line.text,
            runs: line.runs,
            sign: line.kind === "add" ? "+" : line.kind === "del" ? "−" : " ",
            tone: line.kind === "context" ? null : diff[line.kind],
            dim: line.kind === "context",
          },
    );
  }, [preloaded, file?.lines, loaded?.lines, diff]);

  return (
    // A modal is its own native view hierarchy, so its gestures need their own root.
    <GestureHandlerRootView style={styles.root}>
      <Stack.Screen
        options={{
          headerTitle: () => (
            <CodeHeaderTitle name={name}>
              {effectiveStatus ? (
                <Text style={{ color: diff.status[effectiveStatus] }}>
                  {STATUS_LETTER[effectiveStatus]}{" "}
                </Text>
              ) : null}
              {dir || "/"}
              {"  "}
              {file?.additions ? (
                <Text style={{ color: diff.add.fg }}>+{formatCount(file.additions)} </Text>
              ) : null}
              {file?.deletions ? (
                <Text style={{ color: diff.del.fg }}>-{formatCount(file.deletions)}</Text>
              ) : null}
            </CodeHeaderTitle>
          ),
          headerLeft: () => (
            <HeaderButton icon="close" label={t("changes.diffScreen.close")} onPress={() => router.back()} />
          ),
          headerRight: () => (
            <HeaderButton
              icon="wrap"
              label={wrap ? t("changes.diffScreen.unwrapLines") : t("changes.diffScreen.wrapLines")}
              on={wrap}
              onPress={toggleWrap}
            />
          ),
        }}
      />
      {loaded?.binary ? (
        <ScrollView style={styles.root} contentInsetAdjustmentBehavior="automatic">
          <Text style={styles.note}>{t("changes.diffScreen.binary")}</Text>
        </ScrollView>
      ) : loaded?.tooLarge ? (
        <ScrollView style={styles.root} contentInsetAdjustmentBehavior="automatic">
          <Text style={styles.note}>{t("changes.diffScreen.tooLarge")}</Text>
        </ScrollView>
      ) : rows ? (
        <CodeView rows={rows} palette={palette} wrap={wrap} resetKey={effectivePath} />
      ) : error ? (
        <ScrollView style={styles.root} contentInsetAdjustmentBehavior="automatic">
          <StatusMessage style={styles.note}>{error}</StatusMessage>
        </ScrollView>
      ) : canFetch ? (
        <View style={styles.loading}>
          <LoadingIndicator color={colors.muted} label={t("common.loadingDiff")} />
        </View>
      ) : (
        // Opened again after the app restarted, say, with the diff gone.
        <ScrollView style={styles.root} contentInsetAdjustmentBehavior="automatic">
          <Text style={styles.note}>{t("changes.diffScreen.unavailable")}</Text>
        </ScrollView>
      )}
      <HeaderBlur color={colors.sheet} />
    </GestureHandlerRootView>
  );
}

const useStyles = themedStyles((colors) => ({
  root: {
    flex: 1,
  },
  loading: {
    flex: 1,
    alignItems: "center",
    justifyContent: "center",
  },
  note: {
    paddingHorizontal: 20,
    paddingTop: 12,
    color: colors.muted,
    fontSize: 15,
  },
}));
