import { createContext, use, useCallback, useMemo, useState, useSyncExternalStore } from "react";
import { Platform } from "react-native";

import type { Attachment } from "./attachments";

type Draft = {
  text: string;
  attachments: Attachment[];
  reply: string | null;
  sending: boolean;
};
const EMPTY: Draft = { text: "", attachments: [], reply: null, sending: false };
type Entry = { value: Draft; listeners: Set<() => void>; version: number; pending: number };
const MAX_IDLE = 12;
const MAX_IDLE_CHARS = 32 * 1024 * 1024;

/**
 * One store per paired workspace, never serialized. Retain only recent drafts
 * outside mounted composers. Base64 attachments count against the same budget.
 * An operation started in a previous route may finish in this conversation,
 * but deleting or resetting it revokes all outstanding operations.
 */
export class ComposerDrafts {
  private entries = new Map<string, Entry>();

  private entry(id: string): Entry {
    let entry = this.entries.get(id);
    if (!entry) {
      entry = { value: EMPTY, listeners: new Set(), version: 0, pending: 0 };
      this.entries.set(id, entry);
    }
    return entry;
  }

  private trim() {
    let count = 0;
    let chars = 0;
    for (const [id, entry] of [...this.entries].reverse()) {
      if (entry.listeners.size || entry.pending) continue;
      const { text, attachments, reply } = entry.value;
      const cost = text.length + (reply?.length ?? 0) +
        attachments.reduce((total, file) => total + file.data.length + file.name.length, 0);
      if (!cost || count >= MAX_IDLE || chars + cost > MAX_IDLE_CHARS) {
        this.entries.delete(id);
        continue;
      }
      count++;
      chars += cost;
    }
  }

  dispose() {
    for (const entry of this.entries.values()) entry.version++;
    this.entries.clear();
  }

  clear(id: string) {
    const entry = this.entries.get(id);
    if (!entry) return;
    entry.version++;
    entry.value = EMPTY;
    entry.listeners.forEach((listener) => listener());
    this.trim();
  }

  channel(id: string) {
    // Rendering a channel is read-only, including an abandoned React render.
    const read = () => this.entries.get(id)?.value ?? EMPTY;
    return {
      read,
      quote: () => read().reply,
      subscribe: (listener: () => void) => {
        const entry = this.entry(id);
        entry.listeners.add(listener);
        this.entries.delete(id);
        this.entries.set(id, entry);
        return () => {
          entry.listeners.delete(listener);
          this.trim();
        };
      },
      update: (change: Partial<Draft>) => {
        const entry = this.entry(id);
        entry.value = { ...entry.value, ...change };
        this.entries.delete(id);
        this.entries.set(id, entry);
        entry.listeners.forEach((listener) => listener());
        if (!entry.listeners.size) this.trim();
      },
      begin: () => {
        const entry = this.entry(id);
        const version = entry.version;
        entry.pending++;
        return {
          current: () => entry.version === version,
          finish: () => {
            entry.pending--;
            this.trim();
          },
        };
      },
    };
  }
}

export const ComposerDraftContext = createContext<ComposerDrafts | null>(null);

function useChannel(id?: string | null) {
  const workspace = use(ComposerDraftContext);
  const [local] = useState(() => new ComposerDrafts());
  // Without an established destination the draft belongs to this composer.
  const drafts = workspace && id && Platform.OS === "android" ? workspace : local;
  return useMemo(() => drafts.channel(id ?? ""), [drafts, id]);
}

export function useComposerDraft(id?: string) {
  const channel = useChannel(id);
  const draft = useSyncExternalStore(channel.subscribe, channel.read, channel.read);
  return { draft, channel };
}

export function useDraftReply(id: string | null) {
  const channel = useChannel(id);
  // The Mono screen only needs the quote. Typing must not render the screen.
  const reply = useSyncExternalStore(channel.subscribe, channel.quote, channel.quote);
  const setReply = useCallback((value: string | null) => channel.update({ reply: value }), [channel]);
  return [reply, setReply] as const;
}
