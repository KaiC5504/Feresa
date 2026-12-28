// The measured numbers as one Markdown table: the median over all runs of a test, or its slow end where that is what
// one feels.

import { median, share } from "./lib.mjs";

const APPS = [["feresa", "Feresa"], ["cli", "Claude Code alone"], ["orca", "Orca"], ["t3code", "T3 Code"], ["emdash", "emdash"]];
const ms = (n) => (n >= 1000 ? `${(n / 1000).toFixed(2)} s` : n < 20 ? `${n.toFixed(1)} ms` : `${Math.round(n)} ms`);
const mb = (n) => `${n < 10 ? n.toFixed(1) : Math.round(n)} MB`;
const cent = (n) => `${n.toFixed(n < 1 ? 1 : 0)} %`;
/** A key that never showed counts as the 2 s it was waited for. */
const all = (runs, pick) => runs.flatMap(pick).map((one) => one ?? 2_000);
const middle = (pick, show) => (runs) => show(median(all(runs, pick)));
const slow = (pick, show) => (runs) => show(share(all(runs, pick), 0.95));
const perChat = (field) => ({ chats, before, after }) => (median(after[field]) - median(before[field])) / chats;

const ROWS = [
  ["Cold start", "start", middle(({ cold }) => cold.ready, ms)],
  ["Relaunch", "start", middle(({ again }) => again.ready, ms)],
  ["New session", "new session", middle(({ all }) => all, ms)],
  ["First word, Enter to screen", "first word", middle(({ all }) => all.map(({ whole }) => whole), ms)],
  ["· Enter to Claude's request", "first word", middle(({ all }) => all.map(({ before }) => before), ms)],
  ["· answer to screen", "first word", middle(({ all }) => all.map(({ after }) => after), ms)],
  ["First message of a new chat", "first message", middle(({ all }) => all.map(({ whole }) => whole), ms)],
  ["Typing, median", "typing", middle(({ all }) => all, ms)],
  ["Typing, p95", "typing", slow(({ all }) => all, ms)],
  ["Typing while 5 stream, median", "under load", middle(({ all }) => all, ms)],
  ["Typing while 5 stream, p95", "under load", slow(({ all }) => all, ms)],
  ["Long chat, first open", "long chat", middle(({ first }) => first, ms)],
  ["Long chat, switched back to", "long chat", middle(({ again }) => again, ms)],
  ["Memory at rest, without Claude", "rest", middle(({ mbApp }) => mbApp, mb)],
  ["Memory at rest, all", "rest", middle(({ mbAll }) => mbAll, mb)],
  ["Idle CPU, without Claude", "rest", middle(({ cpuApp }) => cpuApp, cent)],
  ["Idle CPU, all", "rest", middle(({ cpuAll }) => cpuAll, cent)],
  ["Memory while 5 stream, without Claude, p95", "under load", slow(({ uses }) => uses.mbApp, mb)],
  ["Memory while 5 stream, all, p95", "under load", slow(({ uses }) => uses.mbAll, mb)],
  ["CPU while 5 stream, without Claude", "under load", middle(({ uses }) => uses.cpuApp, cent)],
  ["Per extra chat, without Claude", "more chats", middle(perChat("mbApp"), mb)],
  ["Per extra chat, all", "more chats", middle(perChat("mbAll"), mb)],
  ["Follow-ups that arrived", "follow-ups", (runs) => `${Math.min(...runs.map(({ reached }) => reached))} of 3`],
  ["Message box locked", "follow-ups", (runs) => (runs.some(({ locks }) => locks > 0) ? `yes, up to ${ms(Math.max(...runs.map(({ longest }) => longest)))}` : "never")],
  ["Agent killed", "agent killed", (runs) => (runs.every(({ goesOn }) => goesOn) ? "goes on" : "stops")],
  ["Network cut for 30 s", "network cut", (runs) => (runs.every(({ isDone }) => isDone) ? "goes on" : "stops")],
];

export function table(results) {
  const lines = [`| Test | ${APPS.map(([, name]) => name).join(" | ")} |`, `|---|${"---|".repeat(APPS.length)}`];
  for (const [title, test, tell] of ROWS) {
    const cells = APPS.map(([app]) => {
      const runs = results.filter((one) => one.app === app && one.test === test);
      const good = runs.filter(({ failed }) => failed === undefined);
      if (app === "cli" && title.includes("without Claude")) return "–";
      if (good.length === 0) return runs.length > 0 ? "failed" : "not measured";
      return tell(good) + (good.length < runs.length ? ` (${runs.length - good.length} of ${runs.length} failed)` : "");
    });
    lines.push(`| ${title} | ${cells.join(" | ")} |`);
  }
  const loads = results.filter(({ load }) => load !== undefined).map(({ load }) => load);
  lines.push("", `The PC's processor was ${Math.round(median(loads))} % busy at the median before a test, ${share(loads, 0.95)} % at the 95th percentile.`);
  return lines.join("\n");
}
