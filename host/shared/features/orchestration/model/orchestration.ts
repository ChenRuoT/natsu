const ASSIGNMENT_BLOCK =
  /(?:\r?\n[ \t]*)*<natsu_assignment\b[^>]*>[\s\S]*?<\/natsu_assignment>/gi;

/** Task text a person should see: the assignment envelope stays in the send. */
export function visibleUserPrompt(text: string): string {
  return text.replace(ASSIGNMENT_BLOCK, "").trimEnd();
}
