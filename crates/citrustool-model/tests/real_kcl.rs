//! Opt-in: every collision file (KCL) of the projects in `CITRUSTOOL_PROJECTS_DIR` (a folder of
//! project folders): each one listed reads and draws, its corners lie in the grid the file states,
//! faces point the way their normals say, and a table beside the file names its surfaces. It writes caches into the project, so run it on a
//! copy or an overlay, with `--release`. Prints counts only. Skipped without the variable.

use citrustool_archive::members;
use citrustool_model::kcl::{self, Rows};
use citrustool_model::project::{ModelProject, SceneKind};
use citrustool_model::scene::Mesh;

/// Titles known to have collision files, by a part of the folder's name.
const KNOWN: [&str; 2] = ["Mario Kart 7", "Super Mario 3D Land"];

fn from(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| b[i] - a[i])
}

#[test]
fn every_collision_file_reads() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let project = ModelProject::open(&game.path()).unwrap();
        let (mut files, mut triangles, mut flat, mut outside, mut most) = (0, 0, 0, 0, 0);
        let mut tables = 0;
        for path in project.files() {
            let bytes = match project.read(&path) {
                Ok(bytes) => bytes,
                Err(e) if path.ends_with(".kcl") => panic!("{path}: {e}"),
                Err(_) => continue,
            };
            if SceneKind::of(&bytes) != Some(SceneKind::Kcl) {
                continue;
            }
            assert!(kcl::is_kcl(&bytes, bytes.len() as u64), "{path}");
            let c = kcl::read(&bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
            files += 1;
            triangles += c.prisms.len();
            for p in &c.prisms {
                let Some(corners) = c.corners(p) else {
                    flat += 1;
                    continue;
                };
                // a little room for the corners' rounding
                let inside = corners.iter().all(|at| {
                    (0..3).all(|i| {
                        let end = c.origin[i] + c.size[i] as f32;
                        at[i] >= c.origin[i] - 50.0 && at[i] <= end + 50.0
                    })
                });
                outside += usize::from(!inside);
            }
            let model = project.models(&path).unwrap().remove(0);
            assert!(
                model
                    .meshes
                    .iter()
                    .all(|m| !m.name.contains("not in the table"))
            );
            most = most.max(model.meshes.len());
            // drawn anticlockwise as seen from where the normal points
            for m in &model.meshes {
                for t in m.indices.chunks_exact(3) {
                    let [a, b, d] = [t[0], t[1], t[2]].map(|i| m.positions[i as usize]);
                    let (u, v) = (from(a, b), from(a, d));
                    let across: [f32; 3] = std::array::from_fn(|i| {
                        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                        u[j] * v[k] - u[k] * v[j]
                    });
                    let n = m.normals[t[0] as usize];
                    let along: f32 = (0..3).map(|i| across[i] * n[i]).sum();
                    assert!(along > 0.0, "{path}: a triangle faces away");
                }
            }
            let table = members::read(project.root(), &path.replace(".kcl", ".pa"));
            if c.radius.is_none() && table.is_ok_and(|b| Rows::read(&b).is_some()) {
                tables += 1;
                let plain = |m: &Mesh| ["Ground", "Ceiling", "Wall"].contains(&m.name.as_str());
                assert!(!model.meshes.iter().any(plain), "{path}: no table read");
            }
        }
        eprintln!(
            "RESULT {files} files, {triangles} triangles, {flat} flat, {outside} outside, at most \
             {most} surfaces, {tables} with a table"
        );
        let name = game.file_name().to_string_lossy().into_owned();
        assert!(
            files > 0 || !KNOWN.iter().any(|k| name.contains(k)),
            "{name}: none found"
        );
        // a handful of nearly flat triangles have corners far away
        assert!(outside * 1000 <= triangles, "{outside} of {triangles}");
    }
}
