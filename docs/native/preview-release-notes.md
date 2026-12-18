# Natsu Native (GPUI) Release Notes

Natsu's desktop application is built with Rust + GPUI (`crates/natsu-core` +
`crates/natsu-gpui`), unifying multi-agent conversations, terminals, Git/worktree
management, diff/code editing, and native visuals in a single native process.

## What's New in 0.1.0-beta.2

### Detached chat windows, tabs, and workspace sessions

- **Detached chat windows (#128 / #73):** move live chats into separate windows
  that share window chrome, tabs, and conversation surfaces, restore secondary
  tabs on restart, dock back from beside the window controls, and focus detached
  Swarm members without duplicating split panes.
- **Tab reuse and pinned chats (#128 / #48, #49):** current-tab reuse with
  protected smart previews, and pinned chats stay visible across projects and
  filters.

### Windows rendering, zoom, and desktop polish

- **Windows DirectX edge fades (#126 / #76):** real edge fades, side fades, and
  corner clips in the Windows DirectX renderer for the tool list, transcript,
  sidebar, and tab strip.
- **Fractional zoom layout (#127):** keep exact-fit text on one line at
  fractional DPI / zoom levels.
- **UI & safety fixes (#75 / #44, #45, #62):** theme-surface contrast for solid
  buttons, warnings, and image fades; live top-bar file tab and Mono rail
  preferences; confirmation prompts for destructive sidebar and exit actions;
  drained Windows provider input; and up-to-date foreground job tracking for
  hidden terminals.

### Swarm collaboration

- **Split-view member chats (#125 / #122):** open Swarm member conversations in
  a split beside the lead by default.
- **Quieter sidebar cues (#124 / #119):** exclude Swarm members from the native
  Working list and finished notifications.
- **Concurrency & resource safety (#75 / #55, #56, #64):** guard local provider
  turns against concurrent checkout merges, monitor background memory pressure
  for Swarm (with independent notice clearing and bounded Windows panic location
  logging), and reject out-of-turn operator calls with PowerShell guidance.

### Performance

- **Faster GPUI model picker (#123 / #91):** cache local CLI harness
  availability, deduplicate catalog probes, and warm up guarded B+ catalogs to
  seed the model picker immediately.
- **Lower idle editor overhead (#117):** skip unchanged local file reads during
  idle polls using file metadata and scope editor Git status queries to the open
  file instead of scanning the full repository.

### Search, Markdown, and file editor

- **Markdown currency preservation (#116):** preserve dollar signs in price
  ranges (`$1-$2`, `$1.50–$2.75`) and parenthesized amounts (`($7,800)`) without
  disabling inline math.
- **Chat and project search (#75 / #54):** find messages across history pages in
  the current chat; find new and encoded files in project search, distinguish
  incomplete indexes from exact counts, report skipped oversized/unreadable
  files, reap Git helpers when cancelled, and center result count/expand
  controls.
- **Editor & links (#75 / #46, #47, #57, #59):** preserve UTF-16 and mixed line
  endings, preview GBK safely, keep the visible Markdown paragraph anchored on
  disk refresh, route inline code links accurately with normalized Windows
  `file://` URIs, and surface incomplete change records even when the shelf has
  no files.

### Mono reliability and data safety

- **Windows Codex Mono upgrades (#75 / #43):** detach legacy credential hard
  links on Windows, preserve the first Mono login on the account, and reject
  redirected Mono storage before syncing.
- **Habits, outbox, and storage durability (#113, #114, #115, #118, #120, #129;
  #75 / #52, #61):** adopt legacy folders before scans with conflict protection,
  fsync temporary habit files before replacement, preserve unrecognized habit
  JSON fields and skip idle writes, keep inherited model settings in sync across
  composer and Mono pickers, unblock outbox delivery while a failed row awaits
  retry, preserve unchanged document readers across work refreshes, resolve
  Windows home consistently for scheduled work, and support Unicode memory
  topics.

## Core Highlights

### Swarm (`/swarm`) and multi-agent workflows

- Full native **`/swarm`** support: planning card (`SwarmCard`), live board
  (`SwarmBoard`) with turn-grouped posts, author accents, clickable `@member`
  mentions, text selection and copy, context percentage reporting, checkout
  occupancy prompts, and role/specialty model preferences in
  **Settings → Providers**.
- Local loopback control bridge supporting both `natsu swarm ACTION --json` and
  `natsu swarm mcp` (`board`, `post`, `add`, `merge`, `steer`, `stop`, `retire`,
  `respond`, `answer`, `finish`), with environment isolation for non-lead child
  processes.
- End-to-end write-scope boundary enforcement: mid-turn `observe_write` checks
  plus end-of-turn and pre-merge whole-checkout checkpoint diffs
  (`checkpoint/worker.rs`) with atomic three-way merge and crash-safe worktree
  removal guards (`worktree_removals`).

### Providers, usage, and onboarding

- Native transports and discovery for all **12 providers**, including **Claude
  Code**, **Codex**, **Antigravity (`agy`)**, **DeepSeek Harness (`dsh`)**,
  **Cursor**, **OpenCode**, **Grok**, **Pi**, **omp**, **fx**, **Hermes**, and
  **Devin**.
- **Claude Code:** supports `claude auth status` detection across token, API
  key, helper, third-party, and CLI logins; caches `unifiedWindows` 5h/weekly
  usage windows; cancels waiting browser logins cleanly; and gives processes a
  graceful exit window so rotating refresh tokens finish writing.
- **Antigravity (`agy`):** local 5h/weekly quota footer via `agy -p /usage` plus
  token and cache usage backfilling from local conversation history.
- **DeepSeek Harness (`dsh`):** scratch-directory catalog/title probing and
  session title generation.
- **Usage Statistics (M5):** native Usage Statistics page covering `24h` / `7d`
  / `30d` / `365d` time ranges, provider filters, input/output/cache/cost
  activity charts, per-model breakdown with custom rates, and efficiency
  frontier.
- **First-launch onboarding & appearance:** guided 3-step onboarding with
  project/history import, UI font selection (System / Sans / Serif), and
  consistent glass/opacity compositing.

### Windows 11, macOS, and desktop integration

- **Windows 11 first-class support:** Windows Job Object process-tree cleanup
  (`KILL_ON_JOB_CLOSE`), dynamic registry `PATH` / environment refresh without
  restarting Natsu, per-tab `cmd` / `pwsh` shell selection with foreground
  process close confirmation, system tray & **Close to tray**, WinRT Toast
  notifications with click-to-session routing, native sound (`PlaySoundW`),
  global Quick Composer hotkey (`Ctrl+Shift+Space`), IME composition in
  composer, editor, and terminal, and `mimalloc` memory management.
- **Terminals, tabs, and split sessions:** Bottom, Side panel, or Title bar
  terminal placement, **Split Terminal Right** (`Cmd/Ctrl+Shift+J`), drag-out
  preserving running shells, pinned-tab protection, and dashed draft borders.
- **Visuals and artifacts (ADR-1):** native GPUI `/visualize` interactive charts,
  tables, 2D canvas, and 3D scenes plus native Mermaid diagram rendering; legacy
  HTML artifacts on non-macOS open via a structured preview card in the default
  browser using sandboxed temporary files.
- **Single-instance and shared data safety:** single-instance launch handoff
  (`--cwd`), concurrent Tauri/GPUI database conflict guard, and automatic
  import of legacy Tauri WebView2 / WebKit preferences on upgrade.
- **Diagnostics:** opt-in frame profiling via `NATSU_FRAME_LOG` and
  `scripts/perf/frame-run.sh`, with rotating logs in the platform standard log
  directory (`%LOCALAPPDATA%\com.chenruot.natsu\logs` on Windows under ADR-2,
  `~/Library/Logs/Natsu` on macOS, `$XDG_STATE_HOME/natsu/logs` on Linux).

## Installation, upgrade, and updates

- **Platforms:** Windows x64 (NSIS installer), macOS Apple Silicon & Intel
  (`.dmg`), and Linux x64 (AppImage, `.deb`, `.rpm`).
- **No automatic updates yet:** this beta is published without an update feed,
  so **Settings → General → About** reports that updates are not configured.
  Download new versions from the GitHub release page.
- **macOS is not notarized:** the app is ad-hoc signed without an Apple
  Developer ID, so Gatekeeper blocks the first launch. Drag Natsu to
  Applications, then right-click it and choose **Open**, or run
  `xattr -cr /Applications/Natsu.app`.
- **Upgrading from Tauri (ADR-2):** Release builds directly take over
  `com.chenruot.natsu` and continue using your existing `natsu.db` database.
  Close any running legacy Tauri Natsu instance before upgrading or launching
  for the first time so legacy WebView2 / WebKit preferences import cleanly.
  Back up your `natsu.db` directory with the app closed before major upgrades.
- **Automatic updates:** Use **Settings → General → About** to check for and
  install signed updates. Windows NSIS updates run silently via
  `/S /UPDATEPID=<pid>` and relaunch automatically; Linux `.deb`/`.rpm` updates
  use `pkexec`. If an automatic update fails, download and run the installer
  directly.
- **Status and verification:** See [feature parity and status](parity.md) and
  [verification](verification.md) for current platform status and the M5
  regression matrix.

Please report the Natsu version, operating system/architecture, installation
format, provider, and reproduction steps with any issue. Remove credentials and
private conversation content from logs and screenshots.

---

*Lineage & attribution:* Natsu is an independent MIT-licensed fork and
continuation of `hardbeat920/monocode`. Historical upstream native release
inventories (including upstream `0.16.0-preview.13` and `0.16.0-preview.14`,
with contributions from `@keyCat`, `@Kaloyanes`, and upstream contributors) are
preserved in [preview-13-change-audit.md](preview-13-change-audit.md) and
[preview-14-change-audit.md](preview-14-change-audit.md); see [LICENSE](../../LICENSE)
and [NOTICE](../../NOTICE) for complete copyright and third-party notices.
