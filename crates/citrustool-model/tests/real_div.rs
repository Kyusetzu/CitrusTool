//! Opt-in check of the `.div` beside every course model of Mario Kart 7, in the projects of
//! `$CITRUSTOOL_PROJECTS_DIR` that have courses. It writes to them, so it takes copies (or an
//! overlay). Prints counts only.

use std::path::Path;

use citrustool_archive::members;
use citrustool_model::export::{Format, Options, files};
use citrustool_model::import::{ImportOptions, import};
use citrustool_model::project::ModelProject;
use citrustool_model::render::Textures;
use citrustool_model::{div, gltf_in};

/// The addresses in the archive `file` whose bytes start with `magic`.
fn starting(root: &Path, file: &str, magic: &[u8]) -> Vec<String> {
    let mut around = members::open_container(root, file).unwrap();
    let all = around.members.clone();
    all.iter()
        .filter(|m| around.stored_part(m, 0, 4).unwrap() == magic)
        .map(|m| format!("{file}::{}", m.segment))
        .collect()
}

/// One course: its `.div` is what its model makes, follows the first model when that moves, stays
/// when the second does, and the archive comes back whole. The pieces, and whether it has a
/// second model.
fn check(root: &Path, file: &str) -> (usize, bool) {
    let before = std::fs::read(root.join(file)).unwrap();
    let project = ModelProject::open(root).unwrap();
    let [at] = &starting(root, file, div::MAGIC)[..] else {
        panic!("{file}: not one .div")
    };
    let own = members::read(root, at).unwrap();
    let shapes = div::read(&own).unwrap();
    assert!(div::write(&shapes) == own, "{file}");
    let of = |b: &[u8]| div::of_model(b).map(|s| div::write(&s)).ok();
    let made: Vec<String> = starting(root, file, b"CGFX")
        .into_iter()
        .filter(|m| of(&project.read(m).unwrap()).as_ref() == Some(&own))
        .collect();
    let [model] = &made[..] else {
        panic!("{file}: {} models make its .div", made.len())
    };
    let names = project.model_names(model).unwrap();
    for (i, name) in names.iter().enumerate() {
        let bytes = project.read(model).unwrap();
        let options = Options {
            format: Format::Glb,
            textures: false,
            hidden_meshes: true,
            ..Options::default()
        };
        let models = project.models(model).unwrap();
        let shown = models.iter().find(|m| m.name == *name).unwrap();
        let (out, _) = files(shown, &Textures::default(), &options, &[]).unwrap();
        let glb = &out[0].bytes;
        let json = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let mut moved = gltf_in::parse(&glb[20..20 + json], &glb[20 + json + 8..]).unwrap();
        for p in moved.meshes.iter_mut().flat_map(|m| &mut m.positions) {
            p[0] += 100.0;
        }
        let done = import(&bytes, name, &moved, &ImportOptions::default()).unwrap();
        assert!(!done.report.done.is_empty(), "{file} {name}");
        let followed = project.save(model, &done.bytes).unwrap();
        let now = members::read(root, at).unwrap();
        if i == 0 {
            assert_eq!(followed.as_ref(), Some(at), "{file}");
            assert!(
                now != own && Some(&now) == of(&done.bytes).as_ref(),
                "{file}"
            );
            // as many pieces as before, the whole reaching 100 further
            let far = |s: &[div::Shape]| {
                let boxes = s.iter().flat_map(|s| &s.boxes);
                boxes.map(|b| b[2]).fold(f32::MIN, f32::max)
            };
            let new = div::read(&now).unwrap();
            assert_eq!(new.len(), shapes.len());
            let by = far(&new) - far(&shapes);
            assert!((by - 100.0).abs() < 2.0, "{file}: {by}");
        } else {
            assert_eq!((followed, &now), (None, &own), "{file} {name}");
        }
        assert!(project.restore(model).unwrap());
        assert!(std::fs::read(root.join(file)).unwrap() == before, "{file}");
    }
    let pieces = shapes.iter().map(|s| s.boxes.len()).sum();
    (pieces, names.len() > 1)
}

#[test]
fn every_course_of_mario_kart_7_keeps_its_div_right() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    for root in std::fs::read_dir(&dir).unwrap().flatten() {
        let root = root.path();
        let Ok(courses) = std::fs::read_dir(root.join("0000/romfs/Course")) else {
            continue;
        };
        let courses: Vec<String> = courses
            .flatten()
            .map(|e| format!("0000/romfs/Course/{}", e.file_name().to_string_lossy()))
            .filter(|f| !starting(&root, f, div::MAGIC).is_empty())
            .collect();
        let (root, done): (&Path, Vec<(usize, bool)>) = std::thread::scope(|s| {
            let root = root.as_path();
            let parts: Vec<_> = courses
                .chunks(courses.len().div_ceil(4).max(1))
                .map(|part| {
                    s.spawn(move || part.iter().map(|f| check(root, f)).collect::<Vec<_>>())
                })
                .collect();
            let done = parts.into_iter().flat_map(|p| p.join().unwrap()).collect();
            (root, done)
        });
        eprintln!(
            "{}: {} courses, {} pieces, {} with a second model",
            root.file_name().unwrap().to_string_lossy(),
            done.len(),
            done.iter().map(|d| d.0).sum::<usize>(),
            done.iter().filter(|d| d.1).count()
        );
    }
}
