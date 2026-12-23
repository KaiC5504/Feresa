// Pages for the checks of the browser: a small shop with something of everything, and what the
// window's own shell does and tells of a page, asked from the interface as the interface asks it.

import { createServer } from "node:http";
import { freePort, sleep, until } from "../e2e-lib.mjs";
import { fail } from "./app.mjs";

export const SECRET = "0123456789abcdef01";

const shop = (elsewhere) => `<!doctype html><title>Shop</title><style>#cover{position:fixed;left:0;top:0;width:300px;height:60px;background:#ccc}</style>
<script>console.log("from the start", {a: 1}); fetch("/shop-data"); fetch("http://127.0.0.1:1/refused").catch(() => 0); document.cookie = "secret=1"; document.cookie = "session=${SECRET}";</script>
<div id=cover style="display:none">Cookies? <button onclick="cover.remove()">Fine</button></div>
<h1>Shop</h1><p>Read <a href="/next">the <b>terms</b></a> first.</p><p style="display:none">never shown</p>
<button id=add onclick="out.textContent = 'added ' + ++n + ' ' + event.isTrusted">Add</button>
<button onclick="setTimeout(() => out.textContent = 'came late', 700)">Later</button>
<button onclick="alert('hello'); out.textContent = 'alerted'">Alert</button>
<button onclick="out.textContent = 'sure ' + confirm('Really?')">Confirm</button>
<button onclick="file.click()">Upload</button><button onclick="window.open('/popup')">Pop</button>
<form action="/sent"><label>Name <input id=name name=name></label><input id=pass type=password aria-label=Secret value=hunter2>
<input type=date id=day aria-label=Day><input id=file type=file style="display:none"><textarea id=notes aria-label=Notes>old</textarea>
<select id=size aria-label=Size><option>Small<option>Large</select><select id=sure aria-label=Sure onchange="out.textContent = 'chose ' + confirm('All?')"><option>No<option>Yes</select>
<label><input id=agree type=checkbox style="opacity:0;position:absolute">Agree</label><button>Send</button></form>
<div id=edit contenteditable aria-label=Editor>draft</div>
<table><tr><td>Tea<td>3</tr><tr><td>Rice<td>5</tr></table>
<iframe id=own title=Inner srcdoc="<button onclick='parent.out.textContent=&quot;inner&quot;'>Inside</button>"></iframe>
<iframe id=form title=Form srcdoc="<input aria-label=Deep>"></iframe>
<iframe id=away title=Away src="${elsewhere}/away" width=300 height=60></iframe>
<p id=out>nothing yet</p><div style="height:3000px"></div><button id=low onclick="out.textContent='low'">Low</button><script>let n = 0; addEventListener("message", ({ data }) => out.textContent = data)</script>`;

const AWAY = `<!doctype html><body style="margin:0"><input id=f style="width:290px;height:50px" oninput="parent.postMessage('away has ' + f.value, '*')">`;

/** The same server has two names, `127.0.0.1` and `localhost`, so two sites. */
export async function serveShop() {
  const port = await freePort();
  const server = createServer((request, response) => {
    const html = (text) => {
      response.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      response.end(text);
    };
    const { pathname } = new URL(request.url, "http://localhost");
    if (pathname === "/shop") return html(shop(`http://localhost:${port}`));
    if (pathname === "/away") return html(AWAY);
    if (pathname === "/echo") return html(`cookies: ${request.headers.cookie ?? ""}`);
    if (pathname === "/shop-data" || pathname === "/late") return html("data");
    html(`<!doctype html><title>${pathname.slice(1)}</title><h1>${pathname.slice(1)}</h1><input id=own aria-label=Own>`);
  });
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { at: (path) => `http://127.0.0.1:${port}/${path}`, close: () => server.close() };
}

export function has(text, ...parts) {
  for (const part of parts) if (!text.includes(part)) fail(`"${part}" is not in:\n${text}`);
  return text;
}

export function same(what, found, wanted) {
  if (JSON.stringify(found) !== JSON.stringify(wanted)) fail(`${what}: ${JSON.stringify(found)}, not ${JSON.stringify(wanted)}`);
}

/** Opens a chat, which page tabs stand beside, and keeps what the shell tells from then on. */
export async function begin(app, flags) {
  await app.start(flags);
  await app.addProject();
  await app.newSession();
  await app.say("say hello");
  await app.page.locator(".chat-row").filter({ hasText: "hello" }).nth(1).waitFor({ timeout: 20_000 });
  await app.page.getByRole("button", { name: "Stop", exact: true }).waitFor({ state: "hidden" });
  await sleep(500);
  await app.page.evaluate(() => {
    window.told = [];
    for (const event of ["state", "picture", "tool", "opened", "closed"])
      feresaShell.listen(`feresa://browser/${event}`, (what) => window.told.push({ event, what }));
  });
}

/** Runs an expression in the window's own program, which was started with `--inspect=port`. */
export async function inProgram(port, expression) {
  const [{ webSocketDebuggerUrl }] = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const line = new WebSocket(webSocketDebuggerUrl);
  await new Promise((done, failed) => Object.assign(line, { onopen: done, onerror: failed }));
  const answer = new Promise((done) => (line.onmessage = ({ data }) => done(JSON.parse(data))));
  line.send(JSON.stringify({ id: 1, method: "Runtime.evaluate", params: { expression, awaitPromise: true, returnByValue: true } }));
  const { result } = await answer;
  line.close();
  if (result.exceptionDetails) fail(result.exceptionDetails.exception?.description ?? "the program failed");
  return result.result.value;
}

export class WebPage {
  static async open(app, address, title) {
    const before = (await WebPage.states(app)).map(({ id }) => id);
    await app.visit(address, title);
    // The tab may show the address already.
    const made = await until(`${address} loaded`, 15_000, async () => (await WebPage.states(app)).find(({ id, loading, url }) => !before.includes(id) && !loading && url !== "about:blank" && url !== ""), 50);
    return new WebPage(app, made.id);
  }

  /** The last word of every page. */
  static states(app) {
    return app.page.evaluate(() => [...new Map(window.told.filter(({ event }) => event === "state").map(({ what }) => [what.id, what])).values()]);
  }

  constructor(app, id) {
    this.app = app;
    this.id = id;
  }

  invoke(command, args = {}) {
    return this.app.page.evaluate(
      ([command, args]) => feresaShell.invoke(command, args).catch((why) => Promise.reject(new Error(why))),
      [command, { id: this.id, ...args }],
    );
  }

  told(event) {
    return this.app.page.evaluate(
      ([event, id]) => window.told.filter((one) => one.event === event && (one.what === id || (one.what.page ?? one.what.id) === id)).map(({ what }) => what),
      [event, this.id],
    );
  }

  async state() {
    return (await WebPage.states(this.app)).find(({ id }) => id === this.id);
  }

  async tools(event) {
    return (await this.told("tool")).filter((one) => one.event === event).map(({ told }) => told);
  }

  /** In the page's own world, as its console would. */
  async run(expression) {
    const answer = await this.invoke("browser_tool", { method: "Runtime.evaluate", params: { expression, returnByValue: true, awaitPromise: true } });
    if (answer.exceptionDetails) fail(`${expression}: ${answer.exceptionDetails.exception?.description}`);
    return answer.result.value;
  }

  use(task) {
    return this.invoke("browser_use", { task });
  }

  async does(task) {
    return (await this.use(task)).text;
  }

  async fails(task) {
    const done = await this.use(task).catch((error) => ({ error }));
    return done.error?.message ?? fail(`${JSON.stringify(task)} did not fail: ${done.text}`);
  }

  act(action, at, text) {
    return this.does({ tool: "act", action, ...(at === undefined ? {} : { at }), ...(text === undefined ? {} : { text }) });
  }

  /** The ref of the thing that is listed like this. */
  async find(what) {
    const all = await this.does({ tool: "read" });
    const end = all.indexOf(` ${what}`);
    if (end < 0) fail(`no ${what} in ${all}`);
    return all.slice(all.lastIndexOf("[", end) + 1, end);
  }

  async clicks(what, text) {
    return this.act("click", await this.find(what), text);
  }

  rest() {
    return this.invoke("browser_rest");
  }

  /** As the interface does before Claude's first use of a page out of view. The boxes stand in the order the pages were made. */
  async live(nth) {
    await this.app.page.evaluate((nth) => document.querySelectorAll(".web-page")[nth].classList.add("is-live"), nth);
    await sleep(300);
  }

  until(what, test, within = 10_000) {
    return until(what, within, test, 50);
  }
}
