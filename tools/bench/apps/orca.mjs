import { existsSync, lstatSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { until } from "../lib.mjs";

// The chats behind the one in front stay in the page for a while, hidden.
const front = '[data-structured-agent-session-overlay-tab-id]:not([aria-hidden="true"]) [data-native-chat-root]';
const box = `${front} [data-native-chat-prompt-editor]`;
const tab = '[data-testid="sortable-tab"]';

/**
 * Orca asks Windows for the user's home, whatever the environment says, and makes its first workspace in there. A
 * folder it finds reserved, as a start that broke off leaves one, it takes instead.
 */
function reserveHome(home) {
  const kept = join(home.env.APPDATA, "orca", "profiles", "local-default", "profile-state.db.initial-home");
  if (existsSync(dirname(kept))) return;
  const projects = join(home.env.USERPROFILE, "orca", "projects");
  mkdirSync(join(projects, "Home"), { recursive: true });
  mkdirSync(dirname(kept), { recursive: true });
  const known = [join(projects, "Home"), dirname(projects), projects].map((path) => {
    const { dev, ino } = lstatSync(path, { bigint: true });
    return { path, id: `${dev}:${ino}` };
  });
  writeFileSync(kept, JSON.stringify(known));
}

export default {
  name: "Orca",
  version: "1.4.325",
  exe: "apps/orca/Orca.exe",
  env(home) {
    reserveHome(home);
    return {};
  },
  isPage: ({ url }) => /\/renderer\/index\.html/.test(url),

  async prepare(page, home) {
    // A click while its card is still coming in is lost.
    const press = (text, done) =>
      until(`what follows "${text}"`, 30_000, async () => {
        const spot = await page.sees("button", text);
        if (spot) await page.clickAt(spot.x, spot.y);
        return until("it", 2_000, done);
      });
    const step = () => page.run(() => document.querySelector('[role="dialog"] h1, h1')?.innerText ?? "");
    let at = await until("the welcome", 30_000, step);
    for (let picked = 0; at; ) {
      if (at.startsWith("How do you want to work")) await page.click('[role="radio"]', "Chat UI").then(() => picked++);
      if (at.startsWith("Pick your default agent")) await page.click("button", "Claude").then(() => picked++);
      const last = at;
      await press("Continue", async () => (at = await step()) !== last);
      if (!at && picked < 2) throw new Error("the welcome did not ask for the chat view and the agent");
    }
    await until("the tour", 15_000, () => page.sees("button", "Skip tour"));
    await press("Skip tour", async () => !(await page.sees("button", "Skip tour")));

    const add = await until("the list of projects", 15_000, () => page.sees('button[aria-label="Add project"]', ""));
    const data = { items: [], files: [home.project], dragOperationsMask: 1 };
    for (const type of ["dragEnter", "dragOver", "drop"]) await page.send("Input.dispatchDragEvent", { type, x: add.x - 100, y: add.y + 60, data });
    await until("the project's first chat", 30_000, async () => !(await page.sees('[role="dialog"]', "")) && (await page.sees("button", home.project)) && (await page.sees(box, "")));
  },

  box,
  says: `${front} [data-native-chat-message-author="agent"]`,
  busy: `${front}[data-native-chat-working="true"]`,

  async newChat(page) {
    await page.click('button[aria-label="New tab"]', "");
    await page.click('[role="menuitem"][data-agent-launch-row]', "Claude");
  },

  async send(page, text) {
    await page.click(box, "");
    await page.type(text);
    // For some seconds after a start Orca still looks for Claude Code, and leaves in the box what is sent.
    const isLeft = () => page.run((box, text) => document.querySelector(box)?.textContent.includes(text), box, text);
    await until("the message to be sent", 30_000, async () => {
      await page.enter();
      return until("it", 1_500, async () => !(await isLeft()));
    });
  },

  async openChat(page, n) {
    const spot = await page.run((tab, n) => {
      const one = document.querySelectorAll(tab)[n];
      one.scrollIntoView({ block: "nearest", inline: "nearest" });
      const { x, y, width, height } = one.getBoundingClientRect();
      return { x: x + width / 3, y: y + height / 2 };
    }, tab, n);
    await page.clickAt(spot.x, spot.y);
  },

  startsIn: box,
};
