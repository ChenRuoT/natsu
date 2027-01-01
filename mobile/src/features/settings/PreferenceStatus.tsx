import { useEffect, useState } from "react";
import { Pressable, Text, View } from "react-native";
import { useConnectionState } from "@/features/connection/ConnectionProvider";
import { useT } from "@/i18n/i18n";
import { themedStyles } from "@/ui/theme";

import { usePreferenceWrites, type PreferenceWrite } from "./preferenceWrites";

/** Keep failed saves discoverable after returning from a provider or model. */
export function PreferenceStatus() {
  const { pairing } = useConnectionState();
  const writes = usePreferenceWrites();
  return writes.map(write => {
    const { owner } = write;
    if (owner && (owner.fingerprint !== pairing?.desktop.fingerprint || owner.deviceId !== pairing.desktop.deviceId)) return null;
    return <WriteStatus key={write.key} write={write} />;
  });
}

function WriteStatus({ write }: { write: PreferenceWrite }) {
  const styles = useStyles();
  const t = useT();
  // Do not move the controls under a finger on every fast local write.
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setSlow(true), 400);
    return () => clearTimeout(timer);
  }, []);
  if (!slow && !write.failed) return null;
  const setting = t(write.label);
  return (
    <View style={styles.notice}>
      <Text style={styles.text} accessibilityLiveRegion="polite">
        {write.failed ? t("app.settingsWrites.failed", { setting }) : t("app.settingsWrites.saving", { setting })}
      </Text>
      {write.failed ? (
        <Pressable accessibilityRole="button" accessibilityLabel={t("app.settingsWrites.retryLabel", { setting })}
          style={({ pressed }) => [styles.retry, pressed && styles.pressed]} onPress={write.retry}>
          <Text style={styles.label}>{t("app.settingsWrites.retry")}</Text>
        </Pressable>
      ) : null}
    </View>
  );
}

const useStyles = themedStyles(colors => ({
  notice: { backgroundColor: colors.surface, padding: 12, borderRadius: 12, marginBottom: 10 },
  text: { fontSize: 15, color: colors.content },
  retry: { minHeight: 48, justifyContent: "center" },
  label: { fontSize: 16, color: colors.content, fontWeight: "600" },
  pressed: { opacity: 0.65 },
}));
