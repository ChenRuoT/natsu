import { router } from "expo-router";
import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";
import {
  ActivityIndicator,
  Alert,
  FlatList,
  Pressable,
  StyleSheet,
  Text,
  View,
  type ListRenderItemInfo,
} from "react-native";

import { useProjectGit, type GitAction, type GitStatus } from "@/features/connection/useProjectGit";
import { PageBottomBlur, useSessionLayout } from "@/features/sessions/SessionScreen";
import type { ChangedFile } from "@/features/workspace/types";
import { FileTypeIcon } from "@/features/files/FileTypeIcon";
import { useT, type TFunction } from "@/i18n/i18n";
import { GradualBlur } from "@/ui/GradualBlur";
import { Icon, type IconName } from "@/ui/Icon";
import { LiquidView } from "@/ui/LiquidView";
import { pillLayout, pillStyles } from "@/ui/pills";
import { StatusMessage } from "@/ui/StatusAnnouncement";
import { withAlpha, themedStyles, useColors } from "@/ui/theme";

import { CommitSheet } from "./CommitSheet";
import { keepDiff } from "./shownDiffs";
import {
  formatCount,
  MONO,
  splitPath,
  STATUS_LETTER,
  useDiffTheme,
  type DiffTheme,
} from "./diffTheme";

/** The commit button: the resting composer's height, so the pages' bottoms match. */
const BAR = 50;
/** How far the blur reaches past the bar. */
const BAR_FADE = 16;
/** The grid every row shares: an inset from the cards' edges, a leading slot
 *  for the branch icon or a file's check circle, and the gap after it, so their
 *  text starts in one column. Section titles start on the leading edge. */
const INSET = 16;
const LEAD = 22;
const LEAD_GAP = 10;
/** A file's type icon before its name. */
const TYPE_ICON = 14;

type SectionId = "staged" | "changes";
type GitRun = (action: GitAction) => Promise<{ pending?: boolean; message?: string; url?: string }>;

type ListRow =
  | {
      kind: "header";
      key: string;
      section: SectionId;
      title: string;
      count: number;
      open: boolean;
      toggleable: boolean;
      loading?: boolean;
      action?: { icon: IconName; label: string; toStaged: boolean };
      /** True when this header is the sole row in its card (empty or collapsed). */
      standalone: boolean;
      /** True when another card precedes this header. */
      gapBefore: boolean;
    }
  | {
      kind: "file";
      key: string;
      file: ChangedFile;
      first: boolean;
      last: boolean;
    }
  | {
      kind: "error";
      key: string;
      message: string;
    };

const keyExtractor = (item: ListRow) => item.key;

/**
 * The project's uncommitted changes, after the desktop's changes panel and
 * diff view: each file with its status, the branch and totals being on the
 * line under the header. Tapping a file opens its
 * unified diff in a bottom sheet. The circle on a file stages or unstages it,
 * and staged files gather above the rest, as in the desktop's panel. A glass
 * button where the composer rests stages everything, or with something staged
 * opens the commit sheet, the desktop's commit box.
 */
export function ChangesView({
  projectId,
  scope,
  worktreePath,
  active,
  fresh = false,
  files,
  loading,
  error,
  onChanged,
  harness,
}: {
  projectId: string;
  scope?: string;
  worktreePath?: string;
  /** Whether the page is showing, so the branch is only read when looked at. */
  active: boolean;
  /** A new worktree yet to be made: nothing to commit or push. */
  fresh?: boolean;
  files: ChangedFile[];
  loading?: boolean;
  error?: string | null;
  /** After a commit or push, to read the changes again. */
  onChanged: () => void;
  /** The composer's harness, which writes commit messages and pull requests. */
  harness?: string;
}) {
  const t = useT();
  const styles = useStyles();
  const diff = useDiffTheme();
  const { pageTop: top, bareBottom, dockBottom } = useSessionLayout();
  const gitRunRef = useRef<GitRun | null>(null);
  const [branchBar, setBranchBar] = useState(false);
  const [measuredBarHeight, setMeasuredBarHeight] = useState(BAR);

  // Staging shown at once, ahead of the desktop's answer: each file's wanted
  // state, kept until the changes are read again after it is done.
  const [wanted, setWanted] = useState<Map<string, { staged: boolean; done: boolean }>>(new Map());
  const [shownFiles, setShownFiles] = useState(files);
  if (shownFiles !== files) {
    setShownFiles(files);
    setWanted((current) =>
      current.size === 0 ? current : new Map([...current].filter(([, entry]) => !entry.done)),
    );
  }
  const [stagingAll, setStagingAll] = useState(false);
  const [collapsed, setCollapsed] = useState<Set<SectionId>>(new Set());
  const toggleSection = useCallback(
    (section: SectionId) =>
      setCollapsed((current) => {
        const next = new Set(current);
        if (!next.delete(section)) next.add(section);
        return next;
      }),
    [],
  );

  const shown = useMemo(
    () =>
      files.map((file) => {
        const entry = wanted.get(file.relative);
        return entry
          ? { ...file, staged: entry.staged, unstaged: !entry.staged }
          : file;
      }),
    [files, wanted],
  );
  // Partly staged files stay with the unstaged ones, their circle half filled.
  const { staged, unstaged } = useMemo(() => {
    const nextStaged: ChangedFile[] = [];
    const nextUnstaged: ChangedFile[] = [];
    for (const file of shown) {
      if (file.staged && !file.unstaged) nextStaged.push(file);
      else nextUnstaged.push(file);
    }
    return { staged: nextStaged, unstaged: nextUnstaged };
  }, [shown]);

  const stagedTotals = useMemo(() => {
    let additions = 0;
    let deletions = 0;
    for (const file of staged) {
      additions += file.additions;
      deletions += file.deletions;
    }
    return { additions, deletions };
  }, [staged]);

  const rows = useMemo<ListRow[]>(() => {
    if (files.length === 0) {
      const emptyRows: ListRow[] = [
        {
          kind: "header",
          key: "header:empty",
          section: "changes",
          title: t("changes.changesView.sectionChanges"),
          count: 0,
          open: false,
          toggleable: false,
          loading: !!loading && !error,
          standalone: true,
          gapBefore: false,
        },
      ];
      if (error) {
        emptyRows.push({ kind: "error", key: "error", message: error });
      }
      return emptyRows;
    }

    const nextRows: ListRow[] = [];
    if (staged.length > 0) {
      const open = !collapsed.has("staged");
      nextRows.push({
        kind: "header",
        key: "header:staged",
        section: "staged",
        title: t("changes.changesView.sectionStaged"),
        count: staged.length,
        open,
        toggleable: true,
        action: { icon: "minus", label: t("changes.changesView.unstageAll"), toStaged: false },
        standalone: !open,
        gapBefore: false,
      });
      if (open) {
        for (let i = 0; i < staged.length; i++) {
          const file = staged[i];
          nextRows.push({
            kind: "file",
            key: `staged:${file.relative}`,
            file,
            first: i === 0,
            last: i === staged.length - 1,
          });
        }
      }
    }

    if (unstaged.length > 0) {
      const open = !collapsed.has("changes");
      nextRows.push({
        kind: "header",
        key: "header:changes",
        section: "changes",
        title: t("changes.changesView.sectionChanges"),
        count: unstaged.length,
        open,
        toggleable: true,
        action: { icon: "add", label: t("changes.changesView.stageAll"), toStaged: true },
        standalone: !open,
        gapBefore: staged.length > 0,
      });
      if (open) {
        for (let i = 0; i < unstaged.length; i++) {
          const file = unstaged[i];
          nextRows.push({
            kind: "file",
            key: `changes:${file.relative}`,
            file,
            first: i === 0,
            last: i === unstaged.length - 1,
          });
        }
      }
    }
    return nextRows;
  }, [files.length, staged, unstaged, collapsed, loading, error, t]);

  // The composer slides away with the chat page; the commit button takes its
  // place, else only the safe area and its blur are left below.
  const hasBar = !fresh && (files.length > 0 || branchBar);
  const bottom = hasBar ? dockBottom + measuredBarHeight + BAR_FADE : bareBottom;
  const contentContainerStyle = useMemo(
    () => [styles.content, { paddingTop: top + 4, paddingBottom: bottom }],
    [styles.content, top, bottom],
  );

  const stage = useCallback(
    async (paths: string[], toStaged: boolean, all = false) => {
      const run = gitRunRef.current;
      if (!run) return;
      const mark = (done: boolean) =>
        setWanted((current) => {
          const next = new Map(current);
          for (const path of paths) next.set(path, { staged: toStaged, done });
          return next;
        });
      mark(false);
      try {
        await run(
          all
            ? { action: toStaged ? "stageAll" : "unstageAll" }
            : { action: toStaged ? "stage" : "unstage", paths },
        );
        mark(true);
      } catch (reason) {
        setWanted((current) => new Map([...current].filter(([path]) => !paths.includes(path))));
        Alert.alert(
          toStaged ? t("changes.changesView.stageFailed") : t("changes.changesView.unstageFailed"),
          reason instanceof Error ? reason.message : String(reason),
        );
      }
      onChanged();
    },
    [onChanged, t],
  );

  const sectionsRef = useRef({ staged, unstaged });
  useEffect(() => {
    sectionsRef.current = { staged, unstaged };
  }, [staged, unstaged]);

  const stageAll = useCallback(
    async (toStaged: boolean) => {
      const paths = (toStaged ? sectionsRef.current.unstaged : sectionsRef.current.staged).map(
        (file) => file.relative,
      );
      if (paths.length === 0) return;
      setStagingAll(true);
      await stage(paths, toStaged, true);
      setStagingAll(false);
    },
    [stage],
  );

  const open = useCallback(
    (file: ChangedFile) =>
      router.push({
        pathname: "/diff",
        params: {
          id: keepDiff(file),
          projectId,
          path: file.relative,
          ...(worktreePath ? { worktreePath } : {}),
          ...(file.staged !== undefined || file.unstaged !== undefined
            ? { staged: file.staged && !file.unstaged ? "1" : "0" }
            : {}),
        },
      }),
    [projectId, worktreePath],
  );

  const toggleFile = useCallback(
    (file: ChangedFile) => {
      void stage([file.relative], !(file.staged && !file.unstaged));
    },
    [stage],
  );

  const renderItem = useCallback(
    ({ item }: ListRenderItemInfo<ListRow>) => {
      if (item.kind === "header") {
        return (
          <SectionHeader
            section={item.section}
            title={item.title}
            count={item.count}
            open={item.open}
            toggleable={item.toggleable}
            loading={item.loading}
            action={item.action}
            standalone={item.standalone}
            gapBefore={item.gapBefore}
            onToggle={toggleSection}
            onStageAll={stageAll}
          />
        );
      }
      if (item.kind === "error") {
        return <StatusMessage style={[styles.empty, styles.sectionGap]}>{item.message}</StatusMessage>;
      }
      return (
        <FileChange
          file={item.file}
          first={item.first}
          last={item.last}
          diff={diff}
          onPress={open}
          onToggle={toggleFile}
        />
      );
    },
    [diff, open, stageAll, styles.empty, styles.sectionGap, toggleFile, toggleSection],
  );

  return (
    <>
      <FlatList
        data={rows}
        ListHeaderComponent={scope ? <Text style={styles.empty}>{scope}</Text> : null}
        keyExtractor={keyExtractor}
        renderItem={renderItem}
        contentContainerStyle={contentContainerStyle}
        showsVerticalScrollIndicator={false}
        initialNumToRender={16}
        maxToRenderPerBatch={12}
        windowSize={9}
      />
      <ChangesGitControls
        projectId={projectId}
        worktreePath={worktreePath}
        active={active}
        fresh={fresh}
        harness={harness}
        stagedCount={staged.length}
        changedCount={files.length}
        additions={stagedTotals.additions}
        deletions={stagedTotals.deletions}
        stagingAll={stagingAll}
        onStageAll={stageAll}
        onChanged={onChanged}
        runRef={gitRunRef}
        onBranchBarChange={setBranchBar}
        onBarHeightChange={setMeasuredBarHeight}
      />
    </>
  );
}

/** Isolates git status polling, bottom action bar, and CommitSheet so branch
 *  or PR metadata changes never re-render the virtualized file list. */
function ChangesGitControls({
  projectId,
  worktreePath,
  active,
  fresh,
  harness,
  stagedCount,
  changedCount,
  additions,
  deletions,
  stagingAll,
  onStageAll,
  onChanged,
  runRef,
  onBranchBarChange,
  onBarHeightChange,
}: {
  projectId: string;
  worktreePath?: string;
  active: boolean;
  fresh: boolean;
  harness?: string;
  stagedCount: number;
  changedCount: number;
  additions: number;
  deletions: number;
  stagingAll: boolean;
  onStageAll: (toStaged: boolean) => Promise<void>;
  onChanged: () => void;
  runRef: RefObject<GitRun | null>;
  onBranchBarChange: (visible: boolean) => void;
  onBarHeightChange: (height: number) => void;
}) {
  const t = useT();
  const colors = useColors();
  const styles = useStyles();
  const { dockBottom } = useSessionLayout();
  const [sheetOpen, setSheetOpen] = useState(false);
  const [measuredBar, setMeasuredBar] = useState(BAR);
  const git = useProjectGit(
    projectId,
    !fresh && (active || sheetOpen),
    worktreePath,
    harness,
  );

  useEffect(() => {
    runRef.current = git.run;
  }, [runRef, git.run]);

  const bar = fresh ? null : barAction(changedCount, stagedCount, git.status, t);
  const barHeight = dockBottom + measuredBar + BAR_FADE;
  const hasBranchBar = !fresh && changedCount === 0 && bar !== null;
  useEffect(() => {
    onBranchBarChange(hasBranchBar);
  }, [hasBranchBar, onBranchBarChange]);

  const changed = useCallback(() => {
    git.reload();
    onChanged();
  }, [git, onChanged]);

  return (
    <>
      {bar ? (
        <>
          <GradualBlur edge="bottom" height={barHeight} color={colors.background} />
          <View
            style={[styles.bar, { bottom: dockBottom }]}
            onLayout={(event) => {
              const next = Math.max(BAR, Math.ceil(event.nativeEvent.layout.height));
              setMeasuredBar((prev) => (prev === next ? prev : next));
              onBarHeightChange(next);
            }}
          >
            <LiquidView
              onPress={() => (bar.stage ? void onStageAll(true) : setSheetOpen(true))}
              accessibilityLabel={bar.label}
              disabled={stagingAll}
              busy={stagingAll}
              pressedScale={1.02}
              style={styles.barButton}
              innerStyle={styles.barInner}
            >
              {stagingAll ? (
                <ActivityIndicator color={colors.content} />
              ) : (
                <Icon name={bar.icon} size={18} />
              )}
              <Text style={styles.barLabel}>{bar.label}</Text>
            </LiquidView>
          </View>
        </>
      ) : (
        <PageBottomBlur />
      )}
      <CommitSheet
        isPresented={sheetOpen}
        onDismiss={() => setSheetOpen(false)}
        status={git.status}
        error={git.error}
        staged={stagedCount}
        changed={changedCount}
        additions={additions}
        deletions={deletions}
        run={git.run}
        onChanged={changed}
      />
    </>
  );
}

/** A section header row: the top of its card, with its title, count badge,
 *  optional stage/unstage-all action, and chevron; tapping folds the files away. */
const SectionHeader = memo(function SectionHeader({
  section,
  title,
  count,
  open,
  toggleable,
  action,
  loading = false,
  standalone,
  gapBefore,
  onToggle,
  onStageAll,
}: {
  section: SectionId;
  title: string;
  count: number;
  open: boolean;
  toggleable: boolean;
  action?: { icon: IconName; label: string; toStaged: boolean };
  loading?: boolean;
  standalone: boolean;
  gapBefore: boolean;
  onToggle: (section: SectionId) => void;
  onStageAll: (toStaged: boolean) => Promise<void>;
}) {
  const colors = useColors();
  const styles = useStyles();
  const empty = count === 0;
  return (
    <View
      style={[
        styles.cardRow,
        styles.cardTop,
        standalone && styles.cardBottom,
        gapBefore && styles.sectionGap,
      ]}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ expanded: open, disabled: !toggleable, busy: loading }}
        disabled={!toggleable}
        onPress={toggleable ? () => onToggle(section) : undefined}
        style={({ pressed }) => [styles.section, pressed && styles.fileRowPressed]}
      >
        <View style={styles.sectionHeading}>
          <Text style={styles.sectionTitle} numberOfLines={1}>
            {title}
          </Text>
          {loading ? (
            <ActivityIndicator size="small" color={colors.muted} />
          ) : (
            <View style={[styles.badge, empty && styles.badgeEmpty]}>
              <Text style={[styles.badgeLabel, empty && styles.badgeLabelEmpty]}>
                {formatCount(count)}
              </Text>
            </View>
          )}
        </View>
        {action ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={action.label}
            onPress={() => void onStageAll(action.toStaged)}
            hitSlop={8}
            style={({ pressed }) => [styles.sectionAction, pressed && styles.sectionPressed]}
          >
            <Icon name={action.icon} size={18} color={colors.muted} />
          </Pressable>
        ) : null}
        <View style={styles.chevron}>
          <Icon
            name={open ? "chevronDown" : "chevronRight"}
            size={16}
            color={toggleable ? colors.muted : colors.faint}
          />
        </View>
      </Pressable>
    </View>
  );
});

/** What the bottom button offers: staging everything while nothing is, then
 *  committing what is, else the branch's next step, as the desktop's panel
 *  leads with it. None with nothing to do. */
function barAction(
  changed: number,
  staged: number,
  status: GitStatus | null,
  t: TFunction,
): { icon: IconName; label: string; stage?: boolean } | null {
  if (staged > 0)
    return {
      icon: "check",
      label:
        staged === 1
          ? t("changes.changesView.commitFiles.one", { count: staged })
          : t("changes.changesView.commitFiles.other", { count: staged }),
    };
  if (changed > 0) return { icon: "add", label: t("changes.changesView.stageAll"), stage: true };
  if (!status?.remote) return null;
  if (!status.upstream) return { icon: "send", label: t("changes.changesView.publishBranch") };
  if (status.ahead > 0 || status.behind > 0) return { icon: "send", label: t("changes.changesView.sync") };
  if (status.pr)
    return { icon: "branch", label: t("changes.changesView.prNumber", { number: status.pr.number }) };
  if (status.aheadOfDefault > 0 && status.branch !== status.defaultBranch)
    return { icon: "branch", label: t("changes.changesView.createPr") };
  return null;
}

const FileChange = memo(function FileChange({
  file,
  first,
  last,
  diff,
  onPress,
  onToggle,
}: {
  file: ChangedFile;
  first: boolean;
  last: boolean;
  diff: DiffTheme;
  onPress: (file: ChangedFile) => void;
  onToggle: (file: ChangedFile) => void;
}) {
  const t = useT();
  const colors = useColors();
  const styles = useStyles();
  const { name, dir } = splitPath(file.relative);
  const staged = !!file.staged && !file.unstaged;
  const partly = !!file.staged && !!file.unstaged;
  // As on desktop, a deleted file has no diff to open.
  const openable =
    file.hasDiff ?? (file.lines ? file.lines.length > 0 : file.status !== "deleted");

  return (
    <View style={[styles.cardRow, last && styles.cardBottom]}>
      <View style={first ? styles.cardDivider : styles.divider} />
      {/* Laid out like the SessionCard in the drawer. */}
      <Pressable
        accessibilityRole="button"
        disabled={!openable}
        onPress={() => onPress(file)}
        style={({ pressed }) => [styles.fileRow, pressed && styles.fileRowPressed]}
      >
        <Pressable
          accessibilityRole="checkbox"
          accessibilityLabel={staged ? t("changes.changesView.unstageFile", { name }) : t("changes.changesView.stageFile", { name })}
          accessibilityState={{ checked: staged ? true : partly ? "mixed" : false }}
          onPress={() => onToggle(file)}
          hitSlop={{ top: 12, bottom: 12, left: 14, right: 8 }}
          style={[styles.check, staged && styles.checkOn, partly && styles.checkPartly]}
        >
          {staged ? (
            <Icon name="check" size={13} color={colors.inverse} />
          ) : partly ? (
            <Icon name="minus" size={13} color={colors.content} />
          ) : null}
        </Pressable>
        <View style={styles.fileText}>
          <View style={styles.cardLine}>
            {/* The explorer's file-type icon, as on the Files page and desktop. */}
            <View style={styles.typeIcon}>
              <FileTypeIcon name={name} isDir={false} size={TYPE_ICON} />
            </View>
            <Text style={styles.fileName} numberOfLines={1}>
              {name}
            </Text>
            {file.additions > 0 ? (
              <Text style={[styles.count, { color: diff.add.fg }]}>+{formatCount(file.additions)}</Text>
            ) : null}
            {file.deletions > 0 ? (
              <Text style={[styles.count, { color: diff.del.fg }]}>-{formatCount(file.deletions)}</Text>
            ) : null}
          </View>
          <View style={styles.cardLine}>
            <View style={styles.dirRow}>
              <View style={styles.typeIcon}>
                <Icon name="folder" size={12} color={colors.faint} />
              </View>
              <Text style={styles.dir} numberOfLines={1}>
                {dir || "/"}
              </Text>
            </View>
            <Text style={[styles.status, { color: diff.status[file.status] }]}>
              {STATUS_LETTER[file.status]}
            </Text>
          </View>
        </View>
      </Pressable>
    </View>
  );
});

const useStyles = themedStyles((colors) => ({
  sectionGap: {
    marginTop: 12,
  },
  // Cards over the page: a light wash, as the sheets' cards.
  // Rounded as the Files page's native card.
  cardRow: {
    backgroundColor: withAlpha(colors.content, 0.05),
    overflow: "hidden",
  },
  cardTop: {
    borderTopLeftRadius: 26,
    borderTopRightRadius: 26,
    borderCurve: "continuous",
  },
  cardBottom: {
    borderBottomLeftRadius: 26,
    borderBottomRightRadius: 26,
    borderCurve: "continuous",
  },
  cardDivider: {
    height: StyleSheet.hairlineWidth,
    backgroundColor: colors.stroke,
  },
  // A square slot, so either chevron sits centred on the header's middle.
  chevron: {
    width: 22,
    height: 22,
    alignItems: "center",
    justifyContent: "center",
  },
  section: {
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
    minHeight: 48,
    paddingVertical: 10,
    paddingHorizontal: INSET,
  },
  sectionHeading: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  sectionTitle: {
    flexShrink: 1,
    color: colors.muted,
    fontSize: 13,
    fontWeight: "600",
    textTransform: "uppercase",
    letterSpacing: 0.6,
  },
  badge: {
    ...pillStyles.badge,
    minWidth: 24,
    paddingHorizontal: 7,
    backgroundColor: colors.accent,
  },
  // At zero the count goes grey, as there is nothing in it to call out.
  badgeEmpty: {
    backgroundColor: colors.surfaceRaised,
  },
  badgeLabelEmpty: {
    color: colors.muted,
  },
  badgeLabel: {
    color: "#ffffff",
    fontSize: 12,
    fontWeight: "600",
    fontVariant: ["tabular-nums"],
  },
  sectionAction: {
    width: 36,
    height: 36,
    alignItems: "center",
    justifyContent: "center",
  },
  sectionPressed: {
    opacity: 0.5,
  },
  check: {
    width: LEAD,
    height: LEAD,
    borderRadius: LEAD / 2,
    borderWidth: 1.5,
    borderColor: colors.faint,
    alignItems: "center",
    justifyContent: "center",
  },
  checkOn: {
    borderColor: colors.inverseSurface,
    backgroundColor: colors.inverseSurface,
  },
  checkPartly: {
    borderColor: colors.muted,
  },
  bar: {
    position: "absolute",
    left: 0,
    right: 0,
  },
  // Inset like the resting composer pill.
  barButton: {
    marginHorizontal: 20,
  },
  // Nudged left, as the commit sheet's buttons, so icon and label look centred.
  barInner: {
    ...pillLayout(BAR, 12),
    gap: 8,
    paddingLeft: 12,
    paddingRight: 16,
  },
  barLabel: {
    color: colors.content,
    fontSize: 17,
    fontWeight: "600",
  },
  // The cards' margin from the screen edges; the Files card matches it.
  content: {
    paddingHorizontal: 10,
  },
  // Inset to the text column, as iOS lists inset their separators.
  divider: {
    height: StyleSheet.hairlineWidth,
    marginLeft: INSET + LEAD + LEAD_GAP,
    marginRight: INSET,
    marginVertical: 2,
    backgroundColor: colors.stroke,
  },
  empty: {
    paddingHorizontal: INSET,
    color: colors.muted,
    fontSize: 15,
  },
  // Square: the card's rounding clips its first and last rows.
  fileRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: LEAD_GAP,
    paddingHorizontal: INSET,
    paddingVertical: 12,
  },
  fileText: {
    flex: 1,
    gap: 4,
  },
  cardLine: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  // The folder sits in the same slot as the file icon above it, so the
  // path starts under the name.
  dirRow: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  typeIcon: {
    width: TYPE_ICON,
    alignItems: "center",
  },
  fileRowPressed: {
    backgroundColor: withAlpha(colors.content, 0.05),
  },
  fileName: {
    flex: 1,
    color: colors.content,
    fontSize: 15,
    fontWeight: "600",
  },
  dir: {
    flexShrink: 1,
    color: colors.muted,
    fontSize: 12,
  },
  count: {
    fontSize: 13,
    fontWeight: "600",
    fontVariant: ["tabular-nums"],
  },
  status: {
    width: 16,
    textAlign: "right",
    fontFamily: MONO,
    fontSize: 12,
    fontWeight: "600",
  },
}));
