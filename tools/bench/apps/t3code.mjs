import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { sleep, until } from "../lib.mjs";

const CTRL = 2;
const box = '[data-testid="composer-editor"]';

/**
 * In the page: the ids of all chats in the order they were made, then the focus on the row of chat `n`. The sidebar
 * sorts by what is going on and the titles may be the same, so each id is written down once the page shows it.
 */
function chats(n) {
  const made = JSON.parse(localStorage.getItem("bench.chats") ?? "[]");
  const front = location.hash.match(/^#\/([\w-]{36})\/([\w-]{36})/);
  const rows = [...document.querySelectorAll("[data-thread-item]")];
  for (const id of [front && `${front[1]}:${front[2]}`, ...rows.map((row) => row.dataset.threadItem)]) if (id && !made.includes(id)) made.push(id);
  localStorage.setItem("bench.chats", JSON.stringify(made));
  const row = rows.find((row) => row.dataset.threadItem === made[n]);
  row?.querySelector('[role="button"][data-sidebar-row]').focus();
  return Boolean(row);
}

/** A button that says exactly `name`, as "Start" is part of other names too. */
const press = (page, name) =>
  until(`the button ${name}`, 60_000, () =>
    page.run((name) => {
      const button = [...document.querySelectorAll("button")].find((one) => one.innerText.trim() === name && !one.disabled);
      button?.click();
      return Boolean(button);
    }, name));

export default {
  name: "T3 Code",
  version: "0.1.18",
  exe: "apps/t3code/T3 Code (Beta).exe",
  env(home) {
    // Without this mark the first start puts the scratch home's t3 command on the owner's real PATH, in the registry.
    const state = join(home.env.USERPROFILE, ".t3", "userdata");
    mkdirSync(state, { recursive: true });
    writeFileSync(join(state, "cli-command-first-launch"), "");
    return {};
  },
  isPage: ({ url }) => url.startsWith("t3code://app/"),
  box,
  startsIn: box,
  says: '[data-message-role="assistant"] [data-thread-find-text="true"]',
  busy: 'button[aria-label="Stop generation"]',
  async prepare(page, home) {
    await press(page, "Skip for now");
    await press(page, "Start");
    await until("the empty start page", 60_000, () => page.sees("button", "Add project"));
    await page.key("k", { code: "KeyK", vk: 75, modifiers: CTRL });
    await until("the palette", 15_000, () => page.run(() => document.activeElement?.tagName === "INPUT"));
    await page.type(home.project);
    await page.click("button", "Add (Enter)");
    await until("the new chat's box", 30_000, () => page.sees(box, ""));
    // The agent is picked again as each one is found, so it must still be Claude Code once all were looked at.
    await sleep(5_000);
    if (!(await page.sees('[data-chat-composer-form="true"] button[aria-label^="Claude"]', ""))) throw new Error("the new chat is not for Claude Code");
  },
  async newChat(page) {
    await page.run(chats, -1);
    await page.key("n", { code: "KeyN", vk: 78, modifiers: CTRL });
  },
  async send(page, text) {
    await page.run((box) => document.querySelector(box).focus(), box);
    await page.type(text);
    // Just after a start it takes no message yet, and leaves in the box what is sent.
    await until("the message to be sent", 30_000, async () => {
      await page.enter();
      return until("it", 1_500, () => page.run((box, text) => !document.querySelector(box)?.textContent.includes(text), box, text), 10);
    });
  },
  async openChat(page, n) {
    await until(`chat ${n} in the sidebar`, 15_000, () => page.run(chats, n), 5);
    // Not by the mouse: the app drops clicks on a row that moved in the last 500 ms, as rows do after each answer.
    await page.enter();
  },
};
