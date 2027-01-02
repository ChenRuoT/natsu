import * as Clipboard from "expo-clipboard";
import { useMemo, useRef, type ReactNode } from "react";
import { Alert, Linking, Text, type TextProps } from "react-native";

import { hasTextSelection } from "@/features/connection/nativeLink";
import { t as tNow, useT } from "@/i18n/i18n";
import { destination } from "./messageLinks";

export async function copyLinkText(value: string) {
  try {
    if (await Clipboard.setStringAsync(value)) return;
  } catch {
    // Keep the same literal value available, even if the reply streamed on.
  }
  Alert.alert(tNow("sessions.markdown.copyFailed"), undefined, [
    { text: tNow("sessions.sessionToolbar.cancel"), style: "cancel" },
    { text: tNow("sessions.markdown.retry"), onPress: () => void copyLinkText(value) },
  ]);
}

/** A link has a single target even if its label looks like another URL or
 * a file. A long press exposes the literal address without navigating. */
export function MessageLink({
  href, label, openFile, style, children,
}: {
  href: string;
  label: string;
  openFile?: (path: string) => void;
  style?: TextProps["style"];
  children: ReactNode;
}) {
  const t = useT();
  const held = useRef(false);
  const start = useRef<{ x: number; y: number; href: string; selected?: boolean } | null>(null);
  const target = useMemo(() => destination(href), [href]);
  const path = target.kind === "project" || target.kind === "unavailable";
  const copyAddress = t(path ? "sessions.markdown.copyPath" : "sessions.markdown.copyAddress");
  const copyLabel = t("sessions.markdown.copyLabel");
  const options = (title: string) => Alert.alert(title, href, [
    { text: t("sessions.sessionToolbar.cancel"), style: "cancel" },
    ...(label !== href ? [{ text: copyLabel, onPress: () => void copyLinkText(label) }] : []),
    { text: copyAddress, onPress: () => void copyLinkText(href) },
  ], { cancelable: true });
  const open = async () => {
    if (target.kind === "web") {
      try {
        await Linking.openURL(target.url);
      } catch {
        options(t("sessions.markdown.openFailed"));
      }
    } else if (target.kind === "project" && openFile) {
      openFile(target.path);
    } else {
      options(t(path ? "sessions.markdown.pathUnavailable" : target.kind === "invalid"
        ? "sessions.markdown.invalidAddress" : "sessions.markdown.unsupported"));
    }
  };
  return (
    <Text
      style={style}
      accessibilityRole="link"
      accessibilityLabel={label}
      accessibilityHint={t("sessions.markdown.linkHint")}
      accessibilityActions={[
        { name: "copyAddress", label: copyAddress },
        ...(label !== href ? [{ name: "copyLabel", label: copyLabel }] : []),
      ]}
      onAccessibilityAction={event => {
        const action = event.nativeEvent.actionName;
        if (action === "copyAddress") void copyLinkText(href);
        if (action === "copyLabel") void copyLinkText(label);
      }}
      onPressIn={({ nativeEvent }) => {
        held.current = false;
        start.current = {
          x: nativeEvent.pageX, y: nativeEvent.pageY, href,
          selected: hasTextSelection?.(nativeEvent.timestamp),
        };
      }}
      onLongPress={() => {
        held.current = true;
        if (start.current?.selected || (start.current && start.current.href !== href)) return;
        options(t("sessions.markdown.linkActions"));
      }}
      onPress={({ nativeEvent }) => {
        const down = start.current;
        start.current = null;
        if (held.current || down?.selected || (down && (
          down.href !== href || Math.hypot(down.x - nativeEvent.pageX, down.y - nativeEvent.pageY) > 10
        ))) return;
        void open();
      }}
    >
      {children}
    </Text>
  );
}
