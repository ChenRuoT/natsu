import type { HarnessId } from "../../sessions/model/session";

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
