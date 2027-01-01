// Claude's screenshot of a page, wherever Feresa's window is and whatever is in front in it.

import { sleep } from "../../e2e-lib.mjs";
import { fail, withApp } from "../app.mjs";
import { reachMain } from "../main-process.mjs";
import { begin, serveShop, WebPage } from "../pages.mjs";

const COLOURS = [[200, 30, 30], [30, 160, 30], [30, 30, 200], [180, 150, 20], [150, 30, 170], [60, 150, 160]];
const WHITE = [255, 255, 255];

export default async function check(says) {
  const web = await serveShop();
  try {
    const both = await Promise.allSettled([false, true].map((isCovered) => withApp((app) => everywhere(app, isCovered, web, says))));
    // Only now, or the end of the program would leave the other one's window and core running.
    const failed = both.find(({ status }) => status === "rejected");
    if (failed) throw failed.reason;
  } finally {
    web.close();
  }
}

async function everywhere(app, isCovered, web, says) {
  app.isCovered = isCovered;
  // As on a monitor with colours far from sRGB, whatever this one is.
  app.flags = ["--force-color-profile=color-spin-gamma24"];
  const main = await reachMain(app, 45_000);
  await begin(app);
  const page = await WebPage.open(app, web.at("shop"), "Shop");
  // Playwright makes a page believe it is seen, and then even a minimised window is drawn.
  await app.browser.close();
  const took = [];
  const failed = [];
  const take = async (how, colour) => {
    const { ms, wrong, size } = await picture(main, page.id, colour ?? COLOURS[took.length % COLOURS.length], how.startsWith("for the chat") && (how.endsWith("part of it") ? { clip: { x: 20, y: 400, width: 300, height: 200, scale: 1 } } : {}));
    took.push(`${how} ${ms} ms`);
    // As wide as a phone lays out a page that was not made for one.
    if (how.includes("phone") && size?.[0] !== 980) failed.push(`${how}: the page is ${size}`);
    if (wrong) failed.push(`${how}, after ${ms} ms: ${wrong}`);
  };
  const inWindow = async (work) => {
    await main(`(electron) => { const window = electron.BrowserWindow.getAllWindows()[0]; ${work}; }`);
    await sleep(1_000);
  };
  const press = async (script) => {
    await inFeresa(main, `void ${script}.click()`);
    await sleep(1_000);
  };

  if (isCovered) {
    // Else this run would prove no more than the other.
    await inWindow("window.webContents.setBackgroundThrottling(true)");
    const seen = await inFeresa(main, "document.visibilityState");
    if (seen !== "hidden") fail(`Chromium does not take the window for covered: ${seen}`);
    await inWindow("window.webContents.setBackgroundThrottling(false)");
  }
  await take("in front");
  await take("for the chat");
  await take("for the chat, a part of it");
  const size = async (label) => {
    await press(`document.querySelector('[aria-label="Screen size"]')`);
    await press(`[...document.querySelectorAll('[role^="menuitem"]')].find(({ textContent }) => textContent.startsWith("${label}"))`);
  };
  await size("Phone");
  await take("as a phone");
  await inWindow("window.minimize()");
  await take("as a phone, minimised");
  await inWindow("window.restore(); window.showInactive()");
  await size("Fit");
  await press(`document.querySelector('[role="tab"]')`);
  await take("behind another tab");
  await press(`[...document.querySelectorAll("button")].find((one) => /^New session in /.test(one.getAttribute("aria-label") ?? ""))`);
  await take("in another session");
  await inWindow("window.minimize()");
  if (!(await main("(electron) => electron.BrowserWindow.getAllWindows()[0].isMinimized()"))) fail("the window is not minimised");
  await take("minimised");
  await take("minimised again");
  await take("minimised, without a background", WHITE);
  await inWindow("window.restore(); window.showInactive()");
  await take("back again");
  await inWindow("window.hide()");
  await take("in the tray");
  const where = isCovered ? "covered by other windows" : "in the open";
  if (failed.length > 0) fail(`${where}: ${failed.join("; ")}`);
  says(`a screenshot shows the page as it is now, ${where}: ${took.join(", ")}`);
}

const inFeresa = (main, script) => main((electron, script) => electron.BrowserWindow.getAllWindows()[0].webContents.executeJavaScript(script), script);

/** Of a page that has just become `colour`; white is that of a page without a background. */
async function picture(main, id, colour, forChat) {
  const background = colour === WHITE ? "" : `rgb(${colour})`;
  const { ms, error, seen, size } = await inFeresa(main, `(async () => {
    const use = (task) => feresaShell.invoke("browser_use", { id: ${JSON.stringify(id)}, task });
    document.querySelector(".web-page").classList.add("is-live");
    await use({ tool: "script", script: "document.documentElement.style.background = '${background}'; 1" });
    const began = performance.now();
    const sent = async () => {
      const { data } = await feresaShell.invoke("browser_tool", { id: ${JSON.stringify(id)}, method: "Page.captureScreenshot", params: { quality: 85, ...${JSON.stringify(forChat || {})} } });
      return { picture: { data, width: innerWidth, height: innerHeight } };
    };
    const { picture, error } = await (${Boolean(forChat)} ? sent() : use({ tool: "screenshot" })).catch((error) => ({ error: String(error) }));
    const ms = Math.round(performance.now() - began);
    if (error) return { ms, error };
    const image = new Image();
    image.src = "data:image/jpeg;base64," + picture.data;
    await image.decode();
    const paint = new OffscreenCanvas(image.width, image.height).getContext("2d");
    paint.drawImage(image, 0, 0);
    const stretched = ${Boolean(forChat)} ? 0 : Math.abs(image.width / image.height / (picture.width / picture.height) - 1);
    if (stretched > 0.02) return { ms, error: "a picture of " + [image.width, image.height] + " is said to be " + [picture.width, picture.height] };
    return { ms, size: [picture.width, picture.height], seen: [...paint.getImageData(image.width - 30, image.height - 30, 1, 1).data].slice(0, 3) };
  })()`);
  const isRight = error === undefined && seen.every((part, i) => Math.abs(part - colour[i]) <= 12);
  return { ms, size, wrong: error ?? (isRight ? undefined : `it shows ${seen}, not ${colour}`) };
}
