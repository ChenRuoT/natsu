import * as Haptics from "expo-haptics";
import { router, useLocalSearchParams } from "expo-router";
import { Fragment } from "react";
import {
  Pressable,
  StyleSheet,
  Text,
  View,
} from "react-native";

import { useConnectionState } from "@/features/connection/ConnectionProvider";
import { useModelCatalog } from "@/features/models/useModelCatalog";
import { ProviderLogo } from "@/features/sessions/ProviderLogo";
import { useDefaultModels } from "@/features/settings/defaultModel";
import { PreferenceStatus } from "@/features/settings/PreferenceStatus";
import { SettingsPage, SettingsRow } from "@/features/settings/SettingsUI";
import { projectForRoute } from "@/features/workspace/routing";
import type { Harness } from "@/features/workspace/types";
import { useWorkspaceProjects } from "@/features/workspace/WorkspaceProvider";
import { useT } from "@/i18n/i18n";
import { Icon } from "@/ui/Icon";
import { SectionHeading } from "@/ui/SectionHeading";
import { LoadingIndicator, StatusMessage } from "@/ui/StatusAnnouncement";
import { themedStyles, useColors } from "@/ui/theme";

// Providers, after the desktop's: which provider new sessions from this phone
// start with, and its model, picked on the provider's own page. Left to the
// desktop, they start as a session started there would.
export default function ProvidersScreen() {
  const colors = useColors();
  const styles = useStyles();
  const t = useT();
  const { projectId } = useLocalSearchParams<{ projectId?: string }>();
  const { projects } = useWorkspaceProjects();
  const { connected, pairing } = useConnectionState();
  // A model catalog needs a project. Its defaults are not global.
  const routed = projectForRoute(projects, projectId);
  const project = projectId ? routed : projects[0];
  const { catalog, error } = useModelCatalog(project?.id);
  const { defaults, setProvider } = useDefaultModels();

  const countFor = (harness: Harness) =>
    catalog?.models.filter((model) => model.harness === harness).length ?? 0;
  const useDesktop = () => {
    if (!defaults.harness) return;
    void Haptics.selectionAsync();
    setProvider(null);
  };
  const desktopModel = routed?.defaultModelName ?? routed?.defaultModel;
  const openModels = (harness: Harness) =>
    router.push({
      pathname: "/settings/models",
      params: { harness, ...(project ? { projectId: project.id } : {}) },
    });

  return (
    <SettingsPage>
      <PreferenceStatus />
      {pairing ? <Text style={styles.note}>
        {t("app.settingsIndex.defaultsScope", { computer: pairing.desktop.name })}
      </Text> : null}
      <SectionHeading style={styles.heading}>{t("app.settingsProviders.heading")}</SectionHeading>
      <View style={styles.list}>
        {catalog?.harnesses.map((harness, index) => {
          const selected = harness.id === defaults.harness;
          const count = countFor(harness.id);
          return (
            <Fragment key={harness.id}>
              {index > 0 ? <View style={styles.divider} /> : null}
              <SettingsRow
                icon={<ProviderLogo harness={harness.id} size={20} />}
                label={harness.label}
                accessibilityState={{ selected }}
                value={
                  selected
                    ? defaults.models[harness.id]?.name
                    : t(
                        count === 1
                          ? "app.settingsProviders.modelCount.one"
                          : "app.settingsProviders.modelCount.other",
                        { count },
                      )
                }
                accessory={
                  selected ? (
                    <View style={styles.selected}>
                      <Icon name="check" size={18} color={colors.accent} />
                      <Icon
                        name="chevronRight"
                        size={18}
                        color={colors.faint}
                      />
                    </View>
                  ) : undefined
                }
                onPress={() => openModels(harness.id)}
              />
            </Fragment>
          );
        })}
        {!project ? <Text style={styles.note}>{t("app.settingsProviders.noProject")}</Text>
        : !catalog && !error ? (
          <LoadingIndicator
            style={styles.loading}
            color={colors.muted}
            label={t("common.loadingProviders")}
          />
        ) : null}
      </View>

      <Text style={styles.note}>
        {defaults.harness
          ? t("app.settingsProviders.chosenNote")
          : connected && routed && desktopModel
            ? t("app.settingsProviders.desktopNoteWithModel", { project: routed.name, model: desktopModel })
            : t("app.settingsProviders.desktopNote")}
      </Text>

      {/* Only once a provider is picked: until then the desktop's is in use. */}
      {defaults.harness ? (
        <Pressable
          accessibilityRole="button"
          onPress={useDesktop}
          style={({ pressed }) => [styles.button, pressed && styles.pressed]}
        >
          <Icon name="computer" size={18} color={colors.content} />
          <Text style={styles.buttonLabel}>{t("app.settingsProviders.useDesktopDefault")}</Text>
        </Pressable>
      ) : null}

      {error ? <StatusMessage style={styles.error}>{error}</StatusMessage> : null}
    </SettingsPage>
  );
}

const useStyles = themedStyles((colors) => ({
  heading: {
    color: colors.muted,
    fontSize: 15,
    marginTop: 20,
    marginBottom: 8,
    marginLeft: 4,
  },
  // Logos in line with the heading over them: their 36pt slot centres a
  // 20pt logo 8pt in, so the list starts 4pt left of the page.
  list: {
    marginLeft: -4,
    paddingRight: 4,
  },
  divider: {
    height: StyleSheet.hairlineWidth,
    backgroundColor: colors.stroke,
  },
  button: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: 8,
    minHeight: 50,
    marginTop: 24,
    borderRadius: 25,
    borderCurve: "continuous",
    backgroundColor: colors.surface,
  },
  pressed: {
    opacity: 0.6,
  },
  buttonLabel: {
    color: colors.content,
    fontSize: 17,
    fontWeight: "500",
  },
  selected: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  loading: {
    paddingVertical: 14,
  },
  note: {
    color: colors.muted,
    fontSize: 13,
    lineHeight: 18,
    marginTop: 8,
    marginHorizontal: 4,
  },
  error: {
    color: colors.deletions,
    fontSize: 14,
    lineHeight: 21,
    marginTop: 16,
  },
}));
