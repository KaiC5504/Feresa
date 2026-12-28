import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { Core } from "../../e2e-lib.mjs";
import { repo, until } from "../lib.mjs";

const box = 'textarea[aria-label="Message"]';

export default {
  name: "Feresa",
  version: spawnSync("git", ["rev-parse", "--short", "HEAD"], { cwd: repo, encoding: "utf8" }).stdout.trim(),
  exe: "../trial/electron/feresa.exe",
  isInTray: true,
  env: ({ root }) => ({
    FERESA_DATA_DIR: join(root, "data"),
    FERESA_BACKUP_DIR: join(root, "backups"),
    FERESA_CLAUDE_EXE: "real",
    FERESA_LINK_LOOPBACK: "1",
    FERESA_PHONE_NET: "off",
    FERESA_NO_FOCUS: "1",
  }),
  isPage: ({ url }) => url.startsWith("feresa://app") && !url.endsWith("/empty"),
  box,
  says: ".chat-row .assistant",
  busy: 'button[aria-label="Stop"]',
  async prepare(page, home) {
    const layout = { dataDir: join(home.root, "data") };
    const core = await until("the core", 15_000, () => Core.open(layout));
    await core.request("project.add", { path: home.project });
    core.close();
    await page.click('button[aria-label^="New session in Atlas"], button', "New session in Atlas");
    await until("the message box", 15_000, () => page.sees(box));
  },
  newChat: (page) => page.key("n", { code: "KeyN", vk: 78, modifiers: 2 }),
  async send(page, text) {
    await page.run((selector) => document.querySelector(selector).focus(), box);
    await page.type(text);
    await page.enter();
  },
  /** A session's id begins with when it was made, while the rows stand by what was used last. */
  async openChat(page, n) {
    const spot = await page.run((at) => {
      const rows = [...document.querySelectorAll(".sidebar-row[data-sort-id]")].sort((a, b) => (a.dataset.sortId < b.dataset.sortId ? -1 : 1));
      rows[at].scrollIntoView({ block: "nearest" });
      const { x, y, width, height } = rows[at].getBoundingClientRect();
      return { x: x + width / 2, y: y + height / 2 };
    }, n);
    await page.clickAt(spot.x, spot.y);
  },
};
