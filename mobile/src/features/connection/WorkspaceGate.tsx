import type { ReactNode } from "react";
import { View } from "react-native";
import { useT } from "@/i18n/i18n";
import { LoadingIndicator } from "@/ui/StatusAnnouncement";
import { useColors } from "@/ui/theme";
import { useConnectionState } from "./ConnectionProvider";
import { ConnectScreen } from "./ConnectScreen";
import { WorkspacePicker } from "./WorkspacePicker";
export function WorkspaceGate({ children }: { children: ReactNode }) {
  const colors = useColors();
  const t = useT();
  const connection = useConnectionState();
  if (connection.restoring)
    return (
      <View
        style={{
          flex: 1,
          backgroundColor: colors.background,
          justifyContent: "center",
        }}
      >
        <LoadingIndicator
          color={colors.content}
          label={t("common.loadingWorkspace")}
        />
      </View>
    );
  if (!connection.pairing || connection.adding) return <ConnectScreen />;
  if (connection.selection === null) return <WorkspacePicker />;
  return children;
}
