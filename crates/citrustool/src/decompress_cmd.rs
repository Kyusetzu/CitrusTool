//! `citrustool decompress`: BLZ-compressed code (`.code`, ctrtool's "LZSS") to plain code, and
//! loose packed files (LZ10, LZ11, Yaz0, CX LH, NDCF, CRILAYLA, Camelot 0x60) to their plain
//! bytes.

use std::io::Write;
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use citrus_core::formats::blz::{MAX_CODE, MAX_COMPRESSED_CODE, blz_decompress};
use citrus_core::io::{FileSource, ReadAt, read_bounded};
use citrus_core::output::{WriteOptions, write_file_atomic};
use citrustool_archive::wrap;

/// The largest LZ10/LZ11 file read (as the tools read them).
const MAX_LZ: u64 = 64 << 20;

/// Decompresses the BLZ code or LZ10/LZ11 file at `input` into `output` (atomically; the input is
/// never replaced).
pub fn run_decompress(input: &Path, output: &Path, force: bool) -> Result<()> {
    crate::stdout().write_all(decompress_text(input, output, force)?.as_bytes())?;
    Ok(())
}

/// Decompresses like [`run_decompress`] and says what it wrote.
pub(crate) fn decompress_text(input: &Path, output: &Path, force: bool) -> Result<String> {
    let source =
        FileSource::open(input).map_err(|err| anyhow!("cannot open {}: {err}", input.display()))?;
    let compressed = read_bounded(
        &source,
        0,
        source.len(),
        MAX_COMPRESSED_CODE.max(MAX_LZ),
        "compressed file",
    )?;
    // LZ first: a packed file's last bytes may look like a BLZ footer, BLZ has no header
    // CRILAYLA has a magic, but only a CPK's table says it elsewhere: a loose file by its header
    let crilayla = citrustool_archive::crilayla::is_crilayla(&compressed, compressed.len() as u64)
        .then_some(wrap::Wrap::Crilayla);
    let (codec, code) = match wrap::detect(&compressed).or(crilayla) {
        Some(found) => (found.name(), wrap::unpack(found, &compressed)?),
        None if compressed.len() as u64 <= MAX_COMPRESSED_CODE => {
            let code = blz_decompress(&compressed, MAX_CODE).map_err(|err| {
                anyhow!(
                    "{} is neither LZ10, LZ11 nor BLZ-compressed code: {err}",
                    input.display()
                )
            })?;
            ("BLZ", code)
        }
        None => bail!(
            "{} is neither LZ10, LZ11 nor BLZ-compressed code",
            input.display()
        ),
    };
    write_file_atomic(
        output,
        &[input],
        WriteOptions {
            force,
            private: false,
        },
        |w| w.write_all(&code),
    )?;
    Ok(format!(
        "decompressed {} ({codec}, {} bytes) to {} ({} bytes)\n",
        input.display(),
        compressed.len(),
        output.display(),
        code.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool_archive::{lz10, lz11};

    fn run(packed: &[u8]) -> (String, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let (input, output) = (dir.path().join("in.bin"), dir.path().join("out.bin"));
        std::fs::write(&input, packed).unwrap();
        let text = decompress_text(&input, &output, false).unwrap();
        (text, std::fs::read(&output).unwrap())
    }

    #[test]
    fn decompress_lz10_and_lz11() {
        let plain = b"a loose file, a loose file, a loose file".to_vec();
        for (name, packed) in [
            ("LZ10", lz10::compress(&plain)),
            ("LZ11", lz11::compress(&plain)),
        ] {
            let (text, out) = run(&packed);
            assert_eq!(out, plain, "{name}");
            assert!(text.contains(&format!("({name}, ")), "{text}");
        }
        let (text, out) = run(&citrus_core::test_support::BLZ_VECTOR);
        assert!(text.contains("(BLZ, "), "{text}");
        assert!(out.starts_with(b"XY"));
    }

    #[test]
    fn a_packed_file_ending_like_a_blz_footer_is_lz() {
        // literals only: the stream's last 8 bytes are the plain data's, a footer BLZ accepts
        let mut plain = b"ABCDEFGH".to_vec();
        plain.extend([8, 0, 0, 8, 0, 0, 0, 0]);
        let mut packed = vec![0x11, plain.len() as u8, 0, 0];
        for chunk in plain.chunks(8) {
            packed.push(0);
            packed.extend(chunk);
        }
        assert!(citrus_core::formats::blz::BlzFooter::parse(&packed).is_ok());
        let (text, out) = run(&packed);
        assert!(text.contains("(LZ11, "), "{text}");
        assert_eq!(out, plain);
    }

    #[test]
    fn decompress_cx_lh() {
        let plain = b"a model, a model, a model and its data ".repeat(40);
        let (text, out) = run(&citrustool_archive::lh::compress(&plain));
        assert!(text.contains("CX LH"), "{text}");
        assert_eq!(out, plain);
    }

    #[test]
    fn decompress_ndcf_crilayla_camelot() {
        use citrustool_archive::{camelot, ndcf, testing::crilayla_literals};
        let plain = b"a model, a model, a model and its data ".repeat(40);
        for (name, packed) in [
            ("NDCF", ndcf::compress(&plain).unwrap()),
            ("CRILAYLA", crilayla_literals(&plain)),
            ("Camelot 0x60", camelot::compress(&plain).unwrap()),
        ] {
            let (text, out) = run(&packed);
            assert!(text.contains(&format!("({name}, ")), "{text}");
            assert_eq!(out, plain, "{name}");
        }
    }

    #[test]
    fn anything_else_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in.bin");
        std::fs::write(&input, b"no packing at all here").unwrap();
        assert!(decompress_text(&input, &dir.path().join("out.bin"), false).is_err());
    }
}
