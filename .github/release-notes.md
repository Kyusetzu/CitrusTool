> **Prerelease.** CitrusTool is young: keep backups of your projects and report what breaks.

## Downloads

| System | Installer | Archive |
|---|---|---|
| Windows 10/11 (x64) | `CitrusTool-…-setup-x64.exe` | `citrustool-…-x86_64-pc-windows-msvc.zip` |
| macOS, Apple Silicon | `CitrusTool-…-macos-arm64.dmg` | `citrustool-…-aarch64-apple-darwin.tar.gz` |
| macOS, Intel | `CitrusTool-…-macos-x64.dmg` | `citrustool-…-x86_64-apple-darwin.tar.gz` |
| Linux (x86_64) | `citrustool_…_amd64.deb` (Debian, Ubuntu) or `CitrusTool-…-x86_64.AppImage` (any distribution) | `citrustool-…-x86_64-unknown-linux-gnu.tar.gz` |

Every download holds the GUI (`citrustool-gui`) and the command line tool (`citrustool`).
`SHA256SUMS.txt` lists the checksums.

- **Windows:** the builds are not signed, so SmartScreen may warn: choose "More info", then
  "Run anyway". The installer can add `citrustool` to PATH.
- **macOS:** the app is not notarised. Drag it to Applications, then right-click it and choose
  "Open" the first time. The command line tool lies inside the app:
  `/Applications/CitrusTool.app/Contents/MacOS/citrustool`.
- **AppImage:** make it executable (`chmod +x`). `./CitrusTool-….AppImage cli <args>` runs the
  command line tool.

Decrypted titles open without keys. For encrypted ones CitrusTool needs the keys of your own console
or emulator: see
[docs/keys.md](https://github.com/Kyusetzu/CitrusTool/blob/main/docs/keys.md).
