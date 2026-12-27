import { stat } from "node:fs/promises";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { homeDir } from "./homeDir";

/**
 * agy's own record of a conversation, or null when there is none to read. The
 * file belongs to agy, so it is only ever opened for reading.
 */
export async function readAntigravityConversation<T>(
  conversationId: string,
  read: (generation: Uint8Array) => T,
  home?: string,
): Promise<{ steps: number[]; generations: T[] } | null> {
  if (!/^[A-Za-z0-9_-]+$/.test(conversationId)) return null;
  const path = join(
    home ?? (await homeDir()),
    ".gemini",
    "antigravity-cli",
    "conversations",
    `${conversationId}.db`,
  );
  let db: DatabaseSync | undefined;
  try {
    if (!(await stat(path)).isFile()) return null;
    db = new DatabaseSync(path, { readOnly: true });
    const steps = db
      .prepare("SELECT step_type FROM steps ORDER BY idx")
      .all()
      .map((row) => Number(row.step_type));
    const generations: T[] = [];
    // A generation can hold a whole prompt, so keep only one in memory.
    for (const row of db
      .prepare("SELECT data FROM gen_metadata ORDER BY idx")
      .iterate()) {
      if (row.data instanceof Uint8Array) generations.push(read(row.data));
    }
    return { steps, generations };
  } catch {
    return null;
  } finally {
    db?.close();
  }
}
