// An update that replaces the window hands its web pages over: what was typed, Back and Forward, the tab's own storage and
// the place on the page. With a page in front that waits until the owner is elsewhere. A page that hangs holds it up only
// for a moment.

import { createServer } from "node:http";
import { freePort, patient, portOfWindow, running, sleep, until, windowOf } from "../../e2e-lib.mjs";
import { electronPage, fail } from "../app.mjs";
import { anotherProgram, pagesAt, withInstalled } from "../replaced.mjs";

const FORM = `<!doctype html><title>Form</title><style>body{height:5000px}</style><form><input id=name><input type=checkbox id=tick><select name=pick><option>a<option>b</select></form><div id=late></div><div id=part></div>
<script>part.attachShadow({ mode: "open" }).innerHTML = "<input>"; sessionStorage.setItem("seen", (sessionStorage.getItem("seen") ?? "") + "x"); setTimeout(() => { late.innerHTML = "<div><textarea></textarea></div>"; }, 700);</script>`;

async function site() {
  const port = await freePort();
  const server = createServer(({ url }, answer) => answer.writeHead(200, { "content-type": "text/html" }).end(url === "/form" ? FORM : `<!doctype html><title>Page ${url.slice(1)}</title><a id=next href="/form" target=_blank style="font-size:60px">Next</a>`));
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { address: `http://127.0.0.1:${port}`, close: () => (server.closeAllConnections(), server.close()) };
}

export default async function carried(says) {
  const web = await site();
  try {
    const ended = await Promise.allSettled([false, true].map((inFront) => withInstalled(`carried-${inFront}`, (installed) => handsOver(installed, web, inFront, says))));
    for (const { reason } of ended) if (reason !== undefined) throw reason;
  } finally {
    web.close();
  }
}

async function handsOver({ layout, app, begin, stage }, web, inFront, says) {
  const { browser, port } = await begin();
  let pages = pagesAt(port);
  await app.newSession();
  await app.say("say hello");
  await app.page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden" });
  await sleep(1_000);
  await app.visit(`${web.address}/one`, "Page one");
  const go = async (path, title) => {
    const address = app.page.getByRole("combobox", { name: "Address" });
    await address.fill(web.address + path);
    await address.press("Enter");
    await app.page.getByRole("tab", { name: title, selected: true }).waitFor({ timeout: patient(10_000) });
  };
  await go("/form", "Form");
  await go("/three", "Page three");
  await app.page.getByRole("button", { name: "Back", exact: true }).click();
  await app.page.getByRole("tab", { name: "Form", selected: true }).waitFor();
  await until("the late field", 10_000, () => pages.run("/form", "document.querySelector('textarea') !== null"));
  await pages.type("/form", "#name", "half a name");
  await pages.type("/form", "textarea", "a long\nmessage");
  await pages.click("/form", "#tick");
  await pages.click("/form", "#part");
  await pages.run("/form", "part.shadowRoot.querySelector('input').focus()");
  await pages.send("/form", "Input.insertText", { text: "in a part" });
  await pages.run("/form", "scrollTo(0, 900)");
  const isThere = () => pages.run("/form", `JSON.stringify([document.querySelector("#name").value, document.querySelector("textarea")?.value, document.querySelector("#tick").checked, part.shadowRoot.querySelector("input").value, Math.round(scrollY)])`);
  const wanted = JSON.stringify(["half a name", "a long\nmessage", true, "in a part", 900]);
  if ((await isThere()) !== wanted) fail(`the page did not start as it should: ${await isThere()}`);
  const seen = await pages.run("/form", "sessionStorage.getItem('seen')");
  const history = await pages.run("/form", "history.length");

  // Of another site, as pages of one site may share a program.
  await app.visit(`${web.address.replace("127.0.0.1", "localhost")}/stuck`, "Page stuck");
  await pages.run("/stuck", "setTimeout(() => { for (;;); }, 300); 0");
  await app.page.getByRole("tab", { name: "Form" }).click();

  const old = windowOf(layout).pid;
  layout.started.add(old);
  const toChat = () => app.page.getByRole("tab").first().click();
  if (!inFront) await toChat();
  const staged = Date.now();
  stage("after", anotherProgram);
  if ((await Promise.race([pages.run("/stuck", "1").catch(() => 0), sleep(1_000)])) === 1) fail("the other page does not hang, so this proves nothing");
  let next = await until("the update to go in by itself", 100_000, () => (portOfWindow(layout.dataDir, staged) === undefined ? undefined : electronPage(layout, staged)));
  app.page = next.page;
  if (inFront) {
    await app.page.getByRole("tab", { name: "Form", selected: true }).waitFor({ timeout: patient(30_000) });
    await sleep(4_000);
    if (!running(old) || (await isThere()) !== wanted) fail("the page in front did not stay as it was");
    await toChat();
  }
  await until("the older window to end", 60_000, async () => !running(old));
  await browser.close().catch(() => {});
  pages = pagesAt(next.port);
  // A page that opens while Playwright looks on never answers its own window.
  await app.page.getByRole("tab", { name: "Form" }).evaluate((tab) => void setTimeout(() => tab.click(), 1_500));
  await next.browser.close().catch(() => {});
  await sleep(3_000);
  next = await electronPage(layout, staged);
  app.page = next.page;
  await app.page.getByRole("tab", { name: "Form", selected: true }).waitFor({ timeout: patient(30_000) });
  let last;
  const back = async () => (last = await isThere().catch((error) => error.message)) === wanted;
  await until("the page as it was", 15_000, back).catch(() => fail(`the page came back with ${last}`));
  const now = await pages.run("/form", "[sessionStorage.getItem('seen'), history.length].join()");
  if (now !== [`${seen}x`, history].join()) fail(`the tab's storage and history are ${now}, and were ${seen}, ${history}`);
  await app.page.getByRole("button", { name: "Forward", exact: true }).click();
  await app.page.getByRole("tab", { name: "Page three", selected: true }).waitFor({ timeout: patient(10_000) });
  await app.page.getByRole("button", { name: "Back", exact: true }).click();
  await app.page.getByRole("tab", { name: "Form", selected: true }).waitFor({ timeout: patient(10_000) });
  await app.page.getByRole("button", { name: "Back", exact: true }).click();
  await app.page.getByRole("tab", { name: "Page one", selected: true }).waitFor({ timeout: patient(10_000) });
  says(`a page that was ${inFront ? "in front" : "behind the chat"} comes over with its words, tick, place, storage, Back and Forward`);
  await next.browser.close().catch(() => {});
}
