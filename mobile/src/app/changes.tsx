import { Redirect, router, Stack, useIsFocused, useLocalSearchParams } from "expo-router";
import { useHeaderHeight } from "expo-router/react-navigation";
import { Platform, Pressable, StyleSheet, Text, View } from "react-native";
import { GestureHandlerRootView } from "react-native-gesture-handler";

import { ChangesView } from "@/features/changes/ChangesView";
import { useProjectChanges } from "@/features/connection/useProjectChanges";
import {
  CodeHeaderTitle,
  HeaderBlur,
  HeaderButton,
} from "@/features/files/codeScreen";
import { SheetLayout } from "@/features/sessions/SessionScreen";
import { checkoutSummary } from "@/features/workspace/checkoutSummary";
import type { ChangedFile, Project } from "@/features/workspace/types";
import { projectForRoute } from "@/features/workspace/routing";
import { useWorkspaceProjects } from "@/features/workspace/WorkspaceProvider";
import { useT } from "@/i18n/i18n";
import { useColors } from "@/ui/theme";

const EMPTY_FILES: ChangedFile[] = [];

// A session's working copy, staged and committed from a native modal over it,
// as the desktop's Changes panel (see the root layout).
export default function ChangesRoute() {
  const { projectId, worktreePath, harness } = useLocalSearchParams<{
    projectId: string;
    worktreePath?: string;
    harness?: string;
  }>();
  // The route decodes the project's ID back to its path; the desktop wants the ID.
  const project = projectForRoute(useWorkspaceProjects().projects, projectId);
  if (!project) return <Redirect href="/" />;
  return (
    <ProjectChanges
      project={project}
      worktreePath={worktreePath || undefined}
      harness={harness || undefined}
    />
  );
}

function ProjectChanges({
  project,
  worktreePath,
  harness,
}: {
  project: Project;
  worktreePath?: string;
  harness?: string;
}) {
  const focused = useIsFocused();
  const changes = useProjectChanges(project.id, focused, worktreePath);
  const headerHeight = useHeaderHeight();
  const colors = useColors();
  const t = useT();
  const summary = checkoutSummary(t, changes.status, changes.result?.files.length ?? 0, !worktreePath);
  const available = changes.status === "changed" || changes.status === "clean";
  const unavailable = Platform.OS === "android" && focused && !available && changes.status !== "loading";
  return (
    // A modal is its own native view hierarchy, so its gestures need their own root.
    <GestureHandlerRootView style={styles.root}>
      <Stack.Screen
        options={{
          headerTitle: () => (
            <CodeHeaderTitle name={t("app.changes.title")}>
              {(available && changes.result?.branch) || (!worktreePath && project.branch) || project.name}
            </CodeHeaderTitle>
          ),
          headerLeft: () => (
            <HeaderButton icon="close" label={t("app.changes.close")} onPress={() => router.back()} />
          ),
        }}
      />
      <SheetLayout top={headerHeight}>
        {unavailable ? (
          <View style={{ padding: 20, paddingTop: headerHeight + 20, gap: 12 }}>
            <Text style={{ color: colors.content }}>{summary}</Text>
            {changes.error ? <Text selectable style={{ color: colors.content }}>{changes.error}</Text> : null}
            <Pressable accessibilityRole="button" onPress={changes.reload} style={{ minHeight: 48, justifyContent: "center" }}>
              <Text style={{ color: colors.content }}>{t("workspace.workspaceMenuAndroid.retry")}</Text>
            </Pressable>
          </View>
        ) : <ChangesView
          projectId={project.id}
          scope={Platform.OS === "android" ? t("workspace.workspaceMenuAndroid.scope") : undefined}
          worktreePath={worktreePath}
          active={focused}
          files={changes.result?.files ?? EMPTY_FILES}
          loading={!changes.result && !changes.error}
          error={changes.error}
          onChanged={changes.reload}
          harness={harness}
        />}
      </SheetLayout>
      <HeaderBlur color={colors.background} />
    </GestureHandlerRootView>
  );
}

const styles = StyleSheet.create({
  root: {
    flex: 1,
  },
});
