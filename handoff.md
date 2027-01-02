# Project Handoff: Natsu (Multi-Agent CLI Workbench)

For #591, use **Continue in Terminal** on an idle local Claude Code or Codex chat. Exit the CLI, then choose **Return to Natsu** from the original chat tab or composer menu. Closing a pane or restarting does not release control. The database retains the lease until the recorded PID has exited and the account, native ID and working directory match. An interrupted launch with no recorded PID requires manual investigation. No command is replayed on restart. Use a directly executable CLI (on Windows an .exe). The CLI uses its own permission settings. Plan and read-only sessions are blocked. Codex requires `resume --no-daemon` so the TUI cannot leave its writer in the shared app server. A held Codex thread lock prevents switching. Editing a sent message is unavailable after return because rewinding could remove turns only the CLI knows about.

The temporary preview shows appended user and assistant text only. It does not import turns, tool activity, attachments or usage into chat history. Changed prefixes, incomplete records and deltas over 1 MiB cannot be previewed. Check the native log for full history. **Fork to Terminal** uses the latest verified Codex reply and shares files. Claude forks must first obtain an independent native ID through a successful send in Natsu. Exercise the terminal_control and continue_in_terminal tests with isolated accounts.

Android [settings persistence](docs/android-mesh-sync.md#local-state-and-limits) scopes new-session defaults to a pairing. Exercise both a restored pairing and a different computer when changing the migration or retry path.

**GPUI is the only desktop app.** The Tauri app was removed in December 2026, ahead of M5 sign-off; its last version is at the tag `tauri-final`. M5 acceptance is still open and there is no fallback app. See the [desktop policy](AGENTS.md#desktop-policy-gpui-only). Older sections below still describe work done while both apps existed.

The [Windows dictation trial](docs/native/voice-prototype.md) for #257 is opt-in. Chat and Mono share `conversation/voice.rs` and reuse a single idle recognizer after finalization. The idle worker exits after ten minutes or under memory pressure. Settings → Chat supports upstream download, offline import, global and project vocabulary and opt-in local term extraction. Test the provisional X-ASR engine with synthetic input in automation. Personal dictation, Windows device behavior and distribution remain open for owner review.

The session draft list extends `/draft` (#502 discussion). The message bubble shows the latest draft. Expand Drafts above the composer to restore, send or discard by ID. Restoring over nonempty input saves that input first. Check a busy turn, an unavailable attachment, reopening a long session and sending one of multiple drafts. Test older hosts separately because they may clear their single draft on an ordinary send. A host with `sessions.multiDraft` keeps unselected drafts across sends and compaction. The GPUI tests use a loopback host fixture.

[Android conversation loading and Mesh recovery](docs/android-mesh-sync.md) covers the [#517](https://github.com/ChenRuoT/natsu/issues/517) changes to mobile, GPUI and natsu-host. The phone reads a recent window while restoring its cache, verifies it against the visible conversation and can recover independently of the drawer. Record physical LAN and cellular Tailscale checks in the epic. Keep emulator timings separate from device acceptance.

For [#551](https://github.com/ChenRuoT/natsu/issues/551), the [project read protocol](docs/android-mesh-sync.md#shared-project-read-progress) makes each execution owner responsible for shared read state. Test a background desktop, a phone reading older messages and a delayed receipt after another reply. Keep pending decisions discoverable independently of read progress.

The [Android native build](mobile/README.md) supports Windows NDK wrappers and an optional single ABI. Use `npm --prefix mobile run native:android -- --abi arm64-v8a` or omit the ABI for the full build. The 64-bit Rust JNI library uses 16 KiB ELF alignment. Check the final APK on both page sizes because it also includes third-party libraries.

The [Natsu issue roadmap](docs/native/issue-roadmap-2026-12-12.md) covers all 63 open issues as of 2026-12-20. PRs #151 and #152 closed #81 and #82. Keep their installed-app checks under #77. An isolated Rust probe reproduced the reversed Chinese cancel index in #141. Fix it first, then guard file discard (#142) and note deletion (#143). Use disposable data for UI tests. Discuss paired-client visual tabs (#150) before implementation. Hold PR #134 until onboarding persistence expectations and failing GPUI checks are resolved. Check PR #138 visually on Windows for #133 and verify #137 separately. PRs #123–#126 and #128 landed on main, closing #91, #119, #122, #76, #48, #49 and #73. Amadeus will verify #43. The owner confirmed #44 and partially tested #55. Close #44 next round and #55 after acceptance. Confirm Swarm proposal rendering (#121) and the scope of draft PRs #95–#97 before implementation proceeds. Hold #50, #57, #64 and #74.

The GPUI file pane previews PDF, DOCX and binary Word 97–2003 DOC snapshots. See [document previews](docs/native/document-preview.md) for layout limits, worker isolation and manual checks. Run the `document_preview`, `image_lightbox`, `file_editor::`, `files::document::` and `image_annotation::` filters and the GPUI i18n coverage test. Cross-platform visual checks remain open.

Start with the [Windows M5 upgrade checks](docs/native/verification.md). The app removes verified legacy credential hard links and keeps private Mono rollouts. File-backed login in an existing private home requires Windows file symlink permission. The isolated Codex CLI test covers saving file credentials. Interactive OAuth refresh and continuing a real Tauri Mono still need an upgrade run.

GPUI workspace changes (#48, #49, #73) add a collapsible global pin list and three sidebar tab policies under Settings → General. New tabs remain the default. Smart reuse keeps a preview on double-click or input without persisting unsent text. Use a chat’s context menu to open it beside the current chat or move it into a separate window. Closing a secondary window returns its tabs to the main window. Before release, verify dragging between displays with different scaling, notification focus, and restoring after a monitor is disconnected.

The [workspace preview data](docs/native/workspace-intent.md#workspace-preview-data) for #403 phase 5 is ready for #90 planning. Start at `Shell::workspace_map`. The map, search, navigation and visual acceptance belong to #90. Run the `workspace_map`, `checkout_discovery` and `workspace_move` filters. The Windows GPUI trial with a real Codex session exposed a missing approval-resolution event. Recheck supervised MCP approvals when changing provider controls, as an unresolved request must hold the transfer even after a successful model response.

[Workspace intent](docs/native/workspace-intent.md) (#403 phase 3) gives local Git turns a separate Workspace MCP and CLI. Test with `workspace_bridge`, `workspace_mcp`, `checkout_ownership` and `store::teams::`. The native card can record a temporary visit, start a linked draft, authorize a future move or dismiss it. Phase 4 holds the queue during handoff and revalidates the recorded caller, live reservations, target, access and checkpoints. The next provider starts a new thread in the target with explicit prior context. A blocked move leaves the binding intact. Inspect the reason before dismissing or opening a linked draft. Test with `workspace_move` and `checkpoint::tests::`. Temporary work outside the execution directory has no automatic checkpoint coverage.

Local worktree discovery (#403 phase 2) keeps execution ownership separate from sidebar selection. Session previews show live and first-observed checkout information and up to three recent temporary checkouts. Older history remains unknown until an execution is observed, and earlier turns retain that uncertainty. A missing or replaced checkout cannot resume a bound session. External moves update the inventory only. Test with `checkout_discovery`, `checkout_activity`, `checkout_ownership`, `inventory_tracks` and `file_provenance`. Session migration and the workspace map remain separate.

## 1. Project Context & Background
- **Repository Path**: `E:\natsu`
- **GitHub Remote (`origin`)**: `https://github.com/ChenRuoT/natsu` (Independent open-source repository)
- **Upstream Remote (`upstream`)**: `https://github.com/hardbeat920/monocode`
- **Origin & License**: `Natsu` is an independent continuation and enhanced fork based on `hardbeat920/monocode` under the **MIT License**.
- **Target OS / Primary Environment**: Windows 11 (Developer machine), with cross-platform build compatibility preserved where applicable.
- **Antigravity provider**: Host and GPUI launch `agy acp`. Sign in with `agy acp --login` on the machine running the CLI. GPUI (`crates/natsu-core/src/usage/antigravity.rs`, `crates/natsu-gpui/src/usage_footer.rs`) queries local quota with the same `agy` binary (GPUI live check pending). See [provider setup](docs/providers.md).
- **DeepSeek Harness provider (`dsh`)**: the remote host, GPUI (`Kind::Dsh`) and mobile, through `dsh --profile acp`; dsh owns the DeepSeek key. The mark is Hugeicons' DeepSeek whale until the official SVG can be added. See [DeepSeek Harness design and roadmap](docs/deepseek-harness.md).

## 2. Git Workflow & Compliance Rules (STRICT)
1. **Preserve History**: Never squash, rebase away, or alter existing upstream commit history or contributor metadata.
2. **Branching Strategy**:
   - Keep `main` synced with clean milestones or upstream merges.
   - Perform feature development or large refactors on dedicated feature branches (e.g., `feat/rebrand-natsu`, `feat/worktree-hooks`) and merge back cleanly.
3. **MIT License Compliance**:
   - Do **NOT** delete or overwrite `Copyright (c) ... hardbeat920` in `LICENSE` or source file headers.
   - Append `Copyright (c) 2026 ChenRuoT` in `LICENSE` while keeping original copyright notices intact.
   - Do **NOT** bundle third-party proprietary CLI binaries (e.g., `claude`, `codex`, `gemini`) into the installer; rely on local system `PATH` or user-configured binary paths.

## 3. Immediate Phase 1 Objective: Audit & Rebranding (`monocode` -> `natsu`)
Before adding new features, we need to decouple `Natsu` from `MonoCode` at the OS, filesystem, and build levels so both apps can coexist on the same machine without config or process conflicts.

### Step 1: Codebase Architecture Audit (Read-Only First)
Scan the repository and map out the exact file paths responsible for:
1. **App Metadata & Build Config**: `package.json`, `Cargo.toml`, `tauri.conf.json` (or Electron/Vite equivalents), installer/updater endpoints, and window titles.
2. **Local Storage & Data Paths**: Where the app stores SQLite databases, session logs, settings JSON, or cache directories (e.g., `~/.monocode`, `%APPDATA%\monocode`, `LocalAppData`).
3. **Process & PTY Spawning**: Backend code handling terminal/ConPTY creation, CLI agent invocation, and environment variable injection.
4. **Git Worktree Management**: Backend logic creating, listing, diffing, and cleaning up Git worktrees.

### Step 2: Rebranding & Data Isolation Plan (In Progress on `feat/rebrand-natsu`)
Rebranding and isolation executed on branch `feat/rebrand-natsu`:
- **Product Name & Crates**: `Natsu` (`natsu-desktop`, `natsu` / `natsu_lib`), `Natsu Native` (`crates/natsu-core`, `crates/natsu-gpui`), `natsu-mobile-link` (`crates/mobile-link`, `mobile/modules/natsu-link`), `natsu-host`.
- **Bundle Identifiers**: `com.chenruot.natsu` (Tauri), `com.chenruot.natsu.gpui` / `.mono-chat` / `.quick-composer` (GPUI), `com.chenruot.natsu-mobile` (iOS), `com.chenruot.natsumobile` (Android).
- **Data Directory & Protocol Isolation**: `com.chenruot.natsu/natsu.db`, `Natsu Development/natsu.db`, `~/.natsu-host`, `natsu.*` / `natsu:` `localStorage`, `NATSU_*` env vars, `natsuartifact:` / `natsu://pair` schemes, `natsu/*` worktrees, `refs/natsu/checkpoints/...`.
- **License & README**: `LICENSE` preserves `Copyright (c) 2026 Nick` and appends `Copyright (c) 2026 ChenRuoT`; `README.md` replaced with Natsu overview and `hardbeat920/monocode` attribution.
- **CI/CD Cleanup**: `native-release.yml` (`workflow_dispatch` only) is the only release workflow; `ci.yml` covers `host/`, `mobile/` and the phone link crates, `native.yml` the desktop. The Tauri jobs and `release.yml` were removed on 2026-12-25.
- **Visual Identity**: Endless Summer hydrangea icon (`assets/brand/`, story in `docs/brand.md`); GPUI and mobile icon rasters regenerated by `assets/brand/tools/build_assets.py`. `assets/desktop/Assets.car` is compiled from `AppIcon.icon` by `scripts/compile-macos-icon.sh` in the macOS release jobs (and checked, with an uploaded artifact, in CI), so no local Mac is needed.
## 4. Roadmap (Subsequent Phases - Do Not Implement Yet)
Once Phase 1 builds and passes smoke tests cleanly, future tasks will include:
- **Worktree Lifecycle Hooks**: Auto-executing setup commands (e.g., symlinking `node_modules`, copying `.env`) when spinning up a new agent worktree.
- **Windows ConPTY & Wrapper Improvements**: Better handling of `.cmd` / `.ps1` / custom wrapper scripts and proxy/env overrides per agent profile.
- **UI & Keybinding Customizations**: Layout refinements and custom prompt/agent presets.

## 5. First Action Required From Agent
1. Inspect the directory tree and core config files in `E:\natsu`.
2. Output a concise **Architecture & Rebranding Checklist** listing every file that contains `monocode` references (distinguishing between functional identifiers/paths vs. historical attribution comments).
3. Wait for confirmation before modifying files or creating the `feat/rebrand-natsu` branch.

## Swarm exploration

`/swarm` is an independent feature beside the Orchestrator (`natsu swarm` control client; code in `crates/natsu-core/src/swarm/`, `crates/natsu-core/src/control/`, `crates/natsu-core/src/store/teams.rs`, `crates/natsu-core/src/checkpoint/worker.rs`, and `crates/natsu-gpui/src/swarm/`). The plan card becomes the live board; every swarm is saved in the `swarm_runs` table by id (the plan block id) and lead, and members read the full board from a file. Design: the host keeps boundaries only, and a member's final reply is its post. A ready plan starts without confirmation when the lead is in Full access, or in Auto with worktree isolation (`startsWithoutConfirmation` in `plan.ts`); other modes, and Auto in a shared folder, wait for **Start swarm**. In the + menu Swarm has a green honeycomb icon and a `WIP` tag. See [Swarm](docs/swarm.md) and [Swarm UI](docs/swarm-design.md).

## Current State & Next Steps (GPUI Migration M4, 2026-12-10)

- **Branch & status**: All M4 code is merged on `feat/gpui-m4` (15 commits up to `a438a72a` from `origin/main`; the ACP/OMP idle-timeout fix was already merged on `main` via PR #34). See [GPUI Migration Roadmap](docs/native/gpui-migration-roadmap.md) for the full M0–M5 tracker.
- **Landed in M4**:
  - Shared-DB idempotent schema ensure, Swarm store (`swarm_runs`), `orchestration_workers`/`orchestration_sidebar` indexing, and session delete cascade (`crates/natsu-core/src/store/teams.rs`), plus the restart worker-listing and sidecar delete fixes.
  - Worker checkpointing and seeded worktrees (`crates/natsu-core/src/checkpoint/worker.rs`, `git::create_seeded_worktree`).
  - Antigravity local quota (`crates/natsu-core/src/usage/antigravity.rs`, `usage_footer.rs`).
  - Worktree spawn/removal reservations (`crates/natsu-core/src/worktree_management/lifecycle.rs`) and crash-safe removal journal with startup reconciliation (`crates/natsu-core/src/store/worktree_removals.rs`).
  - `natsu_core::swarm` domain + synchronous `SwarmEngine`, loopback control bridge + `natsu swarm` CLI/MCP (`crates/natsu-core/src/control/`), GPUI `/swarm` mode, `SwarmCard`, `SwarmBoard`, `NativeHost`, sidebar summary, preferences, `zh-CN` entries (`crates/natsu-gpui/src/swarm/`), and `shell.rs` slimming (`window_lifecycle.rs`, `shortcuts.rs`, `notifications.rs`).
- **Verification & known gaps**:
  - Per-member narrow Windows unit tests, `i18n_coverage`, `cargo fmt --check`, and `cargo clippy --all-targets -- -D warnings` passed, and the full `npm run native:check` passed on Windows 11 (2026-12-10). macOS/Linux builds and manual Windows 11 UI checks have not been run yet.
  - GPUI observes structured writes during turns (#69). The local turn runner also registers the actual checkout with `authorize_turn` until its final checkpoint (#64), so a merge cannot race another session writing to the same checkout. A worker's role alone does not enforce a read-only sandbox.
  - Known gaps: lead Stop pauses rather than stopping the swarm, UI session deletion syncs on a 30 s timer, queued member follow-ups bypass refusal, `context_percent` is not reported, and macOS/Linux have not been compiled.
- **Next steps**:
  1. Push `feat/gpui-m4` to verify macOS and Linux CI (Windows `npm run native:check` already passes).
  2. Complete the M4 manual Windows 11 checklist in [docs/native/gpui-migration-roadmap.md](docs/native/gpui-migration-roadmap.md) (shared `natsu.db` alternation with Tauri, live `/swarm` run with out-of-scope write refusal, Antigravity quota footer, and worktree removal guard while a session runs).
  3. Resolve any issues found during manual verification and decide which known M4 gaps to fix before merging `feat/gpui-m4` vs. tracking into M5.
  4. Move to **M5**: end-to-end provider regression, NSIS/macOS/Linux packaging and auto-update verification, brand cleanup, 1–2 week dogfooding, and production cutover.
