# File compatibility

What CitrusTool can read, export and put back into a game. CitrusTool recognises files by their
content, not by their name, so a file with an unusual extension still opens if its format is known.
`citrustool files <project>` (or the file view in the GUI) tags every file of an unpacked title
with what it is.

Every change made with CitrusTool keeps the original in the project: `restore` (or **Restore
original** in the GUI) brings the file back byte for byte. A file that another program changed in the
project folder has no such original. Unchanged files are written back byte for byte.

Columns:

- **Read**: open, show, play or check it.
- **Export**: save it as a common format (PNG, WAV, glTF, CSV, ELF, …).
- **Put back**: change it, or bring an edited export back, and build the title with it.

A file type you need is missing? [Ask for it](#asking-for-a-file-type).

## Titles and system files

| Format | Extensions | Read | Export | Put back |
|---|---|---|---|---|
| CIA | `.cia` | Info, verify (hashes and signatures) | Unpack into a project | Build back: unencrypted (emulator), original encryption (console), or as `.cci` |
| Game card image (CCI) | `.3ds`, `.cci` | Info, verify | Unpack into a project | Build back, also as an installable CIA |
| NCCH | `.cxi`, `.cfa` | Info, verify | Unpack | Build back |
| ExeFS, RomFS | `exefs.bin`, `romfs.bin` | Info, verify | Unpack | Rebuilt with the title |
| TMD, ticket, certificates | `.tmd`, `.tik`, `certs.bin` | Show, verify | | Rebuilt with the title |
| FIRM | `.firm` | Show, verify | Unpack its sections | |
| CRR | `.crr` | Show, verify | | |
| Game code | ExeFS `.code`, `code.bin` | Decompress (BLZ) | ARM ELF for Ghidra | |
| Code modules (CRO) | `.cro` | | ARM ELF for Ghidra | |
| Names of the game's own functions (CRS) | `static.crs` | | As symbols in the ELF of the game code | |
| Homebrew | `.elf` | | | New CXI project from an ELF, built as CIA |
| Mods | | | LayeredFS folder for Luma3DS or AzaharPlus | Only the changed files |
| Icon and names (SMDH) | `icon.bin` | Icon, names in every language, age ratings, regions and flags | PNG | Icon, names, ratings, regions, flags |
| Banner (CBMD) | `banner.bin` | Model, textures, sound | Like models, textures, sound | Textures, sound |
| Seed database | `seeddb.bin` | Seeds for seed-encrypted titles | | |

## Archives and compression

Archives open like folders, nested up to 8 levels deep. A changed entry is written back into its
archive, packed again with the codec it came with. Unpacked to a folder, an entry whose name Windows
cannot hold (a closing dot, `?`, `:`, …) has those letters as `%2E` and the like, and goes back by it.

| Format | Typical games | Read | Put back |
|---|---|---|---|
| GARC (v4, v6) and its two-letter packs | Pokémon X/Y to Ultra Sun/Moon | Entries | Entries |
| SARC | Many Nintendo games | Entries (names from the project where the archive keeps only hashes) | Entries |
| NARC | | Entries | Entries |
| DARC (`.arc`) | Layout archives | Entries | Entries |
| BG4 | Mario & Luigi | Entries (names by hash) | Entries |
| OBT | Puzzle & Dragons | Entries | Entries |
| FARC | | Entries (names from the project) | Entries |
| RZPK, NDCF | | Entries (zlib) | Entries |
| LCPK | Mario Party: Island Tour | Entries (zlib) | Entries |
| GF model packs | Pokémon Sun/Moon, Ultra Sun/Moon | Models, textures and shaders by name | Entries |
| 2D bundles (`A2D/*.bin`, `actor2DData.bin`) | Super Mario Maker, Mario vs. Donkey Kong: Minna de Mini-Land | Per figure its animations and its images (CTPK), by name | Entries |
| CPK (ID mode) | CRI middleware games | Entries | Entries, packed again with CRILAYLA |
| LZ11 chains | | Entries | Entries |
| Compression: LZ10, LZ11, Yaz0, BLZ, CX LH (`.cx`), Camelot 0x60, CRILAYLA | | Unpacked on the fly | Packed again on write |

## Text

| Format | Extensions | Read | Export | Put back |
|---|---|---|---|---|
| MSBT, UMSBT | `.msbt`, `.umsbt` | Messages with tags shown as marks, search, length limits | CSV | Edit or CSV import, byte for byte when unchanged |
| MSBP | `.msbp` | Colours and tag names | | |
| MSBF flows | `.msbf` | Conversation flows | | |
| Game Freak text (Gen 6/7) | GARC entries | Lines, control codes with names, search, limits | CSV | Edit or CSV import |
| Plain text | `.txt`, packed XML, `.rst` speech rules | Text (Shift_JIS kept) | | Edit |
| Parameter tables | Mario Kart 7: kart points, item odds, computer drivers | Rows and columns with their names | CSV | Edit or CSV: cells change, rows, columns and names stay |
| Course tables | Mario Kart 7: the list of course objects (`FBOC`), what happens when each is hit, the places of a course's map pictures | Rows and columns | CSV | Edit or CSV: cells change, rows and columns stay |
| Course layouts (KMP) | Mario Kart 7: `.kmp`, in the course archives and loose under `Patch` | Start positions, routes of drivers, items and gliders, checkpoints, objects, areas, cameras, respawn points: as a map over the course's ground, and as tables | Text with a table per section; the map as PNG | Move, add and delete points on the map, or edit that text: rows change, come and go |
| Parameter trees (BYML) | Super Mario 3D Land (stages, objects, cameras, rails), Super Mario Maker: `.byml`, `.byaml`, loose or in Yaz0-packed NARC files | Names, values, lists and maps | YAML | Edit or YAML: values, names, new and removed entries; a number stays whole or decimal, as its name has it (as typed where the name has both, or where the game writes whole decimals as whole numbers) |

Game profile with named tags and text box limits: Animal Crossing: New Leaf - Welcome amiibo.

## Textures and layouts

All 14 PICA200 pixel formats, ETC1 and ETC1A4 included (encoded by CitrusTool itself).

| Format | Extensions | Read | Export | Put back |
|---|---|---|---|---|
| CGFX textures | `.bcres`, `.bctex`, `.bcmdl` | Every mip level, alpha | PNG | PNG of the same size |
| BCH textures | `.bch` and inside archives | Every mip level, cube faces | PNG, six PNGs per cube | PNG of the same size, cube faces |
| BCLIM, BFLIM | `.bclim`, `.bflim` | Image | PNG | PNG of the same size |
| CTPK texture packages | `.ctpk`, inside archives too | Every image, every mip level | PNG | PNG of the same size |
| GF textures | Inside the GARC archives and model packs of Pokémon Sun/Moon, Ultra Sun/Moon | Every mip level | PNG | PNG of the same size |
| Layouts BCLYT, BCLAN | `.bclyt`, `.bclan` in a DARC, SARC, NARC or an archive inside one, the e-manual (`.bcma`) included | Both screens drawn, animations played | PNG | Pane positions, sizes, colours, visibility |
| Fonts | `.bcfnt`, packed `.bcfnz` | Glyph sheets, glyph widths | PNG | Glyph sheets as PNG (not in packed fonts) |
| Archive fonts (BCFNA) | `.bcfna`, inside archives too | Glyph sheets, glyph widths | PNG | |
| Particle images | Effect files | Images | PNG | PNG |
| Raw images, save icon | | Image | PNG | PNG (packed ones are read only) |
| Animal Crossing: New Leaf patterns | Pattern files | With the game's colour table | PNG | PNG |

A whole folder of textures can be exported to PNGs and imported back in one go, with a dry run first.

## Audio

| Format | Extensions | Read | Export | Put back |
|---|---|---|---|---|
| BCSTM (streams) | `.bcstm` | Play, waveform, loop points | WAV | WAV, FLAC, OGG or MP3, with trim, volume and loop, the IMA-ADPCM songs of Mario Golf: World Tour and Mario Tennis Open included (not into streams with regions) |
| BCWAV, BCWAR | `.bcwav`, `.bcwar` | Play | WAV | Same import as above |
| BCSAR (sound archive) | `.bcsar`, with loose `.bcgrp` groups | Sounds, groups, play each | WAV | Same import as above; loose group files (`.bcgrp`), as beside Mario Kart 7's archive, are read and written with it |
| Sequences and instruments (BCSEQ, BCBNK) | `.bcseq`, `.bcbnk`, usually inside a BCSAR | Play a sequence of a BCSAR with its instruments (close to the console, without the reverb a game adds); what it plays, command by command; the waves, keys and envelopes of a bank | One sequence of a BCSAR to WAV as it sounds; sequence to MIDI, its banks to SoundFont (SF2), one sound or the whole archive | |
| Videos (MOFLEX) | `.moflex`, Mario Sports Superstars `fs1.dat` and so on | Played with its sound (FastAudio and IMA-ADPCM), either eye of a 3D video, both screens of a video for two | AVI (Motion JPEG and PCM), a picture or all of them as PNG, the sound as WAV | |
| CRI HCA, ADX | `.hca`, `.adx` | Play | WAV | Same import as above |
| CRI AWB, ACB | `.awb`, `.acb` (usually inside CPK) | Wave banks and cue sheets with cue names | WAV | Same import; the cue sheet is updated with its bank |

Sample rate and channels are converted on import; DSP-ADPCM, HCA and ADX are encoded by
CitrusTool itself.

## Models and animations

| Format | Extensions | Read | Export | Put back |
|---|---|---|---|---|
| CGFX models | `.bcres`, `.bcmdl` | 3D view, skeleton, materials, light tables, lights, cameras, fog | glTF/GLB, FBX, COLLADA, OBJ, USD, SMD, PLY, STL | Colours, texture transforms, visibility, meshes from glTF/GLB |
| Mario Kart 7 course pieces (`.div`) | Beside a course model | | | Calculated anew after a mesh import into the course |
| CGFX animations | `.bcres`, animation files and inside archives | Skeletal, material and visibility animations played, from the project or the model's own archive | glTF, FBX, COLLADA, SMD, animated PNG | |
| BCH models (versions 0x04, 0x07, 0x08, 0x20, 0x21, 0x22) | `.bch` and inside archives | 3D view, skeleton, materials, light tables, lights, fog | Same formats as CGFX | Material colours, blend and texture transforms (not 0x04), visibility (0x22); meshes from glTF in place (0x22, 0x21, 0x07, 0x04, 0x20; growing only in 0x22) |
| Collision (KCL) | Mario Kart 7 and Super Mario 3D Land: `.kcl`, in the archives of courses, stages and objects | 3D view with a colour per surface; what the surfaces are (`.pa` beside it) | glTF/GLB, FBX, COLLADA, OBJ, USD, SMD, PLY, STL, a material per surface | |
| GF models, GF shaders | Pokémon Sun, Moon, Ultra Sun and Ultra Moon: inside the GARC archives and model packs | 3D view with skeleton, materials, light tables and the textures and shaders that lie beside the model; the motions beside it played | glTF/GLB, FBX, COLLADA, OBJ, USD, SMD, PLY, STL | |
| BCH animations | `.bch` and inside archives | Skeletal, material (colours, moving and changing textures) and visibility animations played | Same as CGFX | Animation keys |
| GF motions | Pokémon X, Y, Omega Ruby and Alpha Sapphire, in the packs beside the models | Skeletal animations played on the models they lie beside, a Pokémon's with their names | With the model, as CGFX | |
| GF motions | Pokémon Sun, Moon, Ultra Sun and Ultra Moon, beside the GF models | Skeletal, material (colours, moving textures) and visibility animations played on the models they lie beside | With the model, as CGFX | |
| Shaders, emitters | `.bcsdr`, effect files | Names and settings | | |

Not yet written back: skinned meshes in BCH 0x08 and 0x04, shaders, and the meshes of many Pokémon
battle models in X, Y, Omega Ruby and Alpha Sapphire, which hold a value CitrusTool does not read
yet. Such a model is refused with the reason before anything is written.

## Everything else

Any other file opens in the hex editor (`citrustool hex`, or **Hex** in the GUI): view and change
its bytes, with the same original and restore.

## Asking for a file type

Is a file type missing, or does CitrusTool only open it in the hex editor? Open an issue with the
[**File type request**](https://github.com/Kyusetzu/CitrusTool/issues/new?template=file-type-request.yml)
template. Tell us:

- the **game** (name, region, version) and the file's **path** in the title;
- the **first bytes** of the file: `citrustool hex show <project> <file> --length 64`;
- what you **suspect** it is and what is inside (text, a model, sounds, a level, …);
- what you **want to do** with it.

Please do not attach game files or upload them anywhere: they are copyrighted. The first bytes,
the size and what you see in the game are enough to start.
