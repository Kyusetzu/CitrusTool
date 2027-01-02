//! ACB: CRI's cue sheet, an `@UTF` table ([`citrustool_archive::utf`]) naming cues and their waves.
//!
//! What CitrusTool uses (Mario & Sonic, 1,784 cue sheets):
//! - `WaveformTable`: one row per wave, `EncodeType` (0 ADX, 2 HCA, 9 CWAV), `Streaming`, and the
//!   wave's ID in its bank: `MemoryAwbId`/`StreamAwbId`, or `Id` in older sheets.
//! - `CueNameTable` (`CueName`, `CueIndex`) → `CueTable` (`ReferenceType`, `ReferenceIndex`): a
//!   cue plays a waveform (1) or a synth (2), whose `ReferenceItems` lists (type, index) pairs.
//! - `AwbFile`: the waves kept in memory, a wave bank (`AFS2`) or an ID-mode CPK of waves.
//! - `StreamAwbAfs2Header`: a table whose `Header` holds the first bytes of the streamed bank beside
//!   the sheet; `StreamAwbHash` (`Name`, `Hash`): the MD5 of that whole bank.

use std::collections::BTreeMap;
use std::collections::HashSet;
use std::ops::Range;

use citrustool_archive::utf::{self, Table};
use md5::Digest;

use crate::AudioError;

const WHAT: &str = "ACB";

/// Where the data pool's entries are aligned when the memory bank grows.
const ALIGN: usize = 32;

/// One wave of the sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaveRow {
    /// 0 ADX, 2 HCA, 9 CWAV (3DS).
    pub encode: u8,
    pub streaming: bool,
    /// The wave's ID in its bank.
    pub id: u32,
}

/// The waves kept in the sheet itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Memory {
    Awb(Range<usize>),
    Cpk(Range<usize>),
}

/// A cue sheet's facts, with places in its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Acb {
    pub waves: Vec<WaveRow>,
    /// Waveform row → the cue's name ("name", "name #2" for a cue's second wave).
    pub names: BTreeMap<usize, String>,
    pub memory: Option<Memory>,
    /// The streamed bank's first bytes, as kept here.
    pub stream_header: Option<Range<usize>>,
    /// The 16-byte MD5 cells of the streamed bank.
    pub stream_hashes: Vec<Range<usize>>,
}

fn bad(why: impl Into<String>) -> AudioError {
    AudioError::format(WHAT, why)
}

/// Whether `head` starts as a cue sheet (an `@UTF` table, not a wave bank).
pub fn is_acb(head: &[u8]) -> bool {
    head.starts_with(b"@UTF")
}

/// The nested table in the data cell `name` (row 0) of `t` over `b`, with its place in `b`.
fn nested(t: &Table, b: &[u8], name: &str) -> Option<(Range<usize>, Table)> {
    let r = t.data(b, 0, name).filter(|r| !r.is_empty())?;
    let inner = utf::read(&b[r.clone()]).ok()?;
    Some((r, inner))
}

/// The cue sheet `b`.
pub fn read(b: &[u8]) -> Result<Acb, AudioError> {
    let t = utf::read(b).map_err(|e| bad(e.to_string()))?;
    let mut waves = Vec::new();
    if let Some((r, w)) = nested(&t, b, "WaveformTable") {
        let wb = &b[r];
        for row in 0..w.rows as usize {
            let streaming = w.uint(wb, row, "Streaming").unwrap_or(0) != 0;
            let id = if streaming {
                w.uint(wb, row, "StreamAwbId")
            } else {
                w.uint(wb, row, "MemoryAwbId")
            }
            .or_else(|| w.uint(wb, row, "Id"))
            .ok_or_else(|| bad("a waveform without an ID"))?;
            waves.push(WaveRow {
                encode: w.uint(wb, row, "EncodeType").unwrap_or(0xFF) as u8,
                streaming,
                id: id as u32,
            });
        }
    }
    let names = names(&t, b, waves.len());
    let memory = t.data(b, 0, "AwbFile").filter(|r| !r.is_empty()).map(|r| {
        if b[r.clone()].starts_with(b"AFS2") {
            Memory::Awb(r)
        } else {
            Memory::Cpk(r)
        }
    });
    // the first bytes in a `Header` table, or (older sheets) as they are
    let stream_header = match t
        .data(b, 0, "StreamAwbAfs2Header")
        .filter(|r| !r.is_empty())
    {
        Some(r) if b[r.clone()].starts_with(b"AFS2") => Some(r),
        Some(r) => utf::read(&b[r.clone()]).ok().and_then(|h| {
            let inner = h.data(&b[r.clone()], 0, "Header")?;
            Some(r.start + inner.start..r.start + inner.end)
        }),
        None => None,
    };
    let mut stream_hashes = Vec::new();
    if let Some((r, h)) = nested(&t, b, "StreamAwbHash") {
        for row in 0..h.rows as usize {
            if let Some(cell) = h.data(&b[r.clone()], row, "Hash").filter(|c| c.len() == 16) {
                stream_hashes.push(r.start + cell.start..r.start + cell.end);
            }
        }
    }
    Ok(Acb {
        waves,
        names,
        memory,
        stream_header,
        stream_hashes,
    })
}

/// How deep a cue's references are followed (synths in synths, sequences of synths).
const DEPTH: u32 = 8;

/// The tables a cue's references go through, read once.
struct Refs<'a> {
    b: &'a [u8],
    synth: Option<(Range<usize>, Table)>,
    sequence: Option<(Range<usize>, Table)>,
    track: Option<(Range<usize>, Table)>,
    events: Option<(Range<usize>, Table)>,
}

impl Refs<'_> {
    /// The waveform rows reference `(kind, index)` plays: 1 a waveform, 2 a synth (its
    /// `ReferenceItems`), 3 a sequence (its tracks' note-on commands). A synth or sequence is
    /// followed once per cue (`seen`), so one that plays itself ends.
    fn waves(
        &self,
        kind: u64,
        index: usize,
        depth: u32,
        seen: &mut HashSet<(u64, usize)>,
        out: &mut Vec<usize>,
    ) {
        if depth > DEPTH || (kind != 1 && !seen.insert((kind, index))) {
            return;
        }
        match kind {
            1 => out.push(index),
            2 => {
                let Some((r, t)) = &self.synth else { return };
                let b = &self.b[r.clone()];
                let Some(items) = t.data(b, index, "ReferenceItems") else {
                    return;
                };
                for p in b[items].chunks_exact(4) {
                    let (k, i) = (
                        u16::from_be_bytes([p[0], p[1]]),
                        u16::from_be_bytes([p[2], p[3]]),
                    );
                    self.waves(u64::from(k), usize::from(i), depth + 1, seen, out);
                }
            }
            3 => {
                let (Some((sr, st)), Some((tr, tt)), Some((er, et))) =
                    (&self.sequence, &self.track, &self.events)
                else {
                    return;
                };
                let sb = &self.b[sr.clone()];
                let Some(tracks) = st.data(sb, index, "TrackIndex") else {
                    return;
                };
                for p in sb[tracks].chunks_exact(2) {
                    let track = usize::from(u16::from_be_bytes([p[0], p[1]]));
                    let tb = &self.b[tr.clone()];
                    let Some(event) = tt.uint(tb, track, "EventIndex") else {
                        continue;
                    };
                    let eb = &self.b[er.clone()];
                    let Some(cmd) = et.data(eb, event as usize, "Command") else {
                        continue;
                    };
                    for (k, i) in note_ons(&eb[cmd]) {
                        self.waves(u64::from(k), usize::from(i), depth + 1, seen, out);
                    }
                }
            }
            _ => {}
        }
    }
}

/// The (type, index) references of the note-on commands (2000 and 2003) in a command list: each
/// command a u16 code, a u8 size and that many bytes.
fn note_ons(cmd: &[u8]) -> Vec<(u16, u16)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 3 <= cmd.len() {
        let code = u16::from_be_bytes([cmd[at], cmd[at + 1]]);
        let size = usize::from(cmd[at + 2]);
        let Some(data) = cmd.get(at + 3..at + 3 + size) else {
            break;
        };
        if matches!(code, 2000 | 2003) && size >= 4 {
            out.push((
                u16::from_be_bytes([data[0], data[1]]),
                u16::from_be_bytes([data[2], data[3]]),
            ));
        }
        at += 3 + size;
    }
    out
}

/// Waveform row → cue name, through what each named cue plays.
fn names(t: &Table, b: &[u8], waves: usize) -> BTreeMap<usize, String> {
    let mut out = BTreeMap::new();
    let (Some((nr, n)), Some((cr, c))) = (nested(t, b, "CueNameTable"), nested(t, b, "CueTable"))
    else {
        return out;
    };
    let refs = Refs {
        b,
        synth: nested(t, b, "SynthTable"),
        sequence: nested(t, b, "SequenceTable"),
        track: nested(t, b, "TrackTable"),
        events: nested(t, b, "TrackEventTable").or_else(|| nested(t, b, "CommandTable")),
    };
    let (nb, cb) = (&b[nr], &b[cr]);
    for row in 0..n.rows as usize {
        let Some(utf::Value::Str(name)) = n.get(nb, row, "CueName") else {
            continue;
        };
        let Some(cue) = n.uint(nb, row, "CueIndex").map(|v| v as usize) else {
            continue;
        };
        let (Some(kind), Some(index)) = (
            c.uint(cb, cue, "ReferenceType"),
            c.uint(cb, cue, "ReferenceIndex").map(|v| v as usize),
        ) else {
            continue;
        };
        let mut rows = Vec::new();
        refs.waves(kind, index, 0, &mut HashSet::new(), &mut rows);
        let mut once = HashSet::new();
        rows.retain(|&w| once.insert(w));
        for (k, w) in rows.into_iter().filter(|&w| w < waves).enumerate() {
            let named = if k == 0 {
                name.clone()
            } else {
                format!("{name} #{}", k + 1)
            };
            out.entry(w).or_insert(named);
        }
    }
    out
}

impl Acb {
    /// The name of the wave with ID `id` in the memory (`streaming` false) or streamed bank.
    pub fn name_of(&self, id: u32, streaming: bool) -> Option<&str> {
        let row = self
            .waves
            .iter()
            .position(|w| w.id == id && w.streaming == streaming)?;
        self.names.get(&row).map(String::as_str)
    }

    /// Whether `awb` is this sheet's streamed bank: by its MD5 where the sheet keeps one, else by
    /// the first bytes it keeps.
    pub fn pairs(&self, b: &[u8], awb: &[u8]) -> bool {
        if !self.stream_hashes.is_empty() {
            let md5 = md5::Md5::digest(awb);
            return self.stream_hashes.iter().any(|r| b[r.clone()] == md5[..]);
        }
        self.stream_header
            .as_ref()
            .is_some_and(|r| !r.is_empty() && awb.starts_with(&b[r.clone()]))
    }
}

/// The sheet `b` with its memory waves `new` (a bank or a CPK of waves, as before) in place of
/// the old ones; the data after them moves ([`utf::splice_data`]).
pub fn with_memory(b: &[u8], new: &[u8]) -> Result<Vec<u8>, AudioError> {
    if read(b)?.memory.is_none() {
        return Err(bad("the sheet keeps no waves of its own"));
    }
    utf::splice_data(b, 0, "AwbFile", new, ALIGN).map_err(|e| bad(e.to_string()))
}

/// The sheet `b` following its streamed bank from `old` to `new`: the kept first bytes and the
/// MD5 rewritten in place (both keep their length). Refused when `old` is not its bank.
pub fn with_stream(b: &[u8], old: &[u8], new: &[u8]) -> Result<Vec<u8>, AudioError> {
    let acb = read(b)?;
    if !acb.pairs(b, old) {
        return Err(bad("the wave bank is not this sheet's"));
    }
    // which bank a waveform row streams from is its port; one bank per sheet is all we write
    if acb.stream_hashes.len() > 1 {
        return Err(AudioError::Unsupported(
            "a cue sheet that streams from more than one wave bank".into(),
        ));
    }
    let mut out = b.to_vec();
    if let Some(r) = acb.stream_header {
        let copy = new
            .get(..r.len())
            .ok_or_else(|| bad("the new wave bank is shorter than its kept header"))?;
        out[r].copy_from_slice(copy);
    }
    let (was, now) = (md5::Md5::digest(old), md5::Md5::digest(new));
    for r in acb.stream_hashes {
        if b[r.clone()] == was[..] {
            out[r].copy_from_slice(&now);
        }
    }
    Ok(out)
}

/// Writes `v` into `name` of `row`, or leaves it when it holds `v` already (a constant shared by
/// all rows may hold it); refused when it cannot be written and differs. `what` names it to the
/// user.
fn set(
    t: &Table,
    b: &mut [u8],
    row: usize,
    (name, what): (&str, &str),
    v: u64,
) -> Result<(), AudioError> {
    match t.uint(b, row, name) {
        None => Ok(()),
        Some(now) if now == v => Ok(()),
        Some(now) => t.set_uint(b, row, name, v).map_err(|e| {
            let shared = t.per_row(name).is_none() && t.rows > 1;
            match shared {
                true => AudioError::Audio(format!(
                    "the cue sheet keeps one {what} for all its sounds, {now} samples: this one \
                     would need {v}"
                )),
                false => bad(e.to_string()),
            }
        }),
    }
}

/// `LoopFlag` of a row whose wave plays once, and of one whose wave loops: all 33,000 rows of the
/// games seen agree with the loops of their waves.
const ONCE: u64 = 1;
const LOOPED: u64 = 2;

/// Says in `LoopFlag` of `row` whether its wave loops. A sheet may keep one value for all its
/// rows: refused when that says otherwise.
fn set_loop_flag(t: &Table, b: &mut [u8], row: usize, looped: bool) -> Result<(), AudioError> {
    let Some(flag) = t.uint(b, row, "LoopFlag") else {
        return Ok(());
    };
    if flag != 0 && (flag == LOOPED) == looped {
        return Ok(());
    }
    let set = t.set_uint(b, row, "LoopFlag", if looped { LOOPED } else { ONCE });
    match (flag, looped) {
        // not seen in games; earlier versions of this tool wrote it for "plays once"
        (0, false) => Ok(()),
        (_, true) => set.map_err(|_| {
            AudioError::Audio(
                "the cue sheet says once for all its sounds that they do not loop: give this one \
                 no loop"
                    .into(),
            )
        }),
        (_, false) => set.map_err(|_| {
            AudioError::Audio(
                "the cue sheet says once for all its sounds that they loop: give this one a loop"
                    .into(),
            )
        }),
    }
}

/// The waveform rows of `acb` that play wave `id`.
fn rows_of(acb: &Acb, id: u32, streaming: bool) -> impl Iterator<Item = (usize, &WaveRow)> {
    let plays = move |(_, x): &(usize, &WaveRow)| x.id == id && x.streaming == streaming;
    acb.waves.iter().enumerate().filter(plays)
}

/// The sheet `b` with the facts of the waveform rows playing wave `id` of its memory (`streaming`
/// false) or streamed bank: their `NumSamples`, `LoopFlag`, and the loop of the
/// `WaveformExtensionDataTable` row their `ExtensionData` points at (end exclusive). In place.
pub fn with_wave_facts(
    b: &[u8],
    id: u32,
    streaming: bool,
    samples: u32,
    looping: Option<(u32, u32)>,
) -> Result<Vec<u8>, AudioError> {
    let acb = read(b)?;
    let t = utf::read(b).map_err(|e| bad(e.to_string()))?;
    let mut out = b.to_vec();
    let Some((wr, w)) = nested(&t, b, "WaveformTable") else {
        return Ok(out);
    };
    let ext = nested(&t, b, "WaveformExtensionDataTable");
    for (row, _) in rows_of(&acb, id, streaming) {
        let wb = &mut out[wr.clone()];
        set(&w, wb, row, ("NumSamples", "length"), u64::from(samples))?;
        set_loop_flag(&w, wb, row, looping.is_some())?;
        let (Some(at), Some((er, e)), Some((s, end))) = (
            w.integer("ExtensionData")
                .and_then(|_| w.uint(wb, row, "ExtensionData")),
            ext.as_ref(),
            looping,
        ) else {
            continue;
        };
        if at as u32 >= e.rows {
            continue;
        }
        let (eb, at) = (&mut out[er.clone()], at as usize);
        set(e, eb, at, ("LoopStart", "loop start"), u64::from(s))?;
        set(e, eb, at, ("LoopEnd", "loop end"), u64::from(end))?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{AcbSpec, acb_bytes, awb_bytes};

    fn spec() -> AcbSpec {
        AcbSpec {
            waves: vec![(2, false, 0), (2, false, 1), (0, true, 0)],
            cues: vec![("jump", 1, 0), ("music", 1, 2), ("combo", 2, 0)],
            synths: vec![vec![(1, 1), (1, 0)]],
            memory: Some(awb_bytes(&[b"m0", b"m1"], 32, 4)),
            stream: Some(awb_bytes(&[b"stream wave"], 32, 4)),
            ..AcbSpec::default()
        }
    }

    #[test]
    fn acb_names_waves_through_synths_and_sequences() {
        let s = AcbSpec {
            waves: vec![(2, false, 0), (2, false, 1), (2, false, 2)],
            // a synth of a synth; a sequence whose track plays a synth and a waveform
            cues: vec![("deep", 2, 0), ("song", 3, 0)],
            synths: vec![vec![(2, 1)], vec![(1, 0)], vec![(1, 1)]],
            sequences: vec![vec![0]],
            tracks: vec![vec![(2, 2), (1, 2)]],
            ..AcbSpec::default()
        };
        let acb = read(&acb_bytes(&s)).unwrap();
        assert_eq!(acb.name_of(0, false), Some("deep"));
        assert_eq!(acb.name_of(1, false), Some("song"));
        assert_eq!(acb.name_of(2, false), Some("song #2"));
    }

    #[test]
    fn acb_with_two_streamed_banks_is_not_written() {
        let one = awb_bytes(&[b"wave one"], 32, 4);
        let two = awb_bytes(&[b"wave two"], 32, 4);
        let s = AcbSpec {
            waves: vec![(2, true, 0)],
            stream: Some(one.clone()),
            second_stream: Some(two),
            ..AcbSpec::default()
        };
        let b = acb_bytes(&s);
        assert!(read(&b).unwrap().pairs(&b, &one));
        let err = with_stream(&b, &one, &awb_bytes(&[b"new"], 32, 4)).unwrap_err();
        assert!(err.to_string().contains("more than one wave bank"), "{err}");
    }

    #[test]
    fn acb_names_stop_at_a_synth_that_plays_itself() {
        // a synth listing itself many times, then its waves out of order and twice
        let mut items = vec![(2, 0); 40];
        items.extend([(1, 1), (1, 0), (1, 1)]);
        let s = AcbSpec {
            waves: vec![(2, false, 0), (2, false, 1)],
            cues: vec![("loop", 2, 0)],
            synths: vec![items],
            ..AcbSpec::default()
        };
        let acb = read(&acb_bytes(&s)).unwrap();
        assert_eq!(acb.name_of(1, false), Some("loop"));
        assert_eq!(acb.name_of(0, false), Some("loop #2"));
    }

    #[test]
    fn acb_loop_flag_is_written_as_games_do() {
        let waves = vec![(2, false, 0), (2, false, 1)];
        let flag = |b: &[u8], row: usize| {
            let t = utf::read(b).unwrap();
            let (r, w) = nested(&t, b, "WaveformTable").unwrap();
            w.uint(&b[r], row, "LoopFlag").unwrap()
        };
        let each = acb_bytes(&AcbSpec {
            waves: waves.clone(),
            loop_flags: vec![1, 2],
            ..AcbSpec::default()
        });
        let once = with_wave_facts(&each, 1, false, 5, None).unwrap();
        assert_eq!((flag(&once, 0), flag(&once, 1)), (1, 1));
        let looped = with_wave_facts(&each, 0, false, 5, Some((1, 5))).unwrap();
        assert_eq!((flag(&looped, 0), flag(&looped, 1)), (2, 2));
        // one value for all: the same loop goes in, another is refused with what to do
        for (all, looping) in [(1, None), (2, Some((1, 5)))] {
            let b = acb_bytes(&AcbSpec {
                waves: waves.clone(),
                loop_flags: vec![all; 2],
                one_loop_flag: true,
                ..AcbSpec::default()
            });
            let out = with_wave_facts(&b, 0, false, 5, looping).unwrap();
            assert_eq!(flag(&out, 0), u64::from(all));
            let other = looping.is_none().then_some((1, 5));
            let err = with_wave_facts(&b, 0, false, 5, other).unwrap_err();
            assert!(err.to_string().contains("for all its sounds"), "{err}");
        }
        // a 0 that an earlier version wrote is put right
        let old = acb_bytes(&AcbSpec {
            waves,
            loop_flags: vec![0, 0],
            ..AcbSpec::default()
        });
        assert_eq!(
            flag(&with_wave_facts(&old, 0, false, 5, None).unwrap(), 0),
            1
        );
    }

    #[test]
    fn acb_wave_facts_follow_a_new_wave() {
        let s = AcbSpec {
            waves: vec![(2, false, 0), (2, true, 0), (2, false, 1)],
            ext_loops: true,
            ..AcbSpec::default()
        };
        let b = acb_bytes(&s);
        let out = with_wave_facts(&b, 0, true, 4321, Some((10, 4000))).unwrap();
        assert_eq!(out.len(), b.len());
        let t = utf::read(&out).unwrap();
        let (wr, w) = nested(&t, &out, "WaveformTable").unwrap();
        let (er, e) = nested(&t, &out, "WaveformExtensionDataTable").unwrap();
        let wb = &out[wr];
        let eb = &out[er];
        assert_eq!(w.uint(wb, 1, "NumSamples"), Some(4321));
        assert_eq!(w.uint(wb, 1, "LoopFlag"), Some(2));
        assert_eq!(
            (e.uint(eb, 1, "LoopStart"), e.uint(eb, 1, "LoopEnd")),
            (Some(10), Some(4000))
        );
        // the other rows stay
        assert_eq!(
            (w.uint(wb, 0, "NumSamples"), w.uint(wb, 2, "NumSamples")),
            (Some(1000), Some(1000))
        );
        assert_eq!(e.uint(eb, 0, "LoopEnd"), Some(0));
    }

    #[test]
    fn acb_with_a_raw_stream_header_pairs_by_it() {
        let s = AcbSpec {
            waves: vec![(2, true, 0)],
            stream: Some(awb_bytes(&[b"stream wave"], 32, 4)),
            raw_stream_header: true,
            ..AcbSpec::default()
        };
        let b = acb_bytes(&s);
        let old = s.stream.unwrap();
        let acb = read(&b).unwrap();
        assert!(acb.stream_hashes.is_empty());
        assert!(acb.pairs(&b, &old));
        let new = crate::awb::replace(&old, &BTreeMap::from([(0, vec![1u8; 99])])).unwrap();
        let out = with_stream(&b, &old, &new).unwrap();
        assert!(read(&out).unwrap().pairs(&out, &new));
    }

    #[test]
    fn acb_names_waves_through_cues() {
        let b = acb_bytes(&spec());
        let acb = read(&b).unwrap();
        assert_eq!(acb.waves.len(), 3);
        assert_eq!(
            acb.waves[2],
            WaveRow {
                encode: 0,
                streaming: true,
                id: 0
            }
        );
        assert_eq!(acb.name_of(0, false), Some("jump"));
        assert_eq!(acb.name_of(0, true), Some("music"));
        // a synth names its waves in order: the first plain, the next numbered
        assert_eq!(acb.name_of(1, false), Some("combo"));
        assert!(matches!(acb.memory, Some(Memory::Awb(_))));
    }

    #[test]
    fn acb_memory_awb_is_replaced() {
        let b = acb_bytes(&spec());
        let longer = awb_bytes(&[b"m0", &[7u8; 300]], 32, 4);
        let out = with_memory(&b, &longer).unwrap();
        let acb = read(&out).unwrap();
        let Some(Memory::Awb(r)) = acb.memory.clone() else {
            panic!("memory")
        };
        assert_eq!(&out[r], &longer[..]);
        assert_eq!(acb.name_of(0, true), Some("music"));
        assert_eq!(with_memory(&b, &acb_memory(&b)).unwrap(), b);
    }

    fn acb_memory(b: &[u8]) -> Vec<u8> {
        match read(b).unwrap().memory {
            Some(Memory::Awb(r)) => b[r].to_vec(),
            _ => panic!("memory"),
        }
    }

    #[test]
    fn acb_stream_copy_and_hash_follow_the_awb() {
        let s = spec();
        let b = acb_bytes(&s);
        let old = s.stream.unwrap();
        let acb = read(&b).unwrap();
        assert!(acb.pairs(&b, &old));
        let new = crate::awb::replace(&old, &BTreeMap::from([(0, vec![1u8; 99])])).unwrap();
        assert!(!acb.pairs(&b, &new));
        let out = with_stream(&b, &old, &new).unwrap();
        assert_eq!(out.len(), b.len());
        let acb = read(&out).unwrap();
        assert!(acb.pairs(&out, &new));
        assert!(
            with_stream(&out, &old, &new).is_err(),
            "not its bank any more"
        );
    }
}
