import type { HostEngine } from "./engine";
import type { HostMobile, PushSubscription } from "./mobile";
import type { HostSession } from "./shared/features/connections/model/protocol";
import { hasPendingApproval } from "./shared/features/sessions/model/session";

const ENDPOINT = "https://exp.host/--/api/v2/push/send";
const MAX_BATCH = 100;

export type PushCategory = "agentQuestion" | "agentApproval" | "agentFinished";
type Notice = "question" | "approval" | "finished" | "error";

/**
 * All a push says. It crosses Expo's and the phone maker's servers and shows on
 * a lock screen, so it never names a project, session, path or command.
 */
const TEXT: Record<"en" | "zh-CN", Record<Notice, string>> = {
  en: {
    question: "An agent has a question for you",
    approval: "An agent needs your approval",
    finished: "An agent finished",
    error: "An agent stopped with an error",
  },
  "zh-CN": {
    question: "有 Agent 向你提问",
    approval: "有 Agent 需要你批准",
    finished: "有 Agent 已完成",
    error: "有 Agent 因错误停止",
  },
};
const CATEGORY: Record<Notice, PushCategory> = {
  question: "agentQuestion",
  approval: "agentApproval",
  finished: "agentFinished",
  error: "agentFinished",
};

export type PushMessage = {
  to: string;
  title: string;
  body: string;
  data: { node: string; ref: string };
  sound: "default";
  priority: "high";
  channelId: string;
};

/** Sends to Expo; returns the tokens it says no longer reach a phone. */
export async function sendExpo(messages: PushMessage[]): Promise<string[]> {
  const gone: string[] = [];
  for (let at = 0; at < messages.length; at += MAX_BATCH) {
    const batch = messages.slice(at, at + MAX_BATCH);
    const response = await fetch(ENDPOINT, {
      method: "POST",
      headers: {
        Accept: "application/json",
        "Content-Type": "application/json",
      },
      body: JSON.stringify(batch),
      signal: AbortSignal.timeout(15_000),
    });
    if (!response.ok)
      throw new Error(`Expo push returned HTTP ${response.status}`);
    const tickets = (
      (await response.json()) as { data?: { details?: { error?: string } }[] }
    ).data;
    batch.forEach((message, index) => {
      if (tickets?.[index]?.details?.error === "DeviceNotRegistered")
        gone.push(message.to);
    });
  }
  return gone;
}

/** Providers often report a failure in the transcript and then end normally. */
function failed(value: HostSession): boolean {
  const { blocks } = value.session;
  const turn = blocks.findLastIndex((block) => block.role === "user");
  return blocks.slice(turn + 1).some((block) => block.notice === "error");
}

type Seen = { runId?: string; approvals: Set<string>; question?: string };

/**
 * Tells paired phones when a turn on this host asks, needs approval or ends,
 * whichever client started it (#193). A push only says to look: the phone
 * reads the state from the host, so a late or lost one decides nothing.
 */
export class MobilePush {
  private seen = new Map<string, Seen>();
  private due = new Set<string>();
  private stopped = false;
  private stops: (() => void)[] = [];

  constructor(
    private mobile: HostMobile,
    engine: HostEngine,
    private send: (messages: PushMessage[]) => Promise<string[]> = sendExpo,
  ) {
    const { store } = engine;
    const saved = (id: string) => {
      if (this.due.has(id)) return;
      this.due.add(id);
      // Saves happen inside a transaction; look once it has settled.
      setImmediate(() => {
        this.due.delete(id);
        if (this.stopped) return;
        try {
          this.look(store.session(id));
        } catch {
          this.seen.delete(id); // deleted meanwhile
        }
      });
    };
    const settled = (
      id: string,
      outcome: { error?: string; cancelled: boolean },
    ) => {
      if (outcome.cancelled) return;
      this.notify(
        id,
        outcome.error || failed(store.session(id)) ? "error" : "finished",
      );
    };
    store.saved.add(saved);
    engine.settledTurns.add(settled);
    this.stops = [
      () => store.saved.delete(saved),
      () => engine.settledTurns.delete(settled),
    ];
  }

  stop() {
    this.stopped = true;
    for (const stop of this.stops) stop();
  }

  private look(value: HostSession) {
    const id = value.session.id;
    if (value.status !== "running") {
      this.seen.delete(id);
      return;
    }
    let seen = this.seen.get(id);
    if (!seen || seen.runId !== value.runId) {
      seen = { runId: value.runId, approvals: new Set() };
      this.seen.set(id, seen);
    }
    const question = value.session.pendingQuestion;
    const asked = question ? String(question.requestId) : undefined;
    if (asked && asked !== seen.question) this.notify(id, "question");
    seen.question = asked;
    if (!hasPendingApproval(value.session.blocks)) return;
    // Several at once are one interruption.
    const fresh = this.mobile
      .approvals(value)
      .filter((approval) => !seen.approvals.has(approval.instance));
    for (const approval of fresh) seen.approvals.add(approval.instance);
    if (fresh.length) this.notify(id, "approval");
  }

  private notify(sessionId: string, notice: Notice) {
    const devices = this.mobile.subscriptions(CATEGORY[notice]);
    const node = this.mobile.nodeFingerprint();
    if (!devices.length || !node) return;
    const ref = this.mobile.reference(sessionId);
    const message = ({ token, locale }: PushSubscription): PushMessage => ({
      to: token,
      title: "Natsu",
      body: TEXT[locale][notice],
      data: { node, ref },
      sound: "default",
      priority: "high",
      channelId: "sessions",
    });
    void this.send(devices.map(message))
      .then((gone) => this.mobile.forgetTokens(gone))
      .catch((error) =>
        console.error(
          `Phone notification not sent: ${error instanceof Error ? error.message : "unknown error"}`,
        ),
      );
  }
}
