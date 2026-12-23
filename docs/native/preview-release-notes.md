# Natsu 0.1.0-beta.5 · Native desktop (GPUI)

## Changes since beta.4

### Conversations and composer

- Opening or restoring a single-blob conversation now decodes its saved
  `blocks_json` history once instead of repeatedly across transcript,
  settings, and follow-up reads (#176).
- Codex `:codex-file-citation` markers for `source` and `output` files
  render as clickable local file links during streaming and after reload,
  preserving literal paths (including spaces, Unicode, brackets, and `%20`)
  while keeping code samples and malformed markers inert (#175).
- Quick file additions no longer flash a separate **Attaching…** row above
  the composer. Operations taking longer than 200 ms show a subtle spinner
  inside the **+** button while preserving send guards and immediate error
  messages (#177).
- The no-Git warning above the composer can now be dismissed per folder
  (**Hide for this folder**). The choice persists across refreshes, new
  chats, and restarts, while other folders and review notices stay visible
  (#130).

### Statistics

- **Settings → Statistics** loads the selected interval (24 hours by
  default) first and widens on demand when switching to longer ranges.
  Sessions without metered turns are skipped in SQL, stale or cancelled
  scans are interrupted via SQLite's progress handler, aggregation runs off
  the UI thread, and the error state includes a **Retry** button (#178).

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

[Full changes since beta.4](https://github.com/ChenRuoT/natsu/compare/native-v0.1.0-beta.4...native-v0.1.0-beta.5)

Please report the Natsu version, operating system/architecture, installation
format, provider, and reproduction steps with any issue. Remove credentials and
private conversation content from logs and screenshots.

---

*Lineage & attribution:* Natsu is an independent MIT-licensed fork and
continuation of `hardbeat920/monocode`. Historical upstream native release
inventories (including upstream `0.16.0-preview.13` and `0.16.0-preview.14`,
with contributions from `@keyCat`, `@Kaloyanes`, and upstream contributors) are
preserved in [preview-13-change-audit.md](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.5/docs/native/preview-13-change-audit.md) and
[preview-14-change-audit.md](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.5/docs/native/preview-14-change-audit.md); see [LICENSE](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.5/LICENSE)
and [NOTICE](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.5/NOTICE) for complete copyright and third-party notices.
