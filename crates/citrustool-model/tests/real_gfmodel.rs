//! Opt-in: every model of Pokémon Sun, Moon, Ultra Sun and Ultra Moon under the projects in
//! `CITRUSTOOL_PROJECTS_DIR` (a folder of project folders). Each must read whole, with sound
//! vertices, and find its shaders and textures beside it. A walk keeps a cache in the project,
//! so run it on a copy or an overlay, with `--release`. Prints counts only. Skipped without the
//! variable.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::members::{self, Step};
use citrustool_model::gfmodel;
use citrustool_model::project::ModelProject;
use citrustool_model::scene::Model;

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

/// Sun and Moon still have twelve maps its makers tried things on: they name textures (and a
/// shader) that lie in no file of the game.
const UNFINISHED: &str = "models with textures the game does not have";
const TRIED: usize = 12;

type Counts = Mutex<BTreeMap<String, usize>>;

fn sound(m: &Model, add: &mut dyn FnMut(String, usize)) {
    for mesh in &m.meshes {
        let n = mesh.positions.len();
        let fits = |len: usize| len == 0 || len == n;
        let lists = fits(mesh.normals.len())
            && fits(mesh.tangents.len())
            && fits(mesh.colors.len())
            && fits(mesh.joints.len())
            && mesh.uvs.iter().all(|u| fits(u.len()));
        add(format!("meshes, lists of one length {lists}"), 1);
        let one = |w: &[f32; 4]| (w.iter().sum::<f32>() - 1.0).abs() < 0.02;
        let off = mesh.weights.iter().filter(|w| !one(w)).count();
        add("vertices with bones".into(), mesh.weights.len());
        add("vertices whose shares are not one".into(), off);
        let long = |v: &&[f32; 3]| {
            let l = v.iter().map(|c| c * c).sum::<f32>().sqrt();
            (l - 1.0).abs() > 0.1
        };
        add("normals".into(), mesh.normals.len());
        let odd = mesh.normals.iter().filter(long).count();
        add("normals not of length one".into(), odd);
        add("triangles".into(), mesh.indices.len() / 3);
    }
}

fn check(project: &ModelProject, at: &str, b: &[u8], counts: &Counts) {
    let mut found: Vec<(String, usize)> = Vec::new();
    let mut add = |what: String, n: usize| found.push((what, n));
    let folder = at.split("::").next().unwrap_or(at);
    let folder = folder.rsplit_once('/').map_or("", |f| f.0);
    if !gfmodel::reads(b) {
        add("models of older versions".into(), 1);
    } else {
        match project.models_in(at, b) {
            Err(e) => add(format!("not read: {e}"), 1),
            Ok(models) => {
                let m = &models[0];
                add("models".into(), 1);
                sound(m, &mut add);
                for note in &m.notes {
                    let what = match note.contains("the shader") {
                        true => "models without a shader",
                        false => "models with a choice of entries",
                    };
                    add(format!("{what} in {folder}"), 1);
                }
                // the matrix the file holds, beside the one its scale, turn and shift give
                for map in m.materials.iter().flat_map(|m| m.maps.iter().flatten()) {
                    let made = map.computed_matrix();
                    let mut all = made.iter().flatten().zip(map.matrix.iter().flatten());
                    let same = all.all(|(a, b)| (a - b).abs() < 1e-3 * b.abs().max(1.0));
                    add(format!("texture transforms as computed {same}"), 1);
                }
                let textures = project.textures(at, &[m], None).unwrap();
                let names = m.texture_names();
                if names.iter().any(|n| !textures.map.contains_key(n)) {
                    add(UNFINISHED.into(), 1);
                    eprintln!("without all of its textures: {at}");
                } else {
                    add(format!("textures found in {folder}"), names.len());
                }
                for k in m.table_keys() {
                    let has = textures.luts.contains_key(&k);
                    add(format!("light tables found {has}"), 1);
                }
            }
        }
    }
    let mut c = counts.lock().unwrap();
    for (what, n) in found {
        *c.entry(what).or_default() += n;
    }
}

#[test]
fn every_model_of_the_later_pokemon_games_reads() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let root = game.path();
        let project = ModelProject::open(&root).unwrap();
        let mut all = Vec::new();
        files(&root.join("0000/romfs"), &mut all);
        let counts = Counts::default();
        let found = Mutex::new(Vec::new());
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while let Some(path) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let file = path.strip_prefix(&root).unwrap().to_str().unwrap();
                        let _ = members::walk(&root, file, &mut |m| {
                            if gfmodel::is_model(m.head) {
                                found.lock().unwrap().push(m.address.to_string());
                                return Step::Skip;
                            }
                            Step::Enter
                        });
                    }
                });
            }
        });
        let found = found.into_inner().unwrap();
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while let Some(at) = found.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let b = project.read(at).unwrap();
                        check(&project, at, &b, &counts);
                    }
                });
            }
        });
        let counts = counts.into_inner().unwrap();
        for (what, n) in &counts {
            eprintln!("{what}: {n}");
        }
        for (what, n) in &counts {
            let good = !what.starts_with("not read") && !what.contains("false");
            let good = good && (what != UNFINISHED || *n <= TRIED);
            assert!(good, "{what}: {n}");
        }
    }
}
