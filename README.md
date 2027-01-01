<img src="assets/logo/citrustool.svg" width="96" alt="CitrusTool logo">

# CitrusTool

Unpack and rebuild Nintendo 3DS games and apps. CitrusTool reads CIA, CCI (`.3ds`), NCCH (`.cxi`,
`.cfa`), ExeFS, RomFS, FIRM and CRR, unpacks a title into a project folder you can edit, and builds
the project back into something you can install: an unencrypted CIA for the emulator, a CIA with
its original encryption for a console, or a game card image.

It also opens what is inside a title: game text, textures, music and sound, and 3D models, to look
at, export and change.

It comes as two programs that share one core:

| Program | What it is |
|---|---|
| `citrustool-gui` | Desktop window: pick a title, unpack it, change what is in it, build it |
| `citrustool` | Command line, for scripts and every detail |

![The GUI with a project open in the texture view](docs/screenshots/gui-28-material-you-image-simple-light.png)

## Install

Ready-made builds for Linux, Windows and macOS (Apple Silicon and Intel) are on the
[Releases](https://github.com/Kyusetzu/CitrusTool/releases) page: an installer for each system
(Windows setup, macOS disk image, Debian package and AppImage for Linux) and a plain archive.
Each holds the GUI (`citrustool-gui`) and the command line tool (`citrustool`). What to do on each
system: [docs/install.md](docs/install.md).

To build it yourself instead:

You need Rust 1.95 or newer ([rustup.rs](https://rustup.rs)). From this folder:

```sh
scripts/install.sh
```

That installs both programs to `~/.cargo/bin` and, on Linux, adds CitrusTool to the
application menu. `scripts/install.sh gui` installs only the GUI; `scripts/uninstall.sh` removes
everything again. Other systems and building by hand:
[docs/install.md](docs/install.md#building-it-yourself).

## The three steps

1. **Set up the keys once, for encrypted titles.** Decrypted titles need no keys: go on with
   step 2. For the others: CitrusTool ships no keys; they come from your own console. Run
   `tools/gm9/CitrusToolDump.lua` in GodMode9, copy the folder it writes to your computer,
   then open **Keys and seeds** in the CitrusTool menu of the GUI and press **Use console dump…**. An existing
   `aes_keys.txt` from Azahar or Citra works too. Step by step: [docs/keys.md](docs/keys.md).
2. **Unpack.** Open the folder with your titles, select a game or app and press **Unpack**. The
   project folder is named after the title, for example `Tomodachi Life v2.3.0`.
3. **Change files and build.** Select the project and press **Build**:
   - **For the emulator**: an unencrypted CIA. AzaharPlus and Azahar load only unencrypted titles.
   - **For the console**: a CIA with its original encryption.
   - **Game card image**: a `.cci` (games only).
   - **As a mod (LayeredFS)**: only the changed files, straight into AzaharPlus, onto an SD card
     or over FTP onto the 3DS, where Luma3DS loads them. The installed game stays as it is.

   A built CIA goes to the 3DS with **Send to 3DS**: copied onto the SD card over FTP, or
   installed directly with FBI. See [Sending to the 3DS](docs/install.md#sending-to-the-3ds).

On the command line the same steps are:

```sh
citrustool keys derive <dump-folder>
citrustool extract game.cia -o "Game v1.0.0"
citrustool build "Game v1.0.0" -o game-modified.cia          # unencrypted, for the emulator
citrustool build "Game v1.0.0" -o game.cia --keep-crypto      # for a console, encrypted as it was
citrustool layeredfs "Game v1.0.0" --to azahar                # the changes as a mod
citrustool send game-modified.cia --fbi 192.168.1.30          # install on the 3DS
```

`citrustool --help` lists every command, including `info`, `verify`, `layeredfs` (Luma3DS
game patching) and `export-elf`.

## What is inside a title

Double-click a project in the GUI to see its files, each tagged by what it holds. One click shows a
file, a double-click opens its expert window. `citrustool files <project>` prints the same list.
Each tool keeps the original of a file before it changes it, and `restore` brings that back. What
another program changed in the project folder is not kept; `citrustool files <project> --changed`
lists every file that differs from the title. On the command line, commands that take `--apply` only
say what they would do until you add it. These write at once: `text set`, `audio replace`,
`archive replace`, `archive build` (unless you add `--dry-run`) and every `restore`.

| Tool | Reads and changes | On the command line |
|---|---|---|
| CitrusTool-Text | MSBT and UMSBT, Game Freak text (Pokémon, Gen 6/7), also inside archives: messages, tags, search, length limits, CSV out and in | `citrustool text` |
| CitrusTool-Texture | CGFX, BCH, BCLIM/BFLIM, CTPK, Pokémon and archive images, packed or not: PNG out and in, every mip level and cube face. Layouts: the game's menu screens drawn and played, panes and colours changed in place | `citrustool texture`, `citrustool texture layout` |
| CitrusTool-Audio | BCSTM, BCSAR, and CRI audio (HCA, ADX, AWB, ACB): listen, WAV out, WAV, FLAC, OGG or MP3 in, trim, loop. Sequences: play them with their instruments, out as WAV, MIDI and SoundFont | `citrustool audio` |
| CitrusTool-Video | MOFLEX videos, in 3D and for two screens too: watch, out as AVI, PNG pictures and WAV sound | `citrustool video` |
| CitrusTool-Model | CGFX and BCH models with skeleton, materials and animations: a 3D view, exports for 15 editors, colours, meshes and animation keys back in. The models of Pokémon Sun to Ultra Moon and the collision (KCL) of Mario Kart 7 and Super Mario 3D Land: view and export | `citrustool model` |
| Archives | GARC, SARC, NARC, DARC, CPK, BG4, OBT, FARC, RZPK, LCPK and more, nested and packed (LZ10/LZ11, Yaz0, BLZ, CRILAYLA, …): browse, read and write entries in place | `citrustool archive` |

The title's icon, names and banner go through these tools too: names in Text, images in Texture, the
banner's model in Model and its sound in Audio. So do conversation flows (Text), fonts and particle images
(Texture), shaders and emitters (Model); code modules (CRO) go to Ghidra as ELF. Plain text files, packed XML and
speech rule sets open in Text (Shift_JIS kept), Mario Kart 7's parameter tables, object list and course layouts (KMP) too, as tables (a course layout also as a map with points to drag), and the parameters (BYML) of Super Mario 3D Land and Super Mario Maker, as YAML; Animal Crossing's patterns in Texture with the game's own colours.
Everything else, such as other games' parameter files, opens in the hex editor (`citrustool hex`), with the same
original and restore.

## Supported files

The most important formats at a glance. The full list, with what each tool reads, exports and
puts back, is in **[docs/formats.md](docs/formats.md)**.

| Area | Formats |
|---|---|
| Titles | CIA, CCI (`.3ds`), NCCH (`.cxi`, `.cfa`), ExeFS, RomFS, FIRM, CRR; unpack and build back |
| Archives | GARC, SARC, NARC, DARC, CPK, BG4, OBT, FARC, RZPK, LCPK, GF model packs, 2D bundles (Super Mario Maker); LZ10/LZ11, Yaz0, BLZ, CX LH, CRILAYLA |
| Text | MSBT, UMSBT, Game Freak text (Pokémon Gen 6/7), plain text, Mario Kart 7 tables and courses (KMP), BYML parameters; CSV and YAML out and in |
| Textures | CGFX, BCH, BCLIM, BFLIM, CTPK, GF textures (Pokémon Gen 7), BCFNT, BCFNA (read only), layouts (BCLYT, BCLAN); PNG out and in |
| Audio | BCSTM, BCWAV, BCWAR, BCSAR, CRI HCA/ADX/AWB/ACB; WAV out, WAV/FLAC/OGG/MP3 in; BCSEQ and BCBNK: played inside a BCSAR, out as WAV, MIDI and SoundFont (SF2) |
| Video | MOFLEX: played with its sound; AVI, PNG and WAV out |
| Models | CGFX and BCH models and animations, the models of Pokémon Sun to Ultra Moon (view and export), the motions of Pokémon X to Ultra Moon; glTF, FBX, COLLADA, OBJ and more out, glTF in; KCL collision (view and export) |
| Code | Game code and CRO modules as ARM ELF for Ghidra; homebrew ELF to CIA |

Anything else opens in the hex editor. Missing a file type? Ask for it with the
[file type request](https://github.com/Kyusetzu/CitrusTool/issues/new?template=file-type-request.yml):
the game, the file and what you want to do with it.

## Repository layout

| Path | What it holds |
|---|---|
| `crates/citrus-core` | Formats, crypto, reading, extracting and building |
| `crates/citrustool` | The CLI and the front-end logic it shares with the GUI |
| `crates/citrustool-gui` | The desktop front end |
| `crates/citrustool-text`, `-texture`, `-audio`, `-video`, `-model` | The tools for what is inside a title |
| `crates/citrustool-archive`, `-h3d` | Archive containers and codecs; the BCH (H3D) reader and writer |
| `docs/install.md` | Installation |
| `docs/formats.md` | File compatibility: what CitrusTool reads, exports and puts back |
| `docs/keys.md` | Getting the keys: from your emulator or from your console with GodMode9 |
| `docs/screenshots/` | Screenshots of the GUI, light and dark |
| `scripts/` | Install and uninstall scripts |
| `assets/logo/` | The logo: `citrustool.svg` follows the viewer's theme; `-light` (for light themes) and `-dark` are fixed, with 256 px PNGs for the window icon |
| `packaging/` | What the release builds its packages from, and the scripts that collect the licences |
| `tools/gm9/` | The GodMode9 script that dumps the console files for the keys |

## Tests

```sh
cargo test --workspace
cargo clippy --workspace --all-targets --all-features -- -D warnings
```

Tests against real titles are ignored by default; each `*_real.rs` file names the environment
variables it needs, for example `CITRUSTOOL_CIA_DIR="$PWD/samples"`. Real tests read your own
titles and never write to them; keep games and dumps out of the repository (`samples/` is ignored).

## Legal

CitrusTool is not affiliated with or endorsed by Nintendo. It ships no keys, no firmware and no game
content: every key comes from your own console. Use it only with titles you own.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your
option. Material from other projects is listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
CitrusTool by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any
additional terms or conditions.
