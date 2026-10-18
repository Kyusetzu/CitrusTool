#!/bin/sh
# Builds and installs CitrusTool from this checkout with cargo.
#
#   scripts/install.sh            all three programs: citrustool, citrustool-tui, citrustool-gui
#   scripts/install.sh gui tui    only the named ones (cli, tui, gui)
#
# The programs go to cargo's bin folder (~/.cargo/bin unless CARGO_INSTALL_ROOT or CARGO_HOME
# say otherwise). On Linux the GUI also gets a desktop entry and an icon in ~/.local/share, so it
# shows up in the application menu. Keys and settings in ~/.config/citrustool are never touched.
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)

if ! command -v cargo >/dev/null 2>&1; then
    echo "cargo not found: install Rust from https://rustup.rs first" >&2
    exit 1
fi

if [ "$#" -eq 0 ]; then
    set -- cli tui gui
fi

for part in "$@"; do
    case "$part" in
        cli) crate=citrustool ;;
        tui) crate=citrustool-tui ;;
        gui) crate=citrustool-gui ;;
        *)
            echo "unknown part '$part' (expected cli, tui or gui)" >&2
            exit 2
            ;;
    esac
    echo "==> installing $crate"
    cargo install --locked --force --path "$root/crates/$crate"
done

bin_dir="${CARGO_INSTALL_ROOT:-${CARGO_HOME:-$HOME/.cargo}}/bin"

case " $* " in
    *" gui "*)
        if [ "$(uname -s)" = Linux ]; then
            data="${XDG_DATA_HOME:-$HOME/.local/share}"
            mkdir -p "$data/applications" "$data/icons/hicolor/scalable/apps"
            sed "s|@BIN@|$bin_dir/citrustool-gui|" \
                "$root/packaging/linux/citrustool-gui.desktop.in" \
                >"$data/applications/citrustool-gui.desktop"
            cp "$root/packaging/linux/citrustool.svg" "$data/icons/hicolor/scalable/apps/citrustool.svg"
            if command -v update-desktop-database >/dev/null 2>&1; then
                update-desktop-database "$data/applications" >/dev/null 2>&1 || true
            fi
            if command -v gtk-update-icon-cache >/dev/null 2>&1; then
                gtk-update-icon-cache -q -t "$data/icons/hicolor" >/dev/null 2>&1 || true
            fi
            echo "==> desktop entry: $data/applications/citrustool-gui.desktop"
        fi
        ;;
esac

echo "==> done; the programs are in $bin_dir"
case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *) echo "    note: $bin_dir is not on your PATH" ;;
esac
