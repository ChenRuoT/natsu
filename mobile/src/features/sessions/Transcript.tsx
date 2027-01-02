import { useIsFocused } from "expo-router";
import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import {
  ActivityIndicator,
  FlatList,
  Keyboard,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  View,
  type LayoutChangeEvent,
  type ScrollView,
  type ScrollViewProps,
} from "react-native";
import Animated, {
  Easing,
  FadeIn,
  useAnimatedStyle,
  useDerivedValue,
  useSharedValue,
  withTiming,
  type SharedValue,
} from "react-native-reanimated";

import type { Turn } from "@/features/workspace/types";
import { isReply, replyInViewport, type ProjectRead } from "@/features/workspace/replyVisibility";
import {
  CollapseMotionContext,
  type CollapseMotion,
} from "@/ui/Collapsible";
import { useT } from "@/i18n/i18n";
import { LoadingIndicator } from "@/ui/StatusAnnouncement";
import { useColors } from "@/ui/theme";
import { usePushStarted } from "@/ui/usePushedIn";

import { ChatScrollView } from "./ChatScrollView";
import { SessionErrorSheet } from "./SessionErrorSheet";
import { useJumpToEnd, useSessionLayout } from "./SessionScreen";
import type { SessionErrorNotice } from "./sessionError";
import {
  TranscriptOpened,
  TranscriptTurn,
  type TranscriptAgent,
} from "./TranscriptTurn";

const GAP = 4;
/** How far from the end, past any blank space, before the scroll-to-end button shows. */
const JUMP_DISTANCE = 160;
/** How far above the list's top inset the anchored message rests, a touch under the header. */
const ANCHOR_LIFT = 36;
/** How far the transcript rises as it fades in on open, say when switching sessions. */
const REVEAL_RISE = 10;
/** A conversation that loads within this long shows no spinner at all. */
const LOADING_AFTER = 250;
const NO_TURNS: Turn[] = [];
const keyExtractor = (turn: Turn) => turn.id;

/**
 * Chat transcript with ChatGPT-style anchoring: the latest user message sits
 * just under the header, with blank space below it for the reply to stream into.
 * A Mono's chat, as on desktop, skips the anchoring and sits at the bottom.
 *
 * Per the keyboard-controller chat guide, that space is `blankSpace`: the viewport
 * minus everything from the anchor message down. It is a minimum inset, so the
 * keyboard opening absorbs into it instead of pushing the messages around. As the
 * reply grows the blank space shrinks to zero and the list scrolls normally.
 *
 * Opening a session is a new visit, as closing a desktop tab is: unless it is
 * still working, it opens at the end of its true height, the latest reply by
 * the composer, and anchors from the next message sent.
 *
 * It opens on the latest turns the desktop sends; scrolling up to the top
 * pages in the ones before, holding the reader's place as they land above.
 */
export function Transcript({
  turns: allTurns,
  agent,
  onTailVisible,
  read,
  hasOlder = false,
  loadOlder,
  pushed = false,
  busy = false,
}: {
  turns: Turn[];
  /** Whether the session is working; one that is opens anchored. */
  busy?: boolean;
  /** A route pushed over another screen, with a native slide on iOS. */
  pushed?: boolean;
  agent?: TranscriptAgent;
  /** Report the displayed tail only after the list has been positioned. */
  onTailVisible?: (turns: Turn[]) => void;
  read?: ProjectRead;
  /** A disk preview can reserve the paging row before it is safe to page. */
  hasOlder?: boolean | "cached";
  loadOlder?: () => Promise<void>;
}) {
  const colors = useColors();
  const t = useT();
  const { top, bottom: restingBottom, composerGrowth, keyboardCover } = useSessionLayout();
  // On Android, a native inset can extend the range without lifting the
  // tail above a growing composer. Include growth in layout exactly once.
  const measureComposer = Platform.OS === "android";
  const bottom = restingBottom + (measureComposer ? composerGrowth : 0);
  const lift = measureComposer ? keyboardCover?.lift ?? 0 : 0;
  const measuring = measureComposer && !!keyboardCover?.measuring;
  // Android can miss transitionStart when a cached chat mounts. Yield the
  // first render to navigation, then start layout on the next frame. iOS
  // still waits for the push so layout cannot hold back its slide.
  const pushStarted = usePushStarted(pushed && Platform.OS !== "android");
  const [drawing, setDrawing] = useState(false);
  useEffect(() => {
    if (!pushStarted) return;
    const frame = requestAnimationFrame(() => setDrawing(true));
    return () => cancelAnimationFrame(frame);
  }, [pushStarted]);
  const turns = drawing ? allTurns : NO_TURNS;
  const focused = useIsFocused();
  const [selectedError, setSelectedError] = useState<SessionErrorNotice | null>(null);
  const [errorPresented, setErrorPresented] = useState(false);
  const showError = useCallback((notice: SessionErrorNotice) => {
    Keyboard.dismiss();
    setSelectedError(notice);
    setErrorPresented(true);
  }, []);
  const list = useRef<FlatList<Turn>>(null);
  // The room under the anchored message, unclamped so a fold opening below it
  // can take from it frame by frame; the inset is what of it is left.
  const slack = useSharedValue(0);
  const lastSlack = useRef<number | null>(null);
  const blankSpace = useDerivedValue(() => Math.max(0, slack.get()));
  // While a fold moves the room is the fold's to give and take, as rows'
  // layout reaches here frames behind it; the rows settle it once it stops.
  const moving = useRef(0);
  const [motionSettled, settleMotion] = useState(0);
  const motion = useMemo(
    () => ({
      begin: () => {
        moving.current += 1;
        lastSlack.current = null;
      },
      end: () => {
        moving.current -= 1;
        if (moving.current === 0) {
          lastSlack.current = null;
          settleMotion((count) => count + 1);
        }
      },
    }),
    [],
  );
  const heights = useRef(new Map<string, number>());
  const viewportHeight = useRef(0);
  const contentHeight = useRef(0);
  const contentInsetBottom = useRef(0);
  const anchorReady = useRef(false);
  const firstUserAnchor = useRef(false);
  // Whether the latest message holds its place under the header: decided as
  // the first turns arrive, and on with any message sent after.
  const anchoring = useRef<boolean | null>(null);
  const updateLayout = useRef<() => void>(() => {});
  // Scroll the anchor into place once its rows are measured: instantly on open,
  // animated when a new message arrives.
  const pendingScroll = useRef<"instant" | "animated" | null>("instant");
  const scrollFrame = useRef<number | null>(null);
  const followFrame = useRef<number | null>(null);
  const cancelFollow = useCallback(() => {
    if (followFrame.current !== null) cancelAnimationFrame(followFrame.current);
    followFrame.current = null;
  }, []);
  useEffect(() => cancelFollow, [cancelFollow, focused]);
  useEffect(() => () => {
    if (scrollFrame.current !== null) cancelAnimationFrame(scrollFrame.current);
  }, []);
  // Until that first scroll lands the list stays invisible, so it appears in
  // place rather than at its top and then jumping. Paging in history waits for
  // it too, or the list, still at its top, would ask for page after page.
  const [settled, setSettled] = useState(false);
  const [mountedAt] = useState(() => Date.now());
  const reveal = useSharedValue(0);
  useEffect(() => {
    if (settled)
      reveal.set(
        withTiming(1, { duration: Platform.OS === "android" ? 120 : 280, easing: Easing.out(Easing.cubic) }),
      );
  }, [settled, reveal]);
  const revealStyle = useAnimatedStyle(() => ({
    opacity: reveal.get(),
    transform: [{ translateY: (1 - reveal.get()) * REVEAL_RISE }],
  }));
  const [loadingOlder, setLoadingOlder] = useState(false);
  const [olderFailed, setOlderFailed] = useState(false);
  const paging = useRef(false);
  const dragged = useRef(false);

  // What is there on open shows as is; replies that arrive after fade in.
  const [opened, setOpened] = useState(false);
  const hasTurns = turns.length > 0;
  useEffect(() => {
    if (!hasTurns || opened) return;
    const timer = setTimeout(() => setOpened(true), 0);
    return () => clearTimeout(timer);
  }, [hasTurns, opened]);

  const paddingTop = top;
  const paddingBottom = bottom;
  const anchorIndex = agent
    ? turns.length - 1
    : turns.findLastIndex((turn) =>
        turn.items.some((item) => item.type === "user"),
      );
  const anchorTurn = turns[anchorIndex];
  const anchorUser = anchorTurn?.items.findLast((item) => item.type === "user");
  const anchorUserText = anchorUser?.text;
  const anchorId = agent ? anchorTurn?.id : anchorUser?.id;
  const atEnd = useRef(true);
  const beforeKeyboard = useRef<boolean | null>(null);
  const previousLift = useRef(lift);
  const followRequested = useRef(false);
  const previousAnchor = useRef({ id: anchorId, userText: anchorUserText, top, bottom });
  const onContentInsetChange = useCallback((insets: { bottom: number }) => {
    contentInsetBottom.current = insets.bottom;
    updateLayout.current();
  }, []);

  // Must keep its identity, or FlatList remounts every row.
  const renderScrollComponent = useCallback(
    (props: ScrollViewProps) => (
      <ChatScrollView
        {...props}
        {...(measureComposer ? { extraContentPadding: undefined } : {})}
        blankSpace={blankSpace}
        onContentInsetChange={onContentInsetChange}
      />
    ),
    [blankSpace, measureComposer, onContentInsetChange],
  );

  const update = () => {
    anchorReady.current = false;
    if (anchoring.current === null && anchorIndex >= 0)
      anchoring.current = busy || !!anchorId?.startsWith("pending:");
    const anchored = !agent && !!anchoring.current;
    firstUserAnchor.current = anchored && anchorIndex === 0;
    if (viewportHeight.current === 0) return;
    if (anchorIndex < 0) {
      // Nothing to anchor: show what there is where it is.
      if (turns.length > 0 && !settled)
        requestAnimationFrame(() => setSettled(true));
      return;
    }
    const below = turns.slice(anchorIndex);
    let belowHeight = GAP * (below.length - 1);
    for (const turn of below) {
      const height = heights.current.get(turn.id);
      // Wait until every row from the anchor down has been measured.
      if (height === undefined) return;
      belowHeight += height;
    }
    if (moving.current === 0) {
      const nextSlack = !anchored
        ? Number.NEGATIVE_INFINITY
        : viewportHeight.current -
            (paddingTop - ANCHOR_LIFT) -
            belowHeight -
            paddingBottom;
      if (nextSlack !== lastSlack.current) {
        lastSlack.current = nextSlack;
        slack.set(nextSlack);
      }
    }

    // A new conversation initially inherits the empty screen's header insets.
    // Wait for both native content layout and the bottom inset to catch up:
    // otherwise the short list clamps the first scroll to an incomplete range.
    if (firstUserAnchor.current && (
      Math.abs(contentHeight.current - (paddingTop + belowHeight + paddingBottom)) > Math.max(1, below.length) ||
      contentInsetBottom.current + 1 < blankSpace.get()
    )) return;
    anchorReady.current = true;

    if (!pendingScroll.current || scrollFrame.current !== null) return;
    // Let the new inset reach the native scroll view before scrolling to it. The
    // native scrollToEnd includes the bottom inset; FlatList's own does not. Keep
    // the request pending until it runs, so intervening layouts share one scroll.
    scrollFrame.current = requestAnimationFrame(() => {
      scrollFrame.current = requestAnimationFrame(() => {
        scrollFrame.current = null;
        if (!anchorReady.current) return;
        const mode = pendingScroll.current;
        pendingScroll.current = null;
        if (!mode) return;
        const scroll = list.current?.getNativeScrollRef() as
          ScrollView | null | undefined;
        if (firstUserAnchor.current) {
          // The first row's offset is known exactly and does not depend on the
          // keyboard or composer changing the scroll view's bottom edge.
          scroll?.scrollTo({ y: ANCHOR_LIFT, animated: mode === "animated" });
        } else {
          scroll?.scrollToEnd({ animated: mode === "animated" });
        }
        if (__DEV__ && !settled)
          console.log(
            `[mobile] transcript shown ${Date.now() - mountedAt}ms after mount`,
          );
        setSettled(true);
      });
    });
  };

  // Keep the latest layout closure reachable from stable row/inset callbacks.
  useLayoutEffect(() => {
    updateLayout.current = update;
  });

  // Anchor once per user message, before layout callbacks run. The desktop
  // replaces a local pending message with a new ID; that is the same send,
  // rather than another message to scroll to. Replies and history keep its place.
  const turnCount = turns.length;
  useLayoutEffect(() => {
    // A retained scene can have a correctly positioned composer but a list
    // still at the old scroll offset. Follow only a reader who was at the
    // end before this transition. A drag during it always wins.
    if (measuring && beforeKeyboard.current === null) beforeKeyboard.current = atEnd.current;
    // On dismissal the controller can undo the composer's growth as well
    // as the IME's displacement, leaving the reader above the end.
    const restoreTail = !measuring && (lift > 0 || previousLift.current > 0) && (beforeKeyboard.current ?? atEnd.current) &&
      (beforeKeyboard.current !== null || lift !== previousLift.current);
    if (!measuring) {
      previousLift.current = lift;
      beforeKeyboard.current = null;
    }
    const previous = previousAnchor.current;
    const confirmedPending =
      !agent &&
      previous.id?.startsWith("pending:") &&
      !anchorId?.startsWith("pending:") &&
      previous.userText === anchorUserText;
    // The first load opens in place; only later messages animate in.
    if (anchorId && previous.id && anchorId !== previous.id && !confirmedPending) {
      // Another device can start a turn while this reader is far up the
      // transcript. Preserve the viewport and unread state. A local echo
      // still takes its author to the prompt they just sent.
      const keepPlace = Platform.OS === "android" && settled && !atEnd.current &&
        !followRequested.current && !anchorId.startsWith("pending:");
      cancelFollow();
      followRequested.current = false;
      pendingScroll.current = keepPlace ? null : "animated";
      anchoring.current = !keepPlace;
    } else if (measureComposer && focused && settled && (restoreTail || (atEnd.current && bottom > previous.bottom)) &&
        !pendingScroll.current && !anchoring.current) {
      // Follow only the reader already at the end. Leave history and an
      // active prompt anchor alone when the keyboard or an attachment opens.
      // The final few pixels can be coalesced into the preceding scroll
      // event, which still carried the old IME height. Keep the prior intent
      // through that gap. Read receipts below still require actual layout.
      if (restoreTail) atEnd.current = true;
      pendingScroll.current = "instant";
    } else if (!agent && anchoring.current && anchorIndex === 0 && (
      confirmedPending || top !== previous.top || bottom !== previous.bottom
    )) pendingScroll.current = "instant";
    previousAnchor.current = { id: anchorId, userText: anchorUserText, top, bottom };
    updateLayout.current();
  }, [
    anchorId,
    anchorUserText,
    anchorIndex,
    top,
    bottom,
    lift,
    measuring,
    focused,
    settled,
    agent,
    measureComposer,
    turnCount,
    busy,
    motionSettled,
    cancelFollow,
  ]);

  const pageOlder = useCallback(() => {
    if (!settled || !focused || hasOlder !== true || !loadOlder || paging.current) return;
    paging.current = true;
    dragged.current = false;
    setLoadingOlder(true);
    setOlderFailed(false);
    loadOlder()
      .catch(() => setOlderFailed(true))
      .finally(() => {
        paging.current = false;
        setLoadingOlder(false);
      });
  }, [settled, focused, hasOlder, loadOlder]);

  // A short first page can fit without scrolling. Android then reports
  // onStartReached only during layout, before the initial scroll settles.
  // Include the control in the measured first row so anchoring still works.
  const earlierLabel = t(olderFailed ? "sessions.transcript.retryEarlier" : "sessions.transcript.earlier");
  const pagingDisabled = !settled || loadingOlder || hasOlder !== true;
  const earlier = useMemo(
    () =>
      Platform.OS === "android" && hasOlder && loadOlder ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={earlierLabel}
          accessibilityState={{ busy: loadingOlder, disabled: pagingDisabled }}
          disabled={pagingDisabled}
          onPress={pageOlder}
          style={({ pressed }) => [styles.earlier, pressed && styles.pressed]}
        >
          {loadingOlder ? (
            <ActivityIndicator color={colors.muted} />
          ) : (
            <Text style={{ color: hasOlder === "cached" ? colors.muted : colors.accent }}>{earlierLabel}</Text>
          )}
        </Pressable>
      ) : null,
    [hasOlder, loadOlder, earlierLabel, loadingOlder, pagingDisabled, pageOlder, colors.muted, colors.accent],
  );

  const onRowLayout = useCallback((id: string, event: LayoutChangeEvent) => {
    const height = Math.round(event.nativeEvent.layout.height);
    if (heights.current.get(id) === height) return;
    heights.current.set(id, height);
    updateLayout.current();
  }, []);

  // The composer's scroll-to-end button: this list scrolls, the frame shows it.
  const jump = useJumpToEnd();
  const jumpShown = useRef(false);
  useEffect(() => {
    if (!jump) return;
    jump.setTarget(() => {
      // Explicitly jumping into a live Android reply follows its next
      // chunks until another drag or a new prompt takes over.
      followRequested.current = Platform.OS === "android";
      const scroll = list.current?.getNativeScrollRef() as
        ScrollView | null | undefined;
      scroll?.scrollToEnd({ animated: true });
    });
    return () => {
      jump.setTarget(null);
      jump.visible.set(0);
    };
  }, [jump]);
  const showJump = (show: boolean) => {
    if (!jump || jumpShown.current === show) return;
    jumpShown.current = show;
    jump.visible.set(withTiming(show ? 1 : 0, { duration: 160 }));
  };

  // A Mono's chat follows its reply down while the reader is at the end.
  const [tailVisible, setTailVisible] = useState(false);
  const viewport = useRef<View>(null);
  const reply = useRef<View>(null);
  const readId = read?.id;
  const target = useMemo(
    () => (readId !== undefined ? { id: readId, ref: reply } : undefined),
    [readId],
  );
  const readTargetTurnId = useMemo(
    () =>
      readId !== undefined
        ? turns.findLast((turn) =>
            turn.items.some((entry) => isReply(entry, readId)),
          )?.id
        : undefined,
    [turns, readId],
  );
  const offset = useRef(0);
  const reportedHeight = useRef(0);
  const reportPosition = (end: number, height: number, scrollInset?: number) => {
    reportedHeight.current = height;
    // A growing answer can leave the screen without a native scroll event.
    // Keep the prompt in place and offer the same jump as a manual scroll.
    if (scrollInset !== undefined || (Platform.OS === "android" && settled && focused && !pendingScroll.current))
      showJump(!followRequested.current && height + Math.max(lift, scrollInset ?? contentInsetBottom.current) - end > JUMP_DISTANCE);
    if (onTailVisible || Platform.OS === "android") setTailVisible(height > 0 && end - lift >= height - 48);
  };
  useEffect(() => {
    if (!read || !focused || !settled || measuring || errorPresented || !tailVisible || !turns.length) return;
    let cancelled = false;
    const timer = setTimeout(() => {
      const row = reply.current;
      const screen = viewport.current;
      if (!row || !screen || pendingScroll.current) return;
      screen.measureInWindow((_, y, width, height) => {
        if (cancelled || width <= 0 || height <= 0 || reply.current !== row) return;
        row.measureInWindow((_, rowY, rowWidth, rowHeight) => {
          if (!cancelled && rowWidth > 0 && reply.current === row && viewport.current === screen &&
            !pendingScroll.current && offset.current + viewportHeight.current >= reportedHeight.current - 48 &&
            replyInViewport({ y, height }, { y: rowY, height: rowHeight }, top, bottom + lift)) read.confirm();
        });
      });
    }, 300);
    return () => { cancelled = true; clearTimeout(timer); };
  }, [read, focused, settled, measuring, errorPresented, tailVisible, turns, top, bottom, lift]);
  useEffect(() => {
    if (!onTailVisible || !tailVisible || measuring || !focused || !settled || !turns.length) return;
    // Give native layout and momentum events time to catch up to a new
    // reply. A background/covered screen or a reader paging up cancels it.
    const timer = setTimeout(() => {
      if (!pendingScroll.current && viewportHeight.current > 0 &&
          offset.current + viewportHeight.current - lift >= reportedHeight.current - 48)
        onTailVisible(turns);
    }, 300);
    return () => clearTimeout(timer);
  }, [turns, focused, settled, measuring, lift, tailVisible, onTailVisible]);
  const follow = () => {
    if (pendingScroll.current || (!followRequested.current && (!agent || !atEnd.current))) return;
    const toEnd = (animated: boolean) => {
      const scroll = list.current?.getNativeScrollRef() as ScrollView | null | undefined;
      scroll?.scrollToEnd({ animated });
    };
    if (Platform.OS !== "android") return toEnd(true);
    if (!focused || followFrame.current !== null) return;
    // Android can report content size before the native scroll range expands.
    // Coalesce bursts and let the new range land, including the final footer.
    followFrame.current = requestAnimationFrame(() => {
      followFrame.current = requestAnimationFrame(() => {
        followFrame.current = null;
        if (!pendingScroll.current && (followRequested.current || (agent && atEnd.current)))
          toEnd(false);
      });
    });
  };

  const renderItem = useCallback(
    ({ item, index }: { item: Turn; index: number }) => (
      <TranscriptRow
        turn={item}
        agent={agent}
        onError={showError}
        motion={motion}
        slack={!agent && index >= anchorIndex ? slack : null}
        onRowLayout={onRowLayout}
        heightsRef={heights}
        earlier={index === 0 ? earlier : null}
        animateOnOpen={opened && (Platform.OS !== "android" || index === turnCount - 1)}
        readTarget={item.id === readTargetTurnId ? target : undefined}
      />
    ),
    [
      agent,
      showError,
      motion,
      anchorIndex,
      slack,
      onRowLayout,
      earlier,
      opened,
      turnCount,
      readTargetTurnId,
      target,
    ],
  );

  return (
    <>
      {selectedError ? (
        <SessionErrorSheet
          message={selectedError.text}
          isPresented={errorPresented && focused}
          onDismiss={() => setErrorPresented(false)}
        />
      ) : null}
      <Animated.View ref={viewport} style={[styles.fill, revealStyle]}>
        <FlatList
          ref={list}
          data={turns}
          keyExtractor={keyExtractor}
          renderScrollComponent={renderScrollComponent}
          onLayout={(event) => {
            viewportHeight.current = Math.round(
              event.nativeEvent.layout.height,
            );
            reportPosition(offset.current + viewportHeight.current, reportedHeight.current);
            update();
          }}
          contentContainerStyle={[
            styles.content,
            agent && styles.bottomAligned,
            { paddingTop, paddingBottom },
          ]}
          showsVerticalScrollIndicator={false}
          // The whole window the desktop sends, in one pass.
          initialNumToRender={25}
          onScrollBeginDrag={() => {
            if (beforeKeyboard.current !== null) beforeKeyboard.current = false;
            if (measureComposer) atEnd.current = false;
            // A gesture can begin in the two frames before the queued scroll.
            if (Platform.OS === "android" && settled) pendingScroll.current = null;
            cancelFollow();
            followRequested.current = false;
            dragged.current = hasOlder !== "cached";
          }}
          onStartReached={() => {
            // One automatic page per gesture. A layout change or a retry
            // must not fetch the rest of the transcript by itself.
            if (Platform.OS !== "android" || dragged.current) pageOlder();
          }}
          onStartReachedThreshold={1}
          // Keep the reader's place as earlier turns land above it.
          maintainVisibleContentPosition={{ minIndexForVisible: 0 }}
          ListHeaderComponent={
            loadingOlder && Platform.OS !== "android" ? (
              <LoadingIndicator
                style={styles.older}
                color={colors.muted}
                label={t("common.loadingEarlierMessages")}
              />
            ) : null
          }
          onScroll={(event) => {
            const {
              contentOffset,
              contentSize,
              contentInset,
              layoutMeasurement,
            } = event.nativeEvent;
            const visibleEnd = contentOffset.y + layoutMeasurement.height;
            offset.current = contentOffset.y;
            atEnd.current = visibleEnd - lift >= contentSize.height - 48;
            reportPosition(visibleEnd, contentSize.height, contentInset?.bottom ?? 0);
          }}
          scrollEventThrottle={100}
          onContentSizeChange={(_, height) => {
            contentHeight.current = height;
            reportPosition(offset.current + viewportHeight.current, height);
            update();
            follow();
          }}
          renderItem={renderItem}
        />
      </Animated.View>
    </>
  );
}

/**
 * A memoized transcript row that keeps its height for a moment as new content
 * shrinks it, as when a live turn folds its earlier work behind the status
 * line. The anchored message's blank space grows into the difference first, so
 * the scroll view's end never comes up past the reader and the message holds
 * its place under the header. A fold the reader taps shrinks it freely: that
 * gives its room back frame by frame on its own.
 */
const TranscriptRow = memo(function TranscriptRow({
  turn,
  agent,
  onError,
  motion,
  slack,
  onRowLayout,
  heightsRef,
  earlier,
  animateOnOpen,
  readTarget,
}: {
  turn: Turn;
  agent?: TranscriptAgent;
  onError: (notice: SessionErrorNotice) => void;
  motion: Omit<CollapseMotion, "slack">;
  slack: SharedValue<number> | null;
  onRowLayout: (id: string, event: LayoutChangeEvent) => void;
  /** Last measured heights by turn ID, read when new content lands to hold height. */
  heightsRef: RefObject<Map<string, number>>;
  earlier: ReactNode;
  animateOnOpen: boolean;
  readTarget?: { id: string; ref: RefObject<View | null> };
}) {
  // Held from the render new content lands in, so the hold is in place in the
  // same commit as the shorter rows; at rest, nothing is held.
  const [hold, setHold] = useState({ turn, height: 0 });
  if (hold.turn !== turn) {
    // eslint-disable-next-line react-hooks/refs -- read last measured height synchronously so the hold lands in the same commit as shrinking content.
    setHold({ turn, height: heightsRef.current.get(turn.id) ?? 0 });
  }
  const release = useRef<number | null>(null);
  useEffect(() => () => {
    if (release.current !== null) cancelAnimationFrame(release.current);
  }, []);
  const context = useMemo(() => ({ ...motion, slack }), [motion, slack]);
  const handleLayout = useCallback(
    (event: LayoutChangeEvent) => {
      onRowLayout(turn.id, event);
      if (hold.height === 0 || release.current !== null) return;
      // The blank space reaches the native inset on the UI thread; give
      // it a frame to land before letting the row go.
      release.current = requestAnimationFrame(() => {
        release.current = requestAnimationFrame(() => {
          release.current = null;
          setHold((current) => ({ ...current, height: 0 }));
        });
      });
    },
    [hold.height, onRowLayout, turn.id],
  );
  return (
    <View style={hold.height === 0 ? styles.zeroMinHeight : { minHeight: hold.height }}>
      <View onLayout={handleLayout}>
        {earlier}
        <CollapseMotionContext value={context}>
          {/* A prepended page is history, even when it mounts after open. */}
          <TranscriptOpened value={animateOnOpen}>
            <TranscriptTurn
              turn={turn}
              agent={agent}
              onError={onError}
              readTarget={readTarget}
            />
          </TranscriptOpened>
        </CollapseMotionContext>
      </View>
    </View>
  );
});

/**
 * A spinner in the middle of the transcript's space while a session's turns
 * load, so opening one shows it is on its way rather than an empty screen.
 */
export function TranscriptLoading() {
  const colors = useColors();
  const t = useT();
  const { top, bottom } = useSessionLayout();
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setShown(true), LOADING_AFTER);
    return () => clearTimeout(timer);
  }, []);
  if (!shown) return null;
  return (
    <Animated.View
      pointerEvents="none"
      entering={FadeIn.duration(200)}
      style={[styles.loading, { paddingTop: top, paddingBottom: bottom }]}
    >
      <LoadingIndicator
        color={colors.muted}
        label={t("common.loadingConversation")}
      />
    </Animated.View>
  );
}

const styles = StyleSheet.create({
  loading: {
    position: "absolute",
    top: 0,
    right: 0,
    bottom: 0,
    left: 0,
    alignItems: "center",
    justifyContent: "center",
  },
  content: {
    gap: GAP,
  },
  fill: {
    flex: 1,
  },
  earlier: {
    minHeight: 48,
    alignSelf: "center",
    justifyContent: "center",
    paddingHorizontal: 16,
    paddingVertical: 8,
  },
  pressed: { opacity: 0.6 },
  older: {
    paddingVertical: 12,
  },
  bottomAligned: {
    flexGrow: 1,
    justifyContent: "flex-end",
  },
  zeroMinHeight: {
    minHeight: 0,
  },
});
