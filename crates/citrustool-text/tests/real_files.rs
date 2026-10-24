//! Opt-in: every MSBT and UMSBT in the unpacked projects under `CITRUSTOOL_CIA_DIR` reads and
//! writes back byte for byte. Nothing is written to disk.

use std::path::{Path, PathBuf};

use citrustool_text::lms::{TextFile, Token};

fn text_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            text_files(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e == "msbt" || e == "umsbt")
        {
            out.push(path);
        }
    }
}

#[test]
fn real_text_files_roundtrip() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR is not set; skipped");
        return;
    };
    let mut files = Vec::new();
    text_files(Path::new(&dir), &mut files);
    for path in &files {
        let bytes = std::fs::read(path).unwrap();
        let umsbt = path.extension().is_some_and(|e| e == "umsbt");
        let file =
            TextFile::parse(&bytes, umsbt).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert!(
            file.to_bytes() == bytes,
            "{} does not roundtrip",
            path.display()
        );
        // every message written fresh from its tokens gives the same bytes
        let mut fresh = file.clone();
        for part in &mut fresh.parts {
            for message in &mut part.messages {
                let tokens = message.tokens().to_vec();
                message.set_tokens(vec![Token::Text("\u{1}".into())]);
                message.set_tokens(tokens);
            }
        }
        assert!(
            fresh.to_bytes() == bytes,
            "{} does not re-encode",
            path.display()
        );
    }
    eprintln!("{} text files roundtrip", files.len());
}
