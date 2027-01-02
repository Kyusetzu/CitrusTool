#!/usr/bin/env python3
"""Checks that the links between the documents of a folder lead somewhere.

    python3 packaging/links.py <folder>

Web addresses are not followed; a link to a heading wants that heading.
"""

import re
import sys
from pathlib import Path

LINK = re.compile(r"\]\(([^)\s]+)\)|(?:src|href)=\"([^\"]+)\"")


def headings(text):
    """The names GitHub gives the headings of a document."""
    found = set()
    for line in text.split("\n"):
        if line.startswith("#"):
            name = re.sub(r"[`*_]", "", line.lstrip("#").strip().lower())
            found.add(re.sub(r"[^\w\- ]", "", name).replace(" ", "-"))
    return found


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    root = Path(sys.argv[1])
    broken = []
    for doc in sorted(root.rglob("*.md")):
        for link in LINK.findall(doc.read_text(encoding="utf-8")):
            to = link[0] or link[1]
            if re.match(r"[a-z]+:", to):
                continue
            path, _, heading = to.partition("#")
            file = doc.parent / path if path else doc
            if not file.exists():
                broken.append(f"{doc.relative_to(root)}: {to} is not there")
            elif heading and heading not in headings(file.read_text(encoding="utf-8")):
                broken.append(f"{doc.relative_to(root)}: {to} has no such heading")
    if broken:
        sys.exit("\n".join(broken))


if __name__ == "__main__":
    main()
