//! LZ chains: LZ10 or LZ11 streams one after another in one file, with no header, count or
//! index. Each stream starts on a 4-byte step and is followed by 0–3 fill bytes up to the next
//! step; the file ends at the last stream's fill (a tail of 0). One fill byte, 0x00 or 0xFF, is
//! used throughout. A stream's packed length is known only by decoding it, so a chain is found
//! by walking every stream ([`scan`]); a listing only probes its head ([`wrap::chain_by_head`]).
//!
//! The members are the streams, numbered from 0, each exactly its stream's bytes (no fill), so
//! each is seen through as the codec it is. A rebuild joins the streams again, each padded to the
//! next 4-byte step with the chain's fill byte; an unchanged chain rebuilds byte-identical.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::container::{Member, Stated};
use crate::wrap::{self, Wrap};
use crate::{ArchiveError, address, lz10, lz11};

const WHAT: &str = "LZ chain";

/// The most streams a chain may hold (the samples hold at most 63).
pub const MAX_STREAMS: usize = 1 << 16;

/// The streams of a chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chain {
    /// LZ10 or LZ11, one for every stream.
    pub codec: Wrap,
    /// The byte after each stream up to the next 4-byte step (0x00 when no stream has any).
    pub fill: u8,
    /// Each stream's bytes, without its fill.
    pub streams: Vec<Range<u64>>,
}

thread_local! {
    static SCANS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many full checks ([`scan`]) this thread has made so far: the tests' counting hook for a
/// walk that should take a chain's streams from the walk cache.
pub fn scans_so_far() -> u64 {
    SCANS.with(std::cell::Cell::get)
}

/// The full check of a whole file `b`: at least two streams of one codec, each a whole stream
/// that is seen through as that codec ([`wrap::by_start`] on its bytes) and states more than 0
/// plain bytes, each starting on a 4-byte step right after the previous one's fill, one fill
/// byte (0x00 or 0xFF) throughout, and the file ending at the last stream's fill. Costs a walk
/// over every stream, no output.
pub fn scan(b: &[u8]) -> Option<Chain> {
    SCANS.with(|n| n.set(n.get() + 1));
    let codec = codec_of(b.first()?)?;
    let mut streams = Vec::new();
    let mut at = 0usize;
    while at < b.len() {
        if streams.len() == MAX_STREAMS {
            return None;
        }
        let used = stream_len(codec, &b[at..])?;
        streams.push(at as u64..(at + used) as u64);
        at = (at + used).div_ceil(4) * 4;
        // the last fill cut short, or one step past the end, is no chain
        if at > b.len() {
            return None;
        }
    }
    layout(b, codec, streams)
}

/// The codec a stream's type byte names, for the codecs chains come in.
fn codec_of(first: &u8) -> Option<Wrap> {
    match first {
        0x10 => Some(Wrap::Lz10),
        0x11 => Some(Wrap::Lz11),
        _ => None,
    }
}

/// The bytes the stream of `codec` at the start of `rest` takes, when it is a whole one stating
/// more than 0 plain bytes and its bytes alone are seen through as `codec`.
fn stream_len(codec: Wrap, rest: &[u8]) -> Option<usize> {
    if rest.first().and_then(codec_of) != Some(codec) || wrap::plain_len(rest)? == 0 {
        return None;
    }
    let used = match codec {
        Wrap::Lz10 => lz10::validate(rest).ok()?,
        _ => lz11::validate(rest).ok()?,
    };
    // the same rule a member is seen through by; LZ11 has no check past its walk
    (codec == Wrap::Lz11 || lz10::is_lz10(&rest[..used])).then_some(used)
}

/// `streams` of `b` as a chain when its layout holds: at least two, one codec's type byte at
/// every start, each start the step after the one before, one fill byte (0x00 or 0xFF) in every
/// gap, and the file ending at the last one's fill.
fn layout(b: &[u8], codec: Wrap, streams: Vec<Range<u64>>) -> Option<Chain> {
    if streams.len() < 2 || streams.len() > MAX_STREAMS {
        return None;
    }
    let mut fill = None;
    let mut next = 0u64;
    for s in &streams {
        if s.start != next || s.end <= s.start {
            return None;
        }
        let start = usize::try_from(s.start).ok()?;
        if b.get(start).and_then(codec_of) != Some(codec) {
            return None;
        }
        next = s.end.div_ceil(4) * 4;
        let gap = b.get(usize::try_from(s.end).ok()?..usize::try_from(next).ok()?)?;
        for &g in gap {
            if g != 0x00 && g != 0xFF || fill.is_some_and(|f| f != g) {
                return None;
            }
            fill = Some(g);
        }
    }
    (next == b.len() as u64).then_some(Chain {
        codec,
        fill: fill.unwrap_or(0),
        streams,
    })
}

/// The chain of the whole file `b` as the walk cache keeps its `streams`: checked by its layout
/// alone (the count, the steps, the codec's type byte at every start, one fill byte, the tail),
/// nothing decoded. Each stream is checked when it is unpacked.
pub fn from_streams(b: &[u8], streams: &[Range<u64>]) -> Option<Chain> {
    let codec = codec_of(b.first()?)?;
    layout(b, codec, streams.to_vec())
}

/// The members of `c`: numbered, each its stream's bytes.
pub(crate) fn members(c: &Chain) -> Vec<Member> {
    c.streams
        .iter()
        .enumerate()
        .map(|(i, s)| Member {
            segment: i.to_string(),
            range: s.clone(),
            name: None,
            stated: Stated::Unsaid,
            hash: None,
        })
        .collect()
}

/// The chain `b` with the members in `replace` (by segment, as stored bytes) swapped in, refused
/// past `max`. Each new member must be one whole stream of the chain's codec, taking every byte.
/// The chain is checked in full ([`scan`]) first: a write never trusts cached streams.
pub(crate) fn rebuild(
    b: &[u8],
    replace: &BTreeMap<String, Vec<u8>>,
    max: u64,
) -> Result<Vec<u8>, ArchiveError> {
    let c = scan(b).ok_or_else(|| ArchiveError::format(WHAT, "no LZ chain"))?;
    let mut new: Vec<Option<&[u8]>> = vec![None; c.streams.len()];
    for (segment, bytes) in replace {
        let i = address::number(segment)
            .filter(|&i| i < c.streams.len())
            .ok_or_else(|| crate::container::no_member(segment))?;
        if stream_len(c.codec, bytes) != Some(bytes.len()) {
            return Err(ArchiveError::format(
                WHAT,
                format!(
                    "member {segment} must be one whole {} stream",
                    c.codec.name()
                ),
            ));
        }
        new[i] = Some(bytes);
    }
    let total: u64 = c
        .streams
        .iter()
        .zip(&new)
        .map(|(s, n)| n.map_or(s.end - s.start, |n| n.len() as u64).div_ceil(4) * 4)
        .sum();
    if total > max {
        return Err(ArchiveError::format(
            WHAT,
            format!(
                "the LZ chain would be larger than {}",
                crate::container::mib(max)
            ),
        ));
    }
    let mut out = Vec::with_capacity(usize::try_from(total).unwrap_or(0));
    for (s, n) in c.streams.iter().zip(&new) {
        out.extend(n.unwrap_or(&b[s.start as usize..s.end as usize]));
        out.resize(out.len().div_ceil(4) * 4, c.fill);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::{self, Kind};
    use crate::nested::{self, Bounds, Budget, Edit};
    use crate::testing::darc_bytes;
    use std::io::Cursor;

    /// `streams` joined as a chain: each padded with `fill` to the next 4-byte step.
    fn chained(streams: &[Vec<u8>], fill: u8) -> Vec<u8> {
        let mut b = Vec::new();
        for s in streams {
            b.extend(s);
            b.resize(b.len().div_ceil(4) * 4, fill);
        }
        b
    }

    /// Plain data that packs to a stream whose length is not a multiple of 4 (so a gap shows).
    fn plains(seed: u8) -> Vec<Vec<u8>> {
        (0..3u8)
            .map(|i| {
                let name = format!("m{i}.bin");
                let mut p = darc_bytes(&[(name.as_str(), vec![seed ^ i; 40 + i as usize])]);
                p.extend((0..(17 * i as usize + seed as usize)).map(|k| (k * 7) as u8));
                p
            })
            .collect()
    }

    fn packed(codec: Wrap, plains: &[Vec<u8>]) -> Vec<Vec<u8>> {
        plains
            .iter()
            .map(|p| match codec {
                Wrap::Lz10 => lz10::compress(p),
                _ => lz11::compress(p),
            })
            .collect()
    }

    fn list(b: &[u8]) -> Vec<Member> {
        container::list(Kind::LzChain, &mut Cursor::new(b), b.len() as u64).unwrap()
    }

    fn rebuilt(b: &[u8], replace: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, ArchiveError> {
        let mut out = Vec::new();
        container::rebuild(Kind::LzChain, &mut Cursor::new(b), replace, &mut out).map(|()| out)
    }

    fn round_trip(codec: Wrap, fill: u8) {
        let plains = plains(3);
        let streams = packed(codec, &plains);
        assert!(
            streams.iter().any(|s| s.len() % 4 != 0),
            "the test needs a gap"
        );
        let b = chained(&streams, fill);
        let c = scan(&b).expect("a chain");
        assert_eq!((c.codec, c.fill, c.streams.len()), (codec, fill, 3));
        let m = list(&b);
        assert_eq!(m.len(), 3);
        for (i, (mem, plain)) in m.iter().zip(&plains).enumerate() {
            let stored = container::read(Kind::LzChain, &mut Cursor::new(&b), mem).unwrap();
            assert_eq!(stored, streams[i]);
            assert_eq!(wrap::unwrap(&stored).unwrap(), (Some(codec), plain.clone()));
        }
        assert_eq!(
            rebuilt(&b, &BTreeMap::new()).unwrap(),
            b,
            "unchanged is identical"
        );
    }

    #[test]
    fn lz11_chain_round_trip_fill_00() {
        round_trip(Wrap::Lz11, 0x00);
    }

    #[test]
    fn lz10_chain_round_trip_fill_ff() {
        round_trip(Wrap::Lz10, 0xFF);
    }

    #[test]
    fn chain_members_numbered_and_see_through() {
        let plains = plains(5);
        let b = chained(&packed(Wrap::Lz11, &plains), 0);
        let m = list(&b);
        let segments: Vec<&str> = m.iter().map(|m| m.segment.as_str()).collect();
        assert_eq!(segments, ["0", "1", "2"]);
        assert!(
            m.iter()
                .all(|m| m.name.is_none() && m.stated == Stated::Unsaid)
        );
        assert_eq!(container::find(Kind::LzChain, &m, "1"), Some(&m[1]));
        assert_eq!(container::find(Kind::LzChain, &m, "01"), Some(&m[1]));
        assert_eq!(container::find(Kind::LzChain, &m, "3"), None);
        assert_eq!(container::find(Kind::LzChain, &m, "a"), None);
        for mem in &m {
            let stored = &b[mem.range.start as usize..mem.range.end as usize];
            assert_eq!(
                container::member_wrap(0, mem.stated, stored),
                Some(Wrap::Lz11)
            );
        }
        // through the stream into the DARC it holds
        let budget = Budget::new(1 << 30);
        let bounds = Bounds {
            max: 64 << 20,
            budget: &budget,
            progress: &wrap::no_progress,
        };
        let path = ["2".to_string(), "m2.bin".to_string()];
        let len = b.len() as u64;
        let level = nested::open_last(
            Kind::LzChain,
            &mut Cursor::new(&b),
            len,
            &path,
            &bounds,
            "c",
        )
        .unwrap()
        .unwrap();
        assert_eq!(level.into_plain(), vec![5 ^ 2; 42]);
    }

    #[test]
    fn chain_replace_and_grow_keeps_fill_and_steps() {
        for (codec, fill) in [(Wrap::Lz11, 0xFF), (Wrap::Lz10, 0x00)] {
            let plains = plains(7);
            let streams = packed(codec, &plains);
            let b = chained(&streams, fill);
            // a longer first stream, through the nested write as a tool makes it
            let mut grown = plains[0].clone();
            grown.extend((0..301u32).map(|k| (k * 13 % 251) as u8));
            let edit = Edit {
                bytes: Some(grown.clone()),
                members: BTreeMap::new(),
            };
            let budget = Budget::new(1 << 30);
            let bounds = Bounds {
                max: 64 << 20,
                budget: &budget,
                progress: &wrap::no_progress,
            };
            let len = b.len() as u64;
            let w = nested::apply_members(
                Kind::LzChain,
                &mut Cursor::new(&b),
                len,
                &BTreeMap::from([("0".to_string(), edit)]),
                1,
                &bounds,
                "c",
            )
            .unwrap();
            let mut out = Vec::new();
            w.rebuild(Kind::LzChain, &mut Cursor::new(&b), &mut out, u64::MAX)
                .unwrap();
            let c = scan(&out).expect("still a chain");
            assert_eq!((c.codec, c.fill, c.streams.len()), (codec, fill, 3));
            assert!(c.streams.iter().all(|s| s.start % 4 == 0));
            assert_eq!(out.len() as u64, c.streams[2].end.div_ceil(4) * 4);
            let at = |i: usize| &out[c.streams[i].start as usize..c.streams[i].end as usize];
            assert_eq!(wrap::unwrap(at(0)).unwrap().1, grown);
            assert_eq!(at(1), &streams[1][..], "the others keep their bytes");
            assert_eq!(at(2), &streams[2][..]);
            for s in &c.streams {
                let gap = &out[s.end as usize..(s.end.div_ceil(4) * 4) as usize];
                assert!(gap.iter().all(|&g| g == fill), "the chain's own fill");
            }
            // a member that is no whole stream of the codec is refused
            for bad in [plains[0].clone(), Vec::new(), {
                let mut s = streams[0].clone();
                s.push(0);
                s
            }] {
                let r = BTreeMap::from([("1".to_string(), bad)]);
                assert!(rebuilt(&b, &r).is_err());
            }
            let other = packed(
                if codec == Wrap::Lz11 {
                    Wrap::Lz10
                } else {
                    Wrap::Lz11
                },
                &plains,
            );
            let r = BTreeMap::from([("1".to_string(), other[1].clone())]);
            assert!(rebuilt(&b, &r).is_err(), "one codec throughout");
            let r = BTreeMap::from([("3".to_string(), streams[1].clone())]);
            assert!(rebuilt(&b, &r).is_err(), "no such member");
            // too large
            let r = BTreeMap::from([("1".to_string(), streams[1].clone())]);
            let mut out = Vec::new();
            let small = container::rebuild_within(
                Kind::LzChain,
                &mut Cursor::new(&b),
                &r,
                &mut out,
                b.len() as u64 - 1,
            );
            assert!(small.is_err());
        }
    }

    #[test]
    fn single_stream_plus_junk_is_not_a_chain() {
        let s = lz11::compress(&plains(1)[0]);
        assert_eq!(
            scan(&chained(std::slice::from_ref(&s), 0)),
            None,
            "one stream"
        );
        let mut junk = chained(std::slice::from_ref(&s), 0);
        junk.extend(b"\x11not a stream at all");
        junk.resize(junk.len().div_ceil(4) * 4, 0);
        assert_eq!(scan(&junk), None);
        let mut junk = chained(std::slice::from_ref(&s), 0);
        junk.extend([0u8; 64]);
        assert_eq!(scan(&junk), None, "zeros after it");
        // an empty stream (size 0) is no member
        let empty = vec![0x11, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(scan(&chained(&[empty.clone(), empty], 0)), None);
        // mixed codecs
        let mixed = chained(&[s.clone(), lz10::compress(&plains(1)[1])], 0);
        assert_eq!(scan(&mixed), None);
        assert_eq!(scan(&[]), None);
        assert_eq!(container::detect(&mixed, mixed.len() as u64), None);
    }

    #[test]
    fn mixed_fill_bytes_not_a_chain() {
        let streams = packed(Wrap::Lz11, &plains(3));
        let gaps: Vec<usize> = streams.iter().map(|s| s.len() % 4).collect();
        assert!(gaps.iter().filter(|&&g| g != 0).count() >= 2, "{gaps:?}");
        let mut b = Vec::new();
        let mut fill = 0u8;
        for s in &streams {
            b.extend(s);
            if s.len() % 4 != 0 {
                b.resize(b.len().div_ceil(4) * 4, fill);
                fill = 0xFF;
            }
        }
        assert_eq!(scan(&b), None);
        // a fill of another byte
        assert_eq!(scan(&chained(&streams, 0x55)), None);
        // a gap of mixed bytes
        let mut b = chained(&streams, 0);
        let first_gap = streams[0].len();
        if first_gap % 4 < 3 {
            b[first_gap] = 0xFF;
            assert_eq!(scan(&b), None);
        }
    }

    #[test]
    fn nonzero_tail_not_a_chain() {
        let streams = packed(Wrap::Lz11, &plains(3));
        let b = chained(&streams, 0);
        assert!(scan(&b).is_some());
        for extra in [&[0u8; 4][..], &[0xFF; 4], &[1], &[0, 0, 0, 0, 0, 0, 0, 0]] {
            let mut t = b.clone();
            t.extend(extra);
            assert_eq!(scan(&t), None, "{extra:?}");
        }
        // the last fill cut short: the file ends inside a step
        let last = streams[2].len();
        assert_ne!(last % 4, 0, "the test needs a gap at the end");
        let cut = &b[..b.len() - 1];
        assert_eq!(scan(cut), None);
    }

    /// A xorshift generator for the random buffers.
    fn noise(seed: u32) -> impl FnMut() -> u32 {
        let mut x = seed;
        move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        }
    }

    #[test]
    fn chain_random_buffers_no_false_positive() {
        let mut next = noise(0x2545_f491);
        let first = lz11::compress(&plains(2)[0]);
        let first_lz10 = lz10::compress(&plains(2)[0]);
        let (mut forced, mut led) = (0usize, 0usize);
        const N: usize = 100_000;
        for i in 0..N {
            let n = 8 + (next() as usize % 1024);
            let mut b: Vec<u8> = (0..n).map(|_| next() as u8).collect();
            b[0] = if i % 2 == 0 { 0x11 } else { 0x10 };
            forced += usize::from(scan(&b).is_some());
            // a sound first stream with random bytes after it, on the next step
            let lead = if i % 2 == 0 { &first } else { &first_lz10 };
            let mut c = chained(std::slice::from_ref(lead), 0);
            c.push(lead[0]);
            c.extend((0..n).map(|_| next() as u8));
            led += usize::from(scan(&c).is_some());
        }
        eprintln!("random buffers: forced type byte {forced}/{N}, sound first stream {led}/{N}");
        assert_eq!((forced, led), (0, 0));
    }

    #[test]
    fn chain_every_prefix() {
        let streams = packed(Wrap::Lz11, &plains(3));
        let b = chained(&streams, 0);
        let mut ends = Vec::new();
        let mut at = 0;
        for s in &streams {
            at = (at + s.len()).div_ceil(4) * 4;
            ends.push(at);
        }
        for cut in 0..=b.len() {
            let got = scan(&b[..cut]).map(|c| c.streams.len());
            let want = ends
                .iter()
                .position(|&e| e == cut)
                .filter(|&k| k >= 1)
                .map(|k| k + 1);
            assert_eq!(got, want, "{cut}");
            // the cached layout never accepts a cut file either
            let c = scan(&b).unwrap();
            if cut < b.len() {
                assert_eq!(from_streams(&b[..cut], &c.streams), None, "{cut}");
            }
        }
    }

    #[test]
    fn cached_streams_are_checked_by_layout() {
        let streams = packed(Wrap::Lz11, &plains(3));
        let b = chained(&streams, 0xFF);
        let c = scan(&b).unwrap();
        assert_eq!(from_streams(&b, &c.streams), Some(c.clone()));
        let bad: [Vec<Range<u64>>; 5] = [
            c.streams[..1].to_vec(),
            vec![c.streams[0].clone(), c.streams[2].clone()],
            vec![
                1..c.streams[0].end,
                c.streams[1].clone(),
                c.streams[2].clone(),
            ],
            vec![
                c.streams[0].clone(),
                c.streams[1].clone(),
                c.streams[2].start..b.len() as u64 + 1,
            ],
            vec![0..0, c.streams[1].clone(), c.streams[2].clone()],
        ];
        for s in bad {
            assert_eq!(from_streams(&b, &s), None, "{s:?}");
        }
    }
    /// A project holding the chain `c.bin` of three LZ11 DARCs, and the chain.
    fn chain_project() -> (tempfile::TempDir, Vec<Vec<u8>>, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let plains = plains(9);
        let b = chained(&packed(Wrap::Lz11, &plains), 0xFF);
        std::fs::write(dir.path().join("c.bin"), &b).unwrap();
        (dir, plains, b)
    }

    #[test]
    fn a_chain_top_file_reads_lists_and_writes_members() {
        use crate::members;
        let (dir, plains, b) = chain_project();
        let root = dir.path();
        assert!(members::is_member(root, "c.bin::1"));
        let (kind, m) = members::list(root, "c.bin").unwrap();
        assert_eq!((kind, m.len()), (Kind::LzChain, 3));
        assert_eq!(members::read(root, "c.bin::2").unwrap(), plains[2]);
        assert_eq!(
            members::read(root, "c.bin::0::m0.bin").unwrap(),
            vec![9; 40]
        );
        let opened = members::open_container(root, "c.bin").unwrap();
        assert_eq!((opened.kind, opened.members.len()), (Kind::LzChain, 3));
        assert_eq!(
            members::wraps(root, "c.bin::1").unwrap(),
            [None, Some(Wrap::Lz11)]
        );
        let top = members::top_plain("c.bin", b.clone()).unwrap();
        assert_eq!(members::read_in("c.bin::1", &top).unwrap(), plains[1]);
        let mut grown = plains[1].clone();
        grown.extend((0..500u32).map(|k| (k * 31 % 253) as u8));
        assert!(members::write(root, "c.bin::1", &grown).unwrap());
        let now = std::fs::read(root.join("c.bin")).unwrap();
        let c = scan(&now).expect("still a chain");
        assert_eq!((c.fill, c.streams.len()), (0xFF, 3));
        assert_eq!(members::read(root, "c.bin::1").unwrap(), grown);
        assert_eq!(members::read(root, "c.bin::2").unwrap(), plains[2]);
        assert!(members::changed(root, "c.bin::1").unwrap());
        assert!(!members::changed(root, "c.bin::2").unwrap());
        assert!(members::restore(root, "c.bin::1").unwrap());
        assert_eq!(std::fs::read(root.join("c.bin")).unwrap(), b);
    }

    #[test]
    fn chain_offsets_from_walk_cache_second_walk_decodes_nothing() {
        use crate::members::{self, Step};
        let (dir, plains, _) = chain_project();
        let root = dir.path();
        let mut first = Vec::new();
        members::walk(root, "c.bin", &mut |s| {
            first.push((s.address.to_string(), s.len));
            Step::Skip
        })
        .unwrap();
        let want: Vec<(String, u64)> = (0..3)
            .map(|i| (format!("c.bin::{i}"), plains[i].len() as u64))
            .collect();
        assert_eq!(first, want);
        // shown from the cache; one member asked for in full: that one is unpacked, the chain
        // is not scanned again
        let (scans, unpacked) = (scans_so_far(), wrap::unpacked_so_far().0);
        let mut second = Vec::new();
        members::walk(root, "c.bin", &mut |s| {
            second.push((s.address.to_string(), s.short, s.whole));
            match (s.address, s.short) {
                ("c.bin::1", true) => Step::More,
                _ => Step::Skip,
            }
        })
        .unwrap();
        assert_eq!(scans_so_far() - scans, 0, "no scan");
        assert_eq!(
            wrap::unpacked_so_far().0 - unpacked,
            1,
            "one member unpacked"
        );
        assert!(
            second.contains(&("c.bin::1".to_string(), false, true)),
            "{second:?}"
        );
        // a walk entering every member is replayed whole from the cache
        let mut third = 0;
        members::walk(root, "c.bin", &mut |_| {
            third += 1;
            Step::Enter
        })
        .unwrap();
        let scans = scans_so_far();
        let mut fourth = 0;
        members::walk(root, "c.bin", &mut |_| {
            fourth += 1;
            Step::Enter
        })
        .unwrap();
        assert_eq!((fourth, scans_so_far() - scans), (third, 0));
        assert_eq!(third, 6, "three streams and a file in each");
    }
}
