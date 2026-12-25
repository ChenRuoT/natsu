// Package a prebuilt native (GPUI) executable as Natsu. Never invokes the
// Tauri app build.
import { spawnSync } from "node:child_process";
import {
  cp,
  mkdir,
  readFile,
  readdir,
  writeFile,
  chmod,
  lstat,
} from "node:fs/promises";
import { join, resolve, dirname, basename } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
/** ADR-2: release packages take over the desktop app's identity. */
export const appId = "com.chenruot.natsu";
export const appName = "Natsu";
/** Linux package, launcher, desktop entry and icon name; replaces the desktop app's packages. */
export const linuxName = "natsu";

// X.Y.Z, or X.Y.Z-alpha.N / -beta.N / -rc.N / -preview.N. Windows version
// resources take four numbers, so a prerelease maps to X.Y.Z.N and a final
// release to X.Y.Z.0.
export function releaseVersion(version) {
  const match =
    /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(alpha|beta|rc|preview)\.(0|[1-9]\d*))?$/.exec(
      version ?? "",
    );
  if (
    !match ||
    [match[1], match[2], match[3], match[5] ?? "0"].some(
      (n) => Number(n) > 65535,
    )
  )
    throw new Error(
      "Expected a Natsu release version such as 0.2.0 or 0.2.0-alpha.1",
    );
  const base = match.slice(1, 4).join(".");
  const label = match[4] ?? null;
  const sequence = match[5] ?? null;
  return {
    version,
    base,
    label,
    sequence,
    prerelease: label !== null,
    windows: `${base}.${sequence ?? 0}`,
    // Sorts below the final release in dpkg and rpm.
    debian: label ? `${base}~${label}.${sequence}` : base,
    rpmRelease: label ? `0.${label}.${sequence}` : "1",
  };
}
function run(command, args, options = {}) {
  const result = spawnSync(command, args, {
    cwd: root,
    stdio: "inherit",
    ...options,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    const error = new Error(`${command} failed (${result.status})`);
    error.status = result.status;
    throw error;
  }
  return result;
}

// stapler's EX_NOHOST (68) can indicate a ticket-service/network failure.
// Retry it boundedly; every other status still stops packaging immediately.
export async function runStapler(
  action,
  file,
  { wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms)) } = {},
) {
  for (let attempt = 1; attempt <= 5; attempt++) {
    try {
      run("xcrun", ["stapler", action, file]);
      return;
    } catch (error) {
      if (error.status !== 68 || attempt === 5) throw error;
      const delay = attempt * 10_000;
      console.warn(
        `Apple ticket service unavailable during ${action}; retrying in ${delay / 1000}s (${attempt}/5)`,
      );
      await wait(delay);
    }
  }
}

// Count apparent bytes, including sparse files, without following the
// Applications shortcut or any other symlinks outside the staging tree.
async function logicalBytes(path) {
  const info = await lstat(path);
  if (!info.isDirectory()) return info.size;
  const children = await Promise.all(
    (await readdir(path)).map((name) => logicalBytes(join(path, name))),
  );
  return info.size + children.reduce((sum, size) => sum + size, 0);
}
async function notices(directory) {
  await mkdir(directory, { recursive: true });
  for (const file of [
    "LICENSE",
    "NOTICE",
    "docs/native/LICENSE-GPUI-APACHE",
    "docs/native/LICENSE-MERMAID-MIT",
    "crates/natsu-gpui/assets/hugeicons.LICENSE",
    "crates/natsu-gpui/assets/dark-plus.LICENSE",
    "crates/natsu-gpui/assets/native-editor.LICENSE.txt",
  ]) {
    await cp(join(root, file), join(directory, file.split("/").at(-1)));
  }
  await cp(
    join(root, "crates/natsu-gpui/assets/material/LICENSE"),
    join(directory, "material-icons.LICENSE"),
  );
}
async function linuxTree(directory, binary, kind) {
  const app = join(directory, `usr/lib/${linuxName}`);
  await mkdir(app, { recursive: true });
  await cp(binary, join(app, "natsu-gpui"));
  await chmod(join(app, "natsu-gpui"), 0o755);
  await writeFile(
    join(app, "native-install.json"),
    JSON.stringify({ app_id: appId, kind }),
  );
  await notices(join(app, "licenses"));
  await mkdir(join(directory, "usr/bin"), { recursive: true });
  await writeFile(
    join(directory, `usr/bin/${linuxName}`),
    `#!/bin/sh\nexec /usr/lib/${linuxName}/natsu-gpui "$@"\n`,
    { mode: 0o755 },
  );
  await mkdir(join(directory, "usr/share/applications"), { recursive: true });
  // The packages are named like the desktop app's, so installing one upgrades
  // the desktop app in place; the former preview package is replaced.
  const desktop = `[Desktop Entry]\nType=Application\nName=${appName}\nExec=${linuxName} %F\nIcon=${linuxName}\nCategories=Development;\nTerminal=false\nStartupWMClass=${appId}\n`;
  await writeFile(
    join(directory, `usr/share/applications/${linuxName}.desktop`),
    desktop,
  );
  const icons = join(directory, "usr/share/icons/hicolor/256x256/apps");
  await mkdir(icons, { recursive: true });
  await cp(
    join(root, "crates/natsu-gpui/assets/natsu.png"),
    join(icons, `${linuxName}.png`),
  );
  return { app, desktop };
}

export async function packageNative({
  kind,
  binary,
  out,
  version,
  arch = "x86_64",
}) {
  const parsed = releaseVersion(version);
  binary = resolve(binary);
  out = resolve(out);
  const embedded = run(binary, ["--version"], {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "inherit"],
  }).stdout.trim();
  if (embedded !== `${appName} ${version}`)
    throw new Error(`Natsu executable version does not match ${version}`);
  await mkdir(out, { recursive: true });
  const work = join(out, "work");
  await mkdir(work, { recursive: true });
  const artifacts = [];
  const add = (filename, target = null) => {
    artifacts.push({ filename, target });
    return join(out, filename);
  };
  if (kind === "macos") {
    const expectedArch = arch === "aarch64" ? "arm64" : "x86_64";
    const actualArch = run("lipo", ["-archs", binary], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "inherit"],
    }).stdout.trim();
    if (actualArch !== expectedArch)
      throw new Error(`Expected ${expectedArch}, found ${actualArch}`);
    run(
      "bash",
      [
        "scripts/bundle-native-macos.sh",
        "release",
        dirname(dirname(binary)),
        version,
        "natsu-data",
      ],
      {
        env: {
          ...process.env,
          NATSU_NATIVE_SIGNING_IDENTITY:
            process.env.APPLE_SIGNING_IDENTITY || "",
        },
      },
    );
    const app = join(dirname(binary), `${appName}.app`);
    // Without a Developer ID identity the app is ad-hoc signed and neither
    // notarized nor stapled (like the Tauri release); Gatekeeper blocks the
    // first launch until the user opens it from the context menu.
    const signed =
      !!process.env.APPLE_SIGNING_IDENTITY &&
      process.env.APPLE_SIGNING_IDENTITY !== "-";
    const submit = async (file, staple) => {
      const result = run(
        "xcrun",
        [
          "notarytool",
          "submit",
          file,
          "--key",
          process.env.APPLE_API_KEY_PATH,
          "--key-id",
          process.env.APPLE_API_KEY,
          "--issuer",
          process.env.APPLE_API_ISSUER,
          "--wait",
          "--output-format",
          "json",
        ],
        { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] },
      );
      if (JSON.parse(result.stdout).status !== "Accepted")
        throw new Error(
          `Apple did not accept ${basename(file)} for notarization`,
        );
      if (staple) {
        await runStapler("staple", staple);
        await runStapler("validate", staple);
      }
    };
    if (signed) {
      const zip = join(work, "notarize.zip");
      run("ditto", ["-c", "-k", "--keepParent", app, zip]);
      await submit(zip, app);
    }
    run("codesign", ["--verify", "--deep", "--strict", app]);
    if (signed) run("spctl", ["--assess", "--type", "execute", app]);
    const name = arch === "aarch64" ? "aarch64" : "x64";
    const archive = add(
      `${appName}_${version}_${name}.app.tar.gz`,
      `darwin-${arch}-app`,
    );
    run("tar", ["-czf", archive, "-C", dirname(app), `${appName}.app`], {
      env: { ...process.env, COPYFILE_DISABLE: "1" },
    });
    const imageRoot = join(work, "dmg");
    await mkdir(imageRoot);
    run("ditto", [app, join(imageRoot, `${appName}.app`)]);
    run("ln", ["-s", "/Applications", join(imageRoot, "Applications")]);
    const dmg = add(`${appName}_${version}_${name}.dmg`);
    const imageSizeMiB =
      Math.ceil((await logicalBytes(imageRoot)) / 1048576) + 64;
    run("hdiutil", [
      "create",
      "-volname",
      appName,
      "-srcfolder",
      imageRoot,
      "-ov",
      "-format",
      "UDZO",
      "-fs",
      "HFS+",
      "-size",
      `${imageSizeMiB}m`,
      dmg,
    ]);
    if (signed) {
      run("codesign", [
        "--sign",
        process.env.APPLE_SIGNING_IDENTITY,
        "--timestamp",
        dmg,
      ]);
      await submit(dmg, dmg);
    }
  } else if (kind === "linux") {
    const debRoot = join(work, "deb");
    await linuxTree(debRoot, binary, "deb");
    await mkdir(join(debRoot, "DEBIAN"));
    await writeFile(
      join(debRoot, "DEBIAN/control"),
      `Package: ${linuxName}\nVersion: ${parsed.debian}\nArchitecture: amd64\nMaintainer: Natsu maintainers\nSection: devel\nPriority: optional\nConflicts: natsu-native\nReplaces: natsu-native\nDepends: libasound2, libfontconfig1, libfreetype6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libx11-xcb1, libxcb1, libxcb-shape0, libxcb-xfixes0, libxcb-randr0, libegl1, libvulkan1, libdbus-1-3, pkexec | policykit-1\nDescription: Natsu multi-agent CLI workbench\n`,
    );
    run("dpkg-deb", [
      "--build",
      "--root-owner-group",
      debRoot,
      add(`${linuxName}_${version}_amd64.deb`, "linux-x86_64-deb"),
    ]);
    const appDir = join(work, `${appName}.AppDir`);
    const { desktop } = await linuxTree(appDir, binary, "appimage");
    await writeFile(
      join(appDir, `${linuxName}.desktop`),
      desktop.replace(`Exec=${linuxName} %F`, "Exec=natsu-gpui %F"),
    );
    await cp(
      join(root, "crates/natsu-gpui/assets/natsu.png"),
      join(appDir, `${linuxName}.png`),
    );
    await writeFile(
      join(appDir, "AppRun"),
      `#!/bin/sh\nexec "$APPDIR/usr/lib/${linuxName}/natsu-gpui" "$@"\n`,
      { mode: 0o755 },
    );
    run(
      process.env.APPIMAGETOOL || "appimagetool",
      [
        appDir,
        add(
          `${appName}_${version}_amd64.AppImage`,
          "linux-x86_64-appimage",
        ),
      ],
      {
        env: { ...process.env, ARCH: "x86_64", APPIMAGE_EXTRACT_AND_RUN: "1" },
      },
    );
  } else if (kind === "rpm") {
    const top = join(work, "rpmbuild");
    for (const name of ["BUILD", "RPMS", "SOURCES", "SPECS", "SRPMS"])
      await mkdir(join(top, name), { recursive: true });
    const tree = join(top, "SOURCES/tree");
    await linuxTree(tree, binary, "rpm");
    const spec = join(top, `SPECS/${linuxName}.spec`);
    await writeFile(
      spec,
      `Name: ${linuxName}\nVersion: ${parsed.base}\nRelease: ${parsed.rpmRelease}%{?dist}\nSummary: Natsu multi-agent CLI workbench\nLicense: MIT AND Apache-2.0\nBuildArch: x86_64\nRequires: polkit\nObsoletes: natsu-native\n%description\nNatsu, a desktop workbench for orchestrating multiple CLI coding agents.\n%install\nmkdir -p %{buildroot}\ncp -a %{_sourcedir}/tree/. %{buildroot}/\n%files\n/usr/bin/${linuxName}\n/usr/lib/${linuxName}\n/usr/share/applications/${linuxName}.desktop\n/usr/share/icons/hicolor/256x256/apps/${linuxName}.png\n`,
    );
    run("rpmbuild", [
      "--define",
      `_topdir ${top}`,
      "--define",
      "_build_id_links none",
      "-bb",
      spec,
    ]);
    const rpms = (await readdir(join(top, "RPMS/x86_64"))).filter(
      (n) =>
        n.endsWith(".rpm") &&
        !n.includes("debuginfo") &&
        !n.includes("debugsource"),
    );
    if (rpms.length !== 1) throw new Error("Expected exactly one native rpm");
    await cp(
      join(top, "RPMS/x86_64", rpms[0]),
      add(rpms[0], "linux-x86_64-rpm"),
    );
  } else if (kind === "windows") {
    const stage = join(work, "windows");
    await mkdir(stage);
    await cp(binary, join(stage, "natsu-gpui.exe"));
    await writeFile(
      join(stage, "native-install.json"),
      JSON.stringify({ app_id: appId, kind: "nsis" }),
    );
    await notices(join(stage, "licenses"));
    const installer = add(
      `${appName}_${version}_x64-setup.exe`,
      "windows-x86_64-nsis",
    );
    const quote = (value) =>
      value.replaceAll("$", "$$").replaceAll('"', '$\\"');
    const template = await readFile(
      join(root, "scripts/native-installer.nsi"),
      "utf8",
    );
    const script = template
      .replaceAll("@STAGE@", quote(stage))
      .replaceAll("@OUTFILE@", quote(installer))
      .replaceAll("@ICON@", quote(join(root, "assets/desktop/icon.ico")))
      .replaceAll("@VERSION@", version)
      .replaceAll("@WINDOWS_VERSION@", parsed.windows);
    const nsi = join(work, "installer.nsi");
    await writeFile(nsi, script);
    run("makensis", [nsi]);
  } else throw new Error(`Unknown native package kind: ${kind}`);
  await writeFile(
    join(out, `artifacts-${kind}-${arch}.json`),
    JSON.stringify(artifacts, null, 2),
  );
  return artifacts;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  const [kind, binary, out, arch] = process.argv.slice(2);
  await packageNative({
    kind,
    binary,
    out,
    arch,
    version: process.env.NATSU_NATIVE_VERSION,
  });
}
