# AGENTS.md — Natsu Development Entry Point

> Entry-point guide for AI coding agents and contributors working in `E:\natsu`.
> See [handoff.md](handoff.md) for current project handoff details and phased roadmap.

## Desktop policy: GPUI only, Tauri pending removal

**The GPUI native app (`crates/natsu-gpui/`, `crates/natsu-core/`) is the only desktop app.** The Tauri app is **pending removal** (owner decision, 2026-12-23): `src-tauri/`, and the code in `src/` that only serves the Tauri UI. That code stays in the tree until the removal work lands.

This applies to people, coding agents and automated loops:

- **Do not work on Tauri**: no new features, refactors, performance, accessibility, styling, added tests or bug fixes.
- **Do not open PRs or issues for it.** Desktop work goes into GPUI. If a change spans several surfaces, leave the Tauri part out.
- **Only two exceptions**: the removal work itself, and `src/` modules that `scripts/` or `tests/mobile/` import, when those consumers need the change. `host/` no longer uses `src/`: its copies live in `host/shared/`, and fixes for the host go there only.

To check whether a `src/` file is shared, search for its path without the extension (`host/shared/` keeps the same paths, so ignore matches there):

```powershell
git grep -n "src/features/swarm/model/engine" -- scripts mobile tests/mobile
```

An import in the result means shared; other mentions of the path do not count. If only another `src/` file imports it, check that file the same way. No match means Tauri-only: leave it alone. Tauri details further down are reference for the removal and for GPUI parity.

---

## 1. Project Identity & Origin
- **Project**: **Natsu** — Multi-Agent CLI Workbench (desktop workbench for orchestrating multiple CLI coding agents across Git worktrees, terminals, diffs, and remote hosts).
- **Origin & License**: Independent open-source continuation and fork of `hardbeat920/monocode` under the **MIT License**.
- **Remotes**:
  - `origin`: `https://github.com/ChenRuoT/natsu`
  - `upstream`: `https://github.com/hardbeat920/monocode`
- **Primary Development Environment**: Windows 11 (`x86_64-pc-windows-msvc`), preserving cross-platform compatibility (macOS / Linux) where applicable.
- **Rebrand Status (Phase 1 Step 2 on `feat/rebrand-natsu`)**: Package names, bundle IDs (`com.chenruot.natsu`, `com.chenruot.natsu.gpui`, `com.chenruot.natsu.mobile`), GPUI crate paths (`crates/natsu-core`, `crates/natsu-gpui`), data/storage directories (`natsu.db`, `~/.natsu-host`, `natsu.*`/`natsu:` `localStorage`), protocols (`natsuartifact:`, `natsu://pair`), worktree prefixes (`natsu/*`), `LICENSE` dual copyright, `README.md`, and `workflow_dispatch`-only release workflows are updated to **Natsu**. Internal `mono`/`monos` domain features remain preserved. Update this document whenever paths, crate names, or commands change.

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

## 3. Repository Architecture (4 Surfaces)

This repository houses **four** cooperating surfaces across **two separate Cargo workspaces** plus Node/Expo packages:

| Surface | Path(s) | Stack | Maturity / Role |
|---|---|---|---|
| **Desktop (GPUI Native)** | `crates/natsu-core/`, `crates/natsu-gpui/`, `vendor/gpui-pre*` | Pure Rust + GPUI (separate Cargo workspace) | **The only desktop app** (Windows 11 and macOS first, Linux second; in beta, [M5 checks](docs/native/verification.md) still open) |
| **Legacy desktop (Tauri v2)** | `src/`, `src-tauri/`, `public/`, root `Cargo.toml`, `package.json` | React 19 + Vite 7 + TypeScript + Tauri v2 (Rust) | **Pending removal, no work accepted** (see [Desktop policy](#desktop-policy-gpui-only-tauri-pending-removal)); a few `src/` modules are still imported by `scripts/` and `tests/mobile/` |
| **Remote Host Daemon** | `host/` | Node.js 24+ + TypeScript + `node:sqlite` + esbuild | Headless HTTP/JSON RPC daemon (`127.0.0.1:3774`) for remote workspaces (no PTY; piped stdio) |
| **Mobile Companion & Link** | `mobile/`, `crates/mobile-link/` | Expo SDK 57 / React Native + Rust QUIC FFI (`UDP 38416`) | Mobile companion client (see [mobile/AGENTS.md](mobile/AGENTS.md) before touching `mobile/`) |

### Directory Map
In `src/`, only modules that `scripts/` or `tests/mobile/` import still take changes; `src-tauri/` takes none.
- `src/app/` — App bootstrap, shell layout, titlebar, sidebar, lifecycle, release notes, updater UI.
- `src/features/` — Co-located domain slices (`ui/`, `model/`, `hooks/`, `data/`, `*.test.ts`): `sessions`, `terminal`, `source-control`, `files`, `providers`, `connections`, `mobile`, `monos`, `orchestration`, `automations`, `inbox`, `notes`, `notifications`, `projects`, `quick-composer`, `settings`, `skills`, `workspace`.
- `src/integrations/harness/` — Provider-agnostic harness runtime (`core/{registry,child,auth,availability,apply}.ts`) + 12 CLI provider adapters (`providers/{claude,codex,cursor,opencode,omp,pi,fx,grok,hermes,devin,antigravity,dsh}/`). Each provider's `*Protocol.ts` is a pure parser with colocated unit tests.
- `src/platform/tauri/` — Frontend wrappers over Tauri IPC (`pty.ts`, `fs.ts`, `clipboard.ts`).
- `src/shared/` — Feature-agnostic UI components, hooks, and utilities. `src/shared/i18n/` holds the i18n layer and message catalogs.
- `src-tauri/src/` — Tauri Rust backend (pending removal): ConPTY/PTY (`pty.rs`, `windows.rs`), CLI harness execution (`harness.rs`), SQLite store (`session_store.rs`), Git & worktrees (`fs.rs`, `worktrees.rs`, `worktree_lifecycle.rs`), remote SSH (`remote.rs`, `remote_ssh.rs`, `ssh_askpass.rs`), control loopback host (`control.rs`), mobile access (`mobile_access.rs`), artifacts (`artifacts.rs`).
- `crates/natsu-core/` — Shared Rust core for the GPUI frontend (store, providers, git/scm, remote, mobile, updater, desktop preferences).
- `crates/natsu-gpui/` — GPUI native desktop UI (separate `[workspace]` in `crates/natsu-gpui/Cargo.toml`).
- `crates/mobile-link/` — Shared Rust QUIC transport crate (`natsu-mobile-link`) used by `src-tauri`, `natsu-core`, and `mobile/modules/natsu-link`.
- `crates/natsu-host-link/` — QUIC relay binary that lets phones reach `host/` directly (Natsu Mesh #190); it forwards authenticated frames to the host's loopback `/mobile` route.
- `host/` — Headless remote host (`cli.ts`, `server.ts`, `mobile.ts` + `mobile-link.ts` + `mobile-admin.ts` + `mobile-network.ts` + `mobile-project.ts` + `mobile-push.ts` (direct phone access), `service.ts`, `store.ts`, `owner.ts`, `engine.ts`, `process.ts`, `child-backend.ts`, `provider-guard.mjs`, `providers.ts`, `git-worktrees.ts`, `git-branches.ts`, `workspace.ts`, `workspace-commands.ts`, `windows.ts`, `windows-acl.ps1`). `host/shared/` holds the session, mobile and provider protocol modules the host was built on in `src/`, under the same paths, cut down to what the host uses; it has no Tauri, React or browser code and its unit tests run in parallel (`host/shared/vitest.config.ts`).
- `scripts/` — Build, dev, version bump, NSIS installer (`native-installer.nsi`), macOS/Linux packaging, and perf tools.
- `assets/brand/` — Natsu icon sources (hydrangea mark `natsu-mark.svg` + small/mono/tonal/plated variants), all generated by `assets/brand/tools/natsu_icon.py`; `tools/build_assets.py` regenerates every icon raster in `assets/desktop/`, `crates/natsu-gpui/assets/`, and `mobile/assets/` (see `assets/brand/README.md`); `assets/desktop/Assets.car` is compiled from `AppIcon.icon` by `scripts/compile-macos-icon.sh` in the macOS CI and release jobs. Brand story: `docs/brand.md`.
- `assets/desktop/` — Icons and macOS entitlements the GPUI build and packaging use. The copies in `src-tauri/` belong to the Tauri app and are no longer regenerated.
- `tests/browser/` — Playwright real-browser geometry & performance specs (Chromium/WebKit on port `1435`).
- `vendor/` — Patched vendored crates (`portable-pty`, `gpui-pre*`). Keep changes minimal and documented.

---

## 4. Core Subsystems Quick Reference

### 4.1 Local Storage, State & IPC (Natsu Isolated Paths)
- **Tauri SQLite & AppData**: `<app_data_dir>/com.chenruot.natsu/natsu.db` (`%APPDATA%\com.chenruot.natsu\natsu.db` on Windows), plus `mobile-access.json`, `provider-accounts/`, `codex-monos/`.
- **Windows Codex Mono credentials** — Tauri and GPUI share `crates/natsu-core/src/mono/windows_auth.rs` across workspaces. Keep `auth.json` and `.credentials.json` out of generic hard-linking. Verify upgrades per [M5](docs/native/verification.md).
- **WebView `localStorage`**: `natsu.*` and `natsu:*` keys (no `sessionStorage` or `IndexedDB`).
- **GPUI Data**: Release shares Tauri's `natsu.db` + sidecar `<db>.gpui.sqlite3`; Dev uses `NATSU_NATIVE_DATA_DIR` or `<LOCALAPPDATA>/Natsu Development/natsu.db`.
- **GPUI single instance** (`crates/natsu-core/src/instance.rs`): one native app per database, held by a named mutex `Local\natsu-gpui-<key>` on Windows (an `flock` on `<db>.gpui-instance.lock` elsewhere); the running app records `{pid, port, token}` in `<db>.gpui-instance.json` and takes later launches' `--cwd` over loopback TCP. Before opening the desktop database it refuses to start while the Tauri app runs on it (process list, plus its `com.chenruot.natsu-sim` mutex on Windows).
- **GPUI chat windows** (`crates/natsu-gpui/src/shell/detached.rs`) share the main Shell's session entities and database. Keep a chat in only one window. Persist secondary tab IDs and bounds in `Workspace.chat_windows`, and route navigation and notifications to the owning window before opening a new tab.
- **Turn models and usage**: a prompt block's `turnModel.id` is the picked model (possibly an alias) and `turnModel.resolvedId` the one Claude reported; Statistics prefer the latter. `turnMetrics` covers the main conversation only; `subagentMetrics` holds what its subagents used, by model, and adds tokens and cost but no turn. Fields, pricing and `scripts/backfill-usage-models.mjs` are in [docs/native/usage-backfill.md](docs/native/usage-backfill.md).
- **GPUI logs**: `%LOCALAPPDATA%\com.chenruot.natsu\logs` (Windows), `~/Library/Logs/Natsu` (macOS), `$XDG_STATE_HOME/natsu/logs` (Linux). Release builds use app ID `com.chenruot.natsu` (ADR-2 direct takeover); dev builds use `com.chenruot.natsu.dev`.
- **Host Daemon**: `~/.natsu-host/{host.db,owner.db,running.json,host.log,service.ps1,attachments}`; OS services: `com.chenruot.natsu.host` (macOS), `natsu-host.service` (systemd), `Natsu Host-$sid` (Windows Scheduled Task).
- **IPC & Protocols**: Local control/bridge servers bind loopback TCP `127.0.0.1:0` with bearer tokens (no named pipes / Unix sockets). Custom schemes: `natsuartifact:` (Tauri), `natsu://pair?i=...` (Mobile QUIC), `natsu-file:`. Keyring service: `com.chenruot.natsu.mobile`.

### 4.2 Process, ConPTY & CLI Harness Spawning
- **Tauri PTY** (`src-tauri/src/pty.rs`, `src-tauri/src/windows.rs`):
  - Windows uses `vendor/portable-pty` ConPTY + `KILL_ON_JOB_CLOSE` Windows Job Object (`spawn_pty`, `spawn_managed`) so child trees terminate cleanly on close.
  - Unix uses `libc::openpty` + `setsid`.
  - **Windows shell choice**: `pty_spawn` takes an optional `shell` (`cmd` | `pwsh`), resolved by `windows_shell` in `pty.rs` (`pwsh` → `pwsh.exe` on `PATH`, else `powershell.exe`; no request → `COMSPEC`). The dock's `+` button right-click menu picks it (left-click item = once, right-click item = open and set default); the default lives in `localStorage` key `natsu.terminalShell`, and each terminal tab records its own `shell` in the workspace snapshot.
- **GPUI Terminal** (`crates/natsu-gpui/src/terminal.rs`): uses `alacritty_terminal::tty::new`.
- **CLI Harnesses** (`src-tauri/src/harness.rs`, `crates/natsu-core/src/provider.rs`, `host/process.ts`):
  - 12 providers supported: `claude`, `codex`, `cursor`, `opencode`, `omp`, `pi`, `fx`, `grok`, `hermes`, `devin`, `antigravity`, `dsh`.
  - Antigravity runs the official `agy acp` command. The local desktop reads quota via `agy -p "/usage" --output-format json` and `agy` owns authentication.
  - DeepSeek Harness (`dsh`) runs in the Tauri desktop and is registered with the remote `host/` (`host/providers.ts`, `process.ts`; the host test requires every local harness to be a remote provider), GPUI (`Kind::Dsh`, `crates/natsu-core/src/provider/dsh.rs`) and the mobile app (icon, filter): `dsh --profile acp`, resolved from `PATH`, then Node package-manager global dirs (npm prefix/`.npmrc`, pnpm, Volta, fnm, nvm-windows, bun), then the launcher bundled with DeepSeek Harness Desktop (`resources/runtime/cli/bin/dsh[.cmd]`, found through `HKCU\Software\DeepSeekHarness\Command` or the uninstall entry on Windows). dsh owns its DeepSeek key (`DEEPSEEK_API_KEY` or its credential store). Catalog probes and titles run in `harness_scratch_dir` (`%TEMP%/natsu-harness-scratch`) because dsh edits its workspace without asking; it has no `runTextPrompt`, so no `/btw`. Design and roadmap: [docs/deepseek-harness.md](docs/deepseek-harness.md); `dshReal.test.ts` runs it for real (manual, `DSH_REAL=1`).
  - **Claude token quota (GPUI)**: a `claude setup-token` / `CLAUDE_CODE_OAUTH_TOKEN` login has no usage endpoint; its plan windows come only on a reply's `rate_limit_event`. They arrive from Claude sessions run in Natsu, or from one minimal Haiku message (`query_token_windows` in `crates/natsu-core/src/usage/claude.rs`) that is sent only after the user clicks Refresh and confirms (`crates/natsu-gpui/src/accounts/claude_quota.rs`). Never send it from a timer, a forced refresh or a test. At startup the last saved `quota_samples` stand in until a newer reading.
  - **Quota window attribution (GPUI)**: an open window on Plan limits lists the models and projects of the turns Natsu saved during it (`crates/natsu-core/src/usage/attribution.rs`). It ranks tokens and must not turn them into a share of the quota: providers do not publish the weights, and use outside Natsu is unknown.
  - **Windows environment**: there is no login shell, so `login_shell_env` reads the registry (`HKCU\Environment` and the system environment, PATH as system then user) on every call; a child's PATH is the inherited PATH followed by the registry's, de-duplicated (cmd.exe cannot find commands once PATH passes ~8 KB). A CLI installed or a key set with `setx` after Natsu started is therefore found without a restart.
  - **Windows `.cmd`/`.bat` note**: Rust checks `exe, cmd, bat, com` extensions to avoid bare npm shell shims; `host/process.ts` unwraps npm `.cmd`/`.bat` shims for `codex`/`claude` directly to `node` + JS entrypoint.

### 4.3 Git Worktree Management
- **Layout**: `<repo_parent>/<repo>-worktrees/<slug>`; new branch prefix `natsu/*` (with backward-compatible recognition/stripping for `mc/*` and legacy `monocode/*`); git checkpoint refs `refs/natsu/checkpoints/<session_id>/...`.
- **Backend entrypoints**:
  - Tauri: `src-tauri/src/worktrees.rs`, `src-tauri/src/worktree_lifecycle.rs` (tracks `worktree_removals` in SQLite and guards against active PTY/Harness sessions), `src-tauri/src/fs.rs`.
  - GPUI Core: `crates/natsu-core/src/git.rs` (including `create_seeded_worktree`), `crates/natsu-core/src/git/naming.rs`, `crates/natsu-core/src/scm.rs`, `crates/natsu-core/src/worktree_management/lifecycle.rs` (spawn/removal reservations wired into `process.rs`, `provider/parked.rs`, `terminal.rs`, and `shell/settings.rs`), `crates/natsu-core/src/store/worktree_removals.rs` (crash-safe `worktree_removals` journal and startup reconciliation), and `crates/natsu-core/src/checkpoint/worker.rs` (worker baselines, whole-checkout scope diffs, and atomic three-way apply).
  - Host: `host/git-worktrees.ts`, `host/git-branches.ts`, `host/workspace.ts`.
  - Frontend: `src/features/source-control/model/worktrees.ts`, `useProjectWorktrees.ts`, `WorktreesPage.tsx`.

---

### 4.4 Swarm
- **Swarm (local Tauri)**: `/swarm` is its own feature, parallel to the Orchestrator: `src/features/swarm/` (pure core `model/core.ts`, plan `model/plan.ts`, role & specialty model preferences `model/preferences.ts` persisted in `localStorage` key `natsu.swarm.modelPreferences` as non-binding planning guidance for roles `decide`/`investigate`/`execute` plus specialty overrides `frontend`/`backend`/`text`; Option C free-form rule list is recorded in `docs/swarm.md` as a future alternative, engine `model/engine.ts`, card `ui/SwarmCard.tsx` + `ui/SwarmBoard.tsx`), Rust storage `src-tauri/src/swarm.rs` (`swarm_runs` table, board file in `%TEMP%/natsu-swarm-<id>/board.md`), and the lead's control client `natsu swarm ACTION` / `natsu swarm mcp` (namespace `swarm`, sharing the lead's control grant). Natsu keeps only boundaries (exclusive write scopes in separate worktrees, lead-only merges, `limits.active`, `limits.turns`); outside a Git repository with a commit (`swarm_isolation` → `"shared"`) writers edit the lead's folder directly within their scopes and there is nothing to merge; a member's final reply is its post and `@name` routes it. A writer's worktree gets a checkpoint when it is created (`prepareWorker` in `src/app/App.tsx`); `src-tauri/src/checkpoint/worker.rs` compares the whole checkout with that baseline when a turn ends and before a merge, so changes outside the member's scope are refused whichever tool made them (the Orchestrator's workers share this path). `src/features/sessions/model/agentTeam.ts` projects Orchestrator runs and swarms into one shape for the sidebar, tabs and history. See [Swarm](docs/swarm.md); `scripts/swarm-live/` runs a real-CLI Swarm end to end (manual, never in `npm run check`).
- **Swarm (GPUI Native)**: Domain, engine, and control bridge live in `crates/natsu-core/src/swarm/` (Tauri-compatible `swarm_runs.state` JSON types, routing/rules, plan/preferences, synchronous `SwarmEngine`, `SwarmHost` trait, atomic `board.md`) and `crates/natsu-core/src/control/` (loopback `127.0.0.1:0` bearer-token bridge, `natsu swarm` client, `natsu swarm mcp` stdio server, child-env stripping). Persistence and checkout boundaries live in `crates/natsu-core/src/store/teams.rs` (shared-schema ensure, `swarm_runs`, `orchestration_workers`/`orchestration_sidebar` indexing, session delete cascade) and `crates/natsu-core/src/checkpoint/worker.rs`. The desktop shares its control host with native local turns in `crates/natsu-gpui/src/runtime.rs`. They reserve the resolved checkout under the persisted session ID before provider work and release it after the final checkpoint. A Swarm merge checks for other writers, including during cleanup retries. The native host and UI live in `crates/natsu-gpui/src/swarm/` (`NativeHost` engine thread, `SwarmCard`, `SwarmBoard`, catalog mapping), wired through `crates/natsu-gpui/src/shell/swarm.rs`, `conversation/composer_features.rs`, `input/command.rs`, `composer_completion.rs`, `settings/pages/providers.rs`, `main.rs`, and `crates/natsu-core/src/i18n/zh_cn/swarm.rs`.

## 5. Development, Build & Verification Commands

### Prerequisites (Windows 11)
- Node.js 20+ (Node.js 22+ for `native:*`, Node.js 24+ for `host/` runtime)
- Stable Rust toolchain (`stable-x86_64-pc-windows-msvc`) + Visual Studio C++ Build Tools + WebView2 Runtime
- At least one supported CLI agent installed and authenticated in `PATH`

### Core Commands (Run from Repository Root)
```powershell
# GPUI Desktop (Separate Cargo Workspace)
npm run native:dev          # Dev runner with isolated dev DB (type 'r' + Enter to rebuild)
npm run native:build        # Optimized native build
npm run native:test         # Core + GPUI tests (parallel nextest if installed; else cargo test, gpui --test-threads=1)
npm run native:check        # Script tests + fmt + clippy + native:test

# Remote Host Daemon
npm install                 # Root dependencies for host/ and src/
npm run host:build          # Typecheck + esbuild bundle
npm run test:host           # Build + unit tests of host/shared/ + host test suite

# Shared src/ modules and legacy Tauri (pending removal; not for new Tauri work)
npm run tauri dev           # Start Vite + Tauri dev app
npm run check               # check:web + check:rust; does not cover GPUI or host/
npm run check:web           # vitest run && tsc --noEmit (app) && tsc -p tsconfig.test.json (tests)
npm run check:rust          # cargo fmt --check && clippy (-D warnings) && tests (nextest if installed, else cargo test)
npm run test:browser        # Playwright browser geometry tests (port 1435)
npm run build:windows       # Build the Tauri NSIS installer (stable-x86_64-pc-windows-msvc)
```
> For `mobile/`, always follow [mobile/AGENTS.md](mobile/AGENTS.md) (`npx expo install`, `npx tsc --noEmit`, `npx expo lint`).

### Faster Rust builds & tests
- **Parallel tests**: `check:rust` and `native:test` run through `node scripts/build-native.mjs test <tauri|core|gpui>... [-- FILTER]`, which uses `cargo nextest run` when `cargo-nextest` is installed (`cargo install cargo-nextest --locked`) and otherwise the old `cargo test` commands (GPUI still `--test-threads=1`). nextest runs every test in its own process, so GPUI tests run in parallel and natsu-core + natsu-gpui build once; test groups live in `.config/nextest.toml` (the native workspace's root is `crates/natsu-gpui`, so a direct `cargo nextest run --manifest-path crates/natsu-gpui/Cargo.toml` needs `--config-file .config/nextest.toml`; the runner passes it). Tests compile natsu-gpui at opt-level 0 (`--config profile.native-dev.package.natsu-gpui.opt-level=0`, ~19 s instead of ~125 s to recompile after an edit, tests ~5% slower); `native:dev`/`native:build` keep opt-level 1 because of Windows' 1 MB main-thread stack. `native-dev` is incremental locally (which grows `crates/natsu-gpui/target`; clear with `cargo clean --manifest-path crates/natsu-gpui/Cargo.toml -p natsu-gpui --profile native-dev`); CI turns incremental off with `CARGO_INCREMENTAL=0`. `NATSU_NEXTEST=0` forces `cargo test`, `NATSU_NEXTEST=1` fails if nextest is missing, `NEXTEST_PROFILE` picks a nextest profile. nextest skips doctests; none of the crates has one (fenced doc blocks are `text`), so add `cargo test --doc` to the runner if that changes.
- **Build jobs**: `native:dev`, `native:build` and the test runner let Cargo use every CPU; they only set `CARGO_BUILD_JOBS` (to the RAM in GiB) on machines with less than 1 GiB per CPU. An explicit `CARGO_BUILD_JOBS` always wins.
- **Shared cache across worktrees (optional, per user)**: each worktree has its own `target/`; install `sccache` (`cargo install sccache --locked` or `winget install Mozilla.sccache`) and set `RUSTC_WRAPPER=sccache` in your user environment (`setx RUSTC_WRAPPER sccache`) so dependencies compile once for all worktrees. sccache does not cache incremental crates, so workspace crates still rebuild incrementally. Do not share one `CARGO_TARGET_DIR` between worktrees: Cargo's build lock serializes them. Never set `RUSTC_WRAPPER` in a repository config.
- **Windows linker**: keep the default MSVC `link.exe` in repository config—do not commit `linker = "rust-lld"` or `lld-link` to `.cargo/config.toml` because full `src-tauri` and `natsu-gpui` linking with `rust-lld` has not been verified end-to-end across local Windows setups (and standalone LLVM `lld-link` needs a VS Developer shell for `LIB` paths). To experiment locally, set `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=rust-lld.exe` in your shell; CI enables `rust-lld.exe` only after `ilammy/msvc-dev-cmd`. Linux rustc 1.90+ already links with `rust-lld` by default.

### Git worktrees (`E:\natsu-worktrees\<slug>`)
A new worktree has no `node_modules`. Do not run `npm install` there; link it to the main checkout's install with a directory junction (it is gitignored):

```powershell
New-Item -ItemType Junction -Path "E:\natsu-worktrees\<slug>\node_modules" -Target "E:\natsu\node_modules"
```

This is valid only while the worktree's `package.json` and `package-lock.json` match `E:\natsu`'s. If a branch changes dependencies, run `npm install` in `E:\natsu` on a matching lockfile first, or give that worktree its own install.

---

## 6. Engineering Conventions for Agents
1. **Verify before finishing**: Run the narrowest matching check suite after edits: `npm run native:check` for the desktop, `npm run test:host` for `host/`, `npm run check:web` for shared `src/` modules (`npm run check:rust` covers only the Tauri workspace); `cargo clippy` runs with `-D warnings`.
2. **Keep Cargo workspaces distinct**: Root `Cargo.toml` intentionally excludes `crates/natsu-core`, `crates/natsu-gpui`, and `vendor/*`. Never run root `cargo test` expecting GPUI tests to execute — use `npm run native:test`.
3. **Windows-first diligence**: Always consider path separators, `PATHEXT` / `.cmd` / `.ps1` wrappers, `CREATE_NO_WINDOW`, Windows Job Object cleanup, and `%APPDATA%` vs `%LOCALAPPDATA%` isolation.
4. **Protocol & UI tests**: Keep harness protocol parsing pure in `*Protocol.ts` with unit tests. `npm run test:browser` covers only the Tauri transcript.
5. **Keep docs synchronized**: Whenever rebranding, data paths, or architecture change, update `AGENTS.md` and `handoff.md` accordingly.
6. **Internationalization (en / zh-CN)**: Every surface has its own hand-rolled i18n layer (no library); English is the source and Chinese is typed or tested against it. Read the README and `glossary.md` before adding or changing UI text (Chinese terms; `MCP`, `Agent`, `Skill(s)`, `Mono`, provider names stay English; never translate text sent to a model, persisted values or raw backend errors). English values must match the original text because tests assert it.
   - **Tauri frontend (`src/`, pending removal)**: `src/shared/i18n/` (`README.md`, `glossary.md`); catalogs in `messages/{en,zh-CN}/<area>.ts`; language in `localStorage` `natsu.language`, chosen in Settings > Appearance. The Windows tray menu and the macOS menu bar follow it through `tray_set_language` / `menu_set_language` (`src-tauri/src/tray.rs`, `menu.rs`, synced by `src/platform/tauri/nativeLanguage.ts`).
   - **Host (`host/shared/i18n/`)**: only the texts the host itself produces, in English and Chinese; it follows the language of the machine it runs on.
   - **Mobile (`mobile/`)**: `mobile/src/i18n/` (same conventions, `@/i18n/i18n`); language preference in the kv-store, chosen in Settings > Appearance (System / English / 简体中文).
   - **GPUI (`crates/natsu-gpui/`)**: `natsu_core::i18n` with English as the key (`tr("…")`, `tr_fmt("{n} files", …)`); Chinese tables in `crates/natsu-core/src/i18n/zh_cn/<area>.rs`; chosen in Settings > Appearance (System / English / 简体中文); `System` follows `NATSU_LANGUAGE`, then the desktop app's `natsu.language`, then the OS. `tests/i18n_coverage.rs` fails if a `tr` text has no Chinese entry.
   - **Native app metadata**: the mobile iOS/Android permission texts are localized through `mobile/locales/zh-Hans.json` (`locales` in `app.json`); the macOS menu bar and Mono chat popup are translated in `src-tauri/src/menu.rs` (macOS-only code, verified only by unit tests and a temporary Windows-cfg compile).
   - Provider-supplied option labels (Reasoning, Effort, ...) are data; the model picker translates the known ones through `settingText` in `src/features/sessions/model/models.ts`.

7. For fixed product accents, prefer Glacier and Mist from [the brand guide](docs/brand.md). Use shared theme tokens in the desktop app. User-selected colours, provider marks, and semantic status colours take precedence.

---

## 7. Roadmap Summary
- **Tauri removal**: decided on 2026-12-23, ahead of M5 sign-off; to be planned in a separate issue. Nothing has been deleted yet. See [ADR-4](docs/native/parity.md#platform-and-distribution). Everything below targets GPUI, `host/` and `mobile/`.
- **Phase 1 (Current — `feat/rebrand-natsu`)**: Read-only audit complete; Step 2 rebranding, OS/filesystem data isolation (`com.chenruot.natsu`, `natsu.db`, `natsu/*` worktrees, `~/.natsu-host`), MIT dual-copyright `LICENSE`, `README.md`, and `workflow_dispatch`-only release workflows implemented on `feat/rebrand-natsu` pending verification & smoke tests.
- **Phase 2+ (Do Not Implement Until Phase 1 Passes Smoke Tests)**:
  1. **Worktree Lifecycle Hooks**: Auto-execute setup commands (e.g., symlink `node_modules`, copy `.env`) when creating an agent worktree.
  2. **Windows ConPTY & Wrapper Improvements**: Enhanced `.cmd` / `.ps1` / custom wrapper handling and per-agent proxy/env overrides.
  3. **UI & Keybinding Customizations**: Layout refinements and custom prompt/agent presets.
