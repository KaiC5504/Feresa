// emdash as a fresh install runs it: Claude Code's own terminal, drawn by xterm as one DOM row a line.

import { until } from "../lib.mjs";

// A terminal whose tab is not in front lives on in [data-terminal-host], off the screen; and while the dialog of a new
// chat is open, the one before it is still drawn behind.
const row = 'body:not(:has([role="dialog"][data-open])) .xterm-rows:not([data-terminal-host] *) > div';
// xterm writes the same colour both ways. Claude Code draws its cursor only at times, so the box is told by its lines.
const line = ':has(> :only-child:is([style*="#888888"], [style*="rgb(136, 136, 136)"]))';
// The band behind what the owner said, in Claude Code's dark theme.
const asked = ':has(> :is([style*="#323232"], [style*="rgb(50, 50, 50)"]))';

const box = `${row}${line} + div:not(div${line} ~ div${line} + div)`;
const inDialog = '[role="dialog"] button:not(:disabled)';

async function drop(page, folder) {
  const { x, y } = await until("the sidebar", 15_000, () => page.sees("button", "Automations"), 20);
  const data = { items: [], files: [folder], dragOperationsMask: 1 };
  for (const type of ["dragEnter", "dragOver", "drop"]) await page.send("Input.dispatchDragEvent", { type, x, y, data });
}

export default {
  name: "emdash",
  version: "1.2.29",
  exe: "apps/emdash/Emdash.exe",
  isInTray: true,
  isPage: ({ url }) => !url.startsWith("devtools:"),
  box,
  says: `${row}:not(${asked}):not(${line}):not(${line} ~ div)`,
  busy: '[data-tabid].text-foreground [data-status="working"]',
  startsIn: box,

  async prepare(page, home) {
    await page.click("button", "Skip for now", 60_000);
    await page.click("button", "Start shipping");
    await until("the welcome to go", 15_000, async () => !(await page.sees("button", "Start shipping")));
    await drop(page, home.project);
    // The project's page takes no click for a moment after it is drawn.
    await until("the new task", 30_000, async () => {
      if (await page.sees('[role="dialog"]', "Create Task")) return true;
      await page.click("button:not(:disabled)", "Create Task");
    }, 1_000);
    await until("Claude Code to be found", 30_000, () => page.sees('[role="dialog"]', "Claude Code"));
    await page.click(inDialog, "Create");
    await until("the message box", 60_000, () => page.sees(box, "❯"));
  },

  clear: (page) => page.key("u", { code: "KeyU", vk: 85, modifiers: 2 }),

  async newChat(page) {
    await page.click("button", "New conversation");
    await page.click(inDialog, "Create");
  },

  async send(page, text) {
    await page.type(text);
    // An Enter that reaches Claude Code in one piece with the text may count as part of a paste.
    const last = text.trim().split(/\s+/).at(-1);
    await until("the text in the box", 15_000, () => page.sees(box, last), 10);
    await page.enter();
  },

  async openChat(page, n) {
    const tab = `[data-tabid][title="Claude (${n + 1})"]`;
    await page.run((tab) => document.querySelector(tab).scrollIntoView({ inline: "nearest" }), tab);
    await page.click(tab, "");
  },
};
