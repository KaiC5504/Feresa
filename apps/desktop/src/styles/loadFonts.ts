/**
 * Each weight of the fitted Geist is its own file, and every file that arrives after the first paint
 * makes the browser lay out and draw all Geist text again. Loading the Latin weights before the first
 * render gives one paint with all of them; a slow file is waited for at most `cap` ms. The title font
 * comes too, or the first page title shown (such as the start page's) is drawn in Georgia and then
 * swapped, shifting it.
 */
export function loadFonts(cap = 300): Promise<unknown> {
  const latin: Promise<unknown>[] = [];
  document.fonts.forEach((face) => {
    // The browser writes Fontsource's Latin range, U+0000-00FF first, as U+0-FF.
    if (/^"?(Geist|Fraunces)/.test(face.family) && /^U\+0+-0*FF\b/i.test(face.unicodeRange)) latin.push(face.load());
  });
  return Promise.race([Promise.allSettled(latin), new Promise((done) => setTimeout(done, cap))]);
}
