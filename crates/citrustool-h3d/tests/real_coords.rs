//! Opt-in: the texture coordinates of every BCH material under the projects in
//! `CITRUSTOOL_PROJECTS_DIR` (a folder of project folders), and what moves them. The tool that
//! wrote a file left the matrices it worked out in the material's command list; the record's
//! numbers must give them wherever a coordinate is moved. Texture swaps must pick from their
//! animation's list, and visibility animations hold a bit for each frame they state. A walk keeps
//! a cache in the project, so run it on a copy or an overlay, with `--release`. Prints counts
//! only. Skipped without the variable.

use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::members::{self, Step};
use citrustool_h3d::{self as h3d, Bch, Channel, H3dCoord, H3dValue, Slot};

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

fn matrix(c: &H3dCoord) -> [[f32; 3]; 2] {
    let ([sx, sy], [tx, ty]) = (c.scale, c.translation);
    let (sa, ca) = c.rotation.sin_cos();
    let (x, y) = match c.style {
        1 => (sx * (-ca * tx - sa * ty), sy * (sa * tx - ca * ty)),
        2 => (
            sx * ca * (-tx - 0.5) - sx * sa * (ty - 0.5) + 0.5,
            sy * sa * (-tx - 0.5) + sy * ca * (ty - 0.5) + 0.5,
        ),
        _ => (
            sx * (0.5 * sa - 0.5 * ca + 0.5 - tx),
            sy * (-0.5 * sa - 0.5 * ca + 0.5 - ty),
        ),
    };
    [[sx * ca, -sx * sa, x], [sy * sa, sy * ca, y]]
}

type Counts = Mutex<BTreeMap<String, usize>>;

fn check(b: &[u8], counts: &Counts) {
    let Ok(bch) = Bch::parse(b) else { return };
    let compat = bch.header().compat;
    let mut c = counts.lock().unwrap();
    let mut add = |what: String| *c.entry(format!("{compat:#04x} {what}")).or_default() += 1;
    let models = h3d::models(&bch).unwrap_or_default();
    let materials = models.iter().flatten().flat_map(|m| &m.materials);
    for p in materials.filter_map(|m| m.params.as_ref()) {
        for (i, coord) in p.coords.iter().enumerate() {
            let first = 11 + 3 * i as u8;
            let (Some(u), Some(v)) = (p.uniform(first), p.uniform(first + 1)) else {
                add("no matrix".into());
                continue;
            };
            if coord.scale == [0.0, 0.0] {
                add("not used".into());
                continue;
            }
            let want = matrix(coord);
            let size = want.iter().flatten().fold(1.0f32, |a, v| a.max(v.abs()));
            let right = [(u, want[0]), (v, want[1])].iter().all(|(row, want)| {
                let got = [row[0], row[1], row[3]];
                got.iter()
                    .zip(want)
                    .all(|(a, b)| (a - b).abs() <= 1e-4 * size)
            });
            let plain =
                coord.scale == [1.0, 1.0] && coord.rotation == 0.0 && coord.translation == [0.0; 2];
            let what = if plain { "at rest" } else { "moved" };
            add(format!("{what}, matrix right {right}"));
        }
    }
    let read = |slot| h3d::animations(&bch, Slot::Raw(slot)).unwrap_or_default();
    for (_, a) in read(9) {
        let a = match a {
            Ok(a) => a,
            Err(e) => {
                add(format!("material animation not read: {e}"));
                continue;
            }
        };
        for e in a.elements.iter().filter(|e| e.kind == 6) {
            let H3dValue::Channels(channels) = &e.value else {
                continue;
            };
            let picks: Vec<f32> = match channels.first() {
                Some(Channel::Constant(v)) => vec![*v],
                Some(Channel::Curve(c)) => c.keys().map(|k| k.value).collect(),
                _ => continue,
            };
            // two backgrounds have swaps and no list: they are listed, not played
            if a.textures.is_empty() {
                add("texture swap to no texture".into());
                continue;
            }
            // two animations have a last key of -1, far behind their end
            let last = match channels.first() {
                Some(Channel::Curve(c)) => c.keys().filter(|k| k.value == -1.0).last(),
                _ => None,
            };
            if let Some(k) = last {
                let behind = k.frame > a.frames;
                add(format!(
                    "texture swap with a key of -1, behind the end {behind}"
                ));
            }
            let good = picks
                .iter()
                .filter(|v| **v != -1.0)
                .all(|v| v.fract() == 0.0 && *v >= 0.0 && (*v as usize) < a.textures.len());
            add(format!("texture swap from its list {good}"));
        }
    }
    if bch.slot_count() == 15 {
        for (_, a) in read(10) {
            let a = match a {
                Ok(a) => a,
                Err(e) => {
                    add(format!("visibility animation not read: {e}"));
                    continue;
                }
            };
            for e in &a.elements {
                let H3dValue::Shown(s) = &e.value else {
                    add(format!("visibility of type {}", e.kind));
                    continue;
                };
                // one frame is a state for good; an end between two frames has the next one
                let n = s.frames.len();
                let whole = n == 1 || (s.end - s.start).ceil() + 1.0 == n as f32;
                add(format!(
                    "visibility target {}, frames as stated {whole}",
                    e.target
                ));
            }
        }
    }
}

#[test]
fn every_coordinate_swap_and_visibility_reads() {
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
        let counts = Counts::default();
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while let Some(path) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let one = |b: &[u8]| {
                            let mut h = DefaultHasher::new();
                            b.hash(&mut h);
                            if seen.lock().unwrap().insert(h.finish()) {
                                check(b, &counts);
                            }
                        };
                        let Ok(b) = std::fs::read(path) else { continue };
                        if h3d::is_bch(&b) {
                            one(&b);
                            continue;
                        }
                        drop(b);
                        let file = path.strip_prefix(&root).unwrap().to_str().unwrap();
                        let _ = members::walk(&root, file, &mut |m| {
                            if !h3d::is_bch(m.head) {
                                return Step::Enter;
                            }
                            if !m.whole {
                                return Step::Whole;
                            }
                            one(m.head);
                            Step::Skip
                        });
                    }
                });
            }
        });
        let counts = counts.into_inner().unwrap();
        for (what, n) in &counts {
            eprintln!("{what}: {n}");
        }
        let wrong = [
            "moved, matrix right false",
            "not read",
            "list false",
            "stated false",
        ];
        for (what, n) in &counts {
            assert!(!wrong.iter().any(|w| what.contains(w)), "{what}: {n}");
        }
    }
}
