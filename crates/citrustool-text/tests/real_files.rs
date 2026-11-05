//! Opt-in: every MSBT and UMSBT in the unpacked projects under `CITRUSTOOL_CIA_DIR` reads and
//! writes back byte for byte. Nothing is written to disk.

use std::path::{Path, PathBuf};

use citrustool_text::lms::{TextFile, Token};
use citrustool_text::markup;
use citrustool_text::profile::Profile;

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
        // the markup of every message parses back to the same tokens
        let profile = Profile::for_title(Some(0x0004_0000_0019_8F00));
        for part in &file.parts {
            for message in &part.messages {
                let text = markup::print(message.tokens(), profile);
                let again = markup::parse(&text, profile)
                    .unwrap_or_else(|e| panic!("{}: {e} in {text:?}", path.display()));
                assert!(
                    again == message.tokens(),
                    "{}: markup changes {text:?}",
                    path.display()
                );
            }
        }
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

/// The research measured the dialogue font with its own reader; this one agrees.
#[test]
fn real_dialogue_font_widths() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        return;
    };
    let font = Path::new(&dir)
        .join("Animal Crossing - New Leaf - Welcome Amiibo v5.0.0/0000/romfs/Font/Garden_msg_size16.bcfnt");
    let Ok(bytes) = std::fs::read(&font) else {
        eprintln!("no ACNL project in CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    let widths = citrustool_text::bcfnt::FontWidths::parse(&bytes).unwrap();
    assert_eq!(
        (
            widths.advance('A'),
            widths.advance('i'),
            widths.advance('W'),
            widths.advance(' ')
        ),
        (13, 5, 16, 6)
    );
    assert_eq!(widths.glyph_count(), 3888);
}

#[test]
fn real_msbp_colours() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        return;
    };
    let msbp = Path::new(&dir).join(
        "Animal Crossing - New Leaf - Welcome Amiibo v5.0.0/0000/romfs/Script/CTR_GardenPlus.msbp",
    );
    let Ok(bytes) = std::fs::read(&msbp) else {
        eprintln!("no ACNL project in CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    let colors = citrustool_text::msbp::colors(&bytes).unwrap();
    assert_eq!(colors.len(), 7);
    assert!(colors.iter().all(|c| c.name.is_some()), "{colors:?}");
}

/// Tomodachi Life keeps its text in packed archives: it must be found and read, and each file must
/// write back to the byte.
#[test]
fn messages_inside_tomodachi_lifes_archives_read_back_exactly() {
    let Ok(dir) = std::env::var("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR is not set; skipped");
        return;
    };
    let root = std::path::Path::new(&dir).join("Tomodachi Life v2.3.0");
    let project = citrustool_text::project::TextProject::open(&root, None).unwrap();
    let (mut read, mut failed) = (0, Vec::new());
    for entry in project.files().into_iter().filter(|e| e.editable()) {
        match project.load(&entry.path) {
            Ok(file) => {
                let (archive, member) = entry.path.split_once("::").expect("inside an archive");
                let raw = std::fs::read(root.join(archive)).unwrap();
                let raw = citrustool_texture::lz11::decompress(&raw).unwrap_or(raw);
                let found = citrustool_texture::darc::files(&raw)
                    .unwrap()
                    .into_iter()
                    .find(|f| f.path == member)
                    .unwrap();
                if file.to_bytes() != raw[found.offset..found.offset + found.size] {
                    failed.push(format!("{}: not the same bytes", entry.path));
                }
                read += 1;
            }
            Err(e) => failed.push(format!("{}: {e}", entry.path)),
        }
    }
    eprintln!("{read} text files read inside archives");
    assert!(read > 4000, "{read}");
    assert!(failed.is_empty(), "{:#?}", &failed[..failed.len().min(5)]);
}
