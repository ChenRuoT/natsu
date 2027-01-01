import type { TurnItem } from "./types";

export type ProjectRead = { id: string; confirm: () => void };

/** GPUI gives a settled reply its own identity. On a direct Host the text
 * block itself has that identity. Neither row position nor preview is proof. */
export function isReply(item: TurnItem, id: string) {
  return item.type === "text" && !item.streaming && !!item.text.trim() &&
    (item.replyId ?? item.id) === id;
}

/** Both rectangles are measured in the same native window. Check the end of
 * the answer above the composer, even if the list just moved during layout. */
export function replyInViewport(
  viewport: { y: number; height: number }, reply: { y: number; height: number }, top: number, bottom: number,
) {
  const end = reply.y + reply.height;
  return reply.height > 0 && viewport.height > top + bottom &&
    end > viewport.y + top && end <= viewport.y + viewport.height - bottom + 1;
}
