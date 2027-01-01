import { setTimeout as sleep } from "node:timers/promises";
import { type NativeImage, nativeImage, type WebContents } from "electron";

const PROFILE_WITHIN = 1_000;
/** The signature and the header, which come before all else in a PNG. */
const PNG_STARTS = 33;

/**
 * Chromium pictures a page in the colours of the monitor's profile. This one has those the page asks for: a picture's
 * bitmap comes in sRGB unless asked otherwise, while its JPEG is written as it is.
 */
export function trueColours(image: NativeImage): NativeImage {
  const { width, height } = image.getSize();
  return image.isEmpty() ? image : nativeImage.createFromBitmap(image.toBitmap(), { width, height });
}

/** The part of a PNG with its colour profile. In sRGB it has none. */
function profileOf(png: Buffer): Buffer | undefined {
  for (let at = 8; at + 12 <= png.length; ) {
    const end = at + 12 + png.readUInt32BE(at);
    if (png.toString("latin1", at + 4, at + 8) === "iCCP") return png.subarray(at, end);
    at = end;
  }
  return undefined;
}

/** What `Page.captureScreenshot` is asked for: Electron reads the profile of a PNG, and not that of a JPEG. */
export const SHOT = { format: "png", optimizeForSpeed: true };

/** Its answer as a JPEG, both in base64. */
export async function jpegOfShot(contents: WebContents, { data }: { data: string }, quality: number): Promise<string> {
  let png = Buffer.from(data, "base64");
  if (profileOf(png) === undefined) {
    // One that Chromium cut or scaled has lost its profile, which a picture of a single point still has.
    const point = contents.capturePage({ x: 0, y: 0, width: 1, height: 1 }, { stayHidden: true }).catch(() => undefined);
    const profile = profileOf((await Promise.race([point, sleep(PROFILE_WITHIN)]))?.toPNG() ?? Buffer.alloc(0));
    if (profile !== undefined) png = Buffer.concat([png.subarray(0, PNG_STARTS), profile, png.subarray(PNG_STARTS)]);
  }
  return trueColours(nativeImage.createFromBuffer(png)).toJPEG(quality).toString("base64");
}
