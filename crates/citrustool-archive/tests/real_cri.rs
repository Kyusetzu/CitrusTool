//! Survey of the CRI audio inside the sample CPKs (`$CITRUSTOOL_CIA_DIR/projects/`, read only;
//! run in the bwrap overlay, release, `--ignored --nocapture`).
//!
//! Every member of every CPK (top and nested, CRILAYLA ones decoded) is judged: ACB cue sheets
//! (`@UTF`), AWB wave banks (`AFS2`, with their entries), and each wave's codec (HCA: version,
//! channels, rate, encryption type; ADX; other). Counts only.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use citrustool_archive::container::{self, Kind, Stated};
use citrustool_archive::wrap::Wrap;
use citrustool_archive::{cpk, crilayla};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == ".citrus") {
            continue;
        }
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[derive(Default)]
struct Tally(BTreeMap<String, u64>);

impl Tally {
    fn add(&mut self, k: impl Into<String>, n: u64) {
        *self.0.entry(k.into()).or_default() += n;
    }
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn le(b: &[u8], at: usize, n: usize) -> Option<u64> {
    let s = b.get(at..at + n)?;
    Some(s.iter().rev().fold(0, |v, &x| (v << 8) | u64::from(x)))
}

/// One wave: its codec and, for HCA, its header facts.
fn wave(w: &[u8], t: &mut Tally) {
    let magic = |b: &[u8]| -> Option<[u8; 4]> {
        let m = b.get(..4)?;
        Some([m[0] & 0x7F, m[1] & 0x7F, m[2] & 0x7F, m[3] & 0x7F])
    };
    if magic(w) == Some(*b"HCA\0") {
        t.add("waves HCA", 1);
        t.add(format!("HCA header masked: {}", w[0] & 0x80 != 0), 1);
        let version = be16(w, 4).unwrap_or(0);
        t.add(format!("HCA version {version:04X}"), 1);
        let size = usize::from(be16(w, 6).unwrap_or(0));
        let mut at = 8;
        while at + 4 <= size.min(w.len()) {
            match magic(&w[at..]) {
                Some(m) if &m == b"fmt\0" => {
                    let ch = w.get(at + 4).copied().unwrap_or(0);
                    let rate = le(&[w[at + 7], w[at + 6], w[at + 5]], 0, 3).unwrap_or(0);
                    t.add(format!("HCA channels {ch}"), 1);
                    t.add(format!("HCA rate {rate}"), 1);
                    at += 16;
                }
                Some(m) if &m == b"comp" => at += 16,
                Some(m) if &m == b"dec\0" => at += 12,
                Some(m) if &m == b"vbr\0" => at += 8,
                Some(m) if &m == b"ath\0" => at += 6,
                Some(m) if &m == b"loop" => {
                    t.add("HCA with loop", 1);
                    at += 16;
                }
                Some(m) if &m == b"ciph" => {
                    t.add(
                        format!("HCA encryption type {}", be16(w, at + 4).unwrap_or(0)),
                        1,
                    );
                    at += 6;
                }
                Some(m) if &m == b"rva\0" => at += 8,
                Some(m) if &m == b"comm" => break,
                Some(m) if &m == b"pad\0" => break,
                _ => break,
            }
        }
    } else if adx_copyright(w).is_some() {
        t.add("waves ADX", 1);
        t.add(format!("ADX encoding {}", w[4]), 1);
        t.add(
            format!(
                "ADX version {} flags {}",
                w.get(0x12).copied().unwrap_or(0),
                w.get(0x13).copied().unwrap_or(0)
            ),
            1,
        );
    } else {
        t.add("waves other", 1);
        let m: String = w.iter().take(4).map(|b| format!("{b:02X}")).collect();
        t.add(format!("waves other starting {m}"), 1);
    }
}

/// Where an ADX wave's `(c)CRI` signature sits: right before its data offset (header u16 at 2).
fn adx_copyright(w: &[u8]) -> Option<usize> {
    if w.get(..2)? != [0x80, 0] {
        return None;
    }
    let at = usize::from(be16(w, 2)?).checked_sub(2)?;
    (w.get(at..at + 6)? == b"(c)CRI").then_some(at)
}

/// An ACB cue sheet, by its own fields: a memory AWB (`AwbFile`), a stream AWB's header
/// (`StreamAwbAfs2Header`, entries in an AWB file beside it) and its waveforms' codecs.
fn acb(b: &[u8], t: &mut Tally) {
    use citrustool_archive::utf;
    t.add("ACB", 1);
    let Ok(table) = utf::read(b) else {
        t.add("ACB unreadable", 1);
        return;
    };
    let data = |name: &str| table.data(b, 0, name).filter(|r| !r.is_empty());
    if let Some(r) = data("AwbFile") {
        t.add("ACB with a memory AWB", 1);
        awb(&b[r], t);
    }
    if data("StreamAwbAfs2Header").is_some() {
        t.add("ACB with a stream AWB header", 1);
    }
    if let Some(r) = data("WaveformTable") {
        let w = &b[r];
        if let Ok(waves) = utf::read(w) {
            for row in 0..waves.rows as usize {
                let code = waves.uint(w, row, "EncodeType").unwrap_or(999);
                let streamed = waves.uint(w, row, "Streaming").unwrap_or(9);
                t.add(
                    format!("ACB waveform encode type {code} streaming {streamed}"),
                    1,
                );
            }
        }
    }
}

/// An AWB: its entries, each a wave.
fn awb(b: &[u8], t: &mut Tally) {
    if !b.starts_with(b"AFS2") {
        t.add("AWB fields that hold no AFS2", 1);
        return;
    }
    t.add("AWB", 1);
    let (Some(osize), Some(isize), Some(count), Some(align)) = (
        b.get(5).copied(),
        b.get(6).copied(),
        le(b, 8, 4),
        le(b, 12, 2),
    ) else {
        t.add("AWB unreadable", 1);
        return;
    };
    t.add(format!("AWB offset size {osize}, id size {isize}"), 1);
    let (osize, isize, count) = (usize::from(osize), usize::from(isize), count as usize);
    let table = 16 + count * isize;
    let offsets: Vec<u64> = (0..=count)
        .filter_map(|k| le(b, table + k * osize, osize))
        .collect();
    if offsets.len() != count + 1 {
        t.add("AWB table short", 1);
        return;
    }
    t.add("AWB entries", count as u64);
    let align = align.max(1);
    for k in 0..count {
        let start = offsets[k].next_multiple_of(align) as usize;
        let end = offsets[k + 1] as usize;
        match b.get(start..end) {
            Some(w) => wave(w, t),
            None => t.add("AWB entry outside", 1),
        }
    }
}

fn member(s: &[u8], t: &mut Tally, depth: u32) {
    if s.starts_with(b"AFS2") {
        awb(s, t);
    } else if cpk::is_cri_audio(s) {
        // an ACB may carry its AWB inside (memory waves): find AFS2 in it
        acb(s, t);
    } else if s.starts_with(cpk::MAGIC) && depth < 4 {
        cpk_blob(s, t, depth + 1);
    }
}

fn cpk_blob(blob: &[u8], t: &mut Tally, depth: u32) {
    let len = blob.len() as u64;
    let Ok(m) = container::list(Kind::Cpk, &mut Cursor::new(blob), len) else {
        return;
    };
    t.add("nested CPKs", 1);
    for mem in &m {
        let s = &blob[mem.range.start as usize..mem.range.end as usize];
        if mem.stated == Stated::Packed(Wrap::Crilayla) {
            if let Ok(p) = crilayla::decompress(s) {
                member(&p, t, depth);
            }
        } else {
            member(s, t, depth);
        }
    }
}

#[test]
#[ignore]
fn cri_audio_survey() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR not set; skipped");
        return;
    };
    let mut files = Vec::new();
    walk(&PathBuf::from(dir).join("projects"), &mut files);
    let mut t = Tally::default();
    for path in files {
        let mut magic = [0u8; 4];
        if !File::open(&path)
            .and_then(|mut f| f.read_exact(&mut magic))
            .is_ok_and(|_| &magic == cpk::MAGIC)
        {
            continue;
        }
        let len = fs::metadata(&path).unwrap().len();
        let mut f = BufReader::new(File::open(&path).unwrap());
        let Ok(m) = container::list(Kind::Cpk, &mut f, len) else {
            t.add("CPKs that do not list", 1);
            continue;
        };
        t.add("CPKs", 1);
        t.add("CPK members", m.len() as u64);
        for mem in &m {
            f.seek(SeekFrom::Start(mem.range.start)).unwrap();
            let mut s = vec![0u8; mem.len() as usize];
            f.read_exact(&mut s).unwrap();
            if mem.stated == Stated::Packed(Wrap::Crilayla) {
                t.add("CRILAYLA members", 1);
                if let Ok(p) = crilayla::decompress(&s) {
                    member(&p, &mut t, 0);
                }
            } else {
                member(&s, &mut t, 0);
            }
        }
    }
    for (k, v) in &t.0 {
        println!("{k}: {v}");
    }
}

/// Every member of a CPK (CRILAYLA ones decoded), and the nested CPKs' members as levels of their own.
fn levels(blob_members: Vec<Vec<u8>>, out: &mut Vec<Vec<Vec<u8>>>, depth: u32) {
    let mut here = Vec::new();
    for s in blob_members {
        if s.starts_with(cpk::MAGIC) && depth < 4 {
            let len = s.len() as u64;
            if let Ok(m) = container::list(Kind::Cpk, &mut Cursor::new(&s), len) {
                let inner = m
                    .iter()
                    .map(|mem| {
                        let b = &s[mem.range.start as usize..mem.range.end as usize];
                        if mem.stated == Stated::Packed(Wrap::Crilayla) {
                            crilayla::decompress(b).unwrap_or_default()
                        } else {
                            b.to_vec()
                        }
                    })
                    .collect();
                levels(inner, out, depth + 1);
            }
        } else {
            here.push(s);
        }
    }
    out.push(here);
}

fn pairing(level: &[Vec<u8>], t: &mut Tally) {
    use citrustool_archive::utf;
    use md5::Digest;
    let awbs: Vec<&Vec<u8>> = level.iter().filter(|s| s.starts_with(b"AFS2")).collect();
    let md5s: Vec<Vec<u8>> = awbs.iter().map(|a| md5::Md5::digest(a).to_vec()).collect();
    let sha1s: Vec<Vec<u8>> = awbs
        .iter()
        .map(|a| sha1::Sha1::digest(a).to_vec())
        .collect();
    for s in level
        .iter()
        .filter(|s| !s.starts_with(b"AFS2") && cpk::is_cri_audio(s))
    {
        let Ok(table) = utf::read(s) else { continue };
        let data = |name: &str| table.data(s, 0, name).filter(|r| !r.is_empty());
        if let Some(r) = data("AwbFile") {
            let f = &s[r];
            if !f.starts_with(b"AFS2") {
                let m: String = f.iter().take(4).map(|b| format!("{b:02X}")).collect();
                t.add(
                    format!(
                        "pair: AwbFile not AFS2, starting {m}, len>0 {}",
                        !f.is_empty()
                    ),
                    1,
                );
            }
        }
        let Some(hr) = data("StreamAwbAfs2Header") else {
            continue;
        };
        t.add("pair: ACBs with a stream header", 1);
        let head = &s[hr.clone()];
        // the header copy: a utf table holding the AFS2 bytes, or the bytes themselves
        let copy: Vec<u8> = if head.starts_with(b"AFS2") {
            head.to_vec()
        } else if let Ok(h) = utf::read(head) {
            t.add(
                format!(
                    "pair: header copy is a table with columns {}",
                    h.columns
                        .iter()
                        .map(|c| c.name.as_str())
                        .collect::<Vec<_>>()
                        .join(",")
                ),
                1,
            );
            h.data(head, 0, "Header")
                .map(|r| head[r].to_vec())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let prefix_of = awbs
            .iter()
            .filter(|a| !copy.is_empty() && a.starts_with(&copy))
            .count();
        t.add(
            format!(
                "pair: AWBs whose start is the header copy: {}",
                prefix_of.min(2)
            ),
            1,
        );
        if let Some(r) = data("StreamAwbHash") {
            let h = &s[r];
            if let Ok(ht) = utf::read(h) {
                t.add(
                    format!(
                        "pair: hash table columns {} rows {}",
                        ht.columns
                            .iter()
                            .map(|c| c.name.as_str())
                            .collect::<Vec<_>>()
                            .join(","),
                        ht.rows
                    ),
                    1,
                );
                for row in 0..ht.rows as usize {
                    if let Some(hb) = ht.data(h, row, "Hash").map(|r| h[r].to_vec()) {
                        t.add(format!("pair: hash length {}", hb.len()), 1);
                        t.add(
                            format!(
                                "pair: hash is the MD5 of an AWB here: {}",
                                md5s.contains(&hb)
                            ),
                            1,
                        );
                        t.add(
                            format!(
                                "pair: hash is the SHA-1 of an AWB here: {}",
                                sha1s.contains(&hb)
                            ),
                            1,
                        );
                    }
                }
            }
        }
    }
    // ADX loop and HCA parameters, over the waves of this level's AWBs and memory AWBs
    let mut waves: Vec<Vec<u8>> = Vec::new();
    let mut take = |b: &[u8]| {
        let (Some(osize), Some(count), Some(align)) =
            (b.get(5).copied(), le(b, 8, 4), le(b, 12, 2))
        else {
            return;
        };
        let (osize, isize, count) = (usize::from(osize), usize::from(b[6]), count as usize);
        let table = 16 + count * isize;
        let offs: Vec<u64> = (0..=count)
            .filter_map(|k| le(b, table + k * osize, osize))
            .collect();
        for k in 0..count.min(offs.len().saturating_sub(1)) {
            let st = offs[k].next_multiple_of(align.max(1)) as usize;
            if let Some(w) = b.get(st..offs[k + 1] as usize) {
                waves.push(w.to_vec());
            }
        }
    };
    for a in &awbs {
        take(a);
    }
    for w in &waves {
        if adx_copyright(w).is_some() {
            let data_at = usize::from(be16(w, 2).unwrap_or(0)) + 4;
            t.add(format!("ADX data offset {data_at}"), 1);
            let flag = w
                .get(0x24..0x28)
                .map(|x| u32::from_be_bytes(x.try_into().unwrap()));
            t.add(format!("ADX v4 loop flag at 0x24: {flag:?}"), 1);
            t.add(
                format!("ADX block size {} bits {} ch {}", w[5], w[6], w[7]),
                1,
            );
        } else if w.starts_with(b"HCA\0") {
            let size = usize::from(be16(w, 6).unwrap_or(0));
            let mut at = 8;
            while at + 4 <= size.min(w.len()) {
                let m = &w[at..at + 4];
                match m {
                    b"fmt\0" => at += 16,
                    b"comp" => {
                        let fsize = be16(w, at + 4).unwrap_or(0);
                        let r: Vec<String> =
                            w[at + 6..at + 16].iter().map(|b| b.to_string()).collect();
                        t.add(format!("HCA comp frame {fsize} r {}", r.join(" ")), 1);
                        at += 16;
                    }
                    b"dec\0" => {
                        t.add("HCA dec chunk", 1);
                        at += 12;
                    }
                    b"vbr\0" => {
                        t.add("HCA vbr chunk", 1);
                        at += 8
                    }
                    b"ath\0" => {
                        t.add(format!("HCA ath type {}", be16(w, at + 4).unwrap_or(9)), 1);
                        at += 6
                    }
                    b"loop" => at += 16,
                    b"ciph" => at += 6,
                    b"rva\0" => {
                        t.add("HCA rva chunk", 1);
                        at += 8
                    }
                    b"comm" => {
                        t.add("HCA comm chunk", 1);
                        break;
                    }
                    b"pad\0" => {
                        t.add("HCA pad chunk", 1);
                        break;
                    }
                    _ => {
                        t.add("HCA unknown chunk", 1);
                        break;
                    }
                }
            }
        }
    }
}

#[test]
#[ignore]
fn cri_pairing_survey() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        return;
    };
    let mut files = Vec::new();
    walk(&PathBuf::from(dir).join("projects"), &mut files);
    let mut t = Tally::default();
    for path in files {
        let mut magic = [0u8; 4];
        if !File::open(&path)
            .and_then(|mut f| f.read_exact(&mut magic))
            .is_ok_and(|_| &magic == cpk::MAGIC)
        {
            continue;
        }
        let blob = fs::read(&path).unwrap();
        let mut out = Vec::new();
        levels(vec![blob], &mut out, 0);
        for level in &out {
            pairing(level, &mut t);
        }
    }
    for (k, v) in &t.0 {
        println!("{k}: {v}");
    }
}

/// Every CRILAYLA member of `blob` (a CPK) and of the CPKs inside it, through the encoder.
fn packed_round_trip(blob: &[u8], t: &mut Tally, depth: u32) {
    let len = blob.len() as u64;
    let Ok(m) = container::list(Kind::Cpk, &mut Cursor::new(blob), len) else {
        return;
    };
    for mem in &m {
        let s = &blob[mem.range.start as usize..mem.range.end as usize];
        let plain = if mem.stated == Stated::Packed(Wrap::Crilayla) {
            let Ok(plain) = crilayla::decompress(s) else {
                t.add("packed members that do not decode", 1);
                continue;
            };
            let again = crilayla::compress(&plain);
            t.add("packed members", 1);
            t.add("bytes stored by CRI", s.len() as u64);
            t.add("bytes stored by ours", again.len() as u64);
            if crilayla::is_crilayla(&again, again.len() as u64) {
                if crilayla::decompress(&again).ok().as_ref() == Some(&plain) {
                    t.add("round trips", 1);
                } else {
                    t.add("ROUND TRIP FAILS", 1);
                }
            } else {
                t.add("kept plain by ours (no gain)", 1);
            }
            plain
        } else {
            s.to_vec()
        };
        if plain.starts_with(cpk::MAGIC) && depth < 4 {
            packed_round_trip(&plain, t, depth + 1);
        }
    }
}

#[test]
#[ignore]
fn crilayla_encoder_round_trips() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        return;
    };
    let mut files = Vec::new();
    walk(&PathBuf::from(dir).join("projects"), &mut files);
    let mut t = Tally::default();
    for path in files {
        let mut magic = [0u8; 4];
        if !File::open(&path)
            .and_then(|mut f| f.read_exact(&mut magic))
            .is_ok_and(|_| &magic == cpk::MAGIC)
        {
            continue;
        }
        packed_round_trip(&fs::read(&path).unwrap(), &mut t, 0);
    }
    for (k, v) in &t.0 {
        println!("{k}: {v}");
    }
}
