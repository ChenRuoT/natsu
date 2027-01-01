import { describe, expect, it } from "vitest";
import { inlineText, parseInline } from "@/features/sessions/markdownParser";
import { destination } from "@/features/sessions/messageLinks";

const links = (text: string) => parseInline(text).filter(node => node.type === "link");

describe("message link destinations", () => {
  it("keeps nested parentheses, case, query, fragment and explicit punctuation", () => {
    const address = "Https://Example.test/(v1)/a_(nested_(id))?q=x%20y&other=2#top!";
    const [node] = links('[**report**](' + address + ' "title").');
    expect(node.href).toBe(address);
    expect(inlineText(node.children)).toBe("report");
    expect(destination(node.href)).toEqual({ kind: "web", url: address.replace("Https:", "https:") });
    expect(links(String.raw`[x](https://a.test/a\(b\))`)[0].href).toBe("https://a.test/a(b)");
    expect(links("[file](<docs/test file.md>)")[0].href).toBe("docs/test file.md");
  });

  it("separates prose punctuation from bare URLs without breaking host brackets or nested parentheses", () => {
    const text = "See (HTTPS://example.test/v_(a(b))?q=2#section), https://[::1]:443/a. 还有https://x。";
    expect(links(text).map(node => node.href)).toEqual([
      "HTTPS://example.test/v_(a(b))?q=2#section", "https://[::1]:443/a", "https://x",
    ]);
    expect(inlineText(parseInline(text))).toBe(text);
    expect(links("xhttps://example.test")).toHaveLength(0);
  });

  it("prevents another actionable URL inside the label", () => {
    const [node] = links("[**https://example.test**](https://other.test)");
    expect(node.children).toEqual([{ type: "strong", children: [{ type: "text", text: "https://example.test" }] }]);
  });

  it.each(["http:/missing", "https:///path", "https://a.test/b%q", "https://host:99999/", "http://a b", "https://u:p@a.test/"])(
    "does not launch an invalid address %s", address => expect(destination(address).kind).toBe("invalid"),
  );
  it.each(["mailto:test@example.test", "intent://something", "file:///tmp/file", "content://demo", "natsu://pair?i=test"])(
    "does not launch a scheme %s", address => expect(destination(address).kind).toBe("unsupported"),
  );
  it.each(["/absolute", "//computer/file", "C:\\demo.txt", "../unrelated", "a/%2e%2E/unrelated", "%2fetc", "a%00b", "#fragment"])(
    "does not forward a non-project path %s", address => expect(destination(address).kind).toBe("unavailable"),
  );
  it("keeps checkout-relative paths and supported source locations", () => {
    expect(destination("src\\app.ts:12:2")).toEqual({ kind: "project", path: "src/app.ts:12:2" });
    expect(destination("docs/path%20here.md#L9-L12")).toEqual({ kind: "project", path: "docs/path here.md#L9-L12" });
  });
});
