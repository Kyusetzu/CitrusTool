# Installing CitrusTool

## What you need

| What | Where it comes from | Where it goes |
|---|---|---|
| Rust 1.95 or newer | [rustup.rs](https://rustup.rs) | Installed by rustup |
| The keys of your console | `tools/gm9/CitrusToolDump.lua`, run in GodMode9 on your 3DS | Setup writes them to the config folder (below) |
| `seeddb.bin` (only for seed-encrypted titles) | Written by the same GodMode9 script | Next to the keys; Setup copies it |
| An emulator to play the result | AzaharPlus or Azahar | Install the built CIA with *File > Install CIA…* |

On Linux the GUI needs a desktop session (X11 or Wayland) and a graphics driver with OpenGL.

## Linux: the install script

```sh
scripts/install.sh            # citrustool, citrustool-tui and citrustool-gui
scripts/install.sh gui        # only the GUI (parts: cli, tui, gui)
```

The script runs `cargo install --locked` for each program, which puts them in `~/.cargo/bin`
(or `$CARGO_INSTALL_ROOT/bin`). For the GUI it also writes

- `~/.local/share/applications/citrustool-gui.desktop`, so CitrusTool shows up in the application menu,
- `~/.local/share/icons/hicolor/scalable/apps/citrustool.svg`, its icon. The script picks the light
  or dark logo to match the desktop's preference (GNOME or KDE); `CITRUSTOOL_ICON=light` or `dark`
  chooses by hand. After switching the desktop theme, run the script again. The
  window icon follows the GUI's light or dark mode by itself where the desktop shows it (X11).

Run it again after `git pull` to update. `scripts/uninstall.sh` removes the programs, the menu entry
and the icon; your keys and settings stay.

## Windows and macOS, or by hand

```sh
cargo install --locked --path crates/citrustool-gui
cargo install --locked --path crates/citrustool-tui
cargo install --locked --path crates/citrustool
```

To try them without installing: `cargo run --release -p citrustool-gui -- <folder>`.

## Keys

CitrusTool ships no keys. They come from your own console, once:

1. Copy `tools/gm9/CitrusToolDump.lua` to `0:/gm9/luascripts/` on the SD card.
2. On the 3DS, start GodMode9, open the HOME menu, choose *Lua scripts…* and run `CitrusToolDump`.
   It only reads from the console and writes a new folder `0:/gm9/out/citrustool-<date>-<time>/`.
3. Copy that folder to your computer.
4. In the GUI open **Setup**, press **Use console dump…** and pick the folder. In the TUI
   press `s`, then `d`. On the command line: `citrustool keys derive <folder>`.

Already have an `aes_keys.txt` from Azahar or Citra? Use **Import key file…** in Setup (`m` in the
TUI, `citrustool keys import <file>` on the command line) instead.

The keys land in CitrusTool's config folder:

| System | Config folder |
|---|---|
| Linux | `~/.config/citrustool/` |
| Windows | `%APPDATA%\citrustool\config\` |
| macOS | `~/Library/Application Support/citrustool/` |

`CITRUSTOOL_CONFIG_DIR` points CitrusTool at another folder. The folder holds `keys.txt`,
`seeddb.bin` and the GUI's light/dark choice. Keep it private: never share or commit its contents.

## TUI colours on a light terminal

The TUI reads `COLORFGBG` to tell a light terminal from a dark one. Terminals that do not set it are
treated as dark; start the TUI with `CITRUSTOOL_TUI_THEME=light citrustool-tui` instead.
