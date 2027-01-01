#!/usr/bin/env python3
"""Writes the licences of every crate and font in the programs into one file.

    python3 packaging/licenses.py <target> <output>

The packages carry that file, as most licences ask for their text and copyright lines to come with
the program. A crate that ships no licence text gets the standard one; a licence unknown here stops
the build, so that somebody looks at it. Only Python's own library and cargo are used.
"""

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PROGRAMS = ("citrustool", "citrustool-gui")
# fonts a crate builds in without their licence, by the crate's name: the text in licenses/
FONTS = {"sctk-adwaita": "OFL-Cantarell"}
# crates known to ship a text of the GPL family, and why that is so
COPYLEFT = {
    "wayland-protocols-plasma": "some of its interface descriptions, such as blur.xml, are "
    "LGPL-2.1-or-later; their source is in the crate",
}
GPL_TITLE = re.compile(r"^\s*GNU (LESSER |AFFERO |LIBRARY )?GENERAL PUBLIC LICENSE", re.MULTILINE)
LICENCE_FILE = re.compile(r"(un)?licen[sc]e|copying|copyright|notice|ofl|ufl", re.IGNORECASE)

MIT = """MIT License

Copyright (c) {holders}

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
"""


def shipped(target):
    """The crates linked into the programs for `target`, without build and test dependencies."""
    command = ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target]
    out = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, check=True).stdout
    meta = json.loads(out)
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    own = set(meta["workspace_members"])
    todo = [i for i in own if packages[i]["name"] in PROGRAMS]
    seen = set()
    while todo:
        i = todo.pop()
        if i in seen:
            continue
        seen.add(i)
        for dep in nodes[i]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                todo.append(dep["pkg"])
    crates = [packages[i] for i in seen - own]
    return sorted(crates, key=lambda p: (p["name"], p["version"]))


def read(path):
    text = path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n")
    return "\n".join(line.rstrip() for line in text.split("\n")).strip("\n") + "\n"


def texts_of(crate):
    """The licence texts a crate ships, wherever they lie in it, and those beside its fonts."""
    folder = Path(crate["manifest_path"]).parent
    found = set()
    if crate["license_file"]:
        found.add((folder / crate["license_file"]).resolve())
    for path in folder.rglob("*"):
        if not path.is_file() or path.suffix.lower() in (".rs", ".py", ".html", ".json", ".toml"):
            continue
        font_text = path.suffix.lower() == ".txt" and any(path.parent.glob("*.ttf"))
        if LICENCE_FILE.match(path.name) or font_text:
            found.add(path.resolve())
    # an offered GPL is not the one taken
    texts = [read(p) for p in sorted(found) if "gpl" not in p.name.lower()]
    name = crate["name"]
    if any(GPL_TITLE.search(text) for text in texts) and name not in COPYLEFT:
        sys.exit(f"{name} ships a licence of the GPL family: see what it is for, and add it to COPYLEFT")
    for font in [p for kind in ("*.ttf", "*.otf", "*.ttc") for p in folder.rglob(kind)]:
        if {"tests", "examples", "benches"} & set(font.relative_to(folder).parts):
            continue
        if not any(font.parent.glob("*.txt")) and name not in FONTS:
            sys.exit(f"{name} holds {font.name} without its licence: add that to FONTS")
    if name in FONTS:
        texts.append(read(ROOT / f"packaging/licenses/{FONTS[name]}.txt"))
    return texts


def standard(crate):
    """The standard text of a licence a crate names without shipping it."""
    name = f"{crate['name']} {crate['version']}"
    expression = crate["license"]
    if not expression:
        sys.exit(f"{name} names no licence and ships none")
    parts = [p.strip(" ()") for p in re.split(r"\bAND\b", expression.replace("/", " OR "))]
    texts = []
    for part in parts:
        offered = {p.strip(" ()") for p in re.split(r"\bOR\b", part)}
        if "Apache-2.0" in offered:
            texts.append(read(ROOT / "LICENSE-APACHE"))
        elif "MIT" in offered:
            holders = ", ".join(a.split(" <")[0] for a in crate["authors"])
            texts.append(MIT.format(holders=holders or f"the authors of {crate['name']}"))
        else:
            known = [o for o in sorted(offered) if (ROOT / f"packaging/licenses/{o}.txt").is_file()]
            if not known:
                sys.exit(f"{name}: no text for its licence {expression!r}; add it to packaging/licenses")
            texts.append(read(ROOT / f"packaging/licenses/{known[0]}.txt"))
    return texts


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    target, out = sys.argv[1:]
    crates = shipped(target)
    # one entry for each text, with everything under it
    users = {}
    for crate in crates:
        name = f"{crate['name']} {crate['version']} ({crate['license'] or 'see below'})"
        for text in dict.fromkeys(texts_of(crate) or standard(crate)):
            label = name
            if GPL_TITLE.search(text):
                label += f": {COPYLEFT[crate['name']]}"
            key = " ".join(text.split())
            users.setdefault(key, (text, []))[1].append(label)
    fonts = ROOT / "crates/citrustool-gui/assets/fonts"
    for label, file in (
        ("the font Roboto Flex", "OFL-RobotoFlex.txt"),
        ("the font Material Symbols", "LICENSE-MaterialSymbols.txt"),
    ):
        text = read(fonts / file)
        users.setdefault(" ".join(text.split()), (text, []))[1].append(label)
    apache = read(ROOT / "LICENSE-APACHE")
    users.setdefault(" ".join(apache.split()), (apache, []))[1].append(
        "the Rust standard library (MIT OR Apache-2.0)"
    )
    lines = [
        "CitrusTool: licences of the parts it is made of",
        "",
        "CitrusTool itself is licensed under MIT OR Apache-2.0 (LICENSE-MIT, LICENSE-APACHE).",
        "Its programs hold the crates and fonts below. The source of a crate is at",
        "https://crates.io/crates/<name>/<version>; none of them was changed.",
        "",
    ]
    rule = "=" * 80
    for text, labels in sorted(users.values(), key=lambda u: (-len(u[1]), u[1][0].lower())):
        lines += [rule, *sorted(labels, key=str.lower), rule, "", text]
    with open(out, "w", encoding="utf-8", newline="\n") as file:
        file.write("\n".join(lines))
    print(f"{len(crates)} crates, {len(users)} texts: {out}")


if __name__ == "__main__":
    main()
