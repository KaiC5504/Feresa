/** Those of the window itself: every other font leaves what it lacks to Geist. */
const ALWAYS = ["Geist", "Geist Mono", "Fraunces Variable"];
/** How the browser writes the range of a Latin subset, which every chosen font has. */
const LATIN = /^U\+0+-0*FF\b|\bU\+20-7E\b/i;

/**
 * Each weight of a fitted font is its own file, and every file that arrives after the first paint
 * makes the browser lay out and draw all its text again. Loading the Latin weights before the first
 * render, or before a font is changed, gives one paint with all of them; a slow file is waited for at
 * most `cap` ms. The title font comes too, or the first page title shown (such as the start page's) is
 * drawn in Georgia and then swapped, shifting it.
 */
export function loadFonts(chosen: string[] = [], cap = 300): Promise<unknown> {
  const wanted = new Set([...ALWAYS, ...chosen]);
  const latin: Promise<unknown>[] = [];
  document.fonts?.forEach((face) => {
    if (wanted.has(face.family.replace(/"/g, "")) && LATIN.test(face.unicodeRange)) latin.push(face.load());
  });
  return Promise.race([Promise.allSettled(latin), new Promise((done) => setTimeout(done, cap))]);
}
