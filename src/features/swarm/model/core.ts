/**
 * The Swarm core: pure functions over SwarmRun.
 *
 * The design follows one rule: Natsu keeps the boundaries and leaves every
 * other decision to the agents. It gives them one general primitive, the
 * post; their memory as a file, the board; and a meter instead of rules.
 *
 *   - A member's final reply each turn is its post. @name delivers it;
 *     members who watch the author receive it either way.
 *   - A post that reaches a member wakes it for a turn, unless it is quiet
 *     or mentions nobody. That is the whole scheduler for members.
 *   - The lead is woken when a post mentions it, when Natsu has to report an
 *     event (a member stopped at a boundary, a pending approval, the budget
 *     spent), and when the swarm goes quiet with posts it has not seen.
 *   - Boundaries: exclusive write scopes in separate checkouts, merges only by
 *     the lead, at most `limits.active` members running, `limits.turns` turns.
 *
 * Prompts describe how the runtime works and what the meter means; they do
 * not prescribe a workflow.
 */
import type { SwarmMember, SwarmPost, SwarmRun } from "./types";

export const LEAD = "lead";
export const USER = "user";
export const ALL = "all";
const RESERVED = new Set([LEAD, USER, ALL, "natsu", "you", "board"]);
export const MAX_MEMBERS = 12;
export const MAX_POSTS = 1000;
/**
 * The most one post holds. A longer reply loses its middle, and the post says
 * how much; the board file holds what the post holds.
 */
export const MAX_POST = 20_000;
/** All posts together; the run is saved whole, and this keeps it saveable. */
export const MAX_BOARD = 2_000_000;
/** Characters of one post shown inside a turn prompt. */
const SHOWN = 6_000;

export const busy = (member: SwarmMember) =>
  member.state === "running" ||
  member.state === "stopping" ||
  member.state === "merging";
export const live = (member: SwarmMember) => member.state !== "retired";
export const readOnly = (member: Pick<SwarmMember, "files">) =>
  member.files.length === 0;
/** Writers edit the lead's folder directly; there is nothing to merge. */
export const sharedFolder = (run: Pick<SwarmRun, "isolation">) =>
  run.isolation === "shared";

export const validHandle = (value: string) =>
  /^[a-z0-9][a-z0-9_-]{0,31}$/.test(value) && !RESERVED.has(value);

export function member(run: SwarmRun, name: string): SwarmMember | undefined {
  const key = name.trim().replace(/^@/, "").toLowerCase();
  return run.members.find((entry) => entry.name === key);
}

/** Whether a post is delivered to a member. */
export function reaches(post: SwarmPost, to: SwarmMember): boolean {
  if (post.from === to.name) return false;
  return (
    post.to.includes(to.name) ||
    post.to.includes(ALL) ||
    to.watches.includes(post.from)
  );
}

/** Posts delivered to a member that it has not been given yet. */
export function inbox(
  run: SwarmRun,
  to: SwarmMember,
  through = run.posts.length,
): SwarmPost[] {
  return run.posts.filter(
    (post) => post.n > to.seen && post.n <= through && reaches(post, to),
  );
}

const fromLead = (post: SwarmPost) => post.from === LEAD || post.from === USER;

/**
 * Whether a post wakes the members it reaches. A quiet post does not, and
 * neither does one that mentions nobody: watchers still receive it, at their
 * next turn.
 */
export const wakes = (post: SwarmPost) => !post.quiet && post.to.length > 0;

/** Whether a member has a reason to run a turn now. */
export function wanted(run: SwarmRun, to: SwarmMember): boolean {
  if (to.state === "idle")
    return !!to.retry || inbox(run, to).some(wakes);
  // Natsu or the lead stopped it, so only the lead or the user restarts it,
  // and only by naming it: a post to everyone is not a decision about it.
  if (to.state === "stopped")
    return inbox(run, to).some(
      (post) => wakes(post) && fromLead(post) && post.to.includes(to.name),
    );
  return false;
}

export const remainingTurns = (run: SwarmRun) =>
  Math.max(0, run.limits.turns - run.turns);

const running = (run: SwarmRun) =>
  run.members.filter(
    (entry) => entry.state === "running" || entry.state === "stopping",
  ).length;

/** Members to start now, oldest waiting mail first, within the limits. */
export function nextTurns(run: SwarmRun): SwarmMember[] {
  if (run.status !== "active") return [];
  const slots = Math.min(
    run.limits.active - running(run),
    remainingTurns(run),
  );
  if (slots <= 0) return [];
  const waitingSince = (entry: SwarmMember) =>
    entry.retry ? 0 : (inbox(run, entry).find(wakes)?.n ?? 0);
  return run.members
    .filter((entry) => wanted(run, entry))
    .sort((a, b) => waitingSince(a) - waitingSince(b))
    .slice(0, slots);
}

/** Nothing will happen until the lead or the user acts. */
export function quiet(run: SwarmRun): boolean {
  return !run.members.some(busy) && !nextTurns(run).length;
}

// Not part of a longer token: @types/node and @app.route name nobody.
const MENTION = /(^|[^\w@./\\-])@([a-z0-9][a-z0-9_-]*)(?![\w/\\]|\.\w)/gi;
/** Fenced and inline code, where @ is syntax (decorators, scoped packages). */
const CODE = /```[\s\S]*?(?:```|$)|`[^`\n]*`/g;

/** Known handles mentioned with @ in a text, in order of first mention. */
export function mentions(text: string, known: ReadonlySet<string>): string[] {
  const found: string[] = [];
  for (const match of text.replace(CODE, " ").matchAll(MENTION)) {
    const name = match[2].toLowerCase();
    if (known.has(name) && !found.includes(name)) found.push(name);
  }
  return found;
}

/** A stretch of post text; `mention` is set when it is an @handle of a known name. */
export type TextSegment = { text: string; mention?: string };

/**
 * A post's text cut into plain stretches and @mentions of `known` handles,
 * under the same rules as `mentions`: code and longer tokens name nobody. The
 * segments always join back to the original text.
 */
export function mentionSegments(text: string, known: ReadonlySet<string>): TextSegment[] {
  const out: TextSegment[] = [];
  const push = (chunk: string, mention?: string) => {
    if (chunk) out.push(mention ? { text: chunk, mention } : { text: chunk });
  };
  const plain = (chunk: string) => {
    let last = 0;
    for (const match of chunk.matchAll(MENTION)) {
      const name = match[2].toLowerCase();
      if (!known.has(name)) continue;
      const start = (match.index ?? 0) + match[1].length;
      const end = start + 1 + match[2].length;
      push(chunk.slice(last, start));
      push(chunk.slice(start, end), name);
      last = end;
    }
    push(chunk.slice(last));
  };
  let last = 0;
  for (const match of text.matchAll(CODE)) {
    const start = match.index ?? 0;
    plain(text.slice(last, start));
    push(match[0]);
    last = start + match[0].length;
  }
  plain(text.slice(last));
  return out;
}

/**
 * The round each post belongs to (1-based, index-aligned with `posts`). A
 * round is one dispatch and what it set off: it opens when the lead or the
 * user speaks after members have, and the members' replies and their talk
 * among themselves stay in it. Consecutive lead or user posts (the opening
 * briefs, a person adding a line) share a round.
 */
export function rounds(posts: readonly SwarmPost[]): number[] {
  let round = 0;
  let previousMember = true;
  return posts.map((post) => {
    const dispatch = fromLead(post);
    if (dispatch && previousMember) round += 1;
    else if (!round) round = 1;
    previousMember = !dispatch;
    return round;
  });
}

/**
 * The post an @name in post `from` should lead to: that member's next post
 * (usually the reply), else its latest earlier one. Undefined if it has not
 * posted.
 */
export function jumpTarget(
  posts: readonly SwarmPost[],
  name: string,
  from: number,
): number | undefined {
  const mine = posts.filter((post) => post.from === name);
  const earlier = mine.filter((post) => post.n < from);
  return (mine.find((post) => post.n > from) ?? earlier[earlier.length - 1])?.n;
}

/**
 * A text cut to `max` characters by dropping its middle. The cut is stated
 * where it happened, with its size: a reader must be able to tell a short post
 * from a shortened one.
 */
function clip(text: string, max: number): string {
  if (text.length <= max) return text;
  const note = (omitted: number) =>
    `\n… (${omitted} characters omitted here: a post holds at most ${max})\n`;
  // Sized for the longest note, so a post never exceeds `max`.
  const room = Math.max(0, max - note(text.length).length);
  const head = Math.floor(room * 0.7);
  const tail = room - head;
  return `${text.slice(0, head)}${note(text.length - room)}${tail ? text.slice(-tail) : ""}`;
}

/** The post a member's final reply becomes. */
export function replyPost(
  run: SwarmRun,
  from: SwarmMember,
  reply: string,
): { to: string[]; text: string } {
  const text = reply.trim() || "(Ended the turn without a reply.)";
  const known = new Set([
    LEAD,
    ALL,
    ...run.members
      .filter((entry) => live(entry) && entry.name !== from.name)
      .map((entry) => entry.name),
  ]);
  return { to: mentions(text, known), text: clip(text, MAX_POST) };
}

/** Add a post. Recipients must be live members, "lead" or "all". */
export function addPost(
  run: SwarmRun,
  from: string,
  input: { to: string[]; text: string; quiet?: boolean },
  at: number,
): SwarmRun {
  if (run.posts.length >= MAX_POSTS)
    throw new Error(
      `The board holds at most ${MAX_POSTS} posts. Finish this swarm and start another.`,
    );
  const text = input.text.trim();
  if (!text) throw new Error("Write some text to post.");
  const size = run.posts.reduce((total, post) => total + post.text.length, 0);
  if (size + Math.min(text.length, MAX_POST) > MAX_BOARD)
    throw new Error(
      `The board holds at most ${MAX_BOARD} characters. Finish this swarm and start another.`,
    );
  const to = [
    ...new Set(input.to.map((name) => name.trim().replace(/^@/, "").toLowerCase())),
  ];
  for (const name of to) {
    if (name === from) throw new Error("A post cannot be addressed to its author.");
    if (name === LEAD || name === ALL) continue;
    const target = member(run, name);
    if (!target)
      throw new Error(
        `Unknown member "${name}". Address ${[LEAD, ALL, ...run.members.filter(live).map((entry) => entry.name)].join(", ")}.`,
      );
    if (!live(target)) throw new Error(`${name} is retired.`);
  }
  const post: SwarmPost = {
    n: run.posts.length + 1,
    from,
    to,
    text: clip(text, MAX_POST),
    at,
    ...(input.quiet ? { quiet: true } : {}),
  };
  return { ...run, posts: [...run.posts, post] };
}

export type LeadEvent = { key: string; text: string };

/** Things Natsu did or noticed that the lead has to hear about. */
export function runEvents(run: SwarmRun): LeadEvent[] {
  const events: LeadEvent[] = run.members.flatMap((entry) =>
    entry.state === "stopped" &&
    (entry.stoppedBy === "boundary" || entry.stoppedBy === "failure")
      ? [
          {
            key: `stop:${entry.name}:${entry.stoppedAt ?? 0}`,
            text: `${entry.name} was stopped${entry.stoppedBy === "boundary" ? " at a boundary" : ""}: ${entry.note ?? "its turn failed"}`,
          },
        ]
      : [],
  );
  if (!remainingTurns(run) && !run.members.some(busy))
    events.push({
      key: `budget:${run.limits.turns}`,
      text: `The turn budget (${run.limits.turns}) is spent; members start no new turns.`,
    });
  return events;
}

export type LeadWake = {
  /** Unseen posts that mention the lead. */
  mail: SwarmPost[];
  /** Every post the lead has not seen, mail included. */
  unseen: SwarmPost[];
  events: LeadEvent[];
  quiet: boolean;
};

/** Why the lead should run a turn now, if it should. */
export function leadWake(run: SwarmRun, extra: LeadEvent[] = []): LeadWake | null {
  if (run.status !== "active") return null;
  const announced = new Set(run.announced);
  const unseen = run.posts.filter(
    (post) => post.n > run.leadSeen && post.from !== LEAD,
  );
  const mail = unseen.filter((post) => post.to.includes(LEAD) && !post.quiet);
  const events = [...runEvents(run), ...extra].filter(
    (event) => !announced.has(event.key),
  );
  const still = quiet(run);
  if (!mail.length && !events.length && !(still && unseen.length)) return null;
  return { mail, unseen, events, quiet: still };
}

function minutes(ms: number): string {
  const total = Math.max(0, Math.round(ms / 60_000));
  return total < 60 ? `${total}m` : `${Math.floor(total / 60)}h${total % 60}m`;
}

/** The one-line status every turn starts with. */
export function meter(run: SwarmRun, now: number): string {
  const named = (state: SwarmMember["state"]) =>
    run.members.filter((entry) => entry.state === state).map((entry) => entry.name);
  const working = named("running");
  const stopped = named("stopped");
  return [
    "[swarm]",
    [
      `turn ${run.turns}/${run.limits.turns}`,
      `running: ${working.join(", ") || "none"}`,
      ...(stopped.length ? [`stopped: ${stopped.join(", ")}`] : []),
      `board #${run.posts.length}`,
      minutes(now - run.startedAt),
    ].join(" · "),
  ].join(" ");
}

const address = (post: SwarmPost) =>
  post.to.length ? post.to.join(", ") : "board";

function shown(post: SwarmPost): string {
  const text =
    post.text.length > SHOWN
      ? `${post.text.slice(0, SHOWN)}\n… (continues in the board file, post #${post.n})`
      : post.text;
  return `#${post.n} ${post.from} → ${address(post)}\n${text}`;
}

function firstLine(text: string): string {
  const line = text.split("\n").find((entry) => entry.trim())?.trim() ?? "";
  return line.length > 140 ? `${line.slice(0, 137)}…` : line;
}

/** Roster lines; `you` marks the reader. */
export function roster(run: SwarmRun, you?: string): string {
  const lines = run.members.filter(live).map((entry) =>
    [
      `- ${entry.name}${entry.name === you ? " (you)" : ""}: ${entry.role}`,
      `${entry.harness}/${entry.model}`,
      readOnly(entry) ? "read-only" : `writes ${entry.files.join(", ")}`,
      ...(entry.watches.length ? [`watches ${entry.watches.join(", ")}`] : []),
      ...(entry.workspace ? [`checkout ${entry.workspace.checkoutCwd}`] : []),
      entry.state,
    ].join(" · "),
  );
  return [
    ...lines,
    sharedFolder(run)
      ? `- lead: works in ${run.workspace.checkoutCwd}, the folder every writer edits`
      : `- lead: merges members into ${run.workspace.checkoutCwd}`,
  ].join("\n");
}

const ENVELOPE = (body: string) => `<natsu_assignment>\n${body}\n</natsu_assignment>`;

/**
 * A member's turn: the meter and its new mail, visible in its transcript,
 * and the runtime description, which the transcript hides.
 */
export function memberTurn(
  run: SwarmRun,
  to: SwarmMember,
  context: { now: number; checkout?: string; scratchDir?: string },
): string {
  const mail = inbox(run, to);
  const visible = [
    meter(run, context.now),
    ...(to.retry ? [`Natsu: ${to.retry}`] : []),
    ...mail.map(shown),
  ].join("\n\n");
  const board = run.boardFile
    ? `The whole board, every post as it was posted, is the file ${run.boardFile}.`
    : "";
  const scratch = context.scratchDir
    ? ` and your scratch directory ${context.scratchDir} (TMPDIR points there)`
    : "";
  const boundary = readOnly(to)
    ? `You are read-only: write nothing in any checkout; you may write only in${scratch ? scratch.replace(/^ and/, "") : " a temporary directory"}. Read anything, other members' checkouts included.`
    : sharedFolder(run)
      ? `You write only ${to.files.join(", ")} in the project folder ${run.workspace.checkoutCwd}${scratch}; other members edit their own files in the same folder at the same time. Read anything.`
      : `You write only ${to.files.join(", ")} in your own checkout${context.checkout ? ` ${context.checkout}` : ""}${scratch}. Read anything, other members' checkouts included.`;
  const landing = sharedFolder(run)
    ? "your writes land in the project as you make them."
    : "the lead merges your checkout into the project.";
  // Where the members' work can be seen together is a fact of the runtime,
  // and not one a member can work out from its own checkout.
  const apart = sharedFolder(run)
    ? ""
    : `Checkouts are separate. ${
        readOnly(to)
          ? "You work in the lead's checkout, which holds only what the lead has merged; a writer's unmerged changes are only in its own checkout (listed under Members)."
          : "Yours started from the lead's checkout as it was when yours was created; another writer's unmerged changes are only in its own checkout (listed under Members), and yours only in yours."
      } The members' work exists together only in the lead's checkout, once the lead has merged it.`;
  const description = [
    `You are "${to.name}" in a Natsu Swarm: CLI agents working toward one goal and talking on a shared board. Nothing else is decided for you; how you approach your part is yours to manage.`,
    "- Each turn starts with a status line (turns spent against the swarm's budget, who is running, board size, elapsed time) and the posts that reached you since your last turn.",
    `- Your final reply is posted to the board under your name and ends your turn. A post holds ${MAX_POST} characters; a longer reply loses its middle. Mention @name to deliver it to a member, @lead for the lead, @all for everyone; members who watch you receive it either way. A post that mentions nobody wakes no one: watchers read it at their next turn, and the lead when the swarm goes quiet.`,
    "- A post that reaches you and mentions someone wakes you for another turn; you keep this conversation between turns.",
    board && `- ${board} Read or search it when you need earlier posts.`,
    `- Natsu keeps these boundaries: ${boundary} A write outside them stops your turn. Never commit, push, switch branches, create worktrees or start other agents; ${landing}`,
    apart && `- ${apart}`,
  ].filter(Boolean);
  const envelope =
    to.turns === 0
      ? [
          ...description,
          `Goal: ${run.goal}`,
          `Members:\n${roster(run, to.name)}`,
        ].join("\n")
      : [`Members:\n${roster(run, to.name)}`, board].filter(Boolean).join("\n");
  return `${visible}\n\n${ENVELOPE(envelope)}`;
}

/** What a lead turn is told about the swarm while it is active. */
export function leadRuntime(
  run: SwarmRun,
  control: { command: string; mcp: boolean; note?: string },
): string {
  const act = control.mcp
    ? `Act through the natsu_swarm MCP tool "swarm" with {"action": ..., "input": {...}}; {"action":"help"} lists every field.`
    : `Act with ${control.command} ACTION --json '{...}'; ${control.command} help lists every field. Each call prints one JSON line; if it failed after reaching Natsu, retry with the requestId it returned.${control.note ?? ""}`;
  const hasPreferences = Boolean(
    run.preferences &&
      (Object.keys(run.preferences.kinds).length > 0 ||
        Object.keys(run.preferences.specialties ?? {}).length > 0),
  );
  return [
    "<natsu_swarm>",
    `You lead the Natsu Swarm "${run.title}". Members are CLI agents, ${sharedFolder(run) ? "all working in your folder" : "each in its own checkout"}, talking on a shared board. You decide how the work is divided, who talks to whom, when a result is good enough and when the swarm is done. Nothing else is decided for you.`,
    `- ${act} Actions: board, post, add, scope, ${sharedFolder(run) ? "" : "merge, "}steer, stop, retire, respond, answer, finish.`,
    hasPreferences
      ? "- The user configured model preferences for roles/specialties; check board.preferences as guidance when calling add (you may pass modelSettings too)."
      : "",
    "- A post wakes the members it reaches, unless it is quiet or mentions nobody. A member's final reply is its post; a member that watches another receives all of its posts.",
    "- You are woken when a post mentions @lead, when Natsu stops a member or one needs your approval or answer, and when the swarm goes quiet with posts you have not seen. Each wake starts with a status line and those posts.",
    run.boardFile ? `- The whole board is the file ${run.boardFile}.` : "",
    sharedFolder(run)
      ? `- Natsu keeps these boundaries: members write only their own files, all in your folder ${run.workspace.checkoutCwd} (it is not a Git repository with a commit, so there are no separate checkouts and nothing to merge: their writes land as they make them); at most ${run.limits.active} members run at once; the swarm has ${run.limits.turns} turns, yours included.`
      : `- Natsu keeps these boundaries: members write only their own files, each in its own checkout; nothing reaches your checkout ${run.workspace.checkoutCwd} until you merge a member; at most ${run.limits.active} members run at once; the swarm has ${run.limits.turns} turns, yours included. Members never commit or push.`,
    sharedFolder(run)
      ? ""
      : "- Checkouts are separate: a writer's starts from yours as it is when the checkout is created, and never holds another member's unmerged changes. The members' work exists together only in your checkout, once you have merged it; read-only members work in your checkout.",
    sharedFolder(run)
      ? "- finish needs no member in a turn."
      : "- finish needs every member's changes merged or the member retired. Any Git finalization the user asked for is yours to do after finish.",
    "</natsu_swarm>",
  ]
    .filter(Boolean)
    .join("\n");
}

/** The text of a lead wake. */
export function leadWakeText(run: SwarmRun, wake: LeadWake, now: number): string {
  const others = wake.unseen.filter((post) => !wake.mail.includes(post));
  return [
    meter(run, now),
    ...(wake.mail.length ? ["Posts to you:", ...wake.mail.map(shown)] : []),
    ...(others.length
      ? [
          "Also new on the board:\n" +
            others
              .map(
                (post) =>
                  `#${post.n} ${post.from} → ${address(post)}: ${firstLine(post.text)} (${post.text.length} chars)`,
              )
              .join("\n"),
        ]
      : []),
    ...(wake.events.length
      ? ["Natsu:\n" + wake.events.map((event) => `- ${event.text}`).join("\n")]
      : []),
    ...(wake.quiet
      ? ["The swarm is quiet: no member is running or has a reason to start."]
      : []),
    `Members:\n${roster(run)}`,
  ].join("\n\n");
}

/** The board as a file members read with their own tools. */
export function boardMarkdown(run: SwarmRun): string {
  const time = (at: number) => new Date(at).toISOString().slice(11, 16);
  return [
    `# Swarm: ${run.title}`,
    `Goal: ${run.goal}`,
    `## Members\n${roster(run)}`,
    "## Posts",
    ...run.posts.map(
      (post) =>
        `### #${post.n} ${post.from} → ${address(post)}${post.quiet ? " (quiet)" : ""} · ${time(post.at)}\n\n${post.text}`,
    ),
  ].join("\n\n");
}
