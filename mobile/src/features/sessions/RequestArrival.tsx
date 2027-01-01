import { useEffect, useState } from "react";
import { Text } from "react-native";

import { useConnectionActions } from "@/features/connection/ConnectionProvider";
import type { useConversation } from "@/features/workspace/WorkspaceProvider";
import { useT } from "@/i18n/i18n";
import { themedStyles } from "@/ui/theme";

/** Check only the first authoritative frame after opening a pending item.
 * The drawer has no approval instance or question ID and supplies no action. */
export function RequestArrival({ expected, conversation }: {
  expected: string;
  conversation: ReturnType<typeof useConversation>;
}) {
  const { refresh } = useConnectionActions();
  const [status, setStatus] = useState<"checking" | "resolved" | "done">("checking");
  const styles = useStyles();
  const t = useT();
  const current = conversation.sync === "current" && !conversation.error;
  const present = expected === "approval" ? conversation.approvals.length > 0
    : expected === "question" ? !!conversation.question
    : !!(conversation.approvals.length || conversation.question);
  if (status === "checking" && current) setStatus(present ? "done" : "resolved");
  useEffect(() => {
    if (status !== "resolved") return;
    void refresh();
    const timer = setTimeout(() => setStatus("done"), 6000);
    return () => clearTimeout(timer);
  }, [status, refresh]);
  if (status !== "resolved" || !current || present) return null;
  return (
    <Text style={styles.text} accessibilityLiveRegion="polite">
      {t("sessions.pending.resolved")}
    </Text>
  );
}

const useStyles = themedStyles((colors) => ({
  text: { marginHorizontal: 20, marginBottom: 8, fontSize: 15, color: colors.content },
}));
