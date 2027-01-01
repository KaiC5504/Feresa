// Writes the PC's icons that the iPhone app uses to ios/Shared/Icons.swift: node tools/phone-icons.mjs
// With --check it writes nothing, and fails when that file is not what it would write.
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const SOURCES = {
  ui: "apps/desktop/src/ui/Icon.tsx",
  chat: "apps/desktop/src/chat/icons.tsx",
  github: "apps/desktop/src/github/icons.tsx",
};

/** The phone's name for each, and where the PC has it. */
const ICONS = {
  agents: "chat.agents",
  attach: "chat.clip",
  back: "ui.back",
  bin: "ui.bin",
  branch: "chat.branch",
  bulb: "chat.bulb",
  chat: "ui.chat",
  check: "chat.check",
  chevron: "chat.chevron",
  chevronDown: "chat.chev-d",
  circle: "chat.circle",
  close: "ui.close",
  copy: "chat.copy",
  desktop: "ui.desktop",
  devices: "ui.devices",
  down: "chat.down",
  download: "ui.download",
  edit: "chat.edit",
  enter: "chat.enter",
  eye: "chat.eye",
  file: "chat.file",
  find: "ui.find",
  flow: "chat.flow",
  fold: "chat.fold",
  folder: "ui.folder",
  forward: "ui.forward",
  globe: "ui.globe",
  home: "ui.home",
  image: "chat.image",
  issue: "github.issue",
  key: "ui.key",
  laptop: "ui.laptop",
  merged: "github.merged",
  more: "ui.more",
  phone: "ui.phone",
  pick: "ui.pick",
  plug: "chat.plug",
  plus: "ui.plus",
  pull: "github.pr",
  reload: "ui.reload",
  rewind: "chat.back",
  send: "chat.send",
  skill: "chat.skill",
  star: "ui.star",
  starred: "ui.star",
  stop: "chat.stop",
  terminal: "chat.terminal",
  tool: "chat.tool",
  up: "chat.up",
  upload: "ui.upload",
  warn: "chat.warn",
  web: "chat.globe",
};

/** Those the PC draws in the middle of a component: its file, and the text they come after. */
const MARKS = {
  batch: ["apps/desktop/src/drafts/BatchCard.tsx", "function BatchMark() {"],
  draft: ["apps/desktop/src/drafts/icons.tsx", "function DraftMark() {"],
  pullFailed: ["apps/desktop/src/drafts/icons.tsx", 'props.checks === "failure" ? ('],
};

/** Those only the phone has, some of them drawn over one of the PC's. */
const OWN = {
  choose: { path: "M8 9.5l4-4 4 4M8 14.5l4 4 4-4" },
  grip: { path: "M5 9.5h14M5 14.5h14" },
  // The phone without its button, crossed out.
  phoneOff: { on: "ui.phone", firstLine: true, path: "M2.5 5.5l19 13" },
  question: { on: "chat.circle", path: "M9.7 9.9a2.3 2.3 0 1 1 3.5 2c-.8.5-1.2.9-1.2 1.6M12 16.3v.01" },
};

/** Filled as well as stroked: on the PC too (`.composer-stop`), and a folder's star once it is a favourite. */
const FILLED = ["starred", "stop"];

const root = new URL("..", import.meta.url);
const read = (file) => readFileSync(new URL(file, root), "utf8").replaceAll("\r\n", "\n");

function pathsIn(file) {
  const table = read(file).match(/^const paths = (\{\n.*?\n\})/ms)?.[1];
  if (table === undefined) throw new Error(`${file} has no "const paths" table any more`);
  return new Function(`return ${table}`)();
}

/** The circles and paths between the first tag after `start` and the one that closes it, each as a path. */
function drawnIn(file, start) {
  const inside = read(file).split(start)[1]?.match(/<(?:svg|Mark)?(?:\s[^>]*)?>(.*?)<\/(?:svg|Mark)?>/s)?.[1];
  if (inside === undefined) throw new Error(`${file} has no drawing after "${start}" any more, which the iPhone app uses`);
  const shape = /<(circle|path)((?:\s+[\w-]+="[^"]*")*)\s*\/>/g;
  const unread = inside.replace(shape, "").trim();
  if (unread !== "") throw new Error(`cannot read "${unread}" after "${start}" in ${file}`);
  return [...inside.matchAll(shape)].map(([text, tag, attributes]) => {
    const given = Object.fromEntries([...attributes.matchAll(/([\w-]+)="([^"]*)"/g)].map((found) => found.slice(1)));
    const { class: _, d, cx, cy, r, "stroke-dasharray": dash, ...others } = given;
    if (Object.keys(others).length > 0 || (tag === "path" && dash !== undefined)) throw new Error(`cannot read ${text} in ${file}`);
    if (tag === "path") return d;
    return dash === undefined ? circle(+cx, +cy, +r) : dashes(+cx, +cy, +r, ...dash.split(/[\s,]+/).map(Number));
  });
}

const circle = (x, y, r) => `M${x} ${y + r}a${r} ${r} 0 1 0 0 ${-2 * r} ${r} ${r} 0 0 0 0 ${2 * r}z`;

/** A dashed circle as arcs: as many dashes as fit whole, evenly apart. */
function dashes(x, y, r, dash, gap = dash) {
  const at = (angle) => `${x + r * Math.cos(angle)} ${y + r * Math.sin(angle)}`;
  const count = Math.floor((2 * Math.PI * r) / (dash + gap));
  return Array.from({ length: count }, (_, i) => {
    const from = (i * 2 * Math.PI) / count;
    return `M${at(from)}A${r} ${r} 0 0 1 ${at(from + dash / r)}`;
  }).join("");
}

/** An arc as curves, each of a quarter turn at most (SVG 1.1, F.6.5). */
function curves([x1, y1], rx, ry, turn, large, sweep, [x2, y2]) {
  if (x1 === x2 && y1 === y2) return [];
  if (rx === 0 || ry === 0) return [[x1, y1, x2, y2, x2, y2]];
  const phi = (turn * Math.PI) / 180;
  const [cos, sin] = [Math.cos(phi), Math.sin(phi)];
  const [dx, dy] = [(x1 - x2) / 2, (y1 - y2) / 2];
  const [x, y] = [cos * dx + sin * dy, cos * dy - sin * dx];
  const grow = Math.max(1, Math.hypot(x / rx, y / ry));
  rx *= grow;
  ry *= grow;
  const [a, b] = [(rx * y) ** 2, (ry * x) ** 2];
  const off = (large === sweep ? -1 : 1) * Math.sqrt(Math.max(0, (rx * ry) ** 2 - a - b) / (a + b));
  const [cx, cy] = [(off * rx * y) / ry, (-off * ry * x) / rx];
  const start = Math.atan2((y - cy) / ry, (x - cx) / rx);
  let angle = Math.atan2((-y - cy) / ry, (-x - cx) / rx) - start;
  if (sweep && angle < 0) angle += 2 * Math.PI;
  if (!sweep && angle > 0) angle -= 2 * Math.PI;
  const parts = Math.max(1, Math.ceil(Math.abs(angle) / (Math.PI / 2) - 1e-9));
  const step = angle / parts;
  const pull = (4 / 3) * Math.tan(step / 4);
  const at = (u, v) => [
    cos * rx * u - sin * ry * v + cos * cx - sin * cy + (x1 + x2) / 2,
    sin * rx * u + cos * ry * v + sin * cx + cos * cy + (y1 + y2) / 2,
  ];
  return Array.from({ length: parts }, (_, i) => {
    const [from, to] = [start + i * step, start + (i + 1) * step];
    return [
      ...at(Math.cos(from) - pull * Math.sin(from), Math.sin(from) + pull * Math.cos(from)),
      ...at(Math.cos(to) + pull * Math.sin(to), Math.sin(to) - pull * Math.cos(to)),
      ...at(Math.cos(to), Math.sin(to)),
    ];
  });
}

const TAKES = { M: 2, L: 2, H: 1, V: 1, C: 6, S: 4, Q: 4, A: 7, Z: 0 };

/** The path in absolute M, L, C and Z alone, each number a word of its own, which is all the phone reads. */
function plain(path) {
  let rest = path;
  const take = (pattern) => {
    const found = rest.match(pattern);
    if (found === null) return undefined;
    rest = rest.slice(found[0].length);
    return found[1];
  };
  const number = (what) => {
    // An arc's flags may stand without a space around them.
    const word = take(what === "flag" ? /^[\s,]*([01])/ : /^[\s,]*([-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?)/i);
    if (word === undefined) throw new Error(`cannot read "${rest}" of the path "${path}"`);
    return Number(word);
  };
  const out = [];
  let [at, start, bend] = [[0, 0], [0, 0], undefined];
  const put = (command, ...numbers) => {
    out.push(command + numbers.map((n) => Number(n.toFixed(3)) + 0).join(" "));
    if (numbers.length > 0) at = numbers.slice(-2);
  };
  let command;
  while (rest.trim() !== "") {
    const next = take(/^[\s,]*([a-z])/i);
    if (next === undefined && (command === undefined || command.toUpperCase() === "Z")) number();
    // More numbers after a move are lines.
    command = next ?? (command === "M" ? "L" : command === "m" ? "l" : command);
    const kind = command.toUpperCase();
    if (TAKES[kind] === undefined) throw new Error(`cannot read "${command}" of the path "${path}"`);
    const [x, y] = command === kind ? [0, 0] : at;
    const n = Array.from({ length: TAKES[kind] }, (_, i) => number(kind === "A" && (i === 3 || i === 4) ? "flag" : ""));
    const points = n.map((value, i) => value + (i % 2 === 0 ? x : y));
    const mirrored = () => (bend === undefined ? at : [2 * at[0] - bend[0], 2 * at[1] - bend[1]]);
    let bent;
    if (kind === "M") {
      put("M", ...points);
      start = at;
    } else if (kind === "L") put("L", ...points);
    else if (kind === "H") put("L", n[0] + x, at[1]);
    else if (kind === "V") put("L", at[0], n[0] + y);
    else if (kind === "C" || kind === "S") {
      const all = kind === "C" ? points : [...mirrored(), ...points];
      bent = all.slice(2, 4);
      put("C", ...all);
    } else if (kind === "Q") {
      const [qx, qy, tx, ty] = points;
      const [fx, fy] = at;
      put("C", fx + ((qx - fx) * 2) / 3, fy + ((qy - fy) * 2) / 3, tx + ((qx - tx) * 2) / 3, ty + ((qy - ty) * 2) / 3, tx, ty);
    } else if (kind === "A") {
      for (const curve of curves(at, Math.abs(n[0]), Math.abs(n[1]), n[2], n[3], n[4], [n[5] + x, n[6] + y])) put("C", ...curve);
    } else {
      put("Z");
      at = start;
    }
    bend = bent;
  }
  if (out.length === 0) throw new Error(`nothing is drawn by the path "${path}"`);
  return out.join(" ");
}

function swift() {
  const sets = Object.fromEntries(Object.entries(SOURCES).map(([set, file]) => [set, pathsIn(file)]));
  const inSet = (source) => {
    const [set, theirs] = source.split(/\.(.*)/s);
    const path = sets[set][theirs];
    if (path === undefined) throw new Error(`${SOURCES[set]} has no "${theirs}" any more, which the iPhone app uses`);
    return { path, from: `${theirs} in ${SOURCES[set]}` };
  };
  const fromSets = Object.entries(ICONS).map(([name, source]) => {
    const { path, from } = inSet(source);
    return { name, paths: [path], from };
  });
  const marks = Object.entries(MARKS).map(([name, [file, start]]) => ({ name, paths: drawnIn(file, start), from: `drawn in ${file}` }));
  const own = Object.entries(OWN).map(([name, { on, firstLine, path }]) => {
    const from = "own drawing in tools/phone-icons.mjs";
    if (on === undefined) return { name, paths: [path], from };
    const under = inSet(on);
    const theirs = firstLine ? under.path.split(/(?=M)/)[0] : under.path;
    return { name, paths: [theirs, path], from: `${from}, on ${under.from}` };
  });
  const all = [...fromSets, ...marks, ...own].sort((a, b) => (a.name < b.name ? -1 : 1));
  return `// Written by tools/phone-icons.mjs from the PC's icons. Change those, or that script, and run it again.

/// The PC's icons, each on its 24 point grid.
nonisolated enum IconName: CaseIterable {
${all.map(({ name, from }) => `    /// ${from}\n    case ${name}`).join("\n")}

    /// Filled as well as stroked.
    var isFilled: Bool { ${FILLED.map((name) => `self == .${name}`).join(" || ")} }

    var outline: String {
        switch self {
${all.map(({ name, paths }) => `        case .${name}: "${paths.map(plain).join(" ")}"`).join("\n")}
        }
    }
}
`;
}

const target = new URL("ios/Shared/Icons.swift", root);
const wanted = swift();
if (!process.argv.includes("--check")) {
  writeFileSync(target, wanted);
  console.log(`wrote ${fileURLToPath(target)}`);
} else if (read("ios/Shared/Icons.swift") !== wanted) {
  console.error("ios/Shared/Icons.swift does not have the PC's icons as they are now: run node tools/phone-icons.mjs");
  process.exit(1);
}
