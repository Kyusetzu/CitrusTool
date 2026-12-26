//! Real check of Camelot 0x60 against the sample projects (`$CITRUSTOOL_CIA_DIR/projects/`, read
//! only).
//!
//! A candidate is a loose file or a member of a loose NARC whose first byte is 0x60 (the survey's
//! count, section 11). Each must pass the full check through the production paths (`wrap::detect`,
//! `container::member_wrap` and `container::unpack_member` for NARC members) or be one of the
//! `.bcstm` with `CSTM` at 4. Every stream re-encodes with the greedy encoder and decodes back,
//! keeps its bytes when unchanged and gives its first bytes from a 64-byte head. Inner kinds, the
//! BCH compat values, the end-token forms and the location breakdown are counted. Streams deeper
//! down (members of a Camelot DARC) are counted apart, and so are the 0x60 starts in projects
//! without any stream, which must all fail the full check. Prints counts only; run with
//! `--release -- --ignored --nocapture`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use citrustool_archive::camelot;
use citrustool_archive::container::{self, Kind, Stated, Unpacked};
use citrustool_archive::members::MAX_MEMBER;
use citrustool_archive::wrap::{self, Wrap};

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

fn kind_of(plain: &[u8]) -> &'static str {
    match plain.get(..4) {
        Some(b"CGFX") => "CGFX",
        Some(b"BCH\0") => "BCH",
        Some(b"CTPK") => "CTPK",
        Some(b"darc") => "DARC",
        Some(b"vlsr") => "vlsr",
        Some(m) if m.iter().all(|c| c.is_ascii_graphic()) => "other magic",
        _ => "no magic",
    }
}

#[derive(Default, Debug)]
struct Counts {
    files: usize,
    narcs: usize,
    narcs_with_streams: usize,
    projects_with_streams: usize,
    candidates: usize,
    decoded: usize,
    member_wrap: usize,
    unpack_member: usize,
    bcstm_rejected: usize,
    bcstm_heads: usize,
    rejected_heads: usize,
    rejected_heads_magic: usize,
    reencoded_back: usize,
    reencoded_detected: usize,
    reencoded_identical: usize,
    kept_unchanged: usize,
    heads: usize,
    heads_sound: usize,
    stored_bytes: u64,
    plain_bytes: u64,
    reencoded_bytes: u64,
    min_plain: usize,
    max_plain: usize,
    end_forms: BTreeMap<u8, usize>,
    locations: BTreeMap<String, usize>,
    narc_exts: BTreeMap<String, usize>,
    kinds: BTreeMap<&'static str, usize>,
    bch: BTreeMap<String, usize>,
    deeper: BTreeMap<&'static str, usize>,
    fails: BTreeMap<String, usize>,
    errors: BTreeMap<&'static str, usize>,
}

fn ext_of(p: &Path) -> String {
    let e = p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    // `.dat`, `.dat0`, … in one bucket, as the survey does
    if e.starts_with("dat") {
        "dat*".into()
    } else if e.is_empty() {
        "(none)".into()
    } else {
        e
    }
}

/// Checks one candidate stream `b` (first byte 0x60) found at `location`.
fn check(b: &[u8], location: String, narc_member: bool, c: &mut Counts) {
    c.candidates += 1;
    let detected = wrap::detect(b) == Some(Wrap::Camelot);
    if narc_member {
        c.member_wrap +=
            usize::from(container::member_wrap(0, Stated::Unsaid, b) == Some(Wrap::Camelot));
        if let Ok(Unpacked::Packed(Wrap::Camelot, _)) =
            container::unpack_member(0, Stated::Unsaid, b, MAX_MEMBER)
        {
            c.unpack_member += 1;
        }
    }
    if !detected {
        let why = camelot::validate(b)
            .err()
            .map_or("?".into(), |e| e.to_string());
        // what a listing makes of it: a head, and whether that starts with a known magic
        let head = wrap::head(&b[..b.len().min(64)], b.len(), 16);
        if location.ends_with(".bcstm") && b.get(4..8) == Some(b"CSTM") {
            c.bcstm_rejected += 1;
            c.bcstm_heads += usize::from(head.is_some());
        } else {
            c.rejected_heads += usize::from(head.is_some());
            c.rejected_heads_magic += usize::from(head.is_some_and(|(_, p)| {
                !matches!(kind_of(&p), "no magic" | "other magic")
                    || p.starts_with(b"NARC")
                    || p.starts_with(b"SARC")
                    || p.starts_with(b"CSTM")
            }));
            *c.fails.entry(format!("{location}: {why}")).or_default() += 1;
        }
        return;
    }
    c.decoded += 1;
    *c.locations.entry(location).or_default() += 1;
    let plain = match camelot::decompress(b) {
        Ok(p) => p,
        Err(_) => {
            *c.errors.entry("detected but no decompress").or_default() += 1;
            return;
        }
    };
    c.min_plain = if c.decoded == 1 {
        plain.len()
    } else {
        c.min_plain.min(plain.len())
    };
    c.max_plain = c.max_plain.max(plain.len());
    c.stored_bytes += b.len() as u64;
    c.plain_bytes += plain.len() as u64;
    *c.end_forms.entry(b[b.len() - 2]).or_default() += 1;
    let kind = kind_of(&plain);
    *c.kinds.entry(kind).or_default() += 1;
    if kind == "BCH" {
        let key = format!(
            "compat {:#04x} fwd {:#04x} version {:#06x}",
            plain[4],
            plain[5],
            u16::from_le_bytes([plain[6], plain[7]])
        );
        *c.bch.entry(key).or_default() += 1;
    }
    // listing: a 64-byte head tells the first plain bytes
    let head = &b[..b.len().min(64)];
    if let Some((Wrap::Camelot, got)) = wrap::head(head, b.len(), 16) {
        if plain.starts_with(&got) && got.len() == plain.len().min(16) {
            c.heads += 1;
        }
        c.heads_sound += usize::from(wrap::inner_sound(Wrap::Camelot, &got, plain.len() as u64));
    }
    if wrap::rewrap(Some(Wrap::Camelot), b, plain.clone())
        .ok()
        .as_deref()
        == Some(b)
    {
        c.kept_unchanged += 1;
    }
    match camelot::compress(&plain) {
        Ok(re) => {
            c.reencoded_bytes += re.len() as u64;
            c.reencoded_identical += usize::from(re == b);
            c.reencoded_detected += usize::from(wrap::detect(&re) == Some(Wrap::Camelot));
            if camelot::decompress(&re).ok().as_deref() == Some(&plain[..]) {
                c.reencoded_back += 1;
            }
        }
        Err(_) => *c.errors.entry("no re-encode").or_default() += 1,
    }
    // deeper: the members of a Camelot DARC, counted apart
    if kind == "DARC" {
        let n = plain.len() as u64;
        match container::list(Kind::Darc, &mut Cursor::new(&plain), n) {
            Ok(ms) => {
                for m in &ms {
                    let Ok(s) = container::read(Kind::Darc, &mut Cursor::new(&plain), m) else {
                        continue;
                    };
                    if s.first() == Some(&camelot::TYPE) {
                        *c.deeper.entry("0x60 start in a Camelot DARC").or_default() += 1;
                        if wrap::detect(&s) == Some(Wrap::Camelot) {
                            *c.deeper.entry("Camelot in a Camelot DARC").or_default() += 1;
                        }
                    }
                }
            }
            Err(_) => *c.errors.entry("Camelot DARC does not list").or_default() += 1,
        }
    }
}

fn check_file(p: &Path, c: &mut Counts) {
    c.files += 1;
    let Ok(mut f) = fs::File::open(p) else {
        return;
    };
    let mut first = [0u8; 4];
    if f.read_exact(&mut first).is_err() {
        return;
    }
    let ext = ext_of(p);
    if first[0] == camelot::TYPE {
        let Ok(b) = fs::read(p) else { return };
        check(&b, format!("loose .{ext}"), false, c);
        return;
    }
    if &first != b"NARC" {
        return;
    }
    let Ok(b) = fs::read(p) else { return };
    let n = b.len() as u64;
    let Ok(ms) = container::list(Kind::Narc, &mut Cursor::new(&b), n) else {
        *c.errors.entry("NARC does not list").or_default() += 1;
        return;
    };
    c.narcs += 1;
    let mut any = false;
    for m in &ms {
        let Ok(s) = container::read(Kind::Narc, &mut Cursor::new(&b), m) else {
            *c.errors.entry("NARC member unreadable").or_default() += 1;
            continue;
        };
        if s.first() == Some(&camelot::TYPE) {
            any = true;
            check(&s, format!("NARC member (.{ext} NARC)"), true, c);
        }
    }
    if any {
        c.narcs_with_streams += 1;
        *c.narc_exts.entry(ext).or_default() += 1;
    }
}

fn merge(into: &mut Counts, c: Counts) {
    macro_rules! add {
        ($($f:ident),*) => { $( into.$f += c.$f; )* };
    }
    add!(
        files,
        narcs,
        narcs_with_streams,
        projects_with_streams,
        candidates,
        bcstm_heads,
        rejected_heads,
        rejected_heads_magic,
        decoded,
        member_wrap,
        unpack_member,
        bcstm_rejected,
        reencoded_back,
        reencoded_detected,
        reencoded_identical,
        kept_unchanged,
        heads,
        heads_sound,
        stored_bytes,
        plain_bytes,
        reencoded_bytes
    );
    if c.decoded > 0 {
        into.min_plain = if into.max_plain == 0 {
            c.min_plain
        } else {
            into.min_plain.min(c.min_plain)
        };
        into.max_plain = into.max_plain.max(c.max_plain);
    }
    macro_rules! join {
        ($($f:ident),*) => { $( for (k, v) in c.$f { *into.$f.entry(k).or_default() += v; } )* };
    }
    join!(
        end_forms, locations, narc_exts, kinds, bch, deeper, fails, errors
    );
}

#[test]
#[ignore = "needs CITRUSTOOL_CIA_DIR with the sample projects"]
fn real_camelot() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        panic!("CITRUSTOOL_CIA_DIR is not set");
    };
    let root = PathBuf::from(dir).join("projects");
    let mut projects: Vec<PathBuf> = fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    projects.sort();
    let queue = Mutex::new(projects);
    let total = Mutex::new(Counts::default());
    let start = std::time::Instant::now();
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                loop {
                    let Some(project) = queue.lock().unwrap().pop() else {
                        break;
                    };
                    let mut files = Vec::new();
                    walk(&project, &mut files);
                    let mut c = Counts::default();
                    for f in &files {
                        check_file(f, &mut c);
                    }
                    c.projects_with_streams = usize::from(c.decoded > 0);
                    // a 0x60 start that is no stream: in a project with streams, or elsewhere
                    let fails = std::mem::take(&mut c.fails);
                    let at = if c.decoded > 0 {
                        "with streams"
                    } else {
                        "elsewhere"
                    };
                    for (k, v) in fails {
                        *c.fails.entry(format!("{at}, {k}")).or_default() += v;
                    }
                    merge(&mut total.lock().unwrap(), c);
                }
            });
        }
    });
    let c = total.into_inner().unwrap();
    println!("seconds: {}", start.elapsed().as_secs());
    println!("{c:#?}");
    let located: usize = c.locations.values().sum();
    println!(
        "size ratio greedy / original: {:.4}; original / plain: {:.4}",
        c.reencoded_bytes as f64 / c.stored_bytes as f64,
        c.stored_bytes as f64 / c.plain_bytes as f64
    );
    assert_eq!(located, c.decoded, "every stream located once");
    // the only 0x60 starts in the projects with streams that are no stream: the 26 `.bcstm`
    assert!(
        c.fails.keys().all(|k| k.starts_with("elsewhere")),
        "{:?}",
        c.fails
    );
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    let elsewhere: usize = c.fails.values().sum();
    println!("0x60 starts elsewhere, none a stream: {elsewhere}");
    assert_eq!(c.candidates, c.decoded + c.bcstm_rejected + elsewhere);
    assert_eq!(c.projects_with_streams, 15);
    assert_eq!(c.decoded, 179_086);
    assert_eq!(c.bcstm_rejected, 26);
    assert_eq!(c.bcstm_heads, 0, "a listing makes nothing of the .bcstm");
    assert_eq!(c.rejected_heads_magic, 0, "no false tag from a head");
    for n in [
        c.reencoded_back,
        c.reencoded_detected,
        c.kept_unchanged,
        c.heads,
    ] {
        assert_eq!(n, c.decoded);
    }
    let narc_streams: usize = c
        .locations
        .iter()
        .filter(|(k, _)| k.starts_with("NARC"))
        .map(|(_, v)| v)
        .sum();
    assert_eq!(c.member_wrap, narc_streams);
    assert_eq!(c.unpack_member, narc_streams);
}
