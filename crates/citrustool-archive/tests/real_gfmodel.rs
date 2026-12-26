//! Opt-in: every GF model pack under the projects in `CITRUSTOOL_PROJECTS_DIR` (a folder of
//! project folders), at any depth of their GARCs. Each lists, rebuilds byte for byte, and with
//! one member made longer keeps every other one. A walk keeps a cache in the project, so run it
//! on a copy or an overlay, with `--release`. Prints counts only. Skipped without the variable.

use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::ArchiveError;
use citrustool_archive::container::{self, Kind, Member};
use citrustool_archive::members::{self, Step};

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

fn check(b: &[u8]) -> Vec<Member> {
    let list =
        |b: &[u8]| container::list(Kind::GfModel, &mut Cursor::new(b), b.len() as u64).unwrap();
    let rebuilt = |replace: &BTreeMap<String, Vec<u8>>| {
        let mut out = Vec::new();
        container::rebuild(Kind::GfModel, &mut Cursor::new(b), replace, &mut out).unwrap();
        out
    };
    let part = |b: &[u8], m: &Member| b[m.range.start as usize..m.range.end as usize].to_vec();
    let members = list(b);
    assert!(rebuilt(&BTreeMap::new()) == b);
    // one longer, then the old one back
    let m = &members[members.len() / 2];
    let mut longer = part(b, m);
    longer.extend([1; 200]);
    let new = rebuilt(&BTreeMap::from([(m.segment.clone(), longer)]));
    let now = list(&new);
    for (old, now) in members.iter().zip(&now) {
        assert_eq!(old.segment, now.segment);
        assert!(old.segment == m.segment || part(b, old) == part(&new, now));
    }
    let mut back = Vec::new();
    let old = BTreeMap::from([(m.segment.clone(), part(b, m))]);
    container::rebuild(Kind::GfModel, &mut Cursor::new(&new), &old, &mut back).unwrap();
    assert!(back == b, "{}", m.segment);
    members
}

#[test]
fn every_model_pack_rebuilds_byte_for_byte() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let root = game.path();
        let mut all = Vec::new();
        files(&root.join("0000/romfs"), &mut all);
        let next = AtomicUsize::new(0);
        let seen = Mutex::new(HashSet::new());
        let counts = Mutex::new(BTreeMap::<String, usize>::new());
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while let Some(path) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let file = path.strip_prefix(&root).unwrap().to_str().unwrap();
                        let walked = members::walk(&root, file, &mut |m| {
                            let kind = container::detect(m.head, m.len);
                            if kind != Some(Kind::GfModel) {
                                return Step::Enter;
                            }
                            if !m.whole {
                                return Step::Whole;
                            }
                            let mut h = DefaultHasher::new();
                            m.head.hash(&mut h);
                            *counts.lock().unwrap().entry("packs".into()).or_default() += 1;
                            if seen.lock().unwrap().insert(h.finish()) {
                                let members = check(m.head);
                                let mut c = counts.lock().unwrap();
                                *c.entry("different".into()).or_default() += 1;
                                for m in members {
                                    let folder = m.segment.split_once('/');
                                    let folder = folder.map_or("numbered", |f| f.0);
                                    *c.entry(folder.into()).or_default() += 1;
                                }
                            }
                            Step::Skip
                        });
                        // an empty file, a CRO and so on is no container
                        assert!(matches!(walked, Ok(()) | Err(ArchiveError::Missing(_))));
                    }
                });
            }
        });
        let name = game.file_name();
        eprintln!(
            "{}: {:?}",
            name.to_string_lossy(),
            counts.into_inner().unwrap()
        );
    }
}
