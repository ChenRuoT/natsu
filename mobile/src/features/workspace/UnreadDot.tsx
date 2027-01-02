import { Platform, View } from "react-native";

import { useConnectionState } from "@/features/connection/ConnectionProvider";
import { themedStyles } from "@/ui/theme";

import { useUnreadMonos } from "./monoSeen";
import { projectUnread } from "./drawerRows";
import { useWorkspaceMonos, useWorkspaceProjects } from "./WorkspaceProvider";

/** The drawer's dot is independent of requests waiting for a decision. */
export function useAnyUnread() {
  const { monos } = useWorkspaceMonos();
  const { projects } = useWorkspaceProjects();
  const desktop = useConnectionState().pairing?.desktop.fingerprint;
  return useUnreadMonos(desktop, monos).size > 0 ||
    (Platform.OS === "android" && projects.some(project => !!projectUnread(project)));
}

/** The unread dot on the drawer's menu button, at its top right. */
export function UnreadDot() {
  const styles = useStyles();
  return <View pointerEvents="none" style={styles.dot} />;
}

const useStyles = themedStyles((colors) => ({
  dot: {
    position: "absolute",
    top: 2,
    right: 2,
    width: 10,
    height: 10,
    borderRadius: 5,
    borderWidth: 2,
    borderColor: colors.background,
    backgroundColor: colors.accent,
  },
}));
