const NAMED: Record<string, string> = {
  ctrl: "ControlLeft", control: "ControlLeft", shift: "ShiftLeft", alt: "AltLeft", win: "MetaLeft", windows: "MetaLeft", meta: "MetaLeft",
  enter: "Enter", return: "Enter", backspace: "Backspace", tab: "Tab", escape: "Escape", esc: "Escape", space: "Space",
  delete: "Delete", del: "Delete", insert: "Insert", home: "Home", end: "End", pageup: "PageUp", pagedown: "PageDown",
  up: "ArrowUp", down: "ArrowDown", left: "ArrowLeft", right: "ArrowRight", printscreen: "PrintScreen", menu: "ContextMenu",
  "-": "Minus", "=": "Equal", plus: "NumpadAdd", "[": "BracketLeft", "]": "BracketRight", "\\": "Backslash", ";": "Semicolon",
  "'": "Quote", ",": "Comma", ".": "Period", "/": "Slash", "`": "Backquote",
};

/** The key with this name, as `KeyboardEvent.code` has it. */
export function codeOf(name: string): string | undefined {
  if (/^[a-z]$/.test(name)) return `Key${name.toUpperCase()}`;
  if (/^\d$/.test(name)) return `Digit${name}`;
  if (/^f([1-9]|1\d|2[0-4])$/.test(name)) return name.toUpperCase();
  return Object.hasOwn(NAMED, name) ? NAMED[name] : undefined;
}

/** The keys held together for something like `ctrl+shift+t`, in the order they go down. */
export function keysOf(said: string): string[] {
  const names = said.trim().toLowerCase().replace(/(^|\+)\+$/, "$1plus").split("+").map((name) => name.trim());
  return names.map((name) => {
    const code = codeOf(name);
    if (code === undefined) throw new Error(`There is no key ${name === "" ? "without a name" : name}. Give keys such as enter, f5, ctrl+c or win+r. Nothing was done.`);
    return code;
  });
}
