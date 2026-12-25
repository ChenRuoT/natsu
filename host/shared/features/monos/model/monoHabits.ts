import { type AutomationScheduleKind } from "../../automations/model/automations";

/**
 * What a Mono does on its own, on a schedule. Each run happens in a hidden
 * session of its own, so the work never piles up in the Mono's conversation;
 * only what it decides to tell the user is posted to the chat, and a run with
 * nothing worth saying posts nothing at all.
 */
export type HabitSchedule = {
  scheduleKind: AutomationScheduleKind;
  /** Minute past the hour, for hourly habits. */
  minute: number;
  /** "HH:MM", local time. */
  time: string;
  /** 0 is Sunday, for weekly habits. */
  dayOfWeek: number;
};
