# Workspace intent for local Git sessions

A session can work in several checkouts. A request to use one temporarily records activity in the current turn. Temporary activity leaves execution in place. An authorized move takes effect between turns after the provider and the previous checkpoint have finished.

## Asking from the composer

Submit an explicit directive on the first line of a new local message. Instructions for the work may follow on later lines.

- `/workspace temporary feature` records a visit to the checkout on `feature`.
- `/workspace move feature` authorizes a future move to the unique checkout on `feature`.
- `/workspace linked feature` allows a separate linked draft in that checkout.
- `/workspace create move topic` allows creation from the execution HEAD and a future move there. Replace `move` with `temporary` or `linked` for the other actions.

The model must request the matching operation. A directive grants it once in this turn. A whole message of the form “Create topic and continue implementing this feature there.” or “创建工作树 topic 并在那里继续开发” also supplies the create-and-move instruction. Other prose, automation, queued messages, delegated prompts and tool arguments cannot supply a grant. An ordinary user can decide a proposal on the conversation card. Choosing an action on a creation proposal also authorizes creating the displayed branch. A linked draft inherits the caller’s harness, account, model and access mode. It starts with no submitted prompt or Operator grant.

## Calling the tools

Local Git turns, including delegated conversations, get a private loopback capability. Codex, Claude and supported ACP adapters receive `natsu_workspace` through per-process configuration. For harnesses with shell access and the turn environment, use `natsu-gpui workspace help` and `natsu-gpui workspace workspace_context`. On Windows PowerShell, pipe the GUI executable’s output to `Out-String`. The `workspace-mcp` entry point speaks JSON-RPC over stdio. Neither entry point creates a capability. Remote, Mono and text-only runs do not receive this listener.

1. Call `workspace_context` for the execution root, checkout identity, branch, HEAD, allowed actions and any outstanding decision. Use `workspace_list` to obtain a current target token.
2. Call `workspace_resolve` with `path` and an optional `target`. It returns provenance and location without file contents. Relative paths default to the execution directory.
3. Use `workspace_use_temporarily`, `workspace_propose_move` or `workspace_start_linked` with `target` and `requestId`. Temporary use of an existing checkout only records metadata. Pass its directory explicitly in subsequent tools, subject to the harness permissions.
4. Use `workspace_create_and_focus` with `branch`, `intent` (`temporary`, `move` or `linked`), and `requestId`. Only approved creation invokes the normal Git creation path with its existing setup permissions. Listing and resolving never run setup.
5. For CLI arguments use `--json` followed by a single JSON object. Choose a unique request ID of 1–96 ASCII letters, digits, underscores or hyphens. Retry an uncertain call in the same turn with identical arguments and ID. Never print capability variables.

## Boundaries and recovery

Only the running provider turn can dispatch model requests. Plan, read-only and reserved worker turns have read access only. A missing reservation service disables writes. The dispatcher rechecks the project, caller, access, current inventory and checkout reservations. Tokens expire on a new turn or a change of checkout identity, path, HEAD or branch. Ordinary sessions receive no app capability.

The native `workspace_intents` table records the request, source, target, turn and decision separately from chat settings. One unresolved decision is shown at a time. Dismiss an obsolete decision before asking again. Interrupted effects stay marked `applying` for manual inspection. A failure after Git creation may leave the new checkout on disk. Verify it before requesting another.

## Moving and returning

A move waits for a successful turn with no unresolved tools, background tasks, approvals or questions. The runtime records completion in `workspace_boundaries` after saving the final receipt and finishing the checkpoint. Stopping the turn or dismissing the authorization prevents a transfer. A missing completion record, including an older authorization without a recorded boundary, requires a new decision.

The native conversation checks the source and destination against Git again and holds process reservations during the update. A different target HEAD, branch, checkout identity or caller permission blocks the move. The queue shows the intended destination and stays held during the decision. Check the current directory before resuming after a failure. When the target is still valid, a linked draft is available as a separate action.

The same visible session keeps its transcript, queue and draft. SQLite changes the execution directory, primary ownership, provider resume ID, context usage and authorization together. The new provider thread receives the source and destination plus prior conversation context. This applies conservatively to all local providers. No branch switch, file transfer, setup or checkout deletion occurs when moving. Use the return action for a fresh decision to go back.

Review covers only the execution directory. The card lists observed checkouts outside that recording. Temporary activity does not grant permission to capture another checkout. Each execution directory retains its own pending Review, identified by the Git administrative directory when available. Open **Previous Review** for the last source. Undo is scoped to one recording and will refuse a cross-checkout restore. The original checkpoint layout remains readable. An old recording that predates checkout identities lacks the same replacement detection.

## Workspace preview data

For a local project, call `Shell::workspace_map` on demand and await its task. It snapshots existing live editors and the last discovery result. The background task reads `Store::workspace_summaries` in a single transaction, releases the database lock and calls `Summaries::project`. A storage error propagates to the caller. Preview never selects a checkout or materializes a conversation. The picker, map layout, filtering and navigation belong to #90.

- Each entry has one session ID. A loaded editor supplies the current title, model when known, configured execution folder and activity. No live state means activity is unknown. Saved archives are included even when hidden by sidebar filters.
- Join `Location::Current` to `Checkout.current.id`. The counts split archived and unarchived primary sessions. Only a blank composer without history can take its destination from a verified folder alone. The most specific matching checkout must also match the nearest Git marker. A recorded identity survives a worktree move, even if the configured execution folder has become stale.
- Keep `saved_branch`, the recorded observation and the current branch distinct. A current checkout without a branch carries its detached HEAD. The recent temporary list has at most three entries under normal recording. Promotion removes the promoted checkout from that list. Its old turn receipts remain in the transcript and are outside this query.
- Group removed identities separately. A missing registered path or unavailable Git inventory means **unavailable**. Older chats without ownership remain **unknown**. A verified checkout with both counts zero is **empty**. With no inventory the preview can only scope sessions to the requested project folder. Refresh from the next discovery result.
- Archive search in #90 can use entry titles, paths, model and branch fields. Opening or restoring a chat requires an explicit user action.

### Regression checks

Run `node scripts/build-native.mjs test core gpui -- workspace_map workspace_move checkout_discovery workspace_mcp` from the repository root. The archive fixture deliberately fails SQL reads of its history column. The lifecycle test uses a disposable Git repository and SQLite file, a real Workspace listener, a simulated Codex server process and independent Review recordings. It checks each transition through removal and same-path recreation, including a separate archived session owned by the old checkout.

For authorized end-to-end checks, use a disposable development database and distinct contents at the same relative path in two test checkouts. In a supervised ordinary session, have the provider list and temporarily use the second checkout and propose a move. Confirm that successful tool approvals still leave the original binding in place. Choose **Move this session**, quit the process, reopen the database and request a relative file operation without specifying a directory. Verify the earlier context, actual bytes and Review. Return through the native card, follow the old link, then remove and recreate the disposable checkout on the same branch. The old link and recording must refuse the replacement.
