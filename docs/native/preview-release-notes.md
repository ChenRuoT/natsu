# Natsu 0.1.0-beta.3 · Native desktop (GPUI)

## Changes since beta.2

### Conversations and workspace

- **Return to an unfinished prompt** (#134). Open another conversation, then
  choose **New Chat** in the same project and worktree to pick up at the same
  cursor position, with attachments and model selection intact. Ordinary local
  chats enter history on the first write. Unsent text stays in memory during
  the current run. Use `/draft` to save it before quitting.
- Switch layouts from either title bar. The sidebar's **Working** list stays
  visible even when only one eligible chat remains (#162, #163).
- Use **Tab** and **Shift+Tab** to cycle search scopes in either layout. Open
  files without an active chat and keep your search results (#160, #152).
- Import recent Codex history during setup and see why files were skipped
  (#151). In Inbox, load older GitHub items without triggering automations
  (#166).
- Confirm before archiving a session, deleting a note or discarding changes
  from a unified diff. Escape cancels the active prompt, and translated button
  labels no longer determine which action cancels (#165, #157, #158, #156, #169).

### Reading and visuals

- Scroll vertically over wide tables and code blocks without losing your
  place. Long inline paths wrap inside table cells. CJK text wraps around
  inline code while closing punctuation stays with the code (#159, #161, #173).
- Chart labels use measured text widths, heatmap columns fit the viewport,
  and ring captions keep whole characters when shortened (#174).
- With **Background effect → None**, chat artwork extends down to the
  composer (#138).
- Paired clients can request a visual tab through `conversation.visualTab`
  without switching the desktop view. This adds a protocol operation.
  Phone controls are unchanged (#167).

### Providers, performance and Windows

- Claude context readings now distinguish the current context from cumulative
  usage, including after compaction. Antigravity's working title follows
  confirmed model and effort changes (#170, #171).
- Temporary quota refresh failures keep the last reading and retry with
  increasing delays (#164). Checkpoints reuse Git index data for unchanged
  worktrees to reduce repeated work (#172).
- On Windows, terminal startup avoids a ConPTY delay and Antigravity quota
  checks avoid flashing a console (#155, #154).
- New Windows taskbar pins carry the selected Natsu or Natsu Development
  data mode (#168). You may need to recreate older pins that lost their
  arguments. Relaunching from Explorer pins has not been manually verified.

## Installation and upgrades

- **Windows x64** — download the setup executable.
- **macOS** — choose the `aarch64` DMG for Apple silicon or `x64` for Intel.
  The app is ad-hoc signed and has no Apple notarization. Gatekeeper may
  block first launch.
- **Linux x64** — choose AppImage, DEB or the Enterprise Linux 10 RPM.
- **Manual updates only** — download the appropriate package from this
  GitHub prerelease. This beta has no automatic update feed or updater
  signatures. Settings → General → About reports updates as unconfigured.
- **Upgrading from Tauri** — close Natsu and back up the directory containing
  `natsu.db` before upgrading. The native app uses the same
  `com.chenruot.natsu` data directory.

[Full changes since beta.2](https://github.com/ChenRuoT/natsu/compare/native-v0.1.0-beta.2...native-v0.1.0-beta.3)

Please report the Natsu version, operating system/architecture, installation
format, provider, and reproduction steps with any issue. Remove credentials and
private conversation content from logs and screenshots.

---

*Lineage & attribution:* Natsu is an independent MIT-licensed fork and
continuation of `hardbeat920/monocode`. Historical upstream native release
inventories (including upstream `0.16.0-preview.13` and `0.16.0-preview.14`,
with contributions from `@keyCat`, `@Kaloyanes`, and upstream contributors) are
preserved in [preview-13-change-audit.md](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.3/docs/native/preview-13-change-audit.md) and
[preview-14-change-audit.md](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.3/docs/native/preview-14-change-audit.md); see [LICENSE](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.3/LICENSE)
and [NOTICE](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.3/NOTICE) for complete copyright and third-party notices.
