import { useLocalSearchParams } from "expo-router";
import { View } from "react-native";

import { SettingsPage } from "@/features/settings/SettingsUI";
import { MonoDocumentRows } from "@/features/workspace/MonoDocuments";
import { useMonoProfile } from "@/features/workspace/monoProfile";
import { useT } from "@/i18n/i18n";
import { LoadingIndicator, StatusMessage } from "@/ui/StatusAnnouncement";
import { radii, themedStyles, useColors } from "@/ui/theme";

// Every document a Mono wrote, newest first, from "See all" under the few its
// profile shows. Each opens beside it, inside the profile's sheet.
export default function MonoDocumentsScreen() {
  const { monoId } = useLocalSearchParams<{ monoId: string }>();
  const { profile, error, refreshing, refresh } = useMonoProfile(monoId);
  const styles = useStyles();
  const colors = useColors();
  const t = useT();
  return (
    <SettingsPage onRefresh={refresh} refreshing={refreshing}>
      {profile ? (
        <View style={styles.card}>
          <MonoDocumentRows monoId={monoId} documents={profile.documents} />
        </View>
      ) : error ? (
        <StatusMessage style={styles.note}>{error}</StatusMessage>
      ) : (
        <LoadingIndicator
          color={colors.muted}
          style={styles.loading}
          label={t("common.loadingDocuments")}
        />
      )}
    </SettingsPage>
  );
}

const useStyles = themedStyles((colors) => ({
  card: {
    backgroundColor: colors.surface,
    borderRadius: radii.card,
    borderCurve: "continuous",
    paddingHorizontal: 10,
    paddingVertical: 6,
  },
  note: {
    color: colors.muted,
    fontSize: 14,
    lineHeight: 20,
    marginHorizontal: 16,
  },
  loading: {
    marginTop: 32,
  },
}));
