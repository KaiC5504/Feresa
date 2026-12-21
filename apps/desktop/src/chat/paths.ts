/** Windows paths: either slash, any case, and the `\\?\` prefix a long path may carry. */
function comparable(path: string): string {
  return path
    .replace(/^\\\\\?\\/, "")
    .replace(/\\/g, "/")
    .replace(/\/+$/, "");
}

/** `path` from the session's folder, with forward slashes; a path outside the folder stays as it is. */
export function shownPath(path: string, workdir: string | undefined): string {
  if (workdir === undefined || workdir === "") return path;
  const root = comparable(workdir);
  const full = comparable(path);
  if (full.toLowerCase() === root.toLowerCase()) return ".";
  if (full.length > root.length + 1 && full.toLowerCase().startsWith(`${root.toLowerCase()}/`)) {
    return full.slice(root.length + 1);
  }
  return path;
}
