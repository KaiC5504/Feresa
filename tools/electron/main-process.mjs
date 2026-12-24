// Runs code in the main process of the app under test, over Node's own inspector.

import { freePort, until } from "../e2e-lib.mjs";

/** To be called before `app.start()`. What it returns runs `work(electron, ...args)` there, once the app is up. */
export async function reachMain(app, within = 10_000) {
  const port = await freePort();
  const spawn = app.spawn.bind(app);
  app.spawn = (env, args = []) => spawn(env, [...args, `--inspect=127.0.0.1:${port}`]);
  let line;
  let last = 0;
  const waiting = new Map();
  const connect = async () => {
    const [{ webSocketDebuggerUrl }] = await until("the main process", 15_000, async () => (await fetch(`http://127.0.0.1:${port}/json`)).json());
    line = new WebSocket(webSocketDebuggerUrl);
    await new Promise((resolve, reject) => {
      line.onopen = resolve;
      line.onerror = reject;
    });
    line.onmessage = ({ data }) => {
      const { id, result, error } = JSON.parse(data);
      waiting.get(id)?.(error ? { exceptionDetails: { text: error.message } } : result);
      waiting.delete(id);
    };
  };
  const run = async (work, ...args) => {
    if (line === undefined) {
      await connect();
      await run((electron) => {
        const isAt = (part) => (one) => one.getURL().includes(part) && !one.getURL().startsWith("feresa:");
        globalThis.pageAt = (part) => {
          const all = electron.webContents.getAllWebContents();
          return all.find((one) => one.getURL() === part) ?? all.find(isAt(part));
        };
      });
    }
    const id = ++last;
    const expression = `(${work})(process.mainModule.require("electron"), ...${JSON.stringify(args)})`;
    const answered = new Promise((resolve, reject) => {
      waiting.set(id, resolve);
      // A page with a question open answers nothing.
      setTimeout(() => reject(new Error(`the main process did not answer ${work} ${JSON.stringify(args)}`)), within).unref();
    });
    line.send(JSON.stringify({ id, method: "Runtime.evaluate", params: { expression, awaitPromise: true, returnByValue: true } }));
    const { result, exceptionDetails } = await answered;
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  };
  return run;
}

/** Runs a script in the page at an address that contains `part`. */
export const inPage = (main, part, script, gesture = false) =>
  main(
    (electron, part, script, gesture) => {
      const page = globalThis.pageAt(part);
      if (page === undefined) throw new Error(`no page is at ${part}`);
      return page.executeJavaScript(script, gesture);
    },
    part,
    script,
    gesture,
  );

/** A real click on an element of that page. */
export async function press(main, part, selector, { button = "left", modifiers = [] } = {}) {
  const at = await inPage(main, part, `(() => { const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return { x: Math.round(r.x + r.width / 2), y: Math.round(r.y + r.height / 2) }; })()`);
  await main(
    (electron, part, at, button, modifiers) => {
      const page = globalThis.pageAt(part);
      for (const type of ["mouseMove", "mouseDown", "mouseUp"]) page.sendInputEvent({ type, ...at, button, modifiers, clickCount: 1 });
    },
    part,
    at,
    button,
    modifiers,
  );
}

export const key = (main, part, keyCode, modifiers = []) =>
  main(
    (electron, part, keyCode, modifiers) => {
      const page = globalThis.pageAt(part);
      for (const type of ["keyDown", "keyUp"]) page.sendInputEvent({ type, keyCode, modifiers });
    },
    part,
    keyCode,
    modifiers,
  );
