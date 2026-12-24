/** Keys by their place on the keyboard, as numbers on a USB keyboard (HID usage page 7). */
const USAGES: Record<string, number> = {
  Enter: 0x28, Escape: 0x29, Backspace: 0x2a, Tab: 0x2b, Space: 0x2c, Minus: 0x2d, Equal: 0x2e, BracketLeft: 0x2f,
  BracketRight: 0x30, Backslash: 0x31, Semicolon: 0x33, Quote: 0x34, Backquote: 0x35, Comma: 0x36, Period: 0x37,
  Slash: 0x38, CapsLock: 0x39, Home: 0x4a, PageUp: 0x4b, Delete: 0x4c, End: 0x4d, PageDown: 0x4e, ArrowRight: 0x4f,
  ArrowLeft: 0x50, ArrowDown: 0x51, ArrowUp: 0x52, NumpadEnter: 0x58, IntlBackslash: 0x64,
  ShiftLeft: 0xe1, AltLeft: 0xe2, ShiftRight: 0xe5, AltRight: 0xe6,
  // Copy, paste and undo are with Command there.
  ControlLeft: 0xe3, ControlRight: 0xe7,
};

export function usageOf(code: string): number | undefined {
  const [, letter, digit, f] = /^(?:Key([A-Z])|Digit(\d)|F(\d|1[0-2]))$/.exec(code) ?? [];
  if (letter !== undefined) return 0x04 + letter.charCodeAt(0) - 65;
  if (digit !== undefined) return 0x1e + ((Number(digit) + 9) % 10);
  if (f !== undefined) return 0x39 + Number(f);
  return USAGES[code];
}

const SHIFTED = "~!@#$%^&*()_+{}|:\"<>?";
const PLAIN = "`1234567890-=[]\\;',./";
const NAMED: Record<string, string> = {
  "`": "Backquote", "-": "Minus", "=": "Equal", "[": "BracketLeft", "]": "BracketRight", "\\": "Backslash", ";": "Semicolon",
  "'": "Quote", ",": "Comma", ".": "Period", "/": "Slash", " ": "Space", "\n": "Enter", "\t": "Tab",
};

/** The key of a US keyboard that types this character; none for one that is on no key. */
export function keyOf(character: string): { usage: number; shift: boolean } | undefined {
  const at = SHIFTED.indexOf(character);
  const plain = at < 0 ? character.toLowerCase() : PLAIN[at]!;
  const code = /^[a-z]$/.test(plain) ? `Key${plain.toUpperCase()}` : /^\d$/.test(plain) ? `Digit${plain}` : NAMED[plain];
  const usage = code === undefined ? undefined : usageOf(code);
  return usage === undefined ? undefined : { usage, shift: at >= 0 || /^[A-Z]$/.test(character) };
}

const FERESA_KEYS = ["Tab", "KeyB", "KeyT", "KeyW", "KeyN", "Backquote"];

/** Whether Feresa keeps this key for itself, as it does over a web page. */
export const isFeresas = (event: { ctrlKey: boolean; altKey: boolean; code: string }) =>
  event.ctrlKey && !event.altKey && FERESA_KEYS.includes(event.code);
