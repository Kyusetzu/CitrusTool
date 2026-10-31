#!/bin/sh
# Builds and installs CitrusTool from this checkout with cargo.
#
#   scripts/install.sh            both programs: citrustool and citrustool-gui
#   scripts/install.sh gui        only the named ones (cli, gui)
#
# The programs go to cargo's bin folder (~/.cargo/bin unless CARGO_INSTALL_ROOT or CARGO_HOME
# say otherwise). On Linux the GUI also gets a desktop entry and an icon in ~/.local/share, so it
# shows up in the application menu. The icon follows the desktop's light or dark preference
# (GNOME or KDE); CITRUSTOOL_ICON=light or dark picks one by hand. Keys and settings in
# ~/.config/citrustool are never touched.
set -eu

# Prints "dark" when the desktop prefers a dark theme, "light" when it prefers a light one.
desktop_theme() {
    if command -v gsettings >/dev/null 2>&1 &&
        gsettings get org.gnome.desktop.interface color-scheme 2>/dev/null | grep -q dark; then
        echo dark
        return
    fi
    for kread in kreadconfig6 kreadconfig5; do
        if command -v "$kread" >/dev/null 2>&1; then
            case "$("$kread" --group General --key ColorScheme 2>/dev/null)" in
                *[Dd]ark*) echo dark ;;
                *) echo light ;;
            esac
            return
        fi
    done
    echo light
}

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)

if ! command -v cargo >/dev/null 2>&1; then
    echo "cargo not found: install Rust from https://rustup.rs first" >&2
    exit 1
fi

if [ "$#" -eq 0 ]; then
    set -- cli gui
fi

for part in "$@"; do
    case "$part" in
        cli) crate=citrustool ;;
        gui) crate=citrustool-gui ;;
        *)
            echo "unknown part '$part' (expected cli or gui)" >&2
            exit 2
            ;;
    esac
    echo "==> installing $crate"
    cargo install --locked --force --path "$root/crates/$crate"
done

bin_dir="${CARGO_INSTALL_ROOT:-${CARGO_HOME:-$HOME/.cargo}}/bin"

# the terminal UI is gone; an older install of it would linger and no longer be updated
if [ -e "$bin_dir/citrustool-tui" ]; then
    cargo uninstall citrustool-tui >/dev/null 2>&1 && echo "==> removed the old citrustool-tui"
fi

case " $* " in
    *" gui "*)
        if [ "$(uname -s)" = Linux ]; then
            data="${XDG_DATA_HOME:-$HOME/.local/share}"
            mkdir -p "$data/applications" "$data/icons/hicolor/scalable/apps"
            sed "s|@BIN@|$bin_dir/citrustool-gui|" \
                "$root/packaging/linux/citrustool-gui.desktop.in" \
                >"$data/applications/citrustool-gui.desktop"
            theme="${CITRUSTOOL_ICON:-$(desktop_theme)}"
            case "$theme" in
                light | dark) ;;
                *)
                    echo "unknown CITRUSTOOL_ICON '$theme' (expected light or dark)" >&2
                    exit 2
                    ;;
            esac
            cp "$root/assets/logo/citrustool-$theme.svg" \
                "$data/icons/hicolor/scalable/apps/citrustool.svg"
            if command -v update-desktop-database >/dev/null 2>&1; then
                update-desktop-database "$data/applications" >/dev/null 2>&1 || true
            fi
            if command -v gtk-update-icon-cache >/dev/null 2>&1; then
                gtk-update-icon-cache -q -t "$data/icons/hicolor" >/dev/null 2>&1 || true
            fi
            # running desktops keep the icons they found at login; these make KDE look again, so
            # the menu and the taskbar show the logo without logging out
            if command -v kbuildsycoca6 >/dev/null 2>&1; then
                kbuildsycoca6 >/dev/null 2>&1 || true
            fi
            if command -v dbus-send >/dev/null 2>&1; then
                dbus-send --session --type=signal /KIconLoader \
                    org.kde.KIconLoader.iconChanged int32:0 >/dev/null 2>&1 || true
            fi
            echo "==> desktop entry: $data/applications/citrustool-gui.desktop ($theme icon)"
        fi
        ;;
esac

echo "==> done; the programs are in $bin_dir"
case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *) echo "    note: $bin_dir is not on your PATH" ;;
esac
