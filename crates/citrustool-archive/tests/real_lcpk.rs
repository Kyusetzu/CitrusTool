//! Real check of the LCPK container against the language packs of Mario Party: Island Tour in the
//! sample projects (`$CITRUSTOOL_CIA_DIR/projects/`, read only): every file is detected, lists,
//! unpacks to its table's sizes and rebuilds byte for byte, and with one member packed again it
//! keeps every other one. Prints counts only; run with `--release -- --ignored`.

use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use citrustool_archive::container::{self, Kind};
use citrustool_archive::members::MAX_MEMBER;
use citrustool_archive::{lcpk, zlib};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            walk(&e.path(), out);
        } else if e.path().extension().is_some_and(|x| x == "lcdt") {
            out.push(e.path());
        }
    }
}

fn rebuilt(b: &[u8], replace: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    container::rebuild(Kind::Lcpk, &mut Cursor::new(b), replace, &mut out).unwrap();
    out
}

#[test]
#[ignore = "needs $CITRUSTOOL_CIA_DIR/projects"]
fn every_language_pack_rebuilds_byte_for_byte() {
    let dir = std::env::var_os("CITRUSTOOL_CIA_DIR").expect("$CITRUSTOOL_CIA_DIR");
    let mut files = Vec::new();
    for game in fs::read_dir(Path::new(&dir).join("projects")).unwrap() {
        let game = game.unwrap();
        if game.file_name().to_string_lossy().contains("Island Tour") {
            walk(&game.path(), &mut files);
        }
    }
    let (mut members, mut same) = (0, 0);
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for path in &files {
        let b = fs::read(path).unwrap();
        let len = b.len() as u64;
        let head = &b[..b.len().min(container::HEAD)];
        assert_eq!(container::detect(head, len), Some(Kind::Lcpk), "{path:?}");
        let list = container::list(Kind::Lcpk, &mut Cursor::new(&b), len).unwrap();
        let table = lcpk::read_head(&b, len).unwrap();
        assert!(rebuilt(&b, &BTreeMap::new()) == b, "{path:?}");
        for (m, e) in list.iter().zip(&table) {
            // a name two members share leaves them their numbers
            assert_eq!(m.name.as_deref(), Some(&e.name[..]), "{path:?}");
            assert_eq!(container::find(Kind::Lcpk, &list, &m.segment), Some(m));
            let stored = b[m.range.start as usize..m.range.end as usize].to_vec();
            let (_, plain) =
                container::plain_member(0, m.stated, stored.clone(), MAX_MEMBER).unwrap();
            assert_eq!(plain.len(), e.plain as usize, "{path:?}");
            let kind = match plain.get(..4) {
                Some(b"darc") => "DARC",
                Some(b"CGFX") => "CGFX",
                _ => "other",
            };
            *kinds.entry(kind.into()).or_default() += 1;
            members += 1;
            let packed = zlib::compress(&plain).unwrap();
            same += usize::from(packed == stored);
            let new = rebuilt(&b, &BTreeMap::from([(m.segment.clone(), packed)]));
            let now = container::list(Kind::Lcpk, &mut Cursor::new(&new), new.len() as u64);
            for (old, now) in list.iter().zip(now.unwrap()) {
                let part = |b: &[u8], m: &container::Member| {
                    b[m.range.start as usize..m.range.end as usize].to_vec()
                };
                assert!(old.segment == m.segment || part(&b, old) == part(&new, &now));
            }
        }
    }
    eprintln!(
        "{} files, {members} members {kinds:?}, {same} pack to their own bytes",
        files.len()
    );
    assert!(!files.is_empty());
}
