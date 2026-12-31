import Constants from "expo-constants";
import * as Notifications from "expo-notifications";
import { router } from "expo-router";
import { useEffect, useRef, useState } from "react";
import { Alert, AppState, Platform } from "react-native";

import { useConnection } from "@/features/connection/ConnectionProvider";
import { errorText } from "@/features/connection/linkErrors";
import { shouldExplainNotificationPermission } from "@/features/connection/nativeLink";
import { isViewing } from "@/features/sessions/activityStore";
import {
  disabledForPush,
  NOTIFICATION_CATEGORIES,
  useNotificationPreferences,
  type NotificationCategory,
} from "@/features/settings/notifications";
import type { SessionSummary } from "@/features/workspace/types";
import { t as tNow, useLocale } from "@/i18n/i18n";

import { isSettled, type NoticeData } from "./presented";

// Only for when the app is out of view; one landing as it comes back stays
// in the list.
Notifications.setNotificationHandler({
  handleNotification: async () => {
    const away = AppState.currentState !== "active";
    return {
      shouldShowBanner: away,
      shouldShowList: true,
      shouldPlaySound: away,
      shouldSetBadge: false,
    };
  },
});

type Seen = Pick<SessionSummary, "busy" | "waiting">;
/** Further and further apart, for a push token that didn't come. */
const RETRY_MS = [5_000, 15_000, 45_000];
/** Where a computer's notification leads, once asked; null when nowhere any more. */
type Target = Pick<NoticeData, "projectId" | "sessionId" | "monoId"> | null;
const SESSION_CHANNEL = "sessions";

// Android can return denied + canAskAgain both before the first prompt and
// after a refusal. In the latter case leave the decision to the Settings link.
async function notificationPermission() {
  const settings = await Notifications.getPermissionsAsync();
  const declined = settings.status === "denied" && (
    !settings.canAskAgain ||
    (Platform.OS === "android" && await shouldExplainNotificationPermission())
  );
  const shouldRequest = settings.canAskAgain && !declined && (
    Platform.OS === "ios"
      ? settings.ios?.status === Notifications.IosAuthorizationStatus.NOT_DETERMINED
      : settings.status !== "granted"
  );
  return { declined, shouldRequest };
}

/**
 * Notifications for the desktop's sessions. A desktop that can sends them
 * by push, so they arrive with the app closed: for sessions the phone
 * started, and whatever a Mono says. The phone registers its push token and
 * the categories it turned off each time it connects.
 *
 * With the older desktop app, they are local, after its own: an agent that
 * finishes, or stops for an approval or a question, from the session list
 * as the phone polls it, so only while the app runs and is out of view.
 * Tapping one opens its session or Mono.
 */
export function SessionNotifications() {
  const connection = useConnection();
  const preferences = useNotificationPreferences();
  const current = useRef(preferences);
  // Read by the effects below; kept up to date ahead of them.
  useEffect(() => {
    current.current = preferences;
  });
  // Each session as last seen; null until a list from the desktop itself
  // arrives, as the one cached from last time is no news.
  const seen = useRef<Map<string, Seen> | null>(null);
  const anyOn = NOTIFICATION_CATEGORIES.some(({ id }) =>
    preferences.enabled(id),
  );
  // Android has no push credentials yet (FCM), so it keeps local alerts.
  const push = connection.catalog.push === true && Platform.OS === "ios";
  const disabled = disabledForPush(preferences.enabled).join(",");
  // A host words its own notifications, in the language the app is in.
  const locale = useLocale();
  // Bumped once the permission prompt is answered, and on coming back from
  // system settings, where notifications may have been turned on or off.
  const [permissionCheck, setPermissionCheck] = useState(0);
  const command = useRef(connection.command);
  useEffect(() => {
    command.current = connection.command;
  });
  const computer = connection.pairing?.desktop?.fingerprint;
  // Whether the desktop holds this phone's token; until it does, the phone
  // goes on posting its own alerts.
  const registered = useRef(false);

  // Ask after pairing, only when alerts are enabled and the OS allows asking.
  useEffect(() => {
    if (!anyOn || !connection.pairing) return;
    let cancelled = false;
    const prepare = async () => {
      // Android needs a channel before its permission prompt can appear.
      if (Platform.OS === "android") {
        await Notifications.setNotificationChannelAsync(SESSION_CHANNEL, {
          name: tNow("workspace.sessionNotifications.channelName"),
          importance: Notifications.AndroidImportance.DEFAULT,
        });
      }
      const { shouldRequest } = await notificationPermission();
      if (cancelled) return;
      if (shouldRequest) await Notifications.requestPermissionsAsync();
      if (!cancelled) setPermissionCheck((count) => count + 1);
    };
    void prepare().catch((reason) =>
      console.warn("Could not enable session notifications", reason),
    );
    return () => { cancelled = true; };
  }, [anyOn, connection.pairing]);

  useEffect(() => {
    const subscription = AppState.addEventListener("change", (state) => {
      if (state === "active") setPermissionCheck((count) => count + 1);
    });
    return () => subscription.remove();
  }, []);

  // Tell the desktop where to push, or that it no longer can.
  useEffect(() => {
    if (!push || !connection.connected) return;
    let cancelled = false;
    const register = async () => {
      const settings = await Notifications.getPermissionsAsync();
      const token = settings.granted
        ? (
            await Notifications.getExpoPushTokenAsync({
              projectId: Constants.expoConfig?.extra?.eas?.projectId,
            })
          ).data
        : null;
      if (cancelled) return;
      await command.current("device.push", {
        token,
        disabled: disabled ? disabled.split(",") : [],
        locale,
      });
      registered.current = token !== null;
    };
    // A token can fail to come, say while offline: try again a few times.
    let timer: ReturnType<typeof setTimeout> | undefined;
    const attempt = (tries: number) =>
      void register().catch((reason) => {
        if (cancelled) return;
        if (tries < RETRY_MS.length) {
          timer = setTimeout(() => attempt(tries + 1), RETRY_MS[tries]);
        } else {
          console.warn("Could not register for push notifications", reason);
        }
      });
    attempt(0);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [push, connection.connected, disabled, locale, permissionCheck]);

  useEffect(() => {
    if (!connection.connected) {
      seen.current = null;
      return;
    }
    const sessions = connection.catalog.sessions;
    const before = seen.current;
    seen.current = new Map(
      sessions.map((session) => [
        session.id,
        { busy: session.busy, waiting: session.waiting },
      ]),
    );
    if (!before) return;
    // In front of the user, the app itself shows what changed; the desktop
    // that pushes sends the rest.
    if (AppState.currentState === "active" || (push && registered.current))
      return;
    const preferences = current.current;
    const projects = connection.catalog.projects;
    for (const session of sessions) {
      const last = before.get(session.id);
      if (!last) continue;
      const category: NotificationCategory | null =
        session.waiting && session.waiting !== last.waiting
          ? session.waiting === "approval"
            ? "agentApproval"
            : "agentQuestion"
          : last.busy && !session.busy && !session.waiting
            ? "agentFinished"
            : null;
      if (!category || !preferences.enabled(category)) continue;
      const project = projects.find((entry) => entry.id === session.projectId);
      void Notifications.scheduleNotificationAsync({
        content: {
          title: session.title || tNow("workspace.sessionNotifications.sessionFallback"),
          subtitle: project?.name,
          body:
            category === "agentFinished"
              ? tNow("workspace.sessionNotifications.finished")
              : session.waiting === "approval"
                ? tNow("workspace.sessionNotifications.needsApproval")
                : tNow("workspace.sessionNotifications.hasQuestion"),
          data: {
            projectId: session.projectId,
            sessionId: session.id,
            category,
            computer,
          } satisfies NoticeData,
        },
        trigger: Platform.OS === "android" ? { channelId: SESSION_CHANNEL } : null,
      });
    }
  }, [connection.connected, connection.catalog, push, computer]);

  // What the tray holds of this computer's sessions goes once it is settled,
  // checked on opening the app and as the list of sessions changes.
  const resolved = useRef(new Map<string, NonNullable<Target>>());
  useEffect(() => {
    if (!connection.connected || AppState.currentState !== "active") return;
    const sessions = connection.catalog.sessions;
    const clear = async () => {
      for (const { request } of await Notifications.getPresentedNotificationsAsync()) {
        const data = request.content.data as NoticeData | undefined;
        if (!data || data.monoId) continue;
        const from = data.node ?? data.computer;
        if (from && from !== computer) continue;
        let sessionId = data.sessionId;
        if (data.ref) {
          let target: Target | undefined = resolved.current.get(data.ref);
          if (!target) {
            try {
              target = await command.current<Target>("notification.resolve", { ref: data.ref });
            } catch {
              continue;
            }
            if (target) resolved.current.set(data.ref, target);
            else await Notifications.dismissNotificationAsync(request.identifier);
          }
          sessionId = target?.sessionId;
        }
        const session = sessions.find(({ id }) => id === sessionId);
        if (session && isSettled(data.category, session, isViewing(session.id)))
          await Notifications.dismissNotificationAsync(request.identifier);
      }
    };
    void clear().catch((reason) =>
      console.warn("Could not clear old notifications", reason),
    );
  }, [connection.connected, connection.catalog, computer, permissionCheck]);

  // A tap opens the session or Mono, the app's last one too if it launched it.
  const response = Notifications.useLastNotificationResponse();
  const { pairings, switchTo } = connection;
  // Clearing it takes a moment, in which the pairings may change.
  const handled = useRef<Notifications.NotificationResponse | null>(null);
  useEffect(() => {
    if (
      response?.actionIdentifier !== Notifications.DEFAULT_ACTION_IDENTIFIER ||
      handled.current === response
    )
      return;
    handled.current = response;
    const data = response.notification.request.content.data as
      NoticeData | undefined;
    void Notifications.clearLastNotificationResponseAsync();
    const from = data?.node ?? data?.computer;
    if (data && (data.ref || (from && from !== computer))) {
      // Switching starts this component over, so the rest runs on its own.
      const open = async () => {
        if (from && from !== computer) {
          if (!pairings.some(({ fingerprint }) => fingerprint === from))
            throw new Error(tNow("workspace.sessionNotifications.notPaired"));
          await switchTo(from);
          router.replace("/");
        }
        const target = data.ref
          ? await command.current<Target>("notification.resolve", { ref: data.ref })
          : data;
        if (!target || !openTarget(target))
          throw new Error(tNow("workspace.sessionNotifications.gone"));
      };
      void open().catch((reason) =>
        Alert.alert(tNow("workspace.sessionNotifications.notOpened"), errorText(reason)),
      );
      return;
    }
    if (data) openTarget(data);
  }, [response, computer, pairings, switchTo]);

  return null;
}

/** Opens a session or a Mono's chat; false when it names neither. */
function openTarget({ monoId, projectId, sessionId }: NoticeData): boolean {
  // A Mono's habit run names its session too: that opens as the sheet a
  // Mono's sessions do, in whichever project, picked for the phone or not.
  if (projectId && sessionId)
    router.push({
      pathname: monoId ? "/session" : "/project/[projectId]/session/[sessionId]",
      params: { projectId, sessionId },
    });
  else if (monoId) router.push({ pathname: "/mono/[monoId]", params: { monoId } });
  else return false;
  return true;
}

/** Whether notifications are turned off for the app; checked again each
 *  time the app comes back from system settings. */
export function useNotificationsBlocked() {
  const [blocked, setBlocked] = useState(false);
  useEffect(() => {
    let generation = 0;
    const check = () => {
      const current = ++generation;
      void notificationPermission().then(({ declined }) => {
        if (generation === current) setBlocked(declined);
      }).catch((reason) => console.warn("Could not check notification permission", reason));
    };
    check();
    const subscription = AppState.addEventListener("change", (state) => {
      if (state === "active") check();
    });
    return () => {
      generation++;
      subscription.remove();
    };
  }, []);
  return blocked;
}
