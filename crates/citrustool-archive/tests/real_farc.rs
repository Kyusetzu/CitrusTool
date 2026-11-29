//! Real check of the FARC container against the PMD files in the sample projects
//! (`$CITRUSTOOL_CIA_DIR/projects/`, read only).
//!
//! Every FARC is detected, lists through `container::list` (tables only) and `members::list`, an
//! unchanged rebuild streams back byte-identical, and one member per file written back as it is
//! gives the file again. In files up to 64 MiB one member is grown: the others keep their bytes,
//! the layout stays aligned, and 0x28, 0x2C and 0x30 follow the formulas. Member kinds are tallied
//! by magic, hashes counted. Prints counts only; run with `--release -- --ignored`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use citrustool_archive::container::{self, Kind, Member};
use citrustool_archive::{farc, members};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == ".citrus") {
            continue;
        }
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            walk(&p, out);
        } else if t.is_file() {
            out.push(p);
        }
    }
}

/// A writer that compares what it is given with a file, in order.
struct Same {
    src: BufReader<File>,
    at: u64,
    differs: bool,
}

impl Write for Same {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut want = vec![0u8; buf.len()];
        let mut got = 0;
        while got < want.len() {
            match self.src.read(&mut want[got..])? {
                0 => break,
                n => got += n,
            }
        }
        if got != buf.len() || want != buf {
            self.differs = true;
        }
        self.at += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Whether rewriting `path` with `replace` gives the file itself again.
fn rewrites_same(path: &Path, len: u64, replace: &BTreeMap<String, Vec<u8>>) -> bool {
    let mut src = BufReader::new(File::open(path).unwrap());
    let mut same = Same {
        src: BufReader::new(File::open(path).unwrap()),
        at: 0,
        differs: false,
    };
    farc::rewrite(&mut src, replace, &mut same, u64::MAX).is_ok() && !same.differs && same.at == len
}

/// The survey's name for what a member starting as `m` holds.
fn kind_of(m: &[u8]) -> &'static str {
    match m {
        b"BCH\0" => "BCH",
        b"SIR0" => "SIR0",
        b"CGFX" => "CGFX",
        b"BGRS" => "BGRS",
        b"IBMB" | b"BMBI" => "IBMB",
        b"CHUN" => "CHUN",
        b"BR3M" => "BR3M",
        _ => "headerless or other",
    }
}

#[derive(Default, Debug)]
struct Counts {
    farc: usize,
    detected: usize,
    by_version: BTreeMap<String, usize>,
    listed: usize,
    listed_by_members: usize,
    members: usize,
    largest_member: u64,
    largest_file: u64,
    largest_fat: u64,
    table_read_most: u64,
    hashed_entries: usize,
    distinct_hashes: usize,
    named_entries: usize,
    numbered_named: usize,
    unchanged_identical: usize,
    written_back_identical: usize,
    grown_checked: usize,
    grown_ok: usize,
    kinds: BTreeMap<&'static str, usize>,
    errors: BTreeMap<&'static str, usize>,
}

fn fail(c: &mut Counts, why: &'static str) {
    *c.errors.entry(why).or_default() += 1;
}

/// A reader that counts the bytes read from it.
struct Counted<R> {
    inner: R,
    read: u64,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read += n as u64;
        Ok(n)
    }
}

impl<R: Seek> Seek for Counted<R> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn check(dir: &Path, name: &str, path: &Path, c: &mut Counts, hashes: &mut BTreeSet<u32>) {
    c.farc += 1;
    let len = fs::metadata(path).unwrap().len();
    c.largest_file = c.largest_file.max(len);
    let Ok(f) = farc::read(&mut BufReader::new(File::open(path).unwrap())) else {
        return fail(c, "read fails");
    };
    let n = farc::head_len(&{
        let mut h = vec![0u8; farc::HEADER];
        File::open(path).unwrap().read_exact(&mut h).unwrap();
        h
    })
    .unwrap();
    let mut head = vec![0u8; n];
    File::open(path).unwrap().read_exact(&mut head).unwrap();
    if container::detect(&head, len) == Some(Kind::Farc) {
        c.detected += 1;
    } else {
        fail(c, "not detected");
    }
    let v = match f.table {
        farc::Table::Inline => "v1".to_string(),
        farc::Table::Named => format!("v{} type 0", f.version),
        farc::Table::Hashed => "v5 type 1".to_string(),
    };
    *c.by_version.entry(v).or_default() += 1;
    if let Some((_, fl)) = f.fat {
        c.largest_fat = c.largest_fat.max(u64::from(fl));
    }
    let mut r = Counted {
        inner: BufReader::new(File::open(path).unwrap()),
        read: 0,
    };
    let list: Vec<Member> = match container::list(Kind::Farc, &mut r, len) {
        Ok(l) => l,
        Err(_) => return fail(c, "container::list fails"),
    };
    c.listed += 1;
    c.table_read_most = c.table_read_most.max(r.read);
    if r.read > (n + farc::HEADER) as u64 {
        fail(c, "listing read past the table");
    }
    match members::list(dir, name) {
        Ok((Kind::Farc, m)) if m.len() == list.len() => c.listed_by_members += 1,
        _ => fail(c, "members::list differs"),
    }
    c.members += list.len();
    let mut file = File::open(path).unwrap();
    for m in &list {
        c.largest_member = c.largest_member.max(m.len());
        let mut magic = [0u8; 4];
        let k = if m.len() >= 4 {
            file.seek(SeekFrom::Start(m.range.start)).unwrap();
            file.read_exact(&mut magic).unwrap();
            kind_of(&magic)
        } else {
            "headerless or other"
        };
        *c.kinds.entry(k).or_default() += 1;
        match m.hash {
            Some(h) => {
                c.hashed_entries += 1;
                hashes.insert(h);
                if m.name.is_some() || container::find(Kind::Farc, &list, &m.segment) != Some(m) {
                    fail(c, "a hashed member is not numbered");
                }
            }
            None => {
                c.named_entries += 1;
                if Some(&m.segment) != m.name.as_ref() {
                    c.numbered_named += 1;
                }
            }
        }
    }
    if rewrites_same(path, len, &BTreeMap::new()) {
        c.unchanged_identical += 1;
    } else {
        fail(c, "unchanged rebuild differs");
    }
    if list.is_empty() {
        return;
    }
    let mid = &list[list.len() / 2];
    file.seek(SeekFrom::Start(mid.range.start)).unwrap();
    let mut own = vec![0u8; mid.len() as usize];
    file.read_exact(&mut own).unwrap();
    let back = BTreeMap::from([(mid.segment.clone(), own.clone())]);
    if rewrites_same(path, len, &back) {
        c.written_back_identical += 1;
    } else {
        fail(c, "a member written back as it is differs");
    }
    if len > 64 << 20 {
        return;
    }
    c.grown_checked += 1;
    let b = fs::read(path).unwrap();
    let mut grown = own.clone();
    grown.extend([0x5A; 37]);
    let replace = BTreeMap::from([(mid.segment.clone(), grown.clone())]);
    let mut out = Vec::new();
    if container::rebuild(Kind::Farc, &mut Cursor::new(&b), &replace, &mut out).is_err() {
        return fail(c, "grown rebuild fails");
    }
    let Ok(after) = container::list(Kind::Farc, &mut Cursor::new(&out), out.len() as u64) else {
        return fail(c, "grown FARC does not list");
    };
    let g = farc::read_head(&out, out.len() as u64).unwrap();
    let ds = u64::from(g.data_start);
    let mut ok = after.len() == list.len() && g.data_start == f.data_start;
    for (o, n) in list.iter().zip(&after) {
        let got = &out[n.range.start as usize..n.range.end as usize];
        let want: &[u8] = if o.segment == mid.segment {
            &grown
        } else {
            &b[o.range.start as usize..o.range.end as usize]
        };
        ok &= got == want && o.segment == n.segment && (n.range.start - ds) % g.align() == 0;
    }
    ok &= out[..0x24] == b[..0x24];
    if let Some((fo, fl)) = g.fat {
        let end = u64::from(fo) + u64::from(fl);
        ok &= u64::from(u32_at(&out, 0x2C)) == end.next_multiple_of(farc::FAT_ALIGN);
        ok &= u64::from(u32_at(&out, 0x30)) == out.len() as u64 - end;
        ok &= out[fo as usize..end as usize].len() == b[fo as usize..end as usize].len();
    } else {
        ok &= out[0x24..0x30] == b[0x24..0x30];
    }
    if ok {
        c.grown_ok += 1;
    } else {
        fail(c, "grown FARC keeps less than it should");
    }
}

#[test]
#[ignore = "needs CITRUSTOOL_CIA_DIR with the sample projects"]
fn real_farc() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        panic!("CITRUSTOOL_CIA_DIR is not set");
    };
    let projects = Path::new(&dir).join("projects");
    let mut files = Vec::new();
    walk(&projects, &mut files);
    let mut c = Counts::default();
    let mut hashes = BTreeSet::new();
    let started = std::time::Instant::now();
    for p in &files {
        let mut magic = [0u8; 4];
        let is_farc = File::open(p)
            .and_then(|mut f| f.read_exact(&mut magic))
            .is_ok()
            && &magic == farc::MAGIC;
        if !is_farc {
            continue;
        }
        let parent = p.parent().unwrap();
        let name = p.file_name().unwrap().to_str().unwrap();
        check(parent, name, p, &mut c, &mut hashes);
    }
    c.distinct_hashes = hashes.len();
    println!("{c:#?}");
    println!("seconds: {}", started.elapsed().as_secs());
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    assert_eq!(c.farc, 151);
    assert_eq!(c.detected, c.farc);
}
