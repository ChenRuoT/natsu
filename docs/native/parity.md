# Native feature parity and status

Natsu's Rust + GPUI desktop app (`crates/natsu-core` + `crates/natsu-gpui`) has
completed milestones **M0–M4** (including PR #69 Windows 11 manual verification)
and is in **M5 cutover execution**. It is the only desktop app; the Tauri app is
pending removal. A feature being present in source still
requires real-machine verification across target platforms before cutover; see
[verification](verification.md) for the active M5 E2E regression & dogfooding
matrix and recorded results.

## Providers

All twelve providers have discovery, model selection and native transports.
The table below summarizes transport architecture and recorded live checks;
M5 requires fresh Windows 11 and macOS end-to-end verification of the primary
providers (see [verification](verification.md)).

| Provider | Transport | Recorded live coverage |
| --- | --- | --- |
| Claude Code | stream-json | Streaming, resume, cancellation, `claude auth status` / token login & `unifiedWindows` quota (M0/M4 Windows 11 + historical macOS) |
| Codex | app-server | Streaming, relaunch persistence, resumed context, cancellation, Swarm MCP (M0/M4 Windows 11 + Oct 22 macOS) |
| Antigravity (`agy`) | ACP | Live conversation in M0 Windows 11; `agy -p /usage` quota footer & token/cache history backfill verified in M4 Windows 11 |
| DeepSeek Harness (`dsh`) | ACP | Live conversation in M0 Windows 11; `harness_scratch_dir` probing & title generation added in M4 (PR #69); full M5 regression pending |
| Cursor | ACP | Catalog, streaming, two-turn resume and read-only Plan mode (Oct 19 macOS); M5 Windows 11 + macOS regression pending |
| OpenCode | HTTP/SSE v1/v2 | Source & unit-test coverage; live M5 Windows 11 + macOS regression pending |
| Grok Build | ACP | Catalog, streaming and two-turn resume (Oct 19 macOS) |
| Pi | RPC | Catalog, streaming and two-turn resume (Oct 19 macOS) |
| omp | RPC | Catalog, streaming and two-turn resume (Oct 19 macOS) |
| fx | ACP | Catalog, streaming and two-turn resume (Oct 19 macOS) |
| Hermes Agent | ACP | Catalog; prompt previously blocked by upstream account credit (Oct 19 macOS) |
| Devin | ACP | Catalog, streaming, two-turn resume and supervised write approval (Oct 19 macOS) |

Command discovery before the first turn remains limited outside Pi/omp.
Provider permissions depend on each CLI: for example, Cursor's default policy
may not request approval for every edit, and Native Supervised mode does not add
an independent sandbox guarantee beyond the provider CLI.

## Application status

| Area | Current status and remaining work |
| --- | --- |
| Chat & onboarding | M4/PR #69 added first-launch onboarding (3 steps + hydrangea garden), UI font selection, and default Classic layout alignment. M5 covers live steering/compaction/rewind/MCP checks on Windows 11 + macOS; complete keyboard focus traversal and screen-reader semantics are Post-Cutover |
| History & workspace | Shared `natsu.db` (v19+ idempotent schema ensure) verified alternating between Tauri and GPUI in M4. Large-history DB paging and explicit import/export are Post-Cutover |
| Files, Git & checkpoints | Windows path/IME/editor fixes done in M1/M3; worker baseline, whole-checkout scope diff, and atomic three-way apply (`checkpoint/worker.rs`) verified in M4. Non-Git checkpoints, per-file Undo/Keep, and non-macOS native video/AVIF playback remain Post-Cutover |
| Worktree guard | Spawn/removal reservations (`worktree_management/lifecycle.rs`, `process::spawn`, `provider/parked.rs`, `terminal.rs`) and crash-safe `worktree_removals` journal (`store/worktree_removals.rs`) verified on Windows 11 in M4; macOS/Linux live checks in M5 |
| Accounts, quota & Usage Statistics | Claude token/`claude auth status` login, Antigravity `agy -p /usage` quota footer, and Antigravity token/cache backfill verified on Windows 11 in M4/PR #69. **M5 active work:** port the Usage Statistics page (`24h`/`7d`/`30d`/`365d`, provider filter, activity chart, model table, custom rates, efficiency frontier) from Tauri (`e00ad73b`) into `natsu-core` + `natsu-gpui` |
| Inbox & Notes | Core native UI implemented; live verification included in M5 dogfooding; inline video on non-macOS remains Post-Cutover |
| Automations | Native scheduler implemented; live trigger, notification, and recovery checks required in M5 Windows 11 + macOS regression |
| Monos | Overview, contribution counts, heartbeats, background delegation, and native `visuals` implemented; live heartbeat and delegation checks required in M5 Windows 11 + macOS regression |
| Swarm (`/swarm`) | Full native `/swarm` domain, engine, loopback control bridge (`natsu swarm` / `natsu swarm mcp`), `SwarmCard`, `SwarmBoard` (with text selection, `@member` jump, context percentage, send burst, checkout occupancy banner), mid-turn `observe_write` + end-of-turn/pre-merge whole-checkout boundary checks, sidebar summary, model preferences, and `zh-CN` translations verified on Windows 11 (M4 + PR #69). Remaining items: macOS/Linux regression in M5; minor follow-ups (lead Stop vs full swarm stop, immediate vs 30 s UI delete sync, Orchestrator `external_outcome` turn boundary) |
| Remote connections | Core + UI + loopback SSH fixtures pass; live Remote SSH + `host/` install/update and reconnect checks required in M5 |
| Desktop integrations | **Windows 11 verified (M2/M3):** system tray & Close to tray, WinRT Toast notifications + click routing, `PlaySoundW` sound, Win32 `RegisterHotKey` Quick Composer, Job Object process tree cleanup, dynamic registry PATH refresh, terminal `cmd`/`pwsh` selection & foreground detection, IME composition, and ADR-1 HTML artifact safe browser preview card. **macOS:** notifications/reminders verified previously; full M5 regression required. **Post-Cutover:** Linux tray/Close to tray and Wayland global hotkey portal |
| Shared data & ADR-2 takeover | Single-instance lock (Named Mutex / `flock` + loopback TCP `--cwd` handoff), concurrent Tauri/GPUI guard, and real Windows 11 WebView2 preference migration verified in M3. **M5 active work:** ADR-2 direct takeover of `com.chenruot.natsu`, upgrade-over-Tauri installer testing, and NSIS `/S /UPDATEPID` / DMG / Linux self-update verification |

## Platform and distribution

- **Primary cutover targets (Windows 11 + macOS):**
  - CI (`.github/workflows/native.yml`) validates `natsu-core` across macOS,
    Windows, and Linux, and runs `natsu-gpui` formatting, strict Clippy
    (`-D warnings`), and tests on both **macOS and Windows** (plus an advisory
    Linux GUI job under `xvfb`).
  - Windows 11 local `npm run native:check` and M0–M4 manual checkpoints are
    green. M5 completes formal **ADR-2** `com.chenruot.natsu` takeover,
    Windows NSIS clean/upgrade/`/S /UPDATEPID` self-update verification, macOS
    `.dmg` signing/notarization/self-update verification, and 1–2 weeks of daily
    dogfooding.
- **Secondary target (Linux x64):**
  - Package generation (AppImage, `.deb`, `.rpm`) is wired in
    `scripts/package-native.mjs` and `.github/workflows/native-release.yml`
    (promoted to formal Natsu naming in M5). Historical Ubuntu 24.04 ARM64 VM
    smoke testing covered basic launch/UI; full Wayland/X11 desktop integration
    (Linux tray, Close to tray, Wayland global shortcuts) is explicitly scoped
    to Post-Cutover.
- **Tauri retirement (ADR-4):**
  - `.github/workflows/native-release.yml` becomes the formal Natsu release
    pipeline in M5, while `release.yml` (Tauri) stays as a temporary fallback
    until the Tauri code is removed. ADR-4 originally set that for right after
    M5 cutover sign-off.
  - **2026-12-23:** the owner decided to start the removal early, before M5
    sign-off. The M5 acceptance and dogfooding conditions are not yet met and
    stay open in [verification](verification.md). Nothing has been deleted yet;
    the removal will be planned in a separate issue.
  - Until then the Tauri app takes no work of any kind, bug fixes included. See
    the [desktop policy](../../AGENTS.md#desktop-policy-gpui-only-tauri-pending-removal)
    for the two exceptions.
