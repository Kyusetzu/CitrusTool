//! Synthetic audio files for tests: streams and tones built in code, never game audio.

use std::collections::BTreeMap;

use crate::cstm;

/// `len` samples of a sine at `freq` Hz for `rate`, peak `amp`.
pub fn tone(len: usize, rate: u32, freq: f64, amp: f64) -> Vec<i16> {
    (0..len)
        .map(|i| {
            (amp * (2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(rate)).sin()) as i16
        })
        .collect()
}

fn reference(kind: u16, offset: u32) -> [u8; 8] {
    let mut r = [0u8; 8];
    r[..2].copy_from_slice(&kind.to_le_bytes());
    r[4..].copy_from_slice(&offset.to_le_bytes());
    r
}

/// An empty stream's shell: `channels` DSP-ADPCM channels at `rate`, with a track table when
/// `tracks` is given (each track's channel indices), as the 0x0201 streams have; without one,
/// as the 0x0202 streams.
fn shell(channels: usize, rate: u32, tracks: Option<&[&[u8]]>) -> Vec<u8> {
    let version: u32 = if tracks.is_some() {
        0x0201_0000
    } else {
        0x0202_0000
    };
    // INFO payload, offsets from its start (INFO + 8)
    let mut p = vec![0u8; 0x18];
    let stream_info = p.len();
    let mut si = vec![2u8, 0, channels as u8, 0];
    for v in [rate, 0, 14, 1, 0x2000, 14_336, 8, 14, 0x20, 4, 14_336] {
        si.extend_from_slice(&v.to_le_bytes());
    }
    si.extend_from_slice(&reference(0x1F00, 0x18));
    si.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF]);
    p.extend(si);
    let mut track_table = None;
    if let Some(tracks) = tracks {
        let table = p.len();
        track_table = Some(table);
        p.extend_from_slice(&(tracks.len() as u32).to_le_bytes());
        let entries = p.len();
        p.resize(entries + 8 * tracks.len(), 0);
        for (i, t) in tracks.iter().enumerate() {
            let at = p.len();
            p[entries + 8 * i..entries + 8 * i + 8]
                .copy_from_slice(&reference(0x4101, (at - table) as u32));
            p.extend_from_slice(&[100, 64, 0, 0]);
            p.extend_from_slice(&reference(0x0100, 12));
            p.extend_from_slice(&(t.len() as u32).to_le_bytes());
            p.extend_from_slice(t);
            p.resize(p.len().div_ceil(4) * 4, 0);
        }
    }
    let table = p.len();
    p.extend_from_slice(&(channels as u32).to_le_bytes());
    let entries = p.len();
    p.resize(entries + 8 * channels, 0);
    for c in 0..channels {
        let at = p.len();
        p[entries + 8 * c..entries + 8 * c + 8]
            .copy_from_slice(&reference(0x4102, (at - table) as u32));
        p.extend_from_slice(&reference(0x0300, 8));
        p.resize(p.len() + 0x30, 0);
    }
    p[..8].copy_from_slice(&reference(0x4100, stream_info as u32));
    p[8..16].copy_from_slice(&match track_table {
        Some(t) => reference(0x0101, t as u32),
        None => reference(0, u32::MAX),
    });
    p[16..24].copy_from_slice(&reference(0x0101, table as u32));
    let info_size = (8 + p.len()).div_ceil(0x20) * 0x20;
    let mut info = b"INFO".to_vec();
    info.extend_from_slice(&(info_size as u32).to_le_bytes());
    info.extend(p);
    info.resize(info_size, 0);
    let seek = {
        let mut s = b"SEEK".to_vec();
        s.extend_from_slice(&0x20u32.to_le_bytes());
        s.resize(0x20, 0);
        s
    };
    let data_size = 0x20 + 0x20 * channels;
    let mut data = b"DATA".to_vec();
    data.extend_from_slice(&(data_size as u32).to_le_bytes());
    data.resize(data_size, 0);
    let mut out = b"CSTM".to_vec();
    out.extend_from_slice(&0xFEFFu16.to_le_bytes());
    out.extend_from_slice(&0x40u16.to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes());
    let total = 0x40 + info.len() + seek.len() + data.len();
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&3u16.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    let mut at = 0x40;
    for (kind, len) in [
        (0x4000u16, info.len()),
        (0x4001, seek.len()),
        (0x4002, data.len()),
    ] {
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&(at as u32).to_le_bytes());
        out.extend_from_slice(&(len as u32).to_le_bytes());
        at += len;
    }
    out.resize(0x40, 0);
    out.extend(info);
    out.extend(seek);
    out.extend(data);
    out
}

/// A stream of `pcm` (one `Vec` per channel) at `rate`, looping from `loop_start` if given.
pub fn cstm_bytes(
    pcm: &[Vec<i16>],
    rate: u32,
    tracks: Option<&[&[u8]]>,
    loop_start: Option<u32>,
) -> Vec<u8> {
    cstm::write(&shell(pcm.len(), rate, tracks), pcm, loop_start).expect("a valid synthetic stream")
}

/// A stream of `pcm` in IMA-ADPCM, as two games keep their songs: the head of a DSP-ADPCM stream
/// whose SEEK and DATA entries point at nothing, INFO, then the samples.
pub fn cstm_ima_bytes(pcm: &[Vec<i16>], rate: u32, loop_start: Option<u32>) -> Vec<u8> {
    const BLOCK: usize = 0x2000;
    let mut b = cstm_bytes(pcm, rate, None, None);
    let info = 0x40 + u32::from_le_bytes(b[0x1C..0x20].try_into().expect("four bytes")) as usize;
    b.truncate(info);
    let samples = pcm[0].len();
    let blocks = samples.div_ceil(2 * BLOCK);
    let last = samples - (blocks - 1) * 2 * BLOCK;
    let si = 0x40 + 8 + 0x18;
    b[si + 1] = u8::from(loop_start.is_some());
    for (i, v) in [
        (1, loop_start.unwrap_or(0) as usize),
        (2, samples),
        (3, blocks),
        (4, BLOCK),
        (5, 2 * BLOCK),
        (6, last.div_ceil(2)),
        (7, last),
        (8, last.div_ceil(2)),
    ] {
        b[si + 4 + 4 * i..si + 8 + 4 * i].copy_from_slice(&(v as u32).to_le_bytes());
    }
    b.extend(crate::ima::encode(pcm));
    let len = b.len() as u32;
    b[0x0C..0x10].copy_from_slice(&len.to_le_bytes());
    b
}

/// A wave archive of `waves` (CWAV bytes), as [`crate::cwar::replace`] writes one.
pub fn cwar_bytes(waves: &[Vec<u8>]) -> Vec<u8> {
    let mut shell = b"CWAR".to_vec();
    shell.extend_from_slice(&0xFEFFu16.to_le_bytes());
    shell.extend_from_slice(&0x40u16.to_le_bytes());
    shell.extend_from_slice(&0x0100_0000u32.to_le_bytes());
    shell.extend_from_slice(&0u32.to_le_bytes());
    shell.extend_from_slice(&2u16.to_le_bytes());
    shell.extend_from_slice(&[0, 0]);
    for (kind, at) in [(0x6800u16, 0x40u32), (0x6801, 0x60)] {
        shell.extend_from_slice(&kind.to_le_bytes());
        shell.extend_from_slice(&[0, 0]);
        shell.extend_from_slice(&at.to_le_bytes());
        shell.extend_from_slice(&0x20u32.to_le_bytes());
    }
    shell.resize(0x40, 0);
    let mut info = b"INFO".to_vec();
    info.extend_from_slice(&0x20u32.to_le_bytes());
    info.extend_from_slice(&(waves.len() as u32).to_le_bytes());
    info.resize(0x20, 0);
    let mut file = b"FILE".to_vec();
    file.extend_from_slice(&0x20u32.to_le_bytes());
    file.resize(0x20, 0);
    // a shell with as many empty slots as waves, then every slot filled
    let mut info_payload = vec![0u8; 4 + 12 * waves.len()];
    info_payload[..4].copy_from_slice(&(waves.len() as u32).to_le_bytes());
    for i in 0..waves.len() {
        let e = 4 + 12 * i;
        info_payload[e..e + 2].copy_from_slice(&0x1F00u16.to_le_bytes());
        info_payload[e + 4..e + 8].copy_from_slice(&0x18u32.to_le_bytes());
    }
    let info = crate::cstm::block(b"INFO", 8, &info_payload);
    let mut out = shell;
    out[0x18..0x1C].copy_from_slice(&0x40u32.to_le_bytes());
    out[0x1C..0x20].copy_from_slice(&(info.len() as u32).to_le_bytes());
    out[0x24..0x28].copy_from_slice(&((0x40 + info.len()) as u32).to_le_bytes());
    out.extend(info);
    out.extend(file);
    let changes: Vec<(usize, Vec<u8>)> = waves.iter().cloned().enumerate().collect();
    crate::cwar::replace(&out, &changes).expect("a valid synthetic wave archive")
}

fn put_u32(v: &mut [u8], at: usize, x: u32) {
    v[at..at + 4].copy_from_slice(&x.to_le_bytes());
}

/// A reference table: count, then (kind, offset from the table) for each entry, then the entries
/// (each padded to 4).
fn ref_table(entries: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0u8; 4 + 8 * entries.len()];
    put_u32(&mut out, 0, entries.len() as u32);
    for (i, (kind, body)) in entries.iter().enumerate() {
        let at = out.len();
        out[4 + 8 * i..6 + 8 * i].copy_from_slice(&kind.to_le_bytes());
        put_u32(&mut out, 8 + 8 * i, at as u32);
        out.extend_from_slice(body);
        out.resize(out.len().div_ceil(4) * 4, 0);
    }
    out
}

/// A file with a 0x40-byte header and `blocks` (kind, bytes), each padded to 0x20.
fn container(magic: &[u8; 4], version: u32, blocks: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = magic.to_vec();
    out.extend_from_slice(&0xFEFFu16.to_le_bytes());
    out.extend_from_slice(&0x40u16.to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(blocks.len() as u16).to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out.resize(0x40, 0);
    for (i, (kind, body)) in blocks.iter().enumerate() {
        let at = out.len();
        let size = body.len().div_ceil(0x20) * 0x20;
        out[0x14 + 12 * i..0x16 + 12 * i].copy_from_slice(&kind.to_le_bytes());
        put_u32(&mut out, 0x18 + 12 * i, at as u32);
        put_u32(&mut out, 0x1C + 12 * i, size as u32);
        out.extend_from_slice(body);
        out.resize(at + size, 0);
    }
    let total = out.len() as u32;
    put_u32(&mut out, 0xC, total);
    out
}

/// A block: magic, size, then `payload` placed `head` bytes in.
fn named_block(magic: &[u8; 4], head: usize, payload: &[u8]) -> Vec<u8> {
    let mut out = magic.to_vec();
    out.extend_from_slice(&0u32.to_le_bytes());
    out.resize(head, 0);
    out.extend_from_slice(payload);
    let size = out.len().div_ceil(0x20) * 0x20;
    out.resize(size, 0);
    put_u32(&mut out, 4, size as u32);
    out
}

/// Files packed for a FILE block: each at a multiple of 0x20 from the payload's start at
/// block + 0x20; returns the payload (from block + 8) and each file's offset from block + 8.
fn pack(files: &[&[u8]]) -> (Vec<u8>, Vec<usize>) {
    let mut payload = vec![0u8; 0x18];
    let mut at = Vec::new();
    for f in files {
        payload.resize((payload.len() - 0x18).div_ceil(0x20) * 0x20 + 0x18, 0);
        at.push(payload.len());
        payload.extend_from_slice(f);
    }
    (payload, at)
}

/// A group (CGRP) embedding `files` (ID, bytes).
pub fn cgrp_bytes(files: &[(u32, &[u8])]) -> Vec<u8> {
    let bytes: Vec<&[u8]> = files.iter().map(|f| f.1).collect();
    let (payload, at) = pack(&bytes);
    let entries: Vec<(u16, Vec<u8>)> = files
        .iter()
        .zip(&at)
        .map(|((id, f), o)| {
            let mut e = vec![0u8; 16];
            put_u32(&mut e, 0, *id);
            e[4..6].copy_from_slice(&0x1F00u16.to_le_bytes());
            put_u32(&mut e, 8, *o as u32);
            put_u32(&mut e, 12, f.len() as u32);
            (0x7900, e)
        })
        .collect();
    let info = named_block(b"INFO", 8, &ref_table(&entries));
    let file = named_block(b"FILE", 8, &payload);
    let ex = named_block(b"INFX", 8, &[0u8; 8]);
    container(
        b"CGRP",
        0x0101_0000,
        &[(0x7800, info), (0x7801, file), (0x7802, ex)],
    )
}

/// A group (CGRP) that lists `files` (IDs) without embedding them.
pub fn cgrp_links(files: &[u32]) -> Vec<u8> {
    let entries: Vec<(u16, Vec<u8>)> = files
        .iter()
        .map(|id| {
            let mut e = vec![0u8; 16];
            put_u32(&mut e, 0, *id);
            e[4..6].copy_from_slice(&0x1F00u16.to_le_bytes());
            put_u32(&mut e, 8, u32::MAX);
            (0x7900, e)
        })
        .collect();
    let info = named_block(b"INFO", 8, &ref_table(&entries));
    let file = named_block(b"FILE", 8, &[0u8; 8]);
    let ex = named_block(b"INFX", 8, &[0u8; 8]);
    container(
        b"CGRP",
        0x0101_0000,
        &[(0x7800, info), (0x7801, file), (0x7802, ex)],
    )
}

/// A CWSD whose wave table names `waves` (wave archive ID, index), holding one wave sound per
/// entry of `sounds`, each with a note per listed entry of the wave table.
pub fn cwsd_bytes(waves: &[(u32, u32)], sounds: &[&[u32]]) -> Vec<u8> {
    let mut ids = (waves.len() as u32).to_le_bytes().to_vec();
    for (w, i) in waves {
        ids.extend_from_slice(&w.to_le_bytes());
        ids.extend_from_slice(&i.to_le_bytes());
    }
    // a wave sound's data: its info, its track table (empty) and its note table
    let data: Vec<(u16, Vec<u8>)> = sounds
        .iter()
        .map(|&notes| {
            let mut d = vec![0u8; 0x18];
            d[..2].copy_from_slice(&0x4901u16.to_le_bytes());
            put_u32(&mut d, 4, 0x18);
            d.extend_from_slice(&[0u8; 8]);
            d[8..10].copy_from_slice(&0x0101u16.to_le_bytes());
            put_u32(&mut d, 0xC, 0x20);
            d.extend_from_slice(&0u32.to_le_bytes());
            d[0x10..0x12].copy_from_slice(&0x0101u16.to_le_bytes());
            put_u32(&mut d, 0x14, 0x24);
            let notes: Vec<(u16, Vec<u8>)> = notes
                .iter()
                .map(|w| (0x4902, w.to_le_bytes().to_vec()))
                .collect();
            d.extend(ref_table(&notes));
            (0x4900, d)
        })
        .collect();
    let mut payload = vec![0u8; 0x10];
    payload[..2].copy_from_slice(&0x0100u16.to_le_bytes());
    put_u32(&mut payload, 4, 0x10);
    payload.extend(ids);
    let at = payload.len();
    payload[8..10].copy_from_slice(&0x0101u16.to_le_bytes());
    put_u32(&mut payload, 0xC, at as u32);
    payload.extend(ref_table(&data));
    container(
        b"CWSD",
        0x0100_0000,
        &[(0x6800, named_block(b"INFO", 8, &payload))],
    )
}

/// A CBNK whose wave table names `waves` (wave archive ID, index), with one program that plays
/// the first wave.
pub fn cbnk_bytes(waves: &[(u32, u32)]) -> Vec<u8> {
    let region = BankRegion {
        upto: 127,
        wave: 0,
        volume: 127,
        pitch: 1.0,
        group: 0,
    };
    bank_bytes(waves, &[Some(vec![region])])
}

/// A region of a synthetic bank: the highest key it takes (the lowest is after the one before).
#[derive(Debug, Clone, Copy)]
pub struct BankRegion {
    pub upto: u8,
    pub wave: u32,
    pub volume: u8,
    pub pitch: f32,
    pub group: u8,
}

/// A CBNK of `programs`; `None` is an empty one.
pub fn bank_bytes(waves: &[(u32, u32)], programs: &[Option<Vec<BankRegion>>]) -> Vec<u8> {
    let reference = |kind: u16, to: u32| {
        let mut out = kind.to_le_bytes().to_vec();
        out.extend([0, 0]);
        out.extend(to.to_le_bytes());
        out
    };
    let mut table = (waves.len() as u32).to_le_bytes().to_vec();
    for (w, i) in waves {
        table.extend_from_slice(&w.to_le_bytes());
        table.extend_from_slice(&i.to_le_bytes());
    }
    let velocity_region = |r: &BankRegion| {
        let mut v = r.wave.to_le_bytes().to_vec();
        v.extend(0x21Fu32.to_le_bytes());
        v.extend([60, 0, 0, 0, r.volume, 0, 0, 0, 64, 0, 0, 0]);
        v.extend(r.pitch.to_le_bytes());
        v.extend([0, r.group, 0, 0]);
        // the envelope: a reference without a kind after these words, its values after that
        v.extend(32u32.to_le_bytes());
        v.extend(reference(0, 8));
        v.extend([127, 126, 125, 0, 124, 0, 0, 0]);
        v
    };
    let instruments: Vec<(u16, Vec<u8>)> = programs
        .iter()
        .map(|p| {
            let Some(regions) = p else {
                return (0x5903, Vec::new());
            };
            let keys: Vec<(u16, Vec<u8>)> = regions
                .iter()
                .map(|r| {
                    // a table of one for every velocity
                    let mut k = reference(0x6000, 8);
                    k.extend(reference(0x5902, 8));
                    k.extend(velocity_region(r));
                    (0x5901, k)
                })
                .collect();
            let mut out = reference(0x6001, 8);
            out.extend((regions.len() as u32).to_le_bytes());
            out.extend(regions.iter().map(|r| r.upto));
            out.resize(out.len().div_ceil(4) * 4, 0);
            // the references count from the table, which starts 8 bytes in
            let bounds = out.len() - 8 - 4;
            let refs = ref_table(&keys);
            for (i, _) in keys.iter().enumerate() {
                let to = u32::from_le_bytes(refs[8 + 8 * i..12 + 8 * i].try_into().unwrap());
                out.extend(reference(0x5901, to + bounds as u32));
            }
            out.extend_from_slice(&refs[4 + 8 * keys.len()..]);
            (0x5900, out)
        })
        .collect();
    let mut programs = ref_table(&instruments);
    for (i, (kind, _)) in instruments.iter().enumerate() {
        if *kind == 0x5903 {
            put_u32(&mut programs, 8 + 8 * i, u32::MAX);
        }
    }
    let mut payload = reference(0x0100, 0x10);
    payload.extend(reference(0x0101, 0x10 + table.len() as u32));
    payload.extend(table);
    payload.extend(programs);
    container(
        b"CBNK",
        0x0100_0000,
        &[(0x5800, named_block(b"INFO", 8, &payload))],
    )
}

/// A CSEQ of the command stream `stream` with `labels` (name, place), in the order given by name.
pub fn cseq_bytes(stream: &[u8], labels: &[(&str, u32)]) -> Vec<u8> {
    let mut sorted = labels.to_vec();
    sorted.sort();
    let entries: Vec<(u16, Vec<u8>)> = sorted
        .iter()
        .map(|(name, at)| {
            let mut e = 0x1F00u32.to_le_bytes().to_vec();
            e.extend(at.to_le_bytes());
            e.extend((name.len() as u32).to_le_bytes());
            e.extend(name.as_bytes());
            e.push(0);
            (0x5100, e)
        })
        .collect();
    container(
        b"CSEQ",
        0x0101_0000,
        &[
            (0x5000, named_block(b"DATA", 8, stream)),
            (0x5001, named_block(b"LABL", 8, &ref_table(&entries))),
        ],
    )
}

/// The sequence of the synthetic archive: a tempo, a program, two notes, a jump back.
pub fn sample_sequence() -> Vec<u8> {
    let stream = [
        0xC1, 100, 0xFF, // a sound of its own before the archive's
        0xE1, 0, 120, 0x81, 0, 60, 100, 48, 64, 90, 48, 0x89, 0, 0, 8, 0xFF,
    ];
    cseq_bytes(&stream, &[("SE_OTHER", 0), ("SE_SEQ", 3)])
}

/// The parts of a synthetic sound archive.
pub struct ArchiveSpec {
    /// Wave archives' CWARs: the first is embedded in the group and its own file entry points
    /// into the group (as in ACNL); the second lives only in the group; the rest stand alone.
    pub wave_archives: Vec<Vec<u8>>,
    /// More wave sounds ("SE_EXTRA_0000", …) playing SE_WAVE's CWSD, for large archives.
    pub extra_sounds: usize,
}

/// A sound archive of `sounds` sequence sounds over `files` files, which are all the same bytes:
/// `file`, which it holds once. Sound n starts at byte n of its stream.
pub fn crafted_archive(sounds: u32, files: u32, file: &[u8]) -> Vec<u8> {
    let words = |w: &[u32]| w.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
    // the sounds: a table, then an entry of 0x18 + 0x18 bytes each
    let mut s = words(&[sounds]);
    for i in 0..sounds {
        s.extend(words(&[0x2200, 4 + 8 * sounds + 0x30 * i]));
    }
    for i in 0..sounds {
        s.extend(words(&[i % files, u32::MAX, 0, 0x2203, 0x18, 0]));
        s.extend(words(&[0, u32::MAX, 1, 3, i, 0]));
    }
    // the files: a table whose entries all lead to one record
    let mut f = words(&[files]);
    for _ in 0..files {
        f.extend(words(&[0x220A, 4 + 8 * files]));
    }
    f.extend(words(&[0x220C, 8, 0x1F00, 0x18, file.len() as u32]));
    let mut info = words(&[0x2100, 0x40, 0x2106, 0x40 + s.len() as u32]);
    info.resize(0x40, 0);
    info.extend(s);
    info.extend(f);
    let at = 0x48 + info.len() as u32;
    let block = 0x20 + file.len() as u32;
    let mut b = b"CSAR\xFF\xFE\x40\x00\x00\x02\x03\x02".to_vec();
    b.extend(words(&[at + block, 2]));
    b.extend(words(&[0x2001, 0x40, at - 0x40, 0x2002, at, block]));
    b.resize(0x40, 0);
    b.extend(b"INFO");
    b.extend(words(&[at - 0x40]));
    b.extend(info);
    b.extend(b"FILE");
    b.extend(words(&[block]));
    b.resize(b.len() + 0x18, 0);
    b.extend(file);
    b
}

/// A sound archive: a sequence "SE_SEQ" ([`sample_sequence`]) playing bank "BANK_A" (wave archive 0), a wave sound
/// "SE_WAVE" playing wave 0 of wave archive 1, a stream sound "STRM_X" naming `stream/x.bcstm`,
/// wave sounds "SE_WAVE_LOUD" (wave 0 again) and "SE_WAVE_B" (waves 1 and 0) of the same CWSD,
/// group "GROUP_A" embedding wave archives 0
/// and 1, group "GROUP_B" linking wave archive 1 and the CWSD, and players "PLAYER_SE" (4 voices)
/// and "PLAYER_BGM" (1 voice).
pub fn csar_bytes(spec: &ArchiveSpec) -> Vec<u8> {
    csar_ordered(spec, false).0
}

/// [`csar_bytes`] of three wave archives, cut on purpose before its two groups; and those as the
/// loose files a game keeps beside it: name, bytes.
pub fn loose_archive() -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
    let spec = ArchiveSpec {
        wave_archives: vec![sample_warc(300), sample_warc(400), sample_warc(500)],
        extra_sounds: 0,
    };
    let (mut b, groups) = csar_ordered(&spec, true);
    let parts = groups
        .iter()
        .map(|(name, at, size)| (format!("{name}.bcgrp"), b[*at..at + size].to_vec()))
        .collect();
    b.truncate(groups[0].1);
    (b, parts)
}

/// The archive, and each group's name, place and size; with `groups_last` they lie behind all else.
fn csar_ordered(spec: &ArchiveSpec, groups_last: bool) -> (Vec<u8>, Vec<(String, usize, usize)>) {
    let mut names: Vec<String> = [
        "SE_SEQ",
        "BANK_A",
        "SE_WAVE",
        "GROUP_A",
        "STRM_X",
        "PLAYER_SE",
        "PLAYER_BGM",
        "SE_WAVE_LOUD",
        "GROUP_B",
        "SE_WAVE_B",
    ]
    .map(String::from)
    .to_vec();
    names.extend((0..spec.extra_sounds).map(|i| format!("SE_EXTRA_{i:04}")));
    let w = &spec.wave_archives;
    assert!(w.len() >= 2);
    // file IDs: 0 = warc 0, 1 = warc 1, 2 = CWSD, 3 = bank, 4 = group, 5 = stream, 6.. = warcs
    // 2.., then group B
    // wave sounds 0 and 2 play wave 0, wave sound 1 plays wave 1, then wave 0 (two notes)
    let cwsd = cwsd_bytes(
        &[(0x0500_0001, 0), (0x0500_0001, 1)],
        &[&[0], &[1, 0], &[0]],
    );
    let wave_sound = |index: u32| [index.to_le_bytes(), 1u32.to_le_bytes()].concat();
    let bank = cbnk_bytes(&[(0x0500_0000, 0), (0x0500_0000, 1)]);
    // wave archive 1 comes first, so resizing it moves wave archive 0 inside the group
    let group = cgrp_bytes(&[(1, &w[1]), (0, &w[0])]);
    let group_b = cgrp_links(&[1, 2]);
    let mut top: Vec<&[u8]> = vec![&cwsd, &bank, &group];
    for extra in &w[2..] {
        top.push(extra);
    }
    top.push(&group_b);
    let sequence = sample_sequence();
    top.push(&sequence);
    let mut order: Vec<usize> = (0..top.len()).collect();
    if groups_last {
        order.sort_by_key(|&i| i == 2 || i == top.len() - 2);
    }
    let (payload, placed) = pack(&order.iter().map(|&i| top[i]).collect::<Vec<_>>());
    let mut at = placed.clone();
    for (k, &i) in order.iter().enumerate() {
        at[i] = placed[k];
    }
    // where warc 0 lies inside the group, from FILE + 8
    let inner = crate::csar::test_group_offsets(&group);
    let file_entry = |data: Option<(usize, usize)>| -> (u16, Vec<u8>) {
        let mut e = vec![0u8; 8 + 12];
        e[..2].copy_from_slice(&0x220Cu16.to_le_bytes());
        put_u32(&mut e, 4, 8);
        e[8..10].copy_from_slice(&0x1F00u16.to_le_bytes());
        let (o, s) = data.map_or((u32::MAX, 0), |(o, s)| (o as u32, s as u32));
        put_u32(&mut e, 12, o);
        put_u32(&mut e, 16, s);
        (0x220C, e)
    };
    let mut files = vec![
        file_entry(Some((at[2] + inner[1], w[0].len()))),
        file_entry(None),
        file_entry(Some((at[0], cwsd.len()))),
        file_entry(Some((at[1], bank.len()))),
        file_entry(Some((at[2], group.len()))),
        {
            let mut e = vec![0u8; 8];
            e[..2].copy_from_slice(&0x220Du16.to_le_bytes());
            put_u32(&mut e, 4, 8);
            e.extend_from_slice(b"stream/x.bcstm\0");
            (0x220D, e)
        },
    ];
    for (i, extra) in w[2..].iter().enumerate() {
        files.push(file_entry(Some((at[3 + i], extra.len()))));
    }
    let group_b_file = files.len() as u32;
    files.push(file_entry(Some((at[top.len() - 2], group_b.len()))));
    let sequence_file = files.len() as u32;
    files.push(file_entry(Some((at[top.len() - 1], sequence.len()))));
    // file, kind, name, player, volume, priority; flags: name, pan, priority and actor player
    let sound = |(file, kind, name, player, volume, priority): (u32, u16, u32, u32, u8, u8),
                 detail: Vec<u8>|
     -> (u16, Vec<u8>) {
        let mut e = vec![0u8; 0x24];
        put_u32(&mut e, 0, file);
        put_u32(&mut e, 4, 0x0400_0000 | player);
        e[8] = volume;
        e[0xC..0xE].copy_from_slice(&kind.to_le_bytes());
        put_u32(&mut e, 0x10, 0x24);
        put_u32(&mut e, 0x14, 0b111);
        put_u32(&mut e, 0x18, name);
        put_u32(&mut e, 0x1C, 1);
        e[0x20] = priority;
        e.extend(detail);
        (0x2200, e)
    };
    let seq_detail = {
        // its banks' table, the tracks, the flags, where it starts, the priority
        let mut d = vec![0u8; 24];
        d[..2].copy_from_slice(&0x0100u16.to_le_bytes());
        put_u32(&mut d, 4, 24);
        put_u32(&mut d, 8, 1);
        put_u32(&mut d, 12, 3);
        put_u32(&mut d, 16, 3);
        d[20] = 64;
        d.extend_from_slice(&1u32.to_le_bytes());
        d.extend_from_slice(&0x0300_0000u32.to_le_bytes());
        d
    };
    let mut sounds = vec![
        sound((sequence_file, 0x2203, 0, 0, 100, 64), seq_detail),
        sound((2, 0x2202, 2, 0, 96, 64), wave_sound(0)),
        sound((5, 0x2201, 4, 1, 127, 32), vec![0u8; 8]),
        sound((2, 0x2202, 7, 0, 110, 70), wave_sound(2)),
        sound((2, 0x2202, 9, 0, 90, 64), wave_sound(1)),
    ];
    for i in 0..spec.extra_sounds {
        sounds.push(sound((2, 0x2202, 10 + i as u32, 0, 80, 64), wave_sound(0)));
    }
    let sounds = ref_table(&sounds);
    let players = ref_table(&[(4u32, 5u32), (1, 6)].map(|(voices, name)| {
        let mut e = vec![0u8; 0xC];
        put_u32(&mut e, 0, voices);
        put_u32(&mut e, 4, 1);
        put_u32(&mut e, 8, name);
        (0x2209, e)
    }));
    let banks = {
        let mut e = vec![0u8; 0x14];
        put_u32(&mut e, 0, 3);
        e[4..6].copy_from_slice(&0x0100u16.to_le_bytes());
        put_u32(&mut e, 8, 0x14);
        put_u32(&mut e, 0xC, 1);
        put_u32(&mut e, 0x10, 1);
        e.extend_from_slice(&1u32.to_le_bytes());
        e.extend_from_slice(&0x0500_0000u32.to_le_bytes());
        ref_table(&[(0x2206, e)])
    };
    let warc_files: Vec<u32> = [0, 1]
        .into_iter()
        .chain((0..w.len() - 2).map(|i| 6 + i as u32))
        .collect();
    let warcs = ref_table(
        &warc_files
            .iter()
            .map(|f| {
                let mut e = vec![0u8; 0xC];
                put_u32(&mut e, 0, *f);
                (0x2207, e)
            })
            .collect::<Vec<_>>(),
    );
    let groups = ref_table(&[(4, 3), (group_b_file, 8)].map(|(file, name)| {
        let mut e = vec![0u8; 0xC];
        put_u32(&mut e, 0, file);
        put_u32(&mut e, 4, 1);
        put_u32(&mut e, 8, name);
        (0x2208, e)
    }));
    let files = ref_table(&files);
    let empty = ref_table(&[]);
    let tables: [(u16, &Vec<u8>); 8] = [
        (0x2100, &sounds),
        (0x2104, &empty),
        (0x2101, &banks),
        (0x2103, &warcs),
        (0x2105, &groups),
        (0x2102, &players),
        (0x2106, &files),
        (0x220B, &empty),
    ];
    let mut info = vec![0u8; 64];
    for (i, (kind, t)) in tables.iter().enumerate() {
        info.resize(info.len().div_ceil(4) * 4, 0);
        let at = info.len();
        info[8 * i..8 * i + 2].copy_from_slice(&kind.to_le_bytes());
        put_u32(&mut info, 8 * i + 4, at as u32);
        info.extend_from_slice(t);
    }
    let strg = {
        let mut table = vec![0u8; 4 + 12 * names.len()];
        put_u32(&mut table, 0, names.len() as u32);
        for (i, n) in names.iter().enumerate() {
            let at = table.len();
            table[4 + 12 * i..6 + 12 * i].copy_from_slice(&0x1F01u16.to_le_bytes());
            put_u32(&mut table, 8 + 12 * i, at as u32);
            put_u32(&mut table, 12 + 12 * i, n.len() as u32 + 1);
            table.extend_from_slice(n.as_bytes());
            table.push(0);
        }
        let mut p = vec![0u8; 16];
        p[..2].copy_from_slice(&0x2400u16.to_le_bytes());
        put_u32(&mut p, 4, 16);
        p[8..10].copy_from_slice(&0x2401u16.to_le_bytes());
        p.extend(table);
        p
    };
    let whole = container(
        b"CSAR",
        0x0203_0000,
        &[
            (0x2000, named_block(b"STRG", 8, &strg)),
            (0x2001, named_block(b"INFO", 8, &info)),
            (0x2002, named_block(b"FILE", 8, &payload[..])),
        ],
    );
    // the FILE block is the third in the header
    let row = 0x14 + 2 * 12 + 4;
    let base = 8 + u32::from_le_bytes(whole[row..row + 4].try_into().expect("4 bytes")) as usize;
    let places = [
        ("GROUP_A", at[2], group.len()),
        ("GROUP_B", at[top.len() - 2], group_b.len()),
    ]
    .map(|(name, at, size)| (name.to_string(), base + at, size));
    (whole, places.to_vec())
}

/// A stream in [`sample_project`]: two channels, one track, looping from 14,336.
pub const STREAM: &str = "0000/romfs/Sound/stream/town.bcstm";
/// The sound archive in [`sample_project`] (see [`csar_bytes`]).
pub const ARCHIVE: &str = "0000/romfs/Sound/game.bcsar";

fn sample_warc(len: usize) -> Vec<u8> {
    let w = crate::cwav::write(
        0x0201_0000,
        16_000,
        &[tone(len, 16_000, 300.0, 9000.0)],
        None,
    )
    .expect("a valid wave");
    cwar_bytes(&[w.clone(), w])
}

/// An unpacked project with [`STREAM`], [`ARCHIVE`] and a text file.
pub fn sample_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let write = |rel: &str, bytes: &[u8]| {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        std::fs::write(path, bytes).expect("a file");
    };
    write("citrus.toml", b"[[content]]\nfolder = \"0000\"\n");
    let ch = tone(30_000, 32_728, 440.0, 9000.0);
    write(
        STREAM,
        &cstm_bytes(&[ch.clone(), ch], 32_728, Some(&[&[0, 1]]), Some(14_336)),
    );
    write(
        ARCHIVE,
        &csar_bytes(&ArchiveSpec {
            wave_archives: vec![sample_warc(300), sample_warc(400), sample_warc(500)],
            extra_sounds: 0,
        }),
    );
    write("0000/romfs/notes.txt", b"x");
    dir
}

/// Two videos of [`sample_project`]'s RomFS once [`add_videos`] put them there: one with sound,
/// under a name that says nothing, and one without.
pub const VIDEO: &str = "0000/romfs/Movie/fs1.dat";
pub const SILENT_VIDEO: &str = "0000/romfs/Movie/intro.moflex";

/// Puts [`VIDEO`] and [`SILENT_VIDEO`] into the project at `root`.
pub fn add_videos(root: &std::path::Path) {
    let movie = root.join(VIDEO);
    std::fs::create_dir_all(movie.parent().unwrap()).unwrap();
    std::fs::write(movie, moflex_bytes(true)).unwrap();
    std::fs::write(root.join(SILENT_VIDEO), moflex_bytes(false)).unwrap();
}

/// Runs `f` on copies of `b` with every 4-byte field in `range` set to values that break sizes
/// and offsets; returns the mutations that panicked.
pub fn panics_on_mutations(
    b: &[u8],
    range: std::ops::Range<usize>,
    f: impl Fn(&[u8]),
) -> Vec<String> {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let mut out = Vec::new();
    for at in range.step_by(2) {
        if at + 4 > b.len() {
            break;
        }
        for v in [
            0xFFFF_FFFFu32,
            0x8000_0001,
            0x7FFF_FFF0,
            0x0000_0040,
            0x0300_0000,
            0x0010_0000,
        ] {
            let mut m = b.to_vec();
            m[at..at + 4].copy_from_slice(&v.to_le_bytes());
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&m))).is_err() {
                out.push(format!("{at:#x} = {v:#x}"));
            }
        }
    }
    std::panic::set_hook(hook);
    out
}

/// A CRI wave bank (`AFS2`) of `waves` with IDs 0, 1, …, aligned to `align`, with `osize`-byte
/// offsets and 2-byte IDs ([`crate::awb`]).
pub fn awb_bytes(waves: &[&[u8]], align: u16, osize: u8) -> Vec<u8> {
    let n = waves.len();
    let os = usize::from(osize);
    let mut b = b"AFS2".to_vec();
    b.extend_from_slice(&[1, osize, 2, 0]);
    b.extend_from_slice(&(n as u32).to_le_bytes());
    b.extend_from_slice(&align.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    for k in 0..n {
        b.extend_from_slice(&(k as u16).to_le_bytes());
    }
    let offsets_at = b.len();
    b.resize(offsets_at + (n + 1) * os, 0);
    let mut ends = vec![b.len() as u64];
    for w in waves {
        let start = (b.len() as u64).next_multiple_of(u64::from(align.max(1))) as usize;
        b.resize(start, 0);
        b.extend_from_slice(w);
        ends.push(b.len() as u64);
    }
    for (k, e) in ends.iter().enumerate() {
        let at = offsets_at + k * os;
        b[at..at + os].copy_from_slice(&e.to_le_bytes()[..os]);
    }
    b
}

/// What [`acb_bytes`] builds a cue sheet of.
#[derive(Debug, Clone, Default)]
pub struct AcbSpec {
    /// Waveform rows: (encode type, streaming, ID in its bank).
    pub waves: Vec<(u8, bool, u16)>,
    /// Cues in name order: (name, reference type, reference index).
    pub cues: Vec<(&'static str, u8, u16)>,
    /// Synth rows: their (type, index) reference items.
    pub synths: Vec<Vec<(u16, u16)>>,
    /// The memory wave bank (`AwbFile`).
    pub memory: Option<Vec<u8>>,
    /// The streamed bank beside the sheet: its first bytes and MD5 are kept.
    pub stream: Option<Vec<u8>>,
    /// Keep the streamed bank's first bytes raw instead of in a `Header` table, and no MD5.
    pub raw_stream_header: bool,
    /// Give every waveform row an extension row with a loop (0, 0); else none (0xFFFF).
    pub ext_loops: bool,
    /// `LoopFlag` of each waveform row (1 plays once, 2 loops); a row without one plays once.
    pub loop_flags: Vec<u8>,
    /// Keep `LoopFlag` once for all rows.
    pub one_loop_flag: bool,
    /// A second streamed bank: its MD5 is a second `StreamAwbHash` row.
    pub second_stream: Option<Vec<u8>>,
    /// Sequence rows: their track indices.
    pub sequences: Vec<Vec<u16>>,
    /// Track rows: the (type, index) of their note-on commands.
    pub tracks: Vec<Vec<(u16, u16)>>,
}

/// A CRI cue sheet ([`crate::acb`]) as the samples lay it out, built with `utf::build`.
pub fn acb_bytes(spec: &AcbSpec) -> Vec<u8> {
    use citrustool_archive::utf::{Cell, Col, Storage, Type, build};
    use md5::Digest;
    let per = |name: &str, ty: Type, v: Vec<Cell>| Col::new(name, Storage::PerRow, ty, v);
    let int = |v: u64| Cell::Int(v);
    let w = &spec.waves;
    let waves = build(
        "Waveform",
        &[
            per(
                "EncodeType",
                Type::U8,
                w.iter().map(|x| int(u64::from(x.0))).collect(),
            ),
            per(
                "Streaming",
                Type::U8,
                w.iter().map(|x| int(u64::from(x.1))).collect(),
            ),
            per(
                "MemoryAwbId",
                Type::U16,
                w.iter()
                    .map(|x| int(if x.1 { 0xFFFF } else { u64::from(x.2) }))
                    .collect(),
            ),
            per(
                "StreamAwbId",
                Type::U16,
                w.iter()
                    .map(|x| int(if x.1 { u64::from(x.2) } else { 0xFFFF }))
                    .collect(),
            ),
            per(
                "NumSamples",
                Type::U32,
                w.iter().map(|_| int(1000)).collect(),
            ),
            Col::new(
                "LoopFlag",
                match spec.one_loop_flag {
                    true => Storage::Constant,
                    false => Storage::PerRow,
                },
                Type::U8,
                (0..w.len())
                    .map(|k| int(u64::from(spec.loop_flags.get(k).copied().unwrap_or(1))))
                    .collect(),
            ),
            per(
                "ExtensionData",
                Type::U16,
                (0..w.len())
                    .map(|k| int(if spec.ext_loops { k as u64 } else { 0xFFFF }))
                    .collect(),
            ),
        ],
        w.len(),
    );
    let ext = build(
        "WaveformExtensionData",
        &[
            per("LoopStart", Type::U32, w.iter().map(|_| int(0)).collect()),
            per("LoopEnd", Type::U32, w.iter().map(|_| int(0)).collect()),
        ],
        w.len(),
    );
    let c = &spec.cues;
    let cues = build(
        "Cue",
        &[
            per(
                "ReferenceType",
                Type::U8,
                c.iter().map(|x| int(u64::from(x.1))).collect(),
            ),
            per(
                "ReferenceIndex",
                Type::U16,
                c.iter().map(|x| int(u64::from(x.2))).collect(),
            ),
        ],
        c.len(),
    );
    let names = build(
        "CueName",
        &[
            per(
                "CueName",
                Type::Str,
                c.iter().map(|x| Cell::Str(x.0.to_string())).collect(),
            ),
            per(
                "CueIndex",
                Type::U16,
                (0..c.len()).map(|i| int(i as u64)).collect(),
            ),
        ],
        c.len(),
    );
    let synths = build(
        "Synth",
        &[per(
            "ReferenceItems",
            Type::Data,
            spec.synths
                .iter()
                .map(|items| {
                    Cell::Data(
                        items
                            .iter()
                            .flat_map(|(t, i)| [t.to_be_bytes(), i.to_be_bytes()].concat())
                            .collect(),
                    )
                })
                .collect(),
        )],
        spec.synths.len(),
    );
    let (header, hash) = match &spec.stream {
        Some(s) if spec.raw_stream_header => {
            let first = crate::awb::read(s).unwrap().entries[0].start;
            (s[..first].to_vec(), Vec::new())
        }
        Some(s) => {
            let first = crate::awb::read(s).unwrap().entries[0].start;
            (
                build(
                    "Header",
                    &[per(
                        "Header",
                        Type::Data,
                        vec![Cell::Data(s[..first].to_vec())],
                    )],
                    1,
                ),
                {
                    let banks: Vec<&Vec<u8>> =
                        std::iter::once(s).chain(&spec.second_stream).collect();
                    build(
                        "StreamAwb",
                        &[
                            per(
                                "Name",
                                Type::Str,
                                banks.iter().map(|_| Cell::Str("stream".into())).collect(),
                            ),
                            per(
                                "Hash",
                                Type::Data,
                                banks
                                    .iter()
                                    .map(|b| Cell::Data(md5::Md5::digest(b).to_vec()))
                                    .collect(),
                            ),
                        ],
                        banks.len(),
                    )
                },
            )
        }
        None => (Vec::new(), Vec::new()),
    };
    let sequences = build(
        "Sequence",
        &[per(
            "TrackIndex",
            Type::Data,
            spec.sequences
                .iter()
                .map(|t| Cell::Data(t.iter().flat_map(|i| i.to_be_bytes()).collect()))
                .collect(),
        )],
        spec.sequences.len(),
    );
    let tracks = build(
        "Track",
        &[per(
            "EventIndex",
            Type::U16,
            (0..spec.tracks.len()).map(|i| int(i as u64)).collect(),
        )],
        spec.tracks.len(),
    );
    let events = build(
        "TrackEvent",
        &[per(
            "Command",
            Type::Data,
            spec.tracks
                .iter()
                .map(|notes| {
                    // a wait command first, then the note-ons, then the end
                    let mut c = vec![0x07, 0xD1, 4, 0, 0, 0, 0];
                    for (t, i) in notes {
                        c.extend([0x07, 0xD0, 4]);
                        c.extend(t.to_be_bytes());
                        c.extend(i.to_be_bytes());
                    }
                    c.extend([0, 0, 0]);
                    Cell::Data(c)
                })
                .collect(),
        )],
        spec.tracks.len(),
    );
    let data = |v: Vec<u8>| per("", Type::Data, vec![Cell::Data(v)]);
    let mut cols = Vec::new();
    for (name, v) in [
        ("WaveformTable", waves),
        ("CueTable", cues),
        ("CueNameTable", names),
        ("SynthTable", synths),
        (
            "WaveformExtensionDataTable",
            if spec.ext_loops { ext } else { Vec::new() },
        ),
        ("SequenceTable", sequences),
        ("TrackTable", tracks),
        ("TrackEventTable", events),
        ("StreamAwbAfs2Header", header),
        ("StreamAwbHash", hash),
        ("AwbFile", spec.memory.clone().unwrap_or_default()),
    ] {
        let mut c = data(v);
        c.name = name.to_string();
        cols.push(c);
    }
    build("Header", &cols, 1)
}

/// Test signals of `n` samples: a 440 Hz sine, a sweep, white noise and silence (32 kHz).
pub fn signals(n: usize) -> Vec<(&'static str, Vec<i16>)> {
    let rate = 32_000.0f64;
    let sine = (0..n)
        .map(|k| ((k as f64 * 440.0 * std::f64::consts::TAU / rate).sin() * 12_000.0) as i16)
        .collect();
    let sweep = (0..n)
        .map(|k| {
            let t = k as f64 / rate;
            let f = 50.0 + 8_000.0 * t / (n as f64 / rate);
            ((t * f * std::f64::consts::PI).sin() * 10_000.0) as i16
        })
        .collect();
    let mut x = 0x2545_F491u32;
    let noise = (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 16) as i16 / 4
        })
        .collect();
    vec![
        ("sine", sine),
        ("sweep", sweep),
        ("noise", noise),
        ("silence", vec![0; n]),
    ]
}

/// An HCA wave of `pcm` (32 kHz, no stereo or high-frequency bands), by our encoder.
pub fn hca_wave(pcm: &[Vec<i16>], looping: Option<(u32, u32)>) -> Vec<u8> {
    let like = crate::hca::HcaInfo {
        version: 0x0200,
        channels: pcm.len(),
        rate: 32_000,
        frames: 0,
        delay: 0,
        padding: 0,
        frame_size: 0x200,
        comp: [1, 15, 1, 0, 128, 128, 0, 0],
        loop_chunk: None,
        ath_type: 0,
        ciph: None,
        rva: None,
        head_len: 0x60,
    };
    crate::hca::encode(&like, pcm, looping).unwrap()
}

/// An ADX wave of `pcm` (32 kHz, header version 4 with its loop field), by our encoder.
pub fn adx_wave(pcm: &[Vec<i16>], looping: Option<(u32, u32)>) -> Vec<u8> {
    let mut h = vec![0x80, 0, 0, 0, 3, 18, 4, pcm.len() as u8];
    h.extend(32_000u32.to_be_bytes());
    h.extend(0u32.to_be_bytes());
    h.extend(500u16.to_be_bytes());
    h.extend([4, 0]);
    h.resize(0x24 + 0x14, 0);
    let at = h.len() + 2;
    h.extend([0, 0]);
    h.extend(b"(c)CRI");
    h[2..4].copy_from_slice(&((at + 2) as u16).to_be_bytes());
    crate::adx::encode(&h, pcm, looping).unwrap()
}

/// The CPK of [`cri_project`].
pub const CRI_CPK: &str = "0000/romfs/s.cpk";

/// A sine of `n` samples at 32 kHz.
pub fn cri_tone(n: usize, f: f64) -> Vec<i16> {
    tone(n, 32_000, f, 9000.0)
}

/// A CPK of: 0 a sheet keeping an HCA and an ADX wave in a bank, 1 a sheet streaming bank 2
/// (one HCA wave), 2 that bank, 3 a sheet keeping two HCA waves in a CPK of waves.
pub fn cri_project() -> tempfile::TempDir {
    cri_project_with(false)
}

/// [`cri_project`], with `packed_twin` a CRILAYLA-packed copy of its wave bank after the rest.
pub fn cri_project_with(packed_twin: bool) -> tempfile::TempDir {
    use crate::testing::{AcbSpec, acb_bytes, adx_wave, awb_bytes, hca_wave};
    use citrustool_archive::testing::cpk_bytes;
    let hca = hca_wave(&[cri_tone(6000, 440.0)], Some((0, 6000)));
    let adx = adx_wave(&[cri_tone(3000, 300.0)], None);
    let memory = acb_bytes(&AcbSpec {
        waves: vec![(2, false, 0), (0, false, 1)],
        cues: vec![("jump", 1, 0), ("voice", 1, 1)],
        loop_flags: vec![2, 1],
        memory: Some(awb_bytes(&[&hca, &adx], 32, 4)),
        ..AcbSpec::default()
    });
    let bank = awb_bytes(&[&hca_wave(&[cri_tone(9000, 220.0)], None)], 32, 4);
    let streamed = acb_bytes(&AcbSpec {
        waves: vec![(2, true, 0)],
        cues: vec![("song", 1, 0)],
        stream: Some(bank.clone()),
        ext_loops: true,
        ..AcbSpec::default()
    });
    let once = hca_wave(&[cri_tone(6000, 440.0)], None);
    let waves = cpk_bytes(
        0x20,
        &[(&once, once.len() as u64), (&once, once.len() as u64)],
    );
    let in_cpk = acb_bytes(&AcbSpec {
        waves: vec![(2, false, 0), (2, false, 1)],
        cues: vec![("a", 1, 0), ("b", 1, 1)],
        one_loop_flag: true,
        memory: Some(waves),
        ..AcbSpec::default()
    });
    let packed = citrustool_archive::crilayla::compress(&bank);
    let mut members: Vec<(&[u8], u64)> = vec![
        (&memory, memory.len() as u64),
        (&streamed, streamed.len() as u64),
        (&bank, bank.len() as u64),
        (&in_cpk, in_cpk.len() as u64),
    ];
    if packed_twin {
        assert!(packed.starts_with(b"CRILAYLA"), "the bank packs");
        members.push((&packed, bank.len() as u64));
    }
    let cpk = cpk_bytes(0x20, &members);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .unwrap();
    let full = dir.path().join(CRI_CPK);
    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
    std::fs::write(full, cpk).unwrap();
    dir
}

/// Bits, the highest of each byte first.
#[derive(Default)]
struct BitSink {
    bytes: Vec<u8>,
    left: u32,
}

impl BitSink {
    fn put(&mut self, value: u64, bits: u32) {
        for i in (0..bits).rev() {
            if self.left == 0 {
                self.bytes.push(0);
                self.left = 8;
            }
            self.left -= 1;
            *self.bytes.last_mut().unwrap() |= ((value >> i & 1) as u8) << self.left;
        }
    }
    /// A small number behind as many zeros as its length says.
    fn small(&mut self, value: u64) {
        let n = if value < 2 { 0 } else { value.ilog2() };
        self.put(1, n + 1);
        self.put(value, n + 1);
    }
}

/// A MOFLEX of 20 pictures of 400 x 240 for two eyes (`5000 + i` bytes `i` each, 33.4 ms a pair):
/// with `sound` a tone and a silent channel of IMA-ADPCM in packets as long as they need, else
/// without sound in packets of 4096 bytes.
pub fn moflex_bytes(sound: bool) -> Vec<u8> {
    moflex_with(sound.then_some(1))
}

/// [`moflex_bytes`] with sound in `codec` (0 has the same pulses again and again, any but it the
/// bytes of IMA-ADPCM), or without.
pub fn moflex_with(codec: Option<u8>) -> Vec<u8> {
    let pictures: Vec<_> = (0..20u8).map(|i| vec![i; 5000 + usize::from(i)]).collect();
    moflex_of((400, 240), true, &pictures, codec)
}

/// A MOFLEX of `pictures`, the first and all that start with a set bit key pictures, and sound as in
/// [`moflex_with`]. With two `eyes` each pair of pictures has one time.
pub fn moflex_of(
    (width, height): (u16, u16),
    eyes: bool,
    pictures: &[Vec<u8>],
    codec: Option<u8>,
) -> Vec<u8> {
    use crate::ima::State;
    let sound = codec.is_some();
    let ([w, x], [h, y]) = (width.to_be_bytes(), height.to_be_bytes());
    let mut list = match eyes {
        true => vec![3, 13, 0, 0, 0, 60, 0, 1, w, x, h, y, 1, 1, 0],
        false => vec![1, 12, 0, 0, 0, 30, 0, 1, w, x, h, y, 1, 1],
    };
    if let Some(codec) = codec {
        list.extend_from_slice(&[2, 6, 1, codec, 0, 0x7F, 0xD7, 1]);
    }
    list.extend_from_slice(&[0, 0]);
    // the frames in the order of their times: stream, key frame, time, bytes
    let mut frames: Vec<(u8, bool, i64, Vec<u8>)> = (pictures.iter().enumerate())
        .map(|(i, bytes)| {
            let pair = if eyes { i / 2 } else { i };
            // words of 16 bits, read from the top
            let key = i < 1 || bytes.get(1).is_some_and(|b| b & 0x80 != 0);
            (0, key, 33_400 * pair as i64, bytes.clone())
        })
        .collect();
    if codec == Some(0) {
        // coefficients near none, loud pulses that go up and down
        let words = [
            32u32 << 26 | 32 << 20 | 20 << 15 | 11 << 10 | 8 << 6 | 3 << 3 | 2,
            20 << 8 | 20 << 14 | 20 << 20 | 20 << 26,
        ];
        let mut block: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        block.extend([0x1C, 0xC7, 0x71, 0x1C].repeat(8));
        for f in 0..10 {
            let time = f * 1024 * 1_000_000 / 32_728;
            frames.push((1, true, time, block.repeat(8)));
        }
        frames.sort_by_key(|f| f.2);
    } else if sound {
        let channels = [tone(10_240, 32_728, 440.0, 9000.0), vec![0; 10_240]];
        let mut states = [State::default(); 2];
        for f in 0..10 {
            let mut bytes: Vec<u8> = states
                .iter()
                .flat_map(|s| [s.step as u16, s.sample as i16 as u16])
                .flat_map(u16::to_le_bytes)
                .collect();
            for block in 0..4 {
                for (c, state) in states.iter_mut().enumerate() {
                    let from = 1024 * f + 256 * block;
                    let mut nibble = |want: i16| {
                        let far = |n: u8| {
                            let mut s = *state;
                            i32::from(s.next_added(n)).abs_diff(want.into())
                        };
                        let best = (0..16).min_by_key(|&n| far(n)).unwrap();
                        state.next_added(best);
                        best
                    };
                    bytes.extend(
                        channels[c][from..from + 256]
                            .chunks_exact(2)
                            .map(|p| nibble(p[0]) | nibble(p[1]) << 4),
                    );
                }
            }
            frames.push((1, true, f as i64 * 1024 * 1_000_000 / 32_728, bytes));
        }
        frames.sort_by_key(|f| f.2);
    }
    moflex_frames(&list, &frames, sound)
}

/// A MOFLEX of the streams in `list` (its header's records) with `frames` in the order of their
/// times: the stream, whether it is a key frame, the time in microseconds, the bytes. The packets
/// are as `long` as they need, or all of 4096 bytes.
pub fn moflex_frames(list: &[u8], frames: &[(u8, bool, i64, Vec<u8>)], long: bool) -> Vec<u8> {
    const PACKET: usize = 4096;
    let mut out = Vec::new();
    let mut start = 0;
    let mut time = 0;
    let begin = |out: &mut Vec<u8>, at: Option<i64>| {
        let start = out.len();
        if let Some(at) = at {
            let word = (at as u64).to_be_bytes();
            let sum = word
                .chunks_exact(2)
                .fold(0xAAAA, |s, w| s ^ u16::from_be_bytes([w[0], w[1]]));
            out.extend_from_slice(b"L2");
            out.extend_from_slice(&sum.to_be_bytes());
            out.extend_from_slice(&word);
            out.extend_from_slice(&(PACKET as u16 - 1).to_be_bytes());
            out.extend_from_slice(list);
        }
        out.push(8 | u8::from(long));
        start
    };
    let end = |out: &mut Vec<u8>, start: usize| {
        if out.len() < start + PACKET {
            out.push(0);
            if !long {
                // what is left holds old bytes
                out.resize(start + PACKET, 0x55);
            }
        }
    };
    for (i, (stream, key, at, bytes)) in frames.iter().enumerate() {
        if i == 0 {
            time = 1;
            start = begin(&mut out, Some(time));
        } else if i % 8 == 0 {
            end(&mut out, start);
            time = at + 40;
            start = begin(&mut out, Some(time));
        }
        let mut left = &bytes[..];
        while !left.is_empty() {
            let room = (start + PACKET).saturating_sub(out.len() + 12);
            if room < 16 {
                end(&mut out, start);
                start = begin(&mut out, None);
                continue;
            }
            let (piece, rest) = left.split_at(left.len().min(room));
            left = rest;
            let mut head = BitSink::default();
            head.small(u64::from(*stream));
            head.put(u64::from(rest.is_empty()), 1);
            if rest.is_empty() {
                head.small(u64::from(!key));
                head.put(u64::from(*at < time), 1);
                head.put(1, 1);
                head.put(at.abs_diff(time), 28);
            }
            head.put(piece.len() as u64 - 1, 13);
            out.extend_from_slice(&head.bytes);
            out.extend_from_slice(piece);
        }
    }
    end(&mut out, start);
    out
}

/// The cut sound archive in [`loose_project`].
pub const LOOSE_ARCHIVE: &str = "0000/romfs/Sound/cut.bcsar";

/// An unpacked project with [`LOOSE_ARCHIVE`] and its groups ([`loose_archive`]) in a folder below.
pub fn loose_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let sound = dir.path().join("0000/romfs/Sound");
    std::fs::create_dir_all(sound.join("extData")).expect("a folder");
    let put = |at: std::path::PathBuf, b: &[u8]| std::fs::write(at, b).expect("a file");
    put(
        dir.path().join("citrus.toml"),
        b"[[content]]\nfolder = \"0000\"\n",
    );
    let (archive, groups) = loose_archive();
    put(dir.path().join(LOOSE_ARCHIVE), &archive);
    for (name, b) in groups {
        put(sound.join("extData").join(name), &b);
    }
    dir
}

/// The ticks a quarter and the events (track, tick, message) of a MIDI file; panics on anything
/// that is not one.
pub fn midi_events(b: &[u8]) -> (u16, Vec<(usize, u64, Vec<u8>)>) {
    let be = |at: usize, n: usize| (b[at..at + n].iter()).fold(0usize, |v, &x| v << 8 | x as usize);
    assert_eq!((&b[..4], be(4, 4), be(8, 2)), (&b"MThd"[..], 6, 1));
    let mut out = Vec::new();
    let mut at = 14;
    for track in 0..be(10, 2) {
        assert_eq!(&b[at..at + 4], b"MTrk");
        let end = at + 8 + be(at + 4, 4);
        at += 8;
        let mut tick = 0u64;
        let mut last = Vec::new();
        while at < end {
            let var = |at: &mut usize| {
                let mut v = 0u64;
                loop {
                    v = v << 7 | u64::from(b[*at] & 0x7F);
                    *at += 1;
                    if b[*at - 1] & 0x80 == 0 {
                        return v;
                    }
                }
            };
            tick += var(&mut at);
            let from = at;
            match b[at] {
                0xFF => {
                    at += 2;
                    let n = var(&mut at);
                    at += n as usize;
                }
                0xF0 => {
                    at += 1;
                    let n = var(&mut at);
                    at += n as usize;
                    assert_eq!(b[at - 1], 0xF7);
                }
                s @ 0x80..=0xEF => {
                    at += if matches!(s >> 4, 0xC | 0xD) { 2 } else { 3 };
                    assert!(b[from + 1..at].iter().all(|v| *v < 0x80));
                }
                s => panic!("no message: {s:#x}"),
            }
            last = b[from..at].to_vec();
            out.push((track, tick, last.clone()));
        }
        assert_eq!((at, last), (end, vec![0xFF, 0x2F, 0]));
    }
    assert_eq!(at, b.len());
    (be(12, 2) as u16, out)
}

/// A sample of a SoundFont: its data up to its end, its loop within.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SfSample {
    pub name: String,
    pub pcm: Vec<i16>,
    pub looping: (usize, usize),
    pub rate: u32,
}

/// A zone of a SoundFont's instrument, with the preset it plays for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SfZone {
    pub bank: u16,
    pub program: u16,
    pub generators: BTreeMap<u16, i16>,
    pub sample: SfSample,
}

/// The zones of a SoundFont, preset by preset; panics on anything that is not one.
pub fn sf2_zones(b: &[u8]) -> Vec<SfZone> {
    let u16_ = |b: &[u8], at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    let u32_ =
        |b: &[u8], at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as usize;
    fn chunks(b: &[u8]) -> Vec<(&[u8], &[u8])> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < b.len() {
            let n = u32::from_le_bytes([b[at + 4], b[at + 5], b[at + 6], b[at + 7]]) as usize;
            assert_eq!(n % 2, 0);
            out.push((&b[at..at + 4], &b[at + 8..at + 8 + n]));
            at += 8 + n;
        }
        out
    }
    let whole = chunks(b);
    assert_eq!((whole.len(), whole[0].0), (1, &b"RIFF"[..]));
    let body = whole[0].1.strip_prefix(b"sfbk").unwrap();
    let mut tables = BTreeMap::new();
    for (id, list) in chunks(body) {
        assert_eq!(id, b"LIST");
        tables.extend(chunks(&list[4..]));
    }
    let table = |id: &[u8; 4], size: usize| -> Vec<&[u8]> {
        assert_eq!(tables[&id[..]].len() % size, 0);
        tables[&id[..]].chunks(size).collect()
    };
    let name = |r: &[u8]| {
        let end = r.iter().position(|&c| c == 0).unwrap();
        String::from_utf8(r[..end].to_vec()).unwrap()
    };
    let pcm = tables[&b"smpl"[..]];
    let samples: Vec<SfSample> = (table(b"shdr", 46).split_last().unwrap().1.iter())
        .map(|r| {
            let (start, end) = (u32_(r, 20), u32_(r, 24));
            let silence = &pcm[2 * end..2 * (end + 46)];
            assert!(start < end && silence.iter().all(|&v| v == 0));
            let looping = (u32_(r, 28) - start, u32_(r, 32) - start);
            assert!(looping.0 < looping.1 && looping.1 <= end - start);
            assert_eq!((u16_(r, 42), u16_(r, 44)), (0, 1));
            SfSample {
                name: name(r),
                pcm: (pcm[2 * start..2 * end].chunks(2))
                    .map(|p| i16::from_le_bytes([p[0], p[1]]))
                    .collect(),
                looping,
                rate: u32_(r, 36) as u32,
            }
        })
        .collect();
    let (presets, instruments) = (table(b"phdr", 38), table(b"inst", 22));
    let (preset_bags, instrument_bags) = (table(b"pbag", 4), table(b"ibag", 4));
    let (preset_gens, instrument_gens) = (table(b"pgen", 4), table(b"igen", 4));
    let mut out = Vec::new();
    let mut before = None;
    for p in presets.windows(2) {
        let (program, bank) = (u16_(p[0], 20), u16_(p[0], 22));
        assert!(program < 128 && bank < 128 && before < Some((bank, program)));
        before = Some((bank, program));
        let bag = usize::from(u16_(p[0], 24));
        assert_eq!(usize::from(u16_(p[1], 24)), bag + 1, "one zone a preset");
        let at = usize::from(u16_(preset_bags[bag], 0));
        assert_eq!(usize::from(u16_(preset_bags[bag + 1], 0)), at + 1);
        assert_eq!(u16_(preset_gens[at], 0), 41);
        let i = usize::from(u16_(preset_gens[at], 2));
        let zones =
            usize::from(u16_(instruments[i], 20))..usize::from(u16_(instruments[i + 1], 20));
        assert!(!zones.is_empty());
        for z in zones {
            let gens = usize::from(u16_(instrument_bags[z], 0))
                ..usize::from(u16_(instrument_bags[z + 1], 0));
            let rows = &instrument_gens[gens];
            assert_eq!(u16_(rows[rows.len() - 1], 0), 53, "the sample comes last");
            let keys = rows.iter().position(|r| u16_(r, 0) == 43);
            assert!(keys.is_none_or(|at| at == 0), "the keys come first");
            let generators: BTreeMap<u16, i16> = (rows.iter())
                .map(|r| (u16_(r, 0), u16_(r, 2) as i16))
                .collect();
            assert_eq!(generators.len(), rows.len());
            out.push(SfZone {
                bank,
                program,
                sample: samples[usize::from(generators[&53] as u16)].clone(),
                generators,
            });
        }
    }
    out
}
