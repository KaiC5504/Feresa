import { asPath, isElsewhere, namedPage } from "../chat/links";

const SCHEME = "feresa-file:";
/** A path and the line behind it, as compilers, GitHub and Claude write them. */
const PLACE = /^(.+?)(?::(\d+)(?:[:-]\d+)*|#L(\d+)(?:C\d+)?(?:-L?\d+(?:C\d+)?)?)?$/;
const HEADING = /^(.+?\.(?:md|markdown))#(.+)$/i;
/** What no file on Windows can have in its name, or code has and a path hardly ever does. */
const NO_PATH = /[\0-\x1f<>|*?"`{};=]|\(\)|\s{2}|^-/;
const LONGEST = 400;

export const isMarkdown = (path: string) => /\.(md|markdown)$/i.test(path);

/** What Run is offered for, as in the core's `session_files.rs`. */
export const isProgram = (path: string) => /\.(cmd|bat|ps1|exe)$/i.test(path);

/** `heading` is a heading's or an anchor's name, as after the `#` of a link. */
export type NamedFile = { path: string; line?: number; heading?: string };

/** The file `text` may name, and the line or heading in it; only the core knows whether it is there. */
export function namedFile(text: string): NamedFile | undefined {
  const found = text.length > LONGEST ? null : PLACE.exec(asPath(text.trim()) ?? "");
  if (found === null || isElsewhere(found[1]!)) return undefined;
  const [, path, heading] = HEADING.exec(found[1]!) ?? [undefined, found[1]!];
  if (NO_PATH.test(path) || !(/[\\/]/.test(path) || /\.[\w-]+$/.test(path))) return undefined;
  const line = found[2] ?? found[3];
  if (line !== undefined) return { path, line: Number(line) };
  return heading === undefined ? { path } : { path, heading };
}

/** The address a chat's link to a file leads to; `path` is from the session's folder. */
export function fileAddress({ path, line, heading }: NamedFile): string {
  const place = heading === undefined ? line : `:${encodeURIComponent(heading)}`;
  return `${SCHEME}${encodeURIComponent(path)}${place === undefined ? "" : `#${place}`}`;
}

export function fileAt(address: string): NamedFile | undefined {
  if (!address.startsWith(SCHEME)) return undefined;
  const [written, place] = address.slice(SCHEME.length).split("#");
  const path = decodeURIComponent(written!);
  if (place === undefined) return { path };
  return place.startsWith(":") ? { path, heading: decodeURIComponent(place.slice(1)) } : { path, line: Number(place) };
}

type Named = (sessionId: string, paths: string[]) => Promise<(string | null)[]>;

/**
 * Finds which of a chat's paths are files of the session, and answers their addresses. A chat that
 * opens asks for each message and step apart, so what is asked in one go is sent as one question.
 */
export function createFileFinder(named: Named) {
  let waiting: { sessionId: string; paths: Set<string>; found: Promise<Map<string, string | null>> } | undefined;

  function ask(sessionId: string, paths: string[]) {
    if (waiting?.sessionId !== sessionId) {
      const asked = new Set<string>();
      const found = new Promise<void>((resolve) => setTimeout(resolve)).then(async () => {
        if (waiting?.paths === asked) waiting = undefined;
        const list = [...asked];
        const names = await named(sessionId, list);
        return new Map(list.map((path, i) => [path, names[i] ?? null]));
      });
      waiting = { sessionId, paths: asked, found };
    }
    for (const path of paths) waiting.paths.add(path);
    return waiting.found;
  }

  return async (sessionId: string, texts: string[]): Promise<(string | null)[]> => {
    // An HTML file opens as a page, which the shell looks for.
    const files = texts.map((text) => (namedPage(text) === undefined ? namedFile(text) : undefined));
    const paths = files.flatMap((file) => (file === undefined ? [] : [file.path]));
    if (paths.length === 0) return texts.map(() => null);
    const found = await ask(sessionId, paths);
    return files.map((file) => {
      const path = file && found.get(file.path);
      return path ? fileAddress({ ...file, path }) : null;
    });
  };
}
