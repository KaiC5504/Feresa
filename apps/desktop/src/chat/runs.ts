import type { Item } from "../protocol/Item";
import type { ItemBody } from "../protocol/ItemBody";
import type { ChatIconName } from "./icons";

/**
 * Kinds that fold into a run's one line; anything else, an approval, a question or an issue card
 * above all, ends the run. A to-do update folds too: the right panel's Plan card shows the list.
 */
const FOLDED = new Set<ItemBody["type"]>(["tool_step", "thinking", "subagent", "todo"]);

export type Rows = {
  /** One key per row: an item's id, or a run's first id. */
  keys: string[];
  /** The items of each run of two or more, by the run's key. */
  runs: Map<string, string[]>;
  /** Each item's row key. */
  rowOf: Map<string, string>;
};

export function rowsOf(ids: string[], kind: (id: string) => ItemBody["type"] | undefined): Rows {
  const keys: string[] = [];
  const runs = new Map<string, string[]>();
  const rowOf = new Map<string, string>();
  let run: string[] = [];
  const close = () => {
    if (run.length === 1) {
      keys.push(run[0]!);
      rowOf.set(run[0]!, run[0]!);
    } else if (run.length > 1) {
      keys.push(run[0]!);
      runs.set(run[0]!, run);
      for (const id of run) rowOf.set(id, run[0]!);
    }
    run = [];
  };
  for (const id of ids) {
    const k = kind(id);
    if (k !== undefined && FOLDED.has(k)) run.push(id);
    else {
      close();
      keys.push(id);
      rowOf.set(id, id);
    }
  }
  close();
  return { keys, runs, rowOf };
}

type Tally = { icon: ChatIconName; one: string; many: (n: number) => string };

// The order the counts are read in.
const TALLIES = {
  command: { icon: "terminal", one: "ran 1 command", many: (n) => `ran ${n} commands` },
  read: { icon: "file", one: "read 1 file", many: (n) => `read ${n} files` },
  edit: { icon: "edit", one: "edited 1 file", many: (n) => `edited ${n} files` },
  search: { icon: "search", one: "searched 1 time", many: (n) => `searched ${n} times` },
  web: { icon: "globe", one: "looked at 1 web page", many: (n) => `looked at ${n} web pages` },
  issue: { icon: "dot", one: "posted 1 issue", many: (n) => `posted ${n} issues` },
  draft: { icon: "edit", one: "changed 1 draft", many: (n) => `changed ${n} drafts` },
  browser: { icon: "globe", one: "used the browser 1 time", many: (n) => `used the browser ${n} times` },
  mcp: { icon: "plug", one: "used 1 MCP tool", many: (n) => `used ${n} MCP tools` },
  tool: { icon: "tool", one: "used 1 tool", many: (n) => `used ${n} tools` },
  message: { icon: "send", one: "messaged 1 agent", many: (n) => `messaged ${n} agents` },
  agent: { icon: "agents", one: "started 1 agent", many: (n) => `started ${n} agents` },
  plan: { icon: "check", one: "updated the plan", many: (n) => `updated the plan ${n} times` },
} satisfies Record<string, Tally>;

type TallyName = keyof typeof TALLIES;

// The titles the core gives Claude's calls to Feresa's own tools.
const OWN_STEPS = new Map<string, { tally: TallyName; doing: string }>([
  ["Posted issue", { tally: "issue", doing: "posting an issue" }],
  ["Changed a draft", { tally: "draft", doing: "changing a draft" }],
  ["Browser", { tally: "browser", doing: "using the browser" }],
]);

function tallyOf(body: ItemBody): TallyName | undefined {
  switch (body.type) {
    case "subagent":
      return "agent";
    case "todo":
      return "plan";
    case "tool_step":
      if (OWN_STEPS.has(body.title)) return OWN_STEPS.get(body.title)!.tally;
      switch (body.kind) {
        case "command":
          return "command";
        case "read":
          return "read";
        case "edit":
        case "write":
          return "edit";
        case "search":
          return "search";
        case "web_fetch":
        case "web_search":
          return "web";
        case "mcp":
          return "mcp";
        default:
          return body.title === "SendMessage" ? "message" : "tool";
      }
    default:
      return undefined;
  }
}

/** What the item is doing while it still runs, or undefined once it has finished. */
export function running(body: ItemBody): string | undefined {
  switch (body.type) {
    case "thinking":
      return body.streaming ? "thinking" : undefined;
    case "subagent":
      // A background agent's step is over once it has started; the agent's own state is its business.
      return body.status === "running" && !body.background ? `running ${body.label}` : undefined;
    case "tool_step": {
      if (body.status !== "running" && body.status !== "pending") return undefined;
      if (OWN_STEPS.has(body.title)) return OWN_STEPS.get(body.title)!.doing;
      const what = body.kind === "command" ? (body.detail ?? body.title) : body.title;
      return `running ${what.split("\n")[0]}`;
    }
    default:
      return undefined;
  }
}

export type Summary = { icon: ChatIconName; text: string; failed: number; running?: string };

// How the core's refusals of a call begin (`crates/core/src/phone/rows.rs` knows them too), behind
// what Claude Code puts before a hook's words.
const HELD = /^(?:PreToolUse:\S+ hook error: )?(Feresa (?:held|stopped) this\b[^]*)$/;

/** Why Feresa kept the call from running; undefined for one that ran, or failed by itself. */
export function heldReason(body: ItemBody): string | undefined {
  if ((body.type !== "tool_step" && body.type !== "subagent") || body.status !== "failed") return undefined;
  const said = body.type === "subagent" ? body.summary : body.result?.type === "error" ? body.result.message : undefined;
  return said?.match(HELD)?.[1];
}

function failed(body: ItemBody): boolean {
  return (
    (body.type === "tool_step" || body.type === "subagent") &&
    (body.status === "failed" || body.status === "denied") &&
    heldReason(body) === undefined
  );
}

const capitalised = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

/**
 * The run's line: finished steps counted by kind, in a fixed order, how many of them failed, and the
 * latest step still running. Thoughts are not counted; a run of nothing else says so.
 */
export function summarise(items: Item[]): Summary {
  const counts = new Map<TallyName, number>();
  const present = new Set<TallyName>();
  let failures = 0;
  let now: string | undefined;
  for (const item of items) {
    const going = running(item.body);
    if (going !== undefined) now = going;
    const tally = tallyOf(item.body);
    if (tally === undefined) continue;
    present.add(tally);
    if (going === undefined) counts.set(tally, (counts.get(tally) ?? 0) + 1);
    if (failed(item.body)) failures++;
  }
  const order = Object.keys(TALLIES) as TallyName[];
  const phrases = order
    .filter((name) => counts.has(name))
    .map((name) => {
      const n = counts.get(name)!;
      return n === 1 ? TALLIES[name].one : TALLIES[name].many(n);
    });
  const first = order.find((name) => present.has(name));
  const icon = first === undefined ? "bulb" : TALLIES[first].icon;
  const text = capitalised(phrases.join(", ")) || (now === undefined ? "Thought" : "");
  if (now === undefined) return { icon, text, failed: failures };
  return { icon, text, failed: failures, running: text === "" ? capitalised(now) : now };
}
