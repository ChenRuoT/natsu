import { act, type ReactElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { Transcript } from "@/features/sessions/Transcript";
import type { Turn } from "@/features/workspace/types";

const scrollToEnd = vi.hoisted(() => vi.fn());
const jump = vi.hoisted(() => ({ visible: { set: vi.fn() }, setTarget: vi.fn() }));
const renderCounts = vi.hoisted(() => ({
  row: new Map<string, number>(),
  turn: new Map<string, number>(),
}));
const sharedValues = vi.hoisted(() => [] as { get: () => number; set: ReturnType<typeof vi.fn> }[]);
const native = vi.hoisted(() => ({
  replyY:300,
  cover: { lift: 0, measuring: false },
  scrollTo: vi.fn(), dismissKeyboard: vi.fn(), top: 156, bottom: 106,
  focused: true, pushedIn: true, pushStarted: true, OS: "ios", growth: 0, mono: false,
}));
type ListProps = {
  data: Turn[];
  renderItem: (row: { item: Turn; index: number }) => ReactNode;
  onStartReached: () => void;
  onScrollBeginDrag: () => void;
  onScroll: (event: { nativeEvent: { contentOffset: { y: number }; contentSize: { height: number }; layoutMeasurement: { height: number } } }) => void;
  onLayout: (event: { nativeEvent: { layout: { height: number } } }) => void;
  onContentSizeChange: (width: number, height: number) => void;
  contentContainerStyle: { paddingTop?: number; paddingBottom?: number }[];
  renderScrollComponent: (props: ListProps) => ReactElement<{
    blankSpace: { get: () => number };
    onContentInsetChange: (insets: { bottom: number }) => void;
  }>;
};
let listProps: ListProps;
const rowHeight = (turn: Turn) => 100 + (turn.items.length - 1) * 40;

vi.mock("react-native", async () => {
  const { forwardRef, useImperativeHandle, useLayoutEffect } = await import("react");
  type Layout = { nativeEvent: { layout: { height: number } } };
  const View = ({ children, onLayout, style }: {
    children?: ReactNode;
    onLayout?: (event: Layout) => void;
    style?: { minHeight?: number };
  }) => {
    useLayoutEffect(() => {
      // The row's turn, under whatever providers wrap it.
      let node = (Array.isArray(children) ? children.at(-1) : children) as ReactElement<{ turn?: Turn; children?: ReactNode }> | undefined;
      while (node?.props && !node.props.turn)
        node = node.props.children as typeof node;
      const turn = node?.props?.turn;
      onLayout?.({ nativeEvent: { layout: { height: turn ? rowHeight(turn) : 100 } } });
    }, [children, onLayout]);
    return <div data-min-height={style?.minHeight}>{children}</div>;
  };
  const FlatList = forwardRef((props: ListProps, ref) => {
    listProps = props;
    useImperativeHandle(ref, () => ({ getNativeScrollRef: () => ({ scrollToEnd, scrollTo: native.scrollTo }) }));
    useLayoutEffect(() => {
      props.onLayout({ nativeEvent: { layout: { height: 800 } } });
    }, [props.onLayout]);
    return <div>{props.data.map((item, index) => <div key={item.id}>{props.renderItem({ item, index })}</div>)}</div>;
  });
  return {
    View,
    FlatList,
    Text: ({ children }: { children: ReactNode }) => <span>{children}</span>,
    Pressable: ({ children, onPress, disabled, accessibilityLabel }: {
      children: ReactNode; onPress: () => void; disabled: boolean; accessibilityLabel: string;
    }) => <button aria-label={accessibilityLabel} disabled={disabled} onClick={onPress}>{children}</button>,
    Platform: native,
    ActivityIndicator: () => null,
    Keyboard: { dismiss: native.dismissKeyboard },
    StyleSheet: { create: (styles: unknown) => styles },
    useColorScheme: () => "dark",
  };
});
vi.mock("react-native-worklets", () => ({
  scheduleOnRN: (fn: (...args: unknown[]) => void, ...args: unknown[]) => fn(...args),
}));
vi.mock("react-native-reanimated", async () => {
  const { useState, useImperativeHandle } = await import("react");
  return {
    default: { View: ({ children, ref }: { children?: ReactNode; ref?: React.Ref<unknown> }) => {
      useImperativeHandle(ref, () => ({
        measureInWindow: (cb:(x:number,y:number,width:number,height:number)=>void) => cb(0,0,400,800),
      }));
      return <div>{children}</div>;
    } },
    Easing: { out: () => {}, cubic: () => {}, bezier: () => () => 0 },
    useAnimatedReaction: () => {},
  useAnimatedStyle: () => ({}),
  useDerivedValue: (compute: () => number) => ({ get: compute }),
    useSharedValue: (initial: number) => useState(() => {
      let value = initial;
      const sv = { get: () => value, set: vi.fn((next: number) => { value = next; }) };
      sharedValues.push(sv);
      return sv;
    })[0],
    withTiming: (value: number) => value,
  };
});
vi.mock("@/features/sessions/SessionScreen", () => ({
  useSessionLayout: () => ({ top: native.top, bottom: native.bottom, composerGrowth: native.growth, keyboardCover: native.cover }),
  useJumpToEnd: () => jump,
}));
vi.mock("expo-router", () => ({ useIsFocused: () => native.focused }));
vi.mock("expo-sqlite/kv-store", () => ({ default: { getItemSync: () => null } }));
vi.mock("@/ui/usePushedIn", () => ({
  usePushStarted: (pushed: boolean) => !pushed || native.pushStarted,
  usePushedIn: () => native.pushedIn,
}));
vi.mock("@/features/sessions/ChatScrollView", () => ({ ChatScrollView: () => null }));
vi.mock("@/features/sessions/SessionErrorSheet", () => ({
  SessionErrorSheet: ({ message, isPresented, onDismiss }: {
    message: string; isPresented: boolean; onDismiss: () => void;
  }) => isPresented ? <button data-sheet onClick={onDismiss}>{message}</button> : null,
}));
vi.mock("@/features/sessions/TranscriptTurn", () => ({
  TranscriptOpened: ({ children, value }: { children?: ReactNode; value: boolean }) => {
    const turn = (children as ReactElement<{ turn?: Turn }> | undefined)?.props?.turn;
    if (turn) renderCounts.row.set(turn.id, (renderCounts.row.get(turn.id) ?? 0) + 1);
    return <div data-animate={value}>{children}</div>;
  },
  TranscriptTurn: ({ turn, onError, readTarget }: {
    readTarget?: { ref: { current: unknown } };
    turn: Turn; onError: (item: Turn["items"][number]) => void;
  }) => {
    renderCounts.turn.set(turn.id, (renderCounts.turn.get(turn.id) ?? 0) + 1);
    return <span ref={node => {
      if (readTarget) readTarget.ref.current = node && {
        measureInWindow:(cb:(x:number,y:number,width:number,height:number)=>void) => cb(0,native.replyY,400,70),
      };
    }}>{turn.id}{turn.items.map((item) =>
      item.type === "notice" && item.error
        ? <button key={item.id} data-notice={item.id} onClick={() => onError(item)}>View details</button>
        : null,
    )}</span>;
  },
}));

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

const userTurn = (id: string, text: string): Turn => ({
  id,
  items: [{ type: "user", id, text }],
});

describe("transcript anchoring", () => {
  let root: ReturnType<typeof createRoot>;
  let container: HTMLDivElement;
  let frames: Map<number, FrameRequestCallback>;
  let frameId: number;
  let mounted = false;
  const render = (turns: Turn[], busy = false, onTailVisible?: (turns: Turn[]) => void, older?: () => Promise<void>, cached = false,
    read?: {id:string; confirm:()=>void}) => {
    const agent = native.mono ? { name: "Worker", mascot: "cat", color: "blue" } : undefined;
    act(() => root.render(<Transcript agent={agent} read={read} hasOlder={cached ? "cached" : !!older} loadOlder={older} turns={turns} busy={busy} onTailVisible={onTailVisible} />));
    if (mounted) return;
    mounted = true;
    // The turns are drawn a frame after the list mounts.
    const [draw] = [...frames.entries()];
    frames.delete(draw[0]);
    act(() => draw[1](0));
  };
  const commitNativeLayout = () => act(() => {
    const padding = listProps.contentContainerStyle.at(-1)!;
    const height = (padding.paddingTop ?? 0) + (padding.paddingBottom ?? 0) +
      listProps.data.reduce((sum, turn) => sum + rowHeight(turn), 0) +
      Math.max(0, listProps.data.length - 1) * 4;
    listProps.onContentSizeChange(400, height);
    const scroll = listProps.renderScrollComponent(listProps).props;
    scroll.onContentInsetChange({ bottom: scroll.blankSpace.get() });
  });
  const flushQueuedFrames = () => {
    act(() => {
      while (frames.size > 0) {
        const next = [...frames.values()];
        frames.clear();
        next.forEach((callback) => callback(0));
      }
    });
  };
  const flushFrames = () => {
    commitNativeLayout();
    flushQueuedFrames();
  };

  beforeEach(() => {
    mounted = false;
    frameId = 0;
    frames = new Map();
    scrollToEnd.mockClear();
    renderCounts.row.clear();
    renderCounts.turn.clear();
    sharedValues.length = 0;
    native.scrollTo.mockClear();
    native.dismissKeyboard.mockClear();
    native.OS = "ios";
    native.growth = 0;
    native.cover = { lift: 0, measuring: false };
    native.mono = false;
    native.top = 156;
    native.bottom = 106;
    native.focused = true;
    native.pushedIn = true;
    native.pushStarted = true;
    vi.stubGlobal("__DEV__", false);
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
      frames.set(++frameId, callback);
      return frameId;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
    container = document.createElement("div");
    root = createRoot(container);
  });
  afterEach(() => {
    act(() => root.unmount());
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it.each(["gpui","host"])("requires the actual %s reply to finish layout above the composer", source => {
    native.OS = "android";
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const read = { id:"confirmed", confirm:vi.fn() };
    const show = (token:string, y:number, streaming=false) => {
      native.replyY = y;
      const item = {type:"text" as const, id:source === "host" ? token : "r1", text:"Same", streaming,
        replyId:source === "host" ? undefined : token };
      render([{id:"t1",items:[{type:"user",id:"u",text:"Q"},item]}],false,undefined,undefined,false,read);
      flushFrames();
      act(() => vi.advanceTimersByTime(350));
    };
    show("old",300);
    show("confirmed",300,true);
    show("confirmed",50);
    show("confirmed",740);
    native.cover = { lift: 0, measuring: true };
    show("confirmed",300);
    native.cover = { lift: 320, measuring: false };
    show("confirmed",450);
    expect(read.confirm).not.toHaveBeenCalled();
    native.cover = { lift: 0, measuring: false };
    show("confirmed",300);
    expect(read.confirm).toHaveBeenCalledOnce();
  });

  it.each([
    ["android", true, 80], ["android", false, 80], ["ios", true, 0], ["ios", false, 0],
  ] as const)("reserves composer growth once on %s with Mono=%s", (os, mono, growth) => {
    native.OS = os;
    native.mono = mono;
    const turns = [userTurn("question", "Read this")];
    render(turns);
    flushFrames();
    native.growth = 80;
    render(turns);
    flushFrames();
    expect(listProps.contentContainerStyle.at(-1)?.paddingBottom).toBe(native.bottom + growth);
    expect(Object.hasOwn(listProps.renderScrollComponent(listProps).props, "extraContentPadding"))
      .toBe(growth > 0);
    native.growth = 0;
    render(turns);
    flushFrames();
    expect(listProps.contentContainerStyle.at(-1)?.paddingBottom).toBe(native.bottom);
  });

  it.each([[400, 1], [120, 0]] as const)(
    "follows Android composer growth only for a reader at the tail (offset %i)",
    (y, follows) => {
      native.OS = "android";
      const turns = [userTurn("first", "First"), userTurn("latest", "Latest")];
      render(turns);
      flushFrames();
      act(() => listProps.onScroll({ nativeEvent: {
        contentOffset: { y }, contentSize: { height: 1_200 }, layoutMeasurement: { height: 800 },
      } }));
      scrollToEnd.mockClear();
      native.growth = 100;
      render(turns);
      flushFrames();
      expect(scrollToEnd).toHaveBeenCalledTimes(follows);
      native.growth = 0;
      render(turns);
      flushFrames();
      expect(scrollToEnd).toHaveBeenCalledTimes(follows);
    },
  );

  it.each(["tail", "history", "drag"])("reconciles an interrupted IME only for the Android tail (%s)", mode => {
    native.OS = "android";
    const turns = [userTurn("first", "First"), userTurn("latest", "Latest")];
    render(turns);
    flushFrames();
    act(() => listProps.onScroll({ nativeEvent: {
      contentOffset: { y: mode === "history" ? 120 : 400 }, contentSize: { height: 1200 }, layoutMeasurement: { height: 800 },
    } }));
    scrollToEnd.mockClear();
    native.cover = { lift: 0, measuring: true };
    render(turns);
    flushFrames();
    expect(scrollToEnd).not.toHaveBeenCalled();
    if (mode === "drag") act(() => listProps.onScrollBeginDrag());
    native.cover = { lift: 292, measuring: false };
    render(turns);
    flushFrames();
    // The controller owns keyboard padding. No second inset is added.
    expect(listProps.contentContainerStyle.at(-1)?.paddingBottom).toBe(native.bottom);
    expect(scrollToEnd).toHaveBeenCalledTimes(mode === "tail" ? 1 : 0);
  });

  it("retains the end on dismissal even if Android briefly scrolls above it", () => {
    native.OS = "android";
    const turns = [userTurn("first", "First"), userTurn("latest", "Latest")];
    native.cover = { lift: 292, measuring: false };
    render(turns);
    flushFrames();
    const moved = (y: number) => act(() => listProps.onScroll({ nativeEvent: {
      contentOffset: { y }, contentSize: { height: 1_200 }, layoutMeasurement: { height: 800 },
    } }));
    moved(692);
    scrollToEnd.mockClear();
    native.cover = { lift: 292, measuring: true };
    render(turns);
    moved(301);
    native.cover = { lift: 0, measuring: false };
    render(turns);
    flushFrames();
    expect(scrollToEnd).toHaveBeenCalledExactlyOnceWith({ animated: false });
    // Android can coalesce the last movement and not report another scroll
    // before focus returns to this field. A second show must still follow.
    native.cover = { lift: 0, measuring: true };
    render(turns);
    native.cover = { lift: 292, measuring: false };
    render(turns);
    flushFrames();
    expect(scrollToEnd).toHaveBeenCalledTimes(2);
  });

  it.each(["android", "ios"])("handles a late navigation event for a pushed %s chat", (os) => {
    native.OS = os;
    native.pushStarted = false;
    const turns = [userTurn("cached", "Cached")];
    const show = () => act(() => root.render(<Transcript turns={turns} pushed />));
    show();
    expect(listProps.data).toHaveLength(0);
    flushQueuedFrames();
    if (os === "android") expect(listProps.data).toBe(turns);
    else expect(listProps.data).toHaveLength(0);
    native.pushStarted = true;
    show();
    flushQueuedFrames();
    expect(listProps.data).toBe(turns);
  });

  it("offers a jump when a streaming Android answer grows without a scroll event", () => {
    native.OS = "android";
    render([userTurn("question", "Read this")], true);
    flushFrames();
    jump.visible.set.mockClear();
    scrollToEnd.mockClear();
    act(() => listProps.onContentSizeChange(400, 1_600));
    expect(jump.visible.set).toHaveBeenLastCalledWith(1);
    expect(scrollToEnd).not.toHaveBeenCalled();
    // Back to the measured one-row height, with the prompt's blank inset.
    commitNativeLayout();
    expect(jump.visible.set).toHaveBeenLastCalledWith(0);
  });

  it("keeps following after a deliberate Android jump until the reader drags", () => {
    native.OS = "android";
    render([userTurn("question", "Read this")], true);
    flushFrames();
    const jumpNow = jump.setTarget.mock.calls.at(-1)![0];
    scrollToEnd.mockClear();
    act(() => jumpNow());
    expect(scrollToEnd).toHaveBeenLastCalledWith({ animated: true });
    act(() => listProps.onContentSizeChange(400, 1_800));
    act(() => listProps.onContentSizeChange(400, 1_850));
    expect(scrollToEnd).toHaveBeenCalledTimes(1);
    flushQueuedFrames();
    expect(scrollToEnd).toHaveBeenLastCalledWith({ animated: false });
    act(() => listProps.onContentSizeChange(400, 1_900));
    act(() => listProps.onScrollBeginDrag());
    flushQueuedFrames();
    act(() => listProps.onContentSizeChange(400, 2_000));
    flushQueuedFrames();
    expect(scrollToEnd).toHaveBeenCalledTimes(2);
    expect(jump.visible.set).toHaveBeenLastCalledWith(1);
  });

  it("does not fade in prepended Android history as a new reply", () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    native.OS = "android";
    const latest = userTurn("now", "Now");
    render([latest]);
    flushFrames();
    act(() => vi.advanceTimersByTime(1));
    render([userTurn("then", "Then"), latest]);
    expect(container.querySelector('[data-animate="false"]')?.textContent).toBe("then");
    expect(container.querySelector('[data-animate="true"]')?.textContent).toBe("now");
  });

  it("keeps the same Android paging row but waits for the desktop before accepting taps or drags", async () => {
    native.OS = "android";
    const read = vi.fn().mockResolvedValue(undefined);
    const turns = [userTurn("one", "hello")];
    render(turns, false, undefined, read, true);
    flushFrames();
    const older = container.querySelector("button")!;
    expect(older.disabled).toBe(true);
    act(() => { older.click(); listProps.onScrollBeginDrag(); listProps.onStartReached(); });
    expect(read).not.toHaveBeenCalled();
    render(turns, false, undefined, read);
    expect(container.querySelector("button")).toBe(older);
    expect(older.disabled).toBe(false);
    act(() => listProps.onStartReached());
    expect(read).not.toHaveBeenCalled();
    await act(async () => older.click());
    expect(read).toHaveBeenCalledTimes(1);
  });

  it("can page a short Android transcript and retry without requiring a scroll event", async () => {
    native.OS = "android";
    const read = vi.fn().mockRejectedValueOnce(new Error("offline")).mockResolvedValue(undefined);
    const turns = [userTurn("one", "hello")];
    render(turns, true, undefined, read);
    flushFrames();
    const older = () => container.querySelector("button")!;
    expect(older().textContent).toBe("Load earlier messages");
    expect(older().disabled).toBe(false);
    act(() => listProps.onStartReached());
    expect(read).not.toHaveBeenCalled();
    await act(async () => { older().click(); older().click(); });
    expect(read).toHaveBeenCalledTimes(1);
    expect(older().textContent).toBe("Retry loading earlier messages");
    await act(async () => { older().click(); });
    expect(read).toHaveBeenCalledTimes(2);
    render([userTurn("zero", "earlier"), ...turns]);
    flushFrames();
    expect(older()).toBeNull();
  });

  it("requests at most one automatic older page per Android drag and none while covered", async () => {
    native.OS = "android";
    const read = vi.fn().mockResolvedValue(undefined);
    const turns = [userTurn("latest", "hello")];
    render(turns, false, undefined, read);
    flushFrames();
    act(() => listProps.onScrollBeginDrag());
    await act(async () => listProps.onStartReached());
    await act(async () => listProps.onStartReached());
    expect(read).toHaveBeenCalledTimes(1);
    native.focused = false;
    render(turns, false, undefined, read);
    act(() => listProps.onScrollBeginDrag());
    await act(async () => listProps.onStartReached());
    expect(read).toHaveBeenCalledTimes(1);
  });

  it("reports the tail only when focused, positioned and still visible after a reply", () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const seen = vi.fn();
    const turns = [userTurn("previous", "Earlier message")];
    render(turns, false, seen);
    act(() => { vi.advanceTimersByTime(500); });
    expect(seen).not.toHaveBeenCalled();
    flushFrames();
    const scroll = (y: number) => act(() => listProps.onScroll({ nativeEvent: {
      contentOffset: { y }, contentSize: { height: 1_200 }, layoutMeasurement: { height: 800 },
    } }));
    scroll(0);
    act(() => { vi.advanceTimersByTime(500); });
    expect(seen).not.toHaveBeenCalled();
    scroll(400);
    native.focused = false;
    render(turns, false, seen);
    act(() => { vi.advanceTimersByTime(500); });
    expect(seen).not.toHaveBeenCalled();
    native.focused = true;
    render(turns, false, seen);
    act(() => { vi.advanceTimersByTime(500); });
    expect(seen).toHaveBeenCalledExactlyOnceWith(turns);
  });

  it.each([false, true])("leaves Android scrollback alone for a remote turn, then follows a local send (Mono=%s)", (mono) => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    native.OS = "android";
    native.mono = mono;
    const seen = vi.fn();
    const initial = Array.from({ length: 10 }, (_, index) => userTurn(String(index), "Older"));
    render(initial, false, seen);
    flushFrames();
    act(() => listProps.onScroll({ nativeEvent: {
      contentOffset: { y: 498 }, contentSize: { height: 1298 }, layoutMeasurement: { height: 800 },
    } }));
    scrollToEnd.mockClear();
    jump.visible.set.mockClear();
    act(() => listProps.onScrollBeginDrag());
    act(() => listProps.onScroll({ nativeEvent: {
      contentOffset: { y: 50 }, contentSize: { height: 1298 }, layoutMeasurement: { height: 800 },
    } }));
    const next = [...initial, userTurn("desktop", "From another device")];
    render(next, true, seen);
    flushFrames();
    act(() => { vi.advanceTimersByTime(500); });
    expect(scrollToEnd).not.toHaveBeenCalled();
    expect(native.scrollTo).not.toHaveBeenCalled();
    expect(jump.visible.set).toHaveBeenLastCalledWith(1);
    expect(seen).not.toHaveBeenCalled();
    render([...next, userTurn("pending:1", "Mine")], true, seen);
    flushFrames();
    expect(scrollToEnd).toHaveBeenCalledExactlyOnceWith({ animated: true });
  });

  it("respects an Android drag before a queued follow runs, and follows again at the end", () => {
    native.OS = "android";
    const initial = Array.from({ length: 10 }, (_, index) => userTurn(String(index), "Older"));
    render(initial);
    flushFrames();
    scrollToEnd.mockClear();
    const next = [...initial, userTurn("desktop", "First")];
    render(next);
    commitNativeLayout();
    act(() => listProps.onScrollBeginDrag());
    flushQueuedFrames();
    expect(scrollToEnd).not.toHaveBeenCalled();
    act(() => listProps.onScroll({ nativeEvent: {
      contentOffset: { y: 602 }, contentSize: { height: 1402 }, layoutMeasurement: { height: 800 },
    } }));
    render([...next, userTurn("second", "Second")]);
    flushFrames();
    expect(scrollToEnd).toHaveBeenCalledExactlyOnceWith({ animated: true });
  });

  it("anchors a sent message once, including its desktop confirmation", () => {
    const previous = userTurn("previous", "Earlier message");
    render([previous]);
    flushFrames();
    scrollToEnd.mockClear();

    render([previous, userTurn("pending:1", "Hello")]);
    flushFrames();
    expect(scrollToEnd).toHaveBeenCalledTimes(1);
    expect(scrollToEnd).toHaveBeenLastCalledWith({ animated: true });

    const confirmed = userTurn("confirmed", "Hello");
    render([previous, confirmed]);
    flushFrames();
    expect(scrollToEnd).toHaveBeenCalledTimes(1);

    // A separate send with identical text still needs its own anchor.
    render([previous, confirmed, userTurn("pending:2", "Hello")]);
    flushFrames();
    expect(scrollToEnd).toHaveBeenCalledTimes(2);
  });

  it("opens an idle session at its end, without the anchor's blank space", () => {
    const previous = userTurn("previous", "Earlier message");
    render([previous]);
    flushFrames();
    expect(native.scrollTo).not.toHaveBeenCalled();
    expect(scrollToEnd).toHaveBeenCalledExactlyOnceWith({ animated: false });
    const scroll = listProps.renderScrollComponent(listProps).props;
    expect(scroll.blankSpace.get()).toBe(0);
  });

  it("opens a working session anchored", () => {
    render([userTurn("previous", "Earlier message")], true);
    flushFrames();
    expect(native.scrollTo).toHaveBeenCalledExactlyOnceWith({ y: 36, animated: false });
    const scroll = listProps.renderScrollComponent(listProps).props;
    expect(scroll.blankSpace.get()).toBeGreaterThan(0);
  });

  it("combines a send and confirmation arriving before the queued scroll", () => {
    const previous = userTurn("previous", "Earlier message");
    render([previous]);
    flushFrames();
    scrollToEnd.mockClear();

    render([previous, userTurn("pending:1", "Hello")]);
    render([previous, userTurn("confirmed", "Hello")]);
    flushFrames();
    expect(scrollToEnd).toHaveBeenCalledTimes(1);
  });

  it("keeps the user anchor when an assistant-only turn arrives", () => {
    const user = userTurn("user", "Hello");
    render([user]);
    flushFrames();
    scrollToEnd.mockClear();

    render([user, { id: "reply", items: [{ type: "text", id: "reply", text: "Hi" }] }]);
    flushFrames();
    expect(scrollToEnd).not.toHaveBeenCalled();
  });

  it("combines distinct anchor changes before the queued scroll", () => {
    const previous = userTurn("previous", "Earlier message");
    render([previous]);
    flushFrames();
    scrollToEnd.mockClear();

    const first = userTurn("first", "First message");
    render([previous, first]);
    render([previous, first, userTurn("second", "Second message")]);
    flushFrames();
    expect(scrollToEnd).toHaveBeenCalledTimes(1);
  });

  it("waits for the new header and native scroll space before anchoring the first prompt", () => {
    native.top = 180;
    const pending = userTurn("pending:1", "Hello");
    render([pending]);
    flushQueuedFrames();
    expect(native.scrollTo).not.toHaveBeenCalled();

    commitNativeLayout();
    // Navigation removes the empty screen's workspace line before the queued scroll runs.
    native.top = 156;
    render([pending]);
    flushQueuedFrames();
    expect(native.scrollTo).not.toHaveBeenCalled();

    flushFrames();
    expect(native.scrollTo).toHaveBeenCalledExactlyOnceWith({ y: 36, animated: false });
  });

  it("keeps the first prompt at the exact anchor when confirmation adds the reply", () => {
    render([userTurn("pending:1", "Hello")]);
    flushFrames();
    native.scrollTo.mockClear();
    const confirmed = userTurn("confirmed", "Hello");
    confirmed.items.push({ type: "text", id: "reply", text: "Hi" });
    render([confirmed]);
    flushQueuedFrames();
    expect(native.scrollTo).not.toHaveBeenCalled();

    flushFrames();
    expect(native.scrollTo).toHaveBeenCalledExactlyOnceWith({ y: 36, animated: false });
    expect(scrollToEnd).not.toHaveBeenCalled();
  });

  const failedTurn = (id: string): Turn => ({
    id,
    items: [{ type: "notice", id: `error:${id}`, text: `Failure ${id}`, error: true }],
  });
  const sheet = () => container.querySelector<HTMLButtonElement>("[data-sheet]");

  it("opens error details on tap and keeps them dismissed through updates and history", () => {
    const failed = failedTurn("latest");
    render([failed]);
    expect(sheet()).toBeNull();
    expect(native.dismissKeyboard).not.toHaveBeenCalled();
    act(() => container.querySelector<HTMLButtonElement>('[data-notice="error:latest"]')!.click());
    expect(sheet()?.textContent).toBe("Failure latest");
    expect(native.dismissKeyboard).toHaveBeenCalledTimes(1);
    act(() => sheet()!.click());
    expect(sheet()).toBeNull();

    // A watch refresh can replace objects, and paging can add older errors.
    render([failedTurn("older"), structuredClone(failed)]);
    expect(sheet()).toBeNull();
    act(() => container.querySelector<HTMLButtonElement>('[data-notice="error:latest"]')!.click());
    expect(sheet()?.textContent).toBe("Failure latest");
    act(() => sheet()!.click());

    render([failed, failedTurn("new")]);
    expect(sheet()).toBeNull();
    act(() => container.querySelector<HTMLButtonElement>('[data-notice="error:new"]')!.click());
    expect(sheet()?.textContent).toBe("Failure new");
  });

  it("leaves historical errors closed when a later turn exists", () => {
    render([failedTurn("old"), userTurn("latest", "Try again")]);
    expect(sheet()).toBeNull();
    act(() => container.querySelector<HTMLButtonElement>('[data-notice="error:old"]')!.click());
    expect(sheet()?.textContent).toBe("Failure old");
  });

  it("keeps errors closed until tapped and hides selected details while unfocused", () => {
    const failed = failedTurn("latest");
    native.focused = false;
    render([failed], true);
    expect(sheet()).toBeNull();
    native.focused = true;
    render([failed], true);
    expect(sheet()).toBeNull();
    render([failed]);
    expect(sheet()).toBeNull();
    act(() => container.querySelector<HTMLButtonElement>('[data-notice="error:latest"]')!.click());
    expect(sheet()?.textContent).toBe("Failure latest");

    native.focused = false;
    render([failed]);
    expect(sheet()).toBeNull();
    native.focused = true;
    render([failed]);
    expect(sheet()?.textContent).toBe("Failure latest");
  });

  it("skips historical TranscriptRow and TranscriptTurn renders across 20 tail streaming patches in a 30-turn conversation", () => {
    native.OS = "android";
    const loadOlder = vi.fn().mockResolvedValue(undefined);
    const history: Turn[] = Array.from({ length: 29 }, (_, index) => ({
      id: `turn-${index}`,
      items: [
        { type: "user", id: `u-${index}`, text: `Prompt ${index}` },
        { type: "text", id: `r-${index}`, text: `Answer ${index}`, streaming: false },
      ],
    }));
    const tailUser = { type: "user" as const, id: "u-29", text: "Explain memoization" };
    const makeTail = (chunk: number): Turn => ({
      id: "turn-29",
      items: [
        tailUser,
        { type: "text", id: "r-29", text: `Chunk ${chunk}`, streaming: true },
      ],
    });

    render([...history, makeTail(0)], true, undefined, loadOlder);
    flushFrames();

    const initialRenderItem = listProps.renderItem;
    const slackSet = sharedValues[0].set;
    renderCounts.row.clear();
    renderCounts.turn.clear();
    slackSet.mockClear();

    for (let patch = 1; patch <= 20; patch += 1) {
      render([...history, makeTail(patch)], true, undefined, loadOlder);
      expect(listProps.renderItem).toBe(initialRenderItem);
    }

    for (const turn of history) {
      expect(renderCounts.row.get(turn.id) ?? 0).toBe(0);
      expect(renderCounts.turn.get(turn.id) ?? 0).toBe(0);
    }
    expect(renderCounts.row.get("turn-29")).toBe(20);
    expect(renderCounts.turn.get("turn-29")).toBe(20);
    // Same-height streaming patches must not dispatch redundant slack.set writes.
    expect(slackSet).not.toHaveBeenCalled();

    // When the tail turn's height actually changes, onRowLayout updates slack/blankSpace.
    const beforeBlank = listProps.renderScrollComponent(listProps).props.blankSpace.get();
    const tallerTail: Turn = {
      id: "turn-29",
      items: [
        tailUser,
        { type: "text", id: "r-29", text: "Chunk 20", streaming: true },
        { type: "text", id: "r-29-extra", text: "More content", streaming: true },
      ],
    };
    render([...history, tallerTail], true, undefined, loadOlder);
    expect(slackSet).toHaveBeenCalledTimes(1);
    const afterBlank = listProps.renderScrollComponent(listProps).props.blankSpace.get();
    expect(afterBlank).toBe(beforeBlank - 40);
  });

  it("avoids scanning historical turns for read targets during streaming and still confirms when settled in viewport", () => {
    native.OS = "android";
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const read = { id: "r-29", confirm: vi.fn() };
    const history: Turn[] = Array.from({ length: 29 }, (_, index) => ({
      id: `turn-${index}`,
      items: [
        { type: "user", id: `u-${index}`, text: `Prompt ${index}` },
        { type: "text", id: `r-${index}`, text: `Answer ${index}`, streaming: false },
      ],
    }));
    const tailUser = { type: "user" as const, id: "u-29", text: "Latest question" };
    const makeTail = (text: string, streaming: boolean): Turn => ({
      id: "turn-29",
      items: [
        tailUser,
        { type: "text", id: "r-29", text, streaming },
      ],
    });

    render([...history, makeTail("Streaming...", true)], false, undefined, undefined, false, read);
    flushFrames();
    const totalHeight = 156 + 106 + 30 * 140 + 29 * 4;
    act(() => listProps.onScroll({ nativeEvent: {
      contentOffset: { y: totalHeight - 800 },
      contentSize: { height: totalHeight },
      layoutMeasurement: { height: 800 },
    } }));

    const someSpies = history.map((turn) => vi.spyOn(turn.items, "some"));
    renderCounts.row.clear();
    renderCounts.turn.clear();

    // Settled reply at the tail matches immediately via findLast without scanning history.
    native.replyY = 300;
    render([...history, makeTail("Final answer", false)], false, undefined, undefined, false, read);
    flushFrames();

    for (const spy of someSpies) expect(spy).not.toHaveBeenCalled();
    for (const turn of history) {
      expect(renderCounts.row.get(turn.id) ?? 0).toBe(0);
      expect(renderCounts.turn.get(turn.id) ?? 0).toBe(0);
    }

    act(() => vi.advanceTimersByTime(350));
    expect(read.confirm).toHaveBeenCalledOnce();
  });

  it("holds the previous measured minHeight for two frames when a turn shrinks", () => {
    const tailUser = { type: "user" as const, id: "u-1", text: "Run task" };
    const expanded: Turn = {
      id: "turn-1",
      items: [
        tailUser,
        { type: "text", id: "work", text: "Working...", streaming: true },
        { type: "text", id: "reply", text: "Draft", streaming: true },
      ],
    };
    render([expanded], true);
    flushFrames();

    const rowWrapper = () => container.querySelector<HTMLDivElement>("[data-min-height]");
    expect(rowWrapper()?.dataset.minHeight).toBe("0");

    // Collapse the turn to fewer items (height shrinks from 180 to 100).
    const collapsed: Turn = {
      id: "turn-1",
      items: [tailUser],
    };
    render([collapsed], true);
    // In the same commit as the shorter turn, the row holds its previous 180px height.
    expect(rowWrapper()?.dataset.minHeight).toBe("180");

    // After two animation frames, the hold releases back to 0.
    flushQueuedFrames();
    expect(rowWrapper()?.dataset.minHeight).toBe("0");
  });
});
