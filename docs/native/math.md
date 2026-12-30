# Math in GPUI Markdown

Use `$x^2$` or `\(x^2\)` in a sentence. For a display formula use
`$$\frac{1}{2}$$` or `\[\frac{1}{2}\]`. Put it in its own paragraph for
a separate row. Bare commands such as `\mathcal L` remain prose.
Use inline code to show the delimiters literally.

Right-click a formula to copy its TeX body without delimiters. A drag selection
includes the whole typeset formula when it crosses its midpoint. Long expressions
scroll horizontally within their row. A search match highlights the whole
inline expression to keep it intact.

## Implementation and limits

- `markdown_model.rs` protects Markdown code and link ranges, then masks matched
  formulas with equal-length spans to preserve source offsets while streaming.
  Single dollars require non-whitespace on the inside and cannot close directly
  before a digit. Inline formulas stay on one line.
- `markdown/math.rs` uses RaTeX and the embedded KaTeX fonts (see `NOTICE`).
  It renders SVG outlines through GPUI with image loading disabled. The cache
  includes failures and is limited to 256 entries and 16 MiB of source and
  pixel data. Theme color, text size, display style and raster scale are part
  of the key.
- Source is the fallback for parse or layout errors, non-outline glyphs,
  blank images and size limits. The limits include 4096 UTF-8 bytes, 128
  backslashes, 128 opening braces and two million raster pixels per formula.

## Windows visual check

From the repository root in PowerShell, choose an output folder for three PNGs.
The ignored test uses a hidden DirectX window and synthetic Markdown.

```powershell
$env:NATSU_MATH_CAPTURE = (New-Item -ItemType Directory -Force -Path "$env:TEMP/natsu-math-review").FullName
cargo test --manifest-path crates/natsu-gpui/Cargo.toml --profile native-dev --features gpui_platform/test-support --bin natsu-gpui capture_math -- --ignored --test-threads=1
```

Compare `dark.png` and `light.png` for baseline alignment, fractions, matrix
brackets, prose wrapping and source fallback. In `scrolled.png` the bottom
expression should end at z while the lines above stay in place.
