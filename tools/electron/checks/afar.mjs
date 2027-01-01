// The sessions of a paired device, a second core on this PC, worked with from this window: its chats, its terminal,
// what a new one there starts from, and what is left of it while it is off.

import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { Core, pair, patient, until } from "../../e2e-lib.mjs";
import { fail, packed, release, target, withApp } from "../app.mjs";
import { quit, startWithMain } from "../main.mjs";

const git = (folder, ...args) =>
  execFileSync("git", ["-c", "user.name=Trial", "-c", "user.email=trial@example.com", "-c", "core.autocrlf=false", ...args], { cwd: folder, encoding: "utf8" }).trim();

/** The laptop's core, in a folder of its own inside the window's, which stops and clears it with the rest. */
async function startLaptop(root) {
  const dataDir = join(root, "data");
  mkdirSync(dataDir, { recursive: true });
  spawn(join(packed, "feresa-core.exe"), ["--data-dir", dataDir], {
    env: {
      ...process.env,
      FERESA_DATA_DIR: dataDir,
      FERESA_BACKUP_DIR: join(root, "backups"),
      FERESA_NO_FOCUS: "1",
      FERESA_LINK_LOOPBACK: "1",
      FERESA_PHONE_NET: "off",
      FERESA_CLAUDE_EXE: join(release, "feresa-fake-claude.exe"),
      FAKE_CLAUDE_INTERVAL_MS: "20",
      FAKE_CLAUDE_PROJECTS_DIR: join(root, "conversations"),
    },
    stdio: "ignore",
    windowsHide: true,
  });
  const core = await until("the laptop's core", 30_000, () => Core.open({ dataDir }));
  await core.request("device.rename", { name: "Laptop" });
  return { name: "Laptop", core };
}

export default async function check(says) {
  await withApp(async (app) => {
    const root = join(app.root, "laptop");
    const project = join(root, "Atlas");
    const origin = join(app.root, "origin.git");
    mkdirSync(root);
    writeFileSync(join(app.project, ".gitignore"), ".env\n");
    git(app.project, "add", ".");
    git(app.project, "commit", "-qm", "Ignore");
    git(app.root, "clone", "-q", "--bare", app.project, origin);
    git(app.project, "remote", "add", "origin", origin);
    git(app.project, "fetch", "-q");
    git(app.project, "branch", "-q", "-u", "origin/main");
    git(root, "clone", "-q", origin, project);

    const main = await startWithMain(app);
    await app.addProject();
    const pc = { name: "PC", core: await Core.open(app.layout) };
    await pc.core.request("device.rename", { name: "PC" });
    let laptop = await startLaptop(root);
    const added = await laptop.core.request("project.add", { path: project });
    await pair(pc, laptop);

    const page = app.page;
    const picture = (name) => app.page.screenshot({ path: join(target, `afar-${name}.png`) });
    const there = () => laptop.core.request("session.list", {});
    const chat = () => app.page.locator(".chat-row");
    const row = (title) => app.page.getByRole("option", { name: title }).first();
    const underLaptop = (title) => app.page.getByRole("listbox", { name: /^Laptop\b/ }).getByRole("option", { name: title });
    const session = await laptop.core.request("session.create", { project_id: added.id, title: "Fix the login" });
    await laptop.core.request("thread.create", { session_id: session.id, agent: "claude" });
    await row("Fix the login").click();
    if ((await underLaptop("Fix the login").count()) !== 1) fail("the laptop's session is not under the laptop's name");
    await app.say("count to 20 slowly");
    await page.getByRole("button", { name: "Allow once" }).click();
    await page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden" });
    if (!(await chat().allInnerTexts()).join("\n").match(/19\s+20/)) fail("the count is not in the chat");
    if ((await pc.core.request("session.list", {})).length > 0) fail("this device made a session of its own");
    await picture("chat");
    says("a session of the laptop is in the sidebar, streams its answer and takes an answer to its question");

    await app.newTab("Terminal");
    const keys = page.locator(".xterm-helper-textarea").last();
    await keys.waitFor({ state: "attached" });
    await until("the terminal's command", 20_000, async () => {
      if (existsSync(join(project, "from-afar.txt"))) return true;
      await keys.focus();
      await page.keyboard.type("echo hi > from-afar.txt");
      await page.keyboard.press("Enter");
      return false;
    }, 1_500);
    // The changes are read again when the window gets the focus, which one off the screen never does.
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await page.getByText("+1", { exact: true }).click();
    await page.getByText("from-afar.txt").first().waitFor();
    await picture("terminal");
    says("a terminal runs in the laptop's folder, and its changes show");

    /** Starts a session on the laptop as the page's pickers have it, and gives it once it answered there. */
    const start = async (from, text, projectName = "Atlas", before = async () => {}) => {
      const known = new Set((await there()).map(({ id }) => id));
      await page.getByRole("button", { name: `New session in ${projectName}` }).click();
      const device = page.getByRole("button", { name: /^Device:/ });
      await device.click();
      await page.getByRole("menuitemradio", { name: "Laptop" }).click();
      const worktree = page.getByRole("button", { name: "Worktree", exact: true });
      if ((await worktree.getAttribute("aria-pressed")) === "false") await worktree.click();
      await before();
      if (from !== undefined) {
        await page.getByRole("button", { name: /^Starts from:/ }).click();
        await page.waitForTimeout(300);
        await picture(`from-${known.size}`);
        await page.getByRole("menuitemradio", { name: from }).click();
      }
      await app.say(text);
      const made = await until(`the session "${text}" on the laptop`, 40_000, async () => (await there()).find(({ id }) => !known.has(id)));
      await until(`the answer to "${text}"`, 20_000, async () => (await chat().allInnerTexts()).join("\n").includes("ok"));
      return made;
    };

    writeFileSync(join(app.project, "mine.txt"), "committed\n");
    git(app.project, "add", ".");
    git(app.project, "commit", "-qm", "Mine");
    writeFileSync(join(app.project, "readme.md"), "# Changed here\n");
    writeFileSync(join(app.project, ".env"), "PORT=1\n");
    writeFileSync(join(project, "theirs.txt"), "committed\n");
    git(project, "add", "theirs.txt");
    git(project, "commit", "-qm", "Theirs");

    const mine = await start("This PC: 1 commit, 1 changed file", "hello from mine");
    const read = (file) => readFileSync(join(mine.workdir, file), "utf8");
    if (git(mine.workdir, "rev-parse", "HEAD") !== git(app.project, "rev-parse", "HEAD")) fail("the commit did not come along");
    if (read("readme.md") !== "# Changed here\n" || read(".env") !== "PORT=1\n") fail("the uncommitted work did not come along");
    if (existsSync(join(mine.workdir, "theirs.txt"))) fail("the copies were merged");
    if (git(app.project, "status", "--porcelain") !== "M readme.md") fail(`this device's copy changed: ${git(app.project, "status", "--porcelain")}`);
    says("a session starts there from this device's copy, with its commit, change and .env");

    const theirs = await start("Laptop: 1 commit", "hello from theirs");
    if (git(theirs.workdir, "log", "-1", "--format=%s") !== "Theirs") fail("it did not start from the laptop's commit");
    const newest = await start("GitHub’s newest", "hello from github");
    if (git(newest.workdir, "rev-parse", "HEAD") !== git(app.project, "rev-parse", "origin/main")) fail("it did not start from the newest");
    says("and from the laptop's own commit, and from the newest");

    const notes = join(app.root, "Notes");
    mkdirSync(notes);
    git(notes, "init", "-q", "-b", "main");
    writeFileSync(join(notes, "list.txt"), "tent\n");
    git(notes, "add", ".");
    git(notes, "commit", "-qm", "List");
    await pc.core.request("project.add", { path: notes });
    const sentTo = join(root, "Sent", "Notes");
    const sent = await start(undefined, "hello from notes", "Notes", async () => {
      const card = page.locator(".start-send");
      await card.getByRole("textbox").fill(sentTo);
      await picture("send");
      await card.getByRole("button", { name: "Send it along" }).click();
    });
    if (readFileSync(join(sentTo, "list.txt"), "utf8").trim() !== "tent") fail("the project is not on the laptop");
    if (!existsSync(join(sent.workdir, "list.txt"))) fail(`the session works in ${sent.workdir}`);
    await until("nothing of them to be left here", 20_000, async () => (await pc.core.request("session.list", {})).length === 0);
    says("a project the laptop does not have goes along, and no trace of these sessions stays here");

    const left = (await there()).length - 1;
    await laptop.core.request("session.update", { session_id: newest.id, title: "Comes here" });
    await row("Comes here").click({ button: "right" });
    await page.getByRole("menuitem", { name: "Move here…" }).click();
    await page.getByRole("dialog").getByRole("button", { name: /^Move/ }).click();
    const here = await until("the session to come here", 40_000, async () =>
      (await pc.core.request("session.list", {})).find(({ id, place }) => id === newest.id && place === undefined),
    );
    if (git(here.workdir, "rev-parse", "HEAD") !== git(app.project, "rev-parse", "origin/main")) fail("it came with other work");
    await until("its row under this device's project", 10_000, async () => (await row("Comes here").count()) === 1 && (await underLaptop("Comes here").count()) === 0);
    says("a session of the laptop moves here");

    await laptop.core.request("core.shutdown", {}).catch(() => {});
    await page.getByText("Laptop is off").first().waitFor({ timeout: patient(40_000) });
    await row("Fix the login").click();
    await page.getByRole("tab", { name: "Fix the login" }).click();
    await chat().first().waitFor();
    await picture("off");
    const off = () => app.page.getByRole("option").filter({ hasText: "Laptop is off" }).count();
    const before = await off();
    if (before !== left) fail(`${before} of the laptop's ${left} sessions are greyed`);
    pc.core.close();
    await quit(app, main);
    app.flags = [];
    await app.start();
    await until("all of them after a restart", 10_000, async () => (await off()) === before);
    await picture("off-restart");
    says("while it is off its sessions stay, greyed, also in a window started since");

    laptop = await startLaptop(root);
    await app.page.getByText("Laptop is off").first().waitFor({ state: "detached", timeout: patient(60_000) });
    await row("Fix the login").click();
    await app.page.getByRole("tab", { name: "Fix the login" }).click();
    await app.say("hello again");
    await until("its answer", 20_000, async () => (await chat().allInnerTexts()).join("\n").match(/hello again[\s\S]*ok/));
    says("and once it is back it answers again");
    laptop.core.close();
  });
}
