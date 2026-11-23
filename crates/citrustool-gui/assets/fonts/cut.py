"""Cuts the embedded fonts from the variable originals (run once by hand, not at build time).

egui draws static fonts only, so:
- Roboto Flex is instanced at wght 400, 500 and 600 with every other axis at its default;
- Material Symbols Rounded is reduced to the symbols in `src/icons.rs` and instanced outlined
  (FILL 0) and filled (FILL 1) at wght 400, opsz 24, GRAD 0, without its ligature tables.

Needs fontTools (4.68 used). Usage, with the paths of the downloaded originals (see SOURCES.md):

    python3 -I cut.py ROBOTO_FLEX.ttf SYMBOLS.ttf SYMBOLS.codepoints ICONS_RS OUT_DIR
"""

import re
import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

ROBOTO = {400: "RobotoFlex-Regular.ttf", 500: "RobotoFlex-Medium.ttf", 600: "RobotoFlex-SemiBold.ttf"}
SYMBOLS = {0: "MaterialSymbolsRounded-Outlined.ttf", 1: "MaterialSymbolsRounded-Filled.ttf"}
ICON_LINE = re.compile(r'^\s*\w+ = "([a-z0-9_]+)" 0x([0-9a-f]+),$', re.M)


def pinned(font, wanted):
    """`font` with every axis pinned: the values in `wanted`, the rest at their defaults."""
    axes = {a.axisTag: a.defaultValue for a in font["fvar"].axes}
    unknown = set(wanted) - set(axes)
    if unknown:
        sys.exit(f"no such axes: {sorted(unknown)}")
    axes.update(wanted)
    static = instancer.instantiateVariableFont(font, axes)
    if "fvar" in static:
        sys.exit("instance still has variation axes")
    return static


def icon_code_points(icons_rs, codepoints):
    """The code points of the symbols in `icons_rs`, each checked against the official file."""
    official = {}
    for line in Path(codepoints).read_text(encoding="ascii").splitlines():
        name, code = line.split()
        official.setdefault(name, int(code, 16))
    table = ICON_LINE.findall(Path(icons_rs).read_text(encoding="utf-8"))
    if not table:
        sys.exit("no icons found in the table")
    points = []
    for name, code in table:
        if official.get(name) != int(code, 16):
            sys.exit(f"{name}: 0x{code} is not its official code point")
        points.append(int(code, 16))
    return points


def main(roboto, symbols, codepoints, icons_rs, out):
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    for weight, name in ROBOTO.items():
        static = pinned(TTFont(roboto), {"wght": weight})
        static.save(out / name)

    points = icon_code_points(icons_rs, codepoints)
    font = TTFont(symbols)
    options = subset.Options()
    options.layout_features = []
    options.ignore_missing_unicodes = False
    subsetter = subset.Subsetter(options)
    subsetter.populate(unicodes=points)
    subsetter.subset(font)
    cuts = {}
    for fill, name in SYMBOLS.items():
        # re-read the subset each time: instancing changes the font in place
        font.save(out / name)
        static = pinned(TTFont(out / name), {"FILL": fill, "wght": 400, "opsz": 24, "GRAD": 0})
        cmap = static.getBestCmap()
        missing = [hex(p) for p in points if p not in cmap]
        if missing:
            sys.exit(f"{name}: missing {missing}")
        static.save(out / name)
        cuts[fill] = static
    glyf = [cuts[f]["glyf"] for f in SYMBOLS]
    if all(glyf[0][g].getCoordinates(glyf[0])[0] == glyf[1][g].getCoordinates(glyf[1])[0]
           for g in cuts[0].getGlyphOrder()):
        sys.exit("outlined and filled cuts have the same outlines")
    for name in [*ROBOTO.values(), *SYMBOLS.values()]:
        print(f"{name}: {(out / name).stat().st_size} bytes")


if __name__ == "__main__":
    if len(sys.argv) != 6:
        sys.exit(__doc__)
    main(*sys.argv[1:])
