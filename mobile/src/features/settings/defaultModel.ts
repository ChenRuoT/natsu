import Storage from "expo-sqlite/kv-store";
import { useSyncExternalStore } from "react";

import {
  useConnectionActions,
  useConnectionState,
} from "@/features/connection/ConnectionProvider";
import type { ModelPick, RuntimeMode } from "@/features/models/types";
import type { Harness } from "@/features/workspace/types";
import { persistPreference } from "./preferenceWrites";
import { modelKey } from "./modelStorage";

/** A model picked in Providers, with the name it is shown by. */
export type SavedModel = { pick: ModelPick; name: string };

/**
 * New sessions' model on this phone, after the desktop's providers settings:
 * the provider they start with, and each provider's model, remembered as it is
 * picked so switching back finds it. No provider leaves it to the desktop.
 */
export type DefaultModels = {
  harness: Harness | null;
  models: Partial<Record<Harness, SavedModel>>;
  /** The permission mode they start with; null leaves it to the desktop. */
  runtimeMode: RuntimeMode | null;
};

const EMPTY: DefaultModels = { harness: null, models: {}, runtimeMode: null };

const cache = new Map<string, DefaultModels>();
const listeners = new Set<() => void>();
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};

function load(key: string): DefaultModels {
  const cached = cache.get(key);
  if (cached) return cached;
  let loaded = EMPTY;
  try {
    const raw = Storage.getItemSync(key);
    if (raw) loaded = { ...EMPTY, ...JSON.parse(raw) };
  } catch {
    // Unreadable: as if never set.
  }
  cache.set(key, loaded);
  return loaded;
}

/** The paired desktop's defaults, and setters that save them. */
export function useDefaultModels() {
  const { pairing } = useConnectionState();
  const { isCurrent } = useConnectionActions();
  const owner = pairing?.desktop.fingerprint;
  const device = pairing?.desktop.deviceId;
  const key = owner && device ? modelKey(owner, device) : null;
  const defaults = useSyncExternalStore(subscribe, () => key ? load(key) : EMPTY);
  const save = (update: (current: DefaultModels) => DefaultModels) => {
    if (!key || !owner || !device || !pairing || !isCurrent(pairing)) return;
    // Two events in one render can change different parts of the same record.
    const next = update(load(key));
    cache.set(key, next);
    persistPreference(key, JSON.stringify(next), {
      label: "app.settingsWrites.defaults", owner: { fingerprint: owner, deviceId: device },
    });
    listeners.forEach(listener => listener());
  };
  return {
    defaults,
    /** Starts new sessions on `harness`, with `model` if given or its last. */
    setProvider: (harness: Harness | null, model?: SavedModel) =>
      save(current => ({
        ...current,
        harness,
        models: model
          ? { ...current.models, [model.pick.harness]: model }
          : current.models,
      })),
    /** Remembers `model` for its provider, and starts new sessions on it. */
    setModel: (model: SavedModel) =>
      save(current => ({
        ...current,
        harness: model.pick.harness,
        models: { ...current.models, [model.pick.harness]: model },
      })),
    /** Starts new sessions with `runtimeMode`, or the desktop's with null. */
    setRuntimeMode: (runtimeMode: RuntimeMode | null) =>
      save(current => ({ ...current, runtimeMode })),
  };
}

/** The model new sessions start with on this phone, or null for the desktop's. */
export function useDefaultModel(): SavedModel | null {
  const { defaults } = useDefaultModels();
  return defaults.harness ? (defaults.models[defaults.harness] ?? null) : null;
}

/** The permission mode new sessions start with on this phone, or null for the desktop's. */
export function useDefaultRuntimeMode(): RuntimeMode | null {
  return useDefaultModels().defaults.runtimeMode;
}
