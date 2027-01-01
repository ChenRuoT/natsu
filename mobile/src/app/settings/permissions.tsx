import * as Haptics from "expo-haptics";
import { useLocalSearchParams } from "expo-router";
import { Fragment } from "react";
import { Pressable, StyleSheet, Text, View } from "react-native";

import { useConnectionState } from "@/features/connection/ConnectionProvider";
import { ACCESS_MODES } from "@/features/models/access";
import type { RuntimeMode } from "@/features/models/types";
import { useDefaultModels } from "@/features/settings/defaultModel";
import { PreferenceStatus } from "@/features/settings/PreferenceStatus";
import { SettingsPage } from "@/features/settings/SettingsUI";
import { projectForRoute } from "@/features/workspace/routing";
import { useWorkspaceProjects } from "@/features/workspace/WorkspaceProvider";
import { useT } from "@/i18n/i18n";
import { Icon } from "@/ui/Icon";
import { SectionHeading } from "@/ui/SectionHeading";
import { themedStyles, useColors } from "@/ui/theme";

// Permissions, after the desktop's access picker: the mode new sessions from
// this phone start with. Left to the desktop, they start with its own.
export default function PermissionsScreen() {
  const colors = useColors();
  const styles = useStyles();
  const t = useT();
  const { projectId } = useLocalSearchParams<{ projectId?: string }>();
  const { projects } = useWorkspaceProjects();
  const { connected, pairing } = useConnectionState();
  const project = connected && projectId ? projectForRoute(projects, projectId) : undefined;
  const { defaults, setRuntimeMode } = useDefaultModels();
  const chosen = defaults.runtimeMode;
  // A missing or newer mode is not evidence that the project is supervised.
  const desktopMode = ACCESS_MODES.find(mode => mode.id === project?.defaultRuntimeMode);
  const pick = (mode: RuntimeMode | null) => {
    if (mode === chosen) return;
    void Haptics.selectionAsync();
    setRuntimeMode(mode);
  };

  return (
    <SettingsPage>
      <PreferenceStatus />
      {pairing ? <Text style={styles.note}>
        {t("app.settingsIndex.defaultsScope", { computer: pairing.desktop.name })}
      </Text> : null}
      <SectionHeading style={styles.heading}>{t("app.settingsPermissions.heading")}</SectionHeading>
      <View style={styles.list}>
        {ACCESS_MODES.map((mode, index) => {
          const selected = mode.id === chosen;
          // Full access shows in amber, as on desktop.
          const tint =
            mode.id === "full-access" ? colors.caution : colors.content;
          return (
            <Fragment key={mode.id}>
              {index > 0 ? <View style={styles.divider} /> : null}
              <Pressable
                accessibilityRole="button"
                accessibilityState={{ selected }}
                accessibilityLabel={t(mode.labelKey)}
                accessibilityHint={t(mode.hintKey)}
                onPress={() => pick(mode.id)}
                style={({ pressed }) => [styles.row, pressed && styles.pressed]}
              >
                <View style={styles.icon}>
                  <Icon name={mode.icon} size={18} color={tint} />
                </View>
                <View style={styles.text}>
                  <Text style={[styles.label, { color: tint }]}>
                    {t(mode.labelKey)}
                  </Text>
                  <Text style={styles.hint}>{t(mode.hintKey)}</Text>
                </View>
                {selected ? (
                  <Icon name="check" size={18} color={colors.accent} />
                ) : null}
              </Pressable>
            </Fragment>
          );
        })}
      </View>

      {!chosen ? (
        <Text style={styles.note} accessibilityLiveRegion="polite">
          {project && desktopMode
            ? t("app.settingsPermissions.desktopNoteWithMode", { project: project.name, mode: t(desktopMode.labelKey) })
            : t("app.settingsPermissions.desktopNote")}
        </Text>
      ) : null}
      <Text style={styles.note}>{t("app.settingsPermissions.chosenNote")}</Text>

      {/* Only once a mode is picked: until then the desktop's is in use. */}
      {chosen ? (
        <Pressable
          accessibilityRole="button"
          onPress={() => pick(null)}
          style={({ pressed }) => [styles.button, pressed && styles.pressed]}
        >
          <Icon name="computer" size={18} color={colors.content} />
          <Text style={styles.buttonLabel}>{t("app.settingsPermissions.useDesktopDefault")}</Text>
        </Pressable>
      ) : null}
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
  // Icons in line with the heading over them, as on Providers.
  list: {
    marginLeft: -4,
    paddingRight: 4,
  },
  divider: {
    height: StyleSheet.hairlineWidth,
    backgroundColor: colors.stroke,
  },
  row: {
    flexDirection: "row",
    alignItems: "center",
    minHeight: 52,
    paddingVertical: 10,
  },
  pressed: {
    opacity: 0.6,
  },
  icon: {
    width: 36,
    marginRight: 4,
    alignItems: "center",
  },
  text: {
    flex: 1,
    gap: 2,
    marginRight: 8,
  },
  label: {
    fontSize: 17,
  },
  hint: {
    color: colors.muted,
    fontSize: 13,
    lineHeight: 18,
  },
  note: {
    color: colors.muted,
    fontSize: 13,
    lineHeight: 18,
    marginTop: 8,
    marginHorizontal: 4,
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
  buttonLabel: {
    color: colors.content,
    fontSize: 17,
    fontWeight: "500",
  },
}));
