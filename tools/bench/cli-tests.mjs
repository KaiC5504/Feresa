// The same tests on Claude Code alone.

import { Terminal } from "./cli.mjs";
import { home, now, sleep } from "./lib.mjs";
import { quiet } from "./run.mjs";

const need = (at, what) => {
  if (at === null) throw new Error(`Claude Code alone: ${what} not seen`);
  return at;
};
/** The prompt's own line, the last one that starts with its mark. */
const typed = (all) => all.split("\n").findLast((line) => line.startsWith("❯")) ?? "";

async function opened(bench, probe) {
  const it = await Terminal.open(bench.host, bench.home);
  it.pty.write(probe);
  const ready = need(await it.when((all) => typed(all).includes(probe), 30_000), "the prompt") - it.began;
  await sleep(1_500);
  it.pty.write("\x15");
  await sleep(300);
  return { it, ready };
}

export async function cliStart(bench) {
  bench.home = home(bench.root, bench.replay.address);
  const cold = await opened(bench, "zaz");
  await bench.host.ask("end");
  await sleep(1_000);
  const again = await opened(bench, "zbz");
  await bench.host.ask("end");
  return { cold: { ready: cold.ready }, again: { ready: again.ready } };
}

async function firstWord({ replay }, it, mark) {
  await sleep(600);
  const seen = it.when((all) => all.split("\n").some((line) => line.includes(mark) && !line.includes(`mark ${mark}`)), 60_000);
  const at = await it.say(`mark ${mark}`);
  const drawn = need(await seen, mark);
  const asked = replay.requests.findLast(({ said }) => said === `mark ${mark}`).at;
  await sleep(1_000);
  return { whole: drawn - at, before: asked - at, after: drawn - asked };
}

async function typing(it, count) {
  const all = [];
  for (let i = 1; i <= count; i++) {
    const next = sleep(250 * (0.8 + Math.random() * 0.4));
    const seen = it.when((text) => typed(text).includes("q".repeat(i)), 2_000);
    const at = now();
    it.pty.write("q");
    const drawn = await seen;
    all.push(drawn === null ? null : drawn - at);
    await next;
  }
  it.pty.write("\x15");
  await sleep(300);
  return all;
}

export async function cliChat(bench, say) {
  bench.home = home(bench.root, bench.replay.address);
  bench.app.agents = /^nothing$/;
  const { host, replay } = bench;
  const { it } = await opened(bench, "zcz");
  await firstWord(bench, it, "B0");
  await sleep(20_000);
  let load = await quiet(host);
  say("rest", { load, ...(await bench.uses(40_000)) });
  load = await quiet(host);
  say("typing", { load, all: await typing(it, 40) });
  const words = [];
  for (let i = 0; i < 10; i++) words.push(await firstWord(bench, it, `W${i}`));
  say("first word", { load, all: words });
  load = await quiet(host);
  const fresh = [];
  for (let i = 0; i < 10; i++) {
    await firstWord(bench, it, `C${i}`);
    const gone = it.when((all) => !all.includes(`C${i}`) && typed(all).trim() === "❯", 10_000);
    const at = await it.say("/clear");
    fresh.push(need(await gone, "a cleared chat") - at);
  }
  say("new session", { load, all: fresh });
  const others = [];
  for (let i = 0; i < 4; i++) others.push((await opened(bench, `z${i}z`)).it);
  const all = [it, ...others];
  for (const [i, one] of all.entries()) await one.say(`stream ${45 - 2 * i}`);
  await sleep(1_500);
  load = await quiet(host, 100);
  const using = bench.uses(18_000);
  const keys = await typing(it, 60);
  const streaming = replay.requests.filter(({ said, ended }) => said.startsWith("stream") && !(ended < now())).length;
  say("under load", { load, all: keys, streaming, uses: await using });
  await sleep(45_000);
  const before = await bench.uses(10_000);
  for (let i = 0; i < 5; i++) await firstWord(bench, (await opened(bench, `y${i}y`)).it, `M${i}`);
  await sleep(20_000);
  say("more chats", { chats: 5, before, after: await bench.uses(10_000) });
  await host.ask("end");
}
