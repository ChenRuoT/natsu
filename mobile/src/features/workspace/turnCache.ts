import Storage from "expo-sqlite/kv-store";
import type { Turn } from "./types";

export const TAIL = 3;
export const MAX_CONVERSATIONS = 12;
const MAX_CHARS = 256 * 1024;

function ids(raw: string | null): string[] {
  if (!raw) return [];
  try {
    const list: unknown = JSON.parse(raw);
    return Array.isArray(list) ? list.filter((id) => typeof id === "string") : [];
  } catch {
    return [];
  }
}

/** One writer per computer. The index and its pages must move together even
 * when switching conversations or leaving the app in the middle of a save. */
class TurnCache {
  private readonly index: string;
  private pending = Promise.resolve();
  private closed = false;

  constructor(fingerprint: string) {
    this.index = `natsu.mobile.${fingerprint}.turns`;
  }

  private key(id: string) {
    return `${this.index}.${id}`;
  }

  async read(id: string): Promise<Turn[] | null> {
    try {
      await this.pending;
      if (this.closed) return null;
      const raw = await Storage.getItem(this.key(id));
      if (this.closed || !raw || raw.length > MAX_CHARS) return null;
      const turns: Turn[] = JSON.parse(raw);
      if (!Array.isArray(turns) || !turns.length || turns.length > TAIL) return null;
      for (const turn of turns) {
        if (typeof turn?.id !== "string" || turn.id.startsWith("pending:") || !Array.isArray(turn.items))
          return null;
        for (const item of turn.items) {
          if (typeof item?.id !== "string" || typeof item.type !== "string") return null;
          switch (item.type) {
            case "text":
            case "notice":
            case "user":
              if (typeof item.text !== "string") return null;
              break;
            case "header": if (!Array.isArray(item.entries)) return null; break;
            case "work": if (!Array.isArray(item.phases)) return null; break;
            case "sessions": if (!Array.isArray(item.sessions)) return null; break;
            case "choices": if (!Array.isArray(item.options)) return null; break;
            case "document": if (typeof item.title !== "string") return null; break;
            default: return null;
          }
        }
      }
      return turns;
    } catch {
      return null;
    }
  }

  // An empty snapshot invalidates the old page. Never store an optimistic
  // echo, or truncate a single turn (a patch could then target the wrong text).
  save(id: string, turns: Turn[]) {
    if (this.closed) return;
    const page = turns.filter((turn) => !turn.id.startsWith("pending:")).slice(-TAIL);
    if (turns.length && !page.length) return;
    this.pending = this.pending.then(async () => {
      if (this.closed) return;
      let encoded = page.length ? JSON.stringify(page) : null;
      while (encoded && encoded.length > MAX_CHARS) {
        page.shift();
        encoded = page.length ? JSON.stringify(page) : null;
      }
      const previous = ids(await Storage.getItem(this.index)).filter((other) => other !== id);
      if (encoded) previous.unshift(id);
      const key = this.key(id);
      await Promise.all([
        encoded ? Storage.setItem(key, encoded) : Storage.removeItem(key),
        Storage.setItem(this.index, JSON.stringify(previous.slice(0, MAX_CONVERSATIONS))),
        ...previous.slice(MAX_CONVERSATIONS).map((old) => Storage.removeItem(this.key(old))),
      ]);
    }).catch(() => {}); // Offline previews are optional.
    return this.pending;
  }

  async forget() {
    this.closed = true;
    await this.pending;
    // Include orphaned pages left by older, interrupted index writes.
    const keys = await Storage.getAllKeys();
    await Promise.all(keys.filter((k) => k === this.index || k.startsWith(this.index + "."))
      .map((k) => Storage.removeItem(k)));
  }
}

const caches = new Map<string, TurnCache>();
export function turnCache(fingerprint: string) {
  let cache = caches.get(fingerprint);
  if (!cache) {
    cache = new TurnCache(fingerprint);
    caches.set(fingerprint, cache);
  }
  return cache;
}

export async function forgetCachedTurns(fingerprint: string) {
  const cache = turnCache(fingerprint);
  try {
    await cache.forget();
  } finally {
    if (caches.get(fingerprint) === cache) caches.delete(fingerprint);
  }
}
