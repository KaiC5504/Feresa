// The files of a session: the tree, a file edited and saved, one Claude opens, a change from outside, and unsaved
// text after the window was ended.

import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { patient, until } from "../../e2e-lib.mjs";
import { fail, target, withApp } from "../app.mjs";

export default async function check(says) {
  await withApp(async (app) => {
    const env = join(app.project, ".env");
    const notes = join(app.project, "notes.txt");
    writeFileSync(join(app.project, ".gitignore"), ".env\n");
    writeFileSync(env, "NAME=Atlas\r\nREPORTS_KEY=\r\nLAST=1");
    writeFileSync(notes, "\uFEFFone\r\ntwo\r\n");
    await app.start();
    await app.addProject();
    await app.newSession();
    await app.say(`use open_file ${JSON.stringify({ path: ".env", line: 2, message: "Paste your key here." })}`);

    const page = app.page;
    const editor = page.locator(".cm-content");
    const tab = page.getByRole("tab", { name: ".env" });
    await tab.waitFor({ timeout: patient(30_000) });
    // It waits behind while keys were pressed a moment ago.
    if ((await tab.getAttribute("aria-selected")) !== "true") await tab.click();
    await page.getByRole("note").getByText("Paste your key here.").waitFor();
    await page.screenshot({ path: join(target, "files-asked.png") });
    if ((await page.locator(".ed-asked").innerText()) !== "REPORTS_KEY=") fail("the note is at another line");
    await page.locator(".ed-asked").click();
    await page.keyboard.press("End");
    await page.keyboard.type("abc");
    await page.getByRole("note").getByRole("button", { name: "Done" }).click();
    await page.locator(".chat-row").getByText("Done in .env, line 2.").waitFor();
    if (readFileSync(env, "utf8") !== "NAME=Atlas\r\nREPORTS_KEY=abc\r\nLAST=1") fail(`.env holds ${JSON.stringify(readFileSync(env, "utf8"))}`);
    says("Claude opened a file at its line; Done saved it with its line ends and told the chat");

    await page.getByRole("button", { name: "Files", exact: true }).last().click();
    await page.getByRole("treeitem", { name: "notes.txt" }).click();
    await editor.getByText("two").click();
    await page.keyboard.press("Control+Home");
    await page.keyboard.type("zero");
    await page.keyboard.press("Enter");
    await page.keyboard.press("Control+KeyS");
    await until("the save", 10_000, async () => readFileSync(notes, "utf8") === "\uFEFFzero\r\none\r\ntwo\r\n");
    writeFileSync(notes, "\uFEFFzero\r\none\r\ntwo\r\nthree\r\n");
    await editor.getByText("three").waitFor();
    says("a file from the tree is saved as it was written, and follows a change from outside");

    await page.keyboard.type("mine ");
    writeFileSync(notes, "\uFEFFtheirs\r\n");
    await page.getByRole("alert").getByRole("button", { name: "Compare" }).click();
    await page.locator(".cm-deletedChunk").getByText("theirs").waitFor();
    await page.screenshot({ path: join(target, "files-both.png") });
    await page.getByRole("button", { name: "Keep mine" }).click();
    if (readFileSync(notes, "utf8") !== "\uFEFFtheirs\r\n") fail("keeping the text wrote the file before a save");
    await page.keyboard.press("Control+KeyF");
    await page.getByRole("textbox", { name: "Find in file" }).pressSequentially("three");
    await page.locator(".cm-searchMatch").getByText("three").waitFor();
    await page.screenshot({ path: join(target, "files-find.png") });
    // Kept 400 ms after the last key.
    await new Promise((done) => setTimeout(done, 1_000));
    await app.closeWindow();
    await app.start();
    await app.page.getByRole("tab", { name: "notes.txt" }).click();
    await app.page.locator(".cm-content").getByText("mine").waitFor();
    await app.page.getByRole("button", { name: "Close notes.txt, not saved" }).waitFor();
    if (readFileSync(notes, "utf8") !== "\uFEFFtheirs\r\n") fail("the file was written without a save");
    says("text that was not saved is there after the window was ended, and the file is as it was");
  });
}
