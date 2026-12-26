// Ads on a site: not loaded, their place taken away, and shown again by the switch; the owner's own pages keep everything.

import { createServer } from "node:http";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { gunzipSync } from "node:zlib";
import { freePort, repo, sleep, until } from "../../e2e-lib.mjs";
import { fail, target, withApp } from "../app.mjs";
import { inPage, reachMain } from "../main-process.mjs";

const AD = "http://securepubads.g.doubleclick.net";
const NEWS = "http://www.kites.example/";
/** Its own worker answers for it from the second visit on. */
const WORKER = "http://worker.kites.example/";
const FRAME = "http://frame.kites-two.example/";

/** For the sites of this check, in a list as it would be fetched. */
const RULES = `
kites.example,kites-two.example,127.0.0.1##+js(set, feresaLooks, false)
kites.example,127.0.0.1##+js(set, feresaToo, true)
kites.example,127.0.0.1##.tag:has-text(Sponsored):upward(1)
`;

const page = (title) => `<!doctype html><title>${title}</title><script>globalThis.early = [globalThis.feresaLooks, globalThis.feresaToo].map(String).join()</script><style>.box{height:90px;width:300px;background:#dbeafe}</style>
  <h1>${title}</h1><img id=own src="/own.svg" width=80 height=80>
  <script src="${AD}/tag/js/gpt.js"></script>
  <iframe id=ad src="${AD}/gampad/ads?x=1" width=300 height=90></iframe>
  <div id=slot class="box adsbygoogle-wrapper">Advertisement</div>
  <div id=text class=box>Words</div><div id=late></div>
  <script>setTimeout(() => (late.innerHTML = '<p id=card><b class=tag>Sponsored</b> kite</p>'), 300)</script>
  <iframe id=other src="${FRAME}" width=300 height=90></iframe>`;

/** Answers for every site there is, as the pages' proxy. */
async function web() {
  const asked = [];
  const server = createServer((request, response) => {
    const { href, pathname } = new URL(request.url, `http://${request.headers.host}`);
    asked.push(href);
    if (href.startsWith(`${AD}/tag`)) return response.writeHead(200, { "content-type": "text/javascript" }).end("globalThis.adRan = true");
    if (pathname.endsWith(".svg")) return response.writeHead(200, { "content-type": "image/svg+xml" }).end('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><rect width="9" height="9" fill="teal"/></svg>');
    if (pathname === "/worker.js")
      return response.writeHead(200, { "content-type": "text/javascript" }).end("onactivate = (event) => event.waitUntil(clients.claim()); onfetch = (event) => event.respondWith(fetch(event.request))");
    response.setHeader("content-type", "text/html");
    if (href === WORKER) return response.end(`${page("Worker")}<script>navigator.serviceWorker.register("/worker.js")</script>`);
    if (href.startsWith(AD)) return response.end("<!doctype html><body style='background:gold'>Buy a kite");
    if (pathname === "/go") return response.writeHead(302, { location: NEWS }).end();
    if (href === FRAME) return response.setHeader("content-security-policy", "style-src 'none'").end("<!doctype html><title>Frame</title><ins class=adsbygoogle data-ad-slot=1>Ad</ins><p>Text</p>");
    response.end(page("Kites"));
  });
  const port = await freePort();
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { port, asked, ads: () => asked.filter((one) => one.startsWith(AD)).length, close: () => (server.closeAllConnections(), server.close()) };
}

export default async function check(says) {
  const site = await web();
  try {
    await withApp(async (app) => {
      const main = await reachMain(app);
      app.flags = [`--unsafely-treat-insecure-origin-as-secure=${WORKER.slice(0, -1)}`];
      const lists = join(app.layout.dataDir, "browser", "ads");
      mkdirSync(lists, { recursive: true });
      const shipped = gunzipSync(readFileSync(join(repo, "crates", "shell", "src", "browser", "ads", "quick-fixes.txt.gz")));
      writeFileSync(join(lists, "quick-fixes.txt"), shipped + RULES);
      await app.start();
      await main((electron, port) => electron.session.fromPartition("persist:pages").setProxy({ proxyRules: `http=127.0.0.1:${port}` }), site.port);
      await app.addProject();
      await app.newSession();
      await app.say("hello");
      await app.page.locator(".chat-row").getByText("ok", { exact: true }).waitFor();
      const when = (what, test) => until(what, 8_000, test, 60);
      const is = (what, got, wanted) => JSON.stringify(got) === JSON.stringify(wanted) || fail(`${what}: ${JSON.stringify(got)} and not ${JSON.stringify(wanted)}`);
      const seen = (at) =>
        inPage(main, at, `(() => {
          const shows = (id) => document.getElementById(id).getClientRects().length > 0;
          if (!document.getElementById("card")) return null;
          return { ran: globalThis.adRan === true, ad: shows("ad"), slot: shows("slot"), text: shows("text"), own: document.getElementById("own").naturalWidth > 0, card: shows("card"), script: globalThis.early };
        })()`);
      const inFrame = (at) =>
        main(
          (electron, at, frame) => {
            const own = globalThis.pageAt(at).mainFrame.framesInSubtree.find(({ url }) => url === frame);
            return own?.executeJavaScript(`document.querySelector("p") && [document.querySelector("ins").getClientRects().length, String(globalThis.feresaLooks)].join()`);
          },
          at,
          FRAME,
        );
      const shown = { ran: true, ad: true, slot: true, text: true, own: true, card: true, script: "undefined,undefined" };
      const blocked = { ran: false, ad: false, slot: false, text: true, own: true, card: false, script: "false,true" };
      const becomes = (what, at, wanted) => when(what, async () => JSON.stringify(await seen(at).catch(() => undefined)) === JSON.stringify(wanted)).catch(async () => is(what, await seen(at), wanted));

      const local = `http://127.0.0.1:${site.port}/`;
      await app.visit(local, "Kites");
      await becomes("a dev server's page", local, shown);
      if (site.ads() < 2) fail("the ads were never asked for, so this proves nothing");
      const folder = join(app.root, "page");
      mkdirSync(folder);
      writeFileSync(join(folder, "own.html"), page("Own").replace("/own.svg", "own.svg"));
      writeFileSync(join(folder, "own.svg"), '<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"/>');
      const file = pathToFileURL(join(folder, "own.html")).href;
      await app.visit(file, "Own");
      await becomes("a local file", file, shown);
      // Hiding would come a moment after what it hides.
      await sleep(500);
      for (const at of [local, file]) is(at, await seen(at), shown);
      says("a dev server and a local file keep everything they load");

      const before = site.ads();
      await app.visit(NEWS, "Kites");
      await becomes("a site", NEWS, blocked);
      is("ads asked for", site.ads() - before, 0);
      await when("the ad in a frame to go", async () => (await inFrame(NEWS)) === "0,false");
      await app.page.screenshot({ path: join(target, "ads-blocked.png") });
      says("a site's ads are not loaded and leave no empty space, in a frame of another site too");
      for (const [how, go] of Object.entries({
        "a reload": () => main((electron, at) => globalThis.pageAt(at).reload(), NEWS),
        "a link that leads on": () => inPage(main, NEWS, "location.href = 'http://kites.example/go'; 0"),
        "another site and back": async () => {
          await inPage(main, NEWS, "location.href = 'http://elsewhere.example/'; 0");
          await when("the other site", () => inPage(main, "http://elsewhere.example/", "globalThis.early === 'undefined,undefined' && document.readyState === 'complete'"));
          await inPage(main, "http://elsewhere.example/", `location.href = ${JSON.stringify(NEWS)}; 0`);
        },
      })) {
        await inPage(main, NEWS, "globalThis.was = true");
        await go();
        await when(how, () => inPage(main, NEWS, "globalThis.was === undefined"));
        await becomes(how, NEWS, blocked);
      }
      says("a script from the lists runs before the site's own, also after a reload, a redirect and a visit to another site");

      await app.visit(WORKER, "Worker");
      await when("the site's worker", () => inPage(main, WORKER, "navigator.serviceWorker.controller !== null"));
      for (let visit = 0; visit < 3; visit++) {
        await inPage(main, WORKER, "globalThis.was = true; location.reload(); 0");
        await when("the next visit", () => inPage(main, WORKER, "globalThis.was === undefined"));
        await becomes("a site with a worker", WORKER, blocked);
      }
      await app.page.getByRole("tab", { name: "Kites" }).last().click();
      says("and on a site whose own worker answers for it");

      const button = app.page.getByRole("button", { name: "Site permissions" });
      await button.click();
      const ads = app.page.getByRole("group", { name: "Block ads" });
      await ads.waitFor();
      await app.page.screenshot({ path: join(target, "ads-card.png") });
      await ads.getByRole("button", { name: "Off", exact: true }).click();
      await becomes("the site with its ads", NEWS, shown);
      if (site.ads() === before) fail("no ad was asked for");
      await when("the ad in the frame", async () => (await inFrame(NEWS)) === "1,undefined");
      await app.page.screenshot({ path: join(target, "ads-shown.png") });
      await ads.getByRole("button", { name: "On", exact: true }).click();
      await becomes("the site without them again", NEWS, blocked);
      says("the switch shows a site's ads and takes them away again");
    });
  } finally {
    site.close();
  }
}
