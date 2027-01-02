import { router, Stack } from "expo-router";
import { useEffect, useMemo, useRef, useState } from "react";
import { ScrollView, Text, View } from "react-native";
import { GestureHandlerRootView } from "react-native-gesture-handler";

import { splitPath } from "@/features/changes/diffTheme";
import { useConnectionActions } from "@/features/connection/ConnectionProvider";
import { Markdown } from "@/features/sessions/Markdown";
import type { FileContents } from "@/features/workspace/types";
import { useT } from "@/i18n/i18n";
import { LoadingIndicator } from "@/ui/StatusAnnouncement";
import { themedStyles, useColors } from "@/ui/theme";

import { CodeView, type CodeRow, type HighlightRuns } from "./CodeView";
import { FileMissing } from "./FileMissing";
import {
  CodeHeaderTitle,
  HeaderButton,
  HeaderBlur,
  HeaderButtons,
  useWrapPreference,
} from "./codeScreen";

/** Files that open rendered rather than as source. */
const isMarkdown = (path: string) => /\.(md|mdx|markdown)$/i.test(path);

/** How often to collect a large file's colours while the desktop works on them. */
const HIGHLIGHT_POLL_MS = 250;

type Highlight = { palette: string[]; lines: HighlightRuns[] };

type HighlightProgress = {
  key: string;
  palette: string[];
  lines: readonly HighlightRuns[];
  version: number;
};

// Remembered between files for as long as the app runs.
let previewPreference = true;

/**
 * One file of the project, read from the desktop as it opens, in the
 * desktop's syntax colours when it could highlight it. A native modal whose
 * transparent header the code scrolls under,
 * line numbers that stay put while the code pans sideways, or wrapped lines.
 * Markdown opens rendered, with a switch to its source.
 */
export function FileScreen({
  projectId,
  path,
  worktreePath,
}: {
  projectId: string;
  path: string;
  worktreePath?: string;
}) {
  const t = useT();
  const styles = useStyles();
  const colors = useColors();
  const { command } = useConnectionActions();
  const [file, setFile] = useState<FileContents | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let disposed = false;
    command<FileContents>("project.file", {
      projectId,
      path,
      ...(worktreePath ? { worktreePath } : {}),
    })
      .then((value) => {
        if (!disposed) setFile(value);
      })
      .catch((reason: unknown) => {
        if (!disposed)
          setError(reason instanceof Error ? reason.message : String(reason));
      });
    return () => {
      disposed = true;
    };
  }, [command, projectId, worktreePath, path]);

  // A large file's colours, collected from the top down as the desktop
  // finishes them, so it reads plain at once and colours in while open.
  const highlightLinesRef = useRef<HighlightRuns[]>([]);
  const [progress, setProgress] = useState<HighlightProgress | null>(null);
  const job = file?.highlightJob;
  const jobKey = job ? `${projectId}\n${job}` : undefined;
  useEffect(() => {
    if (!job || !jobKey) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    let palette: string[] = [];
    let version = 0;
    const lines: HighlightRuns[] = [];
    highlightLinesRef.current = lines;
    const collect = async () => {
      try {
        const value = await command<Highlight & { done: boolean }>(
          "project.fileHighlight",
          {
            projectId,
            job,
            from: lines.length,
          },
        );
        if (disposed) return;
        const paletteChanged =
          value.palette.length !== palette.length ||
          value.palette.some((color, index) => color !== palette[index]);
        if (value.lines.length > 0 || paletteChanged) {
          if (paletteChanged) palette = value.palette;
          for (let index = 0; index < value.lines.length; index += 1) {
            lines.push(value.lines[index]);
          }
          version += 1;
          setProgress({ key: jobKey, palette, lines, version });
        }
        if (value.done) return;
      } catch {
        // Missed this time; the next ask picks up from the same line.
        if (disposed) return;
      }
      timer = setTimeout(() => void collect(), HIGHLIGHT_POLL_MS);
    };
    void collect();
    return () => {
      disposed = true;
      clearTimeout(timer);
      lines.length = 0;
      highlightLinesRef.current = [];
      setProgress(null);
    };
  }, [command, projectId, job, jobKey]);
  const activeProgress =
    jobKey && progress?.key === jobKey ? progress : null;
  const highlightLines = file?.highlighted?.lines ?? activeProgress?.lines;
  const highlightPalette =
    file?.highlighted?.palette ?? activeProgress?.palette;
  const highlightVersion = file?.highlighted
    ? undefined
    : activeProgress?.version;

  // A file named in a transcript is opened as written and found by the desktop.
  const found = file?.path ?? path;
  const { name, dir } = splitPath(found);
  const rows = useMemo<CodeRow[] | null>(() => {
    if (!file) return null;
    return file.text.split("\n").map((text, index) => ({
      number: index + 1,
      text,
    }));
  }, [file]);
  const footer = useMemo(
    () =>
      file?.truncated ? (
        <Text style={styles.note}>
          The rest of this file is too long to show here.
        </Text>
      ) : null,
    [file?.truncated, styles.note],
  );
  const [wrap, toggleWrap] = useWrapPreference();
  const [preview, setPreview] = useState(previewPreference);
  const markdown = isMarkdown(found);
  const rendered = markdown && preview;

  return (
    // A modal is its own native view hierarchy, so its gestures need their own root.
    <GestureHandlerRootView style={styles.root}>
      <Stack.Screen
        options={{
          headerTitle: () => (
            <CodeHeaderTitle name={name}>
              {dir || "/"}
              {rows
                ? `  ${rows.length === 1
                    ? t("files.fileScreen.lines.one", { count: rows.length })
                    : t("files.fileScreen.lines.other", { count: rows.length })}`
                : ""}
            </CodeHeaderTitle>
          ),
          headerLeft: () => (
            <HeaderButton
              icon="close"
              label={t("files.fileScreen.close")}
              onPress={() => router.back()}
            />
          ),
          headerRight: () =>
            rows ? (
              <HeaderButtons>
                {markdown ? (
                  <HeaderButton
                    icon={preview ? "source" : "preview"}
                    label={preview ? t("files.fileScreen.showSource") : t("files.fileScreen.showPreview")}
                    onPress={() => setPreview((previewPreference = !preview))}
                  />
                ) : null}
                {rendered ? null : (
                  <HeaderButton
                    icon="wrap"
                    label={wrap ? t("files.fileScreen.unwrapLines") : t("files.fileScreen.wrapLines")}
                    on={wrap}
                    onPress={toggleWrap}
                  />
                )}
              </HeaderButtons>
            ) : null,
        }}
      />
      {file && rendered ? (
        <ScrollView
          style={styles.root}
          contentInsetAdjustmentBehavior="automatic"
          contentContainerStyle={styles.preview}
        >
          <Markdown text={file.text} />
        </ScrollView>
      ) : rows ? (
        <CodeView
          rows={rows}
          palette={highlightPalette}
          highlightLines={highlightLines}
          highlightVersion={highlightVersion}
          wrap={wrap}
          resetKey={path}
          footer={footer}
        />
      ) : error ? (
        <FileMissing message={error} path={path} />
      ) : (
        <View style={styles.loading}>
          <LoadingIndicator color={colors.muted} label={t("common.loadingFile")} />
        </View>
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
  preview: {
    paddingHorizontal: 20,
    paddingBottom: 40,
  },
  note: {
    paddingHorizontal: 20,
    paddingTop: 12,
    color: colors.muted,
    fontSize: 15,
  },
}));
