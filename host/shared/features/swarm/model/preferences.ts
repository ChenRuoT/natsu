import {
  HARNESSES,
  type HarnessId,
} from "../../sessions/model/session";
import {
  mergeModelSettings,
  modelsFor,
} from "../../sessions/model/models";
import type { OrchestrationChoice } from "../../orchestration/model/orchestrationPlan";

export const SWARM_WORK_KINDS = ["decide", "investigate", "execute"] as const;
export type SwarmWorkKind = (typeof SWARM_WORK_KINDS)[number];

export const SWARM_SPECIALTY_KINDS = ["frontend", "backend", "text"] as const;
export type SwarmSpecialtyKind = (typeof SWARM_SPECIALTY_KINDS)[number];

export const SWARM_PREFERENCE_KINDS = [
  ...SWARM_WORK_KINDS,
  ...SWARM_SPECIALTY_KINDS,
] as const;
export type SwarmPreferenceKind = (typeof SWARM_PREFERENCE_KINDS)[number];

/** Preferred harness, model and optional model settings for one kind of Swarm work. */
export type SwarmModelPreference = {
  harness: HarnessId;
  model: string;
  modelSettings?: Record<string, string>;
};

/** Stored user preferences for Swarm member model selection. */
export type SwarmModelPreferences = {
  version: 1;
  kinds: Partial<Record<SwarmWorkKind, SwarmModelPreference>>;
  specialties?: Partial<Record<SwarmSpecialtyKind, SwarmModelPreference>>;
};

/** Preferences resolved against the catalog when planning a Swarm. */
export type SwarmPreferenceSnapshot = {
  kinds: Partial<
    Record<SwarmWorkKind, SwarmModelPreference & { name: string }>
  >;
  specialties?: Partial<
    Record<SwarmSpecialtyKind, SwarmModelPreference & { name: string }>
  >;
  unavailable?: Partial<
    Record<SwarmPreferenceKind, { harness: HarnessId; model: string }>
  >;
};

export type ResolvedSwarmModelPreference =
  | { status: "unset" }
  | { status: "checking"; pref: SwarmModelPreference }
  | { status: "unavailable"; pref: SwarmModelPreference }
  | {
      status: "available";
      choice: OrchestrationChoice;
      modelSettings?: Record<string, string>;
    };

export const SWARM_MODEL_PREFERENCES_KEY = "natsu.swarm.modelPreferences";
const CHANGE_EVENT = "natsu:swarm-model-preferences-change";
const VALID_HARNESSES = new Set<string>(HARNESSES);

const EMPTY_PREFERENCES: SwarmModelPreferences = Object.freeze({
  version: 1,
  kinds: Object.freeze({}),
});

let cachedRaw: string | null | undefined;
let cachedPreferences: SwarmModelPreferences = EMPTY_PREFERENCES;

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

function parseModelSettings(
  value: unknown,
): Record<string, string> | undefined {
  if (!isRecord(value)) return undefined;
  const entries = Object.entries(value);
  if (entries.length === 0 || entries.length > 32) return undefined;
  const result: Record<string, string> = {};
  for (const [rawKey, rawVal] of entries) {
    const key = rawKey.trim();
    if (!key || key.length > 128) return undefined;
    if (typeof rawVal !== "string") return undefined;
    const val = rawVal.trim();
    if (!val || val.length > 256) return undefined;
    result[key] = val;
  }
  return Object.keys(result).length > 0 ? result : undefined;
}

function parsePreferenceEntry(value: unknown): SwarmModelPreference | undefined {
  if (!isRecord(value)) return undefined;
  if (typeof value.harness !== "string" || !VALID_HARNESSES.has(value.harness)) {
    return undefined;
  }
  if (typeof value.model !== "string") return undefined;
  const model = value.model.trim();
  if (!model || model.length > 256) return undefined;
  const modelSettings = parseModelSettings(value.modelSettings);
  return {
    harness: value.harness as HarnessId,
    model,
    ...(modelSettings ? { modelSettings } : {}),
  };
}

/** Leniently parse stored Swarm model preferences; bad entries are dropped individually. */
export function parseSwarmModelPreferences(raw: unknown): SwarmModelPreferences {
  if (!isRecord(raw) || raw.version !== 1 || !isRecord(raw.kinds)) {
    return EMPTY_PREFERENCES;
  }
  const kinds: Partial<Record<SwarmWorkKind, SwarmModelPreference>> = {};
  let kindCount = 0;
  for (const kind of SWARM_WORK_KINDS) {
    const entry = parsePreferenceEntry(raw.kinds[kind]);
    if (entry) {
      kinds[kind] = entry;
      kindCount += 1;
    }
  }
  const specialties: Partial<Record<SwarmSpecialtyKind, SwarmModelPreference>> = {};
  let specialtyCount = 0;
  if (isRecord(raw.specialties)) {
    for (const specialty of SWARM_SPECIALTY_KINDS) {
      const entry = parsePreferenceEntry(raw.specialties[specialty]);
      if (entry) {
        specialties[specialty] = entry;
        specialtyCount += 1;
      }
    }
  }
  if (kindCount === 0 && specialtyCount === 0) return EMPTY_PREFERENCES;
  return {
    version: 1,
    kinds,
    ...(specialtyCount > 0 ? { specialties } : {}),
  };
}

function readRawPreferences(): string | null {
  try {
    if (typeof localStorage === "undefined") return null;
    return localStorage.getItem(SWARM_MODEL_PREFERENCES_KEY);
  } catch {
    return null;
  }
}

/** Load persisted Swarm model preferences; returns a stable snapshot for useSyncExternalStore. */
export function loadSwarmModelPreferences(): SwarmModelPreferences {
  const raw = readRawPreferences();
  if (raw === cachedRaw) return cachedPreferences;
  cachedRaw = raw;
  if (!raw) {
    cachedPreferences = EMPTY_PREFERENCES;
    return cachedPreferences;
  }
  try {
    cachedPreferences = parseSwarmModelPreferences(JSON.parse(raw));
  } catch {
    cachedPreferences = EMPTY_PREFERENCES;
  }
  return cachedPreferences;
}

function emitPreferencesChanged() {
  cachedRaw = undefined;
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(CHANGE_EVENT));
  }
}

/** Persist the full preferences object; clears storage when all entries are unset. */
export function saveSwarmModelPreferences(next: SwarmModelPreferences): void {
  const sanitized = parseSwarmModelPreferences(next);
  const hasAny =
    SWARM_WORK_KINDS.some((kind) => sanitized.kinds[kind] != null) ||
    SWARM_SPECIALTY_KINDS.some(
      (specialty) => sanitized.specialties?.[specialty] != null,
    );
  try {
    if (typeof localStorage !== "undefined") {
      if (hasAny) {
        const serialized = JSON.stringify(sanitized);
        localStorage.setItem(SWARM_MODEL_PREFERENCES_KEY, serialized);
        cachedRaw = serialized;
        cachedPreferences = sanitized;
      } else {
        localStorage.removeItem(SWARM_MODEL_PREFERENCES_KEY);
        cachedRaw = null;
        cachedPreferences = EMPTY_PREFERENCES;
      }
    } else {
      cachedRaw = undefined;
      cachedPreferences = sanitized;
    }
  } catch {
    cachedRaw = undefined;
    cachedPreferences = sanitized;
  }
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(CHANGE_EVENT));
  }
}

/** Update or clear a single role's preferred model. */
export function setSwarmModelPreference(
  kind: SwarmWorkKind,
  pref: SwarmModelPreference | null,
): void {
  const current = loadSwarmModelPreferences();
  const nextKinds: Partial<Record<SwarmWorkKind, SwarmModelPreference>> = {
    ...current.kinds,
  };
  if (pref == null) {
    delete nextKinds[kind];
  } else {
    const parsed = parsePreferenceEntry(pref);
    if (parsed) {
      nextKinds[kind] = parsed;
    } else {
      delete nextKinds[kind];
    }
  }
  saveSwarmModelPreferences({
    version: 1,
    kinds: nextKinds,
    ...(current.specialties ? { specialties: current.specialties } : {}),
  });
}

/** Update or clear a single specialty's preferred model override. */
export function setSwarmSpecialtyPreference(
  specialty: SwarmSpecialtyKind,
  pref: SwarmModelPreference | null,
): void {
  const current = loadSwarmModelPreferences();
  const nextSpecialties: Partial<
    Record<SwarmSpecialtyKind, SwarmModelPreference>
  > = {
    ...current.specialties,
  };
  if (pref == null) {
    delete nextSpecialties[specialty];
  } else {
    const parsed = parsePreferenceEntry(pref);
    if (parsed) {
      nextSpecialties[specialty] = parsed;
    } else {
      delete nextSpecialties[specialty];
    }
  }
  saveSwarmModelPreferences({
    version: 1,
    kinds: current.kinds,
    ...(Object.keys(nextSpecialties).length > 0
      ? { specialties: nextSpecialties }
      : {}),
  });
}

/** Subscribe to Swarm model preference changes in this window or other windows. */
export function subscribeSwarmModelPreferences(
  onStoreChange: () => void,
): () => void {
  if (typeof window === "undefined") return () => {};
  const onStorage = (event: StorageEvent) => {
    if (event.key !== SWARM_MODEL_PREFERENCES_KEY && event.key !== null) return;
    cachedRaw = undefined;
    onStoreChange();
  };
  const onLocal = () => {
    onStoreChange();
  };
  window.addEventListener("storage", onStorage);
  window.addEventListener(CHANGE_EVENT, onLocal);
  return () => {
    window.removeEventListener("storage", onStorage);
    window.removeEventListener(CHANGE_EVENT, onLocal);
  };
}

function normalizeSettingsForChoice(
  choice: OrchestrationChoice,
  saved: Record<string, string> | undefined,
): Record<string, string> | undefined {
  if (!saved || Object.keys(saved).length === 0) return undefined;
  const catalogModel = modelsFor(choice.harness).find(
    (entry) => entry.id === choice.model,
  );
  if (!catalogModel?.settings?.length) return { ...saved };
  const merged = mergeModelSettings(catalogModel, saved);
  return Object.keys(merged).length > 0 ? merged : undefined;
}

/** Resolve one preference against the currently available choices. */
export function resolveSwarmModelPreference(
  pref: SwarmModelPreference | undefined,
  choices: readonly OrchestrationChoice[],
  probing: boolean,
): ResolvedSwarmModelPreference {
  if (!pref) return { status: "unset" };
  const choice = choices.find(
    (entry) => entry.harness === pref.harness && entry.model === pref.model,
  );
  if (choice) {
    const modelSettings = normalizeSettingsForChoice(choice, pref.modelSettings);
    return {
      status: "available",
      choice,
      ...(modelSettings ? { modelSettings } : {}),
    };
  }
  if (probing) return { status: "checking", pref };
  return { status: "unavailable", pref };
}

/**
 * Resolve all configured role and specialty preferences into a snapshot for planning and the card.
 * Returns undefined only when neither available nor unavailable preferences exist.
 */
export function resolveSwarmPreferences(
  prefs: SwarmModelPreferences,
  choices: readonly OrchestrationChoice[],
): SwarmPreferenceSnapshot | undefined {
  const kinds: SwarmPreferenceSnapshot["kinds"] = {};
  const specialties: NonNullable<SwarmPreferenceSnapshot["specialties"]> = {};
  const unavailable: NonNullable<SwarmPreferenceSnapshot["unavailable"]> = {};
  let hasAvailableKind = false;
  let hasAvailableSpecialty = false;
  let hasUnavailable = false;

  for (const kind of SWARM_WORK_KINDS) {
    const pref = prefs.kinds[kind];
    if (!pref) continue;
    const resolved = resolveSwarmModelPreference(pref, choices, false);
    if (resolved.status === "available") {
      kinds[kind] = {
        harness: resolved.choice.harness,
        model: resolved.choice.model,
        name: resolved.choice.name,
        ...(resolved.modelSettings
          ? { modelSettings: resolved.modelSettings }
          : {}),
      };
      hasAvailableKind = true;
    } else if (resolved.status === "unavailable") {
      unavailable[kind] = { harness: pref.harness, model: pref.model };
      hasUnavailable = true;
    }
  }

  for (const specialty of SWARM_SPECIALTY_KINDS) {
    const pref = prefs.specialties?.[specialty];
    if (!pref) continue;
    const resolved = resolveSwarmModelPreference(pref, choices, false);
    if (resolved.status === "available") {
      specialties[specialty] = {
        harness: resolved.choice.harness,
        model: resolved.choice.model,
        name: resolved.choice.name,
        ...(resolved.modelSettings
          ? { modelSettings: resolved.modelSettings }
          : {}),
      };
      hasAvailableSpecialty = true;
    } else if (resolved.status === "unavailable") {
      unavailable[specialty] = { harness: pref.harness, model: pref.model };
      hasUnavailable = true;
    }
  }

  if (!hasAvailableKind && !hasAvailableSpecialty && !hasUnavailable) {
    return undefined;
  }
  return {
    kinds,
    ...(hasAvailableSpecialty ? { specialties } : {}),
    ...(hasUnavailable ? { unavailable } : {}),
  };
}

/** Test seam for resetting the in-memory storage cache. */
export function resetSwarmModelPreferencesCache(): void {
  emitPreferencesChanged();
}
