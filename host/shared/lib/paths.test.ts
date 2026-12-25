import { describe, expect, it } from "vitest";
import { slash } from "./paths";

describe("slash", () => {
  it("normalizes Windows separators", () => {
    expect(slash("C:\\Users\\me\\code")).toBe("C:/Users/me/code");
  });
});
