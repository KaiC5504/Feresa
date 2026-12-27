import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { preview, type PreviewServer } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const SCALES = [1, 1.25, 1.5, 1.75];
const WIDTH = 1440;
const HEIGHT = 900;
const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");

let server: PreviewServer;
let browser: Browser;
let url: string;

type Audit = {
  box: { left: number; top: number; width: number; height: number };
  /** The centre of the island the box sits in, read in the same layout as the box. */
  island: { x: number; y: number };
  texts: string[];
  clipped: string[];
  contrast: { text: string; ratio: number }[];
  offCentre: { label: string; dx: number; dy: number }[];
};

/**
 * Runs in the page. For every text shown inside `selector`: whether it is cut off, and its contrast
 * against what is really painted under it (translucent fills composited down to the first opaque one).
 */
function audit(selector: string): Audit | undefined {
  const target = document.querySelector<HTMLElement>(selector);
  if (target === null) return undefined;
  type Rgba = { r: number; g: number; b: number; a: number };
  const parse = (css: string): Rgba => {
    const v = (css.match(/[\d.]+/g) ?? []).map(Number);
    return { r: v[0] ?? 0, g: v[1] ?? 0, b: v[2] ?? 0, a: v[3] ?? 1 };
  };
  const over = (top: Rgba, under: Rgba): Rgba => ({
    r: top.r * top.a + under.r * (1 - top.a),
    g: top.g * top.a + under.g * (1 - top.a),
    b: top.b * top.a + under.b * (1 - top.a),
    a: 1,
  });
  const backdrop = (el: Element): Rgba => {
    const layers: Rgba[] = [];
    for (let at: Element | null = el; at; at = at.parentElement) {
      const fill = parse(getComputedStyle(at).backgroundColor);
      if (fill.a > 0) layers.push(fill);
      if (fill.a >= 1) break;
    }
    return layers.reverse().reduce((under, layer) => over(layer, under), { r: 0, g: 0, b: 0, a: 1 });
  };
  const luminance = (c: Rgba) => {
    const [r, g, b] = [c.r, c.g, c.b].map((v) => {
      const s = v / 255;
      return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
  };
  const ratio = (a: Rgba, b: Rgba) => {
    const [light, dark] = [luminance(a), luminance(b)].sort((x, y) => y - x);
    return (light! + 0.05) / (dark! + 0.05);
  };
  const shown = (el: Element) => el.getClientRects().length > 0 && getComputedStyle(el).visibility !== "hidden";
  const texts = [target, ...target.querySelectorAll("*")].filter(
    (el) => shown(el) && [...el.childNodes].some((n) => n.nodeType === Node.TEXT_NODE && n.textContent?.trim()),
  );
  const box = target.getBoundingClientRect();
  // Read with the box rather than in a call after it: the island widens while the right panel eases shut
  // after its session goes, and on a busy PC the next call can come frames later.
  const island = document.querySelector(".app-chat")!.getBoundingClientRect();
  return {
    box: { left: box.left, top: box.top, width: box.width, height: box.height },
    island: { x: island.left + island.width / 2, y: island.top + island.height / 2 },
    texts: texts.map((el) => el.textContent!.trim()),
    clipped: texts
      .filter((el) => el.scrollWidth > el.clientWidth + 1 && !el.hasAttribute("data-truncate"))
      .map((el) => `${el.tagName.toLowerCase()}.${el.className}: ${el.textContent}`),
    contrast: texts.map((el) => {
      const under = backdrop(el);
      return {
        text: el.textContent!.trim().slice(0, 48),
        ratio: ratio(over(parse(getComputedStyle(el).color), under), under),
      };
    }),
    offCentre: [...target.querySelectorAll("button.btn")].map((el) => {
      const outer = el.getBoundingClientRect();
      const range = document.createRange();
      range.selectNodeContents(el);
      const label = range.getBoundingClientRect();
      return {
        label: el.textContent ?? "",
        dx: Math.abs(label.left + label.width / 2 - (outer.left + outer.width / 2)),
        dy: Math.abs(label.top + label.height / 2 - (outer.top + outer.height / 2)),
      };
    }),
  };
}

function expectReadable(result: Audit | undefined, what: string): Audit {
  expect(result, `${what} is shown`).toBeDefined();
  const found = result!;
  expect(found.texts.length, `${what} has text`).toBeGreaterThan(0);
  expect(found.clipped, `${what} clips nothing`).toEqual([]);
  for (const { text, ratio } of found.contrast) expect(ratio, `${what}: "${text}"`).toBeGreaterThanOrEqual(4.5);
  for (const { label, dx, dy } of found.offCentre) {
    expect(dx, `${what}: ${label} across`).toBeLessThanOrEqual(0.5);
    expect(dy, `${what}: ${label} down`).toBeLessThanOrEqual(0.5);
  }
  expect(found.box.left).toBeGreaterThanOrEqual(0);
  expect(found.box.top).toBeGreaterThanOrEqual(0);
  expect(found.box.left + found.box.width).toBeLessThanOrEqual(WIDTH);
  expect(found.box.top + found.box.height).toBeLessThanOrEqual(HEIGHT);
  return found;
}

beforeAll(async () => {
  server = await preview({ root, logLevel: "silent", preview: { host: "127.0.0.1", port: 0 } });
  url = server.resolvedUrls?.local[0] ?? "";
  // Headless: no window is shown, and every press below is an event dispatched inside the page.
  browser = await chromium.launch({ channel: "chrome", headless: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  mkdirSync(shots, { recursive: true });
});

afterAll(async () => {
  await browser?.close();
  await server?.close();
});

describe.each(SCALES)("flows at display scale %s", (scale) => {
  let page: Page;

  const click = (selector: string, text?: string) =>
    page.evaluate(
      ([selector, text]) => {
        const all = [...document.querySelectorAll<HTMLElement>(selector)];
        const el = text === undefined ? all[0] : all.find((e) => e.textContent?.trim() === text);
        if (el === undefined) throw new Error(`nothing to click: ${selector} ${text ?? ""}`);
        el.click();
      },
      [selector, text] as const,
    );
  const press = (selector: string, key: string) =>
    page.evaluate(
      ([selector, key]) => {
        const el = document.querySelector(selector) ?? document.activeElement ?? document.body;
        el.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
      },
      [selector, key] as const,
    );
  const fake = <T>(run: string) => page.evaluate(run) as Promise<T>;
  const shot = (name: string) => page.screenshot({ path: join(shots, `${name}@${scale}x.png`) });

  beforeAll(async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    page = await context.newPage();
    await page.goto(url);
    await page.locator(".sidebar-row").first().waitFor();
    await page.locator('[role="tab"]').first().waitFor();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
  });

  afterAll(async () => {
    await page.context().close();
  });

  it("shows the session menu inside the window, readable", async () => {
    await page.evaluate(() => {
      const row = [...document.querySelectorAll(".sidebar-row")].find((r) =>
        r.textContent?.includes("Windows toast when done"),
      )!;
      const box = row.getBoundingClientRect();
      row.dispatchEvent(
        new MouseEvent("contextmenu", {
          bubbles: true,
          cancelable: true,
          clientX: box.left + 40,
          clientY: box.top + 20,
        }),
      );
    });
    await page.locator(".menu").waitFor();
    const menu = expectReadable(await page.evaluate(audit, ".menu"), "session menu");
    expect(menu.texts).toEqual(["Move to…", "Rename", "Pin", "Delete session"]);
    await shot("menu-session");
    await press(".menu", "Escape");
    expect(await page.locator(".menu").count()).toBe(0);
  });

  it("offers closed chats from the add button, readable", async () => {
    await click('[aria-label="Close Codex"]');
    await click('[aria-label="New tab"]');
    await page.locator(".menu").waitFor();
    const menu = expectReadable(await page.evaluate(audit, ".menu"), "new tab menu");
    const groups = ["New", "Devices", "Closed"];
    expect(menu.texts).toEqual([...groups, "Chat", "Terminal", "Browser"]);
    await shot("menu-new-tab");
    const inGroup = async (name: string) => {
      await page.getByRole("menuitem", { name, exact: true }).hover();
      const { box, texts } = expectReadable(await page.evaluate(audit, ".menu"), `new tab menu, ${name}`);
      expect(box, "always the same size").toEqual(menu.box);
      return texts.slice(groups.length);
    };
    expect(await inGroup("Devices")).toEqual(["Screen", "Laptop", "Mac mini", "SSH", "vps", "backup-box", "media-box"]);
    await shot("menu-new-tab-devices");
    expect(await inGroup("Closed")).toEqual(["Codex"]);
    await click(".menu-item", "Codex");
    expect(await page.locator('[role="tab"]').count()).toBe(2);
  });

  it("asks before deleting, centred and readable, with the focus inside", async () => {
    for (const item of ["Delete session", "Rename"]) {
      await page.evaluate(() => {
        const row = [...document.querySelectorAll(".sidebar-row")].find((r) =>
          r.textContent?.includes("Windows toast when done"),
        )!;
        row.dispatchEvent(
          new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 120, clientY: 300 }),
        );
      });
      await click(".menu-item", item);
      await page.locator(".dialog").waitFor();
      const dialog = expectReadable(await page.evaluate(audit, ".dialog"), `${item} dialog`);
      expect(Math.abs(dialog.box.left + dialog.box.width / 2 - WIDTH / 2), "centred across").toBeLessThanOrEqual(0.5);
      expect(Math.abs(dialog.box.top + dialog.box.height / 2 - HEIGHT / 2), "centred down").toBeLessThanOrEqual(0.5);
      expect(await page.evaluate(() => document.querySelector(".dialog")!.contains(document.activeElement))).toBe(true);
      if (item === "Delete session") {
        expect(dialog.texts).toContain("Its chats and its worktree folder are removed.");
        await shot("dialog-delete");
      }
      await click(".dialog .btn", "Cancel");
      expect(await page.locator(".dialog").count()).toBe(0);
    }
  });

  it("keeps the delete dialog's buttons in place while the size of the temp files loads", async () => {
    await page.evaluate(() => {
      const w = window as unknown as {
        feresaFake: { request(name: string, params: unknown): Promise<unknown> };
        answer: Record<string, () => void>;
        putBack(): void;
      };
      const request = w.feresaFake.request;
      const path = "D:\\Temp\\toast";
      const answers: Record<string, (given: object) => unknown> = {
        "session.delete_check": (given) => ({
          ...given,
          made: [{ path, kind: "temp", uncommitted: 0, unbranched: 0 }],
        }),
        "session.made_sizes": () => [{ path, bytes: 671_088_640 }],
      };
      w.answer = {};
      w.putBack = () => (w.feresaFake.request = request);
      w.feresaFake.request = async (name, params) => {
        const given = (await request.call(w.feresaFake, name, params)) as object;
        const change = answers[name];
        if (change === undefined) return given;
        await new Promise<void>((resolve) => (w.answer[name] = resolve));
        return change(given);
      };
      const row = [...document.querySelectorAll(".sidebar-row")].find((r) =>
        r.textContent?.includes("Windows toast when done"),
      )!;
      row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 120, clientY: 300 }));
    });
    await click(".menu-item", "Delete session");
    await page.locator(".dialog").waitFor();
    const place = () =>
      page.evaluate(() =>
        [...document.querySelectorAll(".dialog, .dialog-actions .btn, .dialog-made li")].map((el) => {
          const box = el.getBoundingClientRect();
          return [box.left, box.top, box.width, box.height].map((v) => Math.round(v * 100) / 100);
        }),
      );
    const button = page.locator(".dialog-danger .btn");
    const opened = await place();
    expect(opened).toHaveLength(4);
    expect(await button.isDisabled()).toBe(true);
    await shot("dialog-delete-counting");
    await page.waitForFunction(() => "session.made_sizes" in (window as unknown as { answer: object }).answer);
    await fake('window.answer["session.delete_check"]()');
    expect(await place()).toEqual(opened);
    expect(await button.isDisabled()).toBe(true);
    await fake('window.answer["session.made_sizes"]()');
    await page.locator('.dialog [aria-label="640 MB"]').waitFor();
    await page.evaluate(() =>
      Promise.all(
        document
          .querySelector(".dialog")!
          .getAnimations({ subtree: true })
          .map((a) => a.finished),
      ),
    );
    expect(await place()).toEqual(opened);
    expect(await button.isDisabled()).toBe(false);
    await shot("dialog-delete-counted");
    await fake("window.putBack()");
    await click(".dialog .btn", "Cancel");
  });

  it("shows the reconnecting banner centred over the chat while the core is away", async () => {
    await fake('window.feresaFake.setState("connecting")');
    await page.locator(".banner").waitFor();
    const banner = expectReadable(await page.evaluate(audit, ".banner"), "banner");
    expect(banner.texts).toEqual(["Reconnecting to Feresa's core"]);
    expect(Math.abs(banner.box.left + banner.box.width / 2 - banner.island.x)).toBeLessThanOrEqual(0.5);
    await shot("banner");
    await fake('window.feresaFake.setState("open")');
    await page.waitForFunction(() => document.querySelector(".banner") === null);
  });

  it("invites a first session in a project with none, centred and readable", async () => {
    await fake(`(async () => {
      const sessions = await window.feresaFake.request("session.list", { project_id: "feresa" });
      for (const s of sessions) await window.feresaFake.request("session.delete", { session_id: s.id });
    })()`);
    await page.getByText("No sessions in Feresa yet").waitFor();
    const empty = expectReadable(await page.evaluate(audit, ".empty-box"), "empty project");
    expect(Math.abs(empty.box.left + empty.box.width / 2 - empty.island.x)).toBeLessThanOrEqual(0.5);
    expect(Math.abs(empty.box.top + empty.box.height / 2 - empty.island.y)).toBeLessThanOrEqual(0.5);
    await shot("empty-project");
  });

  it("with no project at all, holds one invitation to add a folder", async () => {
    await fake(`(async () => {
      for (const p of await window.feresaFake.request("project.list", {}))
        await window.feresaFake.request("project.remove", { project_id: p.id });
    })()`);
    await page.getByText("Add a project to start").waitFor();
    const empty = expectReadable(await page.evaluate(audit, ".empty-box"), "no projects");
    expect(empty.texts).toContain("Add a project folder");
    expect(Math.abs(empty.box.left + empty.box.width / 2 - empty.island.x)).toBeLessThanOrEqual(0.5);
    expect(Math.abs(empty.box.top + empty.box.height / 2 - empty.island.y)).toBeLessThanOrEqual(0.5);
    expect(
      await page.evaluate(
        () =>
          [...document.querySelectorAll("button")].filter((b) => b.textContent?.trim() === "Add a project folder")
            .length,
      ),
    ).toBe(1);
    await shot("empty-start");
  });
});
