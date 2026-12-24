//! Opt-in: the fogs of the projects in `CITRUSTOOL_PROJECTS_DIR` (a folder of project folders), and
//! how many materials ask for one. A walk keeps a cache in the project, so run it on a copy or an
//! overlay, with `--release`. Prints counts only. Skipped without the variable.

use std::collections::BTreeMap;

use citrustool_archive::members;
use citrustool_model::project::{ModelProject, SceneKind, fogs_of, models_of};

#[test]
fn every_fog_reads_and_materials_ask_for_it() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let project = ModelProject::open(&game.path()).unwrap();
        // the files beside models in containers hold fogs too
        let mut all = project.files();
        all.extend(project.support_files());
        let mut containers: Vec<String> = (all.iter())
            .filter_map(|p| Some(p.split_once("::")?.0.to_string()))
            .collect();
        containers.dedup();
        for file in containers {
            members::walk(&game.path(), &file, &mut |m| match SceneKind::of(m.head) {
                Some(_) => {
                    all.push(m.address.to_string());
                    members::Step::Skip
                }
                None => members::Step::Enter,
            })
            .unwrap();
        }
        all.sort();
        all.dedup();
        for path in all {
            let Ok(bytes) = project.read(&path) else {
                continue;
            };
            let kind = SceneKind::of(&bytes);
            let mut count = |what: String| *counts.entry(what).or_default() += 1;
            for (_, f) in fogs_of(&bytes).unwrap_or_default() {
                count(format!("{kind:?} fog {:?}", f.kind));
                // two of all titles' start behind their end
                if f.start >= f.end {
                    count(format!("{kind:?} fog without a way from start to end"));
                }
                assert!(f.color.iter().all(|c| (0.0..=1.0).contains(c)), "{path}");
                eprintln!("{kind:?} {f:?}");
            }
            for m in models_of(&bytes).unwrap_or_default() {
                for m in &m.materials {
                    count(format!("{kind:?} material, fog {}", m.fog));
                }
            }
        }
    }
    for (what, n) in &counts {
        eprintln!("0x00 {what}: {n}");
    }
}
