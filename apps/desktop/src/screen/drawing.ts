/** Puts the pictures of a video on `canvas`, and tells how it goes. */
export function createDrawing(canvas: HTMLCanvasElement, context: CanvasRenderingContext2D) {
  let changes = 0;
  let changed = 0;
  return {
    draw(frame: VideoFrame) {
      if (canvas.width !== frame.displayWidth || canvas.height !== frame.displayHeight) {
        canvas.width = frame.displayWidth;
        canvas.height = frame.displayHeight;
      }
      context.drawImage(frame, 0, 0);
      frame.close();
      changes++;
      changed = performance.now();
    },
    /** A JPEG as a data address, `scale` of its size, `turned` a quarter to the left or not; none before the first picture. */
    picture(scale: number, turned = false): string | undefined {
      if (changes === 0) return undefined;
      const width = Math.round(canvas.width * scale);
      const height = Math.round(canvas.height * scale);
      const small = document.createElement("canvas");
      small.width = turned ? height : width;
      small.height = turned ? width : height;
      const on = small.getContext("2d")!;
      on.imageSmoothingQuality = "high";
      if (turned) {
        on.translate(0, width);
        on.rotate(-Math.PI / 2);
      }
      on.drawImage(canvas, 0, 0, width, height);
      return small.toDataURL("image/jpeg", 0.85);
    },
    /** How often the picture changed. */
    changes: () => changes,
    /** For how long it has not changed, in ms; none before the first one. */
    stillFor: () => (changes === 0 ? undefined : performance.now() - changed),
  };
}
