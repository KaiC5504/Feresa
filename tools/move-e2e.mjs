// End-to-end check of moving a session to another device, with the fake claude, in scratch folders.
//
//   node tools/move-e2e.mjs [--no-build]
//
// Builds the debug core, helper and fake claude, then starts two cores on this PC, a "pc" and a
// "laptop", each with its own programs, helper, data, backups, project and conversations. The link
// runs on 127.0.0.1 only (FERESA_LINK_LOOPBACK=1), so no firewall prompt comes up. Then:
//   1. before the first pairing a core has no UDP socket;
//   2. the two pair by address, with the same six digits on both;
//   3. paired and idle for 20 s, each core stays under IDLE_CPU_LIMIT of the PC and reaches
//      nothing outside 127.0.0.1;
//   4. a worktree session with a chat, a commit, staged and unstaged files and an ignored .env
//      moves, and arrives with an identical `git status`;
//   5. the pc quits, and nothing of it is left;
//   6. the laptop answers the next message in the same chat, and the fake has the whole
//      conversation there.
// It only ever stops processes it started, by pid.

import { execFileSync, spawn, spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  childrenOf,
  cleanUp,
  CORE,
  Core,
  coreFile,
  HELPER,
  helperFile,
  ps,
  repo,
  running,
  scratchLayout,
  sleep,
  until,
} from "./e2e-lib.mjs";

/** Percent of the whole PC, as Task Manager counts it. */
const IDLE_CPU_LIMIT = 0.2;
const IDLE_MS = 20_000;
const QUIT_LIMIT_MS = 6_000;
const FAKE = "feresa-fake-claude.exe";
const BUILT = join(repo, "target", "debug");

const log = (line) => console.log(`[move-e2e] ${line}`);
const fail = (why) => {
  throw new Error(why);
};
const git = (folder, ...args) =>
  execFileSync("git", ["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "core.autocrlf=false", ...args], {
    cwd: folder,
    encoding: "utf8",
  });

function build() {
  const programs = ["-p", "feresa-core", "-p", "feresa-helper", "-p", "feresa-agents"];
  const bins = ["--bin", "feresa-core", "--bin", "feresa-helper", "--bin", "feresa-fake-claude"];
  if (spawnSync("cargo", ["build", ...programs, ...bins], { cwd: repo, stdio: "inherit" }).status !== 0) {
    fail("the programs did not build");
  }
}

async function startDevice(name) {
  const layout = scratchLayout(`feresa-move-e2e-${name}-`);
  const conversations = join(layout.scratch, "conversations");
  const device = { name, layout, conversations, project: join(layout.scratch, "app") };
  devices.push(device);
  for (const folder of [layout.install, layout.dataDir, conversations]) mkdirSync(folder, { recursive: true });
  for (const program of [CORE, HELPER, FAKE]) copyFileSync(join(BUILT, program), join(layout.install, program));
  const core = spawn(join(layout.install, CORE), ["--data-dir", layout.dataDir], {
    env: {
      ...process.env,
      FERESA_DATA_DIR: layout.dataDir,
      FERESA_BACKUP_DIR: layout.backupDir,
      FERESA_NO_FOCUS: "1",
      FERESA_LINK_LOOPBACK: "1",
      FERESA_CLAUDE_EXE: join(layout.install, FAKE),
      FAKE_CLAUDE_PROJECTS_DIR: conversations,
    },
    stdio: "ignore",
    windowsHide: true,
  });
  layout.started.add(core.pid);
  device.core = await until(`${name}'s core to answer`, 30_000, () => Core.open(layout));
  device.pid = coreFile(layout).pid;
  await device.core.request("device.rename", { name });
  return device;
}

const ask = (device, method, params = {}) => device.core.request(method, params);

/** The addresses a process has sockets on or to. */
function sockets(pid) {
  const told = ps(
    `Get-NetUDPEndpoint -OwningProcess ${pid} -ErrorAction Ignore | ForEach-Object { "udp $($_.LocalAddress)" };` +
      `Get-NetTCPConnection -OwningProcess ${pid} -ErrorAction Ignore | ForEach-Object { "tcp $($_.LocalAddress)"; if ($_.State -ne 'Listen') { "tcp $($_.RemoteAddress)" } }; exit 0`,
  );
  return told.split(/\r?\n/).filter(Boolean);
}

/** The CPU time each process has used, in ms. */
function cpuTimes(pids) {
  const told = ps(
    `foreach ($id in ${pids.join(",")}) { (Get-Process -Id $id).TotalProcessorTime.TotalMilliseconds.ToString([cultureinfo]::InvariantCulture) }`,
  );
  return told.split(/\r?\n/).map(Number);
}

function checkUnpaired(device) {
  const udp = sockets(device.pid).filter((it) => it.startsWith("udp"));
  if (udp.length > 0) fail(`${device.name} never paired but has UDP sockets: ${udp.join(", ")}`);
}

async function pair(pc, laptop) {
  for (const device of [pc, laptop]) await ask(device, "device.pair_start");
  const { addresses } = await ask(laptop, "device.list");
  if (addresses.some((it) => !it.startsWith("127.0.0.1:"))) fail(`the laptop is on ${addresses.join(", ")}`);
  await ask(pc, "device.pair_address", { address: addresses[0] });
  const digits = [];
  for (const device of [pc, laptop]) {
    const shown = async () => (await ask(device, "device.list")).pairing?.confirm?.digits;
    digits.push(await until(`${device.name}'s digits`, 10_000, shown, 100));
  }
  if (!/^\d{6}$/.test(digits[0]) || digits[0] !== digits[1]) fail(`the digits are ${digits.join(" and ")}`);
  for (const device of [pc, laptop]) await ask(device, "device.pair_confirm", { same: true });
  for (const device of [pc, laptop]) {
    const online = async () => (await ask(device, "device.list")).devices.find((it) => it.online);
    device.other = await until(`${device.name} to be connected`, 10_000, online, 100);
  }
  if (pc.other.name !== "laptop" || laptop.other.name !== "pc") fail("a device has the wrong name");
}

async function checkIdle(all) {
  const pids = all.map((it) => it.pid);
  const from = Date.now();
  const before = cpuTimes(pids);
  await sleep(IDLE_MS);
  const after = cpuTimes(pids);
  const cores = Number(process.env.NUMBER_OF_PROCESSORS);
  for (const [i, device] of all.entries()) {
    const used = after[i] - before[i];
    const share = (used / (Date.now() - from) / cores) * 100;
    if (share > IDLE_CPU_LIMIT) fail(`${device.name}, idle, used ${share.toFixed(3)} % CPU`);
    const outside = sockets(device.pid).filter((it) => !it.endsWith(" 127.0.0.1"));
    if (outside.length > 0) fail(`${device.name} reaches outside this PC: ${outside.join(", ")}`);
    log(`idle: ${device.name} used ${used.toFixed(0)} ms of CPU in ${IDLE_MS / 1000} s, ${share.toFixed(3)} % of the PC`);
  }
}

async function chatIsIdle(device, thread) {
  const all = await ask(device, "thread.list", { session_id: thread.session_id });
  return all.find((it) => it.id === thread.id)?.status === "idle";
}

/** Every text in the chat, the owner's and the agent's, in order. */
async function texts(device, thread) {
  const { items } = await ask(device, "thread.open", { thread_id: thread.id });
  return items
    .filter(({ body }) => body.type === "user_message" || body.type === "assistant_text")
    .map(({ body }) => body.text);
}

async function say(device, thread, text) {
  const answers = (await texts(device, thread)).length + 2;
  const params = { thread_id: thread.id, text, images: [], mentions: [], attachments: [] };
  await ask(device, "thread.send", params);
  await until(`${device.name} to answer "${text}"`, 20_000, async () => {
    const shown = await texts(device, thread);
    return shown.length >= answers && shown.at(-1) !== "" && (await chatIsIdle(device, thread));
  }, 100);
}

function makeProjects(pc, laptop) {
  mkdirSync(pc.project);
  git(pc.project, "init", "-q", "-b", "main");
  writeFileSync(join(pc.project, ".gitignore"), ".env\n");
  writeFileSync(join(pc.project, "login.txt"), "first\n");
  git(pc.project, "add", ".");
  git(pc.project, "commit", "-q", "-m", "first");
  git(laptop.layout.scratch, "clone", "-q", pc.project, laptop.project);
}

/** A session in a worktree with one answered message and work in every state git knows. */
async function startWork(pc) {
  const project = await ask(pc, "project.add", { path: pc.project });
  const session = await ask(pc, "session.create", { project_id: project.id, title: "Fix the login", worktree: true });
  const thread = await ask(pc, "thread.create", { session_id: session.id, agent: "claude" });
  await say(pc, thread, "hello");
  const folder = session.workdir;
  writeFileSync(join(folder, "done.txt"), "committed\n");
  git(folder, "add", ".");
  git(folder, "commit", "-q", "-m", "done");
  writeFileSync(join(folder, "staged.txt"), "staged\n");
  git(folder, "add", ".");
  writeFileSync(join(folder, "login.txt"), "changed\n");
  writeFileSync(join(folder, "new.txt"), "new\n");
  writeFileSync(join(folder, ".env"), "PORT=1\n");
  return { folder, session, thread };
}

async function move(pc, laptop, { folder, session, thread }) {
  const [status, head] = [git(folder, "status", "--porcelain"), git(folder, "rev-parse", "HEAD")];
  const params = { session_id: session.id, device_id: pc.other.id };
  const { problem, running, missing_project } = await ask(pc, "session.move_check", params);
  if (problem || running.length > 0 || missing_project) fail(`the check says ${problem ?? JSON.stringify({ running, missing_project })}`);
  const from = Date.now();
  await ask(pc, "session.move", params);
  await until("the move", 30_000, async () => {
    const moves = await Promise.all([pc, laptop].map((it) => ask(it, "move.list")));
    const phases = moves.map((all) => all.find((it) => it.session_id === session.id)?.phase);
    const failed = phases.find((it) => it?.type === "failed");
    if (failed !== undefined) return failed;
    return phases.every((it) => it?.type === "done") && phases[0];
  }, 100).then((phase) => phase.type === "failed" && fail(`the move failed: ${phase.why}`));
  const took = Date.now() - from;

  const [left] = await ask(pc, "session.list");
  if (left.place?.type !== "moved" || left.place.device !== "laptop") fail(`the pc says ${JSON.stringify(left.place)}`);
  const refused = await ask(pc, "thread.send", { thread_id: thread.id, text: "here?", images: [], mentions: [], attachments: [] })
    .then(() => undefined)
    .catch((error) => error.message);
  if (refused === undefined) fail("the pc still takes a message");

  const [arrived] = await ask(laptop, "session.list");
  if (arrived?.id !== session.id || arrived.place !== undefined) fail(`the laptop has ${JSON.stringify(arrived)}`);
  if (arrived.workdir.toLowerCase().startsWith(pc.layout.scratch.toLowerCase())) fail(`it runs in ${arrived.workdir}`);
  if (git(arrived.workdir, "status", "--porcelain") !== status) fail("git status is not the same there");
  if (git(arrived.workdir, "rev-parse", "HEAD") !== head) fail("the last commit is not the same there");
  if (readFileSync(join(arrived.workdir, ".env"), "utf8") !== "PORT=1\n") fail(".env did not arrive");
  if (readFileSync(join(arrived.workdir, "login.txt"), "utf8") !== "changed\n") fail("login.txt did not arrive");
  log(`move: done in ${took} ms`);
}

async function quit(device) {
  const helper = helperFile(device.layout).pid;
  const pids = [device.pid, helper, ...childrenOf(helper).map((it) => it.pid)];
  const from = Date.now();
  await ask(device, "core.shutdown");
  const alive = (pid) => {
    try {
      return process.kill(pid, 0);
    } catch {
      return false;
    }
  };
  await until(`${device.name} to be gone`, QUIT_LIMIT_MS, async () => !pids.some(alive), 20);
  log(`quit: ${pids.length} programs gone after ${Date.now() - from} ms`);
  if (pids.some(running)) fail("a program of the pc still runs");
}

async function answersThere(laptop, { thread }) {
  await say(laptop, thread, "and now here");
  const shown = await texts(laptop, thread);
  if (shown[0] !== "hello" || !shown.includes("and now here")) fail(`the chat reads ${JSON.stringify(shown)}`);
  const { agent_session_id } = (await ask(laptop, "thread.list", { session_id: thread.session_id })).find((it) => it.id === thread.id);
  const kept = readdirSync(laptop.conversations, { recursive: true }).filter((it) => it.endsWith(`${agent_session_id}.jsonl`));
  if (kept.length !== 1) fail(`the laptop keeps the conversation ${kept.length} times`);
  const conversation = readFileSync(join(laptop.conversations, kept[0]), "utf8");
  if (!conversation.includes("hello") || !conversation.includes("and now here")) fail("the conversation did not go on");
  log("the laptop answers, in the same conversation");
}

const devices = [];
let failed = false;
if (!process.argv.includes("--no-build")) build();
const from = Date.now();
try {
  const [pc, laptop] = await Promise.all([startDevice("pc"), startDevice("laptop")]);
  for (const device of [pc, laptop]) checkUnpaired(device);
  makeProjects(pc, laptop);
  await ask(laptop, "project.add", { path: laptop.project });
  await pair(pc, laptop);
  await checkIdle([pc, laptop]);
  const work = await startWork(pc);
  await move(pc, laptop, work);
  await quit(pc);
  await answersThere(laptop, work);
  await quit(laptop);
  log(`passed in ${((Date.now() - from) / 1000).toFixed(1)} s`);
} catch (error) {
  failed = true;
  console.error(`[move-e2e] FAILED: ${error.message}`);
} finally {
  for (const { core, layout } of devices) {
    core?.close();
    await cleanUp(layout);
  }
}
process.exit(failed ? 1 : 0);
