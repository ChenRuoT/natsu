import { useState, type FormEvent } from "react";
import { HarnessIcon } from "../../sessions/ui/HarnessIcon";
import { HARNESS_TITLE } from "../../sessions/model/session";
import { findModel } from "../../sessions/model/models";
import { ALL, LEAD, busy, live, readOnly, remainingTurns, sharedFolder } from "../model/core";
import type { SwarmMember, SwarmPost, SwarmRun } from "../model/types";

const STATE: Record<SwarmMember["state"], string> = {
  idle: "Idle",
  running: "Working",
  stopping: "Stopping",
  merging: "Merging",
  stopped: "Stopped",
  retired: "Retired",
};

const DOT: Record<SwarmMember["state"], string> = {
  idle: "bg-content/25",
  running: "bg-accent animate-pulse",
  stopping: "bg-content/40",
  merging: "bg-accent",
  stopped: "bg-amber-400",
  retired: "bg-content/15",
};

/** Long posts start folded; the board file and the full text stay one click away. */
function PostText({ post }: { post: SwarmPost }) {
  const long = post.text.length > 600 || post.text.split("\n").length > 10;
  const [open, setOpen] = useState(false);
  return (
    <div className="mt-1">
      <p
        className={`whitespace-pre-wrap break-words text-[12px] leading-5 text-content/80 ${
          long && !open ? "line-clamp-6" : ""
        }`}
      >
        {post.text}
      </p>
      {long && (
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          className="mt-0.5 text-[11px] text-content/45 hover:text-content/75"
        >
          {open ? "Show less" : `Show all · ${post.text.length.toLocaleString()} characters`}
        </button>
      )}
    </div>
  );
}

function minutes(ms: number) {
  const total = Math.max(0, Math.round(ms / 60_000));
  return total < 60 ? `${total}m` : `${Math.floor(total / 60)}h ${total % 60}m`;
}

/**
 * The live (or saved) swarm: who is in it, what they said, and the few
 * actions a person takes on it. Everything else is the agents' to decide.
 */
export function SwarmBoard({
  run,
  act,
  post,
  extend,
}: {
  run: SwarmRun;
  /** A lead action taken by the user (merge, retire, finish). */
  act?: (action: string, input: Record<string, unknown>) => Promise<unknown>;
  /** Post to the board as the user. */
  post?: (to: string[], text: string) => Promise<void>;
  /** Raise the turn budget. */
  extend?: (turns: number) => Promise<void>;
}) {
  const [filter, setFilter] = useState("");
  const [recipient, setRecipient] = useState(LEAD);
  const [draft, setDraft] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const active = run.status === "active";
  const members = run.members;
  const posts = filter
    ? run.posts.filter(
        (entry) =>
          entry.from === filter || entry.to.includes(filter) || entry.to.includes(ALL),
      )
    : run.posts;
  const perform = async (action: () => Promise<unknown>) => {
    if (pending) return;
    setPending(true);
    setError("");
    try {
      await action();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setPending(false);
    }
  };
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!post || !draft.trim()) return;
    void perform(async () => {
      await post([recipient], draft.trim());
      setDraft("");
    });
  };
  const working = members.filter((entry) => entry.state === "running").length;
  const label = (name: string) =>
    name === LEAD ? "Lead" : name === "user" ? "You" : name === ALL ? "All members" : name;
  const quiet = "h-6 rounded-md px-2 text-[11px] text-content/50 hover:bg-content/8 hover:text-content disabled:opacity-35";
  return (
    <section aria-label="Swarm board" className="@container border-t border-stroke">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 px-3 py-2 text-[11px] tabular-nums text-content/45">
        <span>
          Turn {run.turns}/{run.limits.turns}
        </span>
        <span>·</span>
        <span>{working ? `${working} working` : "None working"}</span>
        <span>·</span>
        <span>{run.posts.length} posts</span>
        <span>·</span>
        <span>{minutes(Date.now() - run.startedAt)}</span>
        {sharedFolder(run) && (
          <span title="Not a Git repository with a commit: writers edit the lead's folder directly, each in its own files">
            · Shared folder
          </span>
        )}
        {active && !remainingTurns(run) && (
          <span className="text-amber-400">· Budget spent</span>
        )}
        {active && extend && remainingTurns(run) < run.limits.active * 2 && (
          <button
            type="button"
            disabled={pending}
            title="Raise the turn budget"
            onClick={() => void perform(() => extend(20))}
            className="ml-auto h-5 rounded-md px-1.5 text-[11px] text-content/55 hover:bg-content/8 hover:text-content disabled:opacity-35"
          >
            +20 turns
          </button>
        )}
      </div>
      {run.status === "paused" && run.error && (
        <p className="border-t border-stroke px-3 py-2 text-[12px] leading-5 text-amber-400">
          Paused: {run.error}
        </p>
      )}
      <div className="grid min-w-0 border-t border-stroke @min-[560px]:grid-cols-[minmax(10rem,32%)_minmax(0,1fr)]">
        <nav
          aria-label="Members"
          className="flex min-w-0 flex-col gap-0.5 border-b border-stroke p-1.5 @min-[560px]:border-r @min-[560px]:border-b-0"
        >
          {members.map((entry) => {
            const selected = filter === entry.name;
            const mergeable =
              active &&
              !sharedFolder(run) &&
              !readOnly(entry) &&
              !!entry.workspace &&
              !busy(entry) &&
              live(entry);
            return (
              <div
                key={entry.name}
                className={`group/member rounded-md ${selected ? "bg-selection" : "hover:bg-content/5"}`}
              >
                <button
                  type="button"
                  aria-pressed={selected}
                  onClick={() => setFilter(selected ? "" : entry.name)}
                  className="block w-full min-w-0 px-2 py-1.5 text-left"
                >
                  <span className="flex min-w-0 items-center gap-1.5">
                    <span
                      aria-hidden
                      className={`size-1.5 shrink-0 rounded-full ${DOT[entry.state]}`}
                    />
                    <span
                      className={`truncate text-[12px] font-medium ${
                        live(entry) ? "text-content/85" : "text-content/40 line-through"
                      }`}
                    >
                      {entry.name}
                    </span>
                    <span className="ml-auto shrink-0 text-[11px] text-content/40">
                      {STATE[entry.state]}
                    </span>
                  </span>
                  <span className="mt-0.5 block truncate pl-3 text-[11px] text-content/50" title={entry.role}>
                    {entry.role}
                  </span>
                  <span className="mt-0.5 flex min-w-0 items-center gap-1 pl-3 text-[11px] text-content/40">
                    <HarnessIcon harness={entry.harness} className="size-3 shrink-0 opacity-75" />
                    <span className="truncate" title={`${HARNESS_TITLE[entry.harness]} · ${entry.model}`}>
                      {findModel(entry.model)?.name ?? entry.model}
                      {" · "}
                      {readOnly(entry) ? "Read-only" : `Writes ${entry.files.join(", ")}`}
                      {entry.watches.length ? ` · Watches ${entry.watches.join(", ")}` : ""}
                    </span>
                  </span>
                  {entry.state === "stopped" && entry.note && (
                    <span className="mt-0.5 block pl-3 text-[11px] leading-4 text-amber-400/90">
                      {entry.note}
                    </span>
                  )}
                </button>
                {act && active && live(entry) && (
                  <div className="flex gap-0.5 px-1.5 pb-1.5 pl-4">
                    {mergeable && (
                      <button
                        type="button"
                        className={quiet}
                        disabled={pending}
                        title="Bring this member's checkout into the lead's"
                        onClick={() => void perform(() => act("merge", { member: entry.name }))}
                      >
                        Merge
                      </button>
                    )}
                    {!busy(entry) && (
                      <button
                        type="button"
                        className={quiet}
                        disabled={pending}
                        onClick={() => void perform(() => act("retire", { member: entry.name }))}
                      >
                        Retire
                      </button>
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </nav>
        <div className="min-w-0">
          <ol aria-label="Posts" className="max-h-96 overflow-y-auto px-3">
            {posts.map((entry) => (
              <li key={entry.n} className="border-b border-content/5 py-2 last:border-0">
                <div className="flex min-w-0 flex-wrap items-center gap-1 text-[11px] text-content/45">
                  <span className="font-medium text-content/80">{label(entry.from)}</span>
                  <span aria-hidden>→</span>
                  <span className="truncate">
                    {entry.to.length ? entry.to.map(label).join(", ") : "Board"}
                  </span>
                  {entry.quiet && <span title="Read at the next turn; does not wake">· quiet</span>}
                  <span className="ml-auto tabular-nums">
                    #{entry.n} ·{" "}
                    <time dateTime={new Date(entry.at).toISOString()}>
                      {new Date(entry.at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}
                    </time>
                  </span>
                </div>
                <PostText post={entry} />
              </li>
            ))}
          </ol>
          {!posts.length && (
            <p className="px-3 py-3 text-[12px] text-content/45">
              {filter ? `No posts from or to ${filter}` : "No posts yet"}
            </p>
          )}
        </div>
      </div>
      {active && post && (
        <form onSubmit={submit} className="flex min-w-0 items-center gap-1.5 border-t border-stroke px-2 py-1.5">
          <select
            aria-label="Recipient"
            value={recipient}
            disabled={pending}
            onChange={(event) => setRecipient(event.target.value)}
            className="h-7 max-w-[40%] shrink-0 rounded-md bg-content/5 px-1.5 text-[11px] text-content/70 outline-none hover:bg-content/10"
          >
            <option value={LEAD}>Lead</option>
            <option value={ALL}>All members</option>
            {members.filter(live).map((entry) => (
              <option key={entry.name} value={entry.name}>
                {entry.name}
              </option>
            ))}
          </select>
          <input
            aria-label="Post to the board"
            placeholder="Post to the board…"
            value={draft}
            disabled={pending}
            maxLength={20_000}
            onChange={(event) => setDraft(event.target.value)}
            className="h-7 min-w-0 flex-1 rounded-md border border-content/12 bg-background-base/40 px-2 text-[12px] text-content outline-none placeholder:text-content/35 focus:border-content/30"
          />
          <button
            type="submit"
            disabled={pending || !draft.trim()}
            className="h-7 shrink-0 rounded-md bg-content px-2.5 text-[11px] font-medium text-background-base hover:bg-content/80 disabled:opacity-35"
          >
            Post
          </button>
        </form>
      )}
      {error && (
        <p role="alert" className="border-t border-stroke px-3 py-2 text-[12px] text-red-400">
          {error}
        </p>
      )}
    </section>
  );
}
