# Build from source

Natsu's parts build separately. Install and sign in to at least one agent CLI first; see [provider setup](providers.md).

## Desktop app

You need Node.js 22+ and Rust installed via `rustup` (`rust-toolchain.toml` pins the toolchain version and `rustup` selects it automatically), but no `npm install`. Platform prerequisites, data paths, output locations and limitations are in the [native guide](native/README.md#requirements).

```sh
npm run native:dev     # launch with a separate development database
npm run native:build   # create an optimized app that uses the installed Natsu data
npm run native:check   # script tests, formatting, clippy and Rust tests
```

Type `r` then Enter in the development terminal to rebuild and restart. There is no hot reload or automatic rebuild on save. Ctrl+C stops the runner and app.

## Remote host

You need Node.js 24+.

```sh
npm install
npm run host:build     # typecheck and bundle to build/host/
npm run test:host
```

Packaging is described in [remote access](remote-access.md#release-packaging).

## Phone app and phone link

See the [mobile README](../mobile/README.md) for the app. `npm run links:check` checks the two Rust crates behind the phone connection, `crates/mobile-link` and `crates/natsu-host-link`.

## Releases

Releases come from [native-release.yml](../.github/workflows/native-release.yml), run by hand from a `native-v*` tag. A preflight job checks the tag, the version and the update secrets first. With none of the update feed secrets the release has installers only; with some of them it stops and names the missing ones. To write the notes yourself, create the draft release for the tag before the run: the workflow adds the files and publishes it with your notes.

## The former Tauri app

Natsu's first desktop app used Tauri and React. It was removed in December 2026; the tag [`tauri-final`](https://github.com/ChenRuoT/natsu/tree/tauri-final) is the last commit that contains it.
