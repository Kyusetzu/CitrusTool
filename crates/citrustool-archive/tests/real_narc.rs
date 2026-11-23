//! Opt-in: every NARC under the folders in `CITRUSTOOL_NARC_DIR` (a path list), loose or inside
//! Yaz0. Each lists, reads every member, rebuilds byte-identical unchanged and takes a grown member
//! with every other member kept on 4 bytes. Counts named and nameless NARCs and the members with
//! the Camelot 0x60 header. Prints counts only. Skipped without the variable; run it with
//! `--release`.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use citrustool_archive::container::{self, Kind};
use citrustool_archive::{narc, yaz0};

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

#[derive(Default, Debug)]
struct Narcs {
    loose: usize,
    in_yaz0: usize,
    magic_but_no_narc: usize,
    listed: usize,
    named: usize,
    nameless: usize,
    members: usize,
    members_not_utf8: usize,
    empty_members: usize,
    duplicate_segments: usize,
    narcs_with_duplicates: usize,
    read: usize,
    unchanged: usize,
    grown: usize,
    camelot_members: usize,
    first_byte_0x60_not_camelot: usize,
    narcs_with_camelot: usize,
    size_field_not_len: usize,
    /// The most path bytes per name-table byte, and per file byte, in thousandths.
    max_paths_per_table_milli: u64,
    max_paths_per_len_milli: u64,
    max_table_len: usize,
    errors: BTreeMap<String, usize>,
}

fn check(b: &[u8], s: &mut Narcs) {
    let fail = |s: &mut Narcs, why: String| *s.errors.entry(why).or_default() += 1;
    let len = b.len() as u64;
    let members = match container::list(Kind::Narc, &mut Cursor::new(b), len) {
        Ok(m) => m,
        Err(_) => return fail(s, "list fails".into()),
    };
    s.listed += 1;
    let n = narc::read(b).unwrap();
    if n.named {
        s.named += 1;
    } else {
        s.nameless += 1;
    }
    s.members += members.len();
    let u16_le = |at: usize| usize::from(u16::from_le_bytes([b[at], b[at + 1]]));
    let u32_le = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
    s.size_field_not_len += usize::from(u32_le(8) != b.len());
    if b[4..6] == [0xFE, 0xFF] {
        let btnf = u16_le(0xC) + u32_le(u16_le(0xC) + 4);
        let table = u32_le(btnf + 4) - 8;
        let paths: usize = n
            .files
            .iter()
            .map(|f| f.path.as_ref().map_or(0, Vec::len))
            .sum();
        s.max_table_len = s.max_table_len.max(table);
        let milli = |a: usize, d: usize| (a as u64 * 1000) / d.max(1) as u64;
        s.max_paths_per_table_milli = s.max_paths_per_table_milli.max(milli(paths, table));
        s.max_paths_per_len_milli = s.max_paths_per_len_milli.max(milli(paths, b.len()));
    }
    s.narcs_with_duplicates += usize::from(
        members.len() > {
            let mut segments: Vec<&str> = members.iter().map(|m| m.segment.as_str()).collect();
            segments.sort_unstable();
            segments.dedup();
            segments.len()
        },
    );
    s.empty_members += members.iter().filter(|m| m.is_empty()).count();
    s.members_not_utf8 += (n.files.iter())
        .filter(|f| f.path.is_some() && f.shown_name().is_none())
        .count();
    let mut seen = BTreeMap::<&str, usize>::new();
    for m in &members {
        *seen.entry(m.segment.as_str()).or_default() += 1;
    }
    s.duplicate_segments += seen.values().filter(|&&k| k > 1).sum::<usize>();
    let mut all_read = true;
    let mut camelot = 0;
    for m in &members {
        let found = container::find(Kind::Narc, &members, &m.segment);
        match found.map(|f| container::read(Kind::Narc, &mut Cursor::new(b), f)) {
            Some(Ok(bytes)) if bytes.len() as u64 == m.len() => {
                if narc::is_camelot(&bytes) {
                    camelot += 1;
                } else if bytes.first() == Some(&0x60) {
                    s.first_byte_0x60_not_camelot += 1;
                }
            }
            _ => all_read = false,
        }
    }
    s.camelot_members += camelot;
    s.narcs_with_camelot += usize::from(camelot > 0);
    if all_read {
        s.read += 1;
    } else {
        fail(s, "a member does not read".into());
    }
    let mut out = Vec::new();
    match container::rebuild(Kind::Narc, &mut Cursor::new(b), &BTreeMap::new(), &mut out) {
        Ok(()) if out == b => s.unchanged += 1,
        Ok(()) => fail(s, "unchanged rebuild differs".into()),
        Err(_) => return fail(s, "rebuild fails".into()),
    }
    // grow the first member in data order by 0x101 bytes
    let Some(first) = members.iter().min_by_key(|m| m.range.start) else {
        s.grown += 1;
        return;
    };
    if seen[first.segment.as_str()] > 1 {
        s.grown += 1;
        return;
    }
    let mut bytes = b[first.range.start as usize..first.range.end as usize].to_vec();
    bytes.extend([0x5A; 0x101]);
    let replace = BTreeMap::from([(first.segment.clone(), bytes.clone())]);
    let mut new = Vec::new();
    if container::rebuild(Kind::Narc, &mut Cursor::new(b), &replace, &mut new).is_err() {
        return fail(s, "grow fails".into());
    }
    let after = container::list(Kind::Narc, &mut Cursor::new(&new), new.len() as u64).unwrap();
    let ok = members.iter().zip(&after).all(|(o, m)| {
        let got = &new[m.range.start as usize..m.range.end as usize];
        let want: &[u8] = if o.segment == first.segment {
            &bytes
        } else {
            &b[o.range.start as usize..o.range.end as usize]
        };
        let align = 1u64 << o.range.start.trailing_zeros().min(2);
        o.segment == m.segment && got == want && m.range.start % align == 0
    });
    if ok {
        s.grown += 1;
    } else {
        fail(s, "grown rebuild loses a member or its alignment".into());
    }
}

#[test]
#[ignore = "needs CITRUSTOOL_NARC_DIR"]
fn every_narc_reads_and_rebuilds() {
    let Ok(dirs) = std::env::var("CITRUSTOOL_NARC_DIR") else {
        return;
    };
    let mut files = Vec::new();
    for dir in std::env::split_paths(&dirs) {
        walk(&dir, &mut files);
    }
    let mut s = Narcs::default();
    for path in &files {
        let mut head = [0u8; 4];
        let n = std::fs::File::open(path)
            .and_then(|mut f| f.read(&mut head))
            .unwrap_or(0);
        let head = &head[..n];
        if head == b"NARC" {
            let b = std::fs::read(path).unwrap();
            if narc::is_narc(&b, b.len() as u64) {
                s.loose += 1;
                check(&b, &mut s);
            } else {
                s.magic_but_no_narc += 1;
            }
        } else if head == b"Yaz0" {
            let b = std::fs::read(path).unwrap();
            let Ok(plain) = yaz0::decompress(&b) else {
                continue;
            };
            if plain.starts_with(b"NARC") {
                if narc::is_narc(&plain, plain.len() as u64) {
                    s.in_yaz0 += 1;
                    check(&plain, &mut s);
                } else {
                    s.magic_but_no_narc += 1;
                }
            }
        }
    }
    println!("NARC (loose and in Yaz0): {s:?}");
}
