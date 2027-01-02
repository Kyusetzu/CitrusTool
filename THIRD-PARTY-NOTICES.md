# Third-party notices

CitrusTool is licensed under MIT OR Apache-2.0 (see `LICENSE-MIT` and `LICENSE-APACHE`). It
includes the following material from other projects.

## makerom (Project_CTR)

`crates/citrus-core/src/homebrew/homebrew_logo.bin` is makerom's "Homebrew" logo, and the public RSA
moduli in `crates/citrus-core/src/pki.rs` are taken from makerom's `pki/prod.h`. Several layouts
follow makerom and ctrtool. Source: <https://github.com/3DSGuy/Project_CTR>.

```
MIT License

Copyright (c) 2014 3DSGuy
Copyright (c) 2014 applestash
Copyright (c) 2015-2022 Jakcron

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Nintendo public certificates

`crates/citrus-core/src/pki/retail_certs.bin` is the public retail certificate chain every retail
CIA carries. It holds public keys only and is used to check signatures.

## Fonts

The GUI embeds Roboto Flex (SIL Open Font License 1.1, `crates/citrustool-gui/assets/fonts/OFL-RobotoFlex.txt`)
and Material Symbols (Apache License 2.0, `crates/citrustool-gui/assets/fonts/LICENSE-MaterialSymbols.txt`),
both subset; sources in `crates/citrustool-gui/assets/fonts/SOURCES.md`. Two crates bring fonts of
their own: egui (Hack, Noto Emoji, Ubuntu Light, emoji-icon-font) and, on Linux, sctk-adwaita
(Cantarell, SIL Open Font License 1.1).

## Rust crates

The programs hold crates under their own licences. Every package carries them all in
`THIRD-PARTY-LICENSES.txt`, which `packaging/licenses.py` collects; `cargo tree` lists the crates.
