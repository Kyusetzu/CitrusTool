//! Read-only facts about audio and audio files for front ends: levels of decoded samples, the
//! blocks a file is made of, a stream's or wave's layout and DSP-ADPCM state, and the region
//! table some streams carry. None of these fail: bad input gives fewer facts, never a panic.

use crate::bin::Reader;
use crate::{cstm, cwav, golf};

/// The peak and RMS level of a channel, in samples and in dB below full scale (32768).
/// A silent or empty channel is at minus infinity dB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levels {
    pub peak: i16,
    pub rms: f32,
    pub peak_db: f32,
    pub rms_db: f32,
}

/// One block of a file (or its header): its magic, where it lies and how long it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub offset: usize,
    pub size: usize,
}

/// A stream's or wave's layout. Block, seek and last-block fields are 0 for a wave (CWAV),
/// which has no blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamFacts {
    pub codec: String,
    pub channels: usize,
    pub rate: u32,
    pub samples: u32,
    /// (loop start, loop end) when it loops.
    pub loop_range: Option<(u32, u32)>,
    /// Bytes per block and channel.
    pub block_size: u32,
    pub blocks: u32,
    /// Bytes of the last block per channel, without its padding.
    pub last_block: u32,
    /// Seek-table entries per channel.
    pub seek_entries: u32,
    /// Each channel's DSP-ADPCM info; empty for PCM.
    pub adpcm: Vec<AdpcmChannel>,
    /// What keeps a new stream like this one from being written, as in "this stream …".
    pub read_only: Option<String>,
}

/// A channel's DSP-ADPCM info: its coefficients, and the decoder state at the start and at the
/// loop start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdpcmChannel {
    pub coefs: [i16; 16],
    pub pred_scale: u16,
    pub hist: (i16, i16),
    pub loop_pred_scale: u16,
    pub loop_hist: (i16, i16),
}

/// `x` (of full scale 32768) in dB; minus infinity for 0.
fn db(x: f64) -> f32 {
    if x > 0.0 {
        (20.0 * (x / 32768.0).log10()) as f32
    } else {
        f32::NEG_INFINITY
    }
}

/// The peak and RMS level of `channel`; the most negative sample counts as `i16::MAX`.
pub fn levels(channel: &[i16]) -> Levels {
    let peak = channel
        .iter()
        .map(|s| s.saturating_abs())
        .max()
        .unwrap_or(0);
    let sum: f64 = channel.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    let rms = if channel.is_empty() {
        0.0
    } else {
        (sum / channel.len() as f64).sqrt()
    };
    Levels {
        peak,
        rms: rms as f32,
        peak_db: db(f64::from(peak)),
        rms_db: db(rms),
    }
}

/// A header section table entry: (kind, offset, size).
type Entry = (u16, usize, usize);

/// A file's header section table: (kind, offset, size) of each block it names (at most 16).
/// `None` unless it is a little-endian CSTM, CWAV, CSAR or CWAR.
fn table(b: &[u8]) -> Option<(usize, Vec<Entry>)> {
    let r = Reader::new("audio file", b);
    let magic = r.get::<4>(0).ok()?;
    if ![b"CSTM", b"CWAV", b"CSAR", b"CWAR"].contains(&&magic) || r.u16(4).ok()? != 0xFEFF {
        return None;
    }
    let header = usize::from(r.u16(6).ok()?);
    let count = usize::from(r.u16(0x10).ok()?).min(16);
    let entries = (0..count)
        .map_while(|i| {
            let at = 0x14 + 12 * i;
            Some((
                r.u16(at).ok()?,
                r.usize(at + 4).ok()?,
                r.usize(at + 8).ok()?,
            ))
        })
        .collect();
    Some((header, entries))
}

/// The blocks of a CSTM, CWAV, CSAR or CWAR file in file order, its header first, each named by
/// its magic (or its kind when it has none); parts past the end are cut off, and blocks that
/// overlap an earlier one are left out. Any other file is one section, "File". A stream of Mario
/// Golf has its checksum in front, then its head and what follows INFO; the head of a song
/// (IMA-ADPCM) names blocks it does not have, and its samples follow INFO.
pub fn sections(bytes: &[u8]) -> Vec<Section> {
    if golf::is(bytes) {
        return sections_behind_info(bytes, 4);
    }
    if cstm::layout(bytes).is_ok_and(|l| l.stream.codec == 3) {
        return sections_behind_info(bytes, 0);
    }
    let whole = || {
        vec![Section {
            name: "File".into(),
            offset: 0,
            size: bytes.len(),
        }]
    };
    let Some((header, entries)) = table(bytes) else {
        return whole();
    };
    let mut blocks: Vec<Entry> = entries
        .into_iter()
        .filter(|&(_, at, _)| at < bytes.len())
        .map(|(kind, at, size)| (kind, at, size.min(bytes.len() - at)))
        .collect();
    blocks.sort_by_key(|&(_, at, _)| at);
    let mut out = vec![Section {
        name: "Header".into(),
        offset: 0,
        size: header.min(bytes.len()),
    }];
    let mut end = out[0].size;
    for (kind, at, size) in blocks {
        if at < end {
            continue;
        }
        let name = match bytes.get(at..at + 4) {
            Some(m) if m.iter().all(u8::is_ascii_alphanumeric) => {
                String::from_utf8_lossy(m).into_owned()
            }
            _ => format!("{kind:#06x}"),
        };
        out.push(Section {
            name,
            offset: at,
            size,
        });
        end = at + size;
    }
    out
}

/// The sections of a stream whose head starts at `lead` and tells no more than where INFO lies.
fn sections_behind_info(bytes: &[u8], lead: usize) -> Vec<Section> {
    let head = cstm::head(&bytes[lead..]);
    let (info, end) = head.map_or((bytes.len(), bytes.len()), |h| {
        (lead + h.info.0, lead + h.info.0 + h.info.1)
    });
    let data = if bytes.get(end..end + 4) == Some(b"DATA") {
        "DATA"
    } else {
        "Samples"
    };
    [
        ("Checksum", 0, lead),
        ("Header", lead, info),
        ("INFO", info, end),
        (data, end, bytes.len()),
    ]
    .into_iter()
    .filter(|&(_, from, to)| to > from)
    .map(|(name, from, to)| Section {
        name: name.into(),
        offset: from,
        size: to - from,
    })
    .collect()
}

pub(crate) fn codec_name(codec: u8) -> String {
    match codec {
        0 => "PCM8",
        1 => "PCM16",
        3 => "IMA-ADPCM",
        _ => "DSP-ADPCM",
    }
    .into()
}

/// The DSP-ADPCM info at `at`.
fn adpcm_at(b: &[u8], at: usize) -> Option<AdpcmChannel> {
    let r = Reader::new("DSP-ADPCM info", b);
    let mut coefs = [0i16; 16];
    for (k, c) in coefs.iter_mut().enumerate() {
        *c = r.i16(at + 2 * k).ok()?;
    }
    let (u, i) = (|o| r.u16(at + o).ok(), |o| r.i16(at + o).ok());
    Some(AdpcmChannel {
        coefs,
        pred_scale: u(0x20)?,
        hist: (i(0x22)?, i(0x24)?),
        loop_pred_scale: u(0x26)?,
        loop_hist: (i(0x28)?, i(0x2A)?),
    })
}

/// Every channel's DSP-ADPCM info at `offsets`, or none at all when one does not read (so the
/// list's indices always match the channels).
fn adpcm_all(b: &[u8], offsets: impl Iterator<Item = Option<usize>>) -> Vec<AdpcmChannel> {
    offsets
        .map(|d| adpcm_at(b, d?))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

/// The layout and DSP-ADPCM state of a stream (CSTM) or a wave (CWAV); `None` for anything
/// else or a file that does not read. A stream's seek entries are those its SEEK block holds,
/// at most one per block.
pub fn stream_facts(bytes: &[u8]) -> Option<StreamFacts> {
    let stored_seek = !golf::is(bytes);
    let bytes: &[u8] = &golf::plain(bytes).ok()?;
    match bytes.get(..4)? {
        b"CSTM" => {
            let l = cstm::layout(bytes).ok()?;
            let s = &l.stream;
            let adpcm = if s.codec == 2 {
                adpcm_all(bytes, l.dsp.iter().copied())
            } else {
                Vec::new()
            };
            // a stream in IMA-ADPCM names a SEEK block it does not have, as Mario Golf's do
            let seek = table(bytes)
                .filter(|_| s.codec != 3 && stored_seek)
                .and_then(|(_, e)| e.into_iter().find(|&(k, _, _)| k == 0x4001))
                .map_or(0, |(_, _, size)| size.saturating_sub(8) / (4 * s.channels));
            Some(StreamFacts {
                codec: codec_name(s.codec),
                channels: s.channels,
                rate: s.rate,
                samples: s.samples,
                loop_range: s.looping.then_some((s.loop_start, s.samples)),
                block_size: u32::try_from(l.block_size).ok()?,
                blocks: u32::try_from(l.blocks).ok()?,
                last_block: u32::try_from(l.last_size).ok()?,
                seek_entries: u32::try_from(seek.min(l.blocks)).ok()?,
                adpcm,
                read_only: cstm::read_only(&l),
            })
        }
        b"CWAV" => {
            let (w, channels) = cwav::layout(bytes).ok()?;
            let adpcm = if w.codec == 2 {
                adpcm_all(bytes, channels.iter().map(|c| c.dsp))
            } else {
                Vec::new()
            };
            Some(StreamFacts {
                codec: codec_name(w.codec),
                channels: w.channels,
                rate: w.rate,
                samples: w.samples,
                loop_range: w.looping.then_some((w.loop_start, w.samples)),
                block_size: 0,
                blocks: 0,
                last_block: 0,
                seek_entries: 0,
                adpcm,
                read_only: None,
            })
        }
        _ => None,
    }
}

/// The raw entries of a stream's region table (REGN, block kind 0x4003), as the stream info
/// describes it: the region count in its fourth byte, the entry size at 0x38 and a reference to
/// the first entry at 0x3C (from the REGN block + 8; when null, the entries start at + 0x20).
/// `None` when the file is not a readable stream or has no REGN block, as 3DS streams normally
/// do not; entries past the end are left out.
pub fn regions(bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    if bytes.get(..4)? != b"CSTM" {
        return None;
    }
    let (_, entries) = table(bytes)?;
    let &(_, regn, _) = entries.iter().find(|&&(k, _, _)| k == 0x4003)?;
    let l = cstm::layout(bytes).ok()?;
    let r = Reader::new("BCSTM", bytes);
    if r.get::<4>(regn).ok()? != *b"REGN" {
        return None;
    }
    let si = l.stream_info;
    let count = usize::from(r.u8(si + 3).ok()?);
    let size = match r.u16(si + 0x38).ok()? {
        0 => 0x100,
        s => usize::from(s),
    };
    let first = match r.reference(si + 0x3C, regn + 8).ok()? {
        Some((_, at)) => at,
        None => regn + 0x20,
    };
    Some(
        (0..count)
            .map_while(|i| {
                let at = first.checked_add(i * size)?;
                bytes.get(at..at.checked_add(size)?).map(<[u8]>::to_vec)
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, ArchiveSpec, tone};

    fn wave(looping: Option<(usize, usize)>) -> Vec<u8> {
        cwav::write(
            0x0201_0000,
            16_000,
            &[tone(3000, 16_000, 300.0, 9000.0)],
            looping,
        )
        .unwrap()
    }

    fn stream() -> Vec<u8> {
        let pcm = vec![
            tone(30_000, 32_000, 440.0, 9000.0),
            tone(30_000, 32_000, 660.0, 7000.0),
        ];
        testing::cstm_bytes(&pcm, 32_000, None, Some(14_336))
    }

    fn names(s: &[Section]) -> Vec<&str> {
        s.iter().map(|s| s.name.as_str()).collect()
    }

    /// The sections are in order, inside the file and do not overlap.
    fn well_formed(s: &[Section], len: usize) {
        let mut end = 0;
        for x in s {
            assert!(x.offset >= end && x.offset + x.size <= len, "{s:?}");
            end = x.offset + x.size;
        }
    }

    /// The head of a song names blocks the file does not have.
    #[test]
    fn a_song_lists_its_samples_and_no_blocks() {
        let pcm = vec![tone(300_000, 22_050, 440.0, 9000.0); 2];
        let song = testing::cstm_ima_bytes(&pcm, 22_050, Some(2048));
        let s = sections(&song);
        assert_eq!(names(&s), ["Header", "INFO", "Samples"]);
        well_formed(&s, song.len());
        assert_eq!(s.iter().map(|s| s.size).sum::<usize>(), song.len());
        assert_eq!(stream_facts(&song).unwrap().read_only, None);
        let r = with_regn(&stream(), 1);
        let why = stream_facts(&r).unwrap().read_only;
        assert_eq!(why.as_deref(), Some("marks regions"));
    }

    #[test]
    fn a_mario_golf_stream_shows_what_its_file_holds() {
        let pcm = vec![tone(30_000, 22_050, 440.0, 9000.0); 2];
        let song = golf::wrapped(&testing::cstm_ima_bytes(&pcm, 22_050, None)).unwrap();
        let short = golf::wrapped(&testing::cstm_bytes(&pcm[..1], 22_050, None, None)).unwrap();
        for (b, last, codec, blocks) in [
            (song, "Samples", "IMA-ADPCM", 2),
            (short, "DATA", "DSP-ADPCM", 3),
        ] {
            let s = sections(&b);
            assert_eq!(names(&s), ["Checksum", "Header", "INFO", last]);
            well_formed(&s, b.len());
            assert_eq!(s.iter().map(|s| s.size).sum::<usize>(), b.len());
            let f = stream_facts(&b).unwrap();
            assert_eq!(
                (f.codec.as_str(), f.blocks, f.seek_entries),
                (codec, blocks, 0)
            );
            assert_eq!(f.adpcm.len(), usize::from(codec == "DSP-ADPCM"));
            assert!(stream_facts(&b[..b.len() - 9]).is_none());
        }
    }

    #[test]
    fn levels_of_known_signal() {
        let l = levels(&[16384, -16384, 16384, -16384]);
        assert_eq!(l.peak, 16384);
        assert!((l.rms - 16384.0).abs() < 1e-3);
        assert!((l.peak_db + 6.0206).abs() < 1e-3, "{}", l.peak_db);
        assert!((l.rms_db + 6.0206).abs() < 1e-3);
        // a full-scale sine: RMS 3 dB under its peak
        let sine = tone(16_000, 16_000, 100.0, 32767.0);
        let l = levels(&sine);
        assert!((l.peak_db - l.rms_db - 3.0103).abs() < 0.01);
        // the most negative sample counts as full scale
        assert_eq!(levels(&[i16::MIN, 0]).peak, i16::MAX);
        for silent in [&[][..], &[0, 0][..]] {
            let l = levels(silent);
            assert_eq!((l.peak, l.rms), (0, 0.0));
            assert_eq!(
                (l.peak_db, l.rms_db),
                (f32::NEG_INFINITY, f32::NEG_INFINITY)
            );
        }
    }

    #[test]
    fn sections_of_cstm_cwav_csar_cwar() {
        let s = stream();
        let got = sections(&s);
        assert_eq!(names(&got), ["Header", "INFO", "SEEK", "DATA"]);
        assert_eq!((got[0].offset, got[0].size), (0, 0x40));
        assert_eq!(got[3].offset + got[3].size, s.len());
        well_formed(&got, s.len());

        let w = wave(None);
        let got = sections(&w);
        assert_eq!(names(&got), ["Header", "INFO", "DATA"]);
        assert_eq!(got[2].offset + got[2].size, w.len());
        well_formed(&got, w.len());

        let warc = testing::cwar_bytes(&[w.clone(), wave(Some((0, 2000)))]);
        let got = sections(&warc);
        assert_eq!(names(&got), ["Header", "INFO", "FILE"]);
        well_formed(&got, warc.len());

        let csar = testing::csar_bytes(&ArchiveSpec {
            wave_archives: vec![warc.clone(), warc],
            extra_sounds: 0,
        });
        let got = sections(&csar);
        assert_eq!(names(&got), ["Header", "STRG", "INFO", "FILE"]);
        well_formed(&got, csar.len());

        // anything else is one block
        let other = b"not audio at all".to_vec();
        assert_eq!(
            sections(&other),
            [Section {
                name: "File".into(),
                offset: 0,
                size: other.len()
            }]
        );
        assert_eq!(
            sections(&[]),
            [Section {
                name: "File".into(),
                offset: 0,
                size: 0
            }]
        );
    }

    #[test]
    fn stream_facts_of_a_looping_adpcm_stream() {
        let s = stream();
        let st = cstm::read(&s).unwrap();
        let f = stream_facts(&s).unwrap();
        assert_eq!(f.codec, "DSP-ADPCM");
        assert_eq!((f.channels, f.rate, f.samples), (2, 32_000, st.samples));
        assert!(st.looping);
        assert_eq!(f.loop_range, Some((st.loop_start, st.samples)));
        let blocks = st.samples.div_ceil(14_336);
        assert_eq!(
            (f.block_size, f.blocks, f.seek_entries),
            (0x2000, blocks, blocks)
        );
        let last = st.samples - (blocks - 1) * 14_336;
        assert_eq!(
            f.last_block as usize,
            crate::dsp::bytes_needed(last as usize + 128)
        );
        assert_eq!(f.adpcm.len(), 2);
        let l = cstm::layout(&s).unwrap();
        for (c, a) in f.adpcm.iter().enumerate() {
            assert_ne!(a.coefs, [0; 16]);
            // the start predictor/scale is the first frame's header
            assert_eq!(a.pred_scale, u16::from(s[l.data + c * 0x2000]));
            assert_eq!(a.hist, (0, 0));
        }

        // a wave: no blocks; looping or not
        let f = stream_facts(&wave(None)).unwrap();
        assert_eq!(
            (f.channels, f.rate, f.samples, f.loop_range),
            (1, 16_000, 3000, None)
        );
        assert_eq!(
            (f.block_size, f.blocks, f.last_block, f.seek_entries),
            (0, 0, 0, 0)
        );
        assert_eq!(f.adpcm.len(), 1);
        let f = stream_facts(&wave(Some((896, 2000)))).unwrap();
        assert_eq!(f.loop_range, Some((896, 2000)));

        assert_eq!(stream_facts(b"CSTM garbage"), None);
        assert_eq!(stream_facts(&testing::cwar_bytes(&[wave(None)])), None);
    }

    /// `s` with a REGN block of `count` entries of 0x100 bytes (entry `i` filled with `i`).
    fn with_regn(s: &[u8], count: u8) -> Vec<u8> {
        // make room for a fourth section entry: move every block 0x20 later
        let mut out = s[..0x40].to_vec();
        out.resize(0x60, 0);
        out.extend_from_slice(&s[0x40..]);
        for i in 0..3 {
            let at = 0x14 + 12 * i + 4;
            let v = u32::from_le_bytes(out[at..at + 4].try_into().unwrap()) + 0x20;
            out[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        out[0x06..0x08].copy_from_slice(&0x60u16.to_le_bytes());
        out[0x10] = 4;
        let regn_at = out.len();
        let size = 0x20 + 0x100 * usize::from(count);
        let mut entry = vec![0u8; 12];
        entry[..2].copy_from_slice(&0x4003u16.to_le_bytes());
        entry[4..8].copy_from_slice(&(regn_at as u32).to_le_bytes());
        entry[8..12].copy_from_slice(&(size as u32).to_le_bytes());
        out[0x38..0x44].copy_from_slice(&entry);
        out.extend_from_slice(b"REGN");
        out.extend_from_slice(&(size as u32).to_le_bytes());
        out.resize(regn_at + 0x20, 0);
        for i in 0..count {
            out.extend(std::iter::repeat_n(i, 0x100));
        }
        let si = cstm::layout(&out).unwrap().stream_info;
        out[si + 3] = count;
        let total = out.len() as u32;
        out[0x0C..0x10].copy_from_slice(&total.to_le_bytes());
        out
    }

    #[test]
    fn an_unreadable_adpcm_info_empties_the_list() {
        let w = wave(None);
        let (_, channels) = cwav::layout(&w).unwrap();
        let d = channels[0].dsp.unwrap();
        assert_eq!(adpcm_all(&w, [Some(d)].into_iter()).len(), 1);
        for bad in [[Some(d), None], [Some(d), Some(w.len() - 0x10)]] {
            assert!(adpcm_all(&w, bad.into_iter()).is_empty());
        }
    }

    #[test]
    fn no_regions_without_regn() {
        assert_eq!(regions(&stream()), None);
        assert_eq!(regions(&wave(None)), None);
        assert_eq!(regions(b"garbage"), None);
        // with one, its raw entries
        let r = with_regn(&stream(), 2);
        assert_eq!(
            names(&sections(&r)),
            ["Header", "INFO", "SEEK", "DATA", "REGN"]
        );
        assert!(stream_facts(&r).is_some());
        let got = regions(&r).unwrap();
        assert_eq!(got, [vec![0u8; 0x100], vec![1u8; 0x100]]);
        assert_eq!(regions(&with_regn(&stream(), 0)), Some(vec![]));
    }

    #[test]
    fn every_prefix_and_mutation_is_safe() {
        let w = wave(Some((14, 2000)));
        let warc = testing::cwar_bytes(std::slice::from_ref(&w));
        let csar = testing::csar_bytes(&ArchiveSpec {
            wave_archives: vec![warc.clone(), warc.clone()],
            extra_sounds: 0,
        });
        let regn = with_regn(&stream(), 1);
        for file in [stream(), w, warc, csar, regn] {
            for n in 0..=file.len() {
                let p = &file[..n];
                well_formed(&sections(p), n);
                let _ = stream_facts(p);
                let _ = regions(p);
            }
            let end = file.len().min(0x400);
            let bad = testing::panics_on_mutations(&file, 0..end, |m| {
                let _ = sections(m);
                let _ = stream_facts(m);
                let _ = regions(m);
            });
            assert!(bad.is_empty(), "{bad:?}");
        }
    }
}
