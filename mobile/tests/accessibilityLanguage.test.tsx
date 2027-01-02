import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import RootLayout from "@/app/_layout";
import AppearanceScreen from "@/app/settings/appearance";
import { SessionRenameDialog } from "@/features/sessions/SessionRenameDialog";
import { SettingsRow } from "@/features/settings/SettingsUI";
import { setLanguagePreferenceState } from "@/i18n/i18n";
import { AccessibleModal } from "@/ui/AccessibleModal";
import { ChoiceMenu } from "@/ui/ChoiceMenu";

type Children = { children?: ReactNode };

const runtime = vi.hoisted(() => ({
  os: "ios" as "ios" | "android",
}));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return runtime.os;
    },
  },
  AccessibilityInfo: { sendAccessibilityEvent: vi.fn() },
  StyleSheet: { hairlineWidth: 1, absoluteFill: {} },
  ActivityIndicator: () => null,
  Image: () => null,
  RefreshControl: () => null,
  Switch: () => null,
  Modal: ({ visible, children }: Children & { visible?: boolean }) =>
    visible ? <section role="dialog">{children}</section> : null,
  KeyboardAvoidingView: ({
    children,
    accessibilityLanguage,
  }: Children & { accessibilityLanguage?: string }) => (
    <div
      data-testid="keyboard-avoiding-view"
      data-accessibility-language={accessibilityLanguage}
    >
      {children}
    </div>
  ),
  View: ({
    children,
    accessibilityViewIsModal,
    accessibilityLanguage,
  }: Children & {
    accessibilityViewIsModal?: boolean;
    accessibilityLanguage?: string;
  }) => (
    <div
      data-modal-view={accessibilityViewIsModal ? "true" : undefined}
      data-accessibility-language={accessibilityLanguage}
    >
      {children}
    </div>
  ),
  ScrollView: ({ children }: Children) => <section>{children}</section>,
  Text: ({
    children,
    accessibilityLanguage,
  }: Children & { accessibilityLanguage?: string }) => (
    <span data-accessibility-language={accessibilityLanguage}>{children}</span>
  ),
  TextInput: ({
    value,
    onChangeText,
    accessibilityLabel,
  }: {
    value?: string;
    onChangeText?: (text: string) => void;
    accessibilityLabel?: string;
  }) => (
    <input
      aria-label={accessibilityLabel}
      value={value}
      onInput={(e) => onChangeText?.(e.currentTarget.value)}
    />
  ),
  Pressable: ({
    children,
    onPress,
    accessibilityRole,
    accessibilityLabel,
    accessibilityLanguage,
    accessibilityState,
  }: Children & {
    onPress?: () => void;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityLanguage?: string;
    accessibilityState?: { checked?: boolean; selected?: boolean };
  }) => (
    <button
      role={accessibilityRole}
      aria-label={accessibilityLabel}
      aria-checked={accessibilityState?.checked}
      data-accessibility-language={accessibilityLanguage}
      onClick={onPress}
    >
      {children}
    </button>
  ),
}));

vi.mock("react-native-gesture-handler", () => ({
  GestureHandlerRootView: ({
    children,
    accessibilityLanguage,
  }: Children & { accessibilityLanguage?: string }) => (
    <div
      data-testid="gesture-root"
      data-accessibility-language={accessibilityLanguage}
    >
      {children}
    </div>
  ),
}));

vi.mock("react-native-keyboard-controller", () => ({
  KeyboardProvider: ({ children }: Children) => <>{children}</>,
}));

vi.mock("react-native-safe-area-context", () => ({
  SafeAreaProvider: ({ children }: Children) => <>{children}</>,
  useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
}));

vi.mock("expo-router", () => ({
  DarkTheme: { colors: {} },
  DefaultTheme: { colors: {} },
  ThemeProvider: ({ children }: Children) => <>{children}</>,
  Stack: Object.assign(({ children }: Children) => <>{children}</>, {
    Screen: () => null,
  }),
  useLocalSearchParams: () => ({}),
}));

vi.mock("expo-router/react-navigation", () => ({
  useHeaderHeight: () => 56,
}));

vi.mock("expo-status-bar", () => ({
  StatusBar: () => null,
}));

vi.mock("expo-haptics", () => ({
  selectionAsync: vi.fn(),
}));

vi.mock("expo-sqlite/kv-store", () => ({
  default: {
    getItemSync: () => null,
    setItem: vi.fn(async () => {}),
    setItemSync: vi.fn(),
  },
}));

vi.mock("@expo/ui", () => ({
  Host: ({ children }: Children) => <div>{children}</div>,
  Slider: () => null,
}));

vi.mock("@expo/ui/swift-ui", () => ({
  Host: ({ children }: Children) => <div>{children}</div>,
  Picker: ({ children }: Children) => <div>{children}</div>,
  Slider: () => null,
  Text: ({ children }: Children) => <span>{children}</span>,
}));

vi.mock("@expo/ui/swift-ui/modifiers", () => ({
  accessibilityLabel: () => ({}),
  pickerStyle: () => ({}),
  tag: () => ({}),
  tint: () => ({}),
}));

vi.mock("@/features/connection/ConnectionProvider", () => ({
  ConnectionProvider: ({ children }: Children) => <>{children}</>,
  useConnection: () => ({ pairing: null }),
  useConnectionState: () => ({ pairing: null }),
}));

vi.mock("@/features/connection/WorkspaceGate", () => ({
  WorkspaceGate: ({ children }: Children) => <>{children}</>,
}));

vi.mock("@/features/notifications/SessionNotifications", () => ({
  SessionNotifications: () => null,
}));

vi.mock("@/features/sessions/SessionActivity", () => ({
  SessionActivity: () => null,
}));

vi.mock("@/features/sessions/SessionScreen", () => ({
  SessionFrame: ({ children }: Children) => <>{children}</>,
}));

vi.mock("@/features/workspace/WorkspaceDrawer", () => ({
  WorkspaceDrawer: () => null,
}));

vi.mock("@/features/workspace/WorkspaceProvider", () => ({
  WorkspaceProvider: ({ children }: Children) => <>{children}</>,
  useWorkspace: () => ({ projects: [] }),
  useWorkspaceProjects: () => ({ projects: [] }),
}));

vi.mock("@/features/workspace/WorkspaceLayout", () => ({
  WorkspaceLayout: ({ children }: Children) => <>{children}</>,
}));

vi.mock("@/features/workspace/routing", () => ({
  projectForRoute: () => undefined,
}));

vi.mock("@/features/background/useEmptyBackground", () => ({
  OPACITY_RANGE: { min: 0, max: 1 },
  useEmptyBackground: () => ({
    settings: { image: null, opacity: 0.5 },
    background: null,
    busy: false,
    pickImage: vi.fn(),
    removeImage: vi.fn(),
    setOpacity: vi.fn(),
  }),
}));

vi.mock("@/features/files/codeScreen", () => ({
  codeScreenOptions: () => ({}),
  HEADER_OWN_BLUR: {},
  modalStackOptions: () => ({}),
}));

vi.mock("@/features/settings/appearance", () => ({
  applySavedAppearance: vi.fn(),
  useAppearancePreference: () => ["system", vi.fn()] as const,
}));

vi.mock("@/features/settings/PreferenceStatus", () => ({
  PreferenceStatus: () => null,
}));

vi.mock("@/features/settings/toolCalls", () => ({
  useCollapsedToolCalls: () => [true, vi.fn()] as const,
}));

vi.mock("@/features/settings/monoOnly", () => ({
  useLayoutChanging: () => false,
  useMonoOnlyLayout: () => [false, vi.fn()] as const,
}));

vi.mock("@/ui/Timed", () => ({
  Timed: ({ children }: Children) => <>{children}</>,
}));

vi.mock("@/ui/ModalSheet", () => ({
  modalSheetOptions: () => ({}),
}));

vi.mock("@/ui/DitherLoading", () => ({
  DitherLoading: () => null,
}));

vi.mock("@/ui/ScenePager", () => ({
  ScenePagerHost: ({ children }: Children) => <>{children}</>,
}));

vi.mock("@/ui/Icon", () => ({
  Icon: () => null,
}));

vi.mock("@/ui/SectionHeading", () => ({
  SectionHeading: ({ children }: Children) => <h2>{children}</h2>,
}));

vi.mock("@/ui/theme", () => {
  const colors = {
    background: "#fff",
    sheet: "#fff",
    surface: "#fff",
    surfaceRaised: "#fff",
    content: "#000",
    muted: "#666",
    faint: "#999",
    stroke: "#ccc",
    accent: "#00f",
    deletions: "#f00",
    selection: "#eee",
    fill: "#f5f5f5",
  };
  return {
    radii: { card: 16, row: 8 },
    THEMES: { natsu: { label: "Natsu" } },
    ACCENTS: { glacier: { label: "Glacier", light: "#00f", dark: "#00f" } },
    paletteFor: () => colors,
    useColors: () => colors,
    useScheme: () => "light",
    useTheme: () => "natsu",
    useAccent: () => "theme",
    setTheme: vi.fn(),
    setAccent: vi.fn(),
    themedStyles: (fn: (palette: typeof colors) => object) => () => fn(colors),
  };
});

describe("accessibilityLanguage bindings", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (
      globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
    ).IS_REACT_ACT_ENVIRONMENT = true;
    runtime.os = "ios";
    setLanguagePreferenceState("en");
    container = document.createElement("div");
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    setLanguagePreferenceState("system");
  });

  it("binds useLocale() on RootLayout GestureHandlerRootView and updates dynamically on language switch", () => {
    act(() => root.render(<RootLayout />));
    const gestureRoot = container.querySelector('[data-testid="gesture-root"]');
    expect(gestureRoot?.getAttribute("data-accessibility-language")).toBe("en");

    act(() => setLanguagePreferenceState("zh-CN"));
    expect(gestureRoot?.getAttribute("data-accessibility-language")).toBe(
      "zh-CN",
    );

    act(() => setLanguagePreferenceState("en"));
    expect(gestureRoot?.getAttribute("data-accessibility-language")).toBe("en");
  });

  it("binds useLocale() on AccessibleModal outermost container, updates dynamically, and supports explicit override", () => {
    // Without overlay: outermost container inside Modal is the content View.
    act(() =>
      root.render(
        <AccessibleModal visible>
          <span>Full-screen modal</span>
        </AccessibleModal>,
      ),
    );
    const contentOnly = container.querySelector('[data-modal-view="true"]');
    expect(contentOnly?.getAttribute("data-accessibility-language")).toBe("en");

    act(() => setLanguagePreferenceState("zh-CN"));
    expect(contentOnly?.getAttribute("data-accessibility-language")).toBe(
      "zh-CN",
    );

    // With overlay: outermost container inside Modal is the overlay View covering backdrop and content.
    act(() =>
      root.render(
        <AccessibleModal
          visible
          transparent
          overlayStyle={{ flex: 1 }}
          backdropAccessibilityLabel="Close"
        >
          <span>Overlay modal</span>
        </AccessibleModal>,
      ),
    );
    const dialog = container.querySelector('section[role="dialog"]');
    const overlayView = dialog?.firstElementChild;
    const innerModalView = container.querySelector('[data-modal-view="true"]');
    expect(overlayView?.getAttribute("data-accessibility-language")).toBe(
      "zh-CN",
    );
    expect(
      innerModalView?.getAttribute("data-accessibility-language"),
    ).toBeNull();

    // Explicit override takes precedence over useLocale().
    act(() =>
      root.render(
        <AccessibleModal
          visible
          transparent
          overlayStyle={{ flex: 1 }}
          accessibilityLanguage="en"
        >
          <span>Overridden modal</span>
        </AccessibleModal>,
      ),
    );
    expect(
      dialog?.firstElementChild?.getAttribute("data-accessibility-language"),
    ).toBe("en");
  });

  it("binds useLocale() on ChoiceMenu Modal overlay root and updates on language switch", () => {
    act(() =>
      root.render(
        <ChoiceMenu
          label="Actions"
          actions={[{ label: "Rename", onPress: vi.fn() }]}
        >
          <span>Open</span>
        </ChoiceMenu>,
      ),
    );

    const trigger = container.querySelector(
      'button[aria-label="Actions"]',
    ) as HTMLButtonElement;
    act(() => trigger.click());

    const overlay = container.querySelector(
      'section[role="dialog"]',
    )?.firstElementChild;
    expect(overlay?.getAttribute("data-accessibility-language")).toBe("en");

    act(() => setLanguagePreferenceState("zh-CN"));
    expect(overlay?.getAttribute("data-accessibility-language")).toBe("zh-CN");
  });

  it("binds useLocale() on SessionRenameDialog Modal root container and updates on language switch", () => {
    act(() =>
      root.render(<SessionRenameDialog title="Initial" onFinish={vi.fn()} />),
    );

    const dialogRoot = container.querySelector(
      '[data-testid="keyboard-avoiding-view"]',
    );
    expect(dialogRoot?.getAttribute("data-accessibility-language")).toBe("en");

    act(() => setLanguagePreferenceState("zh-CN"));
    expect(dialogRoot?.getAttribute("data-accessibility-language")).toBe(
      "zh-CN",
    );
  });

  it.each(["ios", "android"] as const)(
    "forwards accessibilityLanguage in SettingsRow to Pressable and label Text on %s",
    (os) => {
      runtime.os = os;
      act(() =>
        root.render(<SettingsRow label="简体中文" accessibilityLanguage="zh-CN" onPress={() => {}} />),
      );
      const row = container.querySelector("button");
      const label = container.querySelector("span");
      expect(row?.getAttribute("data-accessibility-language")).toBe("zh-CN");
      expect(label?.getAttribute("data-accessibility-language")).toBe("zh-CN");
    },
  );

  it("annotates English and 简体中文 endonyms in LanguageList while leaving System unset across language switches", () => {
    act(() => root.render(<AppearanceScreen />));

    const getRow = (ariaLabel: string) =>
      container.querySelector(
        `button[role="radio"][aria-label="${ariaLabel}"]`,
      ) as HTMLButtonElement | null;

    // While app locale is "en":
    const systemEn = getRow("System");
    const englishEn = getRow("English");
    const chineseEn = getRow("简体中文");
    expect(systemEn).not.toBeNull();
    expect(systemEn?.getAttribute("data-accessibility-language")).toBeNull();
    expect(
      systemEn?.querySelector("span")?.getAttribute("data-accessibility-language"),
    ).toBeNull();
    expect(englishEn?.getAttribute("data-accessibility-language")).toBe("en");
    expect(
      englishEn?.querySelector("span")?.getAttribute("data-accessibility-language"),
    ).toBe("en");
    expect(chineseEn?.getAttribute("data-accessibility-language")).toBe(
      "zh-CN",
    );
    expect(
      chineseEn?.querySelector("span")?.getAttribute("data-accessibility-language"),
    ).toBe("zh-CN");

    // Switch to zh-CN via clicking the 简体中文 option:
    act(() => chineseEn?.click());

    const systemZh = getRow("跟随系统");
    const englishZh = getRow("English");
    const chineseZh = getRow("简体中文");
    expect(systemZh).not.toBeNull();
    expect(systemZh?.getAttribute("data-accessibility-language")).toBeNull();
    expect(
      systemZh?.querySelector("span")?.getAttribute("data-accessibility-language"),
    ).toBeNull();
    expect(englishZh?.getAttribute("data-accessibility-language")).toBe("en");
    expect(chineseZh?.getAttribute("data-accessibility-language")).toBe(
      "zh-CN",
    );
  });
});
