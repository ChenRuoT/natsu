import * as Haptics from "expo-haptics";
import { router } from "expo-router";
import { createContext, use, useEffect } from "react";
import { Alert, Pressable, Text, View } from "react-native";

import type { TurnItem } from "@/features/workspace/types";
import { resolveChoices, type Unsettled } from "@/features/connection/receipts";
import { choiceKey, submitChoice, useChoiceAttempt } from "./choiceAttempts";
import { t as tNow, useT } from "@/i18n/i18n";
import { Icon } from "@/ui/Icon";
import { themedStyles, useColors, withAlpha } from "@/ui/theme";

type DocumentItem = Extract<TurnItem, { type: "document" }>;

/** Sends a suggested reply as the user's message; set by a Mono's chat. */
export const MonoChoose = createContext<{
  scope: string;
  ready: boolean;
  receipts: Unsettled[];
  send: (text: string, prompt?: string) => Promise<void>;
} | null>(null);

/** What a long-pressed message in a Mono's chat can do beyond copying. */
export const MonoMessageActions = createContext<{
  reply: (text: string) => void;
  markUnread: () => void;
} | null>(null);

/** Picking a suggested reply, with a failed send told rather than lost. */
export function useMonoChoose() {
  const send = use(MonoChoose)?.send;
  if (!send) return null;
  return (text: string) => {
    void Haptics.selectionAsync();
    send(text).catch((reason: unknown) =>
      Alert.alert(
        tNow("sessions.monoCards.couldntSendTitle"),
        reason instanceof Error ? reason.message : String(reason),
      ),
    );
  };
}

/** A document a Mono wrote opens in a sheet, as a file does. */
export function openDocument(documentId: string, title?: string) {
  router.push({
    pathname: "/document",
    params: { documentId, ...(title ? { title } : {}) },
  });
}

/**
 * A Mono's suggested replies, as the desktop's: a card each with a ring. A tap
 * sends it; once a reply follows, the one sent is checked and the rest step
 * back.
 */
export function MonoChoices({ prompt, options, chosen }: {
  prompt: string; options: string[]; chosen?: string;
}) {
  const styles = useStyles();
  const colors = useColors();
  const t = useT();
  const choice = use(MonoChoose);
  const scope = choice?.scope;
  const key = choiceKey(scope ?? "", prompt);
  const attempt = useChoiceAttempt(key);
  const receipt = choice?.receipts.find((entry) => entry.prompt === prompt);
  useEffect(() => {
    if (chosen != null && scope) resolveChoices(scope, prompt);
  }, [chosen, scope, prompt, receipt]);
  const answered = chosen != null || attempt?.state === "confirmed";
  const uncertain = receipt?.state === "unconfirmed" || attempt?.state === "unconfirmed";
  const checking = receipt?.state === "checking";
  const busy = checking || attempt?.state === "sending";
  const disabled = answered || busy || uncertain || !choice?.ready;
  const status = answered ? null
    : uncertain ? t("sessions.monoCards.unconfirmed")
    : checking ? t("sessions.monoCards.checking")
    : busy ? t("sessions.monoCards.sending")
    : attempt?.state === "failed" ? t("sessions.monoCards.failed", { reason: attempt.error })
    : !choice?.ready ? t("sessions.monoCards.stale")
    : null;
  return (
    <View style={styles.list}>
      {options.map((option, index) => {
        const checked = chosen != null
          ? option.trim() === chosen.trim()
          : attempt?.state === "confirmed" && index === attempt.index;
        return (
          <Pressable
            key={index}
            accessibilityRole="button"
            accessibilityLabel={option}
            accessibilityState={{ checked, disabled, busy: !answered && busy }}
            disabled={disabled}
            onPress={() => {
              if (disabled || !choice) return;
              void submitChoice(key, index, () => {
                void Haptics.selectionAsync();
                return choice.send(option, prompt);
              });
            }}
            style={({ pressed }) => [
              styles.choice,
              checked && styles.checked,
              answered && !checked && styles.dimmed,
              pressed && styles.pressed,
            ]}
          >
            {checked ? (
              <View style={styles.tick}>
                <Icon name="check" size={11} color="#062e22" />
              </View>
            ) : (
              <View style={[styles.ring, { borderColor: withAlpha(colors.content, 0.35) }]} />
            )}
            <Text style={styles.label}>{option}</Text>
          </Pressable>
        );
      })}
      {status ? (
        <Text accessibilityLiveRegion="polite" style={styles.label}>{status}</Text>
      ) : null}
    </View>
  );
}

/** ArtifactCard: the document's mark and title; a tap opens the reader. */
export function DocumentCard({ document }: { document: DocumentItem }) {
  const styles = useStyles();
  const colors = useColors();
  const visual = document.kind === "html" || document.kind === "visual";
  const t = useT();
  return (
    <View style={styles.list}>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={
          visual
            ? t("sessions.monoCards.openVisualLabel", { title: document.title })
            : t("sessions.monoCards.openDocumentLabel", { title: document.title })
        }
        onPress={() => openDocument(document.documentId, document.title)}
        style={({ pressed }) => [styles.document, pressed && styles.pressed]}
      >
        <Icon
          name={visual ? "metrics" : "note"}
          size={16}
          color={withAlpha(colors.content, 0.55)}
        />
        <Text style={styles.title} numberOfLines={1}>
          {document.title}
        </Text>
      </Pressable>
    </View>
  );
}

const useStyles = themedStyles((colors) => ({
  list: {
    alignItems: "flex-start",
    gap: 6,
    paddingHorizontal: 20,
    paddingTop: 4,
    paddingBottom: 8,
  },
  choice: {
    minHeight: 48,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    maxWidth: "80%",
    borderRadius: 12,
    borderWidth: 1,
    borderColor: withAlpha(colors.content, 0.1),
    paddingVertical: 6,
    paddingLeft: 10,
    paddingRight: 12,
  },
  checked: {
    borderColor: withAlpha(colors.content, 0.2),
  },
  dimmed: {
    opacity: 0.45,
  },
  pressed: {
    backgroundColor: withAlpha(colors.content, 0.05),
  },
  ring: {
    width: 16,
    height: 16,
    borderRadius: 8,
    borderWidth: 1.5,
  },
  tick: {
    width: 16,
    height: 16,
    borderRadius: 8,
    backgroundColor: "#34d399",
    alignItems: "center",
    justifyContent: "center",
  },
  label: {
    flexShrink: 1,
    color: colors.content,
    fontSize: 14,
    lineHeight: 20,
  },
  document: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    maxWidth: "100%",
    minHeight: 38,
    borderRadius: 12,
    borderWidth: 1,
    borderColor: colors.stroke,
    backgroundColor: withAlpha(colors.content, 0.03),
    paddingLeft: 12,
    paddingRight: 14,
    paddingVertical: 8,
  },
  title: {
    flexShrink: 1,
    color: colors.content,
    fontSize: 14,
    lineHeight: 20,
  },
}));
