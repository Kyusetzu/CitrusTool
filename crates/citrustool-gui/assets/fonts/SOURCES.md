# Font sources

The fonts here are cut from these originals by `cut.py` (fontTools 4.68), downloaded 2026-11-24.

| File | URL | Bytes | SHA-256 |
|---|---|---|---|
| `RobotoFlex[GRAD,XOPQ,XTRA,YOPQ,YTAS,YTDE,YTFI,YTLC,YTUC,opsz,slnt,wdth,wght].ttf` | https://raw.githubusercontent.com/google/fonts/main/ofl/robotoflex/RobotoFlex%5BGRAD,XOPQ,XTRA,YOPQ,YTAS,YTDE,YTFI,YTLC,YTUC,opsz,slnt,wdth,wght%5D.ttf | 1787292 | `9b523f7d82593df0107173849ebb8c817471a1df4b4fb2c3cbf40cfd810c8281` |
| `OFL.txt` (here `OFL-RobotoFlex.txt`) | https://raw.githubusercontent.com/google/fonts/main/ofl/robotoflex/OFL.txt | 4488 | `9cbaed04b20c853f99840efe5dc96956f6f6120ed83a0ade35f9281a2b63e5d0` |
| `MaterialSymbolsRounded[FILL,GRAD,opsz,wght].ttf` | https://raw.githubusercontent.com/google/material-design-icons/master/variablefont/MaterialSymbolsRounded%5BFILL,GRAD,opsz,wght%5D.ttf | 15235612 | `7e74e36533ccee12c2b81e75bfcf3ccf123d3bb7e7e46d65d94445f23db0c97c` |
| `MaterialSymbolsRounded[FILL,GRAD,opsz,wght].codepoints` | https://raw.githubusercontent.com/google/material-design-icons/master/variablefont/MaterialSymbolsRounded%5BFILL,GRAD,opsz,wght%5D.codepoints | 79421 | `a7404d9e5a1b63f496cf05ace45d386075886b5a7f123fba9f29527cb6006fde` |
| `LICENSE` (Apache 2.0, repository root; here `LICENSE-MaterialSymbols.txt`) | https://raw.githubusercontent.com/google/material-design-icons/master/LICENSE | 11357 | `58d1e17ffe5109a7ae296caafcadfdbe6a7d176f0bc4ab01e12a689b0499d8bd` |

Commits (looked up with `gh api` on 2026-11-24; each file's git blob hash matches the one at that
commit):

| Repository | Branch head at download | Last commit touching the file |
|---|---|---|
| google/fonts | `06bfe0d62a98375cb09c942fa18e68bd32cff057` (main) | Roboto Flex TTF `8426394c2031cb9b07b7e4ffe6fd3953fcf9db08`, `OFL.txt` `9fe9e366fe3b74e2fb6d62950ac8fbe5201a8e92` |
| google/material-design-icons | `10ecc14790612ca8fd164e3f4ffe9c16fc50d5b7` (master) | TTF and `.codepoints` `10ecc14790612ca8fd164e3f4ffe9c16fc50d5b7`, `LICENSE` `68e015dbbb6b730b5fe4934e8507cd5a465c8a3d` |

Licences: Roboto Flex is under the SIL Open Font License 1.1, Material Symbols under the Apache
License 2.0.

## Cuts

- `RobotoFlex-Regular.ttf`, `-Medium.ttf`, `-SemiBold.ttf`: `wght` 400, 500, 600, every other axis
  at its default, named Roboto Flex Regular, Medium and SemiBold.
- `MaterialSymbolsRounded-Outlined.ttf`, `-Filled.ttf`: the symbols in `src/icons.rs` only, `FILL`
  0 and 1, `wght` 400, `opsz` 24, `GRAD` 0, without layout tables (egui has no ligatures). `cut.py` checks the `SAME_WHEN_FILLED` list in
  `src/icons.rs` against the outlines.

Every cut keeps the original's `head.modified` stamp, so cutting again gives byte-identical files.

To cut again after changing the icon table (from a folder outside the downloads):

    python3 -I cut.py ROBOTO_FLEX.ttf SYMBOLS.ttf SYMBOLS.codepoints ../../src/icons.rs .
