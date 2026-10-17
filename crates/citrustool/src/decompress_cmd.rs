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
    writeln!(
        io::stdout(),
        "decompressed {} ({} bytes) to {} ({} bytes)",
        input.display(),
        compressed.len(),
        output.display(),
        code.len()
    )?;
    Ok(())
}
