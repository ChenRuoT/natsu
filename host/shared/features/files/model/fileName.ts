export function wellFormedFileName(filename: string): string {
  if (!filename) return filename;
  return filename.replace(/^\t+|\t+$/g, "").replace(/[/\\]+$/, "");
}

export function pathSegments(name: string): string[] {
  return wellFormedFileName(name).split(/[/\\]/).filter(Boolean);
}

export function leafName(raw: string): string {
  const names = pathSegments(raw);
  return names[names.length - 1] ?? "";
}
