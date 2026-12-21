"""Builds the window's fitted Geist and Geist Mono into apps/desktop/src/styles/fitted.

Geist ships without hinting, so Windows draws its stems between pixels and the text looks soft.
This cuts a static copy of each weight the window uses from the Fontsource variable files and
runs ttfautohint over it, keeping Fontsource's subsets and their unicode ranges.

Needs: pip install fonttools brotli ttfautohint-py
Run from the repo root after `npm install` in apps/desktop: python tools/fit-fonts.py
"""

import io
import re
from pathlib import Path

import ttfautohint
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

ROOT = Path(__file__).resolve().parent.parent
FONTSOURCE = ROOT / "apps/desktop/node_modules/@fontsource-variable"
OUT = ROOT / "apps/desktop/src/styles/fitted"
WEIGHTS = (400, 500, 550, 600, 650, 700)
FAMILIES = (("geist", "Geist"), ("geist-mono", "Geist Mono"))

FACE = re.compile(r"url\(\./files/([^)]+)\).*?unicode-range:\s*([^;]+);", re.S)


def instance(src: Path, weight: int) -> bytes:
    font = instantiateVariableFont(TTFont(src), {"wght": weight}, updateFontNames=False)
    font.flavor = None
    buf = io.BytesIO()
    font.save(buf)
    return buf.getvalue()


def fit(src: Path, weight: int, reference: bytes) -> bytes:
    plain = instance(src, weight)
    options = dict(reference_buffer=reference, hint_composites=True, windows_compatibility=True)
    try:
        hinted = ttfautohint.ttfautohint(in_buffer=plain, **options)
    except ttfautohint.TAError:
        # A subset without the letters ttfautohint measures still takes the reference's measurements.
        hinted = ttfautohint.ttfautohint(in_buffer=plain, symbol=True, **options)
    out = TTFont(io.BytesIO(hinted))
    out.flavor = "woff2"
    buf = io.BytesIO()
    out.save(buf)
    return buf.getvalue()


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for old in OUT.glob("*.woff2"):
        old.unlink()
    css = ["/* Made by tools/fit-fonts.py; run it again rather than editing this file. */\n"]
    for package, family in FAMILIES:
        index = (FONTSOURCE / package / "index.css").read_text(encoding="utf-8")
        files = FONTSOURCE / package / "files"
        (OUT / f"LICENSE-{package}.txt").write_bytes((FONTSOURCE / package / "LICENSE").read_bytes())
        # One set of measurements keeps every subset's stems and heights on the same pixels as the Latin.
        references = {w: instance(files / f"{package}-latin-wght-normal.woff2", w) for w in WEIGHTS}
        for file, ranges in FACE.findall(index):
            subset = file.removesuffix("-wght-normal.woff2")
            for weight in WEIGHTS:
                name = f"{subset}-{weight}.woff2"
                (OUT / name).write_bytes(fit(files / file, weight, references[weight]))
                css.append(
                    "@font-face {\n"
                    f'  font-family: "{family}";\n'
                    "  font-style: normal;\n"
                    "  font-display: swap;\n"
                    f"  font-weight: {weight};\n"
                    f'  src: url("./fitted/{name}") format("woff2");\n'
                    f"  unicode-range: {ranges.strip()};\n"
                    "}\n"
                )
    (OUT.parent / "fitted.css").write_text("\n".join(css), encoding="utf-8", newline="\n")
    print(f"{len(list(OUT.glob('*.woff2')))} files in {OUT}")


if __name__ == "__main__":
    main()
