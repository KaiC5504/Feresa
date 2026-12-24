/** Paths on a host, from its root with `/` between folders. */

export const joined = (folder: string, name: string) => (folder.endsWith("/") ? folder + name : `${folder}/${name}`);

export const lastName = (path: string) => path.slice(path.lastIndexOf("/") + 1) || path;

export const parentOf = (path: string) => path.slice(0, Math.max(1, path.lastIndexOf("/")));

export const isWithin = (path: string, folder: string) => path === folder || path.startsWith(joined(folder, ""));

/** The folders from `root` down to `path`, both included; `path` has to be within it. */
export function between(root: string, path: string): string[] {
  const all = [path];
  while (all[0] !== root && all[0] !== "/") all.unshift(parentOf(all[0]!));
  return all;
}

/** With the home folder as `~`. */
export function shortPath(path: string, home: string | undefined): string {
  if (home === undefined || home === "/" || !isWithin(path, home)) return path;
  return `~${path.slice(home.length)}`;
}

/**
 * The path as one word of a shell's command. Undefined with a control character in it, which a
 * terminal would take as a key: a file's name may not press Enter. Backslashes stand outside the
 * quotes, as fish reads them inside.
 */
export function shellWord(path: string): string | undefined {
  if (/[\u0000-\u001f\u007f-\u009f]/.test(path)) return undefined;
  if (/^[\w@%+=:,./-]+$/.test(path)) return path;
  return `'${path.replace(/['\\]/g, (c) => `'\\${c}'`)}'`;
}
