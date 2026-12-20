# Natsu 0.1.0-beta.4 · Native desktop (GPUI)

## Changes since beta.3

### Mono and Usage heatmaps

- Hover a day in **Mono → Overview** to magnify it and the surrounding
  dates. The pixel pattern stays inside the rounded tile, including at the
  right edge of the calendar. Click to send a brief ripple through nearby
  cells. With reduced motion enabled, the lens responds immediately and
  clicks change the shading without a ripple.
- The same interaction works in **Usage** across all four time ranges.
  Dashed cells indicate unavailable measurements. Scroll horizontally
  through the year on narrow screens.
- Switch between the heatmap and trend using the controls beside the
  chart. Compare models as separate curves and select a model from either
  the efficiency plot or the table to highlight it in both (#179).

### Swarm and Antigravity

- Click a Swarm member's row to open their conversation beside the lead.
  Click their name to filter posts. The board adapts to narrow panes and
  keeps run status and budget visible (#179).
- Antigravity sends the model you selected even when the CLI omits its
  model list. If the CLI rejects that choice, Natsu shows its error and
  stops before sending your prompt (#180).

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

[Full changes since beta.3](https://github.com/ChenRuoT/natsu/compare/native-v0.1.0-beta.3...native-v0.1.0-beta.4)

Please report the Natsu version, operating system/architecture, installation
format, provider, and reproduction steps with any issue. Remove credentials and
private conversation content from logs and screenshots.

---

*Lineage & attribution:* Natsu is an independent MIT-licensed fork and
continuation of `hardbeat920/monocode`. Historical upstream native release
inventories (including upstream `0.16.0-preview.13` and `0.16.0-preview.14`,
with contributions from `@keyCat`, `@Kaloyanes`, and upstream contributors) are
preserved in [preview-13-change-audit.md](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.4/docs/native/preview-13-change-audit.md) and
[preview-14-change-audit.md](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.4/docs/native/preview-14-change-audit.md); see [LICENSE](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.4/LICENSE)
and [NOTICE](https://github.com/ChenRuoT/natsu/blob/native-v0.1.0-beta.4/NOTICE) for complete copyright and third-party notices.
