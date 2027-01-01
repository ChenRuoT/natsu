import * as Haptics from "expo-haptics";
import { Stack, useLocalSearchParams } from "expo-router";
import { Fragment, useState } from "react";
import { StyleSheet, Text, View } from "react-native";

import {
  effortSetting,
  fastSetting,
  otherSettings,
  settingValue,
  withModel,
} from "@/features/models/modelChoice";
import { EffortControl } from "@/features/models/ModelPicker";
import type { ModelPick } from "@/features/models/types";
import { useModelCatalog } from "@/features/models/useModelCatalog";
import { useDefaultModels } from "@/features/settings/defaultModel";
import { PreferenceStatus } from "@/features/settings/PreferenceStatus";
import { SettingsPage, SettingsRow, SettingsToggle } from "@/features/settings/SettingsUI";
import { projectForRoute } from "@/features/workspace/routing";
import type { Harness } from "@/features/workspace/types";
import { useWorkspaceProjects } from "@/features/workspace/WorkspaceProvider";
import { useT } from "@/i18n/i18n";
import { Icon } from "@/ui/Icon";
import { SectionHeading } from "@/ui/SectionHeading";
import { LoadingIndicator, StatusMessage } from "@/ui/StatusAnnouncement";
import { radii, themedStyles, useColors } from "@/ui/theme";

// A provider's models, from Providers: picking one starts new sessions from
// this phone on it, with its effort and other settings above the list. The
// header's search narrows the list by name, id or who serves it.
export default function ModelsScreen() {
  const colors = useColors();
  const styles = useStyles();
  const t = useT();
  const { projectId, harness } = useLocalSearchParams<{ projectId?: string; harness: Harness }>();
  const { projects } = useWorkspaceProjects();
  const project = projectId ? projectForRoute(projects, projectId) : projects[0];
  const { catalog, error } = useModelCatalog(project?.id);
  const { defaults, setModel } = useDefaultModels();
  const [query, setQuery] = useState("");

  const label = catalog?.harnesses.find((entry) => entry.id === harness)?.label;
  const models = catalog?.models.filter((model) => model.harness === harness) ?? [];
  const needle = query.trim().toLowerCase();
  const shown = needle
    ? models.filter((model) =>
        [model.name, model.id, model.provider ?? ""].some((field) =>
          field.toLowerCase().includes(needle),
        ),
      )
    : models;
  // Only this provider's pick shows here, chosen or not.
  const saved = defaults.models[harness];
  const chosen = defaults.harness === harness ? saved : undefined;
  // The settings shown are this provider's pick's, or its first model's until
  // one is picked; changing one picks it.
  const current: ModelPick | undefined =
    saved?.pick ??
    (models[0] ? withModel({ harness, model: models[0].id, modelSettings: {} }, models[0]) : undefined);
  const model = models.find((entry) => entry.id === current?.model);
  const effort = effortSetting(model);
  const fast = fastSetting(model);
  const others = otherSettings(model);

  const save = (pick: ModelPick) =>
    setModel({ pick, name: models.find((entry) => entry.id === pick.model)?.name ?? pick.model });
  const pickModel = (id: string) => {
    const entry = models.find((candidate) => candidate.id === id);
    if (!entry || id === chosen?.pick.model) return;
    void Haptics.selectionAsync();
    // Settings carry over from the last pick here, where they still apply.
    save(withModel(saved?.pick ?? { harness, model: id, modelSettings: {} }, entry));
  };
  const setSetting = (id: string, value: string) => {
    if (!current) return;
    save({ ...current, modelSettings: { ...current.modelSettings, [id]: value } });
  };
  const check = <Icon name="check" size={18} color={colors.accent} />;

  return (
    <>
      <Stack.Screen
        options={{
          title: label ?? t("app.settingsModels.modelsTitle"),
          headerSearchBarOptions: {
            placeholder: t("app.settingsModels.searchPlaceholder"),
            hideWhenScrolling: false,
            autoCapitalize: "none",
            onChangeText: (event) => setQuery(event.nativeEvent.text),
          },
        }}
      />
      <SettingsPage>
        <PreferenceStatus />
        {current && (effort || fast || others.length) ? (
          <>
            <View style={[styles.card, styles.settings]}>
              {effort ? (
                <EffortControl
                  label={effort.label}
                  options={effort.options}
                  value={settingValue(current, effort)}
                  onChange={(next) => setSetting(effort.id, next)}
                />
              ) : null}
              {fast ? (
                <SettingsToggle
                  icon="automation"
                  label={t("app.settingsModels.fastMode")}
                  checked={settingValue(current, fast.setting) === fast.on}
                  change={on => setSetting(fast.setting.id, on ? fast.on : fast.off)}
                />
              ) : null}
            </View>
            {others.map((setting) => (
              <View key={setting.id}>
                <SectionHeading style={styles.heading}>{setting.label}</SectionHeading>
                <View style={styles.card}>
                  {setting.options.map((option) => (
                    <SettingsRow
                      key={option.value}
                      label={option.label}
                      accessibilityRole="radio"
                      accessibilityState={{ checked: settingValue(current, setting) === option.value }}
                      showChevron={false}
                      accessory={settingValue(current, setting) === option.value ? check : null}
                      onPress={() => setSetting(setting.id, option.value)}
                    />
                  ))}
                </View>
              </View>
            ))}
            <SectionHeading style={styles.heading}>{t("app.settingsModels.modelsHeading")}</SectionHeading>
          </>
        ) : null}

        {shown.length ? (
          <View style={styles.list}>
            {shown.map((entry, index) => (
              <Fragment key={entry.id}>
                {index > 0 ? <View style={styles.divider} /> : null}
                <SettingsRow
                  label={entry.name}
                  accessibilityRole="radio"
                  accessibilityState={{ checked: entry.id === chosen?.pick.model }}
                  value={entry.provider}
                  showChevron={false}
                  accessory={entry.id === chosen?.pick.model ? check : null}
                  onPress={() => pickModel(entry.id)}
                />
              </Fragment>
            ))}
          </View>
        ) : catalog ? (
          needle ? (
            <StatusMessage
              politeness="polite"
              debounceMs={400}
              resetKey={needle}
              style={styles.empty}
            >
              {t("app.settingsModels.noMatch")}
            </StatusMessage>
          ) : (
            <Text style={styles.empty}>
              {t("app.settingsModels.noModels")}
            </Text>
          )
        ) : !project ? (
          <Text style={styles.empty}>{t("app.settingsProviders.noProject")}</Text>
        ) : error ? (
          <StatusMessage style={styles.error}>{error}</StatusMessage>
        ) : (
          <LoadingIndicator
            style={styles.loading}
            color={colors.muted}
            label={t("common.loadingModels")}
          />
        )}
      </SettingsPage>
    </>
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
  card: {
    backgroundColor: colors.surface,
    borderRadius: radii.card,
    paddingHorizontal: 10,
    paddingVertical: 4,
  },
  settings: {
    paddingTop: 14,
    paddingHorizontal: 14,
    gap: 6,
  },
  // In line with the headings over it.
  list: {
    paddingHorizontal: 4,
  },
  divider: {
    height: StyleSheet.hairlineWidth,
    backgroundColor: colors.stroke,
  },
  loading: {
    paddingVertical: 24,
  },
  empty: {
    color: colors.muted,
    fontSize: 15,
    textAlign: "center",
    marginTop: 24,
  },
  error: {
    color: colors.deletions,
    fontSize: 14,
    lineHeight: 21,
    marginTop: 16,
  },
}));
