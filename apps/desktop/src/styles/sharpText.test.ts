import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const src = join(__dirname, "..");
const styles = (readdirSync(src, { recursive: true, encoding: "utf8" }) as string[])
  .filter((file) => /\.(css|tsx?)$/.test(file) && !/\.test\.tsx?$/.test(file))
  .map((file) => ({ file, text: readFileSync(join(src, file), "utf8") }));

describe("sharp text", () => {
  it("has no backdrop-filter, which turns ClearType off in the whole window", () => {
    const using = styles.filter(({ text }) => /backdrop-?filter/i.test(text)).map(({ file }) => file);
    expect(using).toEqual([]);
  });

  it("sets the UI and code in the fitted Geist, not the unhinted variable font", () => {
    const tokens = readFileSync(join(src, "styles/tokens.css"), "utf8");
    expect(tokens).toMatch(/--font-ui: "Geist",/);
    expect(tokens).toMatch(/--font-code: "Geist Mono",/);
    const fitted = readFileSync(join(src, "styles/fitted.css"), "utf8");
    const faces = new Set(
      [...fitted.matchAll(/font-family: "([^"]+)";\s+font-style: normal;\s+font-display: swap;\s+font-weight: (\d+);/g)].map(
        ([, family, weight]) => `${family} ${weight}`,
      ),
    );
    for (const family of ["Geist", "Geist Mono"]) {
      for (const weight of [400, 500, 550, 600, 650, 700]) expect(faces).toContain(`${family} ${weight}`);
    }
  });
});
