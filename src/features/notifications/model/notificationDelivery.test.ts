// @vitest-environment happy-dom
import { beforeEach, expect, it, vi } from "vitest";
import {
  announceSessionFinished,
  announceSessionInput,
  saveNotificationsEnabled,
  setWindowFocused,
} from "./notifications";
import { updateNotificationPreferences } from "./notificationPreferences";
import { newSession } from "../../sessions/model/session";

const { invoke, play } = vi.hoisted(() => ({ invoke: vi.fn(), play: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("cuelume", () => ({ play, setEnabled: vi.fn(), setVolume: vi.fn() }));
beforeEach(() => {
  localStorage.clear();
  invoke.mockReset();
  play.mockClear();
  invoke.mockResolvedValue(undefined);
  saveNotificationsEnabled(true);
  setWindowFocused(false);
});

it("finishes without a banner or sound for a non-project path", async () => {
  await expect(
    announceSessionFinished(
      newSession("claude", "/"),
      false,
    ),
  ).resolves.toBeUndefined();

  expect(
    invoke.mock.calls.filter(([command]) => command === "show_notification"),
  ).toEqual([]);
  expect(play).not.toHaveBeenCalled();
});

it("plays the input cue only when the question banner is not sent", async () => {
  const session = newSession("claude", "/work");
  const event = { kind: "question" as const, requestId: 1 };
  await announceSessionInput(session, event, false);
  expect(play).not.toHaveBeenCalled();

  invoke.mockRejectedValue(new Error("No native bridge"));
  await announceSessionInput(session, event, false);
  expect(play.mock.calls).toEqual([["arrival"]]);

  updateNotificationPreferences(["local:/work"], { mutedUntil: null });
  await announceSessionInput(session, event, false);
  expect(play).toHaveBeenCalledTimes(1);
});

it("does not play a finished cue or show a banner for swarm/orchestration workers", async () => {
  const worker = {
    ...newSession("claude", "/work"),
    orchestrationLeadId: "lead-1",
  };
  await announceSessionFinished(worker, false);
  expect(
    invoke.mock.calls.filter(([command]) => command === "show_notification"),
  ).toEqual([]);
  expect(play).not.toHaveBeenCalled();
});
