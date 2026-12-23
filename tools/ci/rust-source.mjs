// Reads just enough Rust to find the tests in a file.
import { readFileSync } from "node:fs";

const TEST = /#\[(?:\w+::)*test\b[^\]]*\]/g;
const FOR_TESTS = /#\[cfg\((?:all\()?test\b[^\]]*\]/g;

/** The file with comments and what is in quotes blanked out, every line where it was. */
export function readRust(file) {
  const text = readFileSync(file, "utf8");
  const blank = (part) => part.replace(/[^\n]/g, " ");
  // In turn: line comment, block comment, raw string, string, character. A lifetime is no character.
  const quoted = /\/\/[^\n]*|\/\*[^]*?\*\/|\bb?r(#*)"[^]*?"\1|b?"(?:\\[^]|[^"\\])*"|b?'(?:\\(?:u\{\w+\}|x\w\w|[^])|[^'\\\n])'/g;
  return text.replace(quoted, blank);
}

export const lineOf = (code, at) => code.slice(0, at).split("\n").length;

/** Each test CI runs, with its first and last line. */
export function testsIn(code) {
  return [...code.matchAll(TEST)].flatMap((found) => {
    const name = /\bfn\s+(\w+)/.exec(code.slice(found.index));
    if (!name) return [];
    const before = /(?:^[ \t]*#\[[^\n]*\n)*[^\n]*$/m.exec(code.slice(0, found.index).split("\n").slice(-6).join("\n"))?.[0] ?? "";
    const attributes = before + code.slice(found.index, found.index + name.index);
    if (/#\[(?:\w+::)*ignore\b/.test(attributes)) return [];
    return [{ name: name[1], from: lineOf(code, found.index - before.length), to: lineOf(code, endOf(code, found.index + name.index)) }];
  });
}

/** What the file itself says is only for tests: line ranges, and modules kept in files of their own. */
export function testParts(code) {
  const parts = { ranges: [], modules: [] };
  for (const found of code.matchAll(FOR_TESTS)) {
    const after = found.index + found[0].length;
    const module = /^\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;/.exec(code.slice(after));
    if (module) parts.modules.push(module[1]);
    else parts.ranges.push([lineOf(code, found.index), lineOf(code, endOf(code, after))]);
  }
  return parts;
}

/** Where the item that starts at `at` ends: its closing brace, or a semicolon before any brace. */
function endOf(code, at) {
  let depth = 0;
  for (let i = at; i < code.length; i++) {
    const c = code[i];
    if ("{([".includes(c)) depth++;
    else if ("})]".includes(c)) {
      if (--depth === 0 && c === "}") return i;
    } else if (c === ";" && depth === 0) return i;
  }
  return code.length;
}
