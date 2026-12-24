//! Opt-in: every motion of Pokémon Sun, Moon, Ultra Sun and Ultra Moon under the projects in
//! `CITRUSTOOL_PROJECTS_DIR` (a folder of project folders). Each must read whole, its curves give
//! numbers at every frame, and those that lie beside a model must move it. A walk keeps a cache
//! in the project, so run it on a copy or an overlay, with `--release`. Prints counts only.
//! Skipped without the variable.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::members::{self, Step};
use citrustool_model::anim::{Animation, Kind, Value};
use citrustool_model::project::ModelProject;
use citrustool_model::{gfanim, gfmodel, pose};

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

/// Whether all it does is a number, and whether it throws something out of the world: some
/// motions hide an arm or an effect that way.
fn numbers(a: &Animation) -> (bool, bool) {
    let mut far = false;
    let good = a.elements.iter().all(|e| {
        let curves: Vec<_> = match &e.value {
            Value::Numbers(list) => list.iter().flatten().collect(),
            Value::Transform(t) => [&t.scale, &t.rotation, &t.translation]
                .into_iter()
                .flatten()
                .flatten()
                .collect(),
            _ => return true,
        };
        (0..=a.frames as usize).all(|f| {
            curves.iter().all(|c| {
                let v = c.at(f as f32);
                far |= v.abs() > 1e6;
                v.is_finite()
            })
        })
    });
    (good, far)
}

/// Whether the sections of kind 6 in the motion that starts `b` hold a row of bits for each
/// mesh, padded to a byte each and to four bytes at the end, with no bit set past the frames.
fn rows_fit(b: &[u8]) -> bool {
    let word = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
    let sections = (0..word(4)).map(|i| [0, 4, 8].map(|k| word(8 + 12 * i + k)));
    let frames = word(word(8 + 8)) + 1;
    sections.filter(|s| s[0] == 6).all(|[_, len, at]| {
        let (n, names) = (word(at), word(at + 4));
        let row = frames.div_ceil(8);
        let bits = &b[at + 8 + names..at + len];
        let spare = (frames % 8 != 0).then(|| 0xFFu8 << (frames % 8));
        len == (8 + names + n * row).next_multiple_of(4)
            && (bits.chunks_exact(row).take(n)).all(|r| r[row - 1] & spare.unwrap_or(0) == 0)
    })
}

fn check(at: &str, b: &[u8], counts: &Counts, seen: &Mutex<HashSet<u64>>) {
    let mut hash = DefaultHasher::new();
    b.hash(&mut hash);
    let new = seen.lock().unwrap().insert(hash.finish());
    let mut found: Vec<(String, usize)> = Vec::new();
    let mut add = |what: &str, n: usize| found.push((what.to_string(), n));
    let n = gfanim::count(b, b.len() as u64).unwrap();
    add("motions", n);
    if new {
        // a motion alone, or a pack with the places of its motions
        let word = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        let alone = word(0) == 0x0006_0000;
        let places: Vec<usize> = match alone {
            true => vec![0],
            false => (1..=word(0))
                .map(|i| word(4 * i))
                .filter(|p| *p > 0)
                .collect(),
        };
        let start = if alone { 0 } else { 4 };
        assert!(
            places.iter().all(|p| rows_fit(&b[p + start..])),
            "{at}: rows of flags of another length"
        );
        match gfanim::animations(at, b) {
            Err(e) => {
                eprintln!("not read: {at}");
                add(&format!("not read: {e}"), 1);
            }
            Ok(read) => {
                let names: BTreeSet<&str> = read.iter().map(|a| a.name.as_str()).collect();
                add("motions, once each", n);
                add("motions missing", n - names.len());
                for a in &read {
                    let (good, far) = numbers(a);
                    add(&format!("{} animations", a.kind.word()), 1);
                    add(&format!("animations with numbers all along {good}"), 1);
                    add("animations that throw something far away", usize::from(far));
                }
            }
        }
    }
    let mut c = counts.lock().unwrap();
    for (what, n) in found {
        *c.entry(what).or_default() += n;
    }
}

/// How the motions beside a model fit it.
fn check_near(project: &ModelProject, at: &str, counts: &Counts) {
    let file = at.split("::").next().unwrap();
    let folder = file.rsplit_once('/').map_or("", |f| f.0);
    let near = project.animations_near(at);
    let mut found: Vec<(String, usize)> = Vec::new();
    let mut add = |what: String, n: usize| found.push((format!("{folder}: {what}"), n));
    if near.sure.is_empty() {
        add("models with no motion beside".into(), 1);
    } else {
        add("models with motions beside".into(), 1);
        let model = project.models(at).unwrap().remove(0);
        let index = citrustool_model::project::AnimationIndex::default();
        let suit = index.for_model(&model, at, &near);
        add("motions beside".into(), near.sure.len());
        add("motions beside that suit".into(), suit.len());
        if suit.is_empty() {
            add("models none beside suits".into(), 1);
        }
        for info in suit.iter().take(12) {
            for a in project.animations(&info.file, &info.name).unwrap() {
                let fit = pose::fit(&model, &a);
                let what = match (a.kind, fit) {
                    (Kind::Skeletal, f) => format!("skeleton fits {}", (f * 4.0) as u8),
                    (kind, f) => format!("{} fits {}", kind.word(), (f * 4.0) as u8),
                };
                add(what, 1);
            }
        }
    }
    let mut c = counts.lock().unwrap();
    for (what, n) in found {
        *c.entry(what).or_default() += n;
    }
}

#[test]
fn every_motion_of_the_later_pokemon_games_reads() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let root = game.path();
        let mut all = Vec::new();
        files(&root.join("0000/romfs"), &mut all);
        let counts = Counts::default();
        let seen = Mutex::default();
        let models = Mutex::new(Vec::new());
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while let Some(path) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let Ok(b) = std::fs::read(path) else { continue };
                        if gfanim::is_motions(&b, b.len() as u64) {
                            check(&path.to_string_lossy(), &b, &counts, &seen);
                        }
                        drop(b);
                        let file = path.strip_prefix(&root).unwrap().to_str().unwrap();
                        let _ = members::walk(&root, file, &mut |m| {
                            if gfmodel::is_model(m.head) {
                                models.lock().unwrap().push(m.address.to_string());
                                return Step::Skip;
                            }
                            if !gfanim::is_motions(m.head, m.len) {
                                return Step::Enter;
                            }
                            if !m.whole {
                                return Step::Whole;
                            }
                            check(m.address, m.head, &counts, &seen);
                            Step::Skip
                        });
                    }
                });
            }
        });
        let models = models.into_inner().unwrap();
        if !models.is_empty() {
            let project = ModelProject::open(&root).unwrap();
            let next = AtomicUsize::new(0);
            // a model in seven tells enough
            let some: Vec<&String> = models.iter().step_by(7).collect();
            std::thread::scope(|s| {
                for _ in 0..4 {
                    s.spawn(|| {
                        while let Some(at) = some.get(next.fetch_add(1, Ordering::Relaxed)) {
                            check_near(&project, at, &counts);
                        }
                    });
                }
            });
        }
        let counts = counts.into_inner().unwrap();
        for (what, n) in &counts {
            eprintln!("0x00 {what}: {n}");
        }
        for (what, n) in &counts {
            let good = !what.starts_with("not read") && !what.ends_with("false");
            assert!(good, "{what}: {n}");
        }
        assert_eq!(counts.get("motions missing").copied().unwrap_or(0), 0);
    }
}
