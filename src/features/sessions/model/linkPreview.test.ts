import { describe, expect, it } from "vitest";
import { parseUserMessageLink } from "./linkPreview";

describe("parseUserMessageLink", () => {
  it("extracts a URL followed by a comment", () => {
    expect(
      parseUserMessageLink(
        "https://github.com/ChenRuoT/natsu/pull/226 check this",
      ),
    ).toEqual({
      link: {
        url: "https://github.com/ChenRuoT/natsu/pull/226",
        host: "github.com",
        displayUrl: "github.com/ChenRuoT/natsu/pull/226",
        githubWorkItem: {
          kind: "pr",
          repo: "ChenRuoT/natsu",
          number: 226,
        },
      },
      beforeText: "",
      afterText: " check this",
    });
  });

  it("recognizes GitHub issues and links to a PR subpage", () => {
    expect(
      parseUserMessageLink(
        "https://github.com/acme/widgets/issues/42#issuecomment-1",
      )?.link.githubWorkItem,
    ).toEqual({ kind: "issue", repo: "acme/widgets", number: 42 });
    expect(
      parseUserMessageLink("https://www.github.com/acme/widgets/pull/73/files")
        ?.link.githubWorkItem,
    ).toEqual({ kind: "pr", repo: "acme/widgets", number: 73 });
  });

  it("leaves other GitHub URLs as normal web links", () => {
    expect(
      parseUserMessageLink("https://github.com/acme/widgets/actions")?.link
        .githubWorkItem,
    ).toBeUndefined();
    expect(
      parseUserMessageLink("https://github.com/acme/widgets/issues/0")?.link
        .githubWorkItem,
    ).toBeUndefined();
  });

  it("preserves prose around a URL and drops sentence punctuation", () => {
    const result = parseUserMessageLink(
      "Please review (https://example.com/docs), thanks",
    );
    expect(result?.beforeText).toBe("Please review (");
    expect(result?.afterText).toBe("), thanks");
    expect(result?.link.url).toBe("https://example.com/docs");
  });

  it("returns null when there is no valid web URL", () => {
    expect(parseUserMessageLink("Nothing to preview here")).toBeNull();
  });
});
