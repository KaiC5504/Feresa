// Feresa beside Claude Code alone, Orca, T3 Code and emdash on this PC (docs/benchmark.md).
//
//   node tools/bench.mjs prepare [app...]        a home for each app, with one chat in it
//   node tools/bench.mjs long [app...]           a chat of 2,000 messages in each home
//   node tools/bench.mjs start [rounds] [app...]  the starts, the apps in turn
//   node tools/bench.mjs chat [app...]           everything in a running app
//   node tools/bench.mjs open [app...]           the long chat, opened
//   node tools/bench.mjs table                   what was measured so far
//
// Claude Code talks to a server here that answers in the model's place, and everything runs in homes of its own on a
// desktop nobody sees, so no run costs tokens, touches the owner's data or takes the front.

import { appendFileSync, cpSync, existsSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { Host } from "./bench/host.mjs";
import { now, place, sleep, until } from "./bench/lib.mjs";
import { Replay } from "./bench/replay.mjs";
import { Bench, quiet } from "./bench/run.mjs";
import { cliChat, cliStart } from "./bench/cli-tests.mjs";

const NAMES = ["feresa", "orca", "t3code", "emdash"];
const results = join(place, "results.jsonl");
const homeOf = (name) => join(place, "homes", name);
const note = (app, test, value) => {
  appendFileSync(results, `${JSON.stringify({ app, test, when: new Date().toISOString(), ...value })}\n`);
  console.log(app, test, JSON.stringify(value).slice(0, 300));
};

/** Runs `work` for each app named, each on a host of its own. A failed app holds no other one up. */
async function each(names, work, isTogether = false) {
  // Claude Code's settings hold the server's address, so it stays the same for a home from run to run.
  const one = async (name) => {
    const replay = await Replay.open();
    const host = await Host.open();
    try {
      const app = name === "cli" ? { name: "Claude Code alone" } : (await import(`./bench/apps/${name}.mjs`)).default;
      await work(new Bench(app, host, replay, homeOf(name)), name);
    } catch (error) {
      console.error(`${name} FAILED: ${error.stack}`);
      note(name, "failed", { why: error.message });
      process.exitCode = 1;
    } finally {
      await host.close();
      await replay.cut();
    }
  };
  if (isTogether) await Promise.all(names.map(one));
  else for (const name of names) await one(name);
}

const works = {
  prepare: (names) =>
    each(names, async (bench, name) => {
      if (existsSync(homeOf(name))) rmSync(homeOf(name), { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
      mkdirSync(homeOf(name), { recursive: true });
      await bench.start();
      await bench.app.prepare(bench.page, bench.home);
      await bench.ask("mark A0", "A0");
      await sleep(3_000);
      await bench.stop();
      console.log(name, "is ready");
    }),

  long: (names) =>
    each(
      names,
      async (bench, name) => {
        cpSync(homeOf(name), `${homeOf(name)}-long`, { recursive: true });
        bench.root = `${homeOf(name)}-long`;
        await bench.start();
        await until("the message box", 60_000, () => bench.page.sees(bench.app.box));
        const began = now();
        await bench.longChat();
        await sleep(3_000);
        await bench.stop();
        note(name, "long made", { seconds: Math.round((now() - began) / 1000) });
      },
      true,
    ),

  async start([count = "8", ...names]) {
    for (let run = 0; run < Number(count); run++) {
      const turn = [...names.slice(run % names.length), ...names.slice(0, run % names.length)];
      await each(turn, async (bench, name) => {
        const load = await quiet(bench.host);
        if (name === "cli") return note(name, "start", { load, ...(await cliStart(bench)) });
        const cold = await bench.startTime(2 * run);
        await sleep(4_000);
        await bench.closeWindow();
        const again = await bench.startTime(2 * run + 1);
        await bench.stop();
        note(name, "start", { load, cold, again });
      });
    }
  },

  chat: (names) =>
    each(names, async (bench, name) => {
      if (name === "cli") return cliChat(bench, (test, value) => note(name, test, value));
      const { app, host, replay } = bench;
      const say = (test, value) => note(name, test, value);
      const go = async (test, work) => {
        const load = await quiet(host);
        try {
          say(test, { load, ...(await work()) });
        } catch (error) {
          say(test, { load, failed: error.message });
          await bench.page.picture(join(place, `failed-${name}-${test.replaceAll(" ", "-")}.png`)).catch(() => {});
        }
      };
      const times = async (count, work) => {
        const all = [];
        for (let i = 0; i < count; i++) all.push(await work(i));
        return all;
      };
      await bench.start();
      await until("the message box", 60_000, () => bench.page.sees(app.box));
      await bench.chat("B0");
      await sleep(20_000);
      await go("rest", () => bench.uses(40_000));
      await go("typing", async () => ({ all: await bench.typing(40) }));
      await go("first word", async () => ({ all: await times(10, (i) => bench.firstWord(`W${i}`)) }));
      await go("new session", async () => ({ all: await times(10, () => bench.newSession()) }));
      await go("first message", async () => ({
        all: await times(5, async (i) => {
          await bench.fresh();
          await sleep(1_500);
          return bench.firstWord(`N${i}`);
        }),
      }));
      const beside = await bench.uses(20_000);
      say("rest with chats", { chats: 7, ...beside });
      await go("under load", async () => {
        for (let i = 0; i < 5; i++) {
          await bench.fresh();
          await app.send(bench.page, `stream ${60 - 4 * i}`);
          await until("the answer", 20_000, () => bench.page.sees(app.busy));
          await sleep(1_500);
        }
        const from = now();
        const using = bench.uses(18_000);
        const all = await bench.typing(60);
        const streaming = replay.requests.filter(({ said, ended }) => said.startsWith("stream") && !(ended < now())).length;
        return { all, streaming, seconds: (now() - from) / 1000, uses: await using };
      });
      await sleep(60_000);
      await go("more chats", async () => {
        const before = await bench.uses(15_000);
        await times(15, (i) => bench.chat(`M${i}`));
        await sleep(30_000);
        return { chats: 15, before, after: await bench.uses(15_000) };
      });
      await bench.stop();
    }),

  trouble: (names) =>
    each(names, async (bench, name) => {
      const { trouble } = await import("./bench/trouble.mjs");
      await trouble(bench, name, (test, value) => note(name, test, value));
    }),

  open: (names) =>
    each(names, async (bench, name) => {
      bench.root = `${homeOf(name)}-long`;
      const { app } = bench;
      const last = "L1000";
      const [first, again] = [[], []];
      const load = await quiet(bench.host);
      for (let run = 0; run < 5; run++) {
        await bench.start();
        await until("the message box", 60_000, () => bench.page.sees(app.box));
        await app.openChat(bench.page, 0);
        await bench.see(app.says, "A0", "says");
        await sleep(3_000);
        for (let i = 0; i < 4; i++) {
          const seen = bench.see(app.says, last, "says", 60_000);
          const at = now();
          await app.openChat(bench.page, 1);
          (i === 0 ? first : again).push((await seen) - at);
          await sleep(700);
          await app.openChat(bench.page, 0);
          await bench.see(app.says, "A0", "says");
          await sleep(700);
        }
        await bench.stop();
      }
      note(name, "long chat", { load, first, again });
    }),

  async table() {
    const { table } = await import("./bench/table.mjs");
    console.log(table(readFileSync(results, "utf8").trim().split("\n").map((line) => JSON.parse(line))));
  },
};

const [what, ...given] = process.argv.slice(2);
if (!works[what]) throw new Error(`say one of ${Object.keys(works).join(", ")}`);
const numbers = given.filter((one) => /^\d+$/.test(one));
const names = given.filter((one) => !/^\d+$/.test(one));
await works[what](what === "start" ? [numbers[0], ...(names.length ? names : ["cli", ...NAMES])] : names.length ? names : what === "chat" || what === "trouble" ? ["cli", ...NAMES] : NAMES);
process.exit();
