/** Windows' numbers of the keys that have no letter or digit of their own. */
const NAMED: Record<string, number> = {
  enter: 0x0d, return: 0x0d, backspace: 0x08, tab: 0x09, escape: 0x1b, esc: 0x1b, space: 0x20, delete: 0x2e, del: 0x2e, insert: 0x2d,
  home: 0x24, end: 0x23, pageup: 0x21, pagedown: 0x22, left: 0x25, up: 0x26, right: 0x27, down: 0x28,
  ctrl: 0x11, control: 0x11, shift: 0x10, alt: 0x12,
  ";": 0xba, "=": 0xbb, plus: 0xbb, ",": 0xbc, "-": 0xbd, ".": 0xbe, "/": 0xbf, "`": 0xc0, "[": 0xdb, "\\": 0xdc, "]": 0xdd, "'": 0xde,
};
const HELD: Record<string, "ctrl" | "shift" | "alt"> = { ctrl: "ctrl", control: "ctrl", shift: "shift", alt: "alt" };

function numberOf(name: string): number | undefined {
  if (/^[a-z0-9]$/.test(name)) return name.toUpperCase().charCodeAt(0);
  const f = /^f([1-9]|1\d|2[0-4])$/.exec(name)?.[1];
  if (f !== undefined) return 0x6f + Number(f);
  return Object.hasOwn(NAMED, name) ? NAMED[name] : undefined;
}

/** The key, with those held under it, for something like `ctrl+shift+s`. */
export function keyOf(said: string): { key: number; ctrl?: true; shift?: true; alt?: true } {
  const names = said.trim().toLowerCase().replace(/(^|\+)\+$/, "$1plus").split("+").map((name) => name.trim());
  const last = names.pop()!;
  const key = numberOf(last);
  const held = names.map((name) => (Object.hasOwn(HELD, name) ? HELD[name] : undefined));
  if (key === undefined || held.includes(undefined)) {
    throw new Error(`There is no key ${said.trim() || "without a name"}. Give one such as enter, f5, w or ctrl+s. Nothing was done.`);
  }
  return { key, ...Object.fromEntries(held.map((name) => [name, true])) };
}
