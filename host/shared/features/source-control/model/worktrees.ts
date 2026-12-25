export function namedWorktreeBranch(fragment: string): string | null {
  const clean = fragment
    .trim()
    .replace(/^(?:natsu|mc|monocode)\/+/, "")
    .replace(/^\/+|\/+$/g, "");
  return clean ? `natsu/${clean}` : null;
}
