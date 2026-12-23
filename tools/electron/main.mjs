// The main program of a window under test, through Node's own inspector: what no page can see of it.

import { freePort, until } from "../e2e-lib.mjs";

/** Starts `app` with its main program open to `evaluate`. `first` runs in it before any of its own code. */
export async function startWithMain(app, first = "") {
  const port = await freePort();
  app.flags = [`--inspect-brk=127.0.0.1:${port}`];
  const started = app.start();
  started.catch(() => {});
  const [{ webSocketDebuggerUrl }] = await until("the main program", 15_000, async () => (await fetch(`http://127.0.0.1:${port}/json/list`)).json(), 50);
  const socket = new WebSocket(webSocketDebuggerUrl);
  await new Promise((done, failed) => {
    socket.onopen = done;
    socket.onerror = failed;
  });
  const waiting = new Map();
  let paused;
  const isPaused = new Promise((done) => (paused = done));
  socket.onmessage = ({ data }) => {
    const told = JSON.parse(data);
    if (told.method === "Debugger.paused") paused();
    waiting.get(told.id)?.(told);
  };
  socket.onclose = () => {
    for (const answer of waiting.values()) answer({ error: { message: "the main program has ended" } });
  };
  let last = 0;
  const send = (method, params = {}) =>
    new Promise((done, failed) => {
      const id = ++last;
      waiting.set(id, ({ result, error }) => {
        waiting.delete(id);
        if (error || result.exceptionDetails) failed(new Error(error?.message ?? result.exceptionDetails.exception?.description ?? "it failed there"));
        else done(result.result?.value);
      });
      socket.send(JSON.stringify({ id, method, params }));
    });
  /** The value of an expression there, once its promise is kept. `electron` is at hand. */
  const evaluate = (expression, awaitPromise = true) =>
    send("Runtime.evaluate", { expression, awaitPromise, returnByValue: true, includeCommandLineAPI: true });
  await send("Debugger.enable");
  await send("Runtime.runIfWaitingForDebugger");
  await isPaused;
  // No promise is kept while it is paused.
  await evaluate(`globalThis.electron = require("electron"); ${first}; undefined`, false);
  await send("Debugger.resume");
  await send("Debugger.disable");
  await started;
  // Node ends no program while its inspector is in use.
  return Object.assign(evaluate, { letGo: () => socket.close() });
}

/** Ends it as Quit does, with what it saves last. */
export async function quit(app, evaluate) {
  const ended = new Promise((done) => app.window.once("exit", done));
  await app.browser.close().catch(() => {});
  // Its answer is lost when this program is busy until that one has ended, and only the end counts.
  await evaluate("setTimeout(() => electron.app.quit(), 100); undefined").catch(() => {});
  evaluate.letGo();
  await until("the end of the window's program", 10_000, () => Promise.race([ended.then(() => true), new Promise((done) => setTimeout(done, 100))]), 0);
}
