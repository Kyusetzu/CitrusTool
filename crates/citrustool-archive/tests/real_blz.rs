//! Opt-in: every BLZ file and member the survey names under the folders in `CITRUSTOOL_BLZ_DIR` (a
//! path list): the `.arz` files (BLZ-packed DARCs), the whole-file BLZ BG4s and the BLZ-packed
//! BG4 members (bit 31 of the offset). Each is BLZ, unpacks, comes back byte-identical when
//! rewrapped unchanged, packs again to a stream that unpacks to the same bytes (and decodes in
//! place, as the console does), and `citrus-core`'s decoder reads it the same. The `.arz` files
//! list as DARCs through the members API. Over every other file and every member of the containers
//! the crate opens it counts what [`wrap::detect`] now takes for BLZ: no member, and files the
//! survey did not name (BLZ-packed CGFX and CFNT, `.bcrez`, `.bctez`, `.bcfnz`, and some `.bin`),
//! which get the same checks; a CGFX or CFNT among them must state its plain length. BG4 is read here with a
//! table check of its own, independent of [`citrustool_archive::bg4`] (and BG4 files are left out of
//! the walk over other files: `real_bg4` covers them). Prints counts and sizes only. Skipped
//! without the variable; run it with `--release`.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

use citrus_core::formats::blz::{MAX_CODE, blz_decompress};
use citrustool_archive::container::{self, Kind};
use citrustool_archive::members::{self, MAX_MEMBER};
use citrustool_archive::wrap::{self, Wrap};
use citrustool_archive::{MAX_DEPTH, blz};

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

fn read_range(f: &mut (impl Read + Seek), at: u64, n: u64) -> Option<Vec<u8>> {
    f.seek(SeekFrom::Start(at)).ok()?;
    let mut b = Vec::new();
    f.take(n).read_to_end(&mut b).ok()?;
    (b.len() as u64 == n).then_some(b)
}

/// A BG4's members (offset, stored size, packed) when its table is sound and every member lies
/// inside the file, as the survey's ruling for Task 4 reads it.
fn bg4_table(b: &[u8], len: u64, f: &mut (impl Read + Seek)) -> Option<Vec<(u64, u64, bool)>> {
    if b.get(..4)? != b"BG4\0" {
        return None;
    }
    let n = u64::from(u16::from_le_bytes(b.get(6..8)?.try_into().ok()?));
    let h = u64::from(u32::from_le_bytes(b.get(8..12)?.try_into().ok()?));
    if 0x10 + 14 * n > h || h > len {
        return None;
    }
    let table = read_range(f, 0x10, 14 * n)?;
    let mut out = Vec::new();
    for e in table.chunks_exact(14) {
        let off = u32::from_le_bytes(e[0..4].try_into().unwrap());
        let size = u32::from_le_bytes(e[4..8].try_into().unwrap());
        if off == 0 && size == 0x8000_0000 {
            continue;
        }
        let at = u64::from(off & 0x7FFF_FFFF);
        if at + u64::from(size) > len {
            return None;
        }
        out.push((at, u64::from(size), off >> 31 == 1));
    }
    Some(out)
}

/// The console's in-place decode (as the unit tests have it): None when a write would land on a
/// stream byte not yet read.
fn in_place(b: &[u8]) -> Option<Vec<u8>> {
    let f = blz::footer_of(b)?;
    let mut buf = vec![0u8; f.plain_len];
    buf[..b.len()].copy_from_slice(b);
    let (p, mut index, mut o) = (f.prefix, f.stream_end, f.plain_len);
    while index > p {
        index -= 1;
        let mut flags = buf[index];
        for _ in 0..8 {
            if index <= p {
                break;
            }
            if flags & 0x80 != 0 {
                index -= 2;
                let v = usize::from(buf[index]) | usize::from(buf[index + 1]) << 8;
                for _ in 0..(v >> 12) + 3 {
                    o -= 1;
                    if o < index {
                        return None;
                    }
                    buf[o] = buf[o + (v & 0xFFF) + 3];
                }
            } else {
                index -= 1;
                o -= 1;
                if o < index {
                    return None;
                }
                buf[o] = buf[index];
            }
            flags <<= 1;
        }
    }
    Some(buf)
}

#[derive(Default, Debug)]
struct Counts {
    found: usize,
    /// a length that is a multiple of 4 (the footer asks for it)
    aligned: usize,
    detected: usize,
    unpacked: usize,
    core_same: usize,
    kept: usize,
    repacked: usize,
    repacked_in_place: usize,
    repacked_raw: usize,
    original_in_place: usize,
    plain_bytes: u64,
    stored_bytes: u64,
    repacked_bytes: u64,
    encode_secs: f64,
    /// the largest by plain size: stored, plain, packed again, seconds
    largest: Option<(usize, usize, usize, f64)>,
    errors: BTreeMap<String, usize>,
}

impl Counts {
    /// Checks one BLZ file or member `b`; its plain bytes when it unpacked.
    fn check(&mut self, b: &[u8]) -> Option<Vec<u8>> {
        self.found += 1;
        self.aligned += usize::from(b.len() % 4 == 0);
        let mut fail = |why: &str| *self.errors.entry(why.into()).or_default() += 1;
        if wrap::detect(b) != Some(Wrap::Blz) {
            fail("not detected as BLZ");
            return None;
        }
        self.detected += 1;
        let Ok(plain) = blz::decompress(b) else {
            fail("does not unpack");
            return None;
        };
        if Some(plain.len() as u64) != wrap::unpacked_len(Wrap::Blz, b) {
            fail("size differs");
            return None;
        }
        self.unpacked += 1;
        self.core_same += usize::from(blz_decompress(b, MAX_CODE).ok().as_ref() == Some(&plain));
        self.original_in_place += usize::from(in_place(b).as_ref() == Some(&plain));
        self.kept += usize::from(wrap::rewrap(Some(Wrap::Blz), b, plain.clone()).unwrap() == b);
        let t = Instant::now();
        let packed = wrap::pack(Wrap::Blz, plain.clone()).unwrap();
        let secs = t.elapsed().as_secs_f64();
        self.encode_secs += secs;
        if packed == plain {
            self.repacked_raw += 1;
        } else if blz::decompress(&packed).as_ref() == Ok(&plain) {
            self.repacked += 1;
            self.repacked_in_place += usize::from(in_place(&packed).as_ref() == Some(&plain));
        } else {
            *self.errors.entry("repacked differs".into()).or_default() += 1;
        }
        self.plain_bytes += plain.len() as u64;
        self.stored_bytes += b.len() as u64;
        self.repacked_bytes += packed.len() as u64;
        if self.largest.is_none_or(|(_, p, _, _)| plain.len() > p) {
            self.largest = Some((b.len(), plain.len(), packed.len(), secs));
        }
        Some(plain)
    }

    fn print(&self, what: &str) {
        println!("{what}: {self:#?}");
        if self.plain_bytes > 0 {
            println!(
                "{what}: stored/plain {:.3}, repacked/plain {:.3}",
                self.stored_bytes as f64 / self.plain_bytes as f64,
                self.repacked_bytes as f64 / self.plain_bytes as f64
            );
        }
    }
}

/// What `wrap::detect` takes for BLZ that the survey does not name: members of the containers the
/// crate opens (at any depth) and other files, by the start of their stored bytes.
#[derive(Default, Debug)]
struct Taken {
    members: usize,
    members_blz: BTreeMap<String, usize>,
    files_footer: usize,
    /// by extension and plain start
    files_blz: BTreeMap<String, usize>,
    /// CGFX or CFNT whose header's file size is the plain length
    files_cgfx_sound: usize,
    files_cgfx: usize,
    plain_bg4_footer: usize,
    plain_bg4_blz: usize,
    plain_bg4_large: usize,
}

fn start(b: &[u8]) -> String {
    b.iter()
        .take(4)
        .map(|&c| {
            if c.is_ascii_alphanumeric() {
                c as char
            } else {
                '.'
            }
        })
        .collect()
}

/// Every member of the container `kind` in `src` (`len` bytes), `depth` levels down: counts the
/// ones [`container::member_wrap`] calls BLZ, and goes into the containers among them.
fn scan(kind: Kind, src: &mut (impl Read + Seek), len: u64, depth: usize, t: &mut Taken) {
    let Ok(list) = container::list(kind, src, len) else {
        return;
    };
    let padding = container::padding(kind, &list);
    for m in list
        .iter()
        .filter(|m| m.is_addressable() && !m.is_empty() && m.len() <= MAX_MEMBER)
    {
        t.members += 1;
        let peek = 0x1000.min(m.len());
        let Some(head) = read_range(src, m.range.start, peek) else {
            continue;
        };
        let tail_at = m.range.end - blz::TAIL.min(m.len() as usize) as u64;
        let Some(tail) = read_range(src, tail_at, m.range.end - tail_at) else {
            continue;
        };
        let may = wrap::by_type(&head).is_some()
            || wrap::by_footer(&tail, m.len()).is_some()
            || container::detect(&head, m.len()).is_some();
        if !may {
            continue;
        }
        let Some(stored) = read_range(src, m.range.start, m.len()) else {
            continue;
        };
        let w = container::member_wrap(padding, m.stated, &stored);
        if w == Some(Wrap::Blz) {
            *t.members_blz.entry(start(&stored)).or_default() += 1;
        }
        let plain = match container::plain_member(padding, m.stated, stored, MAX_MEMBER) {
            Ok((_, p)) => p,
            Err(_) => continue,
        };
        let n = plain.len() as u64;
        if depth + 1 < MAX_DEPTH
            && let Some(inner) = container::detect(&plain, n)
        {
            scan(inner, &mut Cursor::new(&plain), n, depth + 1, t);
        }
    }
}

#[test]
#[ignore = "needs CITRUSTOOL_BLZ_DIR"]
fn every_blz_file_and_member_unpacks_and_packs_again() {
    let Ok(dirs) = std::env::var("CITRUSTOOL_BLZ_DIR") else {
        return;
    };
    let (mut arz, mut whole_bg4, mut bg4_members, mut others) = (
        Counts::default(),
        Counts::default(),
        Counts::default(),
        Counts::default(),
    );
    let (mut arz_darc, mut arz_listed, mut arz_members) = (0, 0, 0);
    let (mut whole_bg4_sound, mut bg4_files, mut bg4_unread) = (0, 0, 0);
    let mut taken = Taken::default();
    let mut files_seen = 0;
    let started = Instant::now();
    for root in std::env::split_paths(&dirs) {
        let mut files = Vec::new();
        walk(&root, &mut files);
        for path in &files {
            files_seen += 1;
            let Ok(mut f) = File::open(path) else {
                continue;
            };
            let len = f.metadata().unwrap().len();
            let mut head = Vec::new();
            (&mut f).take(0x40).read_to_end(&mut head).unwrap();
            let is_arz = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("arz"));
            if is_arz {
                let b = std::fs::read(path).unwrap();
                let Some(plain) = arz.check(&b) else {
                    continue;
                };
                arz_darc +=
                    usize::from(container::detect(&plain, plain.len() as u64) == Some(Kind::Darc));
                let dir = path.parent().unwrap();
                let name = path.file_name().unwrap().to_str().unwrap();
                if let Ok((Kind::Darc, listed)) = members::list(dir, name) {
                    arz_listed += 1;
                    arz_members += listed.len();
                }
                continue;
            }
            if head.starts_with(b"BG4") {
                bg4_files += 1;
                if let Some(list) = bg4_table(&head, len, &mut f) {
                    for (at, size, packed) in list {
                        if packed && let Some(b) = read_range(&mut f, at, size) {
                            bg4_members.check(&b);
                        }
                    }
                    // a plain BG4 whose last member is BLZ ends the file as BLZ does
                    let tail_at = len.saturating_sub(blz::TAIL as u64);
                    let tail = read_range(&mut f, tail_at, len - tail_at).unwrap_or_default();
                    if wrap::by_footer(&tail, len).is_some() {
                        taken.plain_bg4_footer += 1;
                        if len > MAX_MEMBER {
                            taken.plain_bg4_large += 1;
                        } else {
                            let b = std::fs::read(path).unwrap();
                            taken.plain_bg4_blz += usize::from(wrap::detect(&b) == Some(Wrap::Blz));
                        }
                    }
                    continue;
                }
                let b = std::fs::read(path).unwrap();
                if blz::footer_of(&b).is_none() {
                    bg4_unread += 1;
                    continue;
                }
                if let Some(plain) = whole_bg4.check(&b) {
                    let n = plain.len() as u64;
                    whole_bg4_sound +=
                        usize::from(bg4_table(&plain, n, &mut Cursor::new(&plain)).is_some());
                }
                continue;
            }
            // every other file: what is now taken for BLZ, top level and in its members
            let tail_at = len.saturating_sub(blz::TAIL as u64);
            let tail = read_range(&mut f, tail_at, len - tail_at).unwrap_or_default();
            if wrap::by_footer(&tail, len).is_some() && len <= MAX_MEMBER {
                taken.files_footer += 1;
                let b = std::fs::read(path).unwrap();
                if wrap::detect(&b) == Some(Wrap::Blz)
                    && let Some(plain) = others.check(&b)
                {
                    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
                    let key = format!("{} {}", ext.unwrap_or_default(), start(&plain));
                    *taken.files_blz.entry(key).or_default() += 1;
                    if plain.starts_with(b"CGFX") || plain.starts_with(b"CFNT") {
                        taken.files_cgfx += 1;
                        let size = plain
                            .get(12..16)
                            .map(|s| u32::from_le_bytes(s.try_into().unwrap()));
                        taken.files_cgfx_sound += usize::from(size == Some(plain.len() as u32));
                    }
                }
            }
            let name = path.to_str();
            if let Some(kind) = container::detect_at(&head_for(&mut f, len), len, name, None) {
                f.seek(SeekFrom::Start(0)).unwrap();
                scan(kind, &mut f, len, 1, &mut taken);
            }
        }
    }
    println!("files seen: {files_seen}, BG4 files: {bg4_files}, BG4 not read here: {bg4_unread}");
    arz.print("arz");
    println!("arz: unpack to DARC {arz_darc}, list as DARC {arz_listed} ({arz_members} members)");
    whole_bg4.print("whole-file BLZ BG4");
    println!("whole-file BLZ BG4: unpack to a sound BG4 {whole_bg4_sound}");
    bg4_members.print("BG4 packed members");
    others.print("other BLZ files");
    println!("taken for BLZ elsewhere: {taken:#?}");
    println!("seconds: {:.1}", started.elapsed().as_secs_f64());
    for c in [&arz, &whole_bg4, &bg4_members, &others] {
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        assert_eq!(c.aligned, c.found);
        assert_eq!(c.kept, c.found);
        assert_eq!(c.core_same, c.found);
        assert_eq!(c.repacked + c.repacked_raw, c.found);
        assert_eq!(c.repacked_in_place, c.repacked);
    }
    assert_eq!(arz_listed, arz.found);
    assert_eq!(whole_bg4_sound, whole_bg4.found);
    assert!(taken.members_blz.is_empty(), "{:?}", taken.members_blz);
    assert_eq!(others.found, taken.files_blz.values().sum::<usize>());
}

/// The first bytes of `f` as a container check reads them.
fn head_for(f: &mut File, len: u64) -> Vec<u8> {
    read_range(f, 0, len.min(container::HEAD as u64)).unwrap_or_default()
}
