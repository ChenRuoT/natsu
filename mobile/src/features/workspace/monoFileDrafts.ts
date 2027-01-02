export type MonoFileDraft = {
  text: string;
  baseHash: string;
  baseText: string;
};

// In-memory only, scoped to the paired computer, Mono, and file.
// Preserves unsaved edits if the editor is forcibly unmounted outside beforeRemove.
const drafts = new Map<string, MonoFileDraft>();

const keyFor = (owner: string, monoId: string, file: string) =>
  `${owner}\0${monoId}\0${file}`;

export const getMonoFileDraft = (
  owner: string,
  monoId: string,
  file: string,
): MonoFileDraft | undefined => drafts.get(keyFor(owner, monoId, file));

export const setMonoFileDraft = (
  owner: string,
  monoId: string,
  file: string,
  draft: MonoFileDraft,
) => {
  drafts.set(keyFor(owner, monoId, file), draft);
};

export const clearMonoFileDraft = (
  owner: string,
  monoId: string,
  file: string,
) => {
  drafts.delete(keyFor(owner, monoId, file));
};
