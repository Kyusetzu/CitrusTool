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

### Exporting the keys for an emulator

**Setup → Export key file…** (TUI: `s`, then `e`; CLI: `citrustool keys export <file>`) writes
the keys to a file another emulator reads. There are two formats: Azahar's `keys.txt`, or Citra's
`aes_keys.txt` (Tab in the TUI). An Azahar file replaces all of AzaharPlus's built-in keys. Keep the
exported file as private as the key file itself.

## Homebrew

Select a homebrew `.elf` (as devkitARM links it) and press **Create project** (TUI: `n`; CLI:
`citrustool new`). That makes a project you can build For the emulator or For the console like any
other. Icon, banner, RomFS folder and the ExHeader values are optional. Compressed code (an ExeFS
`.code`) gets **Decompress** instead (TUI: `x`; CLI: `citrustool decompress`).

## Sending to the 3DS

CitrusTool reaches the 3DS over your home network. Enter the console's address once in
**Setup** under Console (`c` in the TUI); the address is shown on the 3DS by the programs below.
**Test connection** checks it.

- **Mods and CIA files over FTP** need [ftpd](https://github.com/mtheall/ftpd) running on the 3DS
  (port 5000, no password). Mods land in `luma/titles/<title ID>/` on the SD card, where Luma3DS
  loads them when game patching is on (hold SELECT while booting, *Enable game patching*). A CIA
  lands in the CIA folder (`/cias` unless you change it) for installing with FBI later.
- **Installing a CIA directly** needs [FBI](https://github.com/lifehackerhansol/FBI) on the 3DS:
  open *Remote Install*, then *Receive URLs over the network*. CitrusTool sends the CIA's address
  and serves the file from your computer; FBI downloads and installs it. If FBI waits forever,
  your computer's firewall blocks the download: allow incoming connections for
  `citrustool-gui` (or `citrustool`) while you send.
- **A mounted SD card** works without the network: choose SD card as the mod's destination.
- **AzaharPlus** needs nothing: CitrusTool finds its data folder (`~/.local/share/azaharplus-emu`
  on Linux) and writes the mod to `load/mods/<title ID>/`. Choose the folder in Setup if it lives
  elsewhere.

A mod folder that CitrusTool did not write is never replaced without asking. The settings live in
`settings.toml` in the config folder; they hold no passwords.

## TUI colours on a light terminal

The TUI reads `COLORFGBG` to tell a light terminal from a dark one. Terminals that do not set it are
treated as dark; start the TUI with `CITRUSTOOL_TUI_THEME=light citrustool-tui` instead.
