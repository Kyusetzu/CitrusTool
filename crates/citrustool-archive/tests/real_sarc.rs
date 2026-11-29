//! Opt-in: every SARC and Yaz0 file under the folders in `CITRUSTOOL_SARC_DIR` (a path list).
//! Yaz0 unpacks to the size its header gives and packs again to bytes that unpack the same; every
//! SARC (loose or inside Yaz0) lists, reads each member, rebuilds byte-identical unchanged and
//! takes a grown member with every other member kept. Prints counts and sizes only. Skipped
//! without the variable; run it with `--release`.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::Instant;

use citrustool_archive::container::{self, Kind};
use citrustool_archive::{sarc, wrap, yaz0};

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
struct Sarcs {
    files: usize,
    listed: usize,
    members: usize,
    nameless: usize,
    read: usize,
    unchanged: usize,
    grown: usize,
    big_endian: usize,
    hash_signed: usize,
    hash_unsigned_only: usize,
    hash_neither: usize,
    attr_top_not_0_or_1: usize,
    duplicate_segments: usize,
    sarcs_with_duplicates: usize,
    shared_name_offsets: usize,
    errors: BTreeMap<String, usize>,
}

fn unsigned_hash(name: &[u8], m: u32) -> u32 {
    name.iter()
        .fold(0u32, |h, &c| h.wrapping_mul(m).wrapping_add(u32::from(c)))
}

fn check_sarc(b: &[u8], s: &mut Sarcs) {
    s.files += 1;
    let fail = |s: &mut Sarcs, why: String| *s.errors.entry(why).or_default() += 1;
    let len = b.len() as u64;
    let members = match container::list(Kind::Sarc, &mut Cursor::new(b), len) {
        Ok(m) => m,
        Err(_) => return fail(s, "list fails".into()),
    };
    s.listed += 1;
    s.members += members.len();
    s.nameless += members.iter().filter(|m| m.name.is_none()).count();
    let mut seen = std::collections::BTreeMap::<&str, usize>::new();
    for m in &members {
        *seen.entry(m.segment.as_str()).or_default() += 1;
    }
    let dups: usize = seen.values().filter(|&&n| n > 1).sum();
    s.duplicate_segments += dups;
    s.sarcs_with_duplicates += usize::from(dups > 0);
    let head = sarc::read(b).unwrap();
    let mut offsets = std::collections::BTreeMap::<u32, usize>::new();
    for n in head.nodes.iter().filter(|n| n.name.is_some()) {
        *offsets.entry(n.attr & 0xFFFF).or_default() += 1;
    }
    s.shared_name_offsets += offsets.values().filter(|&&n| n > 1).sum::<usize>();
    s.big_endian += usize::from(head.order == sarc::Order::Big);
    for n in &head.nodes {
        if n.attr >> 24 > 1 {
            s.attr_top_not_0_or_1 += 1;
        }
        if let Some(name) = &n.name {
            if sarc::hash(name, head.multiplier) == n.hash {
                s.hash_signed += 1;
            } else if unsigned_hash(name, head.multiplier) == n.hash {
                s.hash_unsigned_only += 1;
            } else {
                s.hash_neither += 1;
            }
        }
    }
    let mut all_read = true;
    for m in &members {
        let found = container::find(Kind::Sarc, &members, &m.segment);
        match found.map(|f| container::read(Kind::Sarc, &mut Cursor::new(b), f)) {
            Some(Ok(bytes)) if bytes.len() as u64 == m.len() => {}
            _ => all_read = false,
        }
    }
    if all_read {
        s.read += 1;
    } else {
        fail(s, "a member does not read".into());
    }
    let mut out = Vec::new();
    match container::rebuild(Kind::Sarc, &mut Cursor::new(b), &BTreeMap::new(), &mut out) {
        Ok(()) if out == b => s.unchanged += 1,
        Ok(()) => fail(s, "unchanged rebuild differs".into()),
        Err(_) => return fail(s, "rebuild fails".into()),
    }
    // grow the first member in data order by 0x101 bytes
    let Some(first) = members.iter().min_by_key(|m| m.range.start) else {
        s.grown += 1;
        return;
    };
    let mut bytes = b[first.range.start as usize..first.range.end as usize].to_vec();
    bytes.extend([0x5A; 0x101]);
    let replace = BTreeMap::from([(first.segment.clone(), bytes.clone())]);
    let mut new = Vec::new();
    if container::rebuild(Kind::Sarc, &mut Cursor::new(b), &replace, &mut new).is_err() {
        return fail(s, "grow fails".into());
    }
    let after = container::list(Kind::Sarc, &mut Cursor::new(&new), new.len() as u64).unwrap();
    let ok = members.iter().zip(&after).all(|(o, n)| {
        let align = 1u64 << o.range.start.trailing_zeros().min(7);
        let got = &new[n.range.start as usize..n.range.end as usize];
        let want: &[u8] = if o.segment == first.segment {
            &bytes
        } else {
            &b[o.range.start as usize..o.range.end as usize]
        };
        o.segment == n.segment && got == want && n.range.start % align == 0
    });
    if ok {
        s.grown += 1;
    } else {
        fail(s, "grown rebuild loses a member or its alignment".into());
    }
}

#[test]
#[ignore = "needs CITRUSTOOL_SARC_DIR"]
fn every_sarc_and_yaz0_reads_and_rebuilds() {
    let Ok(dirs) = std::env::var("CITRUSTOOL_SARC_DIR") else {
        return;
    };
    let mut files = Vec::new();
    for dir in std::env::split_paths(&dirs) {
        walk(&dir, &mut files);
    }
    let mut s = Sarcs::default();
    let (mut yaz, mut yaz_unpacked, mut yaz_repacked, mut yaz_sarc) = (0, 0, 0, 0);
    let (mut yaz_kept, mut yaz_header_set) = (0, 0);
    let mut yaz_errors: BTreeMap<String, usize> = BTreeMap::new();
    let (mut yaz_in, mut yaz_out, mut encode_secs) = (0u64, 0u64, 0f64);
    let mut largest_szs: Option<(u64, PathBuf)> = None;
    for path in &files {
        let mut head = [0u8; 0x40];
        let n = std::fs::File::open(path)
            .and_then(|mut f| f.read(&mut head))
            .unwrap_or(0);
        let head = &head[..n];
        if head.starts_with(b"Yaz0") {
            yaz += 1;
            let b = std::fs::read(path).unwrap();
            let is_szs = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("szs"));
            if is_szs
                && largest_szs
                    .as_ref()
                    .is_none_or(|(n, _)| (b.len() as u64) > *n)
            {
                largest_szs = Some((b.len() as u64, path.clone()));
            }
            let plain = match yaz0::decompress(&b) {
                Ok(p) if Some(p.len() as u64) == wrap::plain_len(&b) => p,
                Ok(_) => {
                    *yaz_errors.entry("size differs".into()).or_default() += 1;
                    continue;
                }
                Err(e) => {
                    *yaz_errors.entry(e.to_string()).or_default() += 1;
                    continue;
                }
            };
            yaz_unpacked += 1;
            yaz_header_set += usize::from(b[8..16].iter().any(|&c| c != 0));
            if wrap::rewrap(Some(wrap::Wrap::Yaz0), &b, plain.clone()).unwrap() == b {
                yaz_kept += 1;
            }
            let t = Instant::now();
            let packed = yaz0::compress(&plain);
            encode_secs += t.elapsed().as_secs_f64();
            yaz_in += plain.len() as u64;
            yaz_out += packed.len() as u64;
            if yaz0::decompress(&packed).is_ok_and(|p| p == plain) {
                yaz_repacked += 1;
            } else {
                *yaz_errors.entry("repack differs".into()).or_default() += 1;
            }
            if sarc::is_sarc(&plain) {
                yaz_sarc += 1;
                check_sarc(&plain, &mut s);
            }
        } else if head.starts_with(b"SARC") {
            let b = std::fs::read(path).unwrap();
            if sarc::is_sarc(&b) {
                check_sarc(&b, &mut s);
            } else {
                *s.errors
                    .entry("SARC magic without BOM/SFAT".into())
                    .or_default() += 1;
            }
        }
    }
    println!(
        "Yaz0: {yaz} files, {yaz_unpacked} unpack to their size, {yaz_kept} rewrap unchanged \
         byte-identical, {yaz_repacked} pack again and read back, {yaz_header_set} with header \
         bytes 8..16 set, {yaz_sarc} hold a SARC; encode {} MiB -> {} MiB in {encode_secs:.1} s; \
         errors {yaz_errors:?}",
        yaz_in >> 20,
        yaz_out >> 20
    );
    println!("SARC (loose and in Yaz0): {s:?}");
    if let Some((len, path)) = largest_szs {
        let b = std::fs::read(&path).unwrap();
        let plain = yaz0::decompress(&b).unwrap();
        let t = Instant::now();
        let packed = yaz0::compress(&plain);
        println!(
            "largest .szs: {} KiB packed, {} KiB plain; encoded to {} KiB in {:.2} s",
            len >> 10,
            plain.len() >> 10,
            packed.len() >> 10,
            t.elapsed().as_secs_f64()
        );
    }
}
