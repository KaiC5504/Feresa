import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { build, type PreviewServer, preview } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { expectWithin, median, reference, references } from "./quiet";

const SCALES = [1, 1.25, 1.5, 1.75];
const WIDTH = 1440;
const HEIGHT = 900;
const root = join(import.meta.dirname, "../..");
const shots = join(import.meta.dirname, "shots");
// Per process: another run of the measured checks may be building at the same time.
const outDir = join(tmpdir(), `feresa-chat-measure-${process.pid}`);

const STREAM = `Here is the filter row. It reads the labels once, keeps the chosen ones per project and
filters the list as you click:

- \`gh label list --json name\` runs when the list first opens
- the row scrolls sideways when there are more labels than fit
- the choice is saved in the project's data folder

\`\`\`tsx
export function LabelFilter(props: { labels: string[]; chosen: Set<string>; onToggle(label: string): void }) {
  return <div class="label-row">{props.labels.map((label) => <Pill selected={props.chosen.has(label)}>{label}</Pill>)}</div>;
}
\`\`\`

The tests cover an empty label list, a failed \`gh\` call and a label with spaces in its name. `;

// The stream runs for 1.5 s before the measured 5 s. Early on a fresh page (about 1.3 s in with this
// stream), the GPU process often holds one raster flush for 50 to 90 ms while the page's main thread is idle
// (long-animation-frame entries with no script and no blocking time; in a trace,
// RasterDecoderImpl::DoEndRasterCHROMIUM::Flush). It is not the code fence or highlight.js: it
// stays with the fence removed, moved later or highlight.js loaded up front, and it is gone with
// GPU raster off (--disable-gpu).
const WARM_MS = 1500;
const RUN_MS = 5000;

const TYPED ="Keep the chosen labels per project and show a count on each pill when the list is filtered. ".repeat(2).slice(0, 100);

let server: PreviewServer;
let browser: Browser;
let url: string;

function luminance([r, g, b]: number[]): number {
  const [lr, lg, lb] = [r!, g!, b!].map((v) => {
    const c = v / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * lr! + 0.7152 * lg! + 0.0722 * lb!;
}

function contrast(a: number[], b: number[]): number {
  const [light, dark] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (light! + 0.05) / (dark! + 0.05);
}

beforeAll(async () => {
  // The chat on a page of its own, built as the app is, so the numbers are for production code.
  await build({
    root,
    logLevel: "silent",
    build: { outDir, emptyOutDir: true, rolldownOptions: { input: join(root, "src/chat/measure/index.html") } },
  });
  server = await preview({ root, logLevel: "silent", build: { outDir }, preview: { host: "127.0.0.1", port: 0 } });
  url = new URL("src/chat/measure/index.html", server.resolvedUrls?.local[0]).href;
  // Headless, so no window is ever shown or brought to the front; scrollbars kept as in the app.
  browser = await chromium.launch({ channel: "chrome", headless: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  mkdirSync(shots, { recursive: true });
}, 120_000);

afterAll(async () => {
  await browser?.close();
  await server?.close();
  rmSync(outDir, { recursive: true, force: true });
});

const frames = (page: Page, count = 3) =>
  page.evaluate(
    (n) =>
      new Promise<void>((resolve) => {
        const step = (left: number) => (left === 0 ? resolve() : requestAnimationFrame(() => step(left - 1)));
        step(n);
      }),
    count,
  );

describe.each(SCALES)("the chat at display scale %s", (scale) => {
  let page: Page;

  beforeAll(async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    page = await context.newPage();
    await page.goto(url);
    await page.locator(".chat-row").first().waitFor();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await frames(page, 6);
    await page.screenshot({ path: join(shots, `chat@${scale}x.png`) });
  });

  afterAll(async () => {
    await page.context().close();
  });

  async function layout() {
    return page.evaluate(() => {
      const view = document.querySelector(".chat-view")!.getBoundingClientRect();
      const centre = view.left + view.width / 2;
      const column = (selector: string) => {
        const rect = document.querySelector(selector)!.getBoundingClientRect();
        return { width: rect.width, offCentre: Math.abs(rect.left + rect.width / 2 - centre) };
      };
      const scroller = document.querySelector(".chat-scroll")!;
      return {
        document: [document.documentElement.scrollWidth, document.body.scrollWidth],
        listOverflow: scroller.scrollWidth - scroller.clientWidth,
        list: column(".chat-space"),
        composer: column(".composer-dock"),
        rows: document.querySelectorAll(".chat-row").length,
      };
    });
  }

  async function clippedText() {
    return page.evaluate(() =>
      [...document.querySelectorAll(".chat-view *")]
        .filter((el) => [...el.childNodes].some((n) => n.nodeType === Node.TEXT_NODE && n.textContent?.trim()))
        .filter((el) => !el.hasAttribute("data-truncate") && !el.matches(".sr-only") && el.getClientRects().length > 0)
        .filter((el) => el.scrollWidth > el.clientWidth + 1 || el.scrollHeight > el.clientHeight + 1)
        .map((el) => `${el.tagName.toLowerCase()}.${el.className}: ${el.textContent?.slice(0, 60)}`),
    );
  }

  /** Each text's colour and the colour it sits on, with translucent backgrounds laid over what is under them. */
  async function textColours() {
    return page.evaluate(() => {
      const rgba = (css: string): number[] => {
        const values = (css.match(/[\d.]+/g) ?? []).map(Number);
        const scale = css.startsWith("color(") ? 255 : 1;
        return [values[0]! * scale, values[1]! * scale, values[2]! * scale, values[3] ?? 1];
      };
      const over = (top: number[], under: number[]) => {
        const a = top[3]!;
        return [0, 1, 2].map((i) => top[i]! * a + under[i]! * (1 - a));
      };
      const backdrop = (el: Element) => {
        const layers: number[][] = [];
        for (let node: Element | null = el; node; node = node.parentElement) {
          const colour = rgba(getComputedStyle(node).backgroundColor);
          if (colour[3]! > 0) layers.push(colour);
          if (colour[3]! >= 1) break;
        }
        return layers.reverse().reduce((under, top) => over(top, under), [0, 0, 0]);
      };
      return [...document.querySelectorAll(".chat-view *")]
        .filter((el) => [...el.childNodes].some((n) => n.nodeType === Node.TEXT_NODE && n.textContent?.trim()))
        .filter((el) => el.getClientRects().length > 0)
        .map((el) => {
          const background = backdrop(el);
          return {
            text: `${el.tagName.toLowerCase()}.${el.className}: ${el.textContent?.trim().slice(0, 40)}`,
            colour: over(rgba(getComputedStyle(el).color), background),
            background,
          };
        });
    });
  }

  async function expectSound() {
    const box = await layout();
    expect(box.document, "the page does not scroll sideways").toEqual([WIDTH, WIDTH]);
    expect(box.listOverflow, "the list does not scroll sideways").toBe(0);
    expect(box.rows).toBeGreaterThan(0);
    expect(box.list.width).toBeCloseTo(1000, 1);
    expect(box.list.offCentre).toBeLessThanOrEqual(0.5);
    expect(box.composer.width).toBeCloseTo(1000, 1);
    expect(box.composer.offCentre).toBeLessThanOrEqual(0.5);
    expect(await clippedText()).toEqual([]);
    const colours = await textColours();
    expect(colours.length).toBeGreaterThan(20);
    const low = colours
      .map((c) => ({ text: c.text, ratio: Math.round(contrast(c.colour, c.background) * 100) / 100 }))
      .filter((c) => c.ratio < 4.5);
    expect(low).toEqual([]);
  }

  it("lays out the end of the long thread in a centred 1000 px column with no clipping and 4.5:1 text", async () => {
    await expectSound();
  });

  it("lays out the composer as T3 Code's: Attach, the model chip beside Send, and the mode on the line under the box", async () => {
    const bar = await page.evaluate(() => {
      const composer = document.querySelector(".composer")!.getBoundingClientRect();
      const box = (selector: string) => {
        const el = document.querySelector<HTMLElement>(`.composer-dock ${selector}`)!;
        const rect = el.getBoundingClientRect();
        const hit = document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2);
        const style = getComputedStyle(el);
        return {
          left: rect.left - composer.left,
          right: rect.right - composer.left,
          middle: rect.top + rect.height / 2,
          width: rect.width,
          height: rect.height,
          inside: rect.left >= composer.left && rect.right <= composer.right && rect.bottom <= composer.bottom,
          onTop: hit !== null && el.contains(hit),
          font: `${style.fontSize} ${style.fontWeight}`,
          background: style.backgroundColor,
        };
      };
      const mark = document.querySelector(".composer .claude-mark");
      return {
        mode: box('button[aria-label^="Mode: "]'),
        attach: box('button[aria-label="Attach"]'),
        model: box('button[aria-label^="Model: "]'),
        send: box('button[aria-label="Stop"], button[aria-label="Send"]'),
        placeholder: getComputedStyle(document.querySelector(".composer-input")!, "::placeholder").color,
        markColour: mark === null ? "" : getComputedStyle(mark).color,
        markSize: mark === null ? 0 : mark.getBoundingClientRect().width,
      };
    });
    expect(bar.mode, "the mode sits under the box").toMatchObject({ inside: false, onTop: true });
    expect(bar.mode.left, "the mode sits right, under the model chip's side").toBeGreaterThan(bar.attach.right + 300);
    for (const [name, el] of Object.entries(bar).filter(([k, v]) => typeof v === "object" && k !== "mode")) {
      const part = el as typeof bar.attach;
      expect(part, name).toMatchObject({ inside: true, onTop: true });
      expect(Math.abs(part.middle - bar.send.middle), `${name} on the bar's row`).toBeLessThanOrEqual(1);
    }
    expect([bar.attach.width, bar.attach.height]).toEqual([28, 28]);
    expect(bar.attach.left, "Attach starts the bar").toBeLessThanOrEqual(18);
    expect(bar.model.left, "the model chip sits right, past a gap").toBeGreaterThan(bar.attach.right + 100);
    expect(bar.send.left - bar.model.right, "the model chip stands beside Send").toBeLessThanOrEqual(8);
    expect(bar.model.height).toBe(30);
    expect(bar.model.font).toBe("12.5px 600");
    expect(bar.model.background).toBe("rgba(255, 255, 255, 0.07)");
    expect(bar.mode.height).toBe(26);
    expect(bar.mode.background, "the mode is quiet: no fill at rest").toBe("rgba(0, 0, 0, 0)");
    expect([bar.send.width, bar.send.height]).toEqual([36, 36]);
    expect(bar.placeholder).toBe("rgb(180, 180, 180)");
    expect(bar.markColour, "the Claude logo in its brand colour").toBe("rgb(217, 119, 87)");
    expect(bar.markSize).toBe(14);
    await page.screenshot({ path: join(shots, `region-composer@${scale}x.png`), clip: await page.evaluate(() => {
      const r = document.querySelector(".composer")!.getBoundingClientRect();
      return { x: r.left - 8, y: r.top - 8, width: r.width + 16, height: r.height + 16 };
    }) });
  });

  it("draws the model and mode pickers in the first painted frame, before the chat's snapshot arrives", async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    try {
      const fresh = await context.newPage();
      await fresh.goto(`${url}?mount=manual`);
      const seen = await fresh.evaluate(() => {
        localStorage.setItem(
          "feresa.meta.latest",
          JSON.stringify({
            model: "opus",
            mode: "default",
            models: [{ id: "opus", label: "Opus" }],
            efforts: [],
            modes: [{ id: "default", label: "Ask before edits" }],
          }),
        );
        const labels = () =>
          ["Model", "Mode"].map(
            (name) => document.querySelector(`.composer-dock button[aria-label^="${name}: "]`)?.getAttribute("aria-label") ?? null,
          );
        void window.chat.mount();
        // Read in the same task as the mount, before any reply from the core can have been applied.
        const atMount = labels();
        return new Promise<{ atMount: (string | null)[]; firstFrame: (string | null)[] }>((resolve) =>
          requestAnimationFrame(() => resolve({ atMount, firstFrame: labels() })),
        );
      });
      // The model chip reads the model and then the effort, as in the Island sample.
      for (const labels of [seen.atMount, seen.firstFrame]) {
        expect(labels[0]).toMatch(/^Model: Opus( |$)/);
        expect(labels[1]).toBe("Mode: Ask before edits");
      }
    } finally {
      await context.close();
    }
  });

  it("keeps the model menu one width whichever row the pointer is on, with the chevron on that row alone", async () => {
    const before = await page.evaluate(() => window.chat.meta);
    await page.evaluate(() => {
      const efforts = [
        { id: "low", label: "Low" },
        { id: "high", label: "High" },
      ];
      window.chat.emit({
        type: "meta",
        meta: {
          ...window.chat.meta,
          // Chosen, so its row also carries the tick: the widest row, as in the owner's list.
          model: "default",
          effort: "high",
          models: [{ id: "default", label: "Default (recommended)" }, ...window.chat.meta.models],
          model_efforts: [{ model: "default", efforts }, ...(window.chat.meta.model_efforts ?? [])],
        },
      });
    });
    try {
      await frames(page, 2);
      await page.locator('.composer-dock button[aria-label^="Model: "]').click();
      const menu = page.locator('.popover[role="menu"][aria-label="Model"]');
      await menu.waitFor();
      const seen: { row: string; width: number; chevrons: string[] }[] = [];
      for (const row of await menu.locator(".popover-row").all()) {
        const box = (await row.boundingBox())!;
        await page.mouse.move(box.x + 20, box.y + box.height / 2);
        seen.push(
          await page.evaluate((label) => {
            const list = document.querySelector('.popover[role="menu"][aria-label="Model"]')!;
            const chevrons = [...list.querySelectorAll<HTMLElement>(".popover-sub")]
              .filter((sub) => getComputedStyle(sub).visibility === "visible")
              .map((sub) => sub.closest(".popover-row")!.textContent ?? "");
            return { row: label, width: list.getBoundingClientRect().width, chevrons };
          }, (await row.textContent()) ?? ""),
        );
      }
      expect(seen.map((s) => s.row)).toContain("Default (recommended)");
      expect(new Set(seen.map((s) => s.width)).size, JSON.stringify(seen)).toBe(1);
      for (const s of seen) expect(s.chevrons, s.row).toEqual(s.row === "Haiku" ? [] : [s.row]);
    } finally {
      await page.keyboard.press("Escape");
      await page.evaluate((meta) => window.chat.emit({ type: "meta", meta }), before);
      await frames(page, 2);
    }
  });

  it("shows the text box's focus on the composer's own border, with no ring outside it", async () => {
    const look = () =>
      page.evaluate(() => {
        const composer = getComputedStyle(document.querySelector(".composer")!);
        return {
          focused: document.activeElement?.matches(".composer-input") ?? false,
          box: getComputedStyle(document.querySelector(".composer-input")!).outlineStyle,
          // The focus line is an outline laid exactly over the 1 px border.
          line: composer.outlineStyle === "none" ? "none" : `${composer.outlineStyle} ${composer.outlineWidth} ${composer.outlineOffset}`,
          border: composer.borderTopWidth,
          colour: composer.outlineColor,
          page: getComputedStyle(document.querySelector(".measure-island")!).backgroundColor,
        };
      });
    // The brightest device pixel at the composer's left edge, and the brightest from 2 to 8 px outside it.
    const edge = async () => {
      const at = await page.evaluate(() => {
        const rect = document.querySelector(".composer")!.getBoundingClientRect();
        return { x: rect.left, y: Math.round(rect.top + rect.height / 2) };
      });
      const png = await page.screenshot({ clip: { x: at.x - 8, y: at.y, width: 12, height: 1 } });
      return page.evaluate(
        async ({ data, scale }) => {
          const image = new Image();
          image.src = `data:image/png;base64,${data}`;
          await image.decode();
          const canvas = Object.assign(document.createElement("canvas"), { width: image.naturalWidth, height: 1 });
          const g = canvas.getContext("2d")!;
          g.drawImage(image, 0, 0);
          const px = g.getImageData(0, 0, canvas.width, 1).data;
          const light = (from: number, to: number) => {
            let max = 0;
            for (let x = Math.floor(from * scale); x < Math.min(canvas.width, Math.ceil(to * scale)); x++)
              max = Math.max(max, px[x * 4]!, px[x * 4 + 1]!, px[x * 4 + 2]!);
            return max;
          };
          return { border: light(8, 9), outside: light(0, 6) };
        },
        { data: png.toString("base64"), scale },
      );
    };

    const before = await look();
    const edgeBefore = await edge();
    await page.focus(".composer-input");
    const focused = await look();
    const edgeFocused = await edge();
    await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());

    expect(before.line, "no focus line without focus").toBe("none");
    expect(focused).toEqual({ ...focused, focused: true, box: "none", line: "solid 1px -1px", border: "1px", colour: "rgb(180, 180, 180)" });
    const rgb = (css: string) => (css.match(/[\d.]+/g) ?? []).slice(0, 3).map(Number);
    expect(contrast(rgb(focused.colour), rgb(focused.page)), "focus line on the page").toBeGreaterThanOrEqual(3);
    expect(edgeFocused.border - edgeBefore.border, "the border itself turns light").toBeGreaterThanOrEqual(60);
    expect(edgeFocused.outside - edgeBefore.outside, "nothing lights up outside the border").toBeLessThanOrEqual(4);
  });

  /** How far the bottom of the list's last item is above the composer. */
  const gapNow = () =>
    page.evaluate(() => {
      const bottoms = [...document.querySelectorAll(".chat-row")].map((row) => row.getBoundingClientRect().bottom);
      return document.querySelector(".composer")!.getBoundingClientRect().top - Math.max(...bottoms);
    });

  async function gapAboveComposer() {
    await page.evaluate(() => {
      const scroller = document.querySelector(".chat-scroll")!;
      scroller.scrollTop = scroller.scrollHeight;
    });
    await frames(page, 4);
    return gapNow();
  }

  // The list skips height changes under half a pixel and scroll positions snap to device pixels, so
  // the 24 px can come out a fraction of a pixel short.
  const GAP_MIN = 23.5;

  it("scrolls a long command inside its card, with the buttons still in sight", async () => {
    const code = page.locator(".ask:has(.ask-buttons) .ask-detail code").last();
    const short = (await code.textContent())!;
    const heights = () =>
      code.evaluate((el) => {
        const block = el.parentElement!;
        return [block.clientHeight, block.scrollHeight];
      });
    const [before, all] = await heights();
    expect(before).toBe(all);

    await code.evaluate((el) => {
      el.textContent = Array.from({ length: 200 }, (_, line) => `echo "line ${line}"`).join("\n");
    });
    await frames(page, 6);
    await page.screenshot({ path: join(shots, `long-command@${scale}x.png`) });
    const [shown, whole] = await heights();
    expect(shown).toBeLessThanOrEqual(320);
    expect(whole).toBeGreaterThan(2000);
    await code.hover();
    await page.mouse.wheel(0, 400);
    await expect.poll(() => code.evaluate((el) => el.parentElement!.scrollTop)).toBeGreaterThan(0);

    await code.evaluate((el, text) => {
      el.textContent = text;
    }, short);
    await frames(page, 6);
  });

  it("ends the last message at least 24 px above the composer", async () => {
    const gap = await gapAboveComposer();
    expect(gap).toBeGreaterThanOrEqual(GAP_MIN);
    expect(gap, "and no more than that").toBeLessThan(25);
  });

  it("shows a pasted image 96 px tall with its name under it and the remove button on its corner", async () => {
    await page.evaluate(async () => {
      const png = async (width: number, height: number) => {
        const canvas = Object.assign(document.createElement("canvas"), { width, height });
        const context = canvas.getContext("2d")!;
        context.fillStyle = "#3a7d5c";
        context.fillRect(0, 0, width, height);
        return new Promise<Blob>((resolve) => canvas.toBlob((blob) => resolve(blob!), "image/png"));
      };
      const data = new DataTransfer();
      data.items.add(new File([await png(640, 360)], "a-screenshot-with-a-long-name-from-the-clipboard.png", { type: "image/png" }));
      data.items.add(new File([await png(800, 200)], "wide.png", { type: "image/png" }));
      const paste = new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true });
      document.querySelector(".composer-input")!.dispatchEvent(paste);
    });
    await page.waitForFunction(
      () => [...document.querySelectorAll<HTMLImageElement>(".composer-image img")].filter((img) => img.naturalWidth > 0).length === 2,
    );
    await frames(page, 3);
    const chips = await page.evaluate(() =>
      [...document.querySelectorAll(".composer-image")].map((chip) => {
        const picture = chip.querySelector("img")!.getBoundingClientRect();
        const nameEl = chip.querySelector<HTMLElement>(".composer-image-name")!;
        const name = nameEl.getBoundingClientRect();
        const remove = chip.querySelector(".composer-image-remove")!.getBoundingClientRect();
        const style = getComputedStyle(nameEl);
        return {
          width: picture.width,
          height: picture.height,
          radius: getComputedStyle(chip.querySelector("img")!).borderTopLeftRadius,
          nameUnder: name.top >= picture.bottom && name.left >= picture.left - 0.5 && name.right <= picture.right + 0.5,
          nameFont: style.fontSize,
          nameColour: style.color,
          nameLines: Math.round(name.height / Number.parseFloat(style.lineHeight)),
          nameCut: nameEl.scrollWidth > nameEl.clientWidth,
          removeInset: [picture.right - remove.right, remove.top - picture.top],
        };
      }),
    );
    await page.screenshot({ path: join(shots, `chat-images@${scale}x.png`) });
    // The list was at its end before the paste, so it stays there as the composer grows.
    const gap = await gapNow();
    await expectSound();
    await page.evaluate(() => {
      for (const remove of document.querySelectorAll<HTMLElement>(".composer-image-remove")) remove.click();
    });
    await frames(page, 2);
    const left = await page.evaluate(() => document.querySelectorAll(".composer-image").length);

    expect(chips).toHaveLength(2);
    const [shot, wide] = chips as [(typeof chips)[0], (typeof chips)[0]];
    for (const chip of chips) {
      expect(chip.height).toBeCloseTo(96, 1);
      expect(chip).toMatchObject({ radius: "10px", nameUnder: true, nameFont: "12px", nameColour: "rgb(142, 142, 142)", nameLines: 1 });
      expect(chip.removeInset[0]).toBeCloseTo(4, 1);
      expect(chip.removeInset[1]).toBeCloseTo(4, 1);
    }
    expect(shot.width, "its own shape, 16:9").toBeCloseTo((96 * 16) / 9, 1);
    expect(shot.nameCut, "a long name is cut to the picture's width").toBe(true);
    expect(wide.width, "no wider than 192 px").toBeCloseTo(192, 1);
    expect(gap, "the list still ends 24 px above the taller composer").toBeGreaterThanOrEqual(GAP_MIN);
    expect(left).toBe(0);
  });

  it("shows sent images 96 px tall in their own shape", async () => {
    const images = await page.evaluate(async () => {
      const scroller = document.querySelector(".chat-scroll")!;
      for (let i = 0; i < 40 && document.querySelector(".user-image") === null; i++) {
        scroller.scrollTop -= scroller.clientHeight;
        await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      }
      return [...document.querySelectorAll(".user-image")].map((el) => {
        const rect = el.getBoundingClientRect();
        return { width: rect.width, height: rect.height };
      });
    });
    await page.evaluate(() => {
      const scroller = document.querySelector(".chat-scroll")!;
      scroller.scrollTop = scroller.scrollHeight;
    });
    await frames(page, 6);
    expect(images.length).toBeGreaterThan(0);
    for (const image of images) {
      expect(image.height).toBeCloseTo(96, 1);
      expect(image.width, "480 by 270").toBeCloseTo((96 * 480) / 270, 1);
    }
  });

  it("shows nothing of the list below the composer", async () => {
    const leaks: number[] = [];
    for (const up of [120, 260, 400]) {
      await page.evaluate((px) => {
        const scroller = document.querySelector(".chat-scroll")!;
        scroller.scrollTop = scroller.scrollHeight - scroller.clientHeight - px;
      }, up);
      await frames(page, 4);
      const region = await page.evaluate(() => {
        const box = document.querySelector(".composer")!;
        const { left, top, right, bottom, width } = box.getBoundingClientRect();
        const view = document.querySelector(".chat-view")!.getBoundingClientRect();
        const radius = Number.parseFloat(getComputedStyle(box).borderTopLeftRadius);
        return { composer: { left, top, right, bottom }, radius, clip: { x: left, y: bottom - radius, width, height: view.bottom - bottom + radius } };
      });
      const shown = await page.screenshot({ clip: region.clip });
      // The list's content rather than its scroller: hiding the scroller changes the page's layers, and
      // with them how the text under the composer is drawn.
      const setList = (visibility: string) =>
        page.evaluate((v) => {
          document.querySelector<HTMLElement>(".chat-space")!.style.visibility = v;
        }, visibility);
      await setList("hidden");
      await frames(page, 2);
      const bare = await page.screenshot({ clip: region.clip });
      await setList("");
      // Pixels that change when the list is hidden, outside the composer and its anti-aliased edge.
      const changed = await page.evaluate(
        async ({ a, b, region, scale }) => {
          const pixels = async (data: string) => {
            const image = new Image();
            image.src = `data:image/png;base64,${data}`;
            await image.decode();
            const canvas = document.createElement("canvas");
            canvas.width = image.naturalWidth;
            canvas.height = image.naturalHeight;
            const g = canvas.getContext("2d")!;
            g.drawImage(image, 0, 0);
            return g.getImageData(0, 0, canvas.width, canvas.height);
          };
          const [x, y] = [await pixels(a), await pixels(b)];
          const { composer: k, radius: r, clip } = region;
          const edge = 2;
          const inComposer = (cx: number, cy: number) => {
            if (cx < k.left - edge || cx > k.right + edge || cy < k.top - edge || cy > k.bottom + edge) return false;
            const dx = Math.max(k.left + r - cx, cx - (k.right - r), 0);
            const dy = Math.max(k.top + r - cy, cy - (k.bottom - r), 0);
            return Math.hypot(dx, dy) <= r + edge;
          };
          let count = 0;
          for (let py = 0; py < x.height; py++) {
            for (let px = 0; px < x.width; px++) {
              if (inComposer(clip.x + (px + 0.5) / scale, clip.y + (py + 0.5) / scale)) continue;
              const i = (py * x.width + px) * 4;
              if ([0, 1, 2].some((c) => Math.abs(x.data[i + c]! - y.data[i + c]!) > 6)) count++;
            }
          }
          return count;
        },
        { a: shown.toString("base64"), b: bare.toString("base64"), region, scale },
      );
      leaks.push(changed);
    }
    expect(leaks, "pixels of the list showing below the composer, at three scroll positions").toEqual([0, 0, 0]);
    await page.getByRole("button", { name: "Jump to latest" }).click();
    await frames(page, 6);
  });

  it("does the same with a diff and thinking opened further up", async () => {
    // A finished turn is folded behind its time, and its steps are one line until opened.
    const run = page.locator(".chat-row .run-line", { hasText: "edited" }).last();
    const folded = page.locator('.turn-line[aria-expanded="false"]').last();
    for (let i = 0; i < 20 && (await run.count()) === 0; i++) {
      if ((await folded.count()) > 0) {
        await folded.click();
        await frames(page, 3);
        continue;
      }
      await page.evaluate(() => {
        const scroller = document.querySelector(".chat-scroll")!;
        scroller.scrollTop -= scroller.clientHeight;
      });
      await frames(page, 3);
    }
    await run.scrollIntoViewIfNeeded();
    await run.click();
    await frames(page, 3);
    const edited = page.locator(".run-list .fold-line", { hasText: "Edited" }).last();
    await edited.click();
    const thinking = page.locator(".run-list .thinking .fold-line").last();
    await thinking.click();
    await page.evaluate(() =>
      document.querySelector(".diff")!.closest(".chat-row")!.scrollIntoView({ block: "center" }),
    );
    await frames(page, 6);
    await page.screenshot({ path: join(shots, `chat-diff@${scale}x.png`) });
    await expectSound();
    await page.getByRole("button", { name: "Jump to latest" }).click();
    await frames(page, 6);
  });

  // A 200 KB paste must not make the composer slow to type in. Typing after it has the same bounds as
  // typing while a reply streams: a key shows within one 60 Hz frame at the median and never stalls
  // past 50 ms. The composer's own work on the paste must fit in one frame (16 ms). The paste as a
  // whole is held to 200 ms: most of it is the browser laying out 200 KB of text (about 70 ms here,
  // under 1 ms of it the composer), so a tighter bound would fail on machine noise, while 200 ms
  // still catches work done per line or per character, which takes seconds at this size.
  it("takes a 200 KB paste within 200 ms and still shows typed keys within 16 ms at the median and 50 ms at worst", async (context) => {
    const before = await references(browser, scale);
    await page.focus(".composer-input");
    await page.evaluate(() => {
      const box = document.querySelector<HTMLTextAreaElement>(".composer-input")!;
      const shown = (at: number, into: { at: number; shown?: number }[]) => {
        const entry: { at: number; shown?: number } = { at };
        into.push(entry);
        requestAnimationFrame(() => {
          const channel = new MessageChannel();
          channel.port1.onmessage = () => {
            entry.shown = performance.now();
          };
          channel.port2.postMessage(0);
        });
      };
      const done = new AbortController();
      const { signal } = done;
      const record = { paste: [] as { at: number; shown?: number }[], keys: [] as { at: number; shown?: number }[], done };
      let pending: number | undefined;
      box.addEventListener(
        "beforeinput",
        (event) => {
          if (event.inputType === "insertFromPaste") pending = performance.now();
        },
        { signal },
      );
      box.addEventListener(
        "keydown",
        (event) => {
          pending = event.timeStamp;
        },
        { signal },
      );
      box.addEventListener(
        "input",
        () => {
          if (pending === undefined) return;
          shown(pending, record.paste.length === 0 ? record.paste : record.keys);
          pending = undefined;
        },
        { signal },
      );
      Object.assign(window, { pasting: record });
    });
    const line = "2026-12-20 09:14:07 INFO feresa_core::threads::runtime: turn ended for thread chat-thread\n";
    const pasted = line.repeat(Math.ceil(200_000 / line.length)).slice(0, 200_000);
    // What a paste leaves for the page: the text in the box and one input event. Playwright's
    // insertText would instead run the browser's typing command once per line, which a real paste does not.
    const handlerMs = await page.evaluate((text) => {
      const box = document.querySelector<HTMLTextAreaElement>(".composer-input")!;
      box.dispatchEvent(new InputEvent("beforeinput", { inputType: "insertFromPaste", bubbles: true, cancelable: true }));
      box.setRangeText(text, box.selectionStart, box.selectionEnd, "end");
      const start = performance.now();
      box.dispatchEvent(new InputEvent("input", { inputType: "insertFromPaste", bubbles: true }));
      return performance.now() - start;
    }, pasted);
    await frames(page, 4);
    await page.keyboard.type("Keep the chosen labels per project.", { delay: 30 });
    await frames(page, 4);
    const fixedWork = [...before, ...(await references(browser, scale))];

    const result = await page.evaluate(() => {
      type Entry = { at: number; shown?: number };
      const record = (window as unknown as { pasting: { paste: Entry[]; keys: Entry[] } }).pasting;
      const lag = (e: Entry) => (e.shown === undefined ? Number.POSITIVE_INFINITY : e.shown - e.at);
      return {
        paste: record.paste.map(lag),
        keys: record.keys.map(lag),
        length: document.querySelector<HTMLTextAreaElement>(".composer-input")!.value.length,
      };
    });
    const round = (ms: number) => Math.round(ms * 10) / 10;
    const numbers = {
      scale,
      pasteMs: round(result.paste[0] ?? Number.NaN),
      composerHandlerMs: round(handlerMs),
      keys: result.keys.length,
      medianLagMs: round(median(result.keys)),
      worstLagMs: round(Math.max(...result.keys)),
      referencesMs: fixedWork,
    };
    writeFileSync(join(shots, `chat-paste@${scale}x.json`), JSON.stringify(numbers, null, 2));

    await page.evaluate(() => {
      (window as unknown as { pasting: { done: AbortController } }).pasting.done.abort();
      const box = document.querySelector<HTMLTextAreaElement>(".composer-input")!;
      box.value = "";
      box.dispatchEvent(new Event("input", { bubbles: true }));
      box.blur();
    });
    expect(result.length).toBe(200_000 + "Keep the chosen labels per project.".length);
    expect(result.paste).toHaveLength(1);
    expect(result.keys).toHaveLength("Keep the chosen labels per project.".length);
    expect([...result.paste, ...result.keys], "the paste and every key are shown").not.toContain(Number.POSITIVE_INFINITY);
    expectWithin(
      context,
      [
        { what: "the composer's own work on the paste", ms: numbers.composerHandlerMs, limit: 16 },
        { what: "the paste", ms: numbers.pasteMs, limit: 200 },
        { what: "the median key", ms: numbers.medianLagMs, limit: 16 },
        { what: "the slowest key", ms: numbers.worstLagMs, limit: 50 },
      ],
      fixedWork,
    );
  });

  it("shows typed keys within 16 ms at the median and 50 ms at worst while 200 deltas a second stream in", async () => {
    await page.focus(".composer-input");
    await page.evaluate(
      ({ stream, warm, run }) => {
        const box = document.querySelector<HTMLTextAreaElement>(".composer-input")!;
        const rows = [...document.querySelectorAll<HTMLElement>(".chat-row")];
        const last = rows.at(-1)!.dataset.itemId!;
        const keys: { at: number; shown?: number }[] = [];
        const frameTimes: number[] = [];
        const longFrames: Record<string, unknown>[] = [];
        const start = performance.now();
        const measuring = () => performance.now() - start >= warm;
        let current: { at: number; shown?: number } | undefined;
        box.addEventListener(
          "keydown",
          (event) => {
            current = { at: event.timeStamp };
            keys.push(current);
          },
          { capture: true },
        );
        // Shown once the frame after the input has run and its paint task has been handed on.
        box.addEventListener("input", () => {
          const key = current;
          if (key === undefined || key.shown !== undefined) return;
          requestAnimationFrame(() => {
            const channel = new MessageChannel();
            channel.port1.onmessage = () => {
              key.shown = performance.now();
            };
            channel.port2.postMessage(0);
          });
        });
        new PerformanceObserver((list) => {
          for (const entry of list.getEntries() as (PerformanceEntry & Record<string, unknown>)[]) {
            if (entry.startTime < start + warm) continue;
            const scripts = (entry.scripts ?? []) as Record<string, number | string>[];
            longFrames.push({
              duration: Math.round(entry.duration),
              at: Math.round(entry.startTime - start - warm),
              blocking: Math.round(entry.blockingDuration as number),
              scripts: scripts.map((s) => `${s.invoker} ${Math.round(s.duration as number)} ms`),
            });
          }
        }).observe({ type: "long-animation-frame" });

        const pieces = stream.match(/[\s\S]{1,4}/g)!;
        let sent = 0;
        let sentBeforeWindow = 0;
        const total = (warm + run) / 5;
        let warmed: () => void;
        const ready = new Promise<void>((resolve) => {
          warmed = resolve;
        });
        const done = new Promise<void>((resolve) => {
          const timer = setInterval(() => {
            const elapsed = performance.now() - start;
            const due = Math.min(total, Math.floor(elapsed / 5));
            while (sent < due) {
              window.chat.emit({ type: "text_delta", item_id: last, field: "text", text: pieces[sent % pieces.length]! });
              sent++;
            }
            if (elapsed < warm) sentBeforeWindow = sent;
            else warmed();
            if (elapsed >= warm + run) {
              clearInterval(timer);
              resolve();
            }
          }, 5);
        });
        const tick = (t: number) => {
          if (measuring()) frameTimes.push(t);
          if (performance.now() - start < warm + run) requestAnimationFrame(tick);
        };
        requestAnimationFrame(tick);
        Object.assign(window, {
          typing: { keys, frameTimes, longFrames, ready, done, startedAt: start, inWindow: () => sent - sentBeforeWindow },
        });
      },
      { stream: STREAM, warm: WARM_MS, run: RUN_MS },
    );

    type Typing = {
      keys: { at: number; shown?: number }[];
      frameTimes: number[];
      longFrames: Record<string, unknown>[];
      ready: Promise<void>;
      done: Promise<void>;
      inWindow: () => number;
      startedAt: number;
    };
    await page.evaluate(() => (window as unknown as { typing: Typing }).typing.ready);
    await page.keyboard.type(TYPED, { delay: 30 });

    const result = await page.evaluate(async () => {
      const typing = (window as unknown as { typing: Typing }).typing;
      await typing.done;
      await new Promise((resolve) => setTimeout(resolve, 100));
      const gaps = typing.frameTimes.slice(1).map((t, i) => t - typing.frameTimes[i]!);
      return {
        lags: typing.keys.map((k) => (k.shown === undefined ? Number.POSITIVE_INFINITY : k.shown - k.at)),
        longestFrameGap: Math.max(...gaps),
        longestFrameAt: Math.round(typing.frameTimes[gaps.indexOf(Math.max(...gaps))]! - typing.startedAt),
        longFrames: typing.longFrames,
        frames: typing.frameTimes.length,
        deltas: typing.inWindow(),
        value: document.querySelector<HTMLTextAreaElement>(".composer-input")!.value,
      };
    });

    const round = (ms: number) => Math.round(ms * 10) / 10;
    const numbers = {
      scale,
      keys: result.lags.length,
      medianLagMs: round(median(result.lags)),
      worstLagMs: round(Math.max(...result.lags)),
      longestFrameMs: round(result.longestFrameGap),
      longestFrameAt: result.longestFrameAt,
      frames: result.frames,
      deltas: result.deltas,
      longAnimationFrames: result.longFrames,
    };
    writeFileSync(join(shots, `chat-typing@${scale}x.json`), JSON.stringify(numbers, null, 2));

    expect(result.value).toBe(TYPED);
    expect(result.deltas).toBeGreaterThanOrEqual(RUN_MS / 5 - 1);
    expect(result.lags).toHaveLength(100);
    expect(numbers.medianLagMs).toBeLessThanOrEqual(16);
    expect(numbers.worstLagMs).toBeLessThanOrEqual(50);
    expect(numbers.longestFrameMs).toBeLessThanOrEqual(50);
    expect(result.longFrames).toEqual([]);
  });
});

describe.each(SCALES)("a thread of very tall replies at display scale %s", (scale) => {
  let page: Page;

  beforeAll(async () => {
    const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
    page = await context.newPage();
    await page.goto(`${url}?thread=tall`);
    await page.locator(".chat-row").first().waitFor();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await frames(page, 10);
  });

  afterAll(async () => {
    await page.context().close();
  });

  const place = (lastId = "tall-last") =>
    page.evaluate((id) => {
      const scroller = document.querySelector(".chat-scroll")!;
      const view = scroller.getBoundingClientRect();
      const last = document.querySelector(`[data-item-id="${id}"]`)?.getBoundingClientRect();
      return {
        fromBottom: Math.round((scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight) * 10) / 10,
        jump: document.querySelectorAll(".chat-jump").length,
        lastShown: last !== undefined && last.bottom > view.top && last.bottom <= view.bottom,
        tallRows: [...document.querySelectorAll<HTMLElement>(".chat-row")].filter((row) => row.offsetHeight > 10_000).length,
        userLines: [...document.querySelectorAll<HTMLElement>(".user-text")]
          .filter((text) => text.textContent?.startsWith("Count from"))
          .map((text) => Math.round(text.offsetHeight / Number.parseFloat(getComputedStyle(text).lineHeight))),
      };
    }, lastId);

  it("opens at its latest item, with each number of a one-per-line reply on its own line", async () => {
    const at = await place();
    expect(at.fromBottom).toBeLessThanOrEqual(1);
    expect(at).toMatchObject({ jump: 0, lastShown: true });
    expect(at.tallRows, "900 lines make a reply over 10,000 px tall").toBeGreaterThan(0);
  });

  it("stays at the bottom while a reply streams in", async () => {
    const samples: Awaited<ReturnType<typeof place>>[] = [];
    for (let i = 0; i < 40; i++) {
      await page.evaluate((n) => {
        for (let j = 0; j < 5; j++)
          window.chat.emit({ type: "text_delta", item_id: "tall-last", field: "text", text: `\nLine ${n * 5 + j}` });
      }, i);
      await frames(page, 3);
      samples.push(await place());
    }
    expect(samples.filter((s) => s.fromBottom > 1 || s.jump > 0)).toEqual([]);
    expect(samples.at(-1)!.lastShown).toBe(true);
  });

  it("lands exactly at the bottom with one press of Jump to latest, which then goes away", async () => {
    for (const from of [0, 0.4, 0.8]) {
      await page.evaluate((f) => {
        const scroller = document.querySelector(".chat-scroll")!;
        scroller.scrollTop = (scroller.scrollHeight - scroller.clientHeight) * f;
      }, from);
      await frames(page, 4);
      if (from === 0) {
        const { userLines } = await place();
        expect(userLines.length).toBeGreaterThan(0);
        for (const lines of userLines) expect(lines, "a two-line request shows as two lines").toBe(2);
      }
      await page.getByRole("button", { name: "Jump to latest" }).click();
      await frames(page, 10);
      const at = await place();
      expect(at.fromBottom, `from ${from} of the way down`).toBeLessThanOrEqual(1);
      expect(at, `from ${from} of the way down`).toMatchObject({ jump: 0, lastShown: true });
    }

    // Tall replies that arrived while the reader was further up have never been measured.
    await page.evaluate(() => {
      document.querySelector(".chat-scroll")!.scrollTop = 0;
    });
    await frames(page, 4);
    await page.evaluate(() => {
      const lines = Array.from({ length: 900 }, (_, i) => String(i + 1)).join("\n");
      for (let k = 0; k < 4; k++) {
        const text = k === 3 ? "Those are the new counts." : lines;
        window.chat.emit({ type: "upsert", item: { id: `late-${k}`, at_ms: 0, body: { type: "assistant_text", text, streaming: false } } });
      }
    });
    await frames(page, 4);
    await page.getByRole("button", { name: "Jump to latest" }).click();
    await frames(page, 10);
    const at = await place("late-3");
    expect(at.fromBottom, "after new tall replies arrived").toBeLessThanOrEqual(1);
    expect(at, "after new tall replies arrived").toMatchObject({ jump: 0, lastShown: true });
  });
});

// Each sample is a first open: a fresh page, its fonts loaded as the app loads them before its first
// render, then the chat shown once. One sample moves with whatever else the PC is doing, so the limit
// holds for the median of several.
const OPENS = 7;
const OPEN_MS = 60;
/** The rows around those in sight come after the first frame, and hold up the first key or scroll while they do. */
const AROUND_MS = 100;

describe.each(SCALES)("opening the 2,000-item thread at display scale %s", (scale) => {
  it(`paints its last item within ${OPEN_MS} ms of the chat being shown, at the median of ${OPENS} fresh pages`, async (context) => {
    const opens: number[] = [];
    const arounds: number[] = [];
    const fixedWork: number[] = [];
    const tenths = (ms: number) => Math.round(ms * 10) / 10;
    for (let i = 0; i < OPENS; i++) {
      const context = await browser.newContext({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: scale });
      try {
        const page = await context.newPage();
        await page.goto(`${url}?mount=manual`);
        await page.evaluate(() => window.chat.fontsLoaded.then(() => undefined));
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await frames(page, 4);
        const open = await page.evaluate(async () => {
          const start = performance.now();
          const painted = await window.chat.mount();
          const scroller = document.querySelector(".chat-scroll")!;
          const around = () =>
            scroller.getBoundingClientRect().top - document.querySelector(".chat-row")!.getBoundingClientRect().top > scroller.clientHeight / 2;
          while (!around() && performance.now() - start < 5000) await new Promise((resolve) => setTimeout(resolve));
          return { painted, around: around() ? performance.now() - start : Number.POSITIVE_INFINITY };
        });
        opens.push(tenths(open.painted));
        arounds.push(tenths(open.around));
      } finally {
        await context.close();
      }
      fixedWork.push(await reference(browser, scale));
    }
    const ms = median(opens);
    const referenceMs = median(fixedWork);
    const result = { scale, medianMs: ms, opensMs: opens, aroundMs: median(arounds), aroundsMs: arounds, referenceMs, referencesMs: fixedWork };
    writeFileSync(join(shots, `chat-open@${scale}x.json`), JSON.stringify(result, null, 2));
    expectWithin(
      context,
      [
        { what: `opening (first opens ${opens.join(", ")} ms)`, ms, limit: OPEN_MS },
        { what: `opening with the rows around those in sight (${arounds.join(", ")} ms)`, ms: median(arounds), limit: AROUND_MS },
      ],
      fixedWork,
    );
  });
});
