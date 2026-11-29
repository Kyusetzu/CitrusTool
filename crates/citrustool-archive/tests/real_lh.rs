//! Opt-in: every `.cx` and `.z` file under the folders in `CITRUSTOOL_LH_DIR` (a path list) is CX
//! LH, unpacks to the size its header gives, comes back byte-identical when rewrapped unchanged,
//! and packs again to a stream that unpacks to the same bytes (padded as the original was). The
//! members walk opens each that holds a container as a CX LH-packed top file. Over every other
//! file it may walk it counts the members whose plain bytes are still CX LH (the walk shows plain
//! bytes, so a packed member it unpacked is not seen here; the survey found none in containers).
//! Prints counts and sizes only. Skipped without the variable; run it with `--release`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use citrustool_archive::lh;
use citrustool_archive::members::{self, Step};
use citrustool_archive::wrap::{self, Wrap};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.file_name().is_some_and(|n| n == ".citrus") {
            continue;
        }
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn is_lh_name(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cx") || e.eq_ignore_ascii_case("z"))
}

#[derive(Default, Debug)]
struct Counts {
    files: usize,
    is_lh: usize,
    unpacked: usize,
    form_32bit: usize,
    kept: usize,
    repacked: usize,
    repacked_is_lh: usize,
    pad32_originals: usize,
    pad32_kept: usize,
    trailer: BTreeMap<usize, usize>,
    plain_bytes: u64,
    stored_bytes: u64,
    repacked_bytes: u64,
    encode_secs: f64,
    errors: BTreeMap<String, usize>,
}

/// The members walk over `file` (under `root`): whether it opened, its members, how many of
/// them are still CX LH after the walk, and the first member's address.
fn walk_members(root: &Path, file: &str) -> (bool, usize, usize, Option<String>) {
    let (mut seen, mut packed) = (0, 0);
    let mut last = String::new();
    let mut first = None;
    let opened = members::walk(root, file, &mut |m| {
        // a member asked for whole is shown twice
        if m.address != last {
            seen += 1;
            last = m.address.to_string();
            first.get_or_insert_with(|| last.clone());
        }
        if !m.whole && m.head.first() == Some(&0x40) {
            return Step::Whole;
        }
        packed += usize::from(m.whole && lh::is_lh(m.head));
        Step::Enter
    })
    .is_ok();
    (opened, seen, packed, first)
}

#[test]
#[ignore = "needs CITRUSTOOL_LH_DIR"]
fn every_cx_and_z_is_lh_and_packs_again() {
    let Ok(dirs) = std::env::var("CITRUSTOOL_LH_DIR") else {
        return;
    };
    let mut c = Counts::default();
    let (mut tops_opened, mut top_members, mut left_packed, mut top_wrap_lh) = (0, 0, 0, 0);
    let (mut others, mut others_opened, mut other_members, mut other_packed) = (0, 0, 0, 0);
    // the largest by unpacked size: stored, unpacked, packed again, seconds
    let mut largest: Option<(usize, usize, usize, f64)> = None;
    let started = Instant::now();
    for root in std::env::split_paths(&dirs) {
        let mut files = Vec::new();
        walk(&root, &mut files);
        for path in &files {
            let rel = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if !is_lh_name(path) {
                if members::may_walk(path) {
                    others += 1;
                    let (opened, n, p, _) = walk_members(&root, &rel);
                    others_opened += usize::from(opened);
                    other_members += n;
                    other_packed += p;
                }
                continue;
            }
            c.files += 1;
            let b = std::fs::read(path).unwrap();
            let fail = |c: &mut Counts, why: String| *c.errors.entry(why).or_default() += 1;
            if !lh::is_lh(&b) {
                fail(&mut c, "not CX LH".into());
                continue;
            }
            c.is_lh += 1;
            c.form_32bit += usize::from(b[1..4] == [0, 0, 0]);
            let used = lh::validate(&b).unwrap();
            *c.trailer.entry(b.len() - used).or_default() += 1;
            let plain = match lh::decompress(&b) {
                Ok(p) if Some(p.len() as u64) == lh::plain_len(&b) => p,
                Ok(_) => {
                    fail(&mut c, "size differs".into());
                    continue;
                }
                Err(e) => {
                    fail(&mut c, e.to_string());
                    continue;
                }
            };
            c.unpacked += 1;
            if wrap::rewrap(Some(Wrap::Lh), &b, plain.clone()).unwrap() == b {
                c.kept += 1;
            }
            let t = Instant::now();
            let packed = wrap::keep_header(Wrap::Lh, &b, lh::compress(&plain));
            let secs = t.elapsed().as_secs_f64();
            c.encode_secs += secs;
            c.plain_bytes += plain.len() as u64;
            c.stored_bytes += b.len() as u64;
            c.repacked_bytes += packed.len() as u64;
            if lh::decompress(&packed).is_ok_and(|p| p == plain) {
                c.repacked += 1;
            } else {
                fail(&mut c, "packed again, unpacks otherwise".into());
            }
            c.repacked_is_lh += usize::from(lh::is_lh(&packed));
            if b.len() % 32 == 0 {
                c.pad32_originals += 1;
                c.pad32_kept += usize::from(packed.len() % 32 == 0);
            }
            if largest.is_none_or(|(_, n, _, _)| plain.len() > n) {
                largest = Some((b.len(), plain.len(), packed.len(), secs));
            }
            let (opened, n, p, first) = walk_members(&root, &rel);
            if let Some(first) = first {
                let w = members::wraps(&root, &first).unwrap();
                top_wrap_lh += usize::from(w.first() == Some(&Some(Wrap::Lh)));
            }
            tops_opened += usize::from(opened);
            top_members += n;
            left_packed += p;
        }
    }
    println!("{c:#?}");
    println!(
        "members walk: {tops_opened} of {} CX LH files open as containers ({top_wrap_lh} with \
         the wrap CX LH at the top), {top_members} members, {left_packed} still CX LH",
        c.files
    );
    println!(
        "members walk over {others} other files ({others_opened} open): {other_members} members, \
         {other_packed} still CX LH"
    );
    if let Some((stored, plain, packed, secs)) = largest {
        println!(
            "largest: {plain} bytes unpacked, {stored} stored, {packed} packed again \
             (ratio {:.2} vs {:.2}), {secs:.2} s to pack",
            plain as f64 / packed as f64,
            plain as f64 / stored as f64
        );
    }
    println!(
        "all: {} bytes unpacked, {} stored, {} packed again, {:.1} s packing, {:.1} s in all",
        c.plain_bytes,
        c.stored_bytes,
        c.repacked_bytes,
        c.encode_secs,
        started.elapsed().as_secs_f64()
    );
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    assert_eq!(c.files, c.kept);
    assert_eq!(c.files, c.repacked);
    assert_eq!(c.files, c.repacked_is_lh);
    assert_eq!(c.pad32_originals, c.pad32_kept);
    assert_eq!(left_packed + other_packed, 0);
    assert_eq!(top_wrap_lh, tops_opened);
}
