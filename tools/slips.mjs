// Counts how often Claude was refused or held by Feresa, and used another browser although it had
// Feresa's, from Claude Code's own transcripts: node tools/slips.mjs [days, 14 unless given] [folder]
import { createReadStream, readdirSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { join, sep } from "node:path";
import { createInterface } from "node:readline";

const days = Number(process.argv[2] ?? 14);
const root = process.argv[3] ?? join(homedir(), ".claude", "projects");
const since = Date.now() - days * 86_400_000;
const BEGINS = /^.{0,200}?Feresa (?:stopped this: |held this (?:call|command); nothing is wrong with it\. )(.*)/s;
const BROWSER = /^mcp__(?!feresa__).*browser/;

const files = readdirSync(root, { recursive: true })
  .filter((name) => name.endsWith(".jsonl"))
  .map((name) => join(root, name))
  .filter((file) => statSync(file).mtimeMs >= since);

const seen = new Set();
const slips = new Map();
const chats = { main: 0, subagent: 0 };

function add(who, what, file) {
  const key = `${who}\t${what}`;
  const entry = slips.get(key) ?? { calls: 0, files: new Set() };
  entry.calls += 1;
  entry.files.add(file);
  slips.set(key, entry);
}

/// The start of a reason without what differs each time: paths, numbers and branch names.
function reason(text) {
  const plain = text.replace(/[A-Za-z]:\\\S+/g, "…").replace(/\d+/g, "N");
  return plain.split(/[.:(]/)[0].slice(0, 90);
}

async function read(file) {
  const who = file.includes(`${sep}subagents${sep}`) ? "subagent" : "main";
  let hasFeresa = false;
  const others = [];
  for await (const line of createInterface({ input: createReadStream(file) })) {
    hasFeresa ||= line.includes("mcp__feresa__browser_open");
    const refused = line.includes("Feresa stopped this") || line.includes("Feresa held this");
    if (!refused && !line.includes('"name":"mcp__')) continue;
    let entry;
    try {
      entry = JSON.parse(line);
    } catch {
      continue;
    }
    if (Date.parse(entry.timestamp) < since) continue;
    const content = entry.message?.content;
    if (!Array.isArray(content)) continue;
    for (const block of content) {
      const id = block.tool_use_id ?? block.id;
      if (block.type === "tool_use" && BROWSER.test(block.name) && !seen.has(id)) {
        seen.add(id);
        others.push(block.name.split("__")[1]);
      }
      if (block.type !== "tool_result" || !block.is_error || seen.has(id)) continue;
      const text = typeof block.content === "string" ? block.content : (block.content?.[0]?.text ?? "");
      const told = BEGINS.exec(text);
      if (!told) continue;
      seen.add(id);
      add(who, reason(told[1]), file);
    }
  }
  if (!hasFeresa) return;
  chats[who] += 1;
  for (const server of others) add(who, `another browser: ${server}`, file);
}

const queue = [...files];
await Promise.all(
  Array.from({ length: 8 }, async () => {
    for (let file = queue.pop(); file; file = queue.pop()) await read(file);
  }),
);

console.log(`Last ${days} days: ${chats.main} chats and ${chats.subagent} subagents that had Feresa's tools`);
const rows = [...slips].sort(([, a], [, b]) => b.calls - a.calls);
for (const [key, { calls, files: where }] of rows) {
  const [who, what] = key.split("\t");
  console.log(`${String(calls).padStart(5)} calls in ${String(where.size).padStart(3)}  ${who.padEnd(8)}  ${what}`);
}
