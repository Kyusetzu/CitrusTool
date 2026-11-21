//! Opt-in: every GARC under the folders in `CITRUSTOOL_GARC_DIR` (a path list) reads, rewrites
//! byte-identical with nothing replaced, takes a replaced sub-file, and every pack inside reads
//! and rebuilds byte-identical. Prints counts only. Skipped without the variable.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Write};
use std::path::{Path, PathBuf};

use citrustool_archive::{lz11, pack, read_sub, read_tables, rebuild_pack, rewrite};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// A writer that compares what it is given with a file, byte by byte.
struct Compare {
    file: BufReader<File>,
    at: u64,
    first_difference: Option<u64>,
}

impl Write for Compare {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut expected = vec![0; buf.len()];
        let n = read_full(&mut self.file, &mut expected)?;
        if self.first_difference.is_none() {
            if let Some(i) = (0..buf.len()).find(|&i| i >= n || buf[i] != expected[i]) {
                self.first_difference = Some(self.at + i as u64);
            }
        }
        self.at += buf.len() as u64;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

#[derive(Default, Debug)]
struct Counts {
    archives: usize,
    v4: usize,
    v6: usize,
    identical: usize,
    entries: usize,
    subs: usize,
    multi: usize,
    lz11: usize,
    packs: usize,
    packs_aligned_0x80: usize,
    packs_identical: usize,
    capitals_not_pack: usize,
    replaced: usize,
}

#[test]
fn every_real_garc_round_trips() {
    let Some(dirs) = std::env::var_os("CITRUSTOOL_GARC_DIR") else {
        return;
    };
    let mut files = Vec::new();
    for dir in std::env::split_paths(&dirs) {
        walk(&dir, &mut files);
    }
    files.sort();
    let mut c = Counts::default();
    let mut magics: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for path in files {
        let mut magic = [0u8; 4];
        let mut f = File::open(&path).unwrap();
        if f.read_exact(&mut magic).is_err() || &magic != b"CRAG" {
            continue;
        }
        let where_ = path.display().to_string();
        let mut src = BufReader::new(File::open(&path).unwrap());
        let g = read_tables(&mut src).unwrap_or_else(|e| panic!("{where_}: {e}"));
        c.archives += 1;
        if g.version == 0x0600 {
            c.v6 += 1;
        } else {
            c.v4 += 1;
        }
        c.entries += g.entries.len();
        c.multi += g.entries.iter().filter(|e| e.subs.len() > 1).count();
        // unchanged: byte-identical, compared while streaming
        let mut cmp = Compare {
            file: BufReader::new(File::open(&path).unwrap()),
            at: 0,
            first_difference: None,
        };
        rewrite(&mut src, &g, &BTreeMap::new(), &mut cmp).unwrap();
        let rest = read_full(&mut cmp.file, &mut [0u8; 1]).unwrap();
        assert!(
            cmp.first_difference.is_none() && rest == 0,
            "{where_}: differs at {:?}",
            cmp.first_difference
        );
        c.identical += 1;
        // every sub-file and the packs inside
        let mut subs = Vec::new();
        for (e, entry) in g.entries.iter().enumerate() {
            for k in 0..entry.subs.len() {
                c.subs += 1;
                let stored = read_sub(&mut src, &g, e, k).unwrap();
                let plain = if lz11::is_lz11(&stored) {
                    c.lz11 += 1;
                    lz11::decompress(&stored).unwrap()
                } else {
                    stored
                };
                let two = plain.len() >= 4
                    && plain[..2].iter().all(u8::is_ascii_uppercase)
                    && !plain[2..4].iter().all(u8::is_ascii_alphanumeric);
                if two {
                    let m = magics
                        .entry(String::from_utf8_lossy(&plain[..2]).into())
                        .or_default();
                    if pack(&plain).is_some() {
                        m.0 += 1
                    } else {
                        m.1 += 1
                    }
                }
                if let Some(p) = pack(&plain) {
                    c.packs += 1;
                    if p.members.iter().all(|m| m.start % 0x80 == 0) {
                        c.packs_aligned_0x80 += 1;
                    }
                    assert_eq!(
                        rebuild_pack(&plain, &p, &BTreeMap::new()),
                        plain,
                        "{where_}"
                    );
                    c.packs_identical += 1;
                } else if plain.len() >= 2 && plain[..2].iter().all(u8::is_ascii_uppercase) {
                    c.capitals_not_pack += 1;
                }
                subs.push((e, k));
            }
        }
        // a replaced sub-file in a copy (in memory, small archives only)
        let size = std::fs::metadata(&path).unwrap().len();
        if size <= 64 << 20 {
            let bytes = std::fs::read(&path).unwrap();
            let (e, k) = subs[subs.len() / 2];
            let old = read_sub(&mut Cursor::new(&bytes), &g, e, k).unwrap();
            let new = if lz11::is_lz11(&old) {
                let mut p = lz11::decompress(&old).unwrap();
                p.extend(b"grown");
                lz11::again(&old, p)
            } else {
                [&old[..], b"grown"].concat()
            };
            let mut out = Vec::new();
            let replace = BTreeMap::from([((e, k), new.clone())]);
            rewrite(&mut Cursor::new(&bytes), &g, &replace, &mut out).unwrap();
            let mut now = Cursor::new(&out);
            let h = read_tables(&mut now).unwrap_or_else(|e| panic!("{where_}: {e}"));
            assert_eq!(h.entries.len(), g.entries.len());
            for &(e2, k2) in &subs {
                let got = read_sub(&mut now, &h, e2, k2).unwrap();
                if (e2, k2) == (e, k) {
                    assert_eq!(got, new, "{where_}");
                } else {
                    let was = read_sub(&mut Cursor::new(&bytes), &g, e2, k2).unwrap();
                    assert_eq!(got, was, "{where_}");
                }
            }
            c.replaced += 1;
        }
    }
    println!("{c:?}");
    println!("two-letter magics (packs, not packs): {magics:?}");
}
