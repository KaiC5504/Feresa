// The main program of a window under test, through Node's own inspector: what no page can see of it.

import { freePort, until } from "../e2e-lib.mjs";
import { inspect } from "./inspector.mjs";

/** Starts `app` with its main program open to `evaluate`. `first` runs in it before any of its own code. */
export async function startWithMain(app, first = "") {
  const port = await freePort();
  app.flags = [`--inspect-brk=127.0.0.1:${port}`];
  const started = app.start();
  started.catch(() => {});
  const [program] = await until("the main program", 15_000, async () => (await fetch(`http://127.0.0.1:${port}/json/list`)).json(), 50);
  let paused;
  const isPaused = new Promise((done) => (paused = done));
  const line = await inspect(program, { heard: (what) => what === "Debugger.paused" && paused(), failsAtEnd: true });
  /** The value of an expression there, once its promise is kept. `electron` is at hand. */
  const evaluate = (expression, awaitPromise = true) => line.run(expression, { awaitPromise, includeCommandLineAPI: true });
  await line.send("Debugger.enable");
  await line.send("Runtime.runIfWaitingForDebugger");
  await isPaused;
  // No promise is kept while it is paused.
  await evaluate(`globalThis.electron = require("electron"); ${first}; undefined`, false);
  await line.send("Debugger.resume");
  await line.send("Debugger.disable");
  await started;
  // Node ends no program while its inspector is in use.
  return Object.assign(evaluate, { letGo: line.close });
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
