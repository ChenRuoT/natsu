export type GithubTaskKind = "issue" | "pr";
export type InboxKind = GithubTaskKind | "linear" | "jira";

export type GithubLabel = {
  name: string;
  color: string;
};

export type InboxProvider =
  "github" | "linear" | "jira" | "gitlab" | "azuredevops";

/** Compact chip shown above the composer when starting from Inbox. */
export type InboxComposerCard = {
  provider: InboxProvider;
  kind: InboxKind;
  identifier: string;
  title: string;
  url: string;
  source: string;
  labels: GithubLabel[];
  prompt: string;
};
