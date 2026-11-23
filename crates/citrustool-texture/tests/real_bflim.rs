//! Opt-in: every BFLIM under the projects in `CITRUSTOOL_PROJECTS_DIR` (a folder of project
//! folders), loose and inside containers (through `members::walk`). Counts the footer's values,
//! decodes each through `flim`, and for lossless formats encodes the stored image back to its
//! exact bytes and takes a changed image. A second test checks which reading of swizzle 4 and 8
//! gives images the projects also ship unturned (BFLIM swizzle 0 or BCLIM). Prints counts only,
//! never names or content. Skipped without the variable; run it with `--release`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use citrustool_archive::members;
use citrustool_texture::pica::{self, Format, Rgba};
use citrustool_texture::{clim, flim};

const FOOTER: usize = 0x28;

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

/// The magic of a CLIM or FLIM footer at the end of `tail` whose file size (in the footer's byte
/// order) says the file is `len` long.
fn footer(tail: &[u8], len: u64) -> Option<[u8; 4]> {
    let f = tail.get(tail.len().checked_sub(FOOTER)?..)?;
    let big = f[4..6] == [0xFE, 0xFF];
    let b = [f[12], f[13], f[14], f[15]];
    let size = if big {
        u32::from_be_bytes(b)
    } else {
        u32::from_le_bytes(b)
    };
    let magic = [f[0], f[1], f[2], f[3]];
    (u64::from(size) == len && (&magic == b"CLIM" || &magic == b"FLIM")).then_some(magic)
}

/// Calls `visit` with the whole bytes of every BFLIM (and, with `clims`, BCLIM) of the projects,
/// loose ones and members, and whether it is a DARC's own member; the number of loose ones, None
/// without the variable.
fn every_image(clims: bool, visit: &mut dyn FnMut(&[u8], bool)) -> Option<usize> {
    let dir = std::env::var_os("CITRUSTOOL_PROJECTS_DIR")?;
    let wanted = |m: [u8; 4]| &m == b"FLIM" || (clims && &m == b"CLIM");
    let mut loose = 0;
    for project in std::fs::read_dir(&dir).unwrap().flatten() {
        let root = project.path();
        if !root.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        walk(&root, &mut files);
        for path in files {
            let mut f = std::fs::File::open(&path).unwrap();
            let len = f.metadata().unwrap().len();
            if len >= FOOTER as u64 {
                let mut tail = [0u8; FOOTER];
                f.seek(SeekFrom::End(-(FOOTER as i64))).unwrap();
                f.read_exact(&mut tail).unwrap();
                if footer(&tail, len).is_some_and(wanted) {
                    loose += 1;
                    visit(&std::fs::read(&path).unwrap(), false);
                }
            }
            if !members::may_walk(&path) {
                continue;
            }
            let rel = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let mut darcs = BTreeSet::new();
            let mut magic = [0u8; 4];
            f.seek(SeekFrom::Start(0)).unwrap();
            if f.read_exact(&mut magic).is_ok() && &magic == b"darc" {
                darcs.insert(rel.clone());
            }
            let _ = members::walk(&root, &rel, &mut |m| {
                if !footer(m.tail, m.len).is_some_and(wanted) {
                    if m.head.starts_with(b"darc") {
                        darcs.insert(m.address.to_string());
                    }
                    return members::Step::Enter;
                }
                if !m.whole {
                    return members::Step::Whole;
                }
                let parent = m.address.rsplit_once("::").map_or("", |(p, _)| p);
                visit(m.head, darcs.contains(parent));
                members::Step::Skip
            });
        }
    }
    Some(loose)
}

fn count<K: Ord>(map: &mut BTreeMap<K, usize>, k: K) {
    *map.entry(k).or_default() += 1;
}

#[derive(Default, Debug)]
#[allow(dead_code)] // read through Debug
struct Counts {
    files: usize,
    bom: BTreeMap<String, usize>,
    version: BTreeMap<String, usize>,
    width: BTreeMap<u16, usize>,
    height: BTreeMap<u16, usize>,
    alignment: BTreeMap<u16, usize>,
    format: BTreeMap<u8, usize>,
    /// (format, swizzle)
    swizzle: BTreeMap<(u8, u8), usize>,
    decoded: usize,
    lossless_exact: usize,
    lossless_replaced: usize,
    refused: BTreeMap<String, usize>,
    in_darc: usize,
    refused_in_darc: usize,
}

#[test]
fn every_bflim_counts_and_decodes() {
    let mut c = Counts::default();
    let loose = every_image(false, &mut |b, in_darc| {
        c.files += 1;
        c.in_darc += usize::from(in_darc);
        let f = &b[b.len() - FOOTER..];
        let le16 = |o: usize| u16::from_le_bytes([f[o], f[o + 1]]);
        count(&mut c.bom, format!("{:02X}{:02X}", f[4], f[5]));
        count(
            &mut c.version,
            format!("{:08X}", u32::from_le_bytes([f[8], f[9], f[10], f[11]])),
        );
        let imag = 0x14;
        count(&mut c.width, le16(imag + 8));
        count(&mut c.height, le16(imag + 10));
        count(&mut c.alignment, le16(imag + 12));
        count(&mut c.format, f[imag + 14]);
        count(&mut c.swizzle, (f[imag + 14], f[imag + 15]));
        let facts = match flim::read(b) {
            Ok(facts) => facts,
            Err(e) => {
                // the reason without numbers, so that alike refusals count together
                let why: String = e
                    .to_string()
                    .chars()
                    .filter(|c| !c.is_ascii_digit())
                    .collect();
                c.refused_in_darc += usize::from(in_darc);
                return count(&mut c.refused, why);
            }
        };
        let image = flim::decode(b).unwrap();
        c.decoded += 1;
        if facts.format.lossy() {
            return;
        }
        let full = pica::decode(facts.format, b, facts.stored_width, facts.stored_height).unwrap();
        let data = pica::encode(facts.format, &full).unwrap();
        c.lossless_exact += usize::from(data[..] == b[..b.len() - FOOTER]);
        let mut changed = image.clone();
        if let Some(k) = changed.pixels.iter().position(|p| *p != changed.pixels[0]) {
            changed.pixels.swap(0, k);
            let out = flim::replace(b, &changed).unwrap();
            let ok = flim::decode(&out).unwrap() == changed
                && out[out.len() - FOOTER..] == b[b.len() - FOOTER..];
            c.lossless_replaced += usize::from(ok);
        } else {
            c.lossless_replaced += 1;
        }
    });
    let Some(loose) = loose else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    eprintln!("loose BFLIMs: {loose}");
    eprintln!("{c:#?}");
}

/// A hash of the `w`×`h` image `get` gives.
fn hash_of(w: usize, h: usize, get: &dyn Fn(usize, usize) -> [u8; 4]) -> u64 {
    let mut hs = DefaultHasher::new();
    (w, h).hash(&mut hs);
    for y in 0..h {
        for x in 0..w {
            get(x, y).hash(&mut hs);
        }
    }
    hs.finish()
}

type Reading<'a> = (&'static str, Box<dyn Fn(usize, usize) -> [u8; 4] + 'a>);
/// (swizzle, reading, format, footer version)
type Key = (u8, &'static str, Format, u32);

#[test]
fn swizzle_readings_match_unturned_images() {
    let mut plain: HashSet<u64> = HashSet::new();
    // per turned image whose readings differ: each reading's hash
    let mut readings: Vec<(Key, u64)> = Vec::new();
    // a check of the DARC tracking: BCLIMs do sit in DARCs
    let mut clims_in_darc = 0;
    let found = every_image(true, &mut |b, in_darc| {
        let f = &b[b.len() - FOOTER..];
        if &f[..4] == b"CLIM" {
            clims_in_darc += usize::from(in_darc);
            if let Ok(image) = clim::decode(b) {
                plain.insert(hash_of(image.width, image.height, &|x, y| image.get(x, y)));
            }
            return;
        }
        let imag = 0x14;
        let w = usize::from(u16::from_le_bytes([f[imag + 8], f[imag + 9]]));
        let h = usize::from(u16::from_le_bytes([f[imag + 10], f[imag + 11]]));
        let (Some(format), swizzle) = (Format::from_clim(f[imag + 14]), f[imag + 15]) else {
            return;
        };
        let version = u32::from_le_bytes([f[8], f[9], f[10], f[11]]);
        let p = |v: usize| v.max(8).next_power_of_two();
        let (pw, ph) = (p(w), p(h));
        let (sw, sh) = if swizzle == 0 { (pw, ph) } else { (ph, pw) };
        if pica::data_size(format, sw, sh, 1) != b.len() - FOOTER {
            return;
        }
        let s: Rgba = pica::decode(format, b, sw, sh).unwrap();
        if swizzle == 0 {
            plain.insert(hash_of(w, h, &|x, y| s.get(x, y)));
            return;
        }
        let all: [Reading; 4] = [
            ("rotate (ph-1-y, x)", Box::new(|x, y| s.get(ph - 1 - y, x))),
            ("shifted (y+ph-h, x)", Box::new(|x, y| s.get(y + ph - h, x))),
            ("transpose (y, x)", Box::new(|x, y| s.get(y, x))),
            ("mirrored (y, w-1-x)", Box::new(|x, y| s.get(y, w - 1 - x))),
        ];
        let hashes: Vec<u64> = all.iter().map(|(_, g)| hash_of(w, h, g.as_ref())).collect();
        if hashes.iter().collect::<BTreeSet<_>>().len() < hashes.len() {
            return;
        }
        for ((name, _), hs) in all.iter().zip(hashes) {
            readings.push(((swizzle, name, format, version), hs));
        }
    });
    if found.is_none() {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    }
    eprintln!(
        "unturned images: {}; BCLIMs in a DARC: {clims_in_darc}",
        plain.len()
    );
    let mut by_reading: BTreeMap<(u8, &str), (usize, usize)> = BTreeMap::new();
    let mut by_format: BTreeMap<Key, (usize, usize)> = BTreeMap::new();
    for ((swizzle, name, format, version), hs) in &readings {
        let hit = usize::from(plain.contains(hs));
        let e = by_reading.entry((*swizzle, name)).or_default();
        e.0 += 1;
        e.1 += hit;
        let e = by_format
            .entry((*swizzle, name, *format, *version))
            .or_default();
        e.0 += 1;
        e.1 += hit;
    }
    for ((swizzle, name), (n, hit)) in by_reading {
        eprintln!("swizzle {swizzle}, {name}: {hit} of {n} match");
    }
    for ((swizzle, name, format, version), (n, hit)) in by_format {
        let chosen = (swizzle == 4 && name.starts_with("rotate"))
            || (swizzle == 8 && name.starts_with("transpose"));
        if chosen {
            eprintln!("  swizzle {swizzle} {format:?} version {version:08X}: {hit} of {n} match");
        }
    }
}
