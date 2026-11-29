//! Opt-in: every BG4 under the folders in `CITRUSTOOL_BG4_DIR` (a path list; reads only, writes
//! go to copies in a temporary folder).
//!
//! `real_bg4s_read_and_rebuild`: every file starting `BG4` opens through `members::list` (plain
//! in place, whole-file BLZ through BLZ) or is reported with its category; a plain BG4 ending in a
//! BLZ member detects as BG4, never as BLZ; every member reads (packed ones through bit 31),
//! hashes are counted against the names; each plain BG4 rebuilds byte-identical with its members
//! written back as they are (streamed and compared against the file, large ones too); in a copy,
//! one member per file takes a grown write through `members::write`, every other member stays
//! identical and every hash valid, the old bytes written back give the original byte for byte
//! (size-0 members' offsets included), and `members::restore` gives the file back. Nested BG4s
//! (in raw or packed members) list, rebuild identical and take a write, and by address list and
//! open through `members` and are gone into by `members::walk`.
//!
//! Prints counts only. Skipped without the variable; run with `--release -- --ignored`.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use citrustool_archive::container::{self, Kind, Member};
use citrustool_archive::members::{self, MAX_MEMBER};
use citrustool_archive::nested::{self, Bounds, Budget, Edit};
use citrustool_archive::{ArchiveError, bg4, blz, wrap};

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

#[derive(Default, Debug)]
struct Counts {
    files: BTreeMap<&'static str, usize>,
    versions: BTreeMap<u16, usize>,
    over_64_mib: usize,
    largest: u64,
    members: usize,
    packed: usize,
    packed_blz: usize,
    packed_not_blz: usize,
    raw: usize,
    empty_named: usize,
    hashes_ok: usize,
    hash_mismatches: usize,
    ends_blz: usize,
    ends_blz_as_bg4: usize,
    ends_blz_as_blz_file: usize,
    rebuilt_identical: usize,
    rebuilt_partly: usize,
    written: usize,
    written_packed: usize,
    stored_raw_after_write: usize,
    others_kept: usize,
    hashes_valid_after: usize,
    restored: usize,
    rebuilt_back: usize,
    nested: BTreeMap<&'static str, usize>,
    errors: BTreeMap<String, usize>,
}

/// An error's kind alone: its text may name members.
fn kind(e: &ArchiveError) -> &'static str {
    match e {
        ArchiveError::Format { what, .. } => what,
        ArchiveError::Missing(_) => "missing",
        ArchiveError::Unsupported(_) => "unsupported",
        ArchiveError::Io(_) => "I/O",
        ArchiveError::Cancelled => "cancelled",
    }
}

fn fail(c: &mut Counts, why: impl Into<String>) {
    *c.errors.entry(why.into()).or_default() += 1;
}

fn bump(m: &mut BTreeMap<&'static str, usize>, k: &'static str) {
    *m.entry(k).or_default() += 1;
}

/// A writer that compares what it gets with `other` from its start.
struct Same<R: Read> {
    other: R,
    same: bool,
    n: u64,
}

impl<R: Read> Write for Same<R> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut want = vec![0u8; buf.len()];
        if self.same && (self.other.read_exact(&mut want).is_err() || want != buf) {
            self.same = false;
        }
        self.n += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn same_files(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else {
        return false;
    };
    if ma.len() != mb.len() {
        return false;
    }
    let mut cmp = Same {
        other: BufReader::new(File::open(b).unwrap()),
        same: true,
        n: 0,
    };
    std::io::copy(&mut BufReader::new(File::open(a).unwrap()), &mut cmp).unwrap();
    cmp.same
}

fn read_range(f: &mut (impl Read + Seek), r: std::ops::Range<u64>) -> Vec<u8> {
    f.seek(SeekFrom::Start(r.start)).unwrap();
    let mut b = vec![0u8; (r.end - r.start) as usize];
    f.read_exact(&mut b).unwrap();
    b
}

/// The members of the plain BG4 `f` (`len` bytes) written back as they are, as far as 64 MiB of
/// them: the rebuild streamed and compared with `again`. Whether all were taken.
fn rebuild_as_it_was(
    f: &mut (impl Read + Seek),
    len: u64,
    list: &[Member],
    again: impl Read,
) -> Option<bool> {
    let mut replace = BTreeMap::new();
    let mut held = 0;
    for m in list.iter().filter(|m| m.len() <= 1 << 20) {
        if held + m.len() > 64 << 20 {
            break;
        }
        held += m.len();
        replace.insert(m.segment.clone(), read_range(f, m.range.clone()));
    }
    let all = replace.len() == list.len();
    let mut cmp = Same {
        other: again,
        same: true,
        n: 0,
    };
    container::rebuild(Kind::Bg4, f, &replace, &mut cmp).ok()?;
    (cmp.same && cmp.n == len).then_some(all)
}

fn bounds(budget: &Budget) -> Bounds<'_> {
    Bounds {
        max: MAX_MEMBER,
        budget,
        progress: &wrap::no_progress,
    }
}

/// A nested BG4 `plain` (a member's plain bytes): lists, rebuilds identical, takes a grown write
/// of its first member with bytes through [`nested::apply_members`], the others kept.
fn check_nested(plain: &[u8], packed: bool, c: &mut Counts) -> bool {
    let len = plain.len() as u64;
    if container::detect(plain, len) != Some(Kind::Bg4) {
        return false;
    }
    check_nested_bg4(plain, len, packed, c);
    true
}

fn check_nested_bg4(plain: &[u8], len: u64, packed: bool, c: &mut Counts) {
    bump(
        &mut c.nested,
        if packed {
            "in packed members"
        } else {
            "in raw members"
        },
    );
    let Ok(list) = container::list(Kind::Bg4, &mut Cursor::new(plain), len) else {
        return fail(c, "nested: list fails");
    };
    c.nested
        .entry("members")
        .and_modify(|n| *n += list.len())
        .or_insert(list.len());
    match rebuild_as_it_was(&mut Cursor::new(plain), len, &list, plain) {
        Some(_) => bump(&mut c.nested, "rebuilt identical"),
        None => return fail(c, "nested: rebuild differs"),
    }
    let Some(m) = list.iter().find(|m| !m.is_empty() && m.is_addressable()) else {
        return;
    };
    let budget = Budget::new(4 * MAX_MEMBER);
    let b = bounds(&budget);
    let path = vec![m.segment.clone()];
    let Ok(Some(level)) =
        nested::open_last(Kind::Bg4, &mut Cursor::new(plain), len, &path, &b, "n")
    else {
        return fail(c, "nested: member does not open");
    };
    let mut grown = level.into_plain();
    grown.extend(b"grown");
    let mut edit = Edit::default();
    edit.set(&path, grown.clone());
    let replace = match nested::apply_members(
        Kind::Bg4,
        &mut Cursor::new(plain),
        len,
        &edit.members,
        1,
        &b,
        "n",
    ) {
        Ok(r) => r,
        Err(e) => return fail(c, format!("nested: write fails: {}", kind(&e))),
    };
    let mut out = Vec::new();
    if replace
        .rebuild(Kind::Bg4, &mut Cursor::new(plain), &mut out, u64::MAX)
        .is_err()
    {
        return fail(c, "nested: rebuild with the write fails");
    }
    let n = out.len() as u64;
    let after = container::list(Kind::Bg4, &mut Cursor::new(&out), n).unwrap();
    let kept = list.iter().zip(&after).all(|(o, a)| {
        o.segment == m.segment
            || plain[o.range.start as usize..o.range.end as usize]
                == out[a.range.start as usize..a.range.end as usize]
    });
    let back = nested::open_last(Kind::Bg4, &mut Cursor::new(&out), n, &path, &b, "n")
        .ok()
        .flatten()
        .map(|l| l.into_plain());
    if kept && back.as_deref() == Some(&grown[..]) {
        bump(&mut c.nested, "written");
    } else {
        fail(c, "nested: write not as asked");
    }
}

/// A plain BG4 file at `path`: members, hashes, nested BG4s and the rebuild as it was. Gives its
/// members and the segments of those that hold a BG4.
fn check_plain(path: &Path, len: u64, c: &mut Counts) -> Option<(Vec<Member>, Vec<String>)> {
    let mut f = BufReader::new(File::open(path).unwrap());
    let g = bg4::read(&mut f).ok()?;
    *c.versions.entry(g.version).or_default() += 1;
    let mismatches = g.hash_mismatches();
    c.hash_mismatches += mismatches;
    c.hashes_ok += g.members().count() - mismatches;
    let list = container::list(Kind::Bg4, &mut f, len).ok()?;
    let mut nested_at = Vec::new();
    if g.index_only {
        return Some((list, nested_at));
    }
    for m in &list {
        c.members += 1;
        if m.is_empty() {
            c.empty_named += 1;
            continue;
        }
        let stored = read_range(&mut f, m.range.clone());
        match container::plain_member(0, m.stated, stored, MAX_MEMBER) {
            Ok((Some(_), plain)) => {
                c.packed += 1;
                c.packed_blz += 1;
                if check_nested(&plain, true, c) {
                    nested_at.push(m.segment.clone());
                }
            }
            Ok((None, stored)) => {
                if m.stated == container::Stated::Plain {
                    c.raw += 1;
                } else {
                    c.packed += 1;
                    c.packed_not_blz += 1;
                }
                if check_nested(&stored, false, c) {
                    nested_at.push(m.segment.clone());
                }
            }
            Err(e) => fail(c, format!("member does not read: {}", kind(&e))),
        }
    }
    match rebuild_as_it_was(
        &mut f,
        len,
        &list,
        BufReader::new(File::open(path).unwrap()),
    ) {
        Some(true) => c.rebuilt_identical += 1,
        Some(false) => c.rebuilt_partly += 1,
        None => fail(c, "rebuild as it was differs"),
    }
    Some((list, nested_at))
}

/// The nested BG4s of the file `name` in `dir` (at `nested_at`) by address: each lists and opens
/// through `members`, and `members::walk` goes into each.
fn check_nested_addresses(dir: &Path, name: &str, nested_at: &[String], c: &mut Counts) {
    if nested_at.is_empty() {
        return;
    }
    for seg in nested_at {
        let at = format!("{name}::{seg}");
        match members::list(dir, &at) {
            Ok((Kind::Bg4, _)) => bump(&mut c.nested, "members::list by address"),
            _ => fail(c, "nested: members::list by address fails"),
        }
        match members::open_container(dir, &at) {
            Ok(o) if o.kind == Kind::Bg4 => bump(&mut c.nested, "members::open_container"),
            _ => fail(c, "nested: members::open_container fails"),
        }
    }
    let mut entered = std::collections::BTreeSet::new();
    let walked = members::walk(dir, name, &mut |seen| {
        let mut parts = seen.address.split("::");
        if let (Some(_), Some(seg), Some(_)) = (parts.next(), parts.next(), parts.next()) {
            entered.insert(seg.to_string());
        }
        members::Step::Enter
    });
    if walked.is_err() {
        return fail(c, "nested: walk fails");
    }
    for seg in nested_at {
        if entered.contains(seg) {
            bump(&mut c.nested, "entered by members::walk");
        } else {
            fail(c, "nested: walk does not go in");
        }
    }
}

/// In a copy of `path`: the smallest member with bytes grows through `members::write`; the others
/// stay identical, every hash valid; `members::restore` gives the file back.
fn check_write(path: &Path, list: &[Member], c: &mut Counts) {
    let Some(m) = list
        .iter()
        .filter(|m| !m.is_empty() && m.is_addressable())
        .min_by_key(|m| m.len())
    else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("t.dat");
    std::fs::copy(path, &copy).unwrap();
    let address = format!("t.dat::{}", m.segment);
    let Ok(mut grown) = members::read(dir.path(), &address) else {
        return fail(c, "write: member does not read");
    };
    grown.extend(b"grown member");
    if let Err(e) = members::write(dir.path(), &address, &grown) {
        return fail(c, format!("write fails: {}", kind(&e)));
    }
    c.written += 1;
    if members::read(dir.path(), &address).ok().as_deref() != Some(&grown[..]) {
        fail(c, "write: reads back otherwise");
    }
    let mut a = BufReader::new(File::open(path).unwrap());
    let mut b = BufReader::new(File::open(&copy).unwrap());
    let n = std::fs::metadata(&copy).unwrap().len();
    let after = container::list(Kind::Bg4, &mut b, n).unwrap();
    let mut kept = true;
    for (o, x) in list.iter().zip(&after) {
        if o.segment == m.segment {
            if o.stated != container::Stated::Plain {
                c.written_packed += 1;
                if x.stated == container::Stated::Plain {
                    c.stored_raw_after_write += 1;
                }
            }
            continue;
        }
        kept &= o.stated == x.stated
            && o.len() == x.len()
            && (o.len() > MAX_MEMBER
                || read_range(&mut a, o.range.clone()) == read_range(&mut b, x.range.clone()));
    }
    c.others_kept += usize::from(kept);
    let g = bg4::read(&mut b).unwrap();
    c.hashes_valid_after += usize::from(g.hash_mismatches() == 0 && n % 4 == 0);
    // the member's old bytes written back into the copy: the original file, byte for byte
    let old = read_range(&mut a, m.range.clone());
    let back = BTreeMap::from([(m.segment.clone(), old)]);
    let mut cmp = Same {
        other: BufReader::new(File::open(path).unwrap()),
        same: true,
        n: 0,
    };
    let len = std::fs::metadata(path).unwrap().len();
    match container::rebuild(Kind::Bg4, &mut b, &back, &mut cmp) {
        Ok(()) if cmp.same && cmp.n == len => c.rebuilt_back += 1,
        _ => fail(c, "write: the old bytes back do not give the original"),
    }
    match members::restore(dir.path(), &address) {
        Ok(true) if same_files(path, &copy) => c.restored += 1,
        Ok(_) => fail(c, "restore: not the original"),
        Err(e) => fail(c, format!("restore fails: {}", kind(&e))),
    }
}

#[test]
#[ignore = "needs CITRUSTOOL_BG4_DIR"]
fn real_bg4s_read_and_rebuild() {
    let Some(dirs) = std::env::var_os("CITRUSTOOL_BG4_DIR") else {
        return;
    };
    let mut files = Vec::new();
    for d in std::env::split_paths(&dirs) {
        walk(&d, &mut files);
    }
    let mut c = Counts::default();
    for path in &files {
        let mut magic = [0u8; 4];
        let Ok(mut f) = File::open(path) else {
            continue;
        };
        if f.read_exact(&mut magic).is_err() || &magic[..3] != b"BG4" {
            continue;
        }
        let len = f.metadata().unwrap().len();
        c.largest = c.largest.max(len);
        c.over_64_mib += usize::from(len > MAX_MEMBER);
        let dir = path.parent().unwrap();
        let name = path.file_name().unwrap().to_str().unwrap();
        let opened = members::list(dir, name);
        // the hook: what the head and the last bytes say
        f.seek(SeekFrom::Start(0)).unwrap();
        let mut head = Vec::new();
        (&mut f)
            .take(container::HEAD as u64)
            .read_to_end(&mut head)
            .unwrap();
        let tail_at = len.saturating_sub(blz::TAIL as u64);
        let tail = read_range(&mut f, tail_at..len);
        let detected = container::detect_file(&head, len, Some(name), None, &tail);
        if magic == *bg4::MAGIC && detected == Some(Kind::Bg4) {
            if wrap::by_footer(&tail, len).is_some() {
                c.ends_blz += 1;
                c.ends_blz_as_bg4 += 1;
                if len <= MAX_MEMBER {
                    let whole = std::fs::read(path).unwrap();
                    c.ends_blz_as_blz_file += usize::from(wrap::detect(&whole).is_some());
                }
            }
            let Some((list, nested_at)) = check_plain(path, len, &mut c) else {
                fail(&mut c, "plain BG4 does not read");
                continue;
            };
            let index = bg4::read(&mut f).unwrap().index_only;
            bump(
                &mut c.files,
                if index {
                    "index only (0x0004)"
                } else {
                    "plain"
                },
            );
            if opened.as_ref().map(|(k, l)| (*k, l.len())).ok() != Some((Kind::Bg4, list.len())) {
                fail(&mut c, "members::list differs from container::list");
            }
            if !index {
                check_nested_addresses(dir, name, &nested_at, &mut c);
                check_write(path, &list, &mut c);
            }
            continue;
        }
        match opened {
            Ok((Kind::Bg4, list)) => {
                bump(
                    &mut c.files,
                    if magic == *bg4::MAGIC {
                        "whole-file BLZ, BG4\\0 showing"
                    } else {
                        "whole-file BLZ, other magic"
                    },
                );
                let first = list.iter().find(|m| m.is_addressable());
                let read = first.map(|m| members::read(dir, &format!("{name}::{}", m.segment)));
                if !read.is_none_or(|r| r.is_ok()) {
                    fail(&mut c, "whole-file BLZ: member does not read");
                }
            }
            Ok((k, _)) => fail(&mut c, format!("opens as {}", k.name())),
            Err(_) => fail(&mut c, "does not open"),
        }
    }
    println!("{c:#?}");
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    assert_eq!(c.ends_blz_as_blz_file, 0);
}
