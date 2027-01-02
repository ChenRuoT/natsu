import { Redirect, router } from "expo-router";
import { useConnectionState } from "@/features/connection/ConnectionProvider";
import { readLastPlace } from "@/features/workspace/lastPlace";
import { Pressable, Text, View } from "react-native";
import { useWorkspaceMonos, useWorkspaceProjects } from "@/features/workspace/WorkspaceProvider";
import { SessionScreen } from "@/features/sessions/SessionScreen";
import { useConnectionStyles } from "@/features/connection/ConnectScreen";
import { useMonoOnlyLayout } from "@/features/settings/monoOnly";
import { MonoHome } from "@/features/workspace/MonoHome";
import { useT } from "@/i18n/i18n";
export default function Index() {
  const [monoOnly] = useMonoOnlyLayout();
  // Monos only: the list of them, each chat pushed over it.
  if (monoOnly)
    return <MonoHome />;
  return <WorkspaceIndex />;
}

function WorkspaceIndex() {
  const styles = useConnectionStyles();
  const t = useT();
  const { projects } = useWorkspaceProjects();
  const { monos } = useWorkspaceMonos();
  // Back where the user last was, while it is still on the phone.
  const last = readLastPlace(useConnectionState().pairing?.desktop.fingerprint);
  if (last?.kind === "project" && projects.some((project) => project.id === last.id))
    return (
      <Redirect href={{ pathname: "/project/[projectId]", params: { projectId: last.id } }} />
    );
  if (last?.kind === "mono" && monos.some((mono) => mono.id === last.id))
    return <Redirect href={{ pathname: "/mono/[monoId]", params: { monoId: last.id } }} />;
  if (projects[0])
    return (
      <Redirect
        href={{
          pathname: "/project/[projectId]",
          params: { projectId: projects[0].id },
        }}
      />
    );
  if (monos[0])
    return (
      <Redirect
        href={{ pathname: "/mono/[monoId]", params: { monoId: monos[0].id } }}
      />
    );
  return (
    <SessionScreen title={t("app.index.title")}>
      <View style={[styles.screen, { justifyContent: "center", gap: 24 }]}>
        <Text style={styles.title}>{t("app.index.emptyTitle")}</Text>
        <Text style={styles.subtitle}>
          {t("app.index.emptySubtitle")}
        </Text>
        <Pressable
          accessibilityRole="button"
          style={styles.primary}
          onPress={() => router.push("/settings")}
        >
          <Text style={styles.primaryLabel}>{t("app.index.chooseWorkspace")}</Text>
        </Pressable>
      </View>
    </SessionScreen>
  );
}
