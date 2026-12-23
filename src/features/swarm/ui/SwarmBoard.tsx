import { Fragment, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { HarnessIcon } from "../../sessions/ui/HarnessIcon";
import { HARNESS_TITLE } from "../../sessions/model/session";
import { findModel } from "../../sessions/model/models";
import {
  ALL,
  LEAD,
  USER,
  busy,
  jumpTarget,
  live,
  mentionSegments,
  readOnly,
  remainingTurns,
  rounds,
  sharedFolder,
} from "../model/core";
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

const HUES = 6;

/** A stable colour slot per author: the lead and the user have their own, members cycle. */
function hueOf(members: readonly SwarmMember[], name: string) {
  if (name === LEAD) return "swarm-hue-lead";
  if (name === USER) return "swarm-hue-user";
  const index = members.findIndex((entry) => entry.name === name);
  return index < 0 ? "" : `swarm-hue-${index % HUES}`;
}

/** An @name that leads to the member's post; plain blue when there is nowhere to go. */
function Mention({
  text,
  target,
  jump,
}: {
  text: string;
  target?: number;
  jump: (n: number) => void;
}) {
  if (target === undefined)
    return (
      <span className="swarm-mention" title="No post to show yet">
        {text}
      </span>
    );
  return (
    <button
      type="button"
      className="swarm-mention swarm-mention-link"
      title={`Go to post #${target}`}
      onClick={() => jump(target)}
    >
      {text}
    </button>
  );
}

/** Long posts start folded; the board file and the full text stay one click away. */
function PostText({
  post,
  handles,
  target,
  jump,
}: {
  post: SwarmPost;
  handles: ReadonlySet<string>;
  target: (name: string) => number | undefined;
  jump: (n: number) => void;
}) {
  const long = post.text.length > 600 || post.text.split("\n").length > 10;
  const [open, setOpen] = useState(false);
  const segments = useMemo(() => mentionSegments(post.text, handles), [post.text, handles]);
  return (
    <div className="mt-1">
      <p
        className={`whitespace-pre-wrap break-words text-[12px] leading-5 text-content/80 ${
          long && !open ? "line-clamp-6" : ""
        }`}
      >
        {segments.map((part, index) =>
          part.mention ? (
            // biome-ignore lint/suspicious/noArrayIndexKey: baseline: pre-existing violation before Biome adoption
            <Mention key={index} text={part.text} target={target(part.mention)} jump={jump} />
          ) : (
            // biome-ignore lint/suspicious/noArrayIndexKey: baseline: pre-existing violation before Biome adoption
            <Fragment key={index}>{part.text}</Fragment>
          ),
        )}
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
  reopen,
  extend,
}: {
  run: SwarmRun;
  /** A lead action taken by the user (merge, retire, finish). */
  act?: (action: string, input: Record<string, unknown>) => Promise<unknown>;
  /** Post to the board as the user. */
  post?: (to: string[], text: string) => Promise<void>;
  /** Reopen a finished or stopped swarm with a follow-up user post. */
  reopen?: (to: string[], text: string) => Promise<void>;
  /** Raise the turn budget. */
  extend?: (turns: number) => Promise<void>;
}) {
  const [filter, setFilter] = useState("");
  const [recipient, setRecipient] = useState(LEAD);
  const [draft, setDraft] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const [flash, setFlash] = useState<number | null>(null);
  const [goto, setGoto] = useState<{ n: number; tick: number } | null>(null);
  const list = useRef<HTMLOListElement>(null);
  const active = run.status === "active";
  const canContinue = (run.status === "finished" || run.status === "stopped") && !!reopen;
  const members = run.members;
  const posts = filter
    ? run.posts.filter(
        (entry) => entry.from === filter || entry.to.includes(filter) || entry.to.includes(ALL),
      )
    : run.posts;
  const roundOf = useMemo(() => rounds(run.posts), [run.posts]);
  const roundSize = useMemo(() => {
    const sizes = new Map<number, number>();
    for (const round of roundOf) sizes.set(round, (sizes.get(round) ?? 0) + 1);
    return sizes;
  }, [roundOf]);
  const handles = useMemo(
    () => new Set([LEAD, ALL, ...members.map((entry) => entry.name)]),
    [members],
  );
  // Show the post even when a member filter would hide it, then scroll to it.
  const jump = (n: number) => {
    const target = run.posts.find((entry) => entry.n === n);
    if (
      filter &&
      target &&
      target.from !== filter &&
      !target.to.includes(filter) &&
      !target.to.includes(ALL)
    )
      setFilter("");
    setGoto((previous) => ({ n, tick: (previous?.tick ?? 0) + 1 }));
  };
  useEffect(() => {
    if (!goto) return;
    list.current?.querySelector(`[data-post="${goto.n}"]`)?.scrollIntoView({
      block: "nearest",
      behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth",
    });
    setFlash(goto.n);
    const timer = setTimeout(() => setFlash(null), 1600);
    return () => clearTimeout(timer);
  }, [goto]);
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
    const send = active ? post : canContinue ? reopen : undefined;
    if (!send || !draft.trim()) return;
    void perform(async () => {
      await send([recipient], draft.trim());
      setDraft("");
    });
  };
  const working = members.filter((entry) => entry.state === "running").length;
  const label = (name: string) =>
    name === LEAD ? "Lead" : name === "user" ? "You" : name === ALL ? "All members" : name;
  const quiet =
    "h-6 rounded-md px-2 text-[11px] text-content/50 hover:bg-content/8 hover:text-content disabled:opacity-35";
  return (
    <section aria-label="Swarm board" className="swarm-board @container border-t border-stroke">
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
        {active && !remainingTurns(run) && <span className="text-amber-400">· Budget spent</span>}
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
                        live(entry)
                          ? `swarm-author ${hueOf(members, entry.name)}`
                          : "text-content/40 line-through"
                      }`}
                    >
                      {entry.name}
                    </span>
                    <span className="ml-auto shrink-0 text-[11px] text-content/40">
                      {STATE[entry.state]}
                    </span>
                  </span>
                  <span
                    className="mt-0.5 block truncate pl-3 text-[11px] text-content/50"
                    title={entry.role}
                  >
                    {entry.role}
                  </span>
                  <span className="mt-0.5 flex min-w-0 items-center gap-1 pl-3 text-[11px] text-content/40">
                    <HarnessIcon harness={entry.harness} className="size-3 shrink-0 opacity-75" />
                    <span
                      className="truncate"
                      title={`${HARNESS_TITLE[entry.harness]} · ${entry.model}`}
                    >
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
          <ol ref={list} aria-label="Posts" className="max-h-96 overflow-y-auto px-3">
            {posts.map((entry, index) => {
              const round = roundOf[entry.n - 1];
              const opens = index === 0 || round !== roundOf[posts[index - 1].n - 1];
              const target = (name: string) =>
                name === ALL || name === entry.from
                  ? undefined
                  : jumpTarget(run.posts, name, entry.n);
              return (
                <Fragment key={entry.n}>
                  {opens && (
                    // biome-ignore lint/a11y/useSemanticElements: baseline: pre-existing violation before Biome adoption
                    <li
                      // biome-ignore lint/a11y/noNoninteractiveElementToInteractiveRole: baseline: pre-existing violation before Biome adoption
                      role="separator"
                      aria-label={`Round ${round}`}
                      className="swarm-round flex items-center gap-2 pt-3 pb-1 text-[10px] font-medium uppercase tracking-wide text-content/40"
                    >
                      <span>Round {round}</span>
                      <span aria-hidden className="h-px flex-1 bg-content/10" />
                      <span className="normal-case tracking-normal tabular-nums">
                        {roundSize.get(round)} {roundSize.get(round) === 1 ? "post" : "posts"}
                      </span>
                    </li>
                  )}
                  <li
                    data-post={entry.n}
                    data-flash={flash === entry.n ? "" : undefined}
                    className={`swarm-post my-1 rounded-r-md border-l-2 py-1.5 pr-2 pl-2.5 ${hueOf(members, entry.from)}`}
                  >
                    <div className="flex min-w-0 flex-wrap items-center gap-1 text-[11px] text-content/45">
                      <span className="swarm-author font-medium">{label(entry.from)}</span>
                      <span aria-hidden>→</span>
                      <span className="truncate">
                        {entry.to.length
                          ? entry.to.map((name, position) => (
                              <Fragment key={name}>
                                {position > 0 && ", "}
                                <Mention text={label(name)} target={target(name)} jump={jump} />
                              </Fragment>
                            ))
                          : "Board"}
                      </span>
                      {entry.quiet && (
                        <span title="Read at the next turn; does not wake">· quiet</span>
                      )}
                      <span className="ml-auto tabular-nums">
                        #{entry.n} ·{" "}
                        <time dateTime={new Date(entry.at).toISOString()}>
                          {new Date(entry.at).toLocaleTimeString([], {
                            hour: "2-digit",
                            minute: "2-digit",
                          })}
                        </time>
                      </span>
                    </div>
                    <PostText post={entry} handles={handles} target={target} jump={jump} />
                  </li>
                </Fragment>
              );
            })}
          </ol>
          {!posts.length && (
            <p className="px-3 py-3 text-[12px] text-content/45">
              {filter ? `No posts from or to ${filter}` : "No posts yet"}
            </p>
          )}
        </div>
      </div>
      {((active && post) || canContinue) && (
        <form
          onSubmit={submit}
          className="flex min-w-0 items-center gap-1.5 border-t border-stroke px-2 py-1.5"
        >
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
            aria-label={canContinue ? "Continue this swarm" : "Post to the board"}
            placeholder={canContinue ? "Continue this swarm…" : "Post to the board…"}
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
            {canContinue ? "Continue" : "Post"}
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
