"""Builds the window's fonts into apps/desktop/src/styles/fitted: Geist, and those the Appearance page offers.

They ship without hinting, so Windows draws their stems between pixels and the text looks soft.
This cuts a static copy of each weight the window uses from the Fontsource files and runs
ttfautohint over it, keeping Fontsource's subsets and their unicode ranges. Only Geist has all
its subsets: what another font lacks is drawn in Geist.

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
MODULES = ROOT / "apps/desktop/node_modules"
OUT = ROOT / "apps/desktop/src/styles/fitted"
WEIGHTS = (400, 500, 550, 600, 650, 700)
STATIC_WEIGHTS = (400, 500, 600, 700)
WHOLE = {"geist", "geist-mono"}
# Their licences reserve the name for the unchanged font, so these are copied as they are.
UNCHANGED = {"mona-sans", "ibm-plex-sans", "ibm-plex-mono", "cascadia-code", "monaspace-neon"}
VARIABLE = (
    ("geist", "Geist"),
    ("geist-mono", "Geist Mono"),
    ("inter", "Inter"),
    ("dm-sans", "DM Sans"),
    ("mona-sans", "Mona Sans"),
    ("ibm-plex-sans", "IBM Plex Sans"),
    ("jetbrains-mono", "JetBrains Mono"),
    ("cascadia-code", "Cascadia Code"),
    ("monaspace-neon", "Monaspace Neon"),
)
STATIC = (("commit-mono", "Commit Mono"), ("ibm-plex-mono", "IBM Plex Mono"))

FACE = re.compile(r"url\(\./files/([^)]+)\).*?unicode-range:\s*([^;]+);", re.S)


def plain(src: Path, weight: int | None) -> bytes:
    """An uncompressed copy, cut at `weight` from a variable font."""
    font = TTFont(src)
    if weight is not None:
        font = instantiateVariableFont(font, {"wght": weight}, updateFontNames=False)
    font.flavor = None
    buf = io.BytesIO()
    font.save(buf)
    return buf.getvalue()


def fit(font: bytes, reference: bytes) -> bytes:
    options = dict(reference_buffer=reference, hint_composites=True, windows_compatibility=True)
    try:
        hinted = ttfautohint.ttfautohint(in_buffer=font, **options)
    except ttfautohint.TAError:
        # A subset without the letters ttfautohint measures still takes the reference's measurements.
        hinted = ttfautohint.ttfautohint(in_buffer=font, symbol=True, **options)
    out = TTFont(io.BytesIO(hinted))
    out.flavor = "woff2"
    buf = io.BytesIO()
    out.save(buf)
    return buf.getvalue()


def subsets(package: str, css: str) -> list[tuple[str, str]]:
    found = [(file, " ".join(ranges.split())) for file, ranges in FACE.findall(css)]
    if package in WHOLE:
        return found
    return [(file, ranges) for file, ranges in found if re.match(rf"{package}-latin(-ext)?-(wght|\d)", file)]


def face(family: str, weight: str, name: str, ranges: str) -> str:
    return (
        "@font-face {\n"
        f'  font-family: "{family}";\n'
        "  font-style: normal;\n"
        "  font-display: swap;\n"
        f"  font-weight: {weight};\n"
        f'  src: url("./fitted/{name}") format("woff2");\n'
        f"  unicode-range: {ranges};\n"
        "}\n"
    )


def variable(package: str, family: str, home: Path) -> list[str]:
    files = home / "files"
    index = (home / "index.css").read_text(encoding="utf-8")
    css = []
    if package in UNCHANGED:
        low, high = re.search(r"font-weight: (\d+) (\d+);", index).groups()
        for file, ranges in subsets(package, index):
            (OUT / file).write_bytes((files / file).read_bytes())
            css.append(face(family, f"{low} {high}", file, ranges))
        return css
    # One set of measurements keeps every subset's stems and heights on the same pixels as the Latin.
    references = {w: plain(files / f"{package}-latin-wght-normal.woff2", w) for w in WEIGHTS}
    for file, ranges in subsets(package, index):
        for weight in WEIGHTS:
            name = f"{file.removesuffix('-wght-normal.woff2')}-{weight}.woff2"
            (OUT / name).write_bytes(fit(plain(files / file, weight), references[weight]))
            css.append(face(family, str(weight), name, ranges))
    return css


def static(package: str, family: str, home: Path) -> list[str]:
    files = home / "files"
    css = []
    for weight in STATIC_WEIGHTS:
        reference = plain(files / f"{package}-latin-{weight}-normal.woff2", None)
        for file, ranges in subsets(package, (home / f"{weight}.css").read_text(encoding="utf-8")):
            name = file.replace("-normal", "")
            whole = files / file
            (OUT / name).write_bytes(whole.read_bytes() if package in UNCHANGED else fit(plain(whole, None), reference))
            css.append(face(family, str(weight), name, ranges))
    return css


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for old in OUT.glob("*.woff2"):
        old.unlink()
    css = ["/* Made by tools/fit-fonts.py; run it again rather than editing this file. */\n"]
    for scope, families, build in (("@fontsource-variable", VARIABLE, variable), ("@fontsource", STATIC, static)):
        for package, family in families:
            home = MODULES / scope / package
            (OUT / f"LICENSE-{package}.txt").write_bytes((home / "LICENSE").read_bytes())
            css += build(package, family, home)
    (OUT.parent / "fitted.css").write_text("\n".join(css), encoding="utf-8", newline="\n")
    print(f"{len(list(OUT.glob('*.woff2')))} files in {OUT}")


if __name__ == "__main__":
    main()
