# AGENTS.md — Natsu Development Entry Point

> Entry-point guide for AI coding agents and contributors working in `E:\natsu`.
> See [handoff.md](handoff.md) for current project handoff details and phased roadmap.

## Desktop policy: GPUI only

**The GPUI native app (`crates/natsu-gpui/`, `crates/natsu-core/`) is the only desktop app.** The former Tauri/React app was removed in December 2026 ([#239](https://github.com/ChenRuoT/natsu/issues/239)). Its last version is at the tag `tauri-final`; look there when a comment or an older document mentions `src/` or `src-tauri/`. Do not bring that code back.

What stays because users still upgrade from it: the import of its WebView preferences, the guard against running beside it (`instance.rs`), and the shared `natsu.db` format.

---

## 1. Project Identity & Origin
- **Project**: **Natsu** — Multi-Agent CLI Workbench (desktop workbench for orchestrating multiple CLI coding agents across Git worktrees, terminals, diffs, and remote hosts).
- **Origin & License**: Independent open-source continuation and fork of `hardbeat920/monocode` under the **MIT License**.
- **Remotes**:
  - `origin`: `https://github.com/ChenRuoT/natsu`
  - `upstream`: `https://github.com/hardbeat920/monocode`
- **Primary Development Environment**: Windows 11 (`x86_64-pc-windows-msvc`), preserving cross-platform compatibility (macOS / Linux) where applicable.
- **Rebrand Status (Phase 1 Step 2 on `feat/rebrand-natsu`)**: Package names, bundle IDs (`com.chenruot.natsu`, `com.chenruot.natsu.gpui`, `com.chenruot.natsu-mobile` for iOS, `com.chenruot.natsumobile` for Android), GPUI crate paths (`crates/natsu-core`, `crates/natsu-gpui`), data/storage directories (`natsu.db`, `~/.natsu-host`, `natsu.*`/`natsu:` `localStorage`), protocols (`natsuartifact:`, `natsu://pair`), worktree prefixes (`natsu/*`), `LICENSE` dual copyright, `README.md`, and `workflow_dispatch`-only release workflows are updated to **Natsu**. Internal `mono`/`monos` domain features remain preserved. Update this document whenever paths, crate names, or commands change.

---

## 2. Strict Git Workflow & Compliance Rules
1. **Preserve Upstream History**: Never squash, force-rewrite, or strip upstream commits or contributor metadata.
2. **Branching**:
   - Keep `main` clean (milestones or clean upstream merges).
   - Perform all features and refactors on dedicated branches (e.g., `feat/rebrand-natsu`, `feat/worktree-hooks`) and merge cleanly.
3. **MIT License & Third-Party Attribution**:
   - Never remove or overwrite `Copyright (c) 2026 Nick` in [LICENSE](LICENSE) or existing source copyright headers; append `Copyright (c) 2026 ChenRuoT` in `LICENSE`.
   - Preserve all third-party notices in [NOTICE](NOTICE) (`Zed Industries, Inc.`, `mermaid-rs-renderer`, `Hugeicons`, `Daniel Belyi`) and `vendor/*/LICENSE*`.
4. **No Proprietary Binary Bundling**:
   - Never bundle third-party proprietary CLI binaries (`claude`, `codex`, `gemini`, `cursor-agent`, etc.) into installers or repo assets. Always resolve from system `PATH` or user-configured binary paths.

---

## 3. Repository Architecture (3 Surfaces)

This repository houses **three** cooperating surfaces across **two separate Cargo workspaces** plus Node/Expo packages:

| Surface | Path(s) | Stack | Maturity / Role |
|---|---|---|---|
| **Desktop (GPUI Native)** | `crates/natsu-core/`, `crates/natsu-gpui/`, `vendor/gpui-pre*` | Pure Rust + GPUI (separate Cargo workspace) | **The only desktop app** (Windows 11 and macOS first, Linux second; in beta, [M5 checks](docs/native/verification.md) still open) |
| **Remote Host Daemon** | `host/` | Node.js 24+ + TypeScript + `node:sqlite` + esbuild | Headless HTTP/JSON RPC daemon (`127.0.0.1:3774`) for remote workspaces (no PTY; piped stdio) |
| **Mobile Companion & Link** | `mobile/`, `crates/mobile-link/` | Expo SDK 57 / React Native + Rust QUIC FFI (`UDP 38416`) | Mobile companion client (see [mobile/AGENTS.md](mobile/AGENTS.md) before touching `mobile/`) |

### Directory Map
- `crates/natsu-core/` — Shared Rust core for the GPUI frontend (store, providers, git/scm, remote, mobile, updater, desktop preferences).
- `crates/natsu-gpui/` — GPUI native desktop UI (separate `[workspace]` in `crates/natsu-gpui/Cargo.toml`).
- `crates/mobile-link/` — Shared Rust QUIC transport crate (`natsu-mobile-link`) used by `natsu-core`, `crates/natsu-host-link`, and `mobile/modules/natsu-link`.
- `crates/natsu-host-link/` — QUIC relay binary that lets phones reach `host/` directly (Natsu Mesh #190); it forwards authenticated frames to the host's loopback `/mobile` route.
- `host/` — Headless remote host (`cli.ts`, `server.ts`, `mobile.ts` + `mobile-link.ts` + `mobile-admin.ts` + `mobile-network.ts` + `mobile-project.ts` + `mobile-push.ts` (direct phone access), `service.ts`, `store.ts`, `owner.ts`, `engine.ts`, `process.ts`, `child-backend.ts`, `provider-guard.mjs`, `providers.ts`, `git-worktrees.ts`, `git-branches.ts`, `workspace.ts`, `workspace-commands.ts`, `windows.ts`, `windows-acl.ps1`). `host/shared/` holds the session, mobile and provider protocol modules the host is built on: `features/` by domain, and `integrations/harness/` with the provider-agnostic runtime (`core/`) and one adapter plus pure `*Protocol.ts` parser per CLI (`providers/`). Its unit tests run in parallel (`host/shared/vitest.config.ts`).
- `scripts/` — Build, dev, version bump, NSIS installer (`native-installer.nsi`), macOS/Linux packaging, and perf tools.
- `assets/brand/` — Natsu icon sources (hydrangea mark `natsu-mark.svg` + small/mono/tonal/plated variants), all generated by `assets/brand/tools/natsu_icon.py`; `tools/build_assets.py` regenerates every icon raster in `assets/desktop/`, `crates/natsu-gpui/assets/`, and `mobile/assets/` (see `assets/brand/README.md`); `assets/desktop/Assets.car` is compiled from `AppIcon.icon` by `scripts/compile-macos-icon.sh` in the macOS CI and release jobs. Brand story: `docs/brand.md`.
- `assets/desktop/` — Icons and macOS entitlements the GPUI build and packaging use.
- `tests/mobile/` — Round-trip test between `host/shared/` and the phone app; runs with the mobile suite.
- `vendor/` — Patched vendored crates (`gpui-pre*`). Keep changes minimal and documented.

---

## 4. Core Subsystems Quick Reference

### 4.1 Local Storage, State & IPC (Natsu Isolated Paths)

Mobile model and access defaults use the paired computer fingerprint and its device ID (`mobile/src/features/settings/modelStorage.ts`). Keep phone-wide settings independent, and see [local state and limits](docs/android-mesh-sync.md#local-state-and-limits) for upgrades and write failures.
- **SQLite & AppData**: `<app_data_dir>/com.chenruot.natsu/natsu.db` (`%APPDATA%\com.chenruot.natsu\natsu.db` on Windows), plus `mobile-access.json`, `provider-accounts/`, `codex-monos/`.
- **Windows Codex Mono credentials** are handled in `crates/natsu-core/src/mono/windows_auth.rs`. Keep `auth.json` and `.credentials.json` out of generic hard-linking. Verify upgrades per [M5](docs/native/verification.md).
- **Windows dictation trial (#257)** uses an explicitly configured Python worker embedded from `scripts/voice/worker.py`. See [setup and synthetic tests](docs/native/voice-prototype.md). The app retains one idle model for up to ten minutes, with no open microphone. Settings → Chat installs verified upstream weights via `scripts/voice/model.py`. Final-only rules live in `crates/natsu-gpui/src/dictation.rs`. Use `--check-voice` for cold and warm mock checks. Never open the microphone in automated tests. Keep model weights outside the repository.
- **GPUI Data**: Release uses the installed `natsu.db`, the same file the Tauri app used, + sidecar `<db>.gpui.sqlite3`; Dev uses `NATSU_NATIVE_DATA_DIR` or `<LOCALAPPDATA>/Natsu Development/natsu.db`.
- **Project read receipts** ([protocol](docs/android-mesh-sync.md#shared-project-read-progress)). GPUI records a settled reply's identity on its turn and stores `unread-reply:<session>` in native settings. A remote Host owns its own session markers. Only acknowledge a matching reply after foreground transcript display. Preserve the distinction between unsupported, read and awaiting user input.
- **Chat history** (`crates/natsu-core/src/store/shared/{index,window}.rs`): a short chat is one JSON array in `sessions.blocks_json`. From 1 MB on, and for Monos, each block is a row of `mono_blocks` and `blocks_json` is `[]`, so a save writes only the blocks it changed. A long chat is converted when it is first read or when it grows past the limit. `load` then returns the newest 10 turns (extending back to include older unsent drafts), and its row numbers count from there: use `load_before` or `shared_all_blocks` for anything about the whole chat, and never query `blocks_json` alone.
- **GPUI single instance** (`crates/natsu-core/src/instance.rs`): one native app per database, held by a named mutex `Local\natsu-gpui-<key>` on Windows (an `flock` on `<db>.gpui-instance.lock` elsewhere); the running app records `{pid, port, token}` in `<db>.gpui-instance.json` and takes later launches' `--cwd` over loopback TCP. Before opening the desktop database it refuses to start while an old Tauri install runs on it (process list, plus its `com.chenruot.natsu-sim` mutex on Windows).
- **Quit When Finished** (`crates/natsu-gpui/src/shell/finish_exit.rs`): with chats still working, Quit and Install Update offer to wait. The window goes away and the process, with its phone server, leaves after a minute without work. It waits for turns, queued messages and background subagents, not for terminals or commands an agent left running, and holds back automations, habits and heartbeats. A crash, logout or shutdown still ends the turns (#194).
- **Session drafts** (`crates/natsu-core/src/follow_up.rs`, `crates/natsu-gpui/src/conversation/follow_up.rs`): `State::draft` is the latest unsent message, with earlier ones in `older_drafts`. Iterate `drafts()` for the full list. Shared history stores each as a user block with `draft: true`. Only an explicit send moves a draft to the queue. Remote hosts advertise `sessions.multiDraft` separately from `sessions.draft`.
- **GPUI chat windows** (`crates/natsu-gpui/src/shell/detached.rs`) share the main Shell's session entities and database. Keep a chat in only one window. Persist secondary tab IDs and bounds in `Workspace.chat_windows`, and route navigation and notifications to the owning window before opening a new tab.
- **Turn models and usage**: a prompt block's `turnModel.id` is the picked model (possibly an alias) and `turnModel.resolvedId` the one Claude reported; Statistics prefer the latter. `turnMetrics` covers the main conversation only; `subagentMetrics` holds what its subagents used, by model, and adds tokens and cost but no turn. Output speed comes only from model calls timed from first to last token (`crates/natsu-core/src/provider/timing.rs`), never from the turn's duration; the wait for the first token is a figure of its own. Fields, pricing and `scripts/backfill-usage-models.mjs` are in [docs/native/usage-backfill.md](docs/native/usage-backfill.md).
- **Read-only Word and PDF previews**: `files/document.rs` routes bounded snapshots to the GPUI file pane before text decoding. `file_editor/media/word.rs` reflows DOCX and `word/legacy.rs` reads DOC body text. `pdf_preview.rs` runs a one-page Hayro worker via the same executable's private `--render-pdf-page` mode, before GUI and database setup. Use only stdin bytes and local resources. A PDF annotation uses the displayed raster and the file's chat, with a one-based `pdf-page-<page>` in the new attachment name.
- **Image annotation** (`crates/natsu-gpui/src/image_lightbox.rs`, `crates/natsu-core/src/image_annotation.rs`): the preview and the exported file draw the same shapes (`AnnotationGeometry::marks`), the export through GPUI's SVG renderer. An image waiting in the composer and an image file's tab (`ReviewEvent::Annotate`) open ready to draw on; an image in the transcript opens to look at, with an Annotate button. Each region gets its own color and a note attached to it, which stays out of the export and goes into the message as `[n] text`. The opener names the chat the result goes to and says where the image came from (`Origin`); without a chat the image cannot be annotated. Badge numbers are unique within a message: the highest one is part of the exported file's name (`annotated-<n>-<uuid>`).
- **Agent handoff** (GPUI): the card above the composer shows exactly what the next agent gets. Its text is built locally (`response::handoff_with`); the outgoing agent writes one only when the user clicks Write summary (`crates/natsu-core/src/handoff_summary.rs`, `crates/natsu-gpui/src/conversation/handoff_summary.rs`), as text-only work from the saved chat. Never run it on its own, and never in the agent's session: switching back reopens that session, and a hidden message there would break editing the last one.
- **GPUI logs**: `%LOCALAPPDATA%\com.chenruot.natsu\logs` (Windows), `~/Library/Logs/Natsu` (macOS), `$XDG_STATE_HOME/natsu/logs` (Linux). Release builds use app ID `com.chenruot.natsu` (ADR-2 direct takeover); dev builds use `com.chenruot.natsu.dev`.
- **Android conversation loading** (#517). See [Mesh recovery and verification](docs/android-mesh-sync.md). A focused route owns the live subscription. The mounted reader owns scrollback. Keep the per-computer SQLite KV cache (`natsu.mobile.<fingerprint>.turns`) separate from drafts, which stay in memory. Use a compact tail for opens and repairs, and `conversation.older` for history. Never replay mutations to repair a stream.
- **Host Daemon**: `~/.natsu-host/{host.db,owner.db,running.json,host.log,service.ps1,attachments}`; OS services: `com.chenruot.natsu.host` (macOS), `natsu-host.service` (systemd), `Natsu Host-$sid` (Windows Scheduled Task).
- **IPC & Protocols**: Local control/bridge servers bind loopback TCP `127.0.0.1:0` with bearer tokens (no named pipes / Unix sockets). Custom schemes: `natsu://pair?i=...` (Mobile QUIC), `natsu-file:`. Keyring service: `com.chenruot.natsu.mobile`.

### 4.2 Process, ConPTY & CLI Harness Spawning
- **Terminal control** (#591). A local Claude Code or Codex chat can lend its native session to one integrated terminal. Keep the durable lease in `store/terminal_control.rs` until explicit return with verified process exit and binding. Never replay terminal text as prompts. [Handoff notes](handoff.md) describe recovery and preview limits.
- **GPUI Terminal** (`crates/natsu-gpui/src/terminal.rs`): uses `alacritty_terminal::tty::new`.
- **Vendor commands** (`crates/natsu-gpui/src/command_run.rs`): the one dialog that shows a command, runs it after confirmation as its own program in a visible terminal, and checks the result. Installing an agent uses it (`agent_install.rs`, commands in `crates/natsu-core/src/provider/install.rs`), and so does Tailscale on Linux (`settings/pages/mobile.rs`, detection in `crates/natsu-core/src/mobile/tailscale.rs`). Never run such a command without the confirmation.
- **CLI Harnesses** (`crates/natsu-core/src/provider.rs`, `host/process.ts`):
  - 12 providers supported: `claude`, `codex`, `cursor`, `opencode`, `omp`, `pi`, `fx`, `grok`, `hermes`, `devin`, `antigravity`, `dsh`.
  - `cursor` is shown as "Grok Build (cursor-agent)": Cursor's CLI and the Grok CLI merged into Grok Build 2.x, which is `grok`. Keep the ID `cursor` (saved sessions, `host/` and phones use it). Grok Build 2.x also installs a `cursor-agent` link to itself; the resolvers skip it so one program is not listed twice.
  - Antigravity runs the official `agy acp` command. The local desktop reads quota via `agy -p "/usage" --output-format json` and `agy` owns authentication.
  - DeepSeek Harness (`dsh`) runs in the remote `host/` (`host/providers.ts`, `process.ts`), GPUI (`Kind::Dsh`, `crates/natsu-core/src/provider/dsh.rs`) and the mobile app (icon, filter): `dsh --profile acp`, resolved from `PATH`, then Node package-manager global dirs (npm prefix/`.npmrc`, pnpm, Volta, fnm, nvm-windows, bun), then the launcher bundled with DeepSeek Harness Desktop (`resources/runtime/cli/bin/dsh[.cmd]`, found through `HKCU\Software\DeepSeekHarness\Command` or the uninstall entry on Windows). dsh owns its DeepSeek key (`DEEPSEEK_API_KEY` or its credential store). Catalog probes and titles run in `harness_scratch_dir` (`%TEMP%/natsu-harness-scratch`) because dsh edits its workspace without asking; it has no `runTextPrompt`, so no `/btw`. Design and roadmap: [docs/deepseek-harness.md](docs/deepseek-harness.md); `dshReal.test.ts` runs it for real (manual, `DSH_REAL=1`).
  - **Claude token quota (GPUI)**: a `claude setup-token` / `CLAUDE_CODE_OAUTH_TOKEN` login has no usage endpoint; its plan windows come only on a reply's `rate_limit_event`. They arrive from Claude sessions run in Natsu, or from one minimal Haiku message (`query_token_windows` in `crates/natsu-core/src/usage/claude.rs`) that is sent only after the user clicks Refresh and confirms (`crates/natsu-gpui/src/accounts/claude_quota.rs`). Never send it from a timer, a forced refresh or a test. At startup the last saved `quota_samples` stand in until a newer reading.
  - **Quota window attribution (GPUI)**: an open window on Plan limits lists the models and projects of the turns Natsu saved during it (`crates/natsu-core/src/usage/attribution.rs`). It ranks tokens and must not turn them into a share of the quota: providers do not publish the weights, and use outside Natsu is unknown.
  - **Windows environment**: there is no login shell, so `login_shell_env` reads the registry (`HKCU\Environment` and the system environment, PATH as system then user) on every call; a child's PATH is the inherited PATH followed by the registry's, de-duplicated (cmd.exe cannot find commands once PATH passes ~8 KB). A CLI installed or a key set with `setx` after Natsu started is therefore found without a restart.
  - **Windows `.cmd`/`.bat` note**: Rust checks `exe, cmd, bat, com` extensions to avoid bare npm shell shims; `host/process.ts` unwraps npm `.cmd`/`.bat` shims for `codex`/`claude` directly to `node` + JS entrypoint.

### 4.3 Git Worktree Management
- **Workspace intent** (#403). Visit [the local Workspace MCP guide](docs/native/workspace-intent.md) for `natsu-gpui workspace help` and `workspace-mcp`. The dedicated listener in `crates/natsu-core/src/workspace_bridge.rs` expires with the provider turn. The owning runtime drains requests in `crates/natsu-gpui/src/runtime/workspace.rs`. Only native user decisions and exact direct submissions can grant creation, linking or a future move. Pending proposals leave execution unchanged. After an authorized move, `crates/natsu-gpui/src/runtime/workspace/movement.rs` checks the completed turn and both checkouts. The transaction in `store/workspace_intents.rs` resets provider resume state and changes the binding. Review keeps the first recording under the existing session directory and subsequent checkout recordings under `checkouts/<cwd hash>`.
- **Workspace preview data** (#403 phase 5, #90). Use `Shell::workspace_map` in `crates/natsu-gpui/src/shell/inventory.rs` for an on-demand snapshot. `crates/natsu-core/src/store/workspace_map.rs` joins listable local session summaries, including archives, with Git identity and live metadata. Keep preview separate from loading a chat, switching tabs, restoring archives or executing workspace actions. See [the data contract](docs/native/workspace-intent.md#workspace-preview-data).
- **Checkout ownership** (#403). Local discovery in `crates/natsu-core/src/git/inventory.rs` identifies repositories and checkouts by their Git administrative directories. `crates/natsu-gpui/src/shell/inventory.rs` coalesces refreshes. The runtime records execution and temporary tool targets in the prompt’s `checkoutVisits` and keeps a bounded `checkout_ownership` sidebar summary. Never infer historical ownership from a path, a branch, or sidebar focus. Discovery must not run setup hooks.
- **Layout**: `<repo_parent>/<repo>-worktrees/<slug>`; new branch prefix `natsu/*` (with backward-compatible recognition/stripping for `mc/*` and legacy `monocode/*`); git checkpoint refs `refs/natsu/checkpoints/<session_id>/...`.
- **Backend entrypoints**:
  - GPUI Core: `crates/natsu-core/src/git.rs` (including `create_seeded_worktree`), `crates/natsu-core/src/git/naming.rs`, `crates/natsu-core/src/scm.rs`, `crates/natsu-core/src/worktree_management/lifecycle.rs` (spawn/removal reservations wired into `process.rs`, `provider/parked.rs`, `terminal.rs`, and `shell/settings.rs`), `crates/natsu-core/src/store/worktree_removals.rs` (crash-safe `worktree_removals` journal and startup reconciliation), and `crates/natsu-core/src/checkpoint/worker.rs` (worker baselines, whole-checkout scope diffs, and atomic three-way apply).
  - Host: `host/git-worktrees.ts`, `host/git-branches.ts`, `host/workspace.ts`.
- **Setup for new worktrees** (`crates/natsu-core/src/worktree_hooks.rs`): files to copy, folders to link and commands to run, from `.natsu/worktree.json` and `.worktreeinclude`. The repository writes these files, so nothing in them takes effect before the user allowed the exact list, and a changed list is asked about again. Without permission the worktree is created without them. A remote host does none of it. Format: [docs/worktree-setup.md](docs/worktree-setup.md).

---

### 4.4 Swarm
- **Swarm rules**: `/swarm` is its own feature, parallel to the Orchestrator. Natsu keeps only boundaries: exclusive write scopes in separate worktrees, lead-only merges, `limits.active` and `limits.turns`. Outside a Git repository with a commit, writers edit the lead's folder directly within their scopes and there is nothing to merge. A member's final reply is its post and `@name` routes it. A writer's worktree gets a checkpoint when it is created, and the whole checkout is compared with it when a turn ends and before a merge, so changes outside the member's scope are refused whichever tool made them. See [Swarm](docs/swarm.md).
- **Swarm (GPUI Native)**: Domain, engine, and control bridge live in `crates/natsu-core/src/swarm/` (Tauri-compatible `swarm_runs.state` JSON types, routing/rules, plan/preferences, synchronous `SwarmEngine`, `SwarmHost` trait, atomic `board.md`) and `crates/natsu-core/src/control/` (loopback `127.0.0.1:0` bearer-token bridge, `natsu swarm` client, `natsu swarm mcp` stdio server, child-env stripping). Persistence and checkout boundaries live in `crates/natsu-core/src/store/teams.rs` (shared-schema ensure, `swarm_runs`, `orchestration_workers`/`orchestration_sidebar` indexing, session delete cascade) and `crates/natsu-core/src/checkpoint/worker.rs`. The desktop shares its control host with native local turns in `crates/natsu-gpui/src/runtime.rs`. They reserve the resolved checkout under the persisted session ID before provider work and release it after the final checkpoint. A Swarm merge checks for other writers, including during cleanup retries. The native host and UI live in `crates/natsu-gpui/src/swarm/` (`NativeHost` engine thread, `SwarmCard`, `SwarmBoard`, catalog mapping), wired through `crates/natsu-gpui/src/shell/swarm.rs`, `conversation/composer_features.rs`, `input/command.rs`, `composer_completion.rs`, `settings/pages/providers.rs`, `main.rs`, and `crates/natsu-core/src/i18n/zh_cn/swarm.rs`.

## 5. Development, Build & Verification Commands

### Prerequisites (Windows 11)
- Node.js 24+
- Rust toolchain via `rustup` (`rust-toolchain.toml` pins the exact version and `rustup` selects it automatically; Windows target `x86_64-pc-windows-msvc`) + Visual Studio C++ Build Tools
- At least one supported CLI agent installed and authenticated in `PATH`

### Core Commands (Run from Repository Root)
```powershell
# GPUI Desktop (Separate Cargo Workspace)
npm run native:dev          # Dev runner with isolated dev DB (type 'r' + Enter to rebuild)
npm run native:build        # Optimized native build
npm run native:test         # Core + GPUI tests (parallel nextest if installed; else cargo test, gpui --test-threads=1)
npm run native:test:dev     # Node tests for scripts/ (dev, packaging, release checksums, backfill)
npm run native:check        # Script tests + fmt + clippy + native:test

# Root JS/TS Lint, Format & Scripts Typecheck (host/, scripts/, tests/)
npm run lint                # Strict Biome lint + format check (fails on errors)
npm run lint:fix            # Auto-fix safe Biome lint + format issues
npm run format:check        # Biome format check only
npm run format              # Biome format write
npx lefthook validate       # Validate lefthook.yml pre-commit hook configuration
npm run typecheck:scripts   # tsc --noEmit for scripts/native-editor/ and scripts/native-settings/arcade/ (requires `npm ci --prefix scripts/native-editor`)

# Remote Host Daemon
npm install                 # Root dependencies for host/ and tests/mobile/ (also installs Lefthook hooks locally; skipped when CI is set)
npm run host:build          # Typecheck + esbuild bundle
npm run test:host           # Build + unit tests of host/shared/ + host test suite
node --test host/runtime-download.test.mjs  # Host runtime download script tests

# Android JNI library for one ABI. Omit -- --abi arm64-v8a for all four.
npm --prefix mobile run native:android -- --abi arm64-v8a  # or x86_64 for the emulator

# Phone link crates (root Cargo workspace)
npm run links:check         # fmt + clippy + tests of crates/mobile-link and crates/natsu-host-link

# Mobile companion tests (from repository root, after npm install)
npx vitest run --config mobile/vitest.config.ts

# Dependency security audits (matches .github/workflows/security-audit.yml)
node scripts/security-audit-rust.mjs  # Runs both Cargo lockfile audits with .github/security-audit-waivers.json
npm audit --package-lock-only --audit-level=high
npm --prefix mobile audit --package-lock-only --audit-level=high
npm --prefix scripts/native-editor audit --package-lock-only --audit-level=high
node scripts/security-audit-npm.mjs  # Runs all 3 npm lockfile audits with .github/security-audit-waivers.json

# CI workflow checks (matches .github/workflows/ci.yml)
node --test scripts/ci-changes.test.mjs         # Verifies CI change classifier and push diff baseline resolution
node --test scripts/cache-cleanup.test.mjs      # Verifies GitHub Actions cache cleanup policy (MIN_AGE_MS / SUPERSEDED_MIN_AGE_MS)
node --test scripts/workflow-timeouts.test.mjs  # Verifies calibrated timeout-minutes on all workflow runner jobs
```
> For `mobile/`, always follow [mobile/AGENTS.md](mobile/AGENTS.md) (`npx expo install`, `npx tsc --noEmit`, `npm run lint` (all diagnostics block except warnings from `natsu-a11y/no-fixed-height-text-container`), and `npx vitest run --config mobile/vitest.config.ts` from the repository root).
> Pre-commit hooks: `npm install` runs `scripts/prepare-hooks.mjs`, which installs Lefthook hooks from `lefthook.yml` locally (running strict Biome on staged JS/TS files in `host/`, `scripts/`, and `tests/`, the same ESLint gate via `mobile-lint` on staged JS/TS files in `mobile/src/` (what CI's `npm run lint` covers), and `rustfmt --check` on staged `.rs` files) while exiting `0` without calling `git` when `CI` is set. Validate `lefthook.yml` edits with `npx lefthook validate`. Git worktrees share these hooks; in a worktree without `node_modules/@biomejs/biome` the Biome step is skipped, and without `mobile/node_modules` the `mobile-lint` step is skipped, so link or install `node_modules` / `mobile/node_modules` there, or run `npm run lint` (at the root and in `mobile/`) before pushing.

### Faster Rust builds & tests
- **Parallel tests**: `links:check` and `native:test` run through `node scripts/build-native.mjs test <links|core|gpui>... [-- FILTER]`, which uses `cargo nextest run` when `cargo-nextest` is installed (`cargo install cargo-nextest --locked`) and otherwise the old `cargo test` commands (GPUI still `--test-threads=1`). nextest runs every test in its own process, so GPUI tests run in parallel and natsu-core + natsu-gpui build once; test groups live in `.config/nextest.toml` (the native workspace's root is `crates/natsu-gpui`, so a direct `cargo nextest run --manifest-path crates/natsu-gpui/Cargo.toml` needs `--config-file .config/nextest.toml`; the runner passes it). Tests compile natsu-gpui at opt-level 0 (`--config profile.native-dev.package.natsu-gpui.opt-level=0`, ~19 s instead of ~125 s to recompile after an edit, tests ~5% slower); `native:dev`/`native:build` keep opt-level 1 because of Windows' 1 MB main-thread stack. `native-dev` is incremental locally (which grows `crates/natsu-gpui/target`; clear with `cargo clean --manifest-path crates/natsu-gpui/Cargo.toml -p natsu-gpui --profile native-dev`); CI turns incremental off with `CARGO_INCREMENTAL=0`. `NATSU_NEXTEST=0` forces `cargo test`, `NATSU_NEXTEST=1` fails if nextest is missing, and `NEXTEST_PROFILE` (or `--profile`) picks a nextest profile: `NEXTEST_PROFILE=ci` writes JUnit XML to `crates/natsu-gpui/target/nextest/ci/junit.xml` via `.config/nextest.toml`, while default local `npm run native:test` uses the `default` profile (zero retries). Both profiles default to zero retries. Only register a single CI retry in `.config/nextest.toml` for an exact binary ID and test name with a documented reason and links to repeated failures that passed on rerun. The native job summary counts retries including exhausted ones. JUnit artifacts are retained for 14 days. nextest skips doctests; none of the crates has one (fenced doc blocks are `text`), so add `cargo test --doc` to the runner if that changes.
- **Build jobs**: `native:dev`, `native:build` and the test runner let Cargo use every CPU; they only set `CARGO_BUILD_JOBS` (to the RAM in GiB) on machines with less than 1 GiB per CPU. An explicit `CARGO_BUILD_JOBS` always wins.
- **Shared cache across worktrees (optional, per user)**: each worktree has its own `target/`; install `sccache` (`cargo install sccache --locked` or `winget install Mozilla.sccache`) and set `RUSTC_WRAPPER=sccache` in your user environment (`setx RUSTC_WRAPPER sccache`) so dependencies compile once for all worktrees. sccache does not cache incremental crates, so workspace crates still rebuild incrementally. Do not share one `CARGO_TARGET_DIR` between worktrees: Cargo's build lock serializes them. Never set `RUSTC_WRAPPER` in a repository config.
- **Windows linker**: keep the default MSVC `link.exe` in repository config—do not commit `linker = "rust-lld"` or `lld-link` to `.cargo/config.toml` because full `natsu-gpui` linking with `rust-lld` has not been verified end-to-end across local Windows setups (and standalone LLVM `lld-link` needs a VS Developer shell for `LIB` paths). To experiment locally, set `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=rust-lld.exe` in your shell; CI enables `rust-lld.exe` only after `ilammy/msvc-dev-cmd`. Linux rustc 1.90+ already links with `rust-lld` by default.

### Git worktrees (`E:\natsu-worktrees\<slug>`)
A new worktree has no `node_modules`. Do not run `npm install` there; link it to the main checkout's install with a directory junction (it is gitignored):

```powershell
New-Item -ItemType Junction -Path "E:\natsu-worktrees\<slug>\node_modules" -Target "E:\natsu\node_modules"
```

This is valid only while the worktree's `package.json` and `package-lock.json` match `E:\natsu`'s. If a branch changes dependencies, run `npm install` in `E:\natsu` on a matching lockfile first, or give that worktree its own install.

---

## 6. Engineering Conventions for Agents
1. **Verify before finishing**: Run the narrowest matching check suite after edits: `npm run native:check` for the desktop, `npm run test:host` + `npm run lint` + `npm run format:check` for `host/`, `npm run lint` + `npm run format:check` + `npm run typecheck:scripts` + `npm run native:test:dev` for `scripts/`, and `npm run links:check` for the phone link crates; `cargo clippy` runs with `-D warnings`.
2. **Keep Cargo workspaces distinct**: Root `Cargo.toml` intentionally excludes `crates/natsu-core`, `crates/natsu-gpui`, and `vendor/*`. Never run root `cargo test` expecting GPUI tests to execute — use `npm run native:test`.
3. **Windows-first diligence**: Always consider path separators, `PATHEXT` / `.cmd` / `.ps1` wrappers, `CREATE_NO_WINDOW`, Windows Job Object cleanup, and `%APPDATA%` vs `%LOCALAPPDATA%` isolation.
4. **Protocol & UI tests**: Keep harness protocol parsing pure in `*Protocol.ts` with unit tests.
5. **Keep docs synchronized**: Whenever rebranding, data paths, or architecture change, update `AGENTS.md` and `handoff.md` accordingly.
6. **Internationalization (en / zh-CN)**: Every surface has its own hand-rolled i18n layer (no library); English is the source and Chinese is typed or tested against it. Read [the glossary](docs/i18n-glossary.md) before adding or changing UI text (Chinese terms; `MCP`, `Agent`, `Skill(s)`, `Mono`, provider names stay English; never translate text sent to a model, persisted values or raw backend errors). English values must match the original text because tests assert it.
   - **Host (`host/shared/i18n/`)**: only the texts the host itself produces, in English and Chinese; it follows the language of the machine it runs on.
   - **Mobile (`mobile/`)**: `mobile/src/i18n/` (same conventions, `@/i18n/i18n`); language preference in the kv-store, chosen in Settings > Appearance (System / English / 简体中文).
   - **GPUI (`crates/natsu-gpui/`)**: `natsu_core::i18n` with English as the key (`tr("…")`, `tr_fmt("{n} files", …)`); Chinese tables in `crates/natsu-core/src/i18n/zh_cn/<area>.rs`; chosen in Settings > Appearance (System / English / 简体中文); `System` follows `NATSU_LANGUAGE`, then the desktop app's `natsu.language`, then the OS. `tests/i18n_coverage.rs` fails if a `tr` text has no Chinese entry.
   - **Native app metadata**: the mobile iOS/Android permission texts are localized through `mobile/locales/zh-Hans.json` (`locales` in `app.json`).
   - Provider-supplied option labels (Reasoning, Effort, ...) are data.

7. For fixed product accents, prefer Glacier and Mist from [the brand guide](docs/brand.md). Use shared theme tokens in the desktop app. User-selected colours, provider marks, and semantic status colours take precedence.

---

## 7. Roadmap Summary
- **Tauri removal**: done in December 2026, ahead of M5 sign-off ([#239](https://github.com/ChenRuoT/natsu/issues/239), [ADR-4](docs/native/parity.md#platform-and-distribution)). There is no fallback desktop app, so the open [M5 checks](docs/native/verification.md) matter more.
- **Phase 1 (Current — `feat/rebrand-natsu`)**: Read-only audit complete; Step 2 rebranding, OS/filesystem data isolation (`com.chenruot.natsu`, `natsu.db`, `natsu/*` worktrees, `~/.natsu-host`), MIT dual-copyright `LICENSE`, `README.md`, and `workflow_dispatch`-only release workflows implemented on `feat/rebrand-natsu` pending verification & smoke tests.
- **Phase 2+ (Do Not Implement Until Phase 1 Passes Smoke Tests)**:
  1. **Worktree Lifecycle Hooks**: Auto-execute setup commands (e.g., symlink `node_modules`, copy `.env`) when creating an agent worktree.
  2. **Windows ConPTY & Wrapper Improvements**: Enhanced `.cmd` / `.ps1` / custom wrapper handling and per-agent proxy/env overrides.
  3. **UI & Keybinding Customizations**: Layout refinements and custom prompt/agent presets.
