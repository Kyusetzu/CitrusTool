//! Opt-in: the OBTs under the folders in `CITRUSTOOL_OBT_DIR` (a path list; reads only).
//!
//! `real_obts_list_and_rebuild`: every `.obt` file, and every OBT in one of its members (raw or
//! LZ11), lists, reads every member, rebuilds byte-identical unchanged and takes its first member
//! grown (in memory) with every other member kept; a nested OBT also takes a write through
//! [`nested::apply_members`]. `real_obt_false_positives`: no file not named `.obt`, no member of
//! any container in them at any depth, and no random buffer is detected as an OBT.
//!
//! Prints counts only. Skipped without the variable; run with `--release -- --ignored`.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use citrustool_archive::container::{self, Kind, Stated};
use citrustool_archive::members::{self, Step};
use citrustool_archive::nested::{self, Bounds, Budget, Edit};
use citrustool_archive::{lz11, obt, wrap};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.file_name().is_some_and(|n| n == ".citrus") {
            continue;
        }
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn roots() -> Option<Vec<PathBuf>> {
    let dirs = std::env::var_os("CITRUSTOOL_OBT_DIR")?;
    Some(std::env::split_paths(&dirs).collect())
}

fn named_obt(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("obt"))
}

#[derive(Default, Debug)]
struct Obts {
    files: usize,
    empty_files: usize,
    by_depth: BTreeMap<usize, usize>,
    strict: usize,
    hinted_only: usize,
    nested_in_raw: usize,
    nested_in_lz11: usize,
    nested_hinted_only: usize,
    members: usize,
    lz11_members: usize,
    raw_members: usize,
    lz11_unpacked: usize,
    unchanged: usize,
    grown: usize,
    nested_writes: usize,
    /// Top files and nested OBTs that `members::list` and `members::walk` open by address.
    top_listed: usize,
    nested_listed: usize,
    nested_walked: usize,
    max_members: usize,
    errors: BTreeMap<String, usize>,
}

fn fail(s: &mut Obts, why: &str) {
    *s.errors.entry(why.to_string()).or_default() += 1;
}

fn bounds(budget: &Budget) -> Bounds<'_> {
    Bounds {
        max: 64 << 20,
        budget,
        progress: &wrap::no_progress,
    }
}

fn check(b: &[u8], depth: usize, s: &mut Obts) {
    let len = b.len() as u64;
    *s.by_depth.entry(depth).or_default() += 1;
    if obt::is_obt(b, len, false) {
        s.strict += 1;
    } else {
        s.hinted_only += 1;
    }
    let members = match container::list(Kind::Obt, &mut Cursor::new(b), len) {
        Ok(m) => m,
        Err(_) => return fail(s, "list fails"),
    };
    let entries = obt::read_head(b, len).unwrap();
    s.members += members.len();
    s.max_members = s.max_members.max(members.len());
    let padding = container::padding(Kind::Obt, &members);
    let mut plains = Vec::new();
    for (m, e) in members.iter().zip(&entries) {
        let Ok(stored) = container::read(Kind::Obt, &mut Cursor::new(b), m) else {
            return fail(s, "a member does not read");
        };
        let plain = if e.packed() {
            s.lz11_members += 1;
            match container::unwrap_member(padding, Stated::Unsaid, &stored) {
                Ok(Some((wrap::Wrap::Lz11, plain))) => {
                    s.lz11_unpacked += 1;
                    plain
                }
                _ => {
                    fail(s, "an LZ11 member is not seen through");
                    continue;
                }
            }
        } else {
            s.raw_members += 1;
            if container::member_wrap(padding, Stated::Unsaid, &stored).is_some() {
                fail(s, "a raw member reads as packed");
            }
            stored
        };
        let n = plain.len() as u64;
        if container::detect_at(&plain, n, None, Some(Kind::Obt)) == Some(Kind::Obt) {
            if e.packed() {
                s.nested_in_lz11 += 1;
            } else {
                s.nested_in_raw += 1;
            }
            if !obt::is_obt(&plain, n, false) {
                s.nested_hinted_only += 1;
            }
            check(&plain, depth + 1, s);
        }
        plains.push(plain);
    }
    let mut out = Vec::new();
    match container::rebuild(Kind::Obt, &mut Cursor::new(b), &BTreeMap::new(), &mut out) {
        Ok(()) if out == b => s.unchanged += 1,
        Ok(()) => fail(s, "unchanged rebuild differs"),
        Err(_) => fail(s, "rebuild fails"),
    }
    if plains.len() != members.len() {
        return;
    }
    // grow member 0 by 0x101 bytes
    let mut plain = plains[0].clone();
    plain.extend((0..0x101u32).map(|i| (i * 7) as u8));
    let stored = if entries[0].packed() {
        lz11::compress(&plain)
    } else {
        plain.clone()
    };
    let replace = BTreeMap::from([("0".to_string(), stored)]);
    let mut new = Vec::new();
    if container::rebuild(Kind::Obt, &mut Cursor::new(b), &replace, &mut new).is_err() {
        return fail(s, "grow fails");
    }
    let nl = new.len() as u64;
    if !obt::is_obt(&new, nl, true) {
        return fail(s, "grown is no OBT");
    }
    let after = container::list(Kind::Obt, &mut Cursor::new(&new), nl).unwrap();
    let kept = (members.iter().zip(&after)).skip(1).all(|(o, m)| {
        new[m.range.start as usize..m.range.end as usize]
            == b[o.range.start as usize..o.range.end as usize]
    });
    let first = &new[after[0].range.start as usize..after[0].range.end as usize];
    let back = match container::unwrap_member(padding, Stated::Unsaid, first) {
        Ok(Some((_, p))) => p,
        Ok(None) => first.to_vec(),
        Err(_) => Vec::new(),
    };
    let flags =
        (0..members.len()).all(|i| new[i * 12 + 8..i * 12 + 12] == b[i * 12 + 8..i * 12 + 12]);
    if kept && back == plain && flags && (!entries[0].packed() || after[0].len() % 4 == 0) {
        s.grown += 1;
    } else {
        fail(s, "grow changes another member, a flag or the padding");
    }
}

/// For each member of the top OBT `b` holding an OBT: its member 0 grown through
/// [`nested::apply_members`], every other top member kept.
fn nested_writes(b: &[u8], s: &mut Obts) {
    let len = b.len() as u64;
    let members = container::list(Kind::Obt, &mut Cursor::new(b), len).unwrap();
    let budget = Budget::new(1 << 30);
    let bo = bounds(&budget);
    for (i, m) in members.iter().enumerate() {
        let stored = &b[m.range.start as usize..m.range.end as usize];
        let plain = match container::unwrap_member(0, Stated::Unsaid, stored) {
            Ok(Some((_, p))) => p,
            _ => stored.to_vec(),
        };
        let n = plain.len() as u64;
        if container::detect_at(&plain, n, None, Some(Kind::Obt)) != Some(Kind::Obt) {
            continue;
        }
        let path = vec![i.to_string(), "0".to_string()];
        let Ok(levels) = nested::open(Kind::Obt, &mut Cursor::new(b), len, &path, &bo, "f") else {
            fail(s, "a nested member does not open");
            continue;
        };
        let mut grown = levels[1].plain().to_vec();
        drop(levels);
        grown.extend([0x5A; 0x33]);
        let mut edit = Edit::default();
        edit.set(&path, grown.clone());
        let done = nested::apply_members(
            Kind::Obt,
            &mut Cursor::new(b),
            len,
            &edit.members,
            1,
            &bo,
            "f",
        )
        .and_then(|replace| {
            let mut out = Vec::new();
            container::rebuild(Kind::Obt, &mut Cursor::new(b), &replace.bytes, &mut out)?;
            Ok(out)
        });
        let Ok(new) = done else {
            fail(s, "a nested write fails");
            continue;
        };
        let nl = new.len() as u64;
        let opened = nested::open(Kind::Obt, &mut Cursor::new(&new), nl, &path, &bo, "f");
        let after = container::list(Kind::Obt, &mut Cursor::new(&new), nl).unwrap();
        let kept = (members.iter().zip(&after).enumerate())
            .filter(|(k, _)| *k != i)
            .all(|(_, (o, m))| {
                new[m.range.start as usize..m.range.end as usize]
                    == b[o.range.start as usize..o.range.end as usize]
            });
        match opened {
            Ok(l) if l[1].plain() == grown && kept => s.nested_writes += 1,
            _ => fail(s, "a nested write does not read back"),
        }
    }
}

/// The top file `rel` under `root` (stored as `b`) and each OBT in one of its members, as the
/// project's member functions list and walk them by address.
fn project_level(root: &Path, rel: &str, b: &[u8], s: &mut Obts) {
    match members::list(root, rel) {
        Ok((Kind::Obt, _)) => s.top_listed += 1,
        _ => fail(s, "members::list of a top OBT fails"),
    }
    let mut walked = std::collections::BTreeSet::new();
    let _ = members::walk(root, rel, &mut |seen| {
        if let Some((up, _)) = seen.address.rsplit_once("::")
            && up != rel
        {
            walked.insert(up.to_string());
        }
        Step::Enter
    });
    let members = container::list(Kind::Obt, &mut Cursor::new(b), b.len() as u64).unwrap();
    for (i, m) in members.iter().enumerate() {
        let stored = &b[m.range.start as usize..m.range.end as usize];
        let plain = match container::unwrap_member(0, Stated::Unsaid, stored) {
            Ok(Some((_, p))) => p,
            _ => stored.to_vec(),
        };
        let n = plain.len() as u64;
        if container::detect_at(&plain, n, None, Some(Kind::Obt)) != Some(Kind::Obt) {
            continue;
        }
        let at = format!("{rel}::{i}");
        match members::list(root, &at) {
            Ok((Kind::Obt, listed)) if listed.len() == obt::read_head(&plain, n).unwrap().len() => {
                s.nested_listed += 1
            }
            _ => fail(s, "members::list of a nested OBT fails"),
        }
        if walked.contains(&at) {
            s.nested_walked += 1;
        } else {
            fail(s, "members::walk does not go into a nested OBT");
        }
    }
}

#[test]
#[ignore = "needs CITRUSTOOL_OBT_DIR"]
fn real_obts_list_and_rebuild() {
    let Some(roots) = roots() else {
        eprintln!("skipped: CITRUSTOOL_OBT_DIR is not set");
        return;
    };
    let mut s = Obts::default();
    for root in roots {
        let mut files = Vec::new();
        walk(&root, &mut files);
        for path in files.iter().filter(|p| named_obt(p)) {
            s.files += 1;
            let b = std::fs::read(path).unwrap();
            let len = b.len() as u64;
            if b.is_empty() {
                s.empty_files += 1;
                assert_eq!(container::detect_at(&b, 0, Some("x.obt"), None), None);
                continue;
            }
            let name = path.to_string_lossy();
            if container::detect_at(&b, len, Some(&name), None) != Some(Kind::Obt) {
                fail(&mut s, "a named OBT is not detected");
                continue;
            }
            check(&b, 1, &mut s);
            nested_writes(&b, &mut s);
            let rel = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            project_level(&root, &rel, &b, &mut s);
        }
    }
    println!("{s:#?}");
    assert!(s.errors.is_empty(), "{:?}", s.errors);
}

#[derive(Default, Debug)]
struct FalsePositives {
    files_not_obt: usize,
    files_hit: usize,
    files_walked: usize,
    members_seen: usize,
    members_asked_whole: usize,
    members_hit: usize,
    obts_in_obt_files: usize,
    random: usize,
    random_hit: usize,
}

#[test]
#[ignore = "needs CITRUSTOOL_OBT_DIR"]
fn real_obt_false_positives() {
    let Some(roots) = roots() else {
        eprintln!("skipped: CITRUSTOOL_OBT_DIR is not set");
        return;
    };
    let mut s = FalsePositives::default();
    for root in roots {
        let mut files = Vec::new();
        walk(&root, &mut files);
        for path in &files {
            let obt_file = named_obt(path);
            let mut head = Vec::new();
            let Ok(f) = std::fs::File::open(path) else {
                continue;
            };
            let len = f.metadata().unwrap().len();
            f.take(container::HEAD as u64)
                .read_to_end(&mut head)
                .unwrap();
            if !obt_file {
                s.files_not_obt += 1;
                s.files_hit += usize::from(container::detect(&head, len) == Some(Kind::Obt));
            }
            if container::detect_at(&head, len, Some(&path.to_string_lossy()), None).is_none()
                && wrap::by_type(&head).is_none()
            {
                continue;
            }
            let rel = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            s.files_walked += 1;
            let mut visit = |seen: &members::Seen| {
                // the walk itself reads a table past the peek before going in; this check sees
                // only `seen.head`, so it asks for the whole member to check such a table too
                if !seen.whole
                    && obt::head_len(seen.head)
                        .is_some_and(|t| t > seen.head.len() && t as u64 <= seen.len)
                {
                    s.members_asked_whole += 1;
                    return Step::Whole;
                }
                s.members_seen += 1;
                if obt::is_obt(seen.head, seen.len, false) {
                    if obt_file {
                        s.obts_in_obt_files += 1;
                    } else {
                        s.members_hit += 1;
                    }
                }
                Step::Enter
            };
            let _ = members::walk(&root, &rel, &mut visit);
        }
    }
    // random buffers: uniform, and little-endian small ints
    let mut x = 0x0B70_5EED_2026_1128u64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for k in 0..500_000 {
        let len = 12 + (next() % 4085) as usize;
        let mut b: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        if k % 2 == 1 {
            for w in b.chunks_exact_mut(4) {
                let v = match next() % 4 {
                    0 => 0,
                    1 => 1,
                    2 => next() % 256,
                    _ => next() % len as u64,
                } as u32;
                w.copy_from_slice(&v.to_le_bytes());
            }
        }
        s.random += 1;
        s.random_hit += usize::from(container::detect(&b, len as u64) == Some(Kind::Obt));
    }
    println!("{s:#?}");
    assert_eq!((s.files_hit, s.members_hit, s.random_hit), (0, 0, 0));
}
