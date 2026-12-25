# Natsu 0.1.0-beta.6 · Native desktop (GPUI)

## Changes since beta.5

### Conversations and composer

- **Edit any earlier message**, not only the last one (Codex, Pi, OMP and
  OpenCode). Sending the edited message rewinds the chat to before it. Files
  that the removed turns changed go back too when that is safe: work from
  earlier turns and your own edits are kept, and if a file was also changed
  outside those turns, all files stay as they are and Natsu says why. Chats
  from before this version only rewind the chat (#236, #265).
- **Keep awake** (Settings → General, and a chip in the usage footer): the
  computer no longer idles to sleep while a local turn runs. Choose Agent
  (default), On or Off. The remote host does the same during its turns
  (#237, #264).

### Source control

- **Create pull request** opens a dialog with the base branch, an editable
  title and description, a draft option and optional AI text, instead of
  creating the pull request at once (#235, #266).
- Classic's Changes pane has a foldable commit graph. When Git fails, the
  history shows Git's message instead of "No commits yet" (#212).

### Plan limits and statistics

- **Settings → Plan limits** is a new one-screen dashboard with usage
  trends, forecasts and an estimated breakdown by provider, model and
  project (#211, #253).
- Statistics count every result of a turn, long Mono conversations and
  subagents, and keep concrete Claude versions apart. Codex turns no longer
  count one call twice (#259, #261, #262).
- **Cache savings** and **Actual cost** are available by right-clicking the
  last two Statistics tiles (#255). They use each vendor's cache prices (#259).
- Turns saved by earlier versions keep their old figures. An optional script
  corrects saved Claude turns; see
  [usage-backfill.md](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.6/docs/native/usage-backfill.md).

### Phones and remote hosts

- A phone can pair with a remote `natsu-host` directly and work while no
  desktop runs: follow, start, answer and stop sessions, approve requests,
  and see a project's files and changes (#197, #200, #208, #209).
- **Settings → Connections** manages phone access for each host. Once phones
  reach a host directly, this desktop stops showing them its projects (#210).
- Phones can answer approvals from this desktop (#210).
- Phone notifications no longer contain titles, project names or paths by
  default. **Show details in notifications** brings titles and names back
  (#254).
- The phone features need a matching build of the mobile app, which is not
  part of this release.
- The host lists sessions faster and no longer blocks on Git and file access
  (#232, #234).

### Fixes

- Monos no longer take over chats you started yourself, and their Classic
  header no longer overlaps in narrow panes (#242).
- The layout switch has its own icon, so it no longer looks like the sidebar
  toggle (#184).
- Fetching Inbox avatars is protected against redirects to private network
  addresses (#233).

### Downloads

- Releases now include `SHA256SUMS`, build provenance and the remote host
  archives with the phone relay (#198, #216).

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

## Verification

Download `SHA256SUMS` alongside your installer to verify its SHA-256 digest and GitHub SLSA build provenance:

```sh
# Linux
sha256sum --ignore-missing --check SHA256SUMS

# macOS
shasum -a 256 -c SHA256SUMS

# SLSA build provenance (GitHub CLI)
gh attestation verify <installer> --owner ChenRuoT
```

[Full changes since beta.5](https://github.com/ChenRuoT/natsu/compare/native-v0.1.0-beta.5...native-v0.1.0-beta.6)

Please report the Natsu version, operating system/architecture, installation
format, provider, and reproduction steps with any issue. Remove credentials and
private conversation content from logs and screenshots.

---

*Lineage & attribution:* Natsu is an independent MIT-licensed fork and
continuation of `hardbeat920/monocode`. Historical upstream native release
inventories (including upstream `0.16.0-preview.13` and `0.16.0-preview.14`,
with contributions from `@keyCat`, `@Kaloyanes`, and upstream contributors) are
preserved in [preview-13-change-audit.md](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.6/docs/native/preview-13-change-audit.md) and
[preview-14-change-audit.md](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.6/docs/native/preview-14-change-audit.md); see [LICENSE](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.6/LICENSE)
and [NOTICE](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.6/NOTICE) for complete copyright and third-party notices.
