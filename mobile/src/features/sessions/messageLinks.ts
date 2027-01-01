/** A Markdown destination may contain balanced parentheses. Only an
 * unescaped, unmatched close terminates it. The optional title is not part
 * of the address. Angle brackets allow a file name to contain spaces. */
export function markdownLink(text: string, start: number) {
  const labelEnd = text.indexOf("]", start + 1);
  if (labelEnd <= start + 1 || text[labelEnd + 1] !== "(") return;
  const label = text.slice(start + 1, labelEnd);
  let at = labelEnd + 2;
  const angled = text[at] === "<";
  if (angled) at++;
  let href = "";
  let depth = 0;
  for (; at < text.length; at++) {
    const char = text[at];
    if (char === "\\" && /[()<>]/.test(text[at + 1] ?? "")) {
      href += text[++at];
      continue;
    }
    if (angled) {
      if (char === ">") break;
      if (char === "\n" || char === "<") return;
    } else {
      if (/\s/.test(char)) break;
      if (char === "(") depth++;
      if (char === ")") {
        if (!depth) break;
        depth--;
      }
    }
    href += char;
  }
  if (!href || depth > 0 || at === text.length) return;
  if (angled) at++;
  const end = /^(?:[ \t]+"[^"\n]*")?[ \t]*\)/.exec(text.slice(at));
  return end ? { label, href, end: at + end[0].length } : undefined;
}

/** Balance parentheses and IPv6 host brackets before trimming surrounding
 * prose. Explicit destinations above retain their final punctuation. */
export function bareUrl(text: string, start: number) {
  if (/\w/.test(text[start - 1] ?? "") || !/^https?:\/\//i.test(text.slice(start, start + 8))) return;
  const closes: string[] = [];
  let at = start;
  for (; at < text.length; at++) {
    const char = text[at];
    if (/[\s<>"“”‘’《》「」（），。！？、；]/.test(char)) break;
    if (char === "(") closes.push(")");
    if (char === "[") closes.push("]");
    if ((char === ")" || char === "]") && closes.pop() !== char) break;
  }
  while (at > start && /[.,;:!?']/.test(text[at - 1])) at--;
  const href = text.slice(start, at);
  if (/^https?:\/\/./i.test(href)) return href;
}

type Destination =
  | { kind: "web"; url: string }
  | { kind: "project"; path: string }
  | { kind: "invalid" | "unsupported" | "unavailable" };

/** This is only a dispatch decision. The computer still resolves files
 * against the selected project's authorized checkout. No OS file intents. */
export function destination(href: string): Destination {
  if (/^https?:/i.test(href)) {
    if (!/^https?:\/\/[^/\\?#]/i.test(href) || /[\s\\\p{Cc}]|%(?![\da-f]{2})/iu.test(href)) return { kind: "invalid" };
    try {
      const url = new URL(href);
      if (!url.hostname || url.username || url.password) return { kind: "invalid" };
      // Android intent matching expects a lowercase scheme. Keep the rest,
      // including signed query strings, fragment and percent escapes intact.
      return { kind: "web", url: href.replace(/^https?:/i, scheme => scheme.toLowerCase()) };
    } catch {
      return { kind: "invalid" };
    }
  }
  if (/^[a-z][a-z\d+.-]*:/i.test(href) && !/^[a-z]:[\\/]/i.test(href)) return { kind: "unsupported" };
  try {
    const path = decodeURIComponent(href).replaceAll("\\", "/");
    const name = path.replace(/#L\d+(?:-L\d+)?$/, "").replace(/(?::\d+){1,2}$/, "");
    if (!name || /^[~/]/.test(name) || /[:?#\p{Cc}]/u.test(name) || name.split("/").includes("..")) {
      return { kind: "unavailable" };
    }
    return { kind: "project", path };
  } catch {
    return { kind: "unavailable" };
  }
}
