# Natsu Native (GPUI)

Natsu Native is the Rust + GPUI desktop application (`crates/natsu-core` +
`crates/natsu-gpui`). Native builds use their own Cargo workspace and lockfile
under `crates/natsu-gpui/Cargo.toml`.

Following completion of milestones M0–M4 (see the
[GPUI migration roadmap](gpui-migration-roadmap.md)), the GPUI desktop app is
Natsu's only desktop app, on **Windows 11 and macOS** (with Linux secondary).
Its M5 acceptance checks are still open. The former React/Tauri app was removed
in December 2026; see [ADR-4](parity.md#platform-and-distribution).

## Requirements

- Node.js 22+ and Rust installed via `rustup` (`rust-toolchain.toml` pins the toolchain version and `rustup` selects it automatically).
- On Windows 11, Visual Studio C++ Build Tools (`x86_64-pc-windows-msvc`).
- On macOS, Xcode with macOS components.
- On Linux, D-Bus headers and `pkg-config` (`libdbus-1-dev` and `pkg-config` on
  Debian/Ubuntu) for core checks; GUI builds additionally require Wayland/X11,
  Vulkan, ALSA, Fontconfig, FreeType, and OpenSSL development headers.
- At least one installed, signed-in agent CLI. See [provider setup](../providers.md).

The native commands do not require `npm install` or a frontend build.

Fenced `mermaid` blocks render as native diagrams in Markdown previews and
conversations. See [Mermaid diagrams](mermaid.md) for examples and limitations.
For interactive visuals, use `/visualize` in an idle local desktop conversation
or ask a Mono directly. See [session visuals](visuals.md),
[feature parity and status](parity.md), and the
[native release notes](preview-release-notes.md).

## Monos

A Mono's **Overview** tab brings together its current activity, a contribution
calendar, today's work, upcoming habits and new documents. **Sub-agents** lists
the sessions it launched, with their model, provider, checkout and state. Monos
are prompted to delegate longer tasks to background sessions, whose final
reports return to the Mono chat.

Contribution counts come from the Mono's sessions, including saved history:
commits and pull requests opened, merged or reviewed through supported agent
tools. Opened pull requests are checked for later merges through the GitHub CLI.
Records are stored in `natsu.db.gpui.sqlite3` alongside native preferences
when using the installed desktop database.

In the Mono's **Settings → General → Heartbeat** section, **Check in on its own**
controls inactivity checks. They are enabled by default with a 30-minute quiet
interval; choose 15 minutes, 30 minutes, 1 hour or 2 hours, or turn them off.
While the native app is running, an idle Mono with an existing conversation can
review sessions, notes and inbox changes in its assigned projects and suggest
up to two follow-ups. It can also perform recurring checks already described
in its soul's standing instructions. New work is proposed for the user to accept.

Heartbeats keep the Mono's selected permission mode and use its provider account,
with a smaller model when its catalog offers one. Quiet checks leave no report
or retained side session, and repeated quiet results extend the interval up to
four hours. Recent suggestions and the last check time are saved in the Mono's
`heartbeat.json` file to avoid repeating the same follow-ups after a restart.
Scheduled habits take priority over heartbeats. Live scheduler and provider
checks are tracked in [verification](verification.md).

## Develop

From the repository root:

```sh
npm run native:dev
```

Development uses an isolated database. To open a particular project:

```sh
npm run native:dev -- --cwd /path/to/project
```

Type `r` then Enter in the terminal to rebuild and restart. The current app stays
open until the new build succeeds. Ctrl+C stops the app and runner. There is no
hot reload or automatic rebuild on save.

On macOS, the command packages and launches the `.app` bundle. Other platforms
launch the executable directly.

## Build

```sh
npm run native:build
```

This creates an optimized build without launching it. **The release app uses the
installed Natsu database (`com.chenruot.natsu/natsu.db`), and changes save
there.** No extra flags are needed.

Per **ADR-2**, M5 release packaging transitions the native app to directly take
over the formal `com.chenruot.natsu` application identity, install paths, and
updater channel while keeping development builds isolated under
`Natsu Development/`. Local source builds are signed locally without Apple
notarization or configured automatic updates. Linux and Windows builds produce a
standalone executable under `crates/natsu-gpui/target/release/`.
`CARGO_TARGET_DIR` and `CARGO_BUILD_TARGET` can change these output paths.

The `.github/workflows/native.yml` GitHub Actions workflow runs cross-platform
checks for `natsu-core` (macOS, Windows, Linux) and `natsu-gpui` (macOS and
Windows required, Linux advisory).

## Data and configuration

Development stores `natsu.db` under:

| Platform | Development directory |
| --- | --- |
| macOS | `~/Library/Application Support/Natsu Development/` |
| Linux | `$XDG_DATA_HOME/Natsu Development/`, or `~/.local/share/Natsu Development/` |
| Windows | `%LOCALAPPDATA%\Natsu Development\` |

`NATSU_NATIVE_DATA_DIR` overrides this development directory.

Release builds open `com.chenruot.natsu/natsu.db` under macOS Application
Support, Linux's XDG data directory, or Windows' `%APPDATA%`. The app shares the
desktop schema and session IDs. GPUI preferences are saved beside the database
in `natsu.db.gpui.sqlite3`.

[Models, usage and cost of saved turns](usage-backfill.md) covers what
Statistics reads from a turn and how to correct turns saved by earlier builds.

Supported desktop preferences and workspace state (theme, language, projects,
model defaults, terminal shell, and Swarm model preferences) are automatically
imported from legacy Tauri webview storage on macOS, Linux, and Windows
(WebView2 `Local Storage/leveldb`). Real Windows 11 WebView2 profile migration
was verified in M3. Once a clean import finishes while legacy Tauri is closed, a
migration marker is recorded so subsequent native edits are never overwritten.
Single-instance locking and a concurrent-Tauri guard prevent both apps from
opening `natsu.db` simultaneously.

The Windows WebView2 reader always reads a temporary copy of localStorage.
Close any running legacy Tauri instance before launching GPUI for the first time
on a production database so the snapshot is complete. See
[verification](verification.md) for recorded checks and the M5 regression
matrix.

To inspect the installed database without opening a window or changing it, use
the executable from a release build:

```sh
crates/natsu-gpui/target/release/natsu-gpui --check-data
```

On Windows, the terminal supports choosing `cmd` or `pwsh` per tab (and setting
a persistent default from the terminal `+` menu, imported from legacy
`natsu.terminalShell`). By default it resolves PowerShell 7 (`pwsh.exe`), then
Windows PowerShell (`powershell.exe`), falling back to `COMSPEC`/`cmd.exe`; a
`SHELL` environment variable pointing to an installed native executable
overrides this order. Missing executables and Unix-only shell paths are ignored.

Provider CLI paths can be changed in Settings → Providers. CLI authentication
continues to use each provider's existing sign-in.

## Checks and fixtures

```sh
npm run native:check
```

This runs the script tests, Rust formatting, strict Clippy and native tests.
See [verification](verification.md) for individual commands, optional provider
checks, the M5 E2E regression checklist, and recorded results.

A synthetic long-history fixture uses development data and makes no provider
request:

```sh
NATSU_NATIVE_DATA_DIR=/tmp/natsu-native-lab npm run native:dev -- --fixture
```

Fixtures are refused with production data. Use a fresh temporary directory when
you want an empty fixture store.

## Contributing

See [architecture](migration.md) for the crate boundaries, finalized ADR
decisions, and renderer patches, [feature parity and status](parity.md) for
current status and remaining work, and the
[GPUI migration roadmap](gpui-migration-roadmap.md) for milestone tracking. The
[session visuals guide](visuals.md) documents the agent-facing visual API and
examples.
