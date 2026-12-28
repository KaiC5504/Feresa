// What goes wrong while Claude works: its program is killed, the network is gone, and the owner writes meanwhile.

import { home, now, sleep, until } from "./lib.mjs";
import { Terminal } from "./cli.mjs";
import { under } from "./run.mjs";

const WATCH_MS = 60_000;

/** How each app is asked for what these tests need; Claude Code alone has a terminal in place of a page. */
function hands(bench) {
  const { app, page } = bench;
  return {
    fresh: () => bench.fresh(),
    send: (text) => app.send(page, text),
    sees: async (text) => Boolean(await page.sees(app.says, text)),
    type: (text) => page.type(text),
    typed: (text) => page.run((selector, probe) => { const box = document.querySelector(selector); return (box?.value ?? box?.textContent ?? "").includes(probe); }, app.box, text),
    wipe: () => bench.clear(),
    agents: async () => {
      const { all } = await bench.host.sample();
      return [...under(all, app.agents ?? /^claude\.exe$/i)];
    },
  };
}

async function terminal(bench) {
  bench.home = home(bench.root, bench.replay.address);
  let it;
  const line = () => it.text().split("\n").findLast((one) => one.startsWith("❯")) ?? "";
  return {
    fresh: async () => {
      it?.pty.kill();
      it = await Terminal.open(bench.host, bench.home);
      await sleep(5_000);
    },
    send: (text) => it.say(text),
    sees: async (text) => it.text().split("\n").some((one) => one.includes(text) && !one.includes(`mark ${text}`)),
    type: async (text) => it.pty.write(text),
    typed: async (text) => line().includes(text),
    wipe: async () => it.pty.write("\x15"),
    agents: async () => [it.pty.pid],
  };
}

export async function trouble(bench, name, say) {
  const { replay, host } = bench;
  let hand;
  if (name === "cli") hand = await terminal(bench);
  else {
    await bench.start();
    await until("the message box", 60_000, () => bench.page.sees(bench.app.box));
    hand = hands(bench);
  }
  const asked = () => replay.requests.filter(({ isChat }) => isChat).length;
  const stream = async (seconds) => {
    await hand.fresh();
    const before = asked();
    await hand.send(`stream ${seconds}`);
    await until("the request", 20_000, () => asked() > before);
    await sleep(5_000);
  };

  await stream(25);
  const sent = [];
  let [longest, locks] = [0, 0];
  for (let i = 1; i <= 3; i++) {
    const probe = `p${i}p`;
    const at = now();
    await hand.type(probe);
    const isSeen = await until("the key", 10_000, () => hand.typed(probe), 5).catch(() => false);
    longest = Math.max(longest, now() - at);
    if (!isSeen || now() - at > 2_000) locks++;
    await hand.wipe();
    await sleep(300);
    await hand.send(`mark F${i}`);
    sent.push(`mark F${i}`);
    await sleep(3_000);
  }
  await sleep(35_000);
  const got = new Set(replay.requests.filter(({ isChat }) => isChat).flatMap(({ marks }) => marks));
  say("follow-ups", { reached: sent.filter((one) => got.has(one)).length, of: sent.length, locks, longest });

  await stream(20);
  const pids = await hand.agents();
  const before = asked();
  const { killed } = await host.ask("kill", { pids });
  const from = now();
  const back = await until("the task to go on", WATCH_MS, () => asked() > before, 100).catch(() => false);
  say("agent killed", { programs: killed, goesOn: Boolean(back), after: back ? now() - from : null, isDone: back ? Boolean(await until("the end", 40_000, () => hand.sees("STREAMEND")).catch(() => false)) : false });
  if (name !== "cli") await bench.page.picture(`${bench.root}-killed.png`);

  await stream(20);
  const seen = replay.requests.length;
  await replay.cut();
  await sleep(30_000);
  await replay.restore();
  const restored = now();
  const isDone = Boolean(await until("the end", 120_000, () => hand.sees("STREAMEND"), 200).catch(() => false));
  say("network cut", { goesOn: replay.requests.slice(seen).some(({ said }) => said === "stream 20"), isDone, after: isDone ? now() - restored : null });
  if (name !== "cli") await bench.page.picture(`${bench.root}-cut.png`);
  await host.ask("end");
}
