import { join } from "node:path";

const targets = [
  ["aarch64-linux-android", "arm64-v8a", "aarch64-linux-android"],
  ["armv7-linux-androideabi", "armeabi-v7a", "armv7a-linux-androideabi"],
  ["x86_64-linux-android", "x86_64", "x86_64-linux-android"],
  ["i686-linux-android", "x86", "i686-linux-android"],
];

// This runs before npm install on EAS. Use only Node built-ins.
export function androidTargets(ndkRoot, platform, requestedAbi) {
  const host = {
    darwin: "darwin-x86_64",
    linux: "linux-x86_64",
    win32: "windows-x86_64",
  }[platform];
  if (!host) throw new Error(`Unsupported NDK host: ${platform}`);
  const bin = join(ndkRoot, "toolchains/llvm/prebuilt", host, "bin");
  const windows = platform === "win32";
  const tool = (name) => join(bin, windows ? `${name}.exe` : name);
  const selected = targets.filter(
    ([, abi]) => requestedAbi === undefined || requestedAbi === abi,
  );
  if (!selected.length)
    throw new Error(`Unsupported Android ABI: ${requestedAbi}`);
  return selected.map(([target, abi, clang]) => {
    const linker = join(bin, `${clang}24-clang${windows ? ".cmd" : ""}`);
    const key = target.replaceAll("-", "_");
    return {
      target,
      abi,
      env: {
        [`CARGO_TARGET_${key.toUpperCase()}_LINKER`]: linker,
        [`CC_${key}`]: linker,
        [`AR_${key}`]: tool("llvm-ar"),
      },
      readelf: abi === "arm64-v8a" || abi === "x86_64" ? tool("llvm-readelf") : null,
    };
  });
}

// Check llvm-readelf --program-headers --wide. ZIP alignment alone cannot
// tell us whether Android can load the segments inside the shared library.
export function checkPageAlignment(library, headers) {
  const loads = headers.split(/\r?\n/).filter((line) => /^\s*LOAD\s/.test(line));
  const aligned = (line) => Number(line.trim().split(/\s+/).at(-1)) >= 16384;
  if (!loads.length || !loads.every(aligned))
    throw new Error(`Expected 16 KiB ELF alignment in ${library}`);
}
