// Pictures of a window while something happens in it, and which of them show neither what was there before nor after.

import { chromium } from "../e2e-lib.mjs";

/** Every frame the page draws, until the returned function is called for them. */
export async function record(page) {
  const line = await page.context().newCDPSession(page);
  const frames = [];
  line.on("Page.screencastFrame", ({ data, sessionId, metadata }) => {
    frames.push({ src: `data:image/jpeg;base64,${data}`, at: metadata.timestamp });
    line.send("Page.screencastFrameAck", { sessionId }).catch(() => {});
  });
  await line.send("Page.startScreencast", { format: "jpeg", quality: 70, maxWidth: 1000, maxHeight: 700 });
  return async () => {
    await line.send("Page.stopScreencast");
    await line.detach();
    return frames;
  };
}

/** For each frame, the share of it that is neither as in the first nor as in the last. */
export async function strangers(frames) {
  const browser = await chromium.launch({ channel: "chrome", headless: true });
  try {
    const page = await browser.newPage();
    return await page.evaluate(async (all) => {
      const [width, height] = [200, 140];
      const canvas = new OffscreenCanvas(width, height);
      const paint = canvas.getContext("2d", { willReadFrequently: true });
      const pixels = [];
      for (const src of all) {
        const image = new Image();
        image.src = src;
        await image.decode();
        paint.drawImage(image, 0, 0, width, height);
        pixels.push(paint.getImageData(0, 0, width, height).data);
      }
      const [first, last] = [pixels[0], pixels.at(-1)];
      const isLike = (a, b, i) => Math.abs(a[i] - b[i]) + Math.abs(a[i + 1] - b[i + 1]) + Math.abs(a[i + 2] - b[i + 2]) < 40;
      return pixels.map((frame) => {
        let strange = 0;
        for (let i = 0; i < frame.length; i += 4) if (!isLike(frame, first, i) && !isLike(frame, last, i)) strange++;
        return Math.round((strange * 1000) / (width * height)) / 1000;
      });
    }, frames.map(({ src }) => src));
  } finally {
    await browser.close();
  }
}
