import { Host, HStack, Label, Menu, Picker, Spacer } from "@expo/ui/swift-ui";
import {
  accessibilityLabel,
  contentShape,
  frame,
  pickerStyle,
  shapes,
  tag,
} from "@expo/ui/swift-ui/modifiers";
import { router, useGlobalSearchParams, usePathname } from "expo-router";
import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Image, Platform, Pressable, ScrollView, StyleSheet, Text, TextInput, View } from "react-native";
import Animated from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { useCatalog, useConnectionState, useMonoTools } from "@/features/connection/ConnectionProvider";
import { PixelMascot } from "@/features/mascots/PixelMascot";
import { ProjectMascot } from "@/features/mascots/ProjectMascot";
import { plainText } from "@/features/sessions/markdownParser";
import { pendingRequests, requestLabel, requestSummary } from "@/features/sessions/pendingRequests";
import { HEADER_GAP, HEADER_HEIGHT, useKeyboardLift } from "@/features/sessions/SessionScreen";
import { t as tNow, useT, type MessageKey, type TFunction } from "@/i18n/i18n";
import { NATSU_MARK } from "@/ui/brand";
import { ChoiceMenu } from "@/ui/ChoiceMenu";
import { CircleButton } from "@/ui/CircleButton";
import { useWarmDitherLoading } from "@/ui/DitherLoading";
import { GradualBlur } from "@/ui/GradualBlur";
import { Icon, type IconName } from "@/ui/Icon";
import { LiquidView } from "@/ui/LiquidView";
import { isModalRoute } from "@/ui/SceneFade";
import { AnimationsPaused } from "@/ui/AnimationsPaused";
import { useDrawerActions, useDrawerOpen } from "@/ui/ScenePager";
import { Shimmer } from "@/ui/Shimmer";
import { StatusMessage } from "@/ui/StatusAnnouncement";
import { radii, themedStyles, useColors, useScheme } from "@/ui/theme";

import { drawerRows, projectUnread, type Filter, type Show } from "./drawerRows";
import { useUnreadMonos } from "./monoSeen";
import { onMonoCreated } from "./newMono";
import { pickProject } from "./projectPick";
import { projectForRoute } from "./routing";
import type { Mono, Project } from "./types";
import { useWorkspaceMonos, useWorkspaceProjects } from "./WorkspaceProvider";

/** As the composer's pill, so the drawer's foot lines up with a chat's. */
const FOOTER_HEIGHT = 50;
/** How far past the header and footer the blur keeps fading. */
const FADE = 16;
/** The Natsu mark in the header. */
const MARK = 38;
/** A Mono row's mascot, as a chat list's avatar. */
const AVATAR = 40;
/** The rows' inset and their own padding, so a Mono's figure lines up with
 *  the header's buttons. */
const LIST_INSET = 6;
const ROW_INSET = 10;
const ROW_GAP = 14;

/**
 * The phone's counterpart of the desktop's rail, laid out as a messaging
 * app's chat list: the Natsu mark, the filter and a new Mono up top, level
 * with a screen's header; the Monos with their latest line and when; and at
 * Projects under their own label, and at the foot settings and search, level
 * with a screen's composer. Picking one switches the screen under it as the
 * drawer shuts.
 */
export function WorkspaceDrawer() {
  const drawer = useDrawerActions();
  const open = useDrawerOpen();
  // The switch's loading cover, drawn while the drawer is open to be picked from.
  useWarmDitherLoading(open);
  const insets = useSafeAreaInsets();
  const colors = useColors();
  const styles = useStyles();
  const t = useT();
  const { projects } = useWorkspaceProjects();
  const { monos: roster } = useWorkspaceMonos();
  const { pairing, connected } = useConnectionState();
  const catalog = useCatalog();
  const owner = pairing?.desktop.fingerprint;
  const currentOwner = useRef(owner);
  useLayoutEffect(() => {
    currentOwner.current = owner;
    return () => { currentOwner.current = undefined; };
  }, [owner]);
  const attention = useMemo(
    () => pendingRequests(projects, roster, catalog?.sessions ?? []),
    [projects, roster, catalog?.sessions],
  );
  const tools = useMonoTools();
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  const [show, setShow] = useState<Show>("both");
  const unread = useUnreadMonos(pairing?.desktop.fingerprint, roster);
  const pathname = usePathname();
  const params = useGlobalSearchParams<{ projectId?: string; monoId?: string; sessionId?: string }>();
  const onMono = pathname.startsWith("/mono/");
  const onProject = pathname.startsWith("/project/");
  const activeMono = onMono ? params.monoId : undefined;
  const activeProject = onProject
    ? projectForRoute(projects, params.projectId)?.id
    : undefined;

  const { listedMonos, listedProjects, unsupported, empty } = useMemo(
    () => drawerRows(projects, roster, catalog?.sessions ?? [], unread, show, filter, query, connected),
    [projects, roster, catalog?.sessions, unread, show, filter, query, connected],
  );
  const constraints = [
    show !== "both" && t(SHOWS.find(option => option.value === show)!.labelKey),
    filter !== "all" && t(FILTERS.find(option => option.value === filter)!.labelKey),
    query.trim(),
  ].filter(Boolean).join(" · ");

  // The drawer shuts at once over a loading cover, and the next screen is
  // built only once it is shut, so building it can't hitch the motion. Same
  // kind to same kind only swaps the params, so the frame stays mounted.
  const openProject = (id: string) => {
    if (id === activeProject) return drawer.close();
    drawer.closeThen(() => {
      // The project route takes a pick in place; any other screen is replaced.
      if (!pickProject(id))
        router.replace({ pathname: "/project/[projectId]", params: { projectId: id } });
    });
  };
  const openMono = (id: string) => {
    if (id === activeMono) return drawer.close();
    // Mono to Mono only swaps the conversation in the same screen, which is
    // light enough to switch as the drawer shuts.
    if (onMono) {
      drawer.close();
      return router.setParams({ monoId: id, expected: undefined, owner: undefined });
    }
    drawer.closeThen(() =>
      router.replace({ pathname: "/mono/[monoId]", params: { monoId: id } }),
    );
  };
  const openSheet = (href: "/settings" | "/mono-new") => {
    if (isModalRoute(pathname)) return;
    const push = () => router.push(href);
    // Android presents the modal inside the translated scene. iOS presents
    // above it and returns to the open drawer after dismissal.
    if (Platform.OS === "android") drawer.closeThen(push);
    else push();
  };
  const openRequest = (item: (typeof attention.requests)[number]) => {
    if (!owner || isModalRoute(pathname)) return;
    drawer.closeThen(() => {
      if (currentOwner.current !== owner) return;
      // The catalog is a destination hint, never an actionable request.
      // The destination watch supplies the current instance and its text.
      if (item.kind === "mono") {
        const target = { monoId: item.mono.id, expected: item.mono.waiting ?? "request", owner };
        if (onMono) router.setParams(target);
        else router.replace({ pathname: "/mono/[monoId]", params: target });
        return;
      }
      const target = {
        projectId: item.project.id, sessionId: item.session.id,
        expected: item.session.waiting, owner,
      };
      if (onProject && params.sessionId === item.session.id) router.setParams(target);
      else router.push({ pathname: "/project/[projectId]/session/[sessionId]", params: target });
    });
  };
  const openCreated = useRef(openMono);
  useEffect(() => {
    openCreated.current = openMono;
  });
  useEffect(() => onMonoCreated((monoId) => openCreated.current(monoId)), []);

  const headerTop = insets.top + HEADER_GAP;
  const headerBottom = headerTop + HEADER_HEIGHT + 12;
  const footerBottom = Math.max(insets.bottom, 12);
  const [footerHeight, setFooterHeight] = useState(FOOTER_HEIGHT);
  const footerTop = footerBottom + footerHeight + 12;
  // The search rides the keyboard, resting just above it.
  const searchInput = useRef<TextInput>(null);
  const lift = useKeyboardLift(footerBottom - 10, Platform.OS === "android" ? searchInput : undefined);
  const requests = Platform.OS === "android" && owner ? attention.requests : [];

  return (
    // A shut drawer's mascots hold still; they move again as it opens.
    <AnimationsPaused value={!open}>
      <View style={styles.container}>
        <ScrollView
          style={StyleSheet.absoluteFill}
          contentContainerStyle={{ paddingTop: headerBottom, paddingBottom: footerTop + FADE }}
          scrollIndicatorInsets={{ top: headerBottom, bottom: footerTop }}
          showsVerticalScrollIndicator={false}
          keyboardShouldPersistTaps="handled"
          keyboardDismissMode="on-drag"
        >
          {requests.length ? (
            <View style={[styles.list, styles.requests]}>
              <Text accessibilityRole="header" style={styles.sectionLabel}>
                {t(connected ? "sessions.pending.heading" : "sessions.pending.cached", { count: requests.length })}
              </Text>
              {requests.map((item) => {
                const source = item.kind === "mono" ? item.mono.name : item.project.name;
                const title = item.kind === "mono" ? source : item.session.title;
                const waiting = item.kind === "mono" ? item.mono.waiting : item.session.waiting;
                const status = requestLabel(waiting, t) ?? t("workspace.workspaceDrawer.monoNeedsYou");
                const detail = item.kind === "mono" ? status : `${status} · ${source}`;
                return (
                  <Pressable
                    key={item.kind === "mono" ? `mono:${item.mono.id}` : `session:${item.session.id}`}
                    accessibilityRole="button"
                    accessibilityLabel={t("sessions.liveSessions.openSession", { title, status: detail })}
                    onPress={() => openRequest(item)}
                    style={({ pressed }) => [styles.projectRow, pressed && styles.rowActive]}
                  >
                    <Icon name={waiting === "approval" ? "lock" : "chat"} size={20} color={colors.content} />
                    <View style={styles.rowText}>
                      <Text style={styles.rowLabel} numberOfLines={1}>{title}</Text>
                      <Text style={styles.requestDetail}>{detail}</Text>
                    </View>
                  </Pressable>
                );
              })}
            </View>
          ) : null}
          {constraints ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={t("workspace.workspaceDrawer.clearConstraints", { constraints })}
              onPress={() => { setShow("both"); setFilter("all"); setQuery(""); }}
              style={({ pressed }) => [styles.constraints, pressed && styles.rowActive]}
            >
              <Text style={styles.constraintText} numberOfLines={2}>{constraints}</Text>
              <Text style={styles.clear}>{t("workspace.workspaceDrawer.clear")}</Text>
            </Pressable>
          ) : null}
          {!connected && (projects.length > 0 || roster.length > 0) ? (
            <Text style={styles.hint}>{t("workspace.workspaceDrawer.cached")}</Text>
          ) : null}
          {unsupported ? <Text style={styles.hint}>{t("workspace.workspaceDrawer.unsupported")}</Text> : null}
          {listedMonos.length ? (
            <View style={styles.list}>
              <Text style={styles.sectionLabel}>{t("workspace.workspaceDrawer.sectionMonos")}</Text>
              {listedMonos.map((mono) => (
                <MonoRow
                  key={mono.id}
                  mono={mono}
                  unread={unread.has(mono.id)}
                  active={mono.id === activeMono}
                  onPress={openMono}
                />
              ))}
            </View>
          ) : null}
          {listedProjects.length ? (
            <View style={[styles.list, listedMonos.length > 0 && styles.section]}>
              <Text style={styles.sectionLabel}>{t("workspace.workspaceDrawer.sectionProjects")}</Text>
              {listedProjects.map((project) => (
                <ProjectRow
                  key={project.id}
                  project={project}
                  pending={requestSummary(attention.byProject.get(project.id), t)}
                  active={project.id === activeProject}
                  onPress={openProject}
                />
              ))}
            </View>
          ) : null}
          {empty && empty !== "unsupported" ? (
            <StatusMessage
              politeness="polite"
              debounceMs={empty === "unavailable" || empty === "none" ? 0 : 400}
              resetKey={`${query}:${filter}:${show}`}
              style={styles.empty}
            >
              {empty === "unavailable" ? t("workspace.workspaceDrawer.unavailable")
                : empty === "none" ? t("workspace.workspaceDrawer.noneYet")
                : empty === "read" ? t("workspace.workspaceDrawer.noUnread")
                : empty === "idle" ? t("workspace.workspaceDrawer.noWork")
                : t("workspace.workspaceDrawer.nothingMatches")}
            </StatusMessage>
          ) : null}
        </ScrollView>

        <GradualBlur edge="top" height={headerBottom + FADE} color={colors.drawer} />
        <GradualBlur edge="bottom" height={footerTop + FADE} color={colors.drawer} />

        <View style={[styles.header, { top: headerTop }]}>
          <Image
            source={NATSU_MARK}
            style={[styles.mark, { tintColor: colors.content }]}
            accessible
            accessibilityRole="image"
            accessibilityLabel="Natsu"
            accessibilityIgnoresInvertColors
          />
          <View style={styles.headerActions}>
            <FilterMenu filter={filter} onFilter={setFilter} show={show} onShow={setShow} />
            {/* The older desktop app can't make a Mono from the phone. */}
            {tools ? <CircleButton icon="add" label={t("workspace.workspaceDrawer.newMonoLabel")} onPress={() => openSheet("/mono-new")} /> : null}
          </View>
        </View>

        <Animated.View
          style={[styles.foot, { bottom: footerBottom }, lift]}
          onLayout={({ nativeEvent }) => setFooterHeight(Math.max(FOOTER_HEIGHT, Math.ceil(nativeEvent.layout.height)))}
        >
          <View style={styles.footer}>
          <CircleButton icon="settings" label={t("workspace.workspaceDrawer.settingsLabel")} onPress={() => openSheet("/settings")} size={FOOTER_HEIGHT} />
          <LiquidView borderRadius={FOOTER_HEIGHT / 2} style={styles.searchFrame} innerStyle={styles.search}>
            <Icon name="search" size={18} color={colors.muted} />
            <TextInput
              ref={searchInput}
              value={query}
              onChangeText={setQuery}
              accessibilityLabel={t("workspace.workspaceDrawer.searchPlaceholder")}
              placeholder={t("workspace.workspaceDrawer.searchPlaceholder")}
              placeholderTextColor={colors.muted}
              keyboardAppearance={useScheme()}
              returnKeyType="search"
              autoCorrect={false}
              clearButtonMode="while-editing"
              style={styles.searchInput}
            />
          </LiquidView>
          </View>
        </Animated.View>
      </View>
    </AnimationsPaused>
  );
}

// Each with its SF Symbol for the iOS menu and its icon for Android's sheet.
const FILTERS: {
  value: Filter;
  labelKey: MessageKey;
  symbol: "tray.full" | "circlebadge" | "bolt";
  icon: IconName;
}[] = [
  { value: "all", labelKey: "workspace.workspaceDrawer.filterAll", symbol: "tray.full", icon: "inbox" },
  { value: "unread", labelKey: "workspace.workspaceDrawer.filterUnread", symbol: "circlebadge", icon: "circle" },
  { value: "working", labelKey: "workspace.workspaceDrawer.filterWorking", symbol: "bolt", icon: "automation" },
];

const SHOWS: {
  value: Show;
  labelKey: MessageKey;
  symbol: "square.stack" | "person.2" | "folder";
  icon: IconName;
}[] = [
  { value: "both", labelKey: "workspace.workspaceDrawer.showBoth", symbol: "square.stack", icon: "layers" },
  { value: "monos", labelKey: "workspace.workspaceDrawer.showMonos", symbol: "person.2", icon: "people" },
  { value: "projects", labelKey: "workspace.workspaceDrawer.showProjects", symbol: "folder", icon: "folder" },
];

/** The round button beside a new Mono: a native menu of which kinds to show
 *  and which of them. Lit while either narrows the list. */
function FilterMenu({
  filter,
  onFilter,
  show,
  onShow,
}: {
  filter: Filter;
  onFilter: (value: Filter) => void;
  show: Show;
  onShow: (value: Show) => void;
}) {
  const t = useT();
  const colors = useColors();
  const on = filter !== "all" || show !== "both";
  // The SwiftUI menu has no Android view, so Android groups the same choices in a sheet.
  if (Platform.OS === "android") return (
    <ChoiceMenu
      label={on ? t("workspace.workspaceDrawer.filterOnLabel") : t("workspace.workspaceDrawer.filterLabel")}
      title={t("workspace.workspaceDrawer.filterTitle")}
      sections={[
      SHOWS.map((option) => ({
        label: t(option.labelKey),
        icon: option.icon,
        selected: show === option.value,
        onPress: () => onShow(option.value),
      })),
      FILTERS.map((option) => ({
        label: t(option.labelKey),
        icon: option.icon,
        selected: filter === option.value,
        onPress: () => onFilter(option.value),
      })),
    ]}>
      <LiquidView borderRadius={HEADER_HEIGHT / 2} innerStyle={filterStyles.round}>
        <Icon name="filter" size={20} color={on ? colors.accent : colors.content} />
      </LiquidView>
    </ChoiceMenu>
  );
  return (
    <View>
      <LiquidView borderRadius={HEADER_HEIGHT / 2} innerStyle={filterStyles.round}>
        <Icon name="filter" size={20} color={on ? colors.accent : colors.content} />
      </LiquidView>
      {/* The native menu lies over the glass, its label an invisible box of
          the button's size, as in SessionFilterMenu. */}
      <Host style={StyleSheet.absoluteFill}>
        <Menu
          modifiers={[accessibilityLabel(on ? t("workspace.workspaceDrawer.filterOnLabel") : t("workspace.workspaceDrawer.filterLabel"))]}
          label={
            <HStack modifiers={[frame({ width: HEADER_HEIGHT, height: HEADER_HEIGHT }), contentShape(shapes.circle())]}>
              <Spacer />
            </HStack>
          }
        >
          <Picker
            selection={show}
            onSelectionChange={(next) => onShow(next as Show)}
            modifiers={[pickerStyle("inline")]}
          >
            {SHOWS.map((option) => (
              <Label key={option.value} title={t(option.labelKey)} systemImage={option.symbol} modifiers={[tag(option.value)]} />
            ))}
          </Picker>
          <Picker
            selection={filter}
            onSelectionChange={(next) => onFilter(next as Filter)}
            modifiers={[pickerStyle("inline")]}
          >
            {FILTERS.map((option) => (
              <Label key={option.value} title={t(option.labelKey)} systemImage={option.symbol} modifiers={[tag(option.value)]} />
            ))}
          </Picker>
        </Menu>
      </Host>
    </View>
  );
}

const filterStyles = StyleSheet.create({
  round: {
    width: HEADER_HEIGHT,
    height: HEADER_HEIGHT,
  },
});

/** A Mono as a chat in a messaging app's list: its mascot, its name and when
 *  it was last active, and under them what it is doing or its last line. */
const MonoRow = memo(function MonoRow({
  mono,
  unread,
  active,
  onPress,
}: {
  mono: Mono;
  /** A reply it sent that the user hasn't seen. */
  unread: boolean;
  active: boolean;
  onPress: (id: string) => void;
}) {
  const t = useT();
  const styles = useStyles();
  // The shimmer only runs where it can be seen.
  const shown = useDrawerOpen();
  const detail = requestLabel(mono.waiting, t) ?? (
    mono.status === "working"
      ? t("workspace.workspaceDrawer.monoWorking")
      : mono.status === "needs-you"
        ? t("workspace.workspaceDrawer.monoNeedsYou")
        : oneLine(mono.lastMessage, t) || t("workspace.workspaceDrawer.monoNoMessages"));
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={[t("workspace.workspaceDrawer.monoRowLabel", { name: mono.name, detail }),
        unread && t("workspace.workspaceDrawer.filterUnread")].filter(Boolean).join(" · ")}
      accessibilityState={{ selected: active }}
      onPress={() => onPress(mono.id)}
      style={({ pressed }) => [styles.row, (active || pressed) && styles.rowActive]}
    >
      <PixelMascot name={mono.mascot} color={mono.color} status={mono.status} size={AVATAR} centered />
      <View style={styles.rowText}>
        <View style={styles.rowTop}>
          <Text style={styles.rowLabel} numberOfLines={1}>
            {mono.name}
          </Text>
          {mono.lastActiveAt ? (
            <Text style={[styles.rowTime, unread && styles.rowTimeUnread]}>{when(mono.lastActiveAt, undefined, t)}</Text>
          ) : null}
        </View>
        <View style={styles.rowTop}>
          {mono.status === "working" && !mono.waiting && shown ? (
            <Shimmer style={[styles.rowDetail, styles.rowDetailFill]}>{detail}</Shimmer>
          ) : (
            <Text
              style={[styles.rowDetail, styles.rowDetailFill, mono.status === "needs-you" && styles.rowNeedsYou]}
              numberOfLines={1}
            >
              {detail}
            </Text>
          )}
          {unread ? <View style={styles.unread} /> : null}
        </View>
      </View>
    </Pressable>
  );
});

/** When a Mono was last active, as a chat list dates its rows: the time
 *  today, Yesterday, else the day. */
export function when(at: number, today = new Date(), t: TFunction = tNow) {
  const date = new Date(at);
  if (date.toDateString() === today.toDateString())
    return date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const yesterday = new Date(today);
  yesterday.setDate(today.getDate() - 1);
  if (date.toDateString() === yesterday.toDateString())
    return t("workspace.workspaceDrawer.yesterday");
  return date.toLocaleDateString([], { month: "short", day: "numeric" });
}

/** The start of a message as one plain line: its markdown read for its
 *  words, so **bold** shows as bold rather than its asterisks. Only as much
 *  as one line can show is read. */
export function oneLine(text: string, t: TFunction = tNow) {
  // A reply that is only a reaction, as the chat shows it, by its emoji.
  const reaction = text.trim().match(/^<reaction>\s*(.{1,16}?)\s*<\/reaction>$/su);
  if (reaction) return t("workspace.workspaceDrawer.reacted", { emoji: reaction[1] });
  return plainText(text.slice(0, 600));
}

/** A project as a row of the list, under the Monos: its mascot and name. */
const ProjectRow = memo(function ProjectRow({
  project,
  pending,
  active,
  onPress,
}: {
  project: Project;
  pending: string;
  active: boolean;
  onPress: (id: string) => void;
}) {
  const styles = useStyles();
  const t = useT();
  const count = projectUnread(project);
  const unread = count ? t("workspace.workspaceDrawer.unreadSessions", { count }) : "";
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={[project.name, pending, unread].filter(Boolean).join(" · ")}
      accessibilityState={{ selected: active }}
      onPress={() => onPress(project.id)}
      style={({ pressed }) => [styles.projectRow, (active || pressed) && styles.rowActive]}
    >
      <View style={styles.projectIcon}>
        <ProjectMascot
          project={project.path}
          name={project.mascot}
          color={project.color}
          size={24}
          active={!pending && project.busy}
        />
      </View>
      <View style={styles.rowText}>
        <Text style={styles.rowLabel} numberOfLines={1}>{project.name}</Text>
        {pending ? <Text style={styles.requestDetail}>{pending}</Text> : null}
        {unread ? <Text style={styles.clear}>{unread}</Text> : null}
      </View>
    </Pressable>
  );
});

const useStyles = themedStyles((colors) => ({
  constraints: { marginHorizontal: LIST_INSET, paddingHorizontal: ROW_INSET, minHeight: 48,
    borderRadius: 14, gap: 12, flexDirection: "row", alignItems: "center" },
  constraintText: { flex: 1, color: colors.content, fontSize: 15 },
  clear: { color: colors.content, fontSize: 14, fontWeight: "600" },
  hint: { color: colors.content, fontSize: 14, marginHorizontal: 16, marginVertical: 8 },
  requests: { marginBottom: 16 },
  requestDetail: { color: colors.content, fontSize: 14 },
  container: {
    flex: 1,
    backgroundColor: colors.drawer,
  },
  header: {
    position: "absolute",
    left: 0,
    right: 0,
    height: HEADER_HEIGHT,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 16,
  },
  headerActions: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  // The Natsu mark, centred on a row's figure below it.
  mark: {
    width: MARK,
    height: MARK,
    marginLeft: LIST_INSET + ROW_INSET + (AVATAR - MARK) / 2 - 16,
  },
  foot: {
    position: "absolute",
    left: 0,
    right: 0,
  },
  section: {
    marginTop: 18,
  },
  // Dimmed heading over each kind, inset like the rows' text.
  sectionLabel: {
    paddingHorizontal: ROW_INSET,
    marginBottom: 4,
    color: colors.muted,
    fontSize: 13,
    fontWeight: "500",
  },
  pressed: {
    opacity: 0.6,
  },
  list: {
    paddingHorizontal: LIST_INSET,
    gap: 2,
  },
  row: {
    flexDirection: "row",
    alignItems: "center",
    gap: ROW_GAP,
    minHeight: 64,
    paddingLeft: ROW_INSET,
    // Clear of the scene's edge, which the drawer meets on the right.
    paddingRight: ROW_INSET + 12,
    paddingVertical: 10,
    borderRadius: radii.card - 6,
    borderCurve: "continuous",
  },
  projectRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: ROW_GAP,
    minHeight: 52,
    paddingHorizontal: ROW_INSET,
    paddingVertical: 8,
    borderRadius: radii.row,
    borderCurve: "continuous",
  },
  // The width of a Mono's figure, so the logo above centres on it either way.
  projectIcon: {
    width: AVATAR,
    alignItems: "center",
  },
  rowActive: {
    backgroundColor: colors.selection,
  },
  rowText: {
    flex: 1,
    minWidth: 0,
    gap: 3,
  },
  rowTop: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  rowLabel: {
    flex: 1,
    color: colors.content,
    fontSize: 17,
    fontWeight: "600",
  },
  rowTime: {
    color: colors.muted,
    fontSize: 14,
    fontVariant: ["tabular-nums"],
  },
  rowTimeUnread: {
    color: colors.accent,
  },
  rowDetail: {
    color: colors.muted,
    fontSize: 15,
  },
  rowDetailFill: {
    flex: 1,
  },
  rowNeedsYou: {
    color: colors.caution,
  },
  unread: {
    width: 10,
    height: 10,
    borderRadius: 5,
    backgroundColor: colors.accent,
  },
  empty: {
    paddingHorizontal: LIST_INSET + ROW_INSET,
    paddingTop: 12,
    color: colors.muted,
    fontSize: 15,
  },
  footer: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingHorizontal: 16,
  },
  searchFrame: {
    flex: 1,
  },
  search: {
    minHeight: FOOTER_HEIGHT,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingHorizontal: 16,
  },
  searchInput: {
    flex: 1,
    minHeight: FOOTER_HEIGHT,
    paddingVertical: 6,
    textAlignVertical: "center",
    color: colors.content,
    fontSize: 17,
  },
}));
