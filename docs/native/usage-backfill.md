# Models, usage and cost of saved turns

Settings › Statistics counts each prompt's `turnMetrics` under its
`turnModel`, both saved in the prompt's block in `natsu.db`. The blocks are in
`sessions.blocks_json`, or one row each in `mono_blocks` for long chats and for
the long Mono conversations of databases the Tauri app used.

| Field | Meaning |
| --- | --- |
| `turnModel.id` | The model picked for the turn. For Claude this can be an alias such as `claude:opus`. |
| `turnModel.resolvedId` | The concrete model Claude Code reported, such as `claude:claude-opus-5-5`. Statistics group by it when present. |
| `turnModel.resolvedFrom` | Only on backfilled turns: `log` (read from Claude Code's session log) or `name` (inferred from a saved name with a version, such as `Opus 5.5`). |
| `subagentMetrics` | What the turn's subagents used, one entry of token counts per model. `turnMetrics` never includes it. |
| `turnMetricsFrom` | `log` on turns whose usage the backfill corrected. |
| `turnMetrics.firstTokenMs` | The wait from sending the prompt to the model's first output, thinking included. |
| `turnMetrics.timedOutputTokens`, `turnMetrics.timedOutputMs` | The output tokens whose writing could be timed, and how long the model took to write them. Their ratio is the output speed. |

A turn that is steered, or woken by a background task, gets several `result`
messages from Claude Code. Each one's `usage` covers only the calls since the
previous result, so Natsu adds them up. `total_cost_usd` and `modelUsage` are
running totals and must not be added.

Codex repeats the usage of a thread's last call when the thread is resumed, so
only reports of the turn that is running count. Codex turns saved by earlier
builds can include that one extra call.

Antigravity's `gemini-helium` is also an alias, but its protocol never names
the model behind it. Only agy's unpublished conversation files do, so those
turns keep the picked id.

## Output speed

A turn's duration includes tools, commands, approvals and background waits, so
dividing its output by it says little about the model. Speed therefore counts
only the model calls whose output could be timed from first to last token
(`crates/natsu-core/src/provider/timing.rs`). The wait for the first token is
shown on its own.

| Provider | A call's time |
| --- | --- |
| Claude | From the first `content_block_start` to `message_delta`, which also gives the call's tokens. |
| Codex | From the first reasoning or message item to its end or the start of the first tool, by Codex's own timestamps. Calls that write a patch or a plan or search the web are left out: those items start before they are written. |
| Pi, OMP | From the first `message_update` that carries output to the last. |
| OpenCode | From the first part of a message to its last text or tool start. |
| Antigravity | agy's conversation files, field `1.12` of a generation. The schema is unpublished; the meaning is inferred from the values. |
| Other ACP agents | Unknown, as they report no usage per call. Only the first token is timed. |

Calls shorter than 250 ms (1 s for Codex) arrive in one piece and are left out,
as are calls that billed thinking without showing it. A turn without any timed
call has no speed, and the model table and the efficiency chart leave it out.

Remote hosts measure both figures themselves, by the same rules
(`host/shared/integrations/harness/core/outputTiming.ts`), and send them with
the turn. A host from before this change sends neither.

Turns saved by earlier builds have no timing, and their logs do not hold it.
Antigravity's do: those turns gain their speed when the chat is opened, and it
is saved with the chat's next turn.

## Subagents

Tokens and cost of `subagentMetrics` count under the model the subagent ran,
not the turn's. They do not make another turn and leave its speed alone, so a
model that only subagents used shows no turns.

| Provider | Source |
| --- | --- |
| Claude | The logs in `projects/<project>/<session>/subagents`, read when the turn ends (`crates/natsu-core/src/usage/subagents.rs`). The stream has no figures for one turn's subagents. |
| Codex | `thread/tokenUsage/updated` of the child threads. |
| OpenCode | The assistant messages of the child sessions. |

Other providers report no usage of their subagents. A subagent that still runs
after its turn was stopped is counted only up to the stop. Helper calls such as
titles, commit messages and `/btw` are not saved with any turn.

## Rates

Rates are typed per model in **Estimate missing costs**. A model without its
own rate uses the one saved for its alias, so a rate entered for `claude:opus`
still prices Opus 5.5 and 5.6. Cache reads and writes have their own rates;
left blank, they follow the input rate at the vendor's usual discount
(`crates/natsu-core/src/usage/statistics/cache.rs`), which the field shows as
its placeholder. Claude's main conversation writes one-hour caches and its
subagents five-minute ones, so a blank write rate prices each accordingly.

**Turn cost** prices every input token at the input rate. Right-click its tile
for **Actual cost**, which uses the cache rates; right-click **Cache hit rate**
for the difference between the two, **Cache savings**.

## Backfill earlier turns

`scripts/backfill-usage-models.mjs` fills `resolvedId` for turns saved before
it existed, restores Claude usage that kept only the last result and adds what
Claude's subagents used. It needs Node.js 24 and Claude Code's logs, which
Claude Code deletes over time.

1. See what would change. This only reads:

   ```sh
   node scripts/backfill-usage-models.mjs --logs PATH_TO_LOGS
   ```

   `--logs` can be repeated; the default is `~/.claude/projects`. `--db` names
   another database.
2. Quit Natsu. An open Natsu keeps conversations in memory and would refuse to
   save the changed ones, so `--apply` stops while it runs.
3. Run the same command with `--apply`. It first copies the database to
   `natsu.db.before-usage-backfill-<time>` beside it, or in `--backup DIR`, and
   saves everything or nothing. The drive needs free space for the copy and
   about as much again for the changes.

Running it again changes nothing. A turn whose model is in neither the log nor
its name, and usage that is not exactly the end of the logged turn, stay as
they were saved. To undo, quit Natsu and put the copy back as `natsu.db`,
removing `natsu.db-wal` and `natsu.db-shm`.
