import { invoke } from "@tauri-apps/api/core";
import {
  loadArchivedProjects,
  loadRecents,
  rememberProject,
} from "../../features/projects/model/recents";
import type { BootWorkspace } from "./appLifecycle";

const COMPLETE_KEY = "natsu.firstLaunchCompleted";

export type FirstLaunchProject = {
  path: string;
  natsuSessions: number;
  codexSessions: number;
  claudeSessions: number;
};

export type FirstLaunchImport = {
  imported: number;
  existing: number;
  skipped: number;
};

export function needsFirstLaunch(
  boot: BootWorkspace,
  isMainWindow: boolean,
  isInstalledUpdate: boolean,
) {
  if (!isMainWindow || boot.windowTransfer) return false;
  try {
    if (localStorage.getItem(COMPLETE_KEY) === "1") return false;
  } catch {
    // The wizard still works for this launch when storage is unavailable.
  }
  if (
    isInstalledUpdate ||
    boot.historyCwd ||
    boot.resumed ||
    loadRecents().length ||
    loadArchivedProjects().length
  ) {
    finishFirstLaunch();
    return false;
  }
  return true;
}

export function finishFirstLaunch(paths: readonly string[] = []) {
  for (const path of paths) rememberProject(path);
  try {
    localStorage.setItem(COMPLETE_KEY, "1");
  } catch {
    // The restored workspace can still be used for this launch.
  }
}

export function discoverFirstLaunchProjects() {
  return invoke<FirstLaunchProject[]>("first_launch_discover_projects");
}

export function importFirstLaunchSessions(paths: readonly string[]) {
  return invoke<FirstLaunchImport>("first_launch_import_sessions", { paths });
}
