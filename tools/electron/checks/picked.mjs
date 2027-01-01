// The files and folders the owner picks for a web page or drops on it: what it may read and change, for how long, and
// when Feresa asks.

import { createServer } from "node:http";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { freePort, patient, sleep, until } from "../../e2e-lib.mjs";
import { fail, target, withApp } from "../app.mjs";
import { inPage, press, reachMain } from "../main-process.mjs";
import { begin, same, WebPage } from "../pages.mjs";

const PAGE = `<!doctype html><title>Editor</title><style>button{display:block;margin:6px;font:16px sans-serif}#zone{width:300px;height:100px;background:#ccc}</style>
<button id=open onclick="ends(showOpenFilePicker({ multiple: true, types: [{ description: 'Text', accept: { 'text/plain': ['.txt'] } }] }).then(async (all) => { [file] = all; return Promise.all(all.map(text)); }))">Open</button>
<button id=saves onclick="ends(showSaveFilePicker({ suggestedName: 'a/%PATH%.txt' }).then(async (one) => { file = one; await put(one, 'saved as'); return text(one); }))">Save as</button>
<button id=folder onclick="ends(showDirectoryPicker().then(async (one) => { folder = one; const names = []; for await (const [name, at] of one) names.push(at.kind === 'file' ? name + '=' + (await text(at)) : name); return names.sort(); }))">Folder</button>
<button id=changes onclick="ends(showDirectoryPicker({ mode: 'readwrite' }).then(async (one) => put(await one.getFileHandle('made.txt', { create: true }), 'made')))">Folder to change</button>
<button id=save onclick="ends(put(file, 'changed'))">Save</button>
<button id=existing onclick="ends(folder.getFileHandle('a.txt').then(async (one) => { await put(one, 'again'); return text(one); }))">Save inside</button>
<button id=busy onclick="ends(showOpenFilePicker().then(([one]) => text(one))); for (const end = Date.now() + 1200; Date.now() < end; );">Busy</button>
<button id=both onclick="ends((async () => { const [a, b] = await showOpenFilePicker({ multiple: true }); put(a, 'not asked yet').catch(() => {}); return put(b, 'beside it').then(() => text(b)); })())">Both</button>
<button id=inside onclick="ends(folder.getFileHandle('inside.txt', { create: true }).then((one) => put(one, 'inside')))">Inside</button>
<button id=kept onclick="ends(recall().then(async (one) => { file = one; const before = await one.queryPermission(); return [before, await one.requestPermission(), await text(one).catch(({ name }) => name)]; }))">Again</button>
<div id=zone ondragover="event.preventDefault()" ondrop="event.preventDefault(); ends(Promise.all([...event.dataTransfer.items].map((item) => item.getAsFileSystemHandle())).then(async (all) => { [file] = all; return Promise.all(all.map((one) => one.kind === 'file' ? text(one) : one.getFileHandle('a.txt').then(text))); }))"></div>
<script>
  let file, folder, said;
  const ends = (work) => { said = undefined; work.then((value) => (said = value ?? 'done'), ({ name }) => (said = name)); };
  const text = async (one) => (await one.getFile()).text();
  const put = async (one, words) => { const to = await one.createWritable(); await to.write(words); await to.close(); };
  const store = () => new Promise((done) => { const asked = indexedDB.open('kept', 1); asked.onupgradeneeded = () => asked.result.createObjectStore('all'); asked.onsuccess = () => done(asked.result.transaction('all', 'readwrite').objectStore('all')); });
  const keep = async (one) => { const all = await store(); all.put(one, 'one'); return new Promise((done) => (all.transaction.oncomplete = () => done(true))); };
  const recall = async () => { const all = await store(); return new Promise((done) => { const asked = all.get('one'); asked.onsuccess = () => done(asked.result); }); };
</script>`;

/** Side by side, each in a window of its own. */
export const parts = {
  files: (says) => check(says, opens),
  folders: (says) => check(says, folders),
  later: (says) => check(says, later),
};

async function check(says, part) {
  const port = await freePort();
  const server = createServer((_, response) => response.writeHead(200, { "content-type": "text/html" }).end(PAGE));
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  let files;
  try {
    await withApp(async (app) => {
      const main = await reachMain(app);
      await begin(app);
      // Chromium gives no folder inside of AppData, where the scratch folders are.
      files = mkdtempSync(join(target, "picked-"));
      mkdirSync(join(files, "whole"), { recursive: true });
      const at = (...path) => join(files, ...path);
      for (const [name, words] of [["one.txt", "first"], ["two.txt", "second"], ["old.txt", "old"], ["dropped.txt", "dropped"]]) writeFileSync(at(name), words);
      writeFileSync(at("whole", "a.txt"), "in a folder");
      const site = `http://127.0.0.1:${port}/`;
      const web = await WebPage.open(app, site, "Editor");
      const here = (script, gesture) => inPage(main, site, script, gesture);
      await until("the page", 10_000, () => here("document.readyState === 'complete' && performance.getEntriesByType('paint').length > 0").catch(() => false));
      // No dialog may come up on the owner's screen.
      await main((electron) => {
        globalThis.asked = [];
        globalThis.picks = [];
        electron.dialog.showOpenDialog = async (_, options) => (globalThis.asked.push(options), { filePaths: globalThis.picks });
        electron.dialog.showSaveDialog = async (_, options) => (globalThis.asked.push(options), { filePath: globalThis.picks[0] ?? "" });
      });
      const picks = (...paths) => main((_, paths) => void (globalThis.picks = paths), paths);
      const said = (what) => until(what, 8_000, async () => ((one) => one !== null && [one])(await here("said ?? null")), 50).then(([one]) => one);
      const card = app.page.getByRole("group", { name: "Question from the page" });
      const answers = async (words, name) => {
        await card.filter({ hasText: words }).waitFor({ timeout: patient(8_000) });
        await app.page.screenshot({ path: join(target, `picked-${name}.png`) });
        await sleep(1_000);
        await card.getByRole("button", { name, exact: true }).click();
      };
      const quiet = async () => same("the questions", await card.count(), 0);
      const does = async (id) => {
        await here("said = undefined");
        await press(main, site, `#${id}`);
      };
      const drops = async (...paths) => {
        await here("said = undefined");
        const { x, y } = await here("(({ x, y }) => ({ x: x + 20, y: y + 20 }))(zone.getBoundingClientRect())");
        await main(
          async (_, part, paths, x, y) => {
            const data = { items: [], files: paths, dragOperationsMask: 1 };
            for (const type of ["dragEnter", "dragOver", "drop"]) await globalThis.pageAt(part).debugger.sendCommand("Input.dispatchDragEvent", { type, x, y, data });
          },
          site,
          paths,
          x,
          y,
        );
      };

      await part({ app, web, main, port, site, at, here, picks, said, card, answers, quiet, does, drops, says });
    });
  } finally {
    if (files !== undefined) rmSync(files, { recursive: true, force: true });
    server.closeAllConnections();
    server.close();
  }
}

async function opens({ web, card, main, here, at, picks, said, answers, quiet, does, says }) {
  await picks(at("one.txt"), at("two.txt"));
  await does("open");
  same("two picked files", await said("two picked files"), ["first", "second"]);
  same("the dialog", await main(() => globalThis.asked.pop()), {
    filters: [{ name: "Text", extensions: ["txt"] }, { name: "All files", extensions: ["*"] }],
    properties: ["openFile", "multiSelections"],
  });
  same("what the drop left in the page", await here("document.querySelectorAll('[popover]').length"), 0);
  await quiet();
  await picks();
  await does("open");
  same("nothing picked", await said("nothing picked"), "AbortError");
  says("picked files are read without a question");

  await does("save");
  await answers("wants to save changes to one.txt", "Block");
  same("a blocked save", [await said("a blocked save"), readFileSync(at("one.txt"), "utf8")], ["NotAllowedError", "first"]);
  await does("save");
  await answers("wants to save changes to one.txt", "Allow");
  same("an allowed save", [await said("an allowed save"), readFileSync(at("one.txt"), "utf8")], ["done", "changed"]);
  await does("save");
  same("a second save", await said("a second save"), "done");
  await quiet();
  says("saving into one asks once");

  await picks(at("new.txt"));
  await does("saves");
  same("save as", [await said("save as"), readFileSync(at("new.txt"), "utf8")], ["saved as", "saved as"]);
  same("the name", (await main(() => globalThis.asked.pop())).defaultPath, "a PATH .txt");
  await quiet();
  await picks(at("bad.lnk"));
  await does("saves");
  same("a shortcut", [await said("a shortcut"), existsSync(at("bad.lnk"))], ["AbortError", false]);
  says("a file named in Save as needs no question, and is no shortcut");

  await picks(at("two.txt"));
  await does("busy");
  same("a page that is busy", await said("a page that is busy"), "second");
  await picks(at("old.txt"), at("new.txt"));
  await does("both");
  await card.filter({ hasText: "old.txt" }).waitFor({ timeout: patient(8_000) });
  same("a save beside an open question", await said("a save beside an open question"), "beside it");
  await answers("wants to save changes to old.txt", "Block");
  same("the file nobody allowed", readFileSync(at("old.txt"), "utf8"), "old");
  says("a busy page gets its file, and one question holds up no other file");

  const dialogs = await main(() => globalThis.asked.length);
  await here("said = undefined");
  await web.does({ tool: "read" });
  await web.act("click", await web.find('button "Open"'));
  same("what Claude's click gets", await said("what Claude's click gets"), "AbortError");
  same("the dialogs of Claude's click", await main(() => globalThis.asked.length), dialogs);
  says("Claude's click opens no dialog on the owner's screen");

  // All of this a page can do by itself.
  await until("the last press to count no more", 8_000, () => here("!navigator.userActivation.isActive"));
  await here("said = undefined; for (const what of ['picks', 'dropped']) dispatchEvent(new CustomEvent('feresa-files-ask', { detail: JSON.stringify({ what, id: '1', kind: 'open', name: '', types: [] }) }))");
  const asked = await main(() => globalThis.asked.length);
  await sleep(1_000);
  same("the dialogs a script opens", await main(() => globalThis.asked.length), asked);
  await quiet();
  says("a script alone opens no dialog");
}

async function folders({ app, at, picks, said, answers, quiet, does, drops, says }) {
  await picks(at("whole"));
  await does("folder");
  same("a folder", await said("a folder"), ["a.txt=in a folder"]);
  await quiet();
  await does("inside");
  await answers("wants to save changes in the folder whole", "Allow");
  same("a file made inside", [await said("a file made inside"), readFileSync(at("whole", "inside.txt"), "utf8")], ["done", "inside"]);
  await does("existing");
  same("a file that was there", [await said("a file that was there"), readFileSync(at("whole", "a.txt"), "utf8")], ["again", "again"]);
  await quiet();
  writeFileSync(at("whole", "a.txt"), "in a folder");
  mkdirSync(at("other"));
  await picks(at("other"));
  await does("changes");
  await answers("wants to save changes in the folder other", "Allow");
  same("a folder to change", [await said("a folder to change"), readFileSync(at("other", "made.txt"), "utf8")], ["done", "made"]);
  says("a folder is read whole, and changed after one question");

  await drops(at("dropped.txt"), at("whole"));
  same("a drop", await said("a drop"), ["dropped", "in a folder"]);
  await quiet();
  await does("save");
  await answers("wants to save changes to dropped.txt", "Allow");
  same("a dropped file changed", [await said("a dropped file changed"), readFileSync(at("dropped.txt"), "utf8")], ["done", "changed"]);
  await drops(process.env.SystemRoot);
  await app.page.getByText("Pages get no folder of Windows").first().waitFor();
  same("Windows' own folder", await said("Windows' own folder"), "AbortError");
  says("what is dropped is read at once, but not Windows' own folder");
}

async function later({ app, port, site, at, here, picks, said, answers, quiet, does, says }) {
  await picks(at("old.txt"));
  await does("open");
  await said("the file to keep");
  await here("keep(file)");
  await here("location.reload()");
  await until("the page again", 8_000, () => here("typeof keep === 'function' && file === undefined && document.readyState === 'complete' && performance.getEntriesByType('paint').length > 0").catch(() => false));
  await does("kept");
  same("the kept file after a reload", await said("the kept file after a reload"), ["granted", "granted", "old"]);
  await here(`location.href = 'http://localhost:${port}/'`);
  await sleep(7_500);
  await app.visit(site, "Editor");
  await until("a later visit", 10_000, () => here("document.readyState === 'complete' && performance.getEntriesByType('paint').length > 0").catch(() => false));
  same("the kept file read at once", await here("recall().then(text).catch(({ name }) => name)"), "NotAllowedError");
  same("a question without a press", await here("recall().then((one) => one.requestPermission()).catch(({ name }) => name)"), "SecurityError");
  await quiet();
  await does("kept");
  await answers("wants to read old.txt", "Block");
  same("the kept file, blocked", await said("the kept file, blocked"), ["prompt", "denied", "NotAllowedError"]);
  await does("kept");
  await answers("wants to read old.txt", "Allow");
  same("the kept file, allowed", await said("the kept file, allowed"), ["prompt", "granted", "old"]);
  says("on a later visit a kept file is read only after a question");
}
