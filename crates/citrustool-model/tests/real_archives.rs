//! Opt-in: what lies with the models of the archives of the projects in `CITRUSTOOL_PROJECTS_DIR`
//! (a folder of project folders). A walk keeps a cache in the project, so run it on a copy or an
//! overlay, with `--release`. Prints counts only. Skipped without the variable.

use std::collections::BTreeMap;

use citrustool_archive::address;
use citrustool_model::anim::Kind;
use citrustool_model::pose;
use citrustool_model::project::{AnimationIndex, ModelProject, animations_of};

#[test]
fn models_in_archives_find_their_animations_and_textures() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let project = ModelProject::open(&game.path()).unwrap();
        let empty = AnimationIndex::default();
        let mut slowest = std::time::Duration::ZERO;
        for path in project.files() {
            let mut add = |what, n: usize| *counts.entry(what).or_default() += n;
            let Some(place) = address::split(&path).filter(|p| !p.segments.is_empty()) else {
                continue;
            };
            // a numbered archive holds the whole game's models: some of them do
            if let Some((n, _)) = address::garc_entry(&place.segments[0])
                && n % 16 != 0
            {
                continue;
            }
            let start = std::time::Instant::now();
            let near = project.animations_near(&path);
            slowest = slowest.max(start.elapsed());
            let own = project
                .read(&path)
                .ok()
                .and_then(|b| animations_of(&b).ok());
            let own = own.unwrap_or_default();
            for model in project.models(&path).unwrap_or_default() {
                add("models", 1);
                let list = empty.for_model(&model, &path, &near);
                add("models with animations", usize::from(!list.is_empty()));
                add("animations", list.len());
                add("models with over 200", usize::from(list.len() > 200));
                let mine = list.iter().filter(|a| a.file == path).count();
                add("models with their own file's", usize::from(mine > 0));
                let moves = own
                    .iter()
                    .any(|a| a.kind == Kind::Skeletal && pose::fit(&model, a) > 0.0);
                assert!(!moves || mine > 0, "{path}: its own are not offered");
                for a in list.iter().take(3) {
                    assert!(!project.animations(&a.file, &a.name).unwrap().is_empty());
                }
                let textures = project.textures(&path, &[&model], None).unwrap();
                let names = model.texture_names();
                let there = names.iter().filter(|n| textures.map.contains_key(*n));
                let missing = names.len() - there.count();
                add("models with every texture", usize::from(missing == 0));
                add("models without some", usize::from(missing > 0));
            }
        }
        eprintln!("slowest {slowest:?} {:?}", game.file_name());
    }
    for (what, n) in &counts {
        eprintln!("0x00 {what}: {n}");
    }
}
