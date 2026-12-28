// What the measured apps share: a user profile of their own, the way into their page, and the timing.

import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { join, resolve } from "node:path";

export const repo = resolve(import.meta.dirname, "..", "..");
export const place = join(repo, "target", "bench");
export const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
export const now = () => performance.timeOrigin + performance.now();
export const sorted = (list) => [...list].sort((a, b) => a - b);
export const median = (list) => {
  const all = sorted(list);
  return all.length % 2 ? all[(all.length - 1) / 2] : (all[all.length / 2 - 1] + all[all.length / 2]) / 2;
};
export const share = (list, part) => sorted(list)[Math.max(0, Math.ceil(list.length * part) - 1)];

export async function until(what, ms, attempt, every = 50) {
  const end = now() + ms;
  for (let last; ; await sleep(every)) {
    try {
      const value = await attempt();
      if (value) return value;
    } catch (error) {
      last = error;
    }
    if (now() > end) throw new Error(`waited ${ms} ms for ${what}${last ? `: ${last.message}` : ""}`);
  }
}

export const freePort = () =>
  new Promise((done) => {
    const server = createServer().listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => done(port));
    });
  });

/** The owner's Claude Code, which all of them run. */
export const claudeExe = join(process.env.USERPROFILE, ".local", "bin", "claude.exe");

/** A home folder that holds nothing of the owner's: every app keeps its data, and Claude Code its settings, in it. */
export function home(root, address) {
  const at = (...parts) => {
    const folder = join(root, ...parts);
    mkdirSync(folder, { recursive: true });
    return folder;
  };
  const claude = at("home", ".claude");
  const project = at("Atlas");
  const settings = {
    env: { ANTHROPIC_BASE_URL: address, ANTHROPIC_AUTH_TOKEN: "bench", CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1", DISABLE_AUTOUPDATER: "1" },
    skipDangerousModePermissionPrompt: true,
  };
  // Orca and emdash add hooks of their own to this file.
  const kept = join(claude, "settings.json");
  writeFileSync(kept, JSON.stringify({ ...(existsSync(kept) ? JSON.parse(readFileSync(kept, "utf8")) : {}), ...settings }));
  const state = join(claude, ".claude.json");
  if (!existsSync(state)) {
    const known = { hasTrustDialogAccepted: true, hasCompletedProjectOnboarding: true, allowedTools: [] };
    writeFileSync(state, JSON.stringify({ hasCompletedOnboarding: true, theme: "dark", numStartups: 5, projects: { [project]: known, [project.replaceAll("\\", "/")]: known } }));
  }
  if (!existsSync(join(project, ".git"))) {
    writeFileSync(join(project, "readme.md"), "# Atlas\n");
    for (const args of [["init", "-q", "-b", "main"], ["config", "user.name", "Bench"], ["config", "user.email", "bench@example.com"], ["add", "."], ["commit", "-qm", "First"]])
      if (spawnSync("git", args, { cwd: project }).status !== 0) throw new Error(`git ${args[0]} failed`);
  }
  const env = {};
  for (const [name, value] of Object.entries(process.env)) if (!/^(CLAUDE|ANTHROPIC_|FERESA_|ORCA_|T3|EMDASH_|OPENAI_|CODEX|ELECTRON_|NODE_OPTIONS|NO_COLOR|GIT_)/i.test(name)) env[name] = value;
  Object.assign(env, {
    USERPROFILE: at("home"),
    HOME: at("home"),
    APPDATA: at("home", "AppData", "Roaming"),
    LOCALAPPDATA: at("home", "AppData", "Local"),
    TEMP: at("temp"),
    TMP: at("temp"),
    CLAUDE_CONFIG_DIR: claude,
    // Codex asks Windows for the user's folder, not USERPROFILE, and would run with the owner's own sign-in.
    CODEX_HOME: at("home", ".codex"),
  });
  // The .local\bin of the scratch home is not there, so Claude Code is found on the path.
  return { root, env, project, claude };
}

/** One page of an app over Chromium's own debugging port, without a library's start-up in the timing. */
export class Page {
  #waiting = new Map();
  #next = 0;
  #listeners = [];

  static async open(port, isWanted, ms = 60_000) {
    const target = await until("the page", ms, async () => {
      const all = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      return all.find((one) => one.type === "page" && one.webSocketDebuggerUrl && isWanted(one));
    }, 5);
    const page = new Page();
    page.socket = new WebSocket(target.webSocketDebuggerUrl);
    page.socket.onmessage = ({ data }) => {
      const said = JSON.parse(data);
      if (said.id === undefined) return page.#listeners.forEach((listener) => listener(said));
      const { done, fail } = page.#waiting.get(said.id);
      page.#waiting.delete(said.id);
      if (said.error) fail(new Error(said.error.message));
      else done(said.result);
    };
    page.socket.onclose = () => page.#waiting.forEach(({ fail }) => fail(new Error("the page went")));
    await new Promise((done, fail) => Object.assign(page.socket, { onopen: done, onerror: () => fail(new Error("no page")) }));
    await page.send("Emulation.setFocusEmulationEnabled", { enabled: true });
    return page;
  }

  on(listener) {
    this.#listeners.push(listener);
  }

  send(method, params = {}) {
    return new Promise((done, fail) => {
      const id = ++this.#next;
      this.#waiting.set(id, { done, fail });
      this.socket.send(JSON.stringify({ id, method, params }));
    });
  }

  /** Runs `work(...given)` in the page. */
  async run(work, ...given) {
    const { result, exceptionDetails } = await this.send("Runtime.evaluate", { expression: `(${work})(...${JSON.stringify(given)})`, awaitPromise: true, returnByValue: true });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  }

  async key(key, { code = key, vk = 0, modifiers = 0, text } = {}) {
    const what = { key, code, windowsVirtualKeyCode: vk, modifiers };
    await this.send("Input.dispatchKeyEvent", { type: text ? "keyDown" : "rawKeyDown", ...what, ...(text ? { text } : {}) });
    await this.send("Input.dispatchKeyEvent", { type: "keyUp", ...what });
  }

  enter(modifiers = 0) {
    return this.key("Enter", { vk: 13, modifiers, text: "\r" });
  }

  async clickAt(x, y, button = "left") {
    await this.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
    await this.send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button, clickCount: 1 });
    await this.send("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button, clickCount: 1 });
  }

  /** A real click in the middle of the first element seen that matches `selector`, and `text` where one is given. */
  async click(selector, text, ms = 15_000) {
    const spot = await until(`${selector} ${text ?? ""}`, ms, () => this.run(find, selector, text), 20);
    await this.clickAt(spot.x, spot.y);
    return spot;
  }

  sees(selector, text) {
    return this.run(find, selector, text);
  }

  type(text) {
    return this.send("Input.insertText", { text });
  }

  async picture(path) {
    const { data } = await this.send("Page.captureScreenshot", { format: "png" });
    writeFileSync(path, Buffer.from(data, "base64"));
  }

  close() {
    this.socket.close();
  }
}

/** In the page: where the first element seen that matches is. `text` is part of what it says or is named. */
function find(selector, text) {
  for (const one of document.querySelectorAll(selector)) {
    const box = one.getBoundingClientRect();
    if (box.width === 0 || box.height === 0 || getComputedStyle(one).visibility === "hidden") continue;
    const says = `${one.getAttribute("aria-label") ?? ""} ${one.getAttribute("title") ?? ""} ${one.getAttribute("placeholder") ?? ""} ${one.textContent}`;
    if (text != null && !says.includes(text)) continue;
    return { x: box.x + box.width / 2, y: box.y + box.height / 2, width: box.width, height: box.height, says: says.slice(0, 200) };
  }
  return null;
}

/**
 * In the page: when `selector` first holds `text` on the screen, as wall-clock time. It is looked at once a frame, and
 * the time is taken after the frame that showed it was drawn. `mode` "box" reads what is typed in a field, "says" what
 * elements say, and "gone" waits until no element says it any more.
 */
export function shown(selector, text, mode, ms) {
  const holds = () => {
    let any = false;
    for (const one of document.querySelectorAll(selector)) {
      const box = one.getBoundingClientRect();
      if (box.width === 0 || box.height === 0 || box.bottom <= 0 || box.top >= innerHeight) continue;
      if ((mode === "box" ? (one.value ?? one.textContent) : one.textContent).includes(text)) any = true;
    }
    return mode === "gone" ? !any : any;
  };
  return new Promise((done) => {
    const end = performance.now() + ms;
    const look = () => {
      if (holds()) {
        const channel = new MessageChannel();
        channel.port1.onmessage = () => done(performance.timeOrigin + performance.now());
        channel.port2.postMessage(0);
      } else if (performance.now() > end) done(null);
      else requestAnimationFrame(look);
    };
    requestAnimationFrame(look);
  });
}
