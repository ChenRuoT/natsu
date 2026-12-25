# Linux installation

Download the x86_64 `.deb`, `.rpm` or AppImage from [GitHub Releases](https://github.com/ChenRuoT/natsu/releases). Install and sign in to at least one [supported provider](providers.md) before starting a session. Linux is a secondary platform; see [verification](native/verification.md) for what has been checked.

## Ubuntu / Debian

Install the package with apt so its runtime dependencies are installed too:

```bash
sudo apt install ./natsu_*_amd64.deb
```

## Fedora / Enterprise Linux 10

The `.rpm` is built on Enterprise Linux 10.

```bash
sudo dnf install ./natsu-*.rpm
```

## AppImage

Keep the AppImage somewhere you can write to, such as `~/Applications`, so updates can replace it. Make it executable and run it:

```bash
chmod +x Natsu_*_amd64.AppImage
./Natsu_*_amd64.AppImage
```

## Updates

Beta builds have no automatic update feed yet. Download the newer package and install it the same way. If you are coming from the older Tauri version, read the [upgrade notes](native/preview-release-notes.md#installation-and-upgrades) first.

Return to the [README](../README.md) for macOS and Windows downloads.
