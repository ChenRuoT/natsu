# Natsu packaging of pulldown-cmark 0.13.6

Source is the [published crate](https://crates.io/crates/pulldown-cmark/0.13.6)
(SHA-256 `3db2be46835f013dd3f4fa7f5f7402c537787b54ebb6fe2b94bbdd7e2669bb7b`).
The library sources, `README.md` and `LICENSE` come from that archive; examples,
upstream spec tests, `build.rs` and dev-dependencies are omitted.

## Local patch

Backports upstream [pulldown-cmark#1059](https://github.com/pulldown-cmark/pulldown-cmark/pull/1059)
(`Options::ENABLE_CJK_FRIENDLY_EMPHASIS`) onto `0.13.6`:

- `src/cjk.rs`: CJK character and variation-selector classification helpers.
- `src/lib.rs`: registers `mod cjk;` and `Options::ENABLE_CJK_FRIENDLY_EMPHASIS`.
- `src/firstpass.rs`: passes `self.options` into `delim_run_can_open` / `delim_run_can_close`
  and applies `cjk_friendly_delim_run_flanking` when `ENABLE_CJK_FRIENDLY_EMPHASIS` is enabled.

When `ENABLE_CJK_FRIENDLY_EMPHASIS` is not set, parsing behavior is identical to upstream `0.13.6`.

## Removal criteria

Remove `vendor/pulldown-cmark` and both `[patch.crates-io]` entries (in root `Cargo.toml`
and `crates/natsu-gpui/Cargo.toml`) once an official `pulldown-cmark` release on crates.io
ships `Options::ENABLE_CJK_FRIENDLY_EMPHASIS` (e.g., `0.13.7` or `0.14.0`).
