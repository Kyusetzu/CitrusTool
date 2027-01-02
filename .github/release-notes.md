> **Prerelease.** CitrusTool is young: keep backups of your projects and report what breaks. What it puts back into games is checked against the files of many titles, but much of it has not been compared in an emulator or on a console yet.

## New since 0.0.1

- **Videos (MOFLEX)** play with picture and sound and go out as AVI, PNG and WAV.
- **Music made of notes (BCSEQ)** plays with its instruments, out as WAV, MIDI and SoundFont.
- **Mario Kart 7:** a map of its courses with points to drag, its tables as CSV, collision to view and export, its loose sound groups.
- **Pokémon:** the models and motions of Sun to Ultra Moon to view and export, the motions of X to Alpha Sapphire.
- **Menu screens (layouts)** open in every archive, and the parameters (BYML) of Super Mario 3D Land and Super Mario Maker as YAML.
- **More file types:** CTPK, language packs of Mario Party: Island Tour, Mario Golf's sound, 2D bundles of Super Mario Maker, archive fonts, icon settings.
- `citrustool archive restore`, and a mod goes away again when all changes are undone.

## Fixed since 0.0.1

- **Decrypted titles are no longer asked for keys**, and `verify` passes decrypted `.3ds` images.
- **Windows:** the programs start without the Visual C++ runtime, an SD card in the computer is found, *Show in folder* opens the right folder, archive entries with names Windows cannot hold come back.
- The text of very large games goes back in, also from a CSV with semicolons; most CRI sounds can be replaced; entries of very large archives open; meshes come back from Blender with its usual export settings; a banner can be changed more than once.
- Leftovers of an interrupted save never get into the game, and `restore` says when another program changed the file.
- `-o game.cia` builds a CIA whatever the project was made from.
- After a headset is unplugged, the next sound plays on the output that is left.

## If you come from 0.0.1

Your projects, settings and mods go on working. The first listing of a project takes longer once, as its caches are made anew. Did you bring course meshes of Mario Kart 7 back with 0.0.1? Import them once more: a file beside the course, which says what is in view, follows them only now.

## Downloads

| System | Installer | Archive |
|---|---|---|
| Windows 10/11 (x64) | `CitrusTool-…-setup-x64.exe` | `citrustool-…-x86_64-pc-windows-msvc.zip` |
| macOS, Apple Silicon | `CitrusTool-…-macos-arm64.dmg` | `citrustool-…-aarch64-apple-darwin.tar.gz` |
| macOS, Intel | `CitrusTool-…-macos-x64.dmg` | `citrustool-…-x86_64-apple-darwin.tar.gz` |
| Linux (x86_64) | `citrustool_…_amd64.deb` (Debian, Ubuntu) or `CitrusTool-…-x86_64.AppImage` | `citrustool-…-x86_64-unknown-linux-gnu.tar.gz` |

Every download holds the GUI (`citrustool-gui`) and the command line tool (`citrustool`). `SHA256SUMS.txt` lists the checksums.

- **Windows:** the builds are not signed, so SmartScreen may warn: choose "More info", then "Run anyway". The installer can add `citrustool` to PATH.
- **macOS:** the app is not notarised. Drag it to Applications and open it; macOS refuses once. Then go to System Settings > Privacy & Security and press "Open Anyway" (macOS 14 and older: right-click the app, "Open"). The command line tool lies inside the app: `/Applications/CitrusTool.app/Contents/MacOS/citrustool`. For the programs of the `.tar.gz` run `xattr -d com.apple.quarantine citrustool citrustool-gui` once.
- **AppImage:** make it executable (`chmod +x`). `./CitrusTool-….AppImage cli <args>` runs the command line tool.
- **Linux** needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36).

Decrypted titles open without keys. For encrypted ones CitrusTool needs the keys of your own console or emulator: see [docs/keys.md](https://github.com/Kyusetzu/CitrusTool/blob/main/docs/keys.md). Something does not work? Use the [bug report](https://github.com/Kyusetzu/CitrusTool/issues/new?template=bug-report.yml).
