import { router, useLocalSearchParams } from "expo-router";
import { Fragment } from "react";
import { Pressable, StyleSheet, Text, View } from "react-native";

import { PixelMascot } from "@/features/mascots/PixelMascot";
import { ProjectMascot } from "@/features/mascots/ProjectMascot";
import { useMonoModel } from "@/features/models/useMonoModel";
import { ContributionGraph } from "@/features/visuals/charts";
import { ProviderLogo } from "@/features/sessions/ProviderLogo";
import { SettingsPage, SettingsRow } from "@/features/settings/SettingsUI";
import { MonoDocumentRows } from "@/features/workspace/MonoDocuments";
import { useMonoProfile, type MonoProfile } from "@/features/workspace/monoProfile";
import { useWorkspaceMonos, useWorkspaceProjects } from "@/features/workspace/WorkspaceProvider";
import { useT } from "@/i18n/i18n";
import { Icon } from "@/ui/Icon";
import { SectionHeading } from "@/ui/SectionHeading";
import { LoadingIndicator, StatusMessage } from "@/ui/StatusAnnouncement";
import { radii, themedStyles, useColors } from "@/ui/theme";

/** Documents shown on the profile before "See all". */
const DOCUMENTS_SHOWN = 5;

// A Mono's profile, as the desktop's details sidebar has it without its
// Changes: who it is and the model it runs on, with Edit under, then its day,
// its contributions, what it does next, the documents it wrote and the
// projects it works in.
export default function MonoProfileScreen() {
  const { monoId } = useLocalSearchParams<{ monoId: string }>();
  const { monos } = useWorkspaceMonos();
  const { allProjects } = useWorkspaceProjects();
  const mono = monos.find((m) => m.id === monoId);
  const { profile, error, refreshing, refresh } = useMonoProfile(monoId);
  const { model, harness, effort } = useMonoModel(mono);
  const styles = useStyles();
  const colors = useColors();
  const t = useT();
  if (!mono) return null;
  const assigned = allProjects.filter((project) => mono.projectIds.includes(project.id));
  return (
    <SettingsPage onRefresh={refresh} refreshing={refreshing}>
      <View style={styles.identity}>
        <PixelMascot name={mono.mascot} color={mono.color} status={mono.status} size={88} />
        <Text style={styles.name} numberOfLines={1}>{mono.name}</Text>
        {model ? (
          <View style={styles.model}>
            {harness ? <ProviderLogo harness={harness} size={15} /> : null}
            <Text style={styles.status} numberOfLines={1}>
              {model}
              {effort ? <Text style={styles.effort}> {effort}</Text> : null}
            </Text>
          </View>
        ) : null}
        <Pressable
          accessibilityRole="button"
          onPress={() => router.push({ pathname: "/mono-profile/[monoId]/edit", params: { monoId } })}
          style={({ pressed }) => [styles.edit, pressed && styles.pressed]}
        >
          <Text style={styles.editLabel}>{t("app.monoProfileIndex.edit")}</Text>
        </Pressable>
      </View>

      {profile ? (
        <Overview profile={profile} name={mono.name} monoId={monoId} />
      ) : error ? (
        <StatusMessage style={styles.note}>{error}</StatusMessage>
      ) : (
        <LoadingIndicator
          color={colors.muted}
          style={styles.loading}
          label={t("common.loadingProfile")}
        />
      )}

      <SectionHeading style={styles.heading}>{t("app.monoProfileIndex.projectsHeading")}</SectionHeading>
      <View style={styles.card}>
        {assigned.map((project) => (
          <Fragment key={project.id}>
            <SettingsRow
              icon={<ProjectMascot project={project.id} color={project.color} name={project.mascot} />}
              label={project.name}
              showChevron={false}
            />
            <View style={styles.divider} />
          </Fragment>
        ))}
        {/* Last in the list: picks which of the desktop's projects it works in. */}
        <Pressable
          accessibilityRole="button"
          onPress={() => router.push({ pathname: "/mono-profile/[monoId]/projects", params: { monoId } })}
          style={({ pressed }) => [styles.addRow, pressed && styles.pressed]}
        >
          <View style={styles.addIcon}>
            <Icon name="add" size={18} color={colors.accent} />
          </View>
          <Text style={styles.addLabel}>
            {assigned.length
              ? t("app.monoProfileIndex.assignProjects")
              : t("app.monoProfileIndex.assignProject")}
          </Text>
        </Pressable>
      </View>
      {assigned.length ? null : (
        <Text style={styles.note}>{t("app.monoProfileIndex.noProjectNote")}</Text>
      )}
    </SettingsPage>
  );
}

function Overview({ profile, name, monoId }: { profile: MonoProfile; name: string; monoId: string }) {
  const styles = useStyles();
  const colors = useColors();
  const { today, contributions } = profile;
  const t = useT();
  // A habit or document opens beside the profile, inside its sheet.
  const openHabit = (habitId: string) =>
    router.push({ pathname: "/mono-profile/[monoId]/habit", params: { monoId, habitId } });
  return (
    <>
      <SectionHeading style={styles.heading}>{t("app.monoProfileIndex.todayHeading")}</SectionHeading>
      <View style={styles.tiles}>
        <Tile value={String(today.merged)} label={t("app.monoProfileIndex.prsMerged")} />
        <Tile
          value={
            <Text style={styles.figure}>
              <Text style={{ color: colors.additions }}>+{today.additions.toLocaleString()}</Text>
              <Text style={{ color: colors.deletions }}> −{today.deletions.toLocaleString()}</Text>
            </Text>
          }
          label={t("app.monoProfileIndex.linesChanged")}
        />
        <Tile value={String(today.sessions)} label={t("app.monoProfileIndex.sessions")} />
        <Tile value={`${today.habitsRan}/${today.habitsTotal}`} label={t("app.monoProfileIndex.habitsRun")} />
      </View>

      <SectionHeading style={styles.heading}>{t("app.monoProfileIndex.contributionsHeading")}</SectionHeading>
      <View style={[styles.card, styles.padded]}>
        <View style={styles.contributionsLine}>
          <Text style={styles.total}>{contributions.total.toLocaleString()}</Text>
          <Text style={styles.caption}>{t("app.monoProfileIndex.contributionsCaption")}</Text>
          {contributions.streak > 1 ? (
            <Text style={[styles.caption, styles.streak]}>
              {t("app.monoProfileIndex.streak", { days: contributions.streak })}
            </Text>
          ) : null}
        </View>
        <ContributionGraph levels={contributions.levels} />
      </View>

      <SectionHeading style={styles.heading}>{t("app.monoProfileIndex.upNextHeading")}</SectionHeading>
      <View style={styles.card}>
        {profile.upNext.length ? (
          profile.upNext.map((habit, index) => (
            <Fragment key={habit.id}>
              {index > 0 ? <View style={styles.divider} /> : null}
              <Pressable
                accessibilityRole="button"
                onPress={() => openHabit(habit.id)}
                style={({ pressed }) => [styles.listRow, pressed && styles.pressed]}
              >
                <View style={styles.listIcon}>
                  <Icon name={habit.running ? "terminal" : "automation"} size={18} color={colors.content} />
                </View>
                <View style={styles.listText}>
                  <Text style={styles.listTitle} numberOfLines={1}>{habit.name}</Text>
                  <Text style={styles.listDetail} numberOfLines={1}>{habit.schedule}</Text>
                </View>
                <Text style={styles.listDetail}>{habit.when}</Text>
              </Pressable>
            </Fragment>
          ))
        ) : (
          <Text style={styles.empty}>{t("app.monoProfileIndex.nothingScheduled", { name })}</Text>
        )}
      </View>

      {profile.habits.length ? (
        <>
          <SectionHeading style={styles.heading}>{t("app.monoProfileIndex.habitsHeading")}</SectionHeading>
          <View style={styles.card}>
            {profile.habits.map((habit, index) => (
              <Fragment key={habit.id}>
                {index > 0 ? <View style={styles.divider} /> : null}
                <SettingsRow
                  icon="automation"
                  label={habit.name}
                  value={habit.enabled ? habit.schedule : t("app.monoProfileIndex.paused")}
                  onPress={() => openHabit(habit.id)}
                />
              </Fragment>
            ))}
          </View>
        </>
      ) : null}

      <SectionHeading style={styles.heading}>{t("app.monoProfileIndex.documentsHeading")}</SectionHeading>
      <View style={styles.card}>
        {/* The newest few; "See all" under them opens the rest. */}
        <MonoDocumentRows monoId={monoId} documents={profile.documents} limit={DOCUMENTS_SHOWN} />
      </View>
    </>
  );
}

function Tile({ value, label }: { value: string | React.ReactElement; label: string }) {
  const styles = useStyles();
  return (
    <View style={styles.tile}>
      {typeof value === "string" ? <Text style={styles.figure}>{value}</Text> : value}
      <Text style={styles.caption}>{label}</Text>
    </View>
  );
}

/** How long ago, in the desktop's short form: now, 5m, 3h, 2d. */
const useStyles = themedStyles((colors) => ({
  // Up under the sheet's header, which has no title of its own here.
  identity: {
    alignItems: "center",
    gap: 8,
    marginTop: -12,
  },
  model: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    paddingHorizontal: 24,
  },
  effort: {
    color: colors.faint,
  },
  // As a settings row, so it lines up with the projects above it.
  addRow: {
    flexDirection: "row",
    alignItems: "center",
    minHeight: 52,
    paddingVertical: 8,
  },
  addIcon: {
    width: 36,
    height: 36,
    marginRight: 4,
    alignItems: "center",
    justifyContent: "center",
  },
  addLabel: {
    color: colors.accent,
    fontSize: 17,
  },
  // Close under the mascot, whose sprite already leaves room around it.
  name: {
    marginTop: -6,
    color: colors.content,
    fontSize: 24,
    fontWeight: "700",
  },
  status: {
    flexShrink: 1,
    color: colors.muted,
    fontSize: 15,
  },
  edit: {
    marginTop: 6,
    paddingHorizontal: 22,
    paddingVertical: 8,
    borderRadius: radii.pill,
    backgroundColor: colors.surface,
  },
  editLabel: {
    color: colors.accent,
    fontSize: 15,
    fontWeight: "600",
  },
  pressed: {
    opacity: 0.6,
  },
  loading: {
    marginTop: 32,
  },
  heading: {
    color: colors.muted,
    fontSize: 15,
    marginTop: 24,
    marginBottom: 8,
    marginLeft: 16,
  },
  note: {
    color: colors.muted,
    fontSize: 13,
    lineHeight: 18,
    marginTop: 16,
    marginHorizontal: 16,
    textAlign: "center",
  },
  card: {
    backgroundColor: colors.surface,
    borderRadius: radii.card,
    borderCurve: "continuous",
    paddingHorizontal: 10,
    paddingVertical: 6,
  },
  padded: {
    paddingHorizontal: 16,
    paddingVertical: 14,
    gap: 12,
  },
  divider: {
    height: StyleSheet.hairlineWidth,
    marginLeft: 40,
    backgroundColor: colors.stroke,
  },
  empty: {
    color: colors.muted,
    fontSize: 14,
    lineHeight: 20,
    paddingHorizontal: 8,
    paddingVertical: 12,
  },
  tiles: {
    flexDirection: "row",
    flexWrap: "wrap",
    gap: 10,
  },
  tile: {
    flexBasis: "47%",
    flexGrow: 1,
    backgroundColor: colors.surface,
    borderRadius: radii.card,
    borderCurve: "continuous",
    paddingHorizontal: 16,
    paddingVertical: 14,
    gap: 4,
  },
  figure: {
    color: colors.content,
    fontSize: 22,
    fontWeight: "600",
    fontVariant: ["tabular-nums"],
  },
  caption: {
    color: colors.muted,
    fontSize: 13,
  },
  contributionsLine: {
    flexDirection: "row",
    alignItems: "baseline",
    gap: 6,
  },
  total: {
    color: colors.content,
    fontSize: 17,
    fontWeight: "600",
    fontVariant: ["tabular-nums"],
  },
  streak: {
    marginLeft: "auto",
  },
  // As a settings row, so habits and documents sit like the projects do.
  listRow: {
    flexDirection: "row",
    alignItems: "center",
    minHeight: 52,
    paddingVertical: 8,
    paddingRight: 8,
  },
  listIcon: {
    width: 36,
    height: 36,
    marginRight: 4,
    alignItems: "center",
    justifyContent: "center",
  },
  listText: {
    flex: 1,
    gap: 2,
  },
  listTitle: {
    color: colors.content,
    fontSize: 17,
  },
  listDetail: {
    color: colors.muted,
    fontSize: 13,
  },
}));
