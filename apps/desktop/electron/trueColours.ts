import { type NativeImage, nativeImage } from "electron";

/**
 * Chromium pictures a page in the colours of the monitor's profile. This one has those the page asks for: a picture's
 * bitmap comes in sRGB unless asked otherwise, while its JPEG is written as it is.
 */
export function trueColours(image: NativeImage): NativeImage {
  const { width, height } = image.getSize();
  return image.isEmpty() ? image : nativeImage.createFromBitmap(image.toBitmap(), { width, height });
}

/** What `Page.captureScreenshot` is asked for, as only a PNG says which colours it has. */
export const SHOT = { format: "png", optimizeForSpeed: true };

/** Its answer as a JPEG, both in base64. */
export function jpegOfShot({ data }: { data: string }, quality: number): string {
  return trueColours(nativeImage.createFromBuffer(Buffer.from(data, "base64"))).toJPEG(quality).toString("base64");
}
