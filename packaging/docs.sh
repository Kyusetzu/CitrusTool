#!/usr/bin/env bash
# Puts what every package carries beside the programs into a folder: the guides, the dump script
# and all licences, at the places the links between them expect.
#
#     packaging/docs.sh <target> <folder>
set -euo pipefail
target="$1"
out="$2"
root="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
cd "$root"

while read -r file; do
  mkdir -p "$out/$(dirname "$file")"
  cp "$file" "$out/$file"
done <<'FILES'
README.md
LICENSE-MIT
LICENSE-APACHE
THIRD-PARTY-NOTICES.md
assets/logo/citrustool.svg
docs/install.md
docs/keys.md
docs/formats.md
docs/screenshots/gui-28-material-you-image-simple-light.png
tools/gm9/CitrusToolDump.lua
FILES

# Windows may have a python3 that only opens the store
python=python3
"$python" -c "" 2>/dev/null || python=python
"$python" packaging/licenses.py "$target" "$out/THIRD-PARTY-LICENSES.txt"
"$python" packaging/links.py "$out"
