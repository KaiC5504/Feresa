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
//      moves to the laptop, and arrives with the same commit, `git status` and files; the pc
//      refuses a message for it and runs no agent;
//   5. the laptop answers the next message in the same chat and conversation, and works on;
//   6. the session moves back into its old folder with that work, checked as in 4;
//   7. the laptop quits, nothing of it is left, and the pc carries on in the same conversation.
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
  runsFromInstall,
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
/** What the session changes, compared on both devices after a move. */
const FILES = ["login.txt", "staged.txt", "new.txt", ".env"];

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
  if (!before.every((it) => it > 0)) fail(`the CPU times read ${before.join(", ")} ms`);
  const cores = Number(process.env.NUMBER_OF_PROCESSORS);
  for (const [i, device] of all.entries()) {
    const used = after[i] - before[i];
    const share = (used / (Date.now() - from) / cores) * 100;
    if (share > IDLE_CPU_LIMIT) fail(`${device.name}, idle, used ${share.toFixed(3)} % CPU`);
    const open = sockets(device.pid);
    if (!open.includes("udp 127.0.0.1")) fail(`${device.name} is paired but has no UDP socket on 127.0.0.1`);
    const outside = open.filter((it) => !it.endsWith(" 127.0.0.1"));
    if (outside.length > 0) fail(`${device.name} reaches outside this PC: ${outside.join(", ")}`);
    log(`idle: ${device.name} used ${used.toFixed(0)} ms of CPU (${before[i].toFixed(0)} ms before) in ${IDLE_MS / 1000} s, ${share.toFixed(3)} % of the PC`);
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

/** That the session runs on `here` and can run nothing on `away`. */
async function onlyOn(here, away, { session, thread }) {
  const [left] = await ask(away, "session.list");
  if (left.place?.type !== "moved" || left.place.device !== here.name) fail(`${away.name} says ${JSON.stringify(left.place)}`);
  const message = { thread_id: thread.id, text: "here?", images: [], mentions: [], attachments: [] };
  const taken = await ask(away, "thread.send", message).then(
    () => true,
    () => false,
  );
  if (taken) fail(`${away.name} still takes a message`);
  const agents = runsFromInstall(away.layout, FAKE);
  if (agents.length > 0) fail(`${away.name} still runs ${agents.length} agents`);
  const [arrived] = await ask(here, "session.list");
  if (arrived?.id !== session.id || arrived.place !== undefined) fail(`${here.name} has ${JSON.stringify(arrived)}`);
  return arrived.workdir;
}

/** Moves the session and returns the folder it works in there. */
async function move(from, to, work) {
  const { folder, session } = work;
  const params = { session_id: session.id, device_id: from.other.id };
  const { problem, running, missing_project } = await ask(from, "session.move_check", params);
  if (problem || running.length > 0 || missing_project) fail(`the check says ${problem ?? JSON.stringify({ running, missing_project })}`);
  const began = Date.now();
  const { id } = await ask(from, "session.move", params);
  const ended = await until(`the move to ${to.name}`, 30_000, async () => {
    const moves = await Promise.all([from, to].map((it) => ask(it, "move.list")));
    const phases = moves.map((all) => all.find((it) => it.id === id)?.phase);
    const failed = phases.find((it) => it?.type === "failed");
    return failed ?? (phases.every((it) => it?.type === "done") && phases[0]);
  }, 100);
  if (ended.type === "failed") fail(`the move to ${to.name} failed: ${ended.why}`);
  const took = Date.now() - began;

  const there = await onlyOn(to, from, work);
  if (!there.toLowerCase().startsWith(to.layout.scratch.toLowerCase())) fail(`on ${to.name} it works in ${there}`);
  for (const asked of [["status", "--porcelain"], ["rev-parse", "HEAD"], ["branch", "--show-current"]]) {
    const [sent, arrived] = [folder, there].map((it) => git(it, ...asked));
    if (sent !== arrived) fail(`git ${asked[0]} says ${JSON.stringify(arrived)} on ${to.name}, not ${JSON.stringify(sent)}`);
  }
  for (const file of FILES) {
    if (!readFileSync(join(folder, file)).equals(readFileSync(join(there, file)))) fail(`${file} is not the same on ${to.name}`);
  }
  log(`move to ${to.name}: done in ${took} ms`);
  return there;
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
  log(`quit: ${pids.length} programs of ${device.name} gone after ${Date.now() - from} ms`);
}

/** That `device` answers `text`, in the one conversation that holds all of `earlier` too. */
async function carriesOn(device, { thread }, earlier, text) {
  await say(device, thread, text);
  const said = [...earlier, text];
  const shown = await texts(device, thread);
  if (JSON.stringify(shown.filter((it) => said.includes(it))) !== JSON.stringify(said)) fail(`the chat on ${device.name} reads ${JSON.stringify(shown)}`);
  const { agent_session_id } = (await ask(device, "thread.list", { session_id: thread.session_id })).find((it) => it.id === thread.id);
  const kept = readdirSync(device.conversations, { recursive: true }).filter((it) => it.endsWith(`${agent_session_id}.jsonl`));
  if (kept.length !== 1) fail(`${device.name} keeps the conversation ${kept.length} times`);
  const conversation = readFileSync(join(device.conversations, kept[0]), "utf8");
  if (!said.every((it) => conversation.includes(it))) fail(`the conversation on ${device.name} did not go on`);
  log(`${device.name} answers "${text}", in the same conversation`);
}

/** What the session does on the laptop: a commit, and more changes in a file that was not committed. */
function workThere(folder) {
  git(folder, "commit", "-q", "-m", "done there");
  writeFileSync(join(folder, "login.txt"), "changed there\n");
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
  const there = await move(pc, laptop, work);
  await carriesOn(laptop, work, ["hello"], "now on the laptop");
  await onlyOn(laptop, pc, work);
  workThere(there);
  const back = await move(laptop, pc, { ...work, folder: there });
  if (back !== work.folder) fail(`it came back to ${back}, not ${work.folder}`);
  await quit(laptop);
  await carriesOn(pc, work, ["hello", "now on the laptop"], "back on the pc");
  await quit(pc);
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
