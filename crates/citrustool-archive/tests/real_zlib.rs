//! Real check of the zlib backend against the Mario Party RZPK and NDCF files in the sample
//! projects: every stream found by its container's header unpacks to its stated size and packs
//! again to the same bytes. RZPK and NDCF are parsed minimally here (they have no reader yet).
//! Needs `CITRUSTOOL_CIA_DIR`; run with `--ignored`. Prints counts only.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use citrustool_archive::zlib;

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            walk(&p, out);
        } else if t.is_file() {
            out.push(p);
        }
    }
}

/// The (packed, plain size) pairs of the streams in an RZPK or NDCF file.
fn streams(b: &[u8]) -> Vec<(&[u8], usize)> {
    let mut v = Vec::new();
    match b.get(..4) {
        Some(b"RZPK") => {
            let (Some(count), Some(base), Some(pool)) =
                (u32_at(b, 8), u32_at(b, 0x0C), u32_at(b, 0x14))
            else {
                return v;
            };
            let (entry, first) = if pool == 0 {
                (44, 0x20)
            } else {
                (16, 0x20 + pool)
            };
            for i in 0..count {
                let at = first + i * entry;
                let (plain, packed, off) = if pool == 0 {
                    (
                        u32_at(b, at + 0x20),
                        u32_at(b, at + 0x24),
                        u32_at(b, at + 0x28),
                    )
                } else {
                    (u32_at(b, at + 4), u32_at(b, at + 8), u32_at(b, at + 12))
                };
                if let (Some(plain), Some(packed), Some(off)) = (plain, packed, off)
                    && let Some(s) = b.get(base + off..base + off + packed)
                    && !s.is_empty()
                {
                    v.push((s, plain));
                }
            }
        }
        Some(b"NDCF") => {
            if let (Some(plain), Some(packed)) = (u32_at(b, 8), u32_at(b, 12))
                && let Some(s) = b.get(0x10..0x10 + packed)
            {
                v.push((s, plain));
            }
        }
        _ => {}
    }
    v
}

#[test]
#[ignore = "needs CITRUSTOOL_CIA_DIR with the sample projects"]
fn real_zlib() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        panic!("CITRUSTOOL_CIA_DIR is not set");
    };
    let mut files = Vec::new();
    walk(&Path::new(&dir).join("projects"), &mut files);
    let (mut rzpk, mut ndcf) = (0, 0);
    let (mut streams_seen, mut unpacked, mut same) = (0, 0, 0);
    let mut bad_files = 0;
    for p in &files {
        let mut magic = [0u8; 4];
        let Ok(mut f) = fs::File::open(p) else {
            continue;
        };
        if f.read_exact(&mut magic).is_err() || !matches!(&magic, b"RZPK" | b"NDCF") {
            continue;
        }
        drop(f);
        let Ok(b) = fs::read(p) else { continue };
        if &magic == b"RZPK" {
            rzpk += 1;
        } else {
            ndcf += 1;
        }
        let mut file_ok = true;
        for (s, plain) in streams(&b) {
            streams_seen += 1;
            match zlib::decompress(s, plain) {
                Ok(raw) => {
                    unpacked += 1;
                    if zlib::compress(&raw).is_ok_and(|p| p == s) {
                        same += 1;
                    } else {
                        file_ok = false;
                    }
                }
                Err(_) => file_ok = false,
            }
        }
        bad_files += usize::from(!file_ok);
    }
    println!(
        "files RZPK {rzpk}, NDCF {ndcf}; streams {streams_seen}; unpacked to the stated size {unpacked}; \
         packed again byte-identical {same}; files with a mismatch {bad_files}"
    );
    println!("DONE");
    assert!(streams_seen > 0, "no RZPK or NDCF stream found");
    assert_eq!(unpacked, streams_seen);
    assert_eq!(same, streams_seen);
}
