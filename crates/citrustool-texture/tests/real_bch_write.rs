//! Real check of BCH texture writes against the sample projects (`$CITRUSTOOL_CIA_DIR/projects/`,
//! read only; skipped without it). Opt-in: run it in release with
//! `cargo test --release -p citrustool-texture --test real_bch_write -- --ignored --nocapture`.
//!
//! Every distinct BCH (by its bytes) at any depth, found as the h3d real check finds them
//! (loose files, loose files behind a codec, every member of every container through
//! `members::walk_admitted` with whole views and no walk cache, so nothing is written), whose
//! compat value has its textures read: the first texture that reads is decoded and encoded
//! again to its own pixels through [`bch::pixels`] and written with [`bch::replace`], in memory.
//! The file must read back with an identical texture list (the textures and the ones that fail),
//! and only that texture's bytes may differ. Only counts are printed: no names, paths or
//! addresses.

use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::members::{self, Hooks, MAX_MEMBER, Seen, Step};
use citrustool_archive::wrap;
use citrustool_h3d::{self as h3d, Slot, Support};
use citrustool_texture::bch;
use citrustool_texture::pica;

fn files(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == ".citrus") {
            continue;
        }
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            files(&p, out);
        } else if t.is_file() {
            out.push((p, e.metadata().map_or(0, |m| m.len())));
        }
    }
}

#[derive(Default)]
struct Tally {
    counts: BTreeMap<String, u64>,
    errors: BTreeMap<String, u64>,
}

impl Tally {
    fn add(&mut self, key: impl Into<String>) {
        *self.counts.entry(key.into()).or_default() += 1;
    }
    fn fail(&mut self, why: impl Into<String>) {
        *self.errors.entry(why.into()).or_default() += 1;
    }
    fn merge(&mut self, other: Tally) {
        for (k, v) in other.counts {
            *self.counts.entry(k).or_default() += v;
        }
        for (k, v) in other.errors {
            *self.errors.entry(k).or_default() += v;
        }
    }
}

fn hash_of(b: &[u8]) -> (u64, usize) {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.hash(&mut h);
    (h.finish(), b.len())
}

/// Survey §4.1's gap method for textures with a level under 8 × 8: the gap to the next texture
/// address in the data, against the size by halving alone and the size with each level floored
/// at 8 (as CGFX stores them). Files with cube textures are left out (their faces are not
/// listed); the last texture of the data has no gap.
fn small_levels(b: &[u8], c: &str, t: &mut Tally) {
    let Ok(parsed) = h3d::Bch::parse(b) else {
        return;
    };
    let Ok(list) = bch::read(b) else { return };
    let small = list
        .textures
        .iter()
        .filter(|x| bch::whole_levels(x) < x.levels)
        .count();
    if small > 0 {
        t.add(format!("{c} small: files"));
    }
    for _ in 0..small {
        t.add(format!("{c} small: textures (all files)"));
    }
    let cubes = list
        .textures
        .iter()
        .filter(|x| bch::cube(b, x).unwrap_or(true))
        .count();
    for _ in 0..cubes {
        t.add(format!("{c} cube textures"));
    }
    if cubes > 0 {
        t.add(format!("{c} files with cube textures"));
        return;
    }
    let data = parsed.span(h3d::Section::Data);
    let (start, end) = (data.offset as usize, (data.offset + data.len) as usize);
    let mut at: Vec<usize> = list
        .textures
        .iter()
        .map(|x| x.offset)
        .filter(|&o| o >= start && o < end)
        .collect();
    at.sort_unstable();
    at.dedup();
    for x in &list.textures {
        if bch::whole_levels(x) == x.levels {
            continue;
        }
        t.add(format!("{c} small: textures"));
        if x.width < 8 || x.height < 8 {
            t.add(format!("{c} small: a side under 8"));
        }
        let floored = pica::data_size(x.format, x.width, x.height, x.levels);
        let halved = x.size;
        let Some(&next) = at.iter().find(|&&o| o > x.offset) else {
            t.add(format!("{c} small: gap unknown (last or outside the data)"));
            continue;
        };
        let gap = next - x.offset;
        let near = |size: usize| gap >= size && gap - size < 0x80;
        let key = match (gap == halved, gap == floored, near(halved), near(floored)) {
            (true, _, _, _) => "gap equals the halving size",
            (_, true, _, _) => "gap equals the floored size",
            (_, _, true, true) => "gap fits both within 127 (ambiguous)",
            (_, _, true, false) => "gap is the halving size + padding",
            (_, _, false, true) => "gap is the floored size + padding",
            _ if gap < halved => "gap smaller than the halving size",
            _ if gap < floored => "gap between the halving and the floored size",
            _ => "gap larger than both by 128 or more",
        };
        t.add(format!("{c} small: {key}"));
    }
}

/// One BCH: its first texture encoded again to its own pixels, written and read back.
fn check(b: &[u8], seen: &Mutex<HashSet<(u64, usize)>>, t: &mut Tally) {
    let Some(compat) = b.get(4).copied() else {
        return;
    };
    if h3d::support(compat, Slot::Textures) != Support::Read {
        return;
    }
    if !seen.lock().unwrap().insert(hash_of(b)) {
        return;
    }
    let c = format!("{compat:#04x}");
    let extent = h3d::stated_extent(b).map_or(b.len(), |e| (e as usize).min(b.len()));
    small_levels(&b[..extent], &c, t);
    let Ok(before) = bch::read(&b[..extent]) else {
        t.add(format!("{c} texture slot not read"));
        return;
    };
    if before.textures.is_empty() {
        t.add(format!("{c} no texture"));
        return;
    }
    t.add(format!("{c} files"));
    // a cube takes no single image (its faces go in one by one, checked below); the first
    // other texture is written
    let mut first = None;
    for x in &before.textures {
        if !bch::cube(b, x).unwrap_or(false) {
            first = Some(x);
            break;
        }
        let want = "is a cube texture: its six faces go in as PNGs";
        match bch::replace(b, x, &vec![0u8; x.size]) {
            Err(e) if e.to_string().contains(want) => {
                t.add(format!("{c} refused: a single image for a cube"));
            }
            _ => t.fail(format!("{c} not refused: a single image for a cube")),
        }
    }
    let Some(first) = first else {
        t.add(format!("{c} files with no writable texture"));
        return;
    };
    let level0 = first.width * first.height * first.format.bits() / 8;
    let image = match b
        .get(first.offset..first.offset + level0)
        .map(|px| pica::decode(first.format, px, first.width, first.height))
    {
        Some(Ok(image)) => image,
        Some(Err(e)) => return t.fail(format!("{c} decode: {e}")),
        None => return t.fail(format!("{c} level 0 runs past the file")),
    };
    let out = match bch::pixels(b, first, &image).and_then(|d| bch::replace(b, first, &d)) {
        Ok(out) => out,
        Err(e) => {
            // the reason without any texture's name
            let mut why = e.to_string();
            let names = before.textures.iter().map(|x| &x.name);
            for name in names.chain(before.failed.iter().map(|(n, _)| n)) {
                if !name.is_empty() {
                    why = why.replace(name.as_str(), "<name>");
                }
            }
            return t.fail(format!("{c} not written: {why}"));
        }
    };
    t.add(format!("{c} re-encoded"));
    let (at, end) = (first.offset, first.offset + first.size);
    if out.len() != b.len() || out[..at] != b[..at] || out[end..] != b[end..] {
        return t.fail(format!("{c} bytes outside the texture changed"));
    }
    if out[at..end] == b[at..end] {
        t.add(format!("{c} pixels unchanged by the re-encode"));
    }
    match bch::read(&out[..extent]) {
        Ok(after) if after.textures == before.textures && after.failed == before.failed => {
            t.add(format!("{c} read back identical"));
        }
        Ok(_) => t.fail(format!("{c} texture list differs")),
        Err(e) => t.fail(format!("{c} not read back: {e}")),
    }
}

/// Level 0 of `x` whose pixels start at `at`.
fn level0(b: &[u8], x: &citrustool_texture::cgfx::CgfxTexture, at: usize) -> Option<pica::Rgba> {
    let size = x.width * x.height * x.format.bits() / 8;
    pica::decode(x.format, b.get(at..at + size)?, x.width, x.height).ok()
}

/// `image` with every colour inverted: a change every format keeps.
fn inverted(image: &pica::Rgba) -> pica::Rgba {
    let mut out = image.clone();
    for p in &mut out.pixels {
        for c in &mut p[..3] {
            *c = 255 - *c;
        }
    }
    out
}

/// Criterion 4 of the BCH extension (spec §5): in one BCH, every cube's six faces and every
/// mipped texture, decoded (as an export decodes them) and written back through `bch::write`,
/// give the file byte for byte. Then one face of the first cube and the first mipped texture
/// are changed: each reads back as written and nothing else changes.
fn cube_mip_check(b: &[u8], seen: &Mutex<HashSet<(u64, usize)>>, t: &mut Tally) {
    let Some(compat) = b.get(4).copied() else {
        return;
    };
    if h3d::support(compat, Slot::Textures) != Support::Read
        || !seen.lock().unwrap().insert(hash_of(b))
    {
        return;
    }
    let c = format!("{compat:#04x}");
    let extent = h3d::stated_extent(b).map_or(b.len(), |e| (e as usize).min(b.len()));
    let b = &b[..extent];
    let Ok(list) = bch::read(b) else {
        return;
    };
    // (texture, face, its level 0 at, its image)
    let mut parts = Vec::new();
    for x in &list.textures {
        let faces = match bch::faces(b, x) {
            Ok(f) => f,
            Err(e) => {
                t.fail(format!(
                    "{c} cube faces not read: {}",
                    scrub(&e.to_string(), &list)
                ));
                continue;
            }
        };
        match faces {
            Some(faces) => {
                t.add(format!("{c} cubes"));
                if x.levels > 1 {
                    t.add(format!("{c} cubes with mips"));
                }
                for (k, at) in faces.into_iter().enumerate() {
                    parts.push((x, Some(k), at));
                }
            }
            None if x.levels > 1 => {
                t.add(format!("{c} mipped textures"));
                parts.push((x, None, x.offset));
            }
            None => {}
        }
        if bch::whole_levels(x) < x.levels {
            t.add(format!("{c} textures with levels under 8×8"));
        }
    }
    if parts.is_empty() {
        return;
    }
    t.add(format!("{c} files with cubes or mips"));
    let mut changes = Vec::new();
    for &(x, face, at) in &parts {
        let Some(image) = level0(b, x, at) else {
            return t.fail(format!("{c} level 0 not decoded"));
        };
        let data = match face {
            Some(k) => bch::face_pixels(b, x, k, &image),
            None => bch::pixels(b, x, &image),
        };
        match data {
            Ok(d) => changes.push((x, face, d)),
            Err(e) => return t.fail(format!("{c} not encoded: {}", scrub(&e.to_string(), &list))),
        }
    }
    match bch::write(b, &changes) {
        Ok(out) if out == b => {
            for _ in &changes {
                t.add(format!("{c} faces and mipped textures back byte for byte"));
            }
            t.add(format!("{c} files back byte for byte"));
        }
        Ok(_) => return t.fail(format!("{c} unchanged images changed bytes")),
        Err(e) => return t.fail(format!("{c} not written: {}", scrub(&e.to_string(), &list))),
    }
    // one change each: the first cube's face 0, the first mipped texture
    let cube = parts.iter().find(|p| p.1.is_some());
    let mipped = parts.iter().find(|p| p.1.is_none());
    for (what, part) in [("cube face", cube), ("mipped texture", mipped)] {
        let Some(&(x, face, at)) = part else { continue };
        let image = inverted(&level0(b, x, at).unwrap());
        let data = match face {
            Some(k) => bch::face_pixels(b, x, k, &image),
            None => bch::pixels(b, x, &image),
        };
        let out = match data.and_then(|d| bch::write(b, &[(x, face, d.clone())]).map(|o| (o, d))) {
            Ok(o) => o,
            Err(e) => {
                t.fail(format!(
                    "{c} {what} not written: {}",
                    scrub(&e.to_string(), &list)
                ));
                continue;
            }
        };
        let (out, data) = out;
        let end = at + x.size;
        if out.len() != b.len() || out[..at] != b[..at] || out[end..] != b[end..] {
            t.fail(format!("{c} {what}: bytes outside it changed"));
            continue;
        }
        let written = level0(&data, x, 0);
        if written.is_none() || level0(&out, x, at) != written {
            t.fail(format!("{c} {what} not read back as written"));
            continue;
        }
        match bch::read(&out) {
            Ok(after) if after.textures == list.textures && after.failed == list.failed => {
                t.add(format!("{c} {what} changed and read back"));
            }
            _ => t.fail(format!("{c} {what}: texture list differs")),
        }
    }
}

/// A reason without any texture's name.
fn scrub(why: &str, list: &bch::BchTextures) -> String {
    let mut why = why.to_string();
    let names = list.textures.iter().map(|x| &x.name);
    for name in names.chain(list.failed.iter().map(|(n, _)| n)) {
        if !name.is_empty() {
            why = why.replace(name.as_str(), "<name>");
        }
    }
    why
}

type Check = fn(&[u8], &Mutex<HashSet<(u64, usize)>>, &mut Tally);

/// Every BCH of one project file: the file itself (plain or behind a codec) and every member.
fn visit(
    check: Check,
    root: &Path,
    rel: &str,
    path: &Path,
    len: u64,
    seen: &Mutex<HashSet<(u64, usize)>>,
    t: &mut Tally,
) {
    let mut head = [0u8; 16];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    let head = &head[..n];
    let maybe = h3d::is_bch(head)
        || (len <= MAX_MEMBER && (wrap::detect(head).is_some() || wrap::by_type(head).is_some()));
    if maybe && let Ok(b) = std::fs::read(path) {
        if h3d::is_bch(&b) {
            check(&b, seen, t);
        } else if wrap::detect(&b).is_some()
            && let Ok((Some(_), plain)) = wrap::unwrap(&b)
            && h3d::is_bch(&plain)
        {
            check(&plain, seen, t);
        }
    }
    let mut listed = |_: &str, _, _: &[citrustool_archive::Member], _: bool| {};
    let mut admit = |_: &str, _: u64| true;
    let mut hooks = Hooks {
        admit: &mut admit,
        listed: &mut listed,
        whole: true,
    };
    let _ = members::walk_admitted(root, rel, false, &mut hooks, &mut |s: &Seen| {
        if !h3d::is_bch(s.head) {
            return Step::Enter;
        }
        check(s.head, seen, t);
        Step::Skip
    });
}

#[test]
#[ignore = "real check over the sample projects"]
fn bch_textures_write_back_in_place_in_the_samples() {
    run(check, " files");
}

#[test]
#[ignore = "real check over the sample projects"]
fn bch_cubes_and_mips_round_trip_in_the_samples() {
    run(cube_mip_check, " files with cubes or mips");
}

/// Runs `check` over every distinct BCH of the sample projects and prints the counts; fails
/// on any failure or when no count ends in `found`.
fn run(check: Check, found: &str) {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR not set; skipped");
        return;
    };
    let projects = Path::new(&dir).join("projects");
    if !projects.is_dir() {
        eprintln!("no projects in CITRUSTOOL_CIA_DIR; skipped");
        return;
    }
    let mut roots: Vec<PathBuf> = std::fs::read_dir(&projects)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    roots.sort();
    let mut jobs = Vec::new();
    for (i, root) in roots.iter().enumerate() {
        let mut found = Vec::new();
        files(root, &mut found);
        for (path, len) in found {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if rel != "citrus.toml" {
                jobs.push((i, rel, path, len));
            }
        }
    }
    jobs.sort_by_key(|j| std::cmp::Reverse(j.3));
    let seen = Mutex::default();
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    let mut t = Tally::default();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut t = Tally::default();
                    loop {
                        let k = next.fetch_add(1, Ordering::Relaxed);
                        let Some((i, rel, path, len)) = jobs.get(k) else {
                            break;
                        };
                        visit(check, &roots[*i], rel, path, *len, &seen, &mut t);
                    }
                    t
                })
            })
            .collect();
        for h in handles {
            t.merge(h.join().unwrap());
        }
    });
    println!("{} project files", jobs.len());
    for (k, v) in &t.counts {
        println!("{v:>10}  {k}");
    }
    for (k, v) in &t.errors {
        println!("{v:>10}  FAILED {k}");
    }
    let files: u64 = t
        .counts
        .iter()
        .filter(|(k, _)| k.ends_with(found))
        .map(|(_, v)| v)
        .sum();
    assert!(files > 0, "no BCH with textures found");
    assert!(t.errors.is_empty(), "{:#?}", t.errors);
}
