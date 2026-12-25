/** One request waiting for a decision, with all a phone needs to make it. */
export type ApprovalPrompt = {
  /** Names this request of this turn as shown; a changed or later one differs. */
  instance: string;
  title: string;
  /** The full command, or the files and changes. */
  detail: string;
  /** False when `detail` was cut or missing: the phone then offers Deny only. */
  complete: boolean;
  /** False when the provider cannot allow just this request. */
  allowOnce: boolean;
};
