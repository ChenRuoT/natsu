import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { AppState, Platform } from "react-native";
import { useConnectionActions, useConnectionState } from "@/features/connection/ConnectionProvider";
import type { ProjectRead } from "./replyVisibility";

export function useProjectRead(sessionId: string | undefined, replyId: string | null | undefined, ready: boolean) {
  const { pairing, connected } = useConnectionState();
  const { isCurrent, command, refresh } = useConnectionActions();
  const [foreground, setForeground] = useState(true);
  const [retry, setRetry] = useState(0);
  const current = useRef<ProjectRead | undefined>(undefined);
  const interactive = useRef(true);
  const retryTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const android = Platform.OS === "android";

  useEffect(() => {
    if (!android || !sessionId || !pairing) return;
    let active = AppState.currentState === "active";
    let focused = true;
    const update = () => {
      interactive.current = active && focused;
      setForeground(interactive.current);
    };
    update();
    const state = AppState.addEventListener("change", next => {
      active = next === "active";
      update();
    });
    // Android's notification shade can cover the text while AppState stays active.
    const blur = AppState.addEventListener("blur", () => { focused = false; update(); });
    const resume = AppState.addEventListener("focus", () => { focused = true; update(); });
    return () => {
      state.remove();
      blur.remove();
      resume.remove();
      interactive.current = false;
    };
  }, [android, pairing, sessionId]);

  const read = useMemo((): ProjectRead | undefined => {
    if (!android || !sessionId || !pairing || !connected || !ready || !replyId || !foreground) return;
    let attempted = false;
    const receipt: ProjectRead = {
      id: replyId,
      confirm: () => {
        if (attempted || current.current !== receipt || !interactive.current ||
            AppState.currentState !== "active" || !isCurrent(pairing)) return;
        attempted = true;
        void command("conversation.markRead", { conversationId: sessionId, replyId }).then(
          () => {
            // The owner supplies the updated project count. An older response
            // must never decrement a newer catalog or another computer.
            if (isCurrent(pairing)) void refresh();
          },
          () => {
            if (current.current !== receipt || !isCurrent(pairing)) return;
            // Re-measure on retry. Never queue a blind acknowledgement.
            retryTimer.current = setTimeout(() => setRetry(retry + 1), Math.min(30_000, 3000 * 2 ** retry));
          },
        );
      },
    };
    return receipt;
  }, [android, sessionId, pairing, connected, ready, replyId, foreground, isCurrent, command, refresh, retry]);
  useLayoutEffect(() => {
    current.current = read;
    return () => {
      current.current = undefined;
      clearTimeout(retryTimer.current);
    };
  }, [read]);
  return read;
}
