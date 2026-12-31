import { beforeEach, expect, it, vi } from "vitest";

const runtime = vi.hoisted(() => ({
  pick: vi.fn(),
  module: { readPickedDocument: vi.fn() } as { readPickedDocument?: ReturnType<typeof vi.fn> },
  platform: { OS: "android" },
}));

vi.mock("react-native", () => ({ Platform: runtime.platform, AppState: {} }));
vi.mock("expo", () => ({ requireOptionalNativeModule: () => runtime.module }));
vi.mock("expo-clipboard", () => ({}));
vi.mock("expo-file-system", () => ({ File: { pickFileAsync: runtime.pick } }));
vi.mock("expo-image-manipulator", () => ({}));
vi.mock("expo-image-picker", () => ({}));

import { MAX_FILE_BYTES, pickFiles, toWire } from "@/features/sessions/attachments";

const uri = "content://com.android.providers.downloads.documents/document/123";
function file(overrides = {}) {
  return {
    uri,
    name: "document:123",
    size: 0,
    type: "application/octet-stream",
    base64: vi.fn(async () => "QUJD"),
    ...overrides,
  };
}
beforeEach(() => {
  runtime.pick.mockReset();
  runtime.module.readPickedDocument = vi.fn();
  runtime.platform.OS = "android";
});

it("uses the picked display name and actual bytes even with an opaque ID and unknown size", async () => {
  const f = file();
  runtime.pick.mockResolvedValue({ result: [f] });
  runtime.module.readPickedDocument!.mockResolvedValue({
    name: "用户记录.txt", mimeType: null, data: "QUI=",
  });
  const picked = await pickFiles(2);
  expect(runtime.module.readPickedDocument).toHaveBeenCalledWith(uri, MAX_FILE_BYTES);
  expect(picked[0]).toMatchObject({ name: "用户记录.txt", size: 2, uri, mimeType: "text/plain" });
  expect(toWire(picked)).toEqual([{ name: "用户记录.txt", mimeType: "text/plain", data: "QUI=" }]);
  expect(f.base64).not.toHaveBeenCalled();
});

it("drops path components and control characters and keeps an empty file", async () => {
  runtime.pick.mockResolvedValue({ result: [file(), file(), file()] });
  runtime.module.readPickedDocument!
    .mockResolvedValueOnce({ name: "../dir\\a\u202etxt.pdf\n", mimeType: null, data: "" })
    .mockResolvedValueOnce({ name: "..", mimeType: "text/plain", data: "QUJD" });
  const picked = await pickFiles(2);
  expect(picked.map((item) => item.name)).toEqual(["atxt.pdf", "attachment"]);
  expect(picked[0]).toMatchObject({ data: "", size: 0, mimeType: "application/pdf" });
  expect(runtime.module.readPickedDocument).toHaveBeenCalledTimes(2);
});

it("preserves iOS, local files and older builds without a native reader", async () => {
  const f = file({ name: "Local.md" });
  runtime.pick.mockResolvedValue({ result: [f] });
  runtime.platform.OS = "ios";
  expect((await pickFiles(1))[0].name).toBe("Local.md");
  runtime.platform.OS = "android";
  runtime.pick.mockResolvedValueOnce({ result: [file({ uri: "file:///cache/file.txt" })] });
  await pickFiles(1);
  expect(runtime.module.readPickedDocument).not.toHaveBeenCalled();
  delete runtime.module.readPickedDocument;
  expect((await pickFiles(1))[0].data).toBe("QUJD");
  expect(f.base64).toHaveBeenCalledTimes(2);
});

it("limits encoding before fetching more documents, including when sizes are missing", async () => {
  runtime.pick.mockResolvedValue({ result: [file(), file(), file()] });
  runtime.module.readPickedDocument!
    .mockResolvedValueOnce({ name: "First", data: "A".repeat(12 * 1024 * 1024) })
    .mockResolvedValueOnce({ name: "Second", data: null });
  await expect(pickFiles(3)).rejects.toThrow(/too large to send together/);
  expect(runtime.module.readPickedDocument).toHaveBeenLastCalledWith(uri, 9 * 1024 * 1024);
  expect(runtime.module.readPickedDocument).toHaveBeenCalledTimes(2);
});

it("does not retry failures through the unbounded reader or read anything on cancel", async () => {
  const f = file();
  runtime.pick.mockResolvedValueOnce({ canceled: true }).mockResolvedValue({ result: [f] });
  expect(await pickFiles(1)).toEqual([]);
  runtime.module.readPickedDocument!.mockResolvedValueOnce({ name: "Large", data: null })
    .mockRejectedValueOnce(new Error("No grant"));
  await expect(pickFiles(1)).rejects.toThrow(/Large is over/);
  await expect(pickFiles(1)).rejects.toThrow("No grant");
  expect(runtime.module.readPickedDocument).toHaveBeenCalledTimes(2);
  expect(f.base64).not.toHaveBeenCalled();
});
