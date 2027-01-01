# Android conversation loading and Mesh recovery

[Android reliability epic #517](https://github.com/ChenRuoT/natsu/issues/517) tracks device acceptance. This page describes the Android client in `mobile/`, the GPUI phone server and direct natsu-host connections. The iOS native transcript has its own stream and rendering code.

## Why the drawer can lead the open chat

The foreground workspace poll and the open conversation use separate requests. [ConnectionProvider](../mobile/src/features/connection/ConnectionProvider.tsx) schedules another `workspace.list` five seconds after a poll finishes and asks again on foreground. That list contains summaries. An open transcript uses `conversation.watch` over QUIC. A summary can advance while a silent or lost watch leaves the previous reply on screen. Heartbeats prove that a stream can exchange traffic. They give no indication of which turn is rendered.

A separate rendering problem can look similar. The Host can deliver a history page promptly while the Android text renderer is busy laying out thousands of nested spans. Record the times of the request, frame, first layout and confirmation separately. Do not infer radio or Tailscale latency from the time a screenshot takes to change.

## What should happen on open

1. The focused route owns the watch. Android starts a session read on focus and yields one frame to navigation before laying out the transcript. A pushed session covers its Mono, and dismissing it restores the parent. Backgrounding ends the JS watch. A returning screen gets a fresh window. Late callbacks and handles have to match the viewer, pairing and reset generation.
2. Show a retained window if available. Start the KV read and the live watch independently. A storage result can only fill a still-empty viewer before an authoritative snapshot. A pending workspace selection keeps first-run setup hidden until it resolves. Cached content remains visibly unconfirmed.
3. Ask for the latest three turns. The oldest loaded row is a paging anchor, so reopening with it as a resume token can return the whole intervening history. Request earlier turns explicitly with `conversation.older` in pages of 20. Keep pages joined by IDs and discard a stale response if its anchor or generation has changed.
4. [watchRecovery](../mobile/src/features/workspace/watchRecovery.ts) gives the first snapshot two seconds. A changed catalog hint normally gets a 900 ms grace period. If a matching frame has already arrived, keep the watch. Otherwise start one independent read. Both intervals are thresholds for starting work. They do not bound network completion.
5. A successful repair installs a new baseline and replaces the old patch stream. Reject a late read or regressing Host revision. A healthy idle stream needs no periodic transcript reads. Transient read failures have two automatic retries after 3 and 9 seconds. A refused read waits for explicit action or new evidence. A matching preview cannot restore a closed stream.
6. Only a confirmed, visible Mono tail can consume a read marker. Check route focus, drawer state, scroll position and preview. Android leaves a reader in history when another device starts a turn. A local send or a tap on the jump control brings the reply back into view.

## Android keyboard and transcript visibility

The keyboard controller drives animation. On resume, window focus or geometry changes, a new scene and the end of a transition, the active frame verifies its position against [Android IME insets](https://developer.android.com/develop/ui/views/layout/sw-keyboard). A delayed check at animation start also covers an interrupted close. Read the current focused view's ID and the edge-to-edge bottom inset on the main thread. A keyboard that covers no bottom area needs no translation. Older native builds can omit this sample.

Ignore readings overtaken by another route, a blur or fresh motion. The transcript reserves the composer's growth once. Only restore the end after a keyboard transition if the reader was already there and did not drag. A read receipt must wait for the measurement and exclude the keyboard's additional cover as well as the composer.

When reproducing an interruption, use synthetic chats. Record an anonymous per-mount counter, lifecycle and geometry events, focused view tag, IME visibility and bottom inset, composer translation and last reply bounds. Compare open, Back, Home and resume, rotation and history reading. Never include typed content, pairing links or workspace paths in a trace.

## Actions during a turn

`conversation.read` and live watch frames can include `followUp` for the current `runId`. A direct Host reports `wait`. GPUI can report `queue`, `steer` (try steering, with a queue fallback) or `switch` (a pending Mono Agent change can interrupt the turn). A mode-only update retains the transcript baseline. Never carry a mode from one run to another. Older owners may omit this field.

Bind an in-conversation Stop to the connected owner, focused conversation and displayed run ID. If the named run has changed, refuse locally. The owner checks the ID again. Keep Stop pending through command acceptance until the owner reports the end or replacement of the run. A rejection releases the pending state for retry.

## Shared project read progress

Each execution owner keeps one unread reply per session for the same user across the desktop and paired phones. A GPUI database and a natsu-host environment are independent owners. The existing single-owner pairing model has no global account or cloud read log. Mono's device-specific mark-unread action stays separate.

Existing conversations start without a marker. The first new settled assistant text creates one. A later reply replaces it. Sending a message, working on tools, reading summaries and receiving a notification leave it alone. Request state remains independent. GPUI saves a random identity on the turn receipt and its current unread identity in the native settings sidecar. The direct Host uses the saved assistant block ID and carries it in the session header and summary.

`workspace.list` includes `unreadSessions` across all visible sessions of each supported project before recent-page trimming. Both list methods carry the session's `unreadReplyId` or null. An absent project count means unsupported. For a settled GPUI text item match `replyId`, for natsu-host match the text item's own `id`. A client must confirm the current conversation, the exact rendered text and the foreground tail before sending `conversation.markRead` with `conversationId` and `replyId`. A GPUI client connected to a remote Host uses `sessions.markRead` with the host project and session IDs. The owner compares the current identity before clearing. A duplicate or superseded receipt is a no-op. No transcript text is sent in a receipt.

## Protocol compatibility

- [GPUI](../crates/natsu-gpui/src/shell/mobile_host.rs) and [natsu-host](../host/mobile.ts) accept a bounded `tail` on `conversation.read`. A compact request returns turns plus control state and an empty legacy `messages` array. Omitting the parameter preserves the existing payload for older clients. An older peer can ignore the parameter. Upgrading just the phone cannot reduce that peer's serialized response. When an older build returns 30 turns with an `older` flag, Android keeps the requested three and pages back from their first ID. The flag can be false when all 30 turns fit on the peer. The phone still has earlier turns to fetch. A peer that supplies only messages may have no paging API, so keep that response intact.
- The direct Host supplies a per-session revision on list, read and watch paths. Use comparable revisions when available. GPUI timestamps only indicate equality or change. A timestamp alone cannot safely order edits, resets and reopens.
- Recovery reads never resend a user command. Keep the command ID and consult `command.status` for uncertain outcomes. Keep Stop bound to the active run. Do not display actionable questions or approvals from an unconfirmed cached transcript.
- Active project lists refresh when matching catalog IDs or order change, and when a covered list becomes visible again. A catalog only carries recent rows plus selected active items. Resolve list membership through `sessions.list`. A stream progress tick alone should not reload the page.

## Local state and limits

Android transcript links keep the literal address for copying. Only validated HTTP(S) destinations leave the app. Project paths use the existing file reader and the conversation's checkout. For the native selection guard, rebuild the Android app. The optional `NatsuLink.hasTextSelection` checks the pointer-down timestamp against the latest contact that began in selectable text with a selection. It reads no text and ignores the composer. Older clients retain the long-press and movement guards.

Model and access defaults are local to the phone and scoped by the paired computer's fingerprint plus the device ID it issued. On upgrade, only an unambiguous existing pairing inherits the older device-ID-only record. Phone-wide layout, language, appearance and alert choices remain independent of pairing. Preference changes take effect in memory immediately. The client serializes writes per key and retains the most recent failure for retry in Settings. A choice which failed to persist can revert after restart.

- [WorkspaceProvider](../mobile/src/features/workspace/WorkspaceProvider.tsx) distinguishes a mounted reader from a focused watch. The last reader leaving releases paged history and retains at most three turns for each of 12 inactive chats in memory. Keeping every old page can put the required last row outside the initial render window and leave an otherwise confirmed transcript invisible. A covered parent keeps its pages.
- [turnCache](../mobile/src/features/workspace/turnCache.ts) uses Expo SQLite KV keys `natsu.mobile.<desktop fingerprint>.turns` and `natsu.mobile.<desktop fingerprint>.turns.<conversation id>`. Each pairing serializes writes. Keep at most 12 recent windows, at most three whole turns per window and at most 256 Ki UTF-16 code units of serialized JSON per window. Drop oversized whole turns. Pending local sends never enter this cache. A confirmed empty result removes cached text. Reset, delete and forgetting a pairing invalidate applicable entries.
- Android can keep an `older: true` hint with the cached turns. The earlier-history button occupies its usual space, disabled until a live response supplies a paging anchor. Existing array-only entries still load without a hint. A plain checking line fits below the header fade. Taller text or a retry button reserves extra space on its own screen.
- [Session lists](../mobile/src/features/sessions/useSessionPages.ts) keep up to eight recent queries per paired workspace, with at most 60 rows in each saved list. The open list owns its additional pages.
- [Composer drafts](../mobile/src/features/sessions/composerDrafts.ts) live in memory for existing Android conversations. They can include quoted text and attachments. Inactive entries share a limit of 12 drafts and 32 Mi UTF-16 code units. Closing the process or changing the paired workspace ends this retention. A new project prompt has no existing conversation ID.
- [Attachments](../mobile/src/features/sessions/attachments.ts) allow up to ten items. The Android document picker resolves a display name through the content provider and bounds file reads to 10 MiB per document. The combined Base64 budget is 24 MiB. Picking or removing an item should work while the native link is waiting for updates.

## Reproducing and checking a change

Use an isolated project and paired test peer with disposable conversations. Use a harmless test provider for decisions and sends. Do not put invitation links, pairing identities, addresses, message text, file contents, user database snapshots or raw logs in an issue.

Run focused regressions at the repository root with the matching installs in place.

```powershell
npx vitest run --config mobile/vitest.config.ts mobile/tests/ConnectionProvider.test.tsx mobile/tests/WorkspaceProvider.test.tsx mobile/tests/turnCache.test.ts mobile/tests/ProjectScreen.test.tsx mobile/tests/SessionScreen.test.tsx mobile/tests/Transcript.test.tsx mobile/tests/Composer.test.tsx mobile/tests/useSessionPages.test.tsx
```

Run the mobile typecheck and zero-warning lint in `mobile/`. The full CI job also covers mobile protocol round trips. For a transport or peer change check the matching Rust or Host jobs before shipping. Verify that the actual APK contains the native bridge for the phone ABI. A JS test does not exercise the Android picker, JNI, IME or QUIC.

| Exercise | Expected evidence |
| --- | --- |
| Cold open, warm reopen and a delayed KV read | Measure mount to the start of the reveal effect and mount to a confirmed snapshot. For user-visible timing, also record a screen capture and time the first readable frame. Record both on the same phone clock. Let a late disk result finish and check it cannot replace fresh text. |
| Sidebar advances without a frame | Let the watch go quiet while keeping heartbeats. Change the peer's answer. A changed catalog prompts one bounded repair. An unchanged idle catalog does not trigger a read loop. |
| Rapid navigation and app switching | Run 20 Mono → child → Back cycles. Publish to the parent after each return. Background for 2 s and 45 s with new work on the peer. Reopen to the latest answer with one current owner. |
| Reset or unpair | Reset a test Mono. Force-stop and relaunch with a silent peer. No old reply may flash. After forgetting a test pairing, its transcript and catalog cache must stay gone even if writes were pending. |
| Paging and streaming | Use a short four-turn chat, then at least 120 turns with long Markdown. Load two 20-turn pages, close, reopen and page again. Check that the first screen is visible and earlier history remains reachable. Read an earlier answer while the peer appends a prompt, then jump down during a stream. |
| Command uncertainty | Delay an accepted send past the peer deadline. Double-tap Send and a harmless approval. Confirm one provider action per command. Test a question and Stop while changing routes. Verify the target run and any unresolved receipt. |
| Files and controls | Exercise an idle watch and a stream while picking and removing a file and a photo. Try an oversized document and a provider with an opaque content URI. Open Changes during a stream. Check the latest line, input and action targets with a large font, keyboard, rotation, Back and TalkBack. |
| Pairing and lists | Refresh an active computer while entering an invalid second invitation. Cancel, switch computers, search the same project ID, change session order remotely and return from a child. Verify isolation, ordering and readable error messages. |

For physical sign-off, run the same build on LAN and with Wi-Fi disabled over cellular Tailscale. Record OS, app and peer versions, transport path if known, test sample count, and observed timing ranges. Test Wi-Fi handoff and a peer restart. A loopback emulator with injected delay and loss exercises recovery and command behavior. It cannot establish radio latency, OEM background limits, IME behavior on every phone or real VPN handoff. Keep the epic open until those checks are recorded.

## Related implementations

- [Alma Android agent loading](https://github.com/yetone/alma/blob/6cfdd3ed5e8d4f9bdc3d8f66b63d8a2ac68d1265/android-native/app/src/main/java/me/yetone/alma/agents/AgentsModel.kt#L2690-L2752) and [gap recovery](https://github.com/yetone/alma/blob/6cfdd3ed5e8d4f9bdc3d8f66b63d8a2ac68d1265/android-native/app/src/main/java/me/yetone/alma/chat/GapResync.kt#L13-L40) illustrate parallel cache and network restoration with a limited refresh rate.
- [Orca transcript cache](https://github.com/stablyai/orca/blob/f560b8e98299b5e3e1b1aada76912b246a8fb042/mobile/src/session/native-chat/transcript/persistence/mobile-native-chat-transcript-cache.ts#L10-L69) and [bounded encoding](https://github.com/stablyai/orca/blob/f560b8e98299b5e3e1b1aada76912b246a8fb042/mobile/src/session/native-chat/transcript/persistence/mobile-native-chat-transcript-encode.ts#L16-L65) separate a retained window from current stream state and bound its storage cost.
- [Happy Android message sync](https://github.com/slopus/happy/blob/14aae83d367762424b424b5055e24948fb0d039e/packages/happy-android/app/src/main/kotlin/com/slopus/happy/sync/MessageSync.kt#L112-L251) illustrates the distinction between preloading and actually viewing a conversation.
