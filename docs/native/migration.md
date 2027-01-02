# Native architecture

`crates/natsu-core` and `crates/natsu-gpui` implement Natsu's Rust + GPUI
desktop application, Natsu's only desktop app on Windows 11 and macOS (Linux
secondary). Milestones M0–M4 are complete and the M5 acceptance checks are still
open. The former Tauri implementation was removed in December 2026 (**ADR-4**); its
last version is at the tag `tauri-final`.

## Code layout

| Location | Responsibility |
| --- | --- |
| `crates/natsu-core/` | Provider transports, persistence (`natsu.db` + sidecar), accounts, usage/statistics, Git/files, worktree lifecycle, worker checkpoints, Swarm domain/engine/control bridge, remote connections, single-instance lock, updater, and shared services |
| `crates/natsu-gpui/` | Native shell, composer, transcript, editor, terminal, Swarm UI, Usage Statistics UI, settings, system tray, notifications, Quick Composer, and platform UI |
| `crates/natsu-gpui/Cargo.toml` | Independent native Cargo workspace, profiles and dependency patches |
| `scripts/dev-native.mjs` | Development build and manual restart runner |
| `scripts/build-native.mjs` | Optimized build, parallel nextest/cargo test runner, and macOS bundling |
| `scripts/package-native.mjs`, `scripts/native-installer.nsi` | Cross-platform native packaging (NSIS, DMG, AppImage, `.deb`, `.rpm`) |
| `scripts/native-editor/`, `scripts/native-settings/` | Sources and generators for embedded JavaScript assets |
| `vendor/gpui-pre*/` | Pinned `gpui-pre 0.3.9` framework and minimal platform patches |

`natsu-core` has no Tauri or GPUI dependency. Keep provider, storage,
aggregation, and lifecycle behavior in core services, with UI work in GPUI
views. Development uses isolated data (`Natsu Development/`); release builds use
the installed desktop database (`com.chenruot.natsu/natsu.db`). See the
[native guide](README.md#data-and-configuration) for paths and commands.

All twelve providers are supported natively: Codex app-server, Claude
stream-json, OpenCode HTTP/SSE, ACP for Grok Build (`grok` and `cursor-agent`) / Antigravity / DeepSeek
Harness (`dsh`) / fx / Hermes / Devin, and Pi / omp RPC. They reuse each
provider's existing CLI authentication and conversation IDs.

## Finalized architecture decisions (ADR-1 – ADR-4)

The following decisions were finalized at M4 closure (2026-12-11) and govern M5
cutover (full details in Section 5 of
[gpui-migration-roadmap.md](gpui-migration-roadmap.md)):

- **ADR-1 (Non-macOS HTML artifacts):** Keep GPUI native `visuals` for
  interactive content plus a structured preview card that opens legacy HTML
  artifacts safely in the user's default browser via sandboxed temporary files.
  Do not embed a Windows WebView2 child window.
- **ADR-2 (Direct takeover of `com.chenruot.natsu`):** Release builds directly
  take over the `com.chenruot.natsu` app identity, install path, Windows AUMID,
  logs, and updater channel, automatically importing legacy Tauri WebView2
  preferences on upgrade while preserving isolated dev databases and single-
  instance / concurrent-Tauri guards.
- **ADR-3 (`vendor/gpui-pre 0.3.9` policy):** Stay pinned to `gpui-pre 0.3.9`
  through cutover with only minimal necessary patches; defer upstream GPUI
  major upgrades to Post-Cutover.
- **ADR-4 (Post-cutover Tauri cleanup):** Remove `src/`, `src-tauri/`, and
  Tauri-only release workflows immediately after M5 cutover sign-off (while
  retaining `host/`, `mobile/`, `crates/mobile-link/`, MIT dual copyright, and
  all third-party notices in [NOTICE](../../NOTICE)).
  **Update, 2026-12-23:** the owner decided to start the removal early, before
  M5 sign-off, and it was completed the same month (issue #239). The M5
  acceptance and dogfooding conditions are not yet met and stay open.

## Rendering and responsiveness

Keep provider I/O, parsing, file access and persistence off the UI thread.
Composer input should not rebuild the transcript. Transcript rows have stable
identities, bounded blocks and virtualized layout; streaming updates should
preserve the reader's position. Cancellation must remain responsive under load.

The editor embeds generated analysis and formatting bundles. After changing their
sources or dependencies, run `npm ci` and `npm run build` inside
`scripts/native-editor/`. The arcade games and composer runner come from
`scripts/native-settings/arcade/`; rebuild them from the repository root with
`node scripts/native-settings/build-arcade.mjs`. Generated bundles and their license
notices belong in the repository. Edit syntax colours directly in
`crates/natsu-gpui/assets/editor-palettes.json`.

## Framework patches

GPUI and its platform crates are pinned to `gpui-pre` 0.3.9 (ADR-3). Local Apple
renderer patches cover alpha blending, font matching, backdrop blur and shadows.
The headless Metal regression is documented in [verification](verification.md).
The DirectX renderer in `vendor/gpui-pre-windows` carries two patches that
match the Apple renderer: backdrop blur, and group masks (edge fades, side fades
and corner clips, #76). Group masks snapshot only the strips a ramp covers, before
and after the group is drawn, and mix them back, so a fade shows the real chat
surface over Windows' glass. Their markers live in `gpui-pre/src/scene.rs`; text
reveal and project-background markers stay macOS-only. Any further patch must be
documented here and in [NOTICE](../../NOTICE).

In `vendor/gpui-pre/src/text_system/line_layout.rs`, the wrap comparison allows
one floating-point step for device-pixel conversion at fractional zoom. This
keeps exact-fit text beside inline code on one line. Both `line_layout.rs`
(`compute_wrap_boundaries`) and `line_wrapper.rs` (`wrap_line` and
`truncate_wrapped_line`) also replace the Latin-only `is_word_char` heuristic
with Unicode UAX #14 line breaking via `unicode-linebreak` and
`unicode-segmentation` (matching upstream `zed-industries/zed#64624`), so CJK
closing punctuation does not start a line and opening punctuation does not stay
orphaned at a line end. The native Markdown `rich_wrap_tests` cover fractional
zoom, narrow-column wrapping, and UAX #14 CJK punctuation boundaries.

`vendor/pulldown-cmark` carries `pulldown-cmark 0.13.6` with upstream
`pulldown-cmark#1059` (`Options::ENABLE_CJK_FRIENDLY_EMPHASIS`) backported for
both Cargo workspaces (`crates/natsu-gpui` and root `crates/mobile-link`). See
`vendor/pulldown-cmark/NATSU.md` for patch details and removal criteria once an
official crates.io release ships the option.

In `vendor/gpui-pre/src/elements/div.rs`, `write_a11y_info` sets the AccessKit
live region: assertive for `Role::Alert`, polite for `Role::Status` and
`Role::Log`. Upstream sets none, so screen readers never announced these nodes.
`aria_live(Live)`, with `Live` re-exported from `gpui.rs`, overrides the default;
use `Live::Off` for text that streams, counts or never changes. Tests in the same
file cover the defaults and the override.

The vendored framework/platform crates remove the unused `zed-scap` dependency.
The native build rejects lockfiles that reintroduce it, and the `screen-capture`
feature remains disabled. Preserve these guards and the licenses in
[NOTICE](../../NOTICE).

See [feature parity and status](parity.md) for current release work and the
[GPUI migration roadmap](gpui-migration-roadmap.md) for milestone status and M5
cutover criteria.
