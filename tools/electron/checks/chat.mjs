// A chat, Claude in a page, the owner's own page with a menu over it, and a terminal.

import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { Core, sleep, until } from "../../e2e-lib.mjs";
import { fail, serve, target, tree, withApp } from "../app.mjs";

export default async function check(says) {
  const web = await serve();
  try {
    await withApp("electron", async (app) => {
      await app.start();
      await app.addProject();
      await app.newSession();
      await app.say("count to 20 slowly");
      const chat = app.page.locator(".chat-row");
      // It asks this once it has counted.
      await app.page.getByRole("button", { name: "Allow once" }).waitFor();
      if (!(await chat.allInnerTexts()).join("\n").match(/19\s+20/)) fail("the count is not in the chat");
      await app.page.getByRole("button", { name: "Stop", exact: true }).click();
      says("a chat streams its answer");

      const tools = [
        `use browser_open ${JSON.stringify({ url: web.address })}`,
        "use browser_read {}",
        'use browser_act {"action":"click","at":"e1"}',
        'use browser_act {"action":"type","at":"e2","text":"Ada"}',
        "use browser_screenshot {}",
        'use browser_script {"script":"return document.title + 1"}',
      ];
      await app.say(tools.join("\n"));
      await until("Claude's click", 30_000, async () => web.clicks.length === 1);
      says("Claude opened a page and clicked in it");
      const core = await Core.open(app.layout);
      const [{ id: project_id }] = await core.request("project.list", {});
      const [{ id: session_id }] = await core.request("session.list", { project_id });
      const [{ id: thread_id }] = await core.request("thread.list", { session_id });
      await until("the script's answer", 30_000, async () => (await chat.allInnerTexts()).join("\n").includes("Kites1"));
      const told = JSON.stringify(await core.request("thread.open", { thread_id }), null, 1);
      writeFileSync(join(target, "claude.txt"), told);
      for (const part of ["Clicked button", "Typed into", "node: undefined shell: undefined", "The picture is"]) if (!told.includes(part)) fail(`Claude was not told "${part}": see target/trial/claude.txt`);
      says("Claude read it, typed in it, took a picture of it and ran a script; the page has no Node and no shell");

      await app.visit(web.address, "Kites");
      await app.page.locator(".web-page.is-front").waitFor();
      await sleep(500);
      await app.page.screenshot({ path: join(target, "page.png") });
      await app.page.getByRole("button", { name: "Browser menu" }).click();
      await app.page.getByRole("menu", { name: "Browser menu" }).waitFor();
      await sleep(400);
      await app.page.screenshot({ path: join(target, "menu.png") });
      await app.page.keyboard.press("Escape");
      says("the owner's own page tab opens, with the menu over it");
      const engine = await app.page.evaluate(() => navigator.userAgentData.brands.map(({ brand, version }) => `${brand} ${version}`).join(", "));
      const programs = [...new Set(tree(app.window.pid).map(({ name }) => name))];
      if (programs.some((name) => /edge/i.test(name))) fail(`Edge runs under it: ${programs}`);
      says(`the window and its pages run on ${engine}, in ${programs.join(", ")}`);

      await app.newTab("Terminal");
      await app.page.locator(".xterm-helper-textarea").last().waitFor({ state: "attached" });
      await sleep(2_500);
      await app.page.keyboard.type("echo kite-$(40+2)");
      await app.page.keyboard.press("Enter");
      await until("the terminal's answer", 15_000, async () => {
        const [terminal] = await core.request("terminal.list", { session_id });
        const { scrollback } = await core.request("terminal.attach", { terminal_id: terminal.id });
        const text = typeof scrollback === "string" ? scrollback : JSON.stringify(scrollback);
        return text.includes("kite-42") || Buffer.from(text, "base64").toString().includes("kite-42");
      });
      core.close();
      await app.page.screenshot({ path: join(target, "terminal.png") });
      says("a terminal runs a command");
    });
  } finally {
    web.close();
  }
}
