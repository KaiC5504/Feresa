// An update that replaces the window hands its web pages over: what was typed, Back and Forward, the tab's own storage and
// the place on the page. What cannot be handed over keeps a pressed Update waiting, which goes in once that is over. A page
// that hangs holds it up only for a moment.

import { appendFileSync, copyFileSync, cpSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { cleanUp, clickUpdate, CORE, coreFile, DESKTOP, freePort, HELPER, helperFile, processes, ps, running, scratchLayout, sleep, stamp, start, until } from "../../e2e-lib.mjs";
import { App, electronPage, fail, launcher, packed, release, target } from "../app.mjs";
import { placeWindow } from "../place.mjs";

const FORM = `<!doctype html><title>Form</title><style>body{height:5000px}</style><form><input id=name><input type=checkbox id=tick><select name=pick><option>a<option>b</select><input type=password id=secret></form><div id=late></div><div id=part></div>
<script>part.attachShadow({ mode: "open" }).innerHTML = "<input>"; sessionStorage.setItem("seen", (sessionStorage.getItem("seen") ?? "") + "x"); setTimeout(() => { late.innerHTML = "<div><textarea></textarea></div>"; }, 700);</script>`;

async function site() {
  const port = await freePort();
  const server = createServer(({ url }, answer) => answer.writeHead(200, { "content-type": "text/html" }).end(url === "/form" ? FORM : `<!doctype html><title>Page ${url.slice(1)}</title><a id=next href="/form" target=_blank style="font-size:60px">Next</a>`));
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { address: `http://127.0.0.1:${port}`, close: () => (server.closeAllConnections(), server.close()) };
}

export default async function carried(says) {
  const next = join(target, "carried-window");
  rmSync(next, { recursive: true, force: true });
  cpSync(packed, next, { recursive: true });
  appendFileSync(join(next, "resources", "app", "main.cjs"), "\n// another program");
  const [before, after] = [launcher("before"), launcher("after")];
  const layout = scratchLayout("feresa-electron-carried-");
  const { install, dataDir, updateDir, started } = layout;
  const web = await site();
  try {
    mkdirSync(install, { recursive: true });
    copyFileSync(before, join(install, DESKTOP));
    for (const file of [CORE, HELPER]) copyFileSync(join(release, file), join(install, file));
    placeWindow(packed, "before", dataDir);
    placeWindow(next, "after", dataDir);
    start(layout, { FERESA_CLAUDE_EXE: join(release, "feresa-fake-claude.exe"), FERESA_LINK_LOOPBACK: "1", FERESA_PHONE_NET: "off", FERESA_TAKE_PLACE: "1" });
    const app = Object.assign(new App(layout.scratch), { layout });
    let browser;
    let port;
    const connect = async (since) => ({ browser, page: app.page, port } = await electronPage(layout, since));
    /** Over a line of its own to the page, as Playwright's would keep its look at the pages. */
    const lineTo = async (part) => {
      const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
      const at = list.find(({ url, type }) => type === "webview" && url.includes(part));
      if (at === undefined) throw new Error(`no page is at ${part}: ${list.map(({ type, url }) => `${type} ${url}`)}`);
      return at.webSocketDebuggerUrl;
    };
    const send = async (part, method, params) => {
      const line = new WebSocket(await lineTo(part));
      await new Promise((resolve, reject) => Object.assign(line, { onopen: resolve, onerror: reject }));
      line.send(JSON.stringify({ id: 1, method, params }));
      const { result, error } = await new Promise((resolve) => (line.onmessage = ({ data }) => JSON.parse(data).id === 1 && resolve(JSON.parse(data))));
      line.close();
      if (error || result.exceptionDetails) fail(`${method} in ${part}: ${JSON.stringify(error ?? result.exceptionDetails)}`);
      return result;
    };
    const run = async (part, expression) => (await send(part, "Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result.value;
    const click = async (part, field) => {
      const { x, y } = await run(part, `(() => { const { x, y, width, height } = document.querySelector(${JSON.stringify(field)}).getBoundingClientRect(); return { x: x + width / 2, y: y + height / 2 }; })()`);
      for (const kind of ["mousePressed", "mouseReleased"]) await send(part, "Input.dispatchMouseEvent", { type: kind, x, y, button: "left", clickCount: 1 });
    };
    const type = async (part, field, text) => {
      await click(part, field);
      await send(part, "Input.insertText", { text });
    };
    await connect(0);
    await app.addProject();
    for (const { pid } of [helperFile(layout), coreFile(layout)]) started.add(pid);
    await app.newSession();
    await app.say("say hello");
    await app.page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden" });
    await sleep(1_000);
    await app.visit(`${web.address}/one`, "Page one");
    const go = async (path, title) => {
      const address = app.page.getByRole("combobox", { name: "Address" });
      await address.fill(web.address + path);
      await address.press("Enter");
      await app.page.getByRole("tab", { name: title, selected: true }).waitFor({ timeout: 10_000 });
    };
    await go("/form", "Form");
    await go("/three", "Page three");
    await app.page.getByRole("button", { name: "Back", exact: true }).click();
    await app.page.getByRole("tab", { name: "Form", selected: true }).waitFor();
    await until("the late field", 10_000, () => run("/form", "document.querySelector('textarea') !== null"));
    await type("/form", "#name", "half a name");
    await type("/form", "textarea", "a long\nmessage");
    await click("/form", "#tick");
    await click("/form", "#part");
    await run("/form", "part.shadowRoot.querySelector('input').focus()");
    await send("/form", "Input.insertText", { text: "in a part" });
    await type("/form", "#secret", "hush");
    await run("/form", "scrollTo(0, 900)");
    const isThere = () => run("/form", `JSON.stringify([document.querySelector("#name").value, document.querySelector("textarea")?.value, document.querySelector("#tick").checked, part.shadowRoot.querySelector("input").value, Math.round(scrollY)])`);
    const wanted = JSON.stringify(["half a name", "a long\nmessage", true, "in a part", 900]);
    if ((await isThere()) !== wanted) fail(`the page did not start as it should: ${await isThere()}`);
    const seen = await run("/form", "sessionStorage.getItem('seen')");
    const history = await run("/form", "history.length");

    // Of another site, as pages of one site may share a program.
    await app.visit(`${web.address.replace("127.0.0.1", "localhost")}/stuck`, "Page stuck");
    await run("/stuck", "setTimeout(() => { for (;;); }, 300); 0");
    await app.page.getByRole("tab", { name: "Form" }).click();

    const old = processes(DESKTOP).filter(({ path }) => path.toLowerCase().startsWith(join(dataDir, "window", "before").toLowerCase())).sort((a, b) => a.created - b.created)[0].pid;
    started.add(old);
    const [, app_version, protocol, schema, least, most] = ps(`& '${join(release, CORE)}' --version`).match(/^feresa-core (\S+) \(protocol (\d+), schema (\d+), helper-protocol (\d+)-(\d+)\)/);
    mkdirSync(updateDir, { recursive: true });
    copyFileSync(after, join(updateDir, DESKTOP));
    for (const file of [CORE, HELPER]) copyFileSync(join(install, file), join(updateDir, file));
    appendFileSync(join(updateDir, CORE), "another");
    const stamps = Object.fromEntries([["desktop", DESKTOP], ["core", CORE], ["helper", HELPER]].map(([part, file]) => [part, stamp(join(updateDir, file))]));
    writeFileSync(join(updateDir, "manifest.json"), JSON.stringify({ app_version, protocol_version: Number(protocol), schema_version: Number(schema), built_ms: Date.now(), ...stamps, helper_protocol: [Number(least), Number(most)], window: "after" }));

    const clicked = await clickUpdate(app.page);
    await app.page.getByRole("button", { name: "Show page" }).waitFor({ timeout: 10_000 });
    await sleep(3_000);
    if (!running(old)) fail("the update did not wait for the password");
    if ((await run("/form", "document.querySelector('#secret').value")) !== "hush") fail("the password is gone");
    says("a pressed update waits for a password that is typed");
    if ((await Promise.race([run("/stuck", "1").catch(() => 0), sleep(1_000)])) === 1) fail("the other page does not hang, so this proves nothing");

    await run("/form", "document.querySelector('#secret').value = ''");
    await until("the update to go in by itself", 60_000, async () => !running(old));
    await browser.close().catch(() => {});
    await connect(clicked);
    await app.page.getByRole("tab", { name: "Form", selected: true }).waitFor({ timeout: 30_000 });
    let last;
    const back = async () => (last = await isThere().catch((error) => error.message)) === wanted;
    await until("the page as it was", 15_000, back).catch(() => fail(`the page came back with ${last}`));
    const now = await run("/form", "[sessionStorage.getItem('seen'), history.length].join()");
    if (now !== [`${seen}x`, history].join()) fail(`the tab's storage and history are ${now}, and were ${seen}, ${history}`);
    await app.page.getByRole("button", { name: "Forward", exact: true }).click();
    await app.page.getByRole("tab", { name: "Page three", selected: true }).waitFor({ timeout: 10_000 });
    await app.page.getByRole("button", { name: "Back", exact: true }).click();
    await app.page.getByRole("tab", { name: "Form", selected: true }).waitFor({ timeout: 10_000 });
    await app.page.getByRole("button", { name: "Back", exact: true }).click();
    await app.page.getByRole("tab", { name: "Page one", selected: true }).waitFor({ timeout: 10_000 });
    says("it then goes in by itself, and the page has its words, tick, place, storage, Back and Forward");
    await browser.close().catch(() => {});
  } finally {
    web.close();
    await cleanUp(layout);
    rmSync(next, { recursive: true, force: true });
  }
}
