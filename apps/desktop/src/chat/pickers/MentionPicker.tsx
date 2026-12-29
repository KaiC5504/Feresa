/** A path as written after `@`: in quotes when it has a space, which Claude Code reads as one path. */
export const mentionText = (path: string) => (/\s/.test(path) ? `"${path}"` : path);
