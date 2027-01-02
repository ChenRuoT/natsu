import { act, forwardRef, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Alert } from "react-native";

import MonoFileScreen from "@/app/mono-profile/[monoId]/file";
import { clearMonoFileDraft } from "@/features/workspace/monoFileDrafts";

type BeforeRemoveEvent = {
  preventDefault: ReturnType<typeof vi.fn>;
  data: { action: { type: string } };
};

const runtime = vi.hoisted(() => ({
  offline: false,
  owner: "desktop-1",
  monoId: "mono-1",
  file: "memory" as "memory" | "soul",
  command: vi.fn(),
  back: vi.fn(),
  dispatch: vi.fn(),
  setStringAsync: vi.fn(async () => true),
  beforeRemove: null as ((event: BeforeRemoveEvent) => void) | null,
  headerRight: null as (() => ReactNode) | null,
}));

vi.mock("expo-clipboard", () => ({
  setStringAsync: runtime.setStringAsync,
}));

vi.mock("expo-router/react-navigation", () => ({
  useHeaderHeight: () => 56,
}));

vi.mock("expo-router", () => ({
  router: { back: runtime.back },
  useLocalSearchParams: () => ({ monoId: runtime.monoId, file: runtime.file }),
  useNavigation: () => ({
    addListener: (event: string, listener: (e: BeforeRemoveEvent) => void) => {
      if (event === "beforeRemove") runtime.beforeRemove = listener;
      return () => {
        if (event === "beforeRemove" && runtime.beforeRemove === listener) {
          runtime.beforeRemove = null;
        }
      };
    },
    dispatch: runtime.dispatch,
  }),
  Stack: {
    Screen: ({ options }: { options?: { headerRight?: () => ReactNode } }) => {
      runtime.headerRight = options?.headerRight ?? null;
      return <header>{options?.headerRight ? options.headerRight() : null}</header>;
    },
  },
}));

vi.mock("react-native-keyboard-controller", () => ({
  KeyboardAvoidingView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ bottom: 16 }),
}));

vi.mock("@/features/connection/ConnectionProvider", () => ({
  useConnectionActions: () => ({ command: runtime.command }),
  useConnectionState: () => ({ pairing: { desktop: { fingerprint: runtime.owner } } }),
}));

vi.mock("@/features/connection/ConnectionNotice", () => ({
  useOffline: () => runtime.offline,
}));

vi.mock("@/features/files/codeScreen", () => ({
  HeaderButton: ({ label, onPress }: { label: string; onPress: () => void }) => (
    <button aria-label={label} onClick={onPress}>
      {label}
    </button>
  ),
}));

vi.mock("@/ui/StatusAnnouncement", () => ({
  LoadingIndicator: ({ label }: { label: string }) => <span role="status">{label}</span>,
  StatusMessage: ({ children }: { children?: ReactNode }) => <p>{children}</p>,
}));

vi.mock("@/ui/theme", () => ({
  useColors: () => ({}),
  useScheme: () => "dark",
  themedStyles: (build: (colors: object) => object) => () => build({}),
}));

vi.mock("react-native", () => ({
  Platform: {
    OS: "android",
    select: <T,>(values: { default: T }) => values.default,
  },
  Alert: { alert: vi.fn() },
  Pressable: ({ children, onPress }: { children?: ReactNode; onPress?: () => void }) => (
    <div onClick={onPress}>{children}</div>
  ),
  TextInput: forwardRef<
    HTMLTextAreaElement,
    { value: string; editable: boolean; onChangeText: (text: string) => void }
  >((props, ref) => (
    <textarea
      ref={ref}
      value={props.value}
      disabled={!props.editable}
      onInput={(event) => props.onChangeText(event.currentTarget.value)}
    />
  )),
}));

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;

const flush = () => act(async () => { await Promise.resolve(); });

const mount = async (initial = { text: "old memory", hash: "h1" }) => {
  runtime.command.mockImplementation(async (method: string) => {
    if (method === "mono.file") return initial;
    return { hash: "h2" };
  });
  await act(async () => {
    root.render(<MonoFileScreen />);
  });
  await flush();
};

const editor = () => container.querySelector("textarea")!;
const edit = (value: string) => {
  const input = editor();
  act(() => {
    input.value = value;
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
};

const triggerBack = () => {
  const event: BeforeRemoveEvent = {
    preventDefault: vi.fn(),
    data: { action: { type: "GO_BACK" } },
  };
  act(() => {
    runtime.beforeRemove?.(event);
  });
  return event;
};

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.clearAllMocks();
  runtime.offline = false;
  runtime.owner = "desktop-1";
  runtime.monoId = "mono-1";
  runtime.file = "memory";
  runtime.beforeRemove = null;
  runtime.headerRight = null;
  clearMonoFileDraft(runtime.owner, runtime.monoId, runtime.file);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  clearMonoFileDraft(runtime.owner, runtime.monoId, runtime.file);
});

it("allows leaving without saving when there are no edits", async () => {
  await mount();
  const event = triggerBack();
  expect(event.preventDefault).not.toHaveBeenCalled();
  expect(runtime.command).toHaveBeenCalledTimes(1);
  expect(runtime.dispatch).not.toHaveBeenCalled();
});

it("intercepts beforeRemove, saves changes, prevents duplicate saves, and dispatches navigation on success", async () => {
  let resolveSave!: (value: { hash: string }) => void;
  await mount();
  runtime.command.mockImplementationOnce(
    () => new Promise<{ hash: string }>((resolve) => { resolveSave = resolve; }),
  );

  edit("updated memory");
  const event = triggerBack();
  expect(event.preventDefault).toHaveBeenCalledOnce();
  expect(runtime.dispatch).not.toHaveBeenCalled();
  expect(container.querySelector('[role="status"]')?.textContent).toBe("Saving…");

  // Second back attempt while saving does not trigger a duplicate mono.saveFile.
  const secondEvent = triggerBack();
  expect(secondEvent.preventDefault).toHaveBeenCalledOnce();
  const saveCalls = runtime.command.mock.calls.filter(([method]) => method === "mono.saveFile");
  expect(saveCalls).toHaveLength(1);
  expect(saveCalls[0][1]).toEqual({
    monoId: "mono-1",
    file: "memory",
    text: "updated memory",
    expectedHash: "h1",
  });

  await act(async () => resolveSave({ hash: "h2" }));
  expect(runtime.dispatch).toHaveBeenCalledExactlyOnceWith(event.data.action);
});

it("stays on the editor with edited text intact when save fails, and supports copy, retry, and discard", async () => {
  await mount();
  runtime.command.mockRejectedValueOnce(new Error("Hash conflict"));

  edit("unsaved notes");
  const event = triggerBack();
  await flush();

  expect(event.preventDefault).toHaveBeenCalledOnce();
  expect(runtime.dispatch).not.toHaveBeenCalled();
  expect(editor().value).toBe("unsaved notes");

  const alertMock = Alert.alert as ReturnType<typeof vi.fn>;
  expect(alertMock).toHaveBeenCalledWith(
    "Couldn’t save memory",
    "Hash conflict",
    expect.any(Array),
    { cancelable: true },
  );
  const actions = alertMock.mock.calls[0][2] as { text: string; onPress?: () => void }[];
  expect(actions.map((item) => item.text)).toEqual([
    "Retry",
    "Copy all",
    "Discard changes",
  ]);

  // Copy all copies the full edited text and keeps the user on the page.
  await act(async () => actions[1].onPress?.());
  expect(runtime.setStringAsync).toHaveBeenCalledWith("unsaved notes");
  expect(runtime.dispatch).not.toHaveBeenCalled();
  expect(editor().value).toBe("unsaved notes");

  // Retry succeeds and dispatches the intercepted navigation action.
  runtime.command.mockResolvedValueOnce({ hash: "h2" });
  await act(async () => actions[0].onPress?.());
  await flush();
  expect(runtime.dispatch).toHaveBeenCalledExactlyOnceWith(event.data.action);
});

it("discards unsaved changes and leaves when the user chooses Discard changes", async () => {
  await mount();
  runtime.command.mockRejectedValueOnce(new Error("Offline"));

  edit("draft to discard");
  const event = triggerBack();
  await flush();

  const actions = (Alert.alert as ReturnType<typeof vi.fn>).mock.calls[0][2] as {
    text: string;
    onPress?: () => void;
  }[];
  act(() => actions[2].onPress?.());
  expect(runtime.dispatch).toHaveBeenCalledExactlyOnceWith(event.data.action);
});

it("recovers stashed edits on reopen after a forced unmount bypassing beforeRemove", async () => {
  await mount({ text: "server text", hash: "h1" });
  edit("unsaved before forced close");

  // Simulate forced unmount without firing beforeRemove.
  act(() => root.unmount());
  expect(runtime.command.mock.calls.filter(([method]) => method === "mono.saveFile")).toHaveLength(0);

  // Reopen the same Mono file: user is prompted to restore the stashed draft.
  root = createRoot(container);
  await mount({ text: "server text", hash: "h1" });

  const alertMock = Alert.alert as ReturnType<typeof vi.fn>;
  expect(alertMock).toHaveBeenCalledWith(
    "Recover unsaved changes?",
    expect.any(String),
    expect.any(Array),
  );
  const actions = alertMock.mock.calls[0][2] as { text: string; onPress?: () => void }[];
  act(() => actions[1].onPress?.());
  expect(editor().value).toBe("unsaved before forced close");
});
