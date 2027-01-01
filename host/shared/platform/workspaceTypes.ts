export type FsEntry = {
  name: string;
  path: string;
  isDir: boolean;
  ignored: boolean;
};

export type ProjectFile = {
  name: string;
  path: string;
  relative: string;
  isDir?: boolean;
};

export type GitChangedFile = {
  path: string;
  relative: string;
  status: "modified" | "added" | "deleted" | "untracked" | string;
  additions: number;
  deletions: number;
  staged: boolean;
  unstaged: boolean;
};

export type GitDiffIndex = {
  branch: string | null;
  head: string | null;
  files: GitChangedFile[];
  additions: number;
  deletions: number;
  remote: string | null;
  upstream: string | null;
  defaultBranch: string | null;
  ahead: number;
  behind: number;
  aheadOfDefault: number;
  headPushed: boolean;
};

export type GitFileDiff = {
  path: string;
  relative: string;
  status: string;
  original: string;
  current: string;
  binary: boolean;
  tooLarge: boolean;
};

export type GitFileDiffBatchRequest = {
  relative: string;
  staged?: boolean;
  untracked?: boolean;
};

export type GitFileDiffBatchItem =
  { ok: true; diff: GitFileDiff } | { ok: false; error: string };

export type GitFileDiffsBatchResult = {
  items: GitFileDiffBatchItem[];
  nextOffset: number | null;
};

export type GitDiffVersionEntry = {
  relative: string;
  staged: boolean;
  unstaged: boolean;
};

export type GitDiskVersion = {
  len: number;
  modifiedNs: string | null;
  createdNs: string | null;
  dev?: number;
  ino?: number;
  ctime?: number;
  ctimeNsec?: number;
};

export type GitFileDiffVersion = {
  index: string;
  head: string | null;
  disk: GitDiskVersion | null;
};

export type GitPr = {
  number: number;
  title: string;
  url: string;
  state: string;
};

export type FileMtime = {
  path: string;
  mtimeMs: number | null;
};
