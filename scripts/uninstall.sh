#!/bin/sh
# Removes what scripts/install.sh installed: the programs (and the terminal UI of older versions)
# and the GUI's desktop entry and icon. Keys, the seed database and settings in ~/.config/citrustool stay where they are.
set -eu

if command -v cargo >/dev/null 2>&1; then
    for crate in citrustool citrustool-tui citrustool-gui; do
        cargo uninstall "$crate" 2>/dev/null && echo "==> removed $crate" || true
    done
fi

data="${XDG_DATA_HOME:-$HOME/.local/share}"
rm -f "$data/applications/citrustool-gui.desktop" "$data/icons/hicolor/scalable/apps/citrustool.svg"
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$data/applications" >/dev/null 2>&1 || true
fi
echo "==> done; ~/.config/citrustool was left alone"
