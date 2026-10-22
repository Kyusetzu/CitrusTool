//! `citrustool decompress`: BLZ-compressed code (`.code`, ctrtool's "LZSS") to plain code.

use std::io::{self, Write};
use std::path::Path;

use anyhow::{Result, anyhow};
use citrus_core::formats::blz::{MAX_CODE, MAX_COMPRESSED_CODE, blz_decompress};
use citrus_core::io::{FileSource, ReadAt, read_bounded};
use citrus_core::output::{WriteOptions, write_file_atomic};

/// Decompresses the BLZ-compressed code at `input` into `output` (atomically; the input is never
/// replaced).
pub fn run_decompress(input: &Path, output: &Path, force: bool) -> Result<()> {
    io::stdout().write_all(decompress_text(input, output, force)?.as_bytes())?;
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
        MAX_COMPRESSED_CODE,
        "compressed code",
    )?;
    let code = blz_decompress(&compressed, MAX_CODE)?;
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
        "decompressed {} ({} bytes) to {} ({} bytes)\n",
        input.display(),
        compressed.len(),
        output.display(),
        code.len()
    ))
}
