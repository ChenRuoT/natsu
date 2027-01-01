import { Host as UniversalHost, Slider as UniversalSlider } from "@expo/ui";
import { Host, Picker, Slider, Text as NativeText } from "@expo/ui/swift-ui";
import {
  accessibilityLabel,
  pickerStyle,
  tag,
  tint,
} from "@expo/ui/swift-ui/modifiers";
import * as Haptics from "expo-haptics";
import { useLocalSearchParams } from "expo-router";
import { Fragment, useState } from "react";
import {
  ActivityIndicator,
  Image,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  View,
} from "react-native";

import {
  OPACITY_RANGE,
  useEmptyBackground,
} from "@/features/background/useEmptyBackground";
import {
  useAppearancePreference,
  type AppearancePreference,
} from "@/features/settings/appearance";
import { useLanguagePreference } from "@/features/settings/language";
import { PreferenceStatus } from "@/features/settings/PreferenceStatus";
import { LOCALE_NAMES, useT, type LanguagePreference } from "@/i18n/i18n";
import { SettingsPage, SettingsRow, SettingsToggle } from "@/features/settings/SettingsUI";
import { useCollapsedToolCalls } from "@/features/settings/toolCalls";
import { projectForRoute } from "@/features/workspace/routing";
import { useWorkspaceProjects } from "@/features/workspace/WorkspaceProvider";
import { Icon } from "@/ui/Icon";
import { SectionHeading } from "@/ui/SectionHeading";
import {
  ACCENTS,
  paletteFor,
  radii,
  setAccent,
  setTheme,
  themedStyles,
  THEMES,
  useAccent,
  useColors,
  useScheme,
  useTheme,
  type AccentName,
  type ThemeName,
} from "@/ui/theme";

// Appearance: the open project's empty-session background first, shown as it
// will look, then light, dark or the phone's own as a native segmented
// control, the theme both are drawn in as a list, and how the transcript
// shows tool calls. An accent can be picked over any theme's own.
export default function AppearanceScreen() {
  const styles = useStyles();
  const t = useT();
  const { projectId } = useLocalSearchParams<{ projectId?: string }>();
  const project = projectForRoute(useWorkspaceProjects().projects, projectId);
  return (
    <SettingsPage>
      <PreferenceStatus />
      <LanguageList />
      {project ? (
        <>
          <SectionHeading style={styles.heading}>
            {t("app.appearance.backgroundHeading")}
          </SectionHeading>
          <BackgroundSection projectId={project.id} />
        </>
      ) : null}
      <SectionHeading style={styles.heading}>
        {t("app.appearance.colorSchemeHeading")}
      </SectionHeading>
      <SchemeControl />
      <ThemeList />
      <AccentPicker />
      <TranscriptSection />
    </SettingsPage>
  );
}

/** The interface language, listed first: the phone's own, or one of ours. */
function LanguageList() {
  const t = useT();
  const colors = useColors();
  const styles = useStyles();
  const [preference, setPreference] = useLanguagePreference();
  const options: {
    value: LanguagePreference;
    label: string;
    accessibilityLanguage?: string;
  }[] = [
    { value: "system", label: t("settings.language.system") },
    { value: "en", label: LOCALE_NAMES.en, accessibilityLanguage: "en" },
    {
      value: "zh-CN",
      label: LOCALE_NAMES["zh-CN"],
      accessibilityLanguage: "zh-CN",
    },
  ];
  return (
    <>
      <SectionHeading style={[styles.heading, styles.firstHeading]}>
        {t("settings.language.heading")}
      </SectionHeading>
      <View style={styles.card}>
        {options.map((option, index) => (
          <Fragment key={option.value}>
            {index > 0 ? <View style={styles.divider} /> : null}
            <SettingsRow
              label={option.label}
              accessibilityRole="radio"
              accessibilityLanguage={option.accessibilityLanguage}
              accessibilityState={{ checked: option.value === preference }}
              showChevron={false}
              accessory={
                option.value === preference ? (
                  <Icon name="check" size={18} color={colors.accent} />
                ) : null
              }
              onPress={() => {
                if (option.value === preference) return;
                void Haptics.selectionAsync();
                setPreference(option.value);
              }}
            />
          </Fragment>
        ))}
      </View>
    </>
  );
}

const SCHEMES = [
  { value: "system", labelKey: "app.appearance.schemeSystem" },
  { value: "light", labelKey: "app.appearance.schemeLight" },
  { value: "dark", labelKey: "app.appearance.schemeDark" },
] as const satisfies { value: AppearancePreference; labelKey: string }[];

/** Light, dark or the phone's own, as iOS's own segmented control. */
function SchemeControl() {
  const [preference, setPreference] = useAppearancePreference();
  const colors = useColors();
  const styles = useStyles();
  const t = useT();
  // SwiftUI's segmented picker has no Android view; a row of buttons stands in.
  if (Platform.OS === "android") return (
    <View style={styles.segments}>
      {SCHEMES.map((option) => {
        const selected = preference === option.value;
        return (
          <Pressable
            key={option.value}
            accessibilityRole="button"
            accessibilityState={{ selected }}
            onPress={() => {
              void Haptics.selectionAsync();
              setPreference(option.value);
            }}
            style={[styles.segment, selected && { backgroundColor: colors.surfaceRaised }]}
          >
            <Text style={styles.segmentLabel}>
              {t(option.labelKey)}
            </Text>
          </Pressable>
        );
      })}
    </View>
  );
  return (
    <Host matchContents={{ vertical: true }}>
      <Picker
        selection={preference}
        onSelectionChange={(value) => {
          void Haptics.selectionAsync();
          setPreference(value as AppearancePreference);
        }}
        modifiers={[pickerStyle("segmented")]}
      >
        {SCHEMES.map((option) => (
          <NativeText key={option.value} modifiers={[tag(option.value)]}>
            {t(option.labelKey)}
          </NativeText>
        ))}
      </Picker>
    </Host>
  );
}

const THEME_NAMES = Object.keys(THEMES) as ThemeName[];

function ThemeList() {
  const colors = useColors();
  const styles = useStyles();
  const theme = useTheme();
  const t = useT();
  // The tapped row checks at once; the app redraws in its theme a frame
  // later, so the tap answers before that work starts.
  const [tapped, setTapped] = useState<ThemeName | null>(null);
  const shown = tapped ?? theme;
  const pick = (name: ThemeName) => {
    if (name === shown) return;
    void Haptics.selectionAsync();
    setTapped(name);
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        setTheme(name);
        setTapped(null);
      }),
    );
  };
  return (
    <>
      <SectionHeading style={styles.heading}>{t("app.appearance.themeHeading")}</SectionHeading>
      <View style={styles.card}>
        {THEME_NAMES.map((name, index) => (
          <Fragment key={name}>
            {index > 0 ? <View style={styles.divider} /> : null}
            <SettingsRow
              icon={<Swatch name={name} />}
              label={THEMES[name].label}
              accessibilityRole="radio"
              accessibilityState={{ checked: name === shown }}
              showChevron={false}
              accessory={
                name === shown ? (
                  <Icon name="check" size={18} color={colors.accent} />
                ) : null
              }
              onPress={() => pick(name)}
            />
          </Fragment>
        ))}
      </View>
    </>
  );
}

const ACCENT_NAMES: AccentName[] = ["theme", ...(Object.keys(ACCENTS) as AccentName[])];

/** The accent over whatever theme is picked: the theme's own first, then a
 *  row of colours, each in the scheme in use. */
function AccentPicker() {
  const styles = useStyles();
  const scheme = useScheme();
  const theme = useTheme();
  const accent = useAccent();
  const t = useT();
  // As the theme list: the tap answers before the app redraws.
  const [tapped, setTapped] = useState<AccentName | null>(null);
  const shown = tapped ?? accent;
  const pick = (name: AccentName) => {
    if (name === shown) return;
    void Haptics.selectionAsync();
    setTapped(name);
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        setAccent(name);
        setTapped(null);
      }),
    );
  };
  return (
    <>
      <SectionHeading style={styles.heading}>{t("app.appearance.accentHeading")}</SectionHeading>
      <View style={[styles.card, styles.accents]}>
        {ACCENT_NAMES.map((name) => {
          const fill =
            name === "theme"
              ? paletteFor(scheme, theme, "theme").accent
              : ACCENTS[name][scheme];
          const label = name === "theme" ? t("app.appearance.themeAccentLabel", { theme: THEMES[theme].label }) : ACCENTS[name].label;
          const selected = name === shown;
          return (
            <Pressable
              key={name}
              accessibilityRole="radio"
              accessibilityLabel={label}
              accessibilityState={{ checked: selected }}
              hitSlop={4}
              onPress={() => pick(name)}
              style={[styles.accentRing, selected && { borderColor: fill }]}
            >
              <View style={[styles.accentDot, { backgroundColor: fill }]}>
                {name === "theme" ? (
                  <View style={styles.accentThemeMark} />
                ) : selected ? (
                  <Icon name="check" size={14} color="#ffffff" />
                ) : null}
              </View>
            </Pressable>
          );
        })}
      </View>
      <Text style={styles.note}>
        {shown === "theme"
          ? t("app.appearance.themeAccentNote", { theme: THEMES[theme].label })
          : t("app.appearance.accentNote", { accent: ACCENTS[shown].label })}
      </Text>
    </>
  );
}

/** Tool calls folded to their phase's label until tapped, on by default. */
function TranscriptSection() {
  const styles = useStyles();
  const [collapsed, setCollapsed] = useCollapsedToolCalls();
  const t = useT();
  return (
    <>
      <SectionHeading style={styles.heading}>{t("app.appearance.transcriptHeading")}</SectionHeading>
      <View style={styles.card}>
        <SettingsToggle
          icon="wrench"
          label={t("app.appearance.collapseToolCalls")}
          checked={collapsed}
          change={setCollapsed}
        />
      </View>
      <Text style={styles.note}>
        {t("app.appearance.collapseToolCallsNote")}
      </Text>
    </>
  );
}

/** A theme in both schemes at once: its light and dark backgrounds split
 *  across a circle, its accent at the centre. */
function Swatch({ name }: { name: ThemeName }) {
  const styles = useStyles();
  // The theme as it comes, before any accent picked over it.
  const light = paletteFor("light", name, "theme");
  const dark = paletteFor("dark", name, "theme");
  return (
    <View style={styles.swatch}>
      <View style={[styles.swatchHalf, { backgroundColor: light.surface }]} />
      <View style={[styles.swatchHalf, { backgroundColor: dark.surface }]} />
      <View style={[styles.swatchAccent, { backgroundColor: dark.accent }]} />
    </View>
  );
}

/** The project's empty-session background: the photo as the session shows
 *  it, picked, changed or removed here, and how strongly it shows. */
function BackgroundSection({ projectId }: { projectId: string }) {
  const colors = useColors();
  const styles = useStyles();
  const controls = useEmptyBackground(projectId);
  const { settings, background, busy } = controls;
  const t = useT();
  return (
    <View style={[styles.card, styles.backgroundCard]}>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={t(settings.image ? "app.appearance.changePhoto" : "app.appearance.choosePhoto")}
        accessibilityState={{ busy }}
        onPress={() => void controls.pickImage()}
        style={[styles.preview, { backgroundColor: colors.background }]}
      >
        {background ? (
          <Image
            source={background.source}
            resizeMode="cover"
            style={[StyleSheet.absoluteFill, { opacity: background.opacity }]}
          />
        ) : null}
        {busy ? (
          <ActivityIndicator color={colors.muted} />
        ) : settings.image ? null : (
          <View style={styles.previewEmpty}>
            <Icon name="image" size={26} color={colors.muted} />
            <Text style={styles.previewHint}>{t("app.appearance.choosePhotoHint")}</Text>
          </View>
        )}
      </Pressable>

      <View style={styles.backgroundRows}>
        {settings.image ? (
          <>
            <View style={styles.visibility}>
              {Platform.OS === "android" ? (
                <UniversalHost style={styles.slider}>
                  <UniversalSlider
                    value={settings.opacity}
                    min={OPACITY_RANGE.min}
                    max={OPACITY_RANGE.max}
                    onValueChange={controls.setOpacity}
                  />
                </UniversalHost>
              ) : <Host style={styles.slider}>
                <Slider
                  value={settings.opacity}
                  min={OPACITY_RANGE.min}
                  max={OPACITY_RANGE.max}
                  step={0.01}
                  onValueChange={controls.setOpacity}
                  modifiers={[
                    tint(colors.accent),
                    accessibilityLabel(t("app.appearance.backgroundVisibility")),
                  ]}
                />
              </Host>}
            </View>
            <View style={styles.divider} />
          </>
        ) : null}
        <SettingsRow
          icon="image"
          label={t(settings.image ? "app.appearance.changePhoto" : "app.appearance.choosePhoto")}
          onPress={() => void controls.pickImage()}
        />
        {settings.image ? (
          <>
            <View style={styles.divider} />
            <SettingsRow
              icon="trash"
              label={t("app.appearance.removePhoto")}
              showChevron={false}
              destructive
              onPress={controls.removeImage}
            />
          </>
        ) : null}
      </View>
    </View>
  );
}

const useStyles = themedStyles((colors) => ({
  heading: {
    color: colors.muted,
    fontSize: 15,
    marginTop: 24,
    marginBottom: 8,
    marginLeft: 16,
  },
  card: {
    backgroundColor: colors.surface,
    borderRadius: radii.card,
    borderCurve: "continuous",
    paddingHorizontal: 10,
    paddingVertical: 6,
  },
  // Inset to the rows' labels, past their icons.
  divider: {
    height: StyleSheet.hairlineWidth,
    marginLeft: 40,
    backgroundColor: colors.stroke,
  },
  note: {
    color: colors.muted,
    fontSize: 13,
    lineHeight: 18,
    marginTop: 8,
    marginHorizontal: 16,
  },
  firstHeading: {
    marginTop: 4,
  },
  pressed: {
    opacity: 0.7,
  },
  backgroundCard: {
    paddingVertical: 12,
    paddingHorizontal: 12,
    gap: 4,
  },
  preview: {
    minHeight: 220,
    borderRadius: radii.card - 8,
    overflow: "hidden",
    alignItems: "center",
    justifyContent: "center",
    borderWidth: StyleSheet.hairlineWidth,
    borderColor: colors.stroke,
  },
  previewEmpty: {
    alignItems: "center",
    gap: 8,
  },
  previewHint: {
    color: colors.muted,
    fontSize: 15,
  },
  // Under the preview, in line with the other cards' rows.
  backgroundRows: {
    marginTop: 6,
    marginHorizontal: -2,
  },
  swatch: {
    width: 24,
    height: 24,
    borderRadius: 12,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    overflow: "hidden",
    borderWidth: StyleSheet.hairlineWidth,
    borderColor: colors.stroke,
  },
  swatchHalf: {
    flex: 1,
    alignSelf: "stretch",
  },
  swatchAccent: {
    position: "absolute",
    width: 10,
    height: 10,
    borderRadius: 5,
  },
  accents: {
    flexDirection: "row",
    flexWrap: "wrap",
    justifyContent: "space-between",
    paddingHorizontal: 12,
    paddingVertical: 12,
    rowGap: 10,
  },
  // A ring that takes the accent's colour once it is the one picked.
  accentRing: {
    width: 38,
    height: 38,
    borderRadius: 19,
    borderWidth: 2,
    borderColor: "transparent",
    alignItems: "center",
    justifyContent: "center",
  },
  accentDot: {
    width: 28,
    height: 28,
    borderRadius: 14,
    alignItems: "center",
    justifyContent: "center",
  },
  // The theme's own: a small hollow centre, so it reads as "default".
  accentThemeMark: {
    width: 10,
    height: 10,
    borderRadius: 5,
    borderWidth: 2,
    borderColor: "#ffffff",
  },
  visibility: {
    paddingVertical: 4,
    paddingHorizontal: 6,
  },
  slider: {
    height: 44,
  },
  segments: {
    flexDirection: "row",
    padding: 3,
    borderRadius: 10,
    backgroundColor: colors.surface,
  },
  segment: {
    flex: 1,
    alignItems: "center",
    paddingVertical: 8,
    borderRadius: 8,
  },
  segmentLabel: {
    color: colors.content,
    fontSize: 14,
    fontWeight: "500",
  },
}));
