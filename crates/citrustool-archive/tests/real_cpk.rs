//! Real check of CPK and CRILAYLA against the Mario & Sonic files in the sample projects
//! (`$CITRUSTOOL_CIA_DIR/projects/`, read only; nothing is written anywhere).
//!
//! Every CPK is detected and listed from its tables alone (bytes read and time for the largest);
//! every member is read once: each CRILAYLA member (top and nested) is decoded in full by the
//! strict decoder, its sizes checked against its header and CGFX output checked past the stored
//! prefix (every dictionary pointer lands on `DICT`); every nested CPK is listed and rebuilt in
//! memory with its first, last and one CRILAYLA member written back as they are (stated), which
//! must give it byte for byte. Each top CPK is rebuilt the same way (plus one nested CPK member)
//! and streamed into a comparing writer, never to disk. Prints counts only; run with
//! `--release -- --ignored`.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use citrustool_archive::container::{self, Kind, Member, Stated};
use citrustool_archive::wrap::Wrap;
use citrustool_archive::{cpk, crilayla};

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

/// A reader that counts the bytes it gives.
struct Counted<R> {
    r: R,
    total: u64,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.r.read(buf)?;
        self.total += n as u64;
        Ok(n)
    }
}

impl<R: Seek> Seek for Counted<R> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.r.seek(to)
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

#[derive(Default, Debug)]
struct Tally {
    cpks: u64,
    top: u64,
    nested_cpks: u64,
    nested: u64,
    packed: u64,
    decoded: u64,
    header_sizes: u64,
    swif: u64,
    cgfx: u64,
    cgfx_past_prefix_good: u64,
    cgfx_bad: u64,
    other: u64,
    acb: u64,
    awb: u64,
    nested_identical: u64,
    top_identical: u64,
    stated_plain: u64,
    largest_len: u64,
    largest_read: u64,
    largest_us: u128,
    deeper: u64,
}

impl Tally {
    fn add(&mut self, o: Tally) {
        self.cpks += o.cpks;
        self.top += o.top;
        self.nested_cpks += o.nested_cpks;
        self.nested += o.nested;
        self.packed += o.packed;
        self.decoded += o.decoded;
        self.header_sizes += o.header_sizes;
        self.swif += o.swif;
        self.cgfx += o.cgfx;
        self.cgfx_past_prefix_good += o.cgfx_past_prefix_good;
        self.cgfx_bad += o.cgfx_bad;
        self.other += o.other;
        self.acb += o.acb;
        self.awb += o.awb;
        self.nested_identical += o.nested_identical;
        self.top_identical += o.top_identical;
        self.stated_plain += o.stated_plain;
        self.deeper += o.deeper;
        if o.largest_len > self.largest_len {
            self.largest_len = o.largest_len;
            self.largest_read = o.largest_read;
            self.largest_us = o.largest_us;
        }
    }
}

/// Whether the CGFX `out` has a dictionary pointer past the stored prefix, and whether every
/// one lands on `DICT`.
fn cgfx_dicts(out: &[u8]) -> (bool, bool) {
    let u16_at = |at: usize| {
        out.get(at..at + 2)
            .map(|s| u16::from_le_bytes([s[0], s[1]]))
    };
    let u32_at = |at: usize| {
        out.get(at..at + 4)
            .map(|s| u32::from_le_bytes(s.try_into().unwrap()) as usize)
    };
    let Some(hs) = u16_at(6).map(usize::from) else {
        return (false, false);
    };
    if out.get(hs..hs + 4) != Some(b"DATA") {
        return (false, false);
    }
    let (mut past, mut good) = (false, true);
    for d in 0..16 {
        let at = hs + 8 + d * 8;
        let (Some(count), Some(off)) = (u32_at(at), u32_at(at + 4)) else {
            return (past, false);
        };
        if count == 0 {
            continue;
        }
        let to = at + 4 + off;
        past |= to > crilayla::PREFIX;
        good &= out.get(to..to + 4) == Some(b"DICT");
    }
    (past, good)
}

/// Checks the packed member `b` of ExtractSize `extract` and tallies its output.
fn packed_member(b: &[u8], extract: u64, t: &mut Tally) {
    t.packed += 1;
    let header_ok = crilayla::is_crilayla(b, b.len() as u64)
        && crilayla::plain_len(b) == Some(extract)
        && b.len() as u64
            == 0x10 + u64::from(u32::from_le_bytes(b[12..16].try_into().unwrap())) + 0x100;
    t.header_sizes += u64::from(header_ok);
    let Ok(out) = crilayla::decompress(b) else {
        return;
    };
    if out.len() as u64 != extract {
        return;
    }
    t.decoded += 1;
    match &out[..4] {
        b"SWIF" => t.swif += 1,
        b"CGFX" => {
            t.cgfx += 1;
            let (past, good) = cgfx_dicts(&out);
            if !good {
                t.cgfx_bad += 1;
            } else if past {
                t.cgfx_past_prefix_good += 1;
            }
        }
        _ => t.other += 1,
    }
}

/// The members of `m` (as listed) to write back as they are: the first, the last and the first
/// CRILAYLA one, with their stated storage.
fn picks(m: &[Member]) -> Vec<usize> {
    let mut p = vec![0, m.len() - 1];
    if let Some(i) = m
        .iter()
        .position(|m| m.stated == Stated::Packed(Wrap::Crilayla))
    {
        p.push(i);
    }
    p.sort_unstable();
    p.dedup();
    p
}

fn stated_of(m: &[Member], picks: &[usize]) -> BTreeMap<String, Stated> {
    picks
        .iter()
        .map(|&i| (m[i].segment.clone(), m[i].stated))
        .collect()
}

/// One nested CPK `blob`: list, decode, rebuild in memory.
fn nested(blob: &[u8], t: &mut Tally) {
    let len = blob.len() as u64;
    let Ok(m) = container::list(Kind::Cpk, &mut Cursor::new(blob), len) else {
        return;
    };
    t.nested_cpks += 1;
    t.nested += m.len() as u64;
    let c = cpk::read(&mut Cursor::new(blob)).unwrap();
    for (mem, e) in m.iter().zip(&c.entries) {
        let s = &blob[mem.range.start as usize..mem.range.end as usize];
        if mem.stated == Stated::Packed(Wrap::Crilayla) {
            packed_member(s, e.extract_size, t);
        } else {
            t.stated_plain += 1;
            if s.starts_with(cpk::MAGIC) && container::detect(s, s.len() as u64) == Some(Kind::Cpk)
            {
                t.deeper += 1;
            }
        }
    }
    if m.is_empty() {
        return;
    }
    let p = picks(&m);
    let replace: BTreeMap<String, Vec<u8>> = p
        .iter()
        .map(|&i| {
            let r = &m[i].range;
            (
                m[i].segment.clone(),
                blob[r.start as usize..r.end as usize].to_vec(),
            )
        })
        .collect();
    let mut out = Vec::with_capacity(blob.len());
    if cpk::rewrite(
        &mut Cursor::new(blob),
        &replace,
        &stated_of(&m, &p),
        &mut out,
        u64::MAX,
    )
    .is_ok()
        && out == blob
    {
        t.nested_identical += 1;
    }
}

fn one_file(path: &Path) -> Tally {
    let mut t = Tally::default();
    let len = fs::metadata(path).unwrap().len();
    let mut src = Counted {
        r: BufReader::new(File::open(path).unwrap()),
        total: 0,
    };
    let start = Instant::now();
    let m = container::list(Kind::Cpk, &mut src, len).expect("a CPK lists");
    t.largest_us = start.elapsed().as_micros();
    t.largest_read = src.total;
    t.largest_len = len;
    let mut head = vec![0u8; 0x10000.min(len as usize)];
    let mut f = BufReader::new(File::open(path).unwrap());
    f.read_exact(&mut head).unwrap();
    if container::detect(&head, len) == Some(Kind::Cpk) {
        t.cpks += 1;
    }
    let c = cpk::read(&mut f).unwrap();
    t.top += m.len() as u64;
    let mut first_nested = None;
    for (i, (mem, e)) in m.iter().zip(&c.entries).enumerate() {
        f.seek(SeekFrom::Start(mem.range.start)).unwrap();
        let mut s = vec![0u8; mem.len() as usize];
        f.read_exact(&mut s).unwrap();
        if mem.stated == Stated::Packed(Wrap::Crilayla) {
            packed_member(&s, e.extract_size, &mut t);
            continue;
        }
        t.stated_plain += 1;
        if s.starts_with(b"AFS2") {
            t.awb += 1;
        } else if cpk::is_cri_audio(&s) {
            t.acb += 1;
        } else if s.starts_with(cpk::MAGIC) {
            first_nested.get_or_insert(i);
            nested(&s, &mut t);
        }
    }
    // the top rebuilt through its layout, streamed into a comparing writer
    let mut p = picks(&m);
    p.extend(first_nested);
    p.sort_unstable();
    p.dedup();
    let replace: BTreeMap<String, Vec<u8>> = p
        .iter()
        .map(|&i| {
            f.seek(SeekFrom::Start(m[i].range.start)).unwrap();
            let mut s = vec![0u8; m[i].len() as usize];
            f.read_exact(&mut s).unwrap();
            (m[i].segment.clone(), s)
        })
        .collect();
    let mut same = Same {
        src: BufReader::new(File::open(path).unwrap()),
        at: 0,
        differs: false,
    };
    let mut src = BufReader::new(File::open(path).unwrap());
    if cpk::rewrite(&mut src, &replace, &stated_of(&m, &p), &mut same, u64::MAX).is_ok()
        && !same.differs
        && same.at == len
    {
        t.top_identical += 1;
    }
    t
}

#[test]
#[ignore = "needs CITRUSTOOL_CIA_DIR with the sample projects"]
fn real_cpk() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        panic!("CITRUSTOOL_CIA_DIR is not set");
    };
    let mut files = Vec::new();
    walk(&Path::new(&dir).join("projects"), &mut files);
    let cpks: Vec<PathBuf> = files
        .into_iter()
        .filter(|p| {
            let mut m = [0u8; 4];
            File::open(p).and_then(|mut f| f.read_exact(&mut m)).is_ok() && &m == cpk::MAGIC
        })
        .collect();
    let mut all = Tally::default();
    let done: Vec<Tally> = std::thread::scope(|s| {
        let jobs: Vec<_> = cpks.iter().map(|p| s.spawn(|| one_file(p))).collect();
        jobs.into_iter().map(|j| j.join().unwrap()).collect()
    });
    for t in done {
        all.add(t);
    }
    println!("CPK files with the magic: {}", cpks.len());
    println!("{all:#?}");
    assert_eq!(cpks.len(), 10);
    assert_eq!(all.cpks, 10);
    assert_eq!(all.top, 26_658);
    assert_eq!(all.nested_cpks, 9_718);
    assert_eq!(all.nested, 112_716);
    assert_eq!(all.packed, 111_722);
    assert_eq!(
        all.header_sizes, 111_722,
        "header sizes give FileSize and ExtractSize"
    );
    assert_eq!(all.decoded, 111_722, "strict decode to exactly ExtractSize");
    assert_eq!(all.cgfx_bad, 0);
    assert_eq!(all.deeper, 0, "no CPK deeper than one level");
    assert_eq!(all.nested_identical, 9_718);
    assert_eq!(all.top_identical, 10);
}
