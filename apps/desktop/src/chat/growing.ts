import type { Marked, Token, Tokens, TokensList } from "marked";

/** The marker that starts a list item, as the lexer reads it. */
const BULLET = /^ {0,3}([*+-]|\d{1,9}[.)])/;
/** What the lexer takes for a blank line between two items, which makes the whole list loose. */
const ENDS_BLANK = /\n[ \t]*\n[ \t]*$/;
const BLANK_BETWEEN = /\n.*\n/;
/**
 * What changes blocks far from it: an address for links such as `[this][name]`, or the start of one, and
 * an `<a>` of the text's own, in which the lexer makes no links until it is closed.
 */
const FAR_REACHING = /^(?:[ \t>]|(?:[*+-]|\d{1,9}[.)])[ \t])*\[(?:[^\n]*|(?:\\[^]|[^[\]\\])+)\]:|<a /im;

/** From where in the text on it is read again as it grows, and what makes the blocks whole again. */
type Kept = { at: number; lead: string; join(fresh: Token[]): Token[] | undefined };

const lengthOf = (tokens: { raw: string }[]) => tokens.reduce((sum, { raw }) => sum + raw.length, 0);

function lastThing(tokens: Token[]) {
  let at = tokens.length - 1;
  while (at >= 0 && tokens[at]!.type === "space") at--;
  return at;
}

/** All but the last two items of a list the text ends in: the next words can still change those. */
function keptItems(list: Tokens.List, before: Token[], start: number): Kept | undefined {
  const count = list.items.length - 2;
  const bullet = BULLET.exec(list.items[0]?.raw ?? "")?.[1];
  if (count < 1 || bullet === undefined) return undefined;
  const items = list.items.slice(0, count);
  const isLoose = items.some(
    ({ raw, tokens }) => ENDS_BLANK.test(raw) || tokens.some((token) => token.type === "space" && BLANK_BETWEEN.test(token.raw)),
  );
  // Loose only by an item still being written, it may yet turn out tight.
  if (list.loose !== isLoose) return undefined;
  // An item with a blank line after it makes the rest loose too. Its text stands far enough in that
  // no item that follows is taken for one inside it.
  const lead = isLoose ? `${bullet}    x\n\n` : "";
  const length = lengthOf(items);
  return {
    at: start + length,
    lead,
    join([first, ...rest]) {
      if (first?.type !== "list") return undefined;
      const fresh = first as Tokens.List;
      if (fresh.loose !== isLoose) return undefined;
      const added = isLoose ? fresh.items.slice(1) : fresh.items;
      const raw = list.raw.slice(0, length) + fresh.raw.slice(lead.length);
      return [...before, { ...list, raw, items: [...items, ...added] }, ...rest];
    },
  };
}

/** All but the last row of a table the text ends in. */
function keptRows(table: Tokens.Table, before: Token[], start: number): Kept | undefined {
  const count = table.rows.length - 1;
  if (count < 1) return undefined;
  const lines = table.raw.split("\n");
  if (lines.length !== table.rows.length + 2) return undefined;
  const lead = `${lines[0]}\n${lines[1]}\n`;
  const length = lead.length + lines.slice(2, 2 + count).reduce((sum, line) => sum + line.length + 1, 0);
  return {
    at: start + length,
    lead,
    join([first, ...rest]) {
      if (first?.type !== "table") return undefined;
      const fresh = first as Tokens.Table;
      const raw = table.raw.slice(0, length) + fresh.raw.slice(lead.length);
      return [...before, { ...table, raw, rows: [...table.rows.slice(0, count), ...fresh.rows] }, ...rest];
    },
  };
}

function keep(text: string, tokens: Token[]): Kept | undefined {
  const last = lastThing(tokens);
  const end = tokens[last];
  if (end?.type === "list" || end?.type === "table") {
    const before = tokens.slice(0, last);
    const start = lengthOf(before);
    const kept = end.type === "list" ? keptItems(end as Tokens.List, before, start) : keptRows(end as Tokens.Table, before, start);
    if (kept !== undefined) return kept;
  }
  // After a blank line nothing before it counts, once the line that follows is whole.
  let at = lengthOf(tokens);
  for (let i = tokens.length - 1; i > 0; i--) {
    at -= tokens[i]!.raw.length;
    if (tokens[i - 1]!.type !== "space" || !text.includes("\n", at)) continue;
    const before = tokens.slice(0, i);
    return { at, lead: "", join: (fresh) => [...before, ...fresh] };
  }
  return undefined;
}

/** The start of the line from which on an address can still be in the making: its name may span lines. */
function unfinishedFrom(text: string) {
  const line = text.lastIndexOf("\n") + 1;
  let open = text.lastIndexOf("[");
  while (open > 0 && text[open - 1] === "\\") open = text.lastIndexOf("[", open - 1);
  if (open < 0 || open >= line || /(?:^|[^\\])\]/.test(text.slice(open, line))) return line;
  return text.lastIndexOf("\n", open) + 1;
}

/**
 * Reads a text into Markdown blocks. One that only grew since the last time is read again from near
 * its end on, and the blocks, list items and table rows before that are the very objects of the last time.
 */
export function createGrowingLexer(md: Marked) {
  let text = "";
  let tokens: TokensList | undefined;
  let isFarReaching = false;

  function grown(next: string): TokensList | undefined {
    if (tokens === undefined) return undefined;
    // The lexer turns these into plain line ends, so its blocks no longer say where they are in the text.
    if (next.includes("\r", text.length) || isFarReaching || lengthOf(tokens) !== text.length) return undefined;
    const kept = keep(text, tokens);
    if (kept === undefined) return undefined;
    const fresh = md.lexer(kept.lead + next.slice(kept.at));
    const joined = kept.join(fresh);
    return joined && (Object.assign(joined, { links: fresh.links }) as TokensList);
  }

  return (next: string): TokensList => {
    if (tokens !== undefined && next === text) return tokens;
    const isLonger = tokens !== undefined && next.startsWith(text);
    isFarReaching = (isLonger && isFarReaching) || FAR_REACHING.test(isLonger ? next.slice(unfinishedFrom(text)) : next);
    tokens = (isLonger ? grown(next) : undefined) ?? md.lexer(next);
    text = next;
    return tokens;
  };
}
