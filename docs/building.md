# Build from source

> **The Tauri app is pending removal.** The GPUI app is the only desktop app; build it with the [native guide](native/README.md). Everything on this page except [Natsu Native](#natsu-native) describes the legacy Tauri build, which takes [no further work](../AGENTS.md#desktop-policy-gpui-only-tauri-pending-removal).

Natsu supports macOS, Linux, and Windows. You need Node.js 20+ and a current stable Rust toolchain. Install and sign in to at least one agent CLI using [provider setup](providers.md).

## Platform prerequisites

On Linux, install the standard Tauri prerequisites, including `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libsoup-3.0-dev`, and `libjavascriptcoregtk-4.1-dev` on Debian/Ubuntu. The setup helpers below install the native dependencies and packaging tools for their distributions.

On Windows, the packaging script uses `stable-x86_64-pc-windows-msvc`. The installer bootstraps the [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/) runtime when it is missing.

## Run locally

From the repository root:

```bash
npm install
npm run tauri dev
```

## Ubuntu / Debian packages

On an Ubuntu/Debian workstation, the repository can install the native Tauri prerequisites and build distributable Linux packages directly:

```bash
npm run setup:linux:deb
npm ci
npm run build:linux
```

The Linux build emits `.deb` and AppImage bundles under `target/release/bundle/`, in the `deb/` and `appimage/` directories. `build:linux` repacks the AppImage so it uses the host WebKitGTK 4.1 stack instead of bundled Ubuntu libraries. See [Linux installation](install.md) for runtime dependencies and package instructions.

## Fedora / Enterprise Linux packages

On Fedora or Enterprise Linux 10 (registered RHEL, Rocky, Alma, CentOS Stream, Oracle):

```bash
npm run setup:linux:fedora
npm ci
npm run build:fedora
```

On EL 10, the setup helper enables EPEL 10 and CRB automatically, since the development packages need CRB. On Oracle Linux it enables `ol10_codeready_builder` and `ol10_developer_EPEL`. Fedora does not need these extra repositories.

The build emits a `.rpm` under `target/release/bundle/rpm/`, installable with:

```bash
sudo dnf install ./target/release/bundle/rpm/Natsu-*.rpm
```

EL 9 and older are unsupported (`webkit2gtk4.1-devel` only exists in EPEL 10). The published release `.rpm` is built on Enterprise Linux 10 so it loads on Fedora and EL 10. See [Linux installation](install.md#fedora--enterprise-linux-packages) for release package installation and runtime repository setup.

## Windows packages

```bash
npm ci
npm run build:windows
```

The Windows build emits an NSIS installer under `target/release/bundle/nsis/`.

## Tauri configuration

- [src-tauri/tauri.conf.json](../src-tauri/tauri.conf.json) contains the shared application and bundle configuration.
- [src-tauri/tauri.linux.conf.json](../src-tauri/tauri.linux.conf.json) loads automatically for Linux development and builds.
- [src-tauri/tauri.windows.conf.json](../src-tauri/tauri.windows.conf.json) loads automatically for Windows development and builds.

## Beta releases and updates

Prerelease tags such as `v0.9.1-beta.1` publish to `beta/latest.json`, and beta builds use that feed even when a stable updater endpoint is configured. Beta releases leave the stable feed and macOS download links unchanged.

To trial AppImage updates, install a beta AppImage in a writable directory, publish a newer beta, and verify the update downloads, installs, and relaunches successfully before publishing a stable version.

The [release workflow](../.github/workflows/release.yml) needs no secrets. Run it manually from a tag such as `v0.1.0-alpha.1` whose version matches `package.json`, `Cargo.toml`, `tauri.conf.json` and a `CHANGELOG.md` section. It builds macOS DMGs (Apple Silicon and Intel, ad-hoc signed and not notarized), a Windows NSIS installer, Linux `.deb`, `.rpm` and AppImage packages and the standalone host archives, then publishes them to a GitHub Release. A tag with a suffix is a prerelease. No updater artifacts or feed are produced, so these builds do not self-update.

Updater artifacts, Developer ID signing and notarization, and the R2 feed are not wired up yet; [scripts/release-channel.cjs](../scripts/release-channel.cjs) still selects the stable or beta feed for that future work.

Read [CONTRIBUTING.md](../CONTRIBUTING.md) for contribution guidelines and checks. The experimental remote host has its own [build and packaging instructions](remote-access.md#release-packaging).

## Natsu Native

The GPUI desktop app uses a separate Cargo workspace. The commands above build
only the legacy React/Tauri app.

Requires Node.js 22+, stable Rust, and Xcode with macOS components on macOS.
Native commands do not need npm dependencies installed.

```sh
npm run native:dev     # launch with a separate development database
npm run native:build   # create an optimized app using installed Natsu data
npm run native:check   # run native checks
```

Type `r` then Enter in the development terminal to rebuild and restart. There is
no hot reload or automatic rebuild on save. Ctrl+C stops the runner and app.

The build command does not launch the app. On macOS, open the result with:

```sh
open "crates/natsu-gpui/target/release/Natsu Native.app"
```

The release app reads and writes your installed Natsu data. It is locally
signed, without notarization or automatic updates. See
[verification](native/verification.md) for what has been checked on each
platform.

See the [native guide](native/README.md) for data paths, output locations,
fixtures and limitations.
