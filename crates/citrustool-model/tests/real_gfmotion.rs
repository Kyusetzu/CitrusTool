//! Opt-in: every pack of motions of the Pokémon games under the projects in
//! `CITRUSTOOL_PROJECTS_DIR` (a folder of project folders). Each must read whole, move the bones
//! its skeleton names, and last as long as the BCH animations that give it its names. A walk
//! keeps a cache in the project, so run it on a copy or an overlay, with `--release`. Prints
//! counts only. Skipped without the variable.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::members::{self, Step};
use citrustool_archive::pack::pack;
use citrustool_model::anim::{Kind, Value};
use citrustool_model::gfmotion;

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

type Counts = Mutex<BTreeMap<String, usize>>;

fn check(b: &[u8], counts: &Counts) {
    let mut c = counts.lock().unwrap();
    let mut add = |what: &str, n: usize| *c.entry(what.to_string()).or_default() += n;
    add("packs", 1);
    let read = match gfmotion::animations(b) {
        Ok(read) => read,
        Err(e) => return add(&format!("not read: {e}"), 1),
    };
    let (motions, _) = gfmotion::counts(b, b.len() as u64).unwrap();
    add("motions", read.len());
    add("motions missing", motions - read.len());
    for a in &read {
        for e in &a.elements {
            let Value::Transform(t) = &e.value else {
                continue;
            };
            let named = !e.name.is_empty() && e.name.bytes().all(|c| c.is_ascii_graphic());
            add(&format!("moved bones, named {named}"), 1);
            for curve in [&t.scale, &t.rotation, &t.translation]
                .into_iter()
                .flatten()
                .flatten()
            {
                let good = (0..=a.frames as usize).all(|f| curve.at(f as f32).is_finite());
                add(&format!("curves, every frame a number {good}"), 1);
            }
        }
    }
}

/// The two-letter pack `b` around motions: every named motion lasts as long as its namesakes.
fn check_names(b: &[u8], counts: &Counts) {
    let Some(read) = gfmotion::in_pack(b) else {
        return;
    };
    let mut c = counts.lock().unwrap();
    let mut add = |what: &str| *c.entry(what.to_string()).or_default() += 1;
    for a in read.iter().filter(|a| a.kind == Kind::Skeletal) {
        let mut others = read
            .iter()
            .filter(|o| o.kind != Kind::Skeletal && o.name == a.name)
            .peekable();
        if others.peek().is_none() {
            add("motions without a name");
            continue;
        }
        let same = others.all(|o| o.frames == a.frames);
        add(&format!("named motions, as long as their namesakes {same}"));
    }
}

#[test]
fn every_motion_of_the_pokemon_games_reads() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let root = game.path();
        let mut all = Vec::new();
        files(&root.join("0000/romfs"), &mut all);
        let next = AtomicUsize::new(0);
        let counts = Counts::default();
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while let Some(path) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let one = |b: &[u8]| {
                            if gfmotion::is_motions(b, b.len() as u64) {
                                check(b, &counts);
                            }
                        };
                        let Ok(b) = std::fs::read(path) else { continue };
                        one(&b);
                        drop(b);
                        let file = path.strip_prefix(&root).unwrap().to_str().unwrap();
                        let _ = members::walk(&root, file, &mut |m| {
                            if gfmotion::is_motions(m.head, m.len) {
                                if !m.whole {
                                    return Step::Whole;
                                }
                                check(m.head, &counts);
                                return Step::Skip;
                            }
                            // a pack of two letters whose first member is one of motions
                            if m.whole
                                && pack(m.head).is_some_and(|p| {
                                    p.members.first().is_some_and(|r| {
                                        gfmotion::is_motions(&m.head[r.clone()], r.len() as u64)
                                    })
                                })
                            {
                                check_names(m.head, &counts);
                            } else if !m.whole
                                && m.head
                                    .first_chunk::<2>()
                                    .is_some_and(|c| matches!(c, b"PB" | b"PK" | b"PF" | b"MM"))
                            {
                                return Step::Whole;
                            }
                            Step::Enter
                        });
                    }
                });
            }
        });
        let counts = counts.into_inner().unwrap();
        for (what, n) in &counts {
            eprintln!("0x00 {what}: {n}");
        }
        for (what, n) in &counts {
            assert!(
                !what.starts_with("not read") && !what.ends_with("false"),
                "{what}: {n}"
            );
        }
        assert_eq!(counts.get("motions missing").copied().unwrap_or(0), 0);
    }
}
