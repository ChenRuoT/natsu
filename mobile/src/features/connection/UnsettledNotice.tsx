import { Pressable, Text } from "react-native";

import { useT, type MessageKey } from "@/i18n/i18n";
import { useAnnounceStatus } from "@/ui/StatusAnnouncement";
import { themedStyles } from "@/ui/theme";

import { useConnectionState } from "./ConnectionProvider";
import { dismissUnsettled, receiptScope, useUnsettled, type Unsettled } from "./receipts";

const TEXT: Record<Unsettled["state"], MessageKey> = {
  checking: "workspace.receipts.checking",
  notReceived: "workspace.receipts.notReceived",
  unconfirmed: "workspace.receipts.unconfirmed",
};

/**
 * Over the composer, commands of a conversation (or, for a new session, a
 * project) whose reply was lost, until the computer says what became of them.
 * One that ended badly after its screen was left stays until tapped.
 */
export function UnsettledNotice({ item }: { item: string }) {
  const styles = useStyles();
  const t = useT();
  const fingerprint = useConnectionState().pairing?.desktop.fingerprint ?? "";
  // Prompt-specific uncertainty is already shown on the card. Dismissing
  // a generic notice must not unlock that card on the next app start.
  const entries = useUnsettled(receiptScope(fingerprint, item))
    .filter((entry) => !entry.prompt || entry.state !== "unconfirmed");
  const announcement = entries
    .map((entry) => t(TEXT[entry.state], { name: entry.computer }))
    .join(". ");
  useAnnounceStatus(announcement || null, { hasLiveRegion: true });
  return entries.map((entry) => (
    <Pressable
      key={entry.id}
      accessibilityRole={entry.state === "checking" ? "text" : "button"}
      accessibilityState={{ disabled: entry.state === "checking" }}
      accessibilityLiveRegion="polite"
      accessibilityHint={entry.state === "checking" ? undefined : t("workspace.receipts.dismissHint")}
      disabled={entry.state === "checking"}
      onPress={() => dismissUnsettled(entry.id)}
      style={styles.row}
    >
      <Text style={styles.text}>{t(TEXT[entry.state], { name: entry.computer })}</Text>
    </Pressable>
  ));
}

const useStyles = themedStyles((colors) => ({
  row: {
    marginHorizontal: 28,
    marginBottom: 8,
  },
  text: {
    color: colors.muted,
    fontSize: 12,
    lineHeight: 16,
    textAlign: "center",
  },
}));
