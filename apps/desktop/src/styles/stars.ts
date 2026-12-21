/** The same numbers in 0..1 for the same seed, so every start draws the same sky. */
export function seeded(seed: number): () => number {
  let state = seed;
  return () => (state = (state * 16807) % 2147483647) / 2147483647;
}

function svgUrl(svg: string): string {
  return `url("data:image/svg+xml,${encodeURIComponent(svg)}")`;
}

/**
 * A square of faint stars that repeats across a background, one star for each `per` square
 * pixels, with `sparkles` four-pointed ones among them.
 */
export function starTile(size: number, per: number, seed: number, sparkles = 0): string {
  const next = seeded(seed);
  let dots = "";
  for (let i = 0; i < Math.round((size * size) / per); i++) {
    const x = next() * size;
    const y = next() * size;
    const r = 0.3 + next() * 0.55;
    // Two draws multiplied, so most stars stay dim and only a few are bright.
    const opacity = 0.12 + next() * next() * 0.6;
    dots += `<circle cx='${x.toFixed(1)}' cy='${y.toFixed(1)}' r='${r.toFixed(2)}' fill-opacity='${opacity.toFixed(2)}'/>`;
  }
  let crosses = "";
  for (let i = 0; i < sparkles; i++) {
    const x = next() * size;
    const y = next() * size;
    const k = 1.6 + next();
    crosses += `<path d='M${(x - k).toFixed(1)} ${y.toFixed(1)}h${(2 * k).toFixed(1)}M${x.toFixed(1)} ${(y - k).toFixed(1)}v${(2 * k).toFixed(1)}'/>`;
  }
  return svgUrl(
    `<svg xmlns='http://www.w3.org/2000/svg' width='${size}' height='${size}' fill='white'>${dots}` +
      `<g stroke='white' stroke-opacity='.35' stroke-width='.7' stroke-linecap='round'>${crosses}</g></svg>`,
  );
}

/**
 * A strip of stars along a button's top and bottom edges, clear of its label. It repeats across
 * the button and scales to the button's height.
 */
function edgeTile(seed: number, brightness: number): string {
  const next = seeded(seed);
  let dots = "";
  for (let i = 0; i < 8; i++) {
    const x = (i + 0.15 + next() * 0.7) * (97 / 8);
    const y = i % 2 === 0 ? 2.5 + next() * 4 : 27.5 + next() * 4;
    const r = 0.35 + next() * 0.2;
    const opacity = (0.4 + next() * 0.5) * brightness;
    dots += `<circle cx='${x.toFixed(1)}' cy='${y.toFixed(1)}' r='${r.toFixed(2)}' fill-opacity='${opacity.toFixed(2)}'/>`;
  }
  return svgUrl(`<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 97 34' fill='white'>${dots}</svg>`);
}

const mark = svgUrl(
  "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 30 34' fill='white'>" +
    "<path d='M2 6L12 3L24 7' fill='none' stroke='white' stroke-opacity='.35' stroke-width='.6'/>" +
    "<circle cx='2' cy='6' r='.9'/><circle cx='12' cy='3' r='.9'/><circle cx='24' cy='7' r='.9'/></svg>",
);

/**
 * Each background is two tiles whose sizes share no factor, so together they only repeat every
 * 611,161 px and no grid shows. The frame, under the sidebar, holds twice as many stars as the island.
 * Primary buttons carry a small constellation over their edge stars; the others only fainter edge stars.
 */
export function applyStars(root: HTMLElement) {
  root.style.setProperty("--stars-page", `${starTile(613, 9000, 41)}, ${starTile(997, 9000, 43, 4)}`);
  root.style.setProperty("--stars-frame", `${starTile(613, 4500, 61)}, ${starTile(997, 4500, 67, 8)}`);
  const edge = "left center / auto 100% repeat-x";
  root.style.setProperty("--stars-primary", `${mark} left 10px top 0 / auto 100% no-repeat, ${edgeTile(71, 1)} ${edge}`);
  root.style.setProperty("--stars-quiet", `${edgeTile(73, 0.5)} ${edge}`);
}
