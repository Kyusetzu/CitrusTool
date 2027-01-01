# Installing CitrusTool

## Ready-made downloads

The [Releases](https://github.com/Kyusetzu/CitrusTool/releases) page has an installer and an archive
for each system. Every one holds the GUI (`citrustool-gui`) and the command line tool
(`citrustool`).

- **Windows 10/11 (x64):** run `CitrusTool-…-setup-x64.exe`. It is not signed, so SmartScreen may
  warn: choose *More info*, then *Run anyway*. The setup can add `citrustool` to PATH. The `.zip`
  needs no installation.
- **macOS:** open the `.dmg` (`arm64` for Apple Silicon, `x64` for Intel) and drag CitrusTool to
  Applications. The app is not notarised, so macOS refuses it once: open it, then go to *System
  Settings > Privacy & Security* and press *Open Anyway* (on macOS 14 and older a right-click and
  *Open* does it). The command line tool lies in the app, at
  `/Applications/CitrusTool.app/Contents/MacOS/citrustool`. For the programs of the `.tar.gz` run
  `xattr -d com.apple.quarantine citrustool citrustool-gui` once in their folder.
- **Debian, Ubuntu:** `sudo apt install ./citrustool_…_amd64.deb`.
- **Other Linux (x86_64):** make the `.AppImage` executable (`chmod +x`) and start it;
  `./CitrusTool-….AppImage cli <args>` runs the command line tool. It needs glibc 2.35 or newer, as
  Ubuntu 22.04, Debian 12 and Fedora 36 have it.

On Linux the GUI needs a desktop session (X11 or Wayland) and a graphics driver with OpenGL.

## What else you need

| What | When | Where it comes from |
|---|---|---|
| The keys of your console | Only for encrypted titles; decrypted ones open without | Your emulator's key file or your own 3DS: [keys.md](keys.md) |
| `seeddb.bin` | Only for seed-encrypted titles | Written by the same GodMode9 script as the keys |
| An emulator | To play the result on the computer | AzaharPlus or Azahar; install the built CIA with *File > Install CIA…* |

## Keys

Only encrypted titles need keys. CitrusTool ships none; they come from your own console.
**[docs/keys.md](keys.md)** walks through both ways step by step: importing the key file your
emulator already uses, or dumping a New 3DS with the GodMode9 script
`tools/gm9/CitrusToolDump.lua` (printed there in full) and running `citrustool keys derive <folder>`.

The keys land in CitrusTool's config folder:

| System | Config folder |
|---|---|
| Linux | `~/.config/citrustool/` |
| Windows | `%APPDATA%\citrustool\config\` |
| macOS | `~/Library/Application Support/citrustool/` |

`CITRUSTOOL_CONFIG_DIR` points CitrusTool at another folder. The folder holds `keys.txt`,
`seeddb.bin` and the GUI's settings. Keep it private: never share or commit its contents.

### Exporting the keys for an emulator

**Export key file…** in the CitrusTool menu under **Keys and seeds** (CLI:
`citrustool keys export <file>`) writes the keys to a file another emulator reads. There are two
formats: Azahar's `keys.txt`, or Citra's `aes_keys.txt`. An Azahar file replaces all of AzaharPlus's
built-in keys. Keep the exported file as private as the key file itself.

## Homebrew

Select a homebrew `.elf` (as devkitARM links it) and press **Create project** (CLI:
`citrustool new`). That makes a project you can build For the emulator or For the console like any
other. Icon, banner, RomFS folder and the ExHeader values are optional. Compressed code (an ExeFS
`.code`) gets **Decompress** instead (CLI: `citrustool decompress`, which also unpacks a loose LZ10- or
LZ11-packed file).

## Sending to the 3DS

CitrusTool reaches the 3DS over your home network. Enter the console's address once in the
CitrusTool menu under **Console**; the address is shown on the 3DS by the programs below.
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
- **An SD card in the computer** works without the network: choose SD card as the mod's
  destination. If CitrusTool does not find it, enter its folder or drive, such as `E:\`.
- **AzaharPlus** needs nothing: CitrusTool finds its data folder (`~/.local/share/azaharplus-emu`
  on Linux) and writes the mod to `load/mods/<title ID>/`. Choose the folder in the CitrusTool menu
  under **Emulator** if it lives elsewhere.

Sending again after all changes were undone takes the mod away again.

A mod folder that CitrusTool did not write is never replaced without asking. The settings live in
`settings.toml` in the config folder; they hold no passwords.

## Building it yourself

You need Rust 1.95 or newer ([rustup.rs](https://rustup.rs)) and, on Linux, the ALSA headers
(`libasound2-dev` on Debian and Ubuntu). On Linux a script installs both programs:

```sh
scripts/install.sh            # citrustool and citrustool-gui
scripts/install.sh gui        # only the GUI (parts: cli, gui)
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

On Windows and macOS, or by hand:

```sh
cargo install --locked --path crates/citrustool-gui
cargo install --locked --path crates/citrustool
```

To try them without installing: `cargo run --release -p citrustool-gui -- <folder>`.
