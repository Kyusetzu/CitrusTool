//! Real check of the RZPK container and the NDCF wrapper against the Mario Party files in the
//! sample projects (`$CITRUSTOOL_CIA_DIR/projects/`, read only).
//!
//! RZPK: every file is detected, lists through `container::list` and `members::list`, every
//! member is stated zlib and unpacks to its table's plain size, an unchanged rebuild is
//! byte-identical, and one member per file replaced with itself re-packed decodes back with every
//! other member kept. NDCF: every file is detected, unpacks to its stated size, packs again
//! byte-identical and gives its first bytes from a head; an NDCF holding a container lists.
//! Member kinds are tallied by magic. Prints counts only; run with
//! `--release -- --ignored`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use citrustool_archive::container::{self, Kind, Stated};
use citrustool_archive::members::{self, MAX_MEMBER};
use citrustool_archive::wrap::{self, Wrap};
use citrustool_archive::{address, ndcf, rzpk, zlib};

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

/// The survey's name for what `plain` holds, by its magic.
fn kind_of(plain: &[u8]) -> String {
    if plain.get(0x80..0x84) == Some(b"CRO0") {
        return "CRO".into();
    }
    let m = plain.get(..4).unwrap_or(plain);
    let known = match m {
        b"BCH\0" => "BCH",
        b"CGFX" => "CGFX",
        b"MsgS" => "MSBT",
        b"darc" => "DARC",
        b"CSAR" => "BCSAR",
        b"SARC" => "SARC",
        b"SPBD" => "SPBD",
        b"MCOL" => "MCOL",
        b"BTEX" => "BTEX",
        b"CFNT" | b"CFNU" => "CFNT",
        b"SMDH" => "SMDH",
        b"XB S" => "XB S",
        b"SeqB" => "SeqB",
        b"POAT" => "POAT",
        _ if m.starts_with(b"<?xm") || m.starts_with(b"\xEF\xBB\xBF<") => "XML",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    if m.len() == 4 && m.iter().all(|c| c.is_ascii_graphic() || *c == b' ') {
        // another magic or the start of a text: counted, never shown
        return "other printable start".into();
    }
    "headerless".into()
}

#[derive(Default, Debug)]
struct Counts {
    rzpk: usize,
    rzpk_detected: usize,
    rzpk_listed: usize,
    rzpk_members_listed: usize,
    inline: usize,
    pool: usize,
    members: usize,
    empty_members: usize,
    stated_zlib: usize,
    unpacked_to_table_size: usize,
    unchanged: usize,
    files_with_shared_names: usize,
    unaddressable: usize,
    numbered: usize,
    replaced_numbered: usize,
    replaced_back: usize,
    replaced_identical: usize,
    no_member_to_replace: usize,
    ndcf: usize,
    ndcf_detected: usize,
    ndcf_unpacked: usize,
    ndcf_identical: usize,
    ndcf_head: usize,
    ndcf_containers: usize,
    ndcf_containers_listed: usize,
    rzpk_kinds: BTreeMap<String, usize>,
    ndcf_kinds: BTreeMap<String, usize>,
    errors: BTreeMap<&'static str, usize>,
}

fn fail(c: &mut Counts, why: &'static str) {
    *c.errors.entry(why).or_default() += 1;
}

fn check_rzpk(dir: &Path, name: &str, b: &[u8], c: &mut Counts) {
    c.rzpk += 1;
    let len = b.len() as u64;
    let head = &b[..b.len().min(container::HEAD)];
    if container::detect_file(
        head,
        len,
        Some(name),
        None,
        &b[b.len().saturating_sub(0x100)..],
    ) == Some(Kind::Rzpk)
    {
        c.rzpk_detected += 1;
    } else {
        fail(c, "RZPK not detected");
    }
    match members::list(dir, name) {
        Ok((Kind::Rzpk, m)) => {
            c.rzpk_listed += 1;
            c.rzpk_members_listed += m.len();
        }
        _ => fail(c, "members::list of an RZPK fails"),
    }
    let Ok(r) = rzpk::read_head(b, len) else {
        return fail(c, "read_head fails");
    };
    if r.inline {
        c.inline += 1;
    } else {
        c.pool += 1;
    }
    let Ok(list) = container::list(Kind::Rzpk, &mut Cursor::new(b), len) else {
        return fail(c, "container::list fails");
    };
    let mut plains = Vec::with_capacity(list.len());
    let mut names: BTreeMap<Option<&str>, usize> = BTreeMap::new();
    for m in &list {
        *names.entry(m.name.as_deref()).or_default() += 1;
    }
    if names.values().any(|&n| n > 1) {
        c.files_with_shared_names += 1;
    }
    for (m, e) in list.iter().zip(&r.entries) {
        c.members += 1;
        let addressable =
            m.is_addressable() && container::find(Kind::Rzpk, &list, &m.segment) == Some(m);
        c.unaddressable += usize::from(!addressable);
        c.numbered += usize::from(address::number(&m.segment).is_some());
        if m.stated == Stated::Packed(Wrap::Zlib) {
            c.stated_zlib += 1;
        }
        let stored = container::read(Kind::Rzpk, &mut Cursor::new(b), m).unwrap();
        if stored.is_empty() {
            c.empty_members += 1;
            plains.push(None);
            continue;
        }
        match container::plain_member(0, m.stated, stored, MAX_MEMBER) {
            Ok((Some(Wrap::Zlib), plain)) if plain.len() == e.plain as usize => {
                c.unpacked_to_table_size += 1;
                *c.rzpk_kinds.entry(kind_of(&plain)).or_default() += 1;
                plains.push(Some(plain));
            }
            _ => {
                fail(c, "a member does not unpack to its table's size");
                plains.push(None);
            }
        }
    }
    let mut out = Vec::new();
    match container::rebuild(Kind::Rzpk, &mut Cursor::new(b), &BTreeMap::new(), &mut out) {
        Ok(()) if out == b => c.unchanged += 1,
        Ok(()) => fail(c, "unchanged rebuild differs"),
        Err(_) => fail(c, "unchanged rebuild fails"),
    }
    // one member replaced with itself packed again
    // a numbered one where the file has one
    let numbered = |m: &citrustool_archive::Member| address::number(&m.segment).is_some();
    let pick = (list.iter().zip(&plains).enumerate())
        .find(|(_, (m, p))| p.is_some() && numbered(m))
        .or_else(|| (list.iter().zip(&plains).enumerate()).find(|(_, (_, p))| p.is_some()));
    let Some((i, (m, Some(plain)))) = pick else {
        c.no_member_to_replace += 1;
        return;
    };
    c.replaced_numbered += usize::from(numbered(m));
    let replace = BTreeMap::from([(m.segment.clone(), zlib::compress(plain).unwrap())]);
    let mut new = Vec::new();
    if container::rebuild(Kind::Rzpk, &mut Cursor::new(b), &replace, &mut new).is_err() {
        return fail(c, "replace fails");
    }
    let nl = new.len() as u64;
    let Ok(after) = container::list(Kind::Rzpk, &mut Cursor::new(&new), nl) else {
        return fail(c, "replaced RZPK does not list");
    };
    let back = container::read(Kind::Rzpk, &mut Cursor::new(&new), &after[i])
        .ok()
        .and_then(|s| container::plain_member(0, after[i].stated, s, MAX_MEMBER).ok());
    let kept = (list.iter().zip(&after).enumerate()).all(|(k, (o, n))| {
        k == i
            || b[o.range.start as usize..o.range.end as usize]
                == new[n.range.start as usize..n.range.end as usize]
    });
    if back == Some((Some(Wrap::Zlib), plain.clone())) && kept && new[0x10..0x20] == b[0x10..0x20] {
        c.replaced_back += 1;
    } else {
        fail(
            c,
            "replaced member does not decode back or another member changed",
        );
    }
    c.replaced_identical += usize::from(new == b);
}

fn check_ndcf(dir: &Path, name: &str, b: &[u8], c: &mut Counts) {
    c.ndcf += 1;
    if wrap::detect(b) == Some(Wrap::Ndcf) {
        c.ndcf_detected += 1;
    } else {
        return fail(c, "NDCF not detected");
    }
    let Ok((Some(Wrap::Ndcf), plain)) = wrap::unwrap(b) else {
        return fail(c, "NDCF does not unpack");
    };
    if wrap::unpacked_len(Wrap::Ndcf, b) == Some(plain.len() as u64) {
        c.ndcf_unpacked += 1;
    } else {
        fail(c, "NDCF unpacks to another size");
    }
    if ndcf::compress(&plain).ok().as_deref() == Some(b)
        && wrap::rewrap(Some(Wrap::Ndcf), b, plain.clone()).unwrap() == b
    {
        c.ndcf_identical += 1;
    } else {
        fail(c, "NDCF packs again to other bytes");
    }
    let head = &b[..b.len().min(container::HEAD)];
    match wrap::head(head, b.len(), 0x100) {
        Some((Wrap::Ndcf, p)) if plain.starts_with(&p) && p.len() == plain.len().min(0x100) => {
            c.ndcf_head += 1
        }
        _ => fail(c, "NDCF head gives no prefix"),
    }
    *c.ndcf_kinds.entry(kind_of(&plain)).or_default() += 1;
    if let Some(k) = container::detect(&plain, plain.len() as u64) {
        c.ndcf_containers += 1;
        match members::list(dir, name) {
            Ok((got, _)) if got == k => c.ndcf_containers_listed += 1,
            _ => fail(c, "members::list of an NDCF container fails"),
        }
    }
}

#[test]
#[ignore = "needs CITRUSTOOL_CIA_DIR with the sample projects"]
fn real_rzpk_and_ndcf() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        panic!("CITRUSTOOL_CIA_DIR is not set");
    };
    let mut files = Vec::new();
    walk(&Path::new(&dir).join("projects"), &mut files);
    let mut c = Counts::default();
    for p in &files {
        let mut magic = [0u8; 4];
        let Ok(mut f) = fs::File::open(p) else {
            continue;
        };
        if f.read_exact(&mut magic).is_err() || !matches!(&magic, b"RZPK" | b"NDCF") {
            continue;
        }
        drop(f);
        let Ok(b) = fs::read(p) else { continue };
        let (Some(parent), Some(name)) = (p.parent(), p.file_name().and_then(|n| n.to_str()))
        else {
            continue;
        };
        if &magic == b"RZPK" {
            check_rzpk(parent, name, &b, &mut c);
        } else {
            check_ndcf(parent, name, &b, &mut c);
        }
    }
    println!(
        "RZPK files {}: detected {}, listed {} ({} members by members::list), inline {}, pool {}",
        c.rzpk, c.rzpk_detected, c.rzpk_listed, c.rzpk_members_listed, c.inline, c.pool
    );
    println!(
        "RZPK members {}: empty {}, stated zlib {}, unpacked to the table's size {}; unchanged \
         rebuilds identical {}",
        c.members, c.empty_members, c.stated_zlib, c.unpacked_to_table_size, c.unchanged
    );
    println!(
        "RZPK files with a shared name {}, members numbered {}, members no address names {}; \
         replaced with itself re-packed: decoded back {} (by number {}), file identical {}, no \
         member to replace {}",
        c.files_with_shared_names,
        c.numbered,
        c.unaddressable,
        c.replaced_back,
        c.replaced_numbered,
        c.replaced_identical,
        c.no_member_to_replace
    );
    println!("RZPK member kinds: {:?}", c.rzpk_kinds);
    println!(
        "NDCF files {}: detected {}, unpacked to the stated size {}, packed again identical {}, \
         head prefix {}, holding a container {} (listed {})",
        c.ndcf,
        c.ndcf_detected,
        c.ndcf_unpacked,
        c.ndcf_identical,
        c.ndcf_head,
        c.ndcf_containers,
        c.ndcf_containers_listed
    );
    println!("NDCF member kinds: {:?}", c.ndcf_kinds);
    println!("errors: {:?}", c.errors);
    println!("DONE");
    assert!(c.rzpk > 0 && c.ndcf > 0, "no RZPK or NDCF found");
    assert!(c.errors.is_empty(), "errors: {:?}", c.errors);
    assert_eq!(c.rzpk_detected, c.rzpk);
    assert_eq!(c.unchanged, c.rzpk);
    assert_eq!(c.stated_zlib, c.members);
    assert_eq!(c.unpacked_to_table_size + c.empty_members, c.members);
    assert_eq!(c.replaced_back + c.no_member_to_replace, c.rzpk);
    assert_eq!(c.unaddressable, 0, "every member has an address");
    assert_eq!(c.ndcf_identical, c.ndcf);
}
