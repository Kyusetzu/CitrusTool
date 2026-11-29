//! Real check of LZ chains against the sample projects (`$CITRUSTOOL_CIA_DIR/projects/`, read
//! only; nothing is written there, the walks keep no cache).
//!
//! Every file starting with an LZ10 or LZ11 type byte (at most 64 MiB) is checked in full; the
//! head probe a listing uses is counted beside it. Each chain lists through `container::list` and
//! `members::list`, every stream unpacks, an unchanged rebuild is byte-identical, one member
//! written back as it is gives the file again, and a walk without the cache shows every stream.
//! Prints counts only (by file extension); run with `--release -- --ignored`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use citrustool_archive::container::{self, Kind};
use citrustool_archive::members::{self, Hooks, Step};
use citrustool_archive::{lzchain, wrap};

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

#[derive(Default, Debug)]
struct Tally {
    lz_files: usize,
    probe_hits: usize,
    probe_only: usize,
    full_only: usize,
    chains: usize,
    streams: usize,
    by_ext: BTreeMap<String, (usize, usize)>,
    by_codec: BTreeMap<&'static str, usize>,
    by_fill: BTreeMap<u8, usize>,
    inner: BTreeMap<String, usize>,
    listed: usize,
    unpacked: usize,
    identical: usize,
    written_back: usize,
    walked: usize,
    /// Chains whose first stream holds a CGFX or DARC: what a listing's kind tag shows as a chain.
    first_known: usize,
    /// Streams of those chains.
    first_known_streams: usize,
    /// Projects holding chains, and holding chains whose first stream is no CGFX or DARC.
    projects: BTreeSet<usize>,
    projects_unknown_first: BTreeSet<usize>,
    /// Of the chains whose first stream is no CGFX or DARC: the fewest streams, how many hold
    /// two, and the smallest file.
    unknown_min_streams: usize,
    unknown_two: usize,
    unknown_smallest: u64,
    /// Why the files the head probe shows fail the full check.
    probe_only_why: BTreeMap<&'static str, usize>,
    /// LZ-starting files past 64 MiB, not checked.
    skipped_large: usize,
    /// Loose files that are one whole LZ10 or LZ11 stream, and of them those the chain check's
    /// stricter rules would refuse: a last copy past the stated size, an LZ11 size its bytes
    /// cannot make. Loose files keep the lenient reading; these count what would change.
    loose_streams: usize,
    loose_overshoot: usize,
    loose_implausible: usize,
    max_streams: usize,
    largest: u64,
    slowest_scan: Duration,
    errors: BTreeMap<String, usize>,
}

fn fail(t: &mut Tally, why: &str) {
    *t.errors.entry(why.to_string()).or_default() += 1;
}

#[test]
#[ignore = "reads the sample projects"]
fn real_lz_chains() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR not set, skipped");
        return;
    };
    let projects = PathBuf::from(dir).join("projects");
    let mut t = Tally::default();
    let mut roots: Vec<PathBuf> = fs::read_dir(&projects)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    roots.sort();
    for (index, root) in roots.iter().enumerate() {
        let mut files = Vec::new();
        walk(root, &mut files);
        for path in files {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.len() < 8 {
                continue;
            }
            let large = meta.len() > members::MAX_MEMBER;
            let mut first = [0u8; 1];
            {
                use std::io::Read;
                let Ok(mut f) = fs::File::open(&path) else {
                    continue;
                };
                if f.read_exact(&mut first).is_err() {
                    continue;
                }
            }
            if !matches!(first[0], 0x10 | 0x11) {
                continue;
            }
            if large {
                t.skipped_large += 1;
                continue;
            }
            t.lz_files += 1;
            let b = fs::read(&path).unwrap();
            if let Some(w @ (wrap::Wrap::Lz10 | wrap::Wrap::Lz11)) = wrap::detect(&b) {
                use citrustool_archive::{lz10, lz11};
                t.loose_streams += 1;
                let exact = match w {
                    wrap::Wrap::Lz10 => lz10::validate_exact(&b).is_ok(),
                    _ => lz11::validate_exact(&b).is_ok(),
                };
                t.loose_overshoot += usize::from(!exact);
                let used = lz11::validate(&b).unwrap_or(b.len());
                let implausible = w == wrap::Wrap::Lz11
                    && wrap::plain_len(&b)
                        .is_some_and(|n| n > lz11::max_made(used.saturating_sub(4)) as u64);
                t.loose_implausible += usize::from(implausible);
            }
            let len = b.len() as u64;
            let probe = &b[..b.len().min(wrap::CHAIN_PROBE as usize)];
            let hit = wrap::chain_by_head(probe, len).is_some();
            t.probe_hits += usize::from(hit);
            let started = Instant::now();
            let chain = (wrap::detect(&b).is_none())
                .then(|| lzchain::scan(&b))
                .flatten();
            t.slowest_scan = t.slowest_scan.max(started.elapsed());
            match (hit, &chain) {
                (true, None) => {
                    t.probe_only += 1;
                    *t.probe_only_why.entry(why_not(&b)).or_default() += 1;
                }
                (false, Some(_)) => t.full_only += 1,
                _ => {}
            }
            let Some(c) = chain else {
                continue;
            };
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .to_string();
            t.projects.insert(index);
            let first = wrap::unwrap(&b[..c.streams[0].end as usize]).map(|(_, p)| p);
            let known = first.is_ok_and(|p| p.starts_with(b"CGFX") || p.starts_with(b"darc"));
            if known {
                t.first_known += 1;
                t.first_known_streams += c.streams.len();
            } else {
                t.projects_unknown_first.insert(index);
                let n = c.streams.len();
                t.unknown_min_streams = if t.unknown_min_streams == 0 {
                    n
                } else {
                    t.unknown_min_streams.min(n)
                };
                t.unknown_two += usize::from(n == 2);
                t.unknown_smallest = if t.unknown_smallest == 0 {
                    b.len() as u64
                } else {
                    t.unknown_smallest.min(b.len() as u64)
                };
            }
            check(&mut t, root, &rel, &b, &c);
        }
    }
    eprintln!("{t:#?}");
    assert!(t.errors.is_empty(), "{:?}", t.errors);
    // the counts of the samples (2026-11-29): the survey's 48 chains are those whose first
    // stream is a CGFX or DARC; the other 199 start with a headerless stream
    assert_eq!((t.chains, t.streams), (247, 39_615));
    assert_eq!((t.first_known, t.first_known_streams), (48, 981));
    assert_eq!((t.probe_only, t.full_only, t.projects.len()), (2, 0, 10));
    assert_eq!(
        (t.listed, t.identical, t.written_back, t.walked),
        (247, 247, 247, 247)
    );
    assert_eq!(t.unpacked, t.streams);
}

/// Which rule of the full check a file the head probe shows as a chain fails first.
fn why_not(b: &[u8]) -> &'static str {
    use citrustool_archive::{lz10, lz11};
    let codec = b[0];
    let mut at = 0usize;
    let mut fills = BTreeSet::new();
    let mut n = 0;
    while at < b.len() {
        let rest = &b[at..];
        if rest[0] != codec {
            return if n >= 2 {
                "data after the streams"
            } else {
                "no second stream"
            };
        }
        if wrap::plain_len(rest) == Some(0) {
            return "a stream of size 0";
        }
        let used = if codec == 0x10 {
            lz10::validate(rest).ok()
        } else {
            lz11::validate(rest).ok()
        };
        let Some(used) = used else {
            return "a stream that does not decode";
        };
        if codec == 0x10 && !lz10::is_lz10(&rest[..used]) {
            return "an LZ10 stream failing the LZ10 plausibility check";
        }
        n += 1;
        let next = (at + used).div_ceil(4) * 4;
        if next > b.len() {
            return "the last fill cut short";
        }
        fills.extend(b[at + used..next].iter().copied());
        if fills.iter().any(|&f| f != 0 && f != 0xFF) {
            return "a fill byte other than 0x00 or 0xFF";
        }
        if fills.len() > 1 {
            return "two fill bytes";
        }
        at = next;
    }
    "passes (?)"
}

fn check(t: &mut Tally, root: &Path, rel: &str, b: &[u8], c: &lzchain::Chain) {
    let ext = Path::new(rel)
        .extension()
        .map_or(String::new(), |e| e.to_string_lossy().to_ascii_lowercase());
    t.chains += 1;
    t.streams += c.streams.len();
    t.max_streams = t.max_streams.max(c.streams.len());
    t.largest = t.largest.max(b.len() as u64);
    let e = t.by_ext.entry(ext).or_default();
    e.0 += 1;
    e.1 += c.streams.len();
    *t.by_codec.entry(c.codec.name()).or_default() += 1;
    *t.by_fill.entry(c.fill).or_default() += 1;
    let len = b.len() as u64;
    let Ok(m) = container::list(Kind::LzChain, &mut Cursor::new(b), len) else {
        return fail(t, "container::list");
    };
    match members::list(root, rel) {
        Ok((Kind::LzChain, listed)) if listed == m => t.listed += 1,
        _ => fail(t, "members::list"),
    }
    for mem in &m {
        let stored = &b[mem.range.start as usize..mem.range.end as usize];
        match wrap::unwrap(stored) {
            Ok((Some(w), plain)) if w == c.codec => {
                t.unpacked += 1;
                let magic: String = plain
                    .iter()
                    .take(4)
                    .map(|&c| {
                        if c.is_ascii_alphanumeric() {
                            c as char
                        } else {
                            '.'
                        }
                    })
                    .collect();
                let kind = container::detect(&plain, plain.len() as u64)
                    .map_or(magic, |k| k.name().to_string());
                *t.inner.entry(kind).or_default() += 1;
            }
            _ => fail(t, "a stream that does not unpack"),
        }
    }
    let mut out = Vec::new();
    if container::rebuild(
        Kind::LzChain,
        &mut Cursor::new(b),
        &BTreeMap::new(),
        &mut out,
    )
    .is_ok()
        && out == b
    {
        t.identical += 1;
    } else {
        fail(t, "unchanged rebuild");
    }
    // the last member written back as it is
    let last = m.last().unwrap();
    let back = BTreeMap::from([(
        last.segment.clone(),
        b[last.range.start as usize..last.range.end as usize].to_vec(),
    )]);
    let mut out = Vec::new();
    if container::rebuild(Kind::LzChain, &mut Cursor::new(b), &back, &mut out).is_ok() && out == b {
        t.written_back += 1;
    } else {
        fail(t, "member written back");
    }
    let mut seen = BTreeSet::new();
    let hooks = &mut Hooks {
        admit: &mut |_, _| true,
        listed: &mut |_, _, _, _| {},
        whole: false,
    };
    let walked = members::walk_admitted(root, rel, false, hooks, &mut |s| {
        if s.address.matches("::").count() == 1 {
            seen.insert(s.address.to_string());
        }
        Step::Skip
    });
    if walked.is_ok() && seen.len() == m.len() {
        t.walked += 1;
    } else {
        fail(t, "walk");
    }
}
