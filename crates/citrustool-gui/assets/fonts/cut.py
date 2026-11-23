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
from fontTools.pens.recordingPen import RecordingPen
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

ROBOTO = {400: "Regular", 500: "Medium", 600: "SemiBold"}
SYMBOLS = {0: "MaterialSymbolsRounded-Outlined.ttf", 1: "MaterialSymbolsRounded-Filled.ttf"}
ICON_LINE = re.compile(r'^\s*(\w+) = "([a-z0-9_]+)" 0x([0-9a-f]+),$', re.M)
SAME_WHEN_FILLED = re.compile(r"SAME_WHEN_FILLED: &\[Icon\] = &\[(.*?)\];", re.S)


def load(path):
    """The font at `path`; saving keeps its `head.modified` stamp, so re-cuts are byte-identical."""
    return TTFont(path, recalcTimestamp=False)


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


def named(font, family, style):
    """Names the instance `family` `style`. The instancer's own renaming (updateFontNames) needs
    STAT values for every axis, which Roboto Flex's parametric axes lack."""
    name = font["name"]
    name.removeNames(nameID=25)  # the variations PostScript prefix
    ribbi = style == "Regular"
    for name_id, value in {
        1: family if ribbi else f"{family} {style}",
        2: "Regular",
        3: f"{family.replace(' ', '')}-{style}",
        4: f"{family} {style}",
        6: f"{family.replace(' ', '')}-{style}",
        16: family,
        17: style,
    }.items():
        name.setName(value, name_id, 3, 1, 0x409)
        if name.getName(name_id, 1, 0, 0):
            name.setName(value, name_id, 1, 0, 0)


def icon_code_points(icons_rs, codepoints):
    """The code points of the symbols in `icons_rs` by variant, each checked against the official
    file, and the variants `icons_rs` lists as the same when filled."""
    official = {}
    for line in Path(codepoints).read_text(encoding="ascii").splitlines():
        name, code = line.split()
        official.setdefault(name, int(code, 16))
    table = ICON_LINE.findall(Path(icons_rs).read_text(encoding="utf-8"))
    if not table:
        sys.exit("no icons found in the table")
    points = {}
    for variant, name, code in table:
        if official.get(name) != int(code, 16):
            sys.exit(f"{name}: 0x{code} is not its official code point")
        points[variant] = int(code, 16)
    listed = SAME_WHEN_FILLED.search(Path(icons_rs).read_text(encoding="utf-8"))
    if not listed:
        sys.exit("no SAME_WHEN_FILLED list found")
    same = set(re.findall(r"Icon::(\w+)", listed.group(1)))
    return points, same


def main(roboto, symbols, codepoints, icons_rs, out):
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    for weight, style in ROBOTO.items():
        static = pinned(load(roboto), {"wght": weight})
        named(static, "Roboto Flex", style)
        static.save(out / f"RobotoFlex-{style}.ttf")

    by_variant, listed_same = icon_code_points(icons_rs, codepoints)
    points = list(by_variant.values())
    font = load(symbols)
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
        static = pinned(load(out / name), {"FILL": fill, "wght": 400, "opsz": 24, "GRAD": 0})
        cmap = static.getBestCmap()
        missing = [hex(p) for p in points if p not in cmap]
        if missing:
            sys.exit(f"{name}: missing {missing}")
        static.save(out / name)
        cuts[fill] = static
    def outline(fill, point):
        pen = RecordingPen()
        cut = cuts[fill]
        cut.getGlyphSet()[cut.getBestCmap()[point]].draw(pen)
        return pen.value

    same = {v for v, p in by_variant.items() if outline(0, p) == outline(1, p)}
    if same == set(by_variant):
        sys.exit("outlined and filled cuts have the same outlines")
    if same != listed_same:
        sys.exit(
            "SAME_WHEN_FILLED in icons.rs is out of date: "
            f"add {sorted(same - listed_same)}, remove {sorted(listed_same - same)}"
        )
    for name in [*(f"RobotoFlex-{s}.ttf" for s in ROBOTO.values()), *SYMBOLS.values()]:
        print(f"{name}: {(out / name).stat().st_size} bytes")


if __name__ == "__main__":
    if len(sys.argv) != 6:
        sys.exit(__doc__)
    main(*sys.argv[1:])
