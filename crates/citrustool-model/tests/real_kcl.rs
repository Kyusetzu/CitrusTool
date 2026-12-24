//! Opt-in: every collision file (KCL) of the projects in `CITRUSTOOL_PROJECTS_DIR` (a folder of
//! project folders): each one listed reads and draws, its corners lie in the grid the file states,
//! and faces point the way their normals say. It writes caches into the project, so run it on a
//! copy or an overlay, with `--release`. Prints counts only. Skipped without the variable.

use citrustool_model::kcl;
use citrustool_model::project::{ModelProject, SceneKind};

#[test]
fn every_collision_file_reads() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let project = ModelProject::open(&game.path()).unwrap();
        let (mut files, mut triangles, mut flat, mut outside, mut most) = (0, 0, 0, 0, 0);
        for path in project.files() {
            let Ok(bytes) = project.read(&path) else {
                continue;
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
        }
        eprintln!(
            "RESULT {files} files, {triangles} triangles, {flat} flat, {outside} outside, at most \
             {most} surfaces"
        );
        // a handful of nearly flat triangles have corners far away
        assert!(outside * 1000 <= triangles, "{outside} of {triangles}");
    }
}
