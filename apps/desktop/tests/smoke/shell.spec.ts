import { type ChildProcess, execFileSync, spawn, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { build, type Rolldown } from "vite";
import { afterAll, beforeAll, expect, it } from "vitest";

const desktop = resolve(import.meta.dirname, "../..");
const workspace = resolve(desktop, "../..");
const appExe = join(workspace, "target", "debug", "feresa.exe");

type Tauri = { __TAURI_INTERNALS__: { invoke(cmd: string, args?: object): Promise<unknown> } };

let dataDir: string;
let backupDir: string;
let probeDir: string;
let app: ChildProcess | undefined;
let browser: Browser | undefined;
let page: Page;
let launchedAt: number;

/** Through the shell, since npm is a .cmd script. */
function run(commandLine: string, cwd: string) {
  const done = spawnSync(commandLine, { cwd, shell: true, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (done.status !== 0) throw new Error(`${commandLine} failed:\n${(done.stdout + done.stderr).slice(-4000)}`);
}

function freePort(): Promise<number> {
  return new Promise((resolvePort, reject) => {
    const server = createServer();
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      server.close(() => resolvePort(typeof address === "object" && address !== null ? address.port : 0));
    });
  });
}

async function until<T>(what: string, ms: number, attempt: () => Promise<T | undefined>): Promise<T> {
  const deadline = Date.now() + ms;
  for (;;) {
    const value = await attempt().catch(() => undefined);
    if (value !== undefined) return value;
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 50));
  }
}

/** ws.ts and host.ts as one script, so the test drives the real connection inside the app's page. */
async function probeScript(): Promise<string> {
  const entry = join(probeDir, "probe.ts");
  const src = join(desktop, "src").replaceAll("\\", "/");
  writeFileSync(
    entry,
    `export { createWsConnection } from "${src}/client/ws.ts";\nexport { detectHost } from "${src}/shell/host.ts";\n`,
  );
  const output = (await build({
    root: desktop,
    configFile: false,
    logLevel: "silent",
    build: { write: false, minify: false, lib: { entry, name: "FeresaSmoke", formats: ["iife"], fileName: "probe" } },
  })) as Rolldown.RolldownOutput | Rolldown.RolldownOutput[];
  const first = Array.isArray(output) ? output[0]! : output;
  const chunk = first.output.find((file) => file.type === "chunk");
  if (chunk === undefined) throw new Error("the probe bundle has no script");
  return chunk.code;
}

function running(image: string): boolean {
  const list = execFileSync("tasklist", ["/FI", `IMAGENAME eq ${image}`, "/NH"], { encoding: "utf8" });
  return list.toLowerCase().includes(image.toLowerCase());
}

function processesUsing(folder: string): number[] {
  // Leaves out this PowerShell itself, whose own command line names the folder.
  const script = `Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -ne $PID -and $_.CommandLine -like '*${folder}*' } | ForEach-Object { $_.ProcessId }`;
  const out = execFileSync("powershell", ["-NoProfile", "-Command", script], { encoding: "utf8" });
  return out.split(/\s+/).filter(Boolean).map(Number);
}

function kill(pid: number) {
  spawnSync("taskkill", ["/PID", String(pid), "/F"]);
}

/** The image name of the running process with this pid, or undefined if none runs. */
function imageOf(pid: number): string | undefined {
  const row = execFileSync("tasklist", ["/FI", `PID eq ${pid}`, "/NH", "/FO", "CSV"], { encoding: "utf8" });
  const [image, listed] = row.trim().split(",").map((cell) => cell.replaceAll('"', ""));
  return listed === String(pid) ? image : undefined;
}

function closeTheWindow(): Promise<unknown> {
  return page
    .evaluate(() => (window as unknown as Tauri).__TAURI_INTERNALS__.invoke("plugin:window|close", { label: "main" }))
    .catch(() => {});
}

/** Quit as the tray's Quit ends in the page: the core is asked to stop, then the shell exits. */
function quitThroughThePage(): Promise<unknown> {
  return page
    .evaluate(async () => {
      type Probe = {
        detectHost(): { coreEndpoint(): Promise<{ port: number; token: string }> } | undefined;
        createWsConnection(
          endpoint: () => Promise<{ port: number; token: string }>,
          client: string,
        ): { request(method: string, params: object): Promise<unknown>; close(): void };
      };
      const probe = (window as unknown as { FeresaSmoke: Probe }).FeresaSmoke;
      const host = probe.detectHost()!;
      const ws = probe.createWsConnection(() => host.coreEndpoint(), "smoke");
      await ws.request("core.shutdown", {});
      ws.close();
      // The page goes with the shell, so this call may never answer.
      void (window as unknown as Tauri).__TAURI_INTERNALS__.invoke("exit_app");
    })
    .catch(() => {});
}

beforeAll(async () => {
  // The single-instance plugin would hand this launch to a running dev app and bring it forward.
  if (running("feresa.exe")) throw new Error("close the running Feresa Dev app before the smoke test");
  run("npm run tauri build -- --debug --no-bundle", desktop);
  run("cargo build -p feresa-core", workspace);

  dataDir = mkdtempSync(join(tmpdir(), "feresa-smoke-"));
  // Else the core backs up beside the data folder, and that folder would stay behind in temp.
  backupDir = mkdtempSync(join(tmpdir(), "feresa-smoke-backups-"));
  probeDir = mkdtempSync(join(tmpdir(), "feresa-probe-"));
  const probe = await probeScript();
  const debugPort = await freePort();

  launchedAt = Date.now();
  app = spawn(appExe, [], {
    env: {
      ...process.env,
      FERESA_DATA_DIR: dataDir,
      FERESA_BACKUP_DIR: backupDir,
      FERESA_NO_FOCUS: "1",
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${debugPort}`,
    },
    stdio: "ignore",
  });
  browser = await until("the page's debugging port", 30_000, async () => {
    const answer = await fetch(`http://127.0.0.1:${debugPort}/json/version`);
    return answer.ok ? chromium.connectOverCDP(`http://127.0.0.1:${debugPort}`) : undefined;
  });
  page = await until("the app's page", 30_000, async () =>
    browser!
      .contexts()
      .flatMap((context) => context.pages())
      .find((p) => p.url().startsWith("http://tauri.localhost")),
  );
  await page.waitForFunction(() => (document.getElementById("root")?.childElementCount ?? 0) > 0);
  await page.evaluate(probe);
}, 900_000);

afterAll(async () => {
  try {
    if (page !== undefined && app?.exitCode === null) await quitThroughThePage();
  } finally {
    await browser?.close().catch(() => {});
    if (app !== undefined && app.exitCode === null) {
      const exited = new Promise((r) => app!.once("exit", r));
      await Promise.race([exited, new Promise((r) => setTimeout(r, 10_000))]);
      if (app.exitCode === null) app.kill();
    }
    if (dataDir !== undefined) {
      const instance = join(dataDir, "core.json");
      if (existsSync(instance)) kill((JSON.parse(readFileSync(instance, "utf8")) as { pid: number }).pid);
      // The webview's own processes end with the app; anything still holding the folder goes.
      await until("the app's processes to end", 10_000, async () => (processesUsing(dataDir).length ? undefined : true)).catch(
        () => processesUsing(dataDir).forEach(kill),
      );
      rmSync(dataDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    }
    if (backupDir !== undefined) rmSync(backupDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    if (probeDir !== undefined) rmSync(probeDir, { recursive: true, force: true });
  }
}, 60_000);

it("opens a frameless window that reaches the core", async () => {
  const shown = await page.evaluate(async () => {
    const tauri = (window as unknown as Tauri).__TAURI_INTERNALS__;
    const invoke = (cmd: string, args: object) => tauri.invoke(cmd, args);
    return {
      visible: await invoke("plugin:window|is_visible", { label: "main" }),
      decorated: await invoke("plugin:window|is_decorated", { label: "main" }),
      focused: await invoke("plugin:window|is_focused", { label: "main" }),
    };
  });
  expect(shown).toEqual({ visible: true, decorated: false, focused: false });

  const connection = await page.evaluate(async () => {
    type Probe = {
      detectHost(): { coreEndpoint(): Promise<{ port: number; token: string }> } | undefined;
      createWsConnection(
        endpoint: () => Promise<{ port: number; token: string }>,
        client: string,
      ): { request(method: string, params: object): Promise<unknown>; state(): string; close(): void };
    };
    const probe = (window as unknown as { FeresaSmoke: Probe }).FeresaSmoke;
    const host = probe.detectHost();
    if (host === undefined) return { state: "no host", projects: undefined };
    const ws = probe.createWsConnection(() => host.coreEndpoint(), "smoke");
    const projects = await ws.request("project.list", {});
    const state = ws.state();
    ws.close();
    return { state, projects };
  });
  expect(connection).toEqual({ state: "open", projects: [] });

  const firstPaint = await page.evaluate(() => {
    const painted = performance.getEntriesByName("feresa-first-paint")[0];
    return painted === undefined ? undefined : performance.timeOrigin + painted.startTime;
  });
  expect(firstPaint).toBeDefined();
  console.log(`launch to first paint (fresh webview profile): ${Math.round(firstPaint! - launchedAt)} ms`);
});

it("hides the window on close and quits through core.shutdown and exit_app", async () => {
  const { pid } = JSON.parse(readFileSync(join(dataDir, "core.json"), "utf8")) as { pid: number };
  expect(imageOf(pid)).toBe("feresa-core.exe");

  // Closing the window only hides it: the shell stays in the tray for notifications.
  await closeTheWindow();
  const visible = await until("the window to hide", 10_000, async () => {
    const shown = await page.evaluate(() =>
      (window as unknown as Tauri).__TAURI_INTERNALS__.invoke("plugin:window|is_visible", { label: "main" }),
    );
    return shown === false ? shown : undefined;
  });
  expect(visible).toBe(false);
  expect(app!.exitCode).toBeNull();
  expect(imageOf(pid)).toBe("feresa-core.exe");

  const exited = new Promise((r) => app!.once("exit", r));
  await quitThroughThePage();
  await Promise.race([exited, new Promise((r) => setTimeout(r, 10_000))]);
  expect(app!.exitCode).not.toBeNull();
  await until("the core to stop", 10_000, async () => (imageOf(pid) === undefined ? true : undefined));
  expect(existsSync(join(dataDir, "core.json"))).toBe(false);
}, 40_000);
