//! Opt-in: every 2D bundle under the projects in `CITRUSTOOL_PROJECTS_DIR` (a folder of project
//! folders). Each lists, holds a CTPK per figure, rebuilds byte for byte, and with one member made
//! longer keeps every other one. Prints counts only. Skipped without the variable.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use citrustool_archive::bundle2d;
use citrustool_archive::container::{self, Kind, Member};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            files(&e.path(), out);
        } else if t.is_file() {
            out.push(e.path());
        }
    }
}

fn check(b: &[u8]) -> usize {
    let list =
        |b: &[u8]| container::list(Kind::Bundle2d, &mut Cursor::new(b), b.len() as u64).unwrap();
    let rebuilt = |b: &[u8], replace: &BTreeMap<String, Vec<u8>>| {
        let mut out = Vec::new();
        container::rebuild(Kind::Bundle2d, &mut Cursor::new(b), replace, &mut out).unwrap();
        out
    };
    let part = |b: &[u8], m: &Member| b[m.range.start as usize..m.range.end as usize].to_vec();
    let members = list(b);
    assert!(rebuilt(b, &BTreeMap::new()) == b);
    for pair in members.chunks(2) {
        assert!(pair[0].segment.ends_with(".anim"), "{}", pair[0].segment);
        assert!(pair[1].segment.ends_with(".ctpk") && part(b, &pair[1]).starts_with(b"CTPK"));
    }
    let m = &members[members.len() / 2];
    let mut longer = part(b, m);
    longer.extend([1; 200]);
    let new = rebuilt(b, &BTreeMap::from([(m.segment.clone(), longer)]));
    for (old, now) in members.iter().zip(&list(&new)) {
        assert_eq!(old.segment, now.segment);
        assert!(old.segment == m.segment || part(b, old) == part(&new, now));
    }
    let old = BTreeMap::from([(m.segment.clone(), part(b, m))]);
    assert!(rebuilt(&new, &old) == b, "{}", m.segment);
    members.len()
}

#[test]
fn every_2d_bundle_rebuilds_byte_for_byte() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let mut all = Vec::new();
        files(&game.path(), &mut all);
        let (mut bundles, mut members) = (0, 0);
        for path in &all {
            let mut f = std::fs::File::open(path).unwrap();
            let mut head = Vec::new();
            let start = bundle2d::HEADER as u64;
            (&mut f).take(start).read_to_end(&mut head).unwrap();
            if bundle2d::head_len(&head).is_none() {
                continue;
            }
            f.read_to_end(&mut head).unwrap();
            // any start that fits is one: nothing else in the samples begins so
            assert_eq!(
                container::detect(&head, head.len() as u64),
                Some(Kind::Bundle2d),
                "{path:?}"
            );
            bundles += 1;
            members += check(&head);
        }
        let name = game.file_name();
        eprintln!(
            "{}: {bundles} bundles, {members} members",
            name.to_string_lossy()
        );
    }
}
