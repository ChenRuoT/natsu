# Native verification

Active verification guide and M5 release-cutover checklist for Natsu's Rust +
GPUI desktop app (`crates/natsu-core` + `crates/natsu-gpui`). See the
[GPUI migration roadmap](gpui-migration-roadmap.md) for milestone status and
finalized ADR-1 – ADR-4 decisions, and [feature parity and status](parity.md)
for platform coverage.

---

## Natsu M0–M4 verification summary (December 2026)

| Milestone | Scope verified | Platform & status |
| --- | --- | --- |
| **M0** | Build/test baseline, IME, window/DPI, `--fixture` long history, live Claude Code / Codex / Antigravity / `dsh` smoke turns ([windows-spike-report.md](windows-spike-report.md)) | Windows 11 — **Passed (Go)** |
| **M1** | All 27 Windows test failures resolved, Windows Job Object (`KILL_ON_JOB_CLOSE`), registry `PATH` refresh, cross-platform resource/process snapshot, Windows `cmd`/`pwsh` shell picker & foreground detection, tri-platform `native.yml` CI, `npm run native:check` green | Windows 11 — **Passed** (live PATH/Job Object manual checks carried into M5 §2) |
| **M2** | Windows system tray & Close to tray, WinRT Toast notifications + click routing, `PlaySoundW` sound, Win32 `RegisterHotKey` Quick Composer, ADR-1 HTML safe browser preview card (PR #40) | Windows 11 — **Passed** (legacy HTML preview card manual check carried into M5 §2) |
| **M3** | Opacity compositing fix, live transparency toggle fallback, terminal/composer/editor IME composition, single-instance lock (`--cwd` handoff & admin/standard mix), concurrent Tauri conflict guard, real Windows 11 WebView2 preference migration + marker | Windows 11 — **Passed** (multi-DPI & half-day endurance carried into M5 §5) |
| **M4** | Shared `natsu.db` v19+ alternating Tauri/GPUI reads/writes, full `/swarm` (`SwarmCard`, `SwarmBoard`, text selection, `natsu swarm` CLI & `natsu swarm mcp`, `observe_write` + whole-checkout boundary enforcement, Merge/Retire/Resume), Antigravity quota + token backfill, Claude `claude auth status` + token login + `unifiedWindows` quota, `dsh` scratch probing/titles, first-launch onboarding, worktree removal guard (**PR #69** manual verification) | Windows 11 — **Passed (M4 closed 2026-12-11)** |

---

## M5 E2E regression and dogfooding checklist

> **Cutover gate:** Complete all required **Windows 11** and **macOS** checks
> below (plus Linux packaging checks) before M5 cutover sign-off and ADR-4
> Tauri code cleanup. Update checkboxes with date, build revision, and notes as
> each item is verified.
>
> **Update, 2026-12-23:** the owner decided to start the ADR-4 removal before
> this gate is met. That decision does not pass any item below; the checks are
> still required for M5 sign-off.

### 0. Automated CI and local pre-flight

- [ ] **Windows 11 local check:** `npm run native:check` passes (script tests, `cargo fmt --check`, strict `clippy -D warnings`, `natsu-core` + `natsu-gpui` tests, `i18n_coverage`).
- [ ] **macOS local check:** `npm run native:check` passes, plus headless Metal test `overlapping_shell_pane -- --ignored`.
- [ ] **Cross-platform CI (`.github/workflows/native.yml`):** green for `natsu-core` and `natsu-gpui` across `windows-latest`, `macos-latest`, and `ubuntu-latest` (including strict, required `desktop-linux`).
- [ ] **Release verifier (`verify_native_update`):** signed manifest and all six updater targets (`darwin-aarch64-app`, `darwin-x86_64-app`, `windows-x86_64-nsis`, `linux-x86_64-appimage`, `linux-x86_64-deb`, `linux-x86_64-rpm`) pass verification in `.github/workflows/native-release.yml`.

### 1. Primary providers E2E matrix (Windows 11 & macOS)

For each primary provider below, verify in a real project checkout (using an
isolated dev DB first, then production `natsu.db` during dogfooding):

| Provider | Scenarios to verify | Windows 11 | macOS |
| --- | --- | --- | --- |
| **Claude Code** (`stream-json`) | `claude auth status` detection (OAuth / token / API key), 6h model catalog cache, streaming reply, multi-turn resume across app restart, Stop/cancellation, steering, compaction, rewind, supervised approval & question prompt, MCP tool confirmation, `unifiedWindows` 5h/weekly quota footer | [ ] | [ ] |
| **Codex** (`app-server`) | Model catalog & reasoning/effort selector, streaming reply, multi-turn resume across restart, Stop/cancellation, steering, compaction, rewind, approval & question prompt, MCP tool confirmation (including `natsu_swarm` in `/swarm`) | [ ] | [ ] |
| **Antigravity (`agy`)** (`ACP`) | Model catalog discovery, streaming reply, multi-turn resume across restart, Stop/cancellation, `agy -p /usage` 5h/weekly quota footer (plus unauthenticated/missing-CLI state), token & cache usage display and history backfill from `~/.gemini/antigravity-cli/conversations/*.db` | [ ] | [ ] |
| **DeepSeek Harness (`dsh`)** (`ACP`) | Binary discovery (`PATH` / Node global managers / Desktop launcher), catalog & title probing isolated in `harness_scratch_dir` (no workspace dirtied), streaming reply, multi-turn resume, Stop/cancellation, automatic session title generation | [ ] | [ ] |
| **Grok Build (cursor-agent)** (`ACP`) | Model catalog discovery, streaming reply, multi-turn resume across restart, read-only Plan mode, Stop/cancellation, approval behavior | [ ] | [ ] |
| **OpenCode** (`HTTP/SSE v1/v2`) | Server startup/reuse & model catalog discovery, streaming reply, multi-turn resume across restart, Stop/cancellation, shared-server child-env isolation (no leaked Swarm control env) | [ ] | [ ] |

### 2. Core features and multi-agent workflows (Windows 11 & macOS)

| Area | Verification steps | Windows 11 | macOS |
| --- | --- | --- | --- |
| **Automations** | Create, edit, and enable a scheduled automation; verify scheduled run executes with the configured provider/model, emits native notification/sound, records run output, and recovers across app restart without duplicate triggers | [ ] | [ ] |
| **Mono** | Open Overview (activity + contribution calendar), Sub-agents, and Documents tabs; trigger background delegation and verify final report returns to Mono chat; verify Heartbeat check-in (retains permission mode, suppresses quiet runs, persists `heartbeat.json`); test native `/visualize` / `visual_show` document and ADR-1 legacy HTML safe browser preview card (Windows) | [ ] | [ ] |
| **Swarm (`/swarm`) & Worktrees** | Plan → Start → multi-worktree execution (`natsu/swarm-*`); verify `natsu swarm` CLI & `natsu swarm mcp`; confirm mid-turn `observe_write` and end-of-turn/pre-merge boundary enforcement block out-of-scope edits; verify card Merge/Retire cleans worktrees & branches; verify active-session worktree removal guard; restart mid-run and verify paused → Resume | [ ] | [ ] |
| **Usage Statistics page (M5)** | Open Usage Statistics in Settings; switch `24h` / `7d` / `30d` / `365d` ranges and provider filter (`All providers` vs individual provider); switch metric tabs (Input tokens, Output tokens, Cache hit rate, Turn cost) and verify activity chart updates; verify model breakdown table (turns, input/output, share, speed tokens/s while the model writes, reported vs estimated cost); edit custom per-model rates and confirm persistence after restart; verify efficiency frontier plot (speed in output tokens/s vs expense, toggling cost USD/1k output tokens and load input/output ratio with automatic load fallback when unpriced), Refresh button, forked-turn deduplication parity with Tauri `natsu.db`, empty/loading/error states, and `en` / `zh-CN` localization | [ ] | [ ] |
| **Desktop & terminal integrations** | Windows 11: system tray & Close to tray, WinRT Toast click routing, `PlaySoundW`, `Ctrl+Shift+Space` Quick Composer, `cmd`/`pwsh` tab choice & foreground-process close confirmation, registry `PATH` hot-refresh without restart, Job Object cleanup on forced kill. macOS: Notification Center + sound + Dock badge, Quick Composer global hotkey, terminal placement/split/drag-out/close confirmation | [ ] | [ ] |

### 3. Remote SSH (`host/`) and Mobile QUIC pairing (Windows 11 & macOS)

| Area | Verification steps | Windows 11 | macOS |
| --- | --- | --- | --- |
| **Remote SSH with `host/`** | Add/connect SSH remote host; verify `host/` install or update on remote machine (`127.0.0.1:3774` loopback daemon); browse remote files and Git status/diff; run and resume a remote provider session; verify disconnect/reconnect recovery and restoration after desktop restart | [ ] | [ ] |
| **Phone access on a host (Natsu Mesh)** | In Settings → Connections, turn on **Phone access** for a connected host with a phone paired only to the desktop: it is named and must be confirmed. The host's projects then leave that phone (also after restarting the desktop, and with the host offline). Pair the phone from the host's code; revoke it there and confirm it has no way back in through the desktop | [ ] | [ ] |
| **Phone approvals** | Answer an approval from the phone: the desktop card goes and the chat says which phone decided. A shortened request offers Deny only; one already answered says who answered; Stop from an old screen does not end a newer turn | [ ] | [ ] |
| **Mobile QUIC pairing (`UDP 38416`)** | Generate `natsu://pair?i=...` QR/link on desktop; pair mobile companion; verify live session list, streaming transcript sync, sending message & Stop from phone, offline-draft reconnect behavior, and unpair/re-pair cleanly | [ ] | [ ] |

### 4. ADR-2 takeover, packaging, installation, and self-update

#### Windows 11 (NSIS — `scripts/native-installer.nsi` & `scripts/package-native.mjs`)
- [ ] **Windows Codex Mono upgrade ([#43](https://github.com/ChenRuoT/natsu/issues/43))** — In a disposable profile with a Tauri Mono and legacy hard-linked credentials, close Tauri and start GPUI. Before opening the Mono, verify `fsutil hardlink list "%USERPROFILE%\.codex\auth.json"` in cmd shows only the account path. Repeat for a custom `CODEX_HOME`, named account and `.credentials.json` where present. Complete `codex login` without `persist_failed`, continue the old conversation, refresh and restart both patched desktops in turn. Confirm the new login is visible, the private thread stays private and no hard link returns. Check the explicit error on machines without file symlink rights.
- [ ] **Exit and deletion (#44)** — In a disposable profile select three chats including one busy chat. Try Delete, Backspace and the context menu, cancel each, then confirm only a test selection. With Close to tray enabled and the icon visible, check Quit and Install Update with a live agent, a hidden terminal running a command and an unsaved file. Cancel and keep running in the tray must preserve them. Quit When Finished must put the window away (tray on Windows, hidden on macOS, minimized on Linux), let the turn end, still reach the paired phone, then quit after about a minute; reopening the window meanwhile must ask instead of closing it. After a confirmed quit check that all application-owned children exit.
- [ ] **Navigation and files (#45–#47, #59)** — Switch file tabs between beside-chat and top-bar modes, open two links, retain a dirty buffer and toggle Mono rail pins. Restart. Hover a code-labelled web link, open a Windows file URI with spaces, and check a version string stays plain. Edit UTF-16 LE/BE files with mixed endings and inspect the saved bytes. Verify a GBK sample stays read-only, a BMI CSV opens as text, a spaced path opens externally and an external Markdown edit preserves the visible paragraph.
- [ ] **Search (#54)** — In a temporary Git project put a binary match before an untracked text match. Include an ignored file, UTF-16 and GBK fixtures. Check the page and floating panel, exact totals, lower bounds, Show more and cancellation. In a long chat find a two-character Chinese phrase with Ctrl+F. Navigate older messages in both directions and dismiss without changing the composer.
- [ ] **Resource pressure (#55)** — With an agent, hidden terminal and Swarm working, switch away. On an isolated test system, verify sustained high physical or committed memory produces a single permitted notification, opens Running work, appears on the Swarm status line and clears after recovery. Repeat with notifications muted. No job should be stopped. Check that the Windows panic marker in `%LOCALAPPDATA%\com.chenruot.natsu\logs\gpui.log` contains only time, version and a source filename with line and column.
- [ ] **Mixed reports** — Exercise a scheduled Mono with only USERPROFILE (#52), stopped Operator calls (#56), non-Git and shared changes (#57), a Chinese memory topic (#61), action text and worktree warnings on light and dark themes (#62), and an overlapping local writer during Swarm merge (#64). Keep design proposals separate from this pass.
- [ ] **Clean install:** Run NSIS installer on a clean user profile; confirm formal **Natsu** branding (install path, Start Menu/Desktop shortcuts, Add/Remove Programs entry, Windows AUMID `com.chenruot.natsu`, no `Monocode Native` or preview strings).
- [ ] **Upgrade over legacy Tauri (ADR-2):** Install over an existing Tauri Natsu installation with populated `natsu.db` and WebView2 `localStorage`; verify legacy preferences (theme, language, open projects, model defaults, `natsu.terminalShell`, `natsu.swarm.modelPreferences`, `natsu.statistics.modelRates`) import automatically on first launch and write the migration marker; confirm subsequent native edits are never overwritten; confirm existing sessions/projects/Swarms load intact.
- [ ] **Guards & isolation:** Verify single-instance launch handoff (`--cwd`, waking minimized/tray-hidden window), concurrent-Tauri conflict dialog when Tauri is already running on `natsu.db`, and isolated `Natsu Development` DB under `npm run native:dev`.
- [ ] **Silent self-update (`/S /UPDATEPID`):** Publish via `.github/workflows/native-release.yml` (`stable/latest.json`, `native-v*` tag, `mark_latest` off until cutover), install version `N`, trigger update to `N+1` via **Settings → General → About**; verify signature check, clean app quit, silent `/S /UPDATEPID=<pid>` binary swap (with reversible `Natsu.previous.exe` rollback if locked), automatic relaunch into `N+1`, and preserved data/preferences.
- [ ] **Uninstall:** Run `Uninstall.exe`; confirm binaries, shortcuts, and registry keys are cleanly removed while `%APPDATA%\com.chenruot.natsu` user data remains intact.

The opt-in Windows test below runs the installed Codex executable in temporary directories with synthetic input. It makes no model request and does not exercise OAuth. Set `NATSU_TEST_CODEX_CLI` in the current shell to the absolute path of the installed `codex.exe`. Run it on a machine with file symlink permission.

```powershell
cargo nextest run --manifest-path crates/natsu-gpui/Cargo.toml --config-file .config/nextest.toml --locked --cargo-profile native-dev -p natsu-core --run-ignored ignored-only codex_cli_login_survives_a_legacy_mono_upgrade
```

For an offline history check, use a separate disposable profile with a synthetic legacy rollout in `codex-monos/default`. Keep the thread ID and a copy of the rollout outside the profile. After credential repair, compare the saved bytes before starting the CLI. Set both `CODEX_HOME` and `CODEX_SQLITE_HOME` to that private home in the child only. Start a fresh `codex app-server` over stdio and call `thread/resume` by ID without a history or path override. Verify the original user and assistant messages. With a CLI supporting `thread/inject_items`, append a synthetic item, close the process, then check the same file and confirm that no rollout appeared in the ordinary account. This exercises persistence without a model turn.

#### macOS (`.dmg` — Apple Silicon `aarch64` & Intel `x86_64`)
- [ ] **Signed & notarized `.dmg`:** Mount `.dmg`, drag `Natsu.app` to `/Applications`, verify code signature (`codesign --verify`), notarization/stapling, Gatekeeper (`spctl --assess`), and formal **Natsu** branding (no `Monocode Native` leftovers).
- [ ] **Upgrade over legacy Tauri (ADR-2):** Replace existing Tauri `Natsu.app`; confirm WebKit `localStorage` preferences import automatically with migration marker, `natsu.db` sessions remain intact, and single-instance / concurrent-Tauri guards work.
- [ ] **In-app self-update:** Update from version `N` to `N+1` via **Settings → General → About** (`darwin-aarch64-app` / `darwin-x86_64-app`); confirm signed manifest check, atomic `.app` swap, automatic relaunch, and intact notifications/Dock badge.

#### Linux x64 (AppImage, `.deb`, `.rpm`)
- [ ] **Packaging & branding:** Verify AppImage, `.deb`, and `.rpm` install cleanly with formal **Natsu** naming (`.desktop` entry, icon, launcher wrapper, `native-install.json`).
- [ ] **Self-update:** Verify AppImage atomic in-place replacement; verify `.deb` (`dpkg -i`) and `.rpm` (`rpm -U`) update via `pkexec` (and verify cancelling `pkexec` leaves the current version installed).

### 5. Daily dogfooding gate (1–2 weeks before cutover)

- [ ] **Windows 11 daily dogfooding (1–2 weeks):** Daily Natsu development exclusively on GPUI — multi-monitor mixed DPI (100% / 125% / 150% / 200%), Win11 Snap Layouts, Chinese IME across composer/editor/terminal, 10k-message transcripts, concurrent agents/terminals. Check `%LOCALAPPDATA%\com.chenruot.natsu\logs` and `NATSU_FRAME_LOG` for memory/VRAM stability, crashes, or leaked child processes.
- [ ] **macOS daily dogfooding (1–2 weeks):** Daily development on GPUI — Spaces/external displays, IME, long transcripts, concurrent agents/terminals, sleep/wake display-link recovery. Check `~/Library/Logs/Natsu` for repaint/hang diagnostics.
- [ ] **Zero open P0/P1 blockers:** All regression bugs resolved → approve M5 Cutover → execute **ADR-4** Tauri code cleanup (`src/`, `src-tauri/`, Tauri-only workflows).

---

## Local checks

Run the complete native check from the repository root:

```sh
npm run native:check
```

`npm run native:test` uses `cargo-nextest` when installed (running each test in
its own process with test groups in `.config/nextest.toml`), falling back to
`cargo test` (`natsu-gpui` with `--test-threads=1`).

For focused work, run the relevant part:

```sh
npm run native:test:dev
cargo fmt --manifest-path crates/natsu-gpui/Cargo.toml --all --check
cargo clippy --manifest-path crates/natsu-gpui/Cargo.toml --locked -p natsu-core -p natsu-gpui --all-targets --profile native-dev -- -D warnings
npm run native:test
cargo test --manifest-path crates/natsu-gpui/Cargo.toml --locked -p natsu-gpui --profile native-dev --test i18n_coverage
```

On macOS with a Metal device, the renderer regression opens no window:

```sh
cargo test --manifest-path crates/natsu-gpui/Cargo.toml --locked -p natsu-gpui --profile native-dev overlapping_shell_pane -- --ignored
```

To run the read-only installed desktop preference check explicitly (ignored by
default because it reads personal storage):

```sh
cargo test --manifest-path crates/natsu-gpui/Cargo.toml --locked -p natsu-core --profile native-dev installed_desktop_dir_reads -- --ignored
```

## Optional runtime checks

The provider smoke example uses an existing CLI login. `--models` only discovers
the catalog; without it, the example makes two real provider requests and checks
streaming and resumed context:

```sh
cargo run --manifest-path crates/natsu-gpui/Cargo.toml --locked -p natsu-core --profile native-dev --example provider_smoke -- cursor --models
cargo run --manifest-path crates/natsu-gpui/Cargo.toml --locked -p natsu-core --profile native-dev --example provider_smoke -- cursor
```

To inspect an installed `natsu.db` without opening a window or modifying it:

```sh
crates/natsu-gpui/target/release/natsu-gpui --check-data
```

For long-history interaction, use the isolated fixture from the
[native guide](README.md#checks-and-fixtures). Check typing and scrolling while a
separate real session streams, then switch tabs and verify draft/viewport state,
Stop, and saved history after relaunch. Synthetic history is not sent to
providers.

---

## Historical upstream verification log (Oct–Nov 2026, Monocode Native previews)

> *Archive note:* The dated records below preserve upstream pre-fork
> verification snapshots from `hardbeat920/monocode` (October–November 2026)
> before the Natsu rebrand and M0–M4 Windows/Swarm milestones. Crate names,
> paths, and links inside these entries are kept historically accurate.

### Initial macOS baseline — October 22, 2026

Status recorded on October 22, 2026, on macOS Apple Silicon. These were local
results, not a release certification.

| Check | Result |
| --- | --- |
| Complete native check (`npm run native:check`) | Passed |
| Native script tests (`npm run native:test:dev`) | 19 passed, including development restarts, bundle data modes and dependency guards |
| Native Rust formatting and strict Clippy | Passed for core and GPUI, including all targets |
| Native core tests | 547 passed, 1 ignored |
| GPUI tests | 551 passed, 11 ignored |
| Editor asset regeneration and smoke checks | Passed, including large-file diff highlighting |
| Remote checks | 50 core tests, 25 native runtime/UI tests, Connections and secret-input regressions passed; isolated Node-host and loopback SSH fixtures also passed |
| Host suite | 112 passed, 6 skipped |
| Production frontend | 5,560 tests passed, 13 skipped; TypeScript and production build passed under Node 24 |
| Production Rust workspace | 698 tests passed, 1 SSH fixture ignored; formatting and strict Clippy passed |
| Production macOS packaging | Tauri release `.app` built and its local ad-hoc signature verified |
| Native macOS commands | `native:dev` built and launched; `native:build` produced an optimized app without launching it; both bundle signatures verified |
| Native database defaults | Dev opened `Monocode Development/monocode.db`; release `--check-data` read the production database without migration |
| Native UI and chat | Provider order, live Codex streaming, Stop, saved history after relaunch, resumed provider context, and file preview/source passed |
| Native release UI | Restored existing workspace and conversation history from a consistent production database snapshot |
| macOS notifications | Reminder appeared in Notification Center; opening it returned from Settings to the matching chat and cleared the reminder |

The ignored tests required explicit SSH/host fixtures, a Metal device or a
manual frame-cost measurement. Cargo reported an upstream future-compatibility
advisory for `block 0.1.6`.

### Desktop preference migration — October 23, 2026

On Linux, all 27 automated desktop preference tests and strict core Clippy
(`--all-targets`, `--profile native-dev`, `-D warnings`) passed. The installed
Linux WebKitGTK preference store was readable. Synthetic fixtures verified that
WebView2 reads preserve source filenames and contents with the source database
both open/locked and closed, and that empty origins do not hide saved
preferences. A WebKitGTK fixture also verified eight saved projects reach the
restored native workspace. The full core suite passed serially: 557 passed,
1 ignored. (Real Windows 11 WebView2 migration was subsequently verified in
Natsu M3 on 2026-12-10.)

### Preview 1 candidate — October 25, 2026

The [native CI run for `b106d32b`](https://github.com/hardbeat920/monocode/actions/runs/40185511105)
passed. It checked core on macOS, Linux and Windows, and formatting, strict
Clippy, tests and a GUI build on macOS. The same revision passed all 657 GPUI
tests locally, with 11 ignored, plus formatting and strict Clippy.

A Linux ARM64 source build was launched and exercised in an Ubuntu 24.04 Noodle
VM. Rust 1.98 avoided a compiler failure with Rust 1.99.1, and a VM-specific
shared-memory workaround with software OpenGL enabled rendering.

### Windows title bar — October 27, 2026

On Windows 10 22H2 x64, a `native-dev` build was launched and its title bar
exercised by hand (`WM_NCHITTEST` caption, client area, caption buttons, resize
edges, drag, double-click maximize/restore, screen-edge snap). At that revision,
668 of 684 GPUI tests passed and 16 failed on `f23cb29c` (later expanded to 27
and fully resolved in Natsu M1).

### Preview 10 candidate — October 29, 2026

The code at [`bc8c73da`](https://github.com/hardbeat920/monocode/commit/bc8c73daa3eeea03171a402ecdca5f1d1f7e89e7)
passed the complete native check locally on macOS Apple Silicon with Rust
1.99.1, and all jobs in the
[native preview workflow](https://github.com/hardbeat920/monocode/actions/runs/40900397284)
and [main CI workflow](https://github.com/hardbeat920/monocode/actions/runs/40900397314)
passed (29 script tests, 640 core tests + 2 ignored, 747 GPUI tests + 11
ignored). Post-review fixes passed locally with 644 core tests (2 ignored) and
748 GPUI tests (11 ignored).

### Preview 11 candidate — October 30, 2026

Release-review fixes based on `dbec0c5f` passed locally on macOS Apple Silicon
with Rust 1.97.1 (29 script tests, 650 core tests + 2 ignored, 761 GPUI tests +
11 ignored, 25 shared phone-link tests in both workspaces, 0 native RustSec
vulnerability matches).

#### Long-history CPU comparison (Preview 10 vs Preview 11 candidate)

Measured with `pane_motion_frame_cost_with_long_history` across 80 animation
positions in a 10,000-message conversation (< 100 visible rows rendered):

| CPU measurement | Preview 10 | Candidate |
| --- | --- | --- |
| Median of run p50 values | 12.27 ms | 11.87 ms |
| Median of run p95 values | 13.20 ms | 12.72 ms |
| Range of run p95 values | 12.41–13.28 ms | 12.56–13.65 ms |

### Preview 13 candidate — November 3, 2026

Source revision `4550fded` passed the complete native check locally on macOS
Apple Silicon with Rust 1.97.1 (29 script tests, 666 core tests + 2 ignored,
829 GPUI tests + 11 ignored, 3 wheel-scroll integration tests) and passed the
[candidate native workflow](https://github.com/hardbeat920/monocode/actions/runs/41643529160)
with Rust 1.99.1.

### Preview 14 candidate — November 5, 2026

Source revision
[`da39885e`](https://github.com/hardbeat920/monocode/commit/da39885e5503a924647bd19b2a2376bc15eea0c0)
passed every native-check stage locally on macOS Apple Silicon with Rust 1.97.1
and Node 26.9.0 (29 script tests, 671 core tests + 2 ignored, 843 GPUI tests +
11 ignored, 3 wheel-scroll integration tests), passed the
[candidate native workflow](https://github.com/hardbeat920/monocode/actions/runs/42036909502),
and published
[Preview 14](https://github.com/hardbeat920/monocode/releases/tag/native-v0.16.0-preview.14)
via the
[preview 14 release workflow](https://github.com/hardbeat920/monocode/actions/runs/42040307219)
(all 14 download and signature assets verified, public update feed serving
`0.16.0-preview.14`).
