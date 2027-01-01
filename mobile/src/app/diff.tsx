import { useLocalSearchParams } from "expo-router";

import { DiffScreen } from "@/features/changes/DiffScreen";
import { shownDiff } from "@/features/changes/shownDiffs";
import { projectForRoute } from "@/features/workspace/routing";
import { useWorkspaceProjects } from "@/features/workspace/WorkspaceProvider";

// A changed file's diff, presented as a native modal (see the root layout).
export default function DiffRoute() {
  const { id, projectId, path, worktreePath, staged } = useLocalSearchParams<{
    id?: string;
    projectId?: string;
    path?: string;
    worktreePath?: string;
    staged?: string;
  }>();
  const { projects } = useWorkspaceProjects();
  const project = projectId ? projectForRoute(projects, projectId) : undefined;
  return (
    <DiffScreen
      file={id ? shownDiff(id) : undefined}
      projectId={project?.id ?? projectId}
      path={path || undefined}
      worktreePath={worktreePath || undefined}
      staged={staged === "1" ? true : staged === "0" ? false : undefined}
    />
  );
}
