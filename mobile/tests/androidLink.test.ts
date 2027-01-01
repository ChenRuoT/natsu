import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { androidTargets, checkPageAlignment } from "../scripts/android-link.mjs";

describe("Android native link", () => {
  it("uses the Windows NDK wrappers and scopes compiler settings to the selected target", () => {
    const bin = join("Android SDK", "toolchains/llvm/prebuilt/windows-x86_64/bin");
    const linker = join(bin, "aarch64-linux-android24-clang.cmd");
    expect(androidTargets("Android SDK", "win32", "arm64-v8a")).toEqual([
      {
        abi: "arm64-v8a",
        target: "aarch64-linux-android",
        env: {
          CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER: linker,
          CC_aarch64_linux_android: linker,
          AR_aarch64_linux_android: join(bin, "llvm-ar.exe"),
        },
        readelf: join(bin, "llvm-readelf.exe"),
      },
    ]);
  });

  it.each(["darwin", "linux"])("keeps all four ABIs on %s", (platform) => {
    const targets = androidTargets("ndk", platform, undefined);
    const bin = join("ndk", "toolchains/llvm/prebuilt", platform + "-x86_64", "bin");
    expect(targets.map((item) => item.abi)).toEqual(["arm64-v8a", "armeabi-v7a", "x86_64", "x86"]);
    expect(targets[1].env.CC_armv7_linux_androideabi).toBe(join(bin, "armv7a-linux-androideabi24-clang"));
    expect(targets[2].env.CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER).toBe(join(bin, "x86_64-linux-android24-clang"));
    expect(targets.filter((item) => item.readelf).map((item) => item.abi)).toEqual(["arm64-v8a", "x86_64"]);
  });

  it("rejects a mistyped ABI instead of reusing a previous build", () => {
    expect(() => androidTargets("ndk", "linux", "arm64")).toThrow("Unsupported Android ABI");
  });

  it("checks each 64-bit LOAD segment regardless of its executable flag", () => {
    const output = [
      "  Type Offset VirtAddr PhysAddr FileSiz MemSiz Flg Align",
      "  LOAD 0x000000 0x000000 0x000000 0x2000 0x2000 R   0x4000",
      "  LOAD 0x002000 0x006000 0x006000 0x0300 0x0300 R E 0x10000",
      "  DYNAMIC 0x001230 0x001230 0x001230 0x0020 0x0020 RW  0x8",
    ].join("\r\n");
    expect(() => checkPageAlignment("lib.so", output)).not.toThrow();
    for (const invalid of ["", output.replace("0x4000", "0x1000"), output.replace("0x10000", "?")])
      expect(() => checkPageAlignment("lib.so", invalid)).toThrow("16 KiB");
  });
});
