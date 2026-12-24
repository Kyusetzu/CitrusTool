//! Opt-in: the light tables of the BCH files of the projects in `CITRUSTOOL_PROJECTS_DIR` (a folder
//! of project folders): what a material switches on it names, each table's steps lead on the way
//! its range says, and the tables lie in the model's file or in another of the title. A walk keeps
//! a cache in the project, so run it on a copy or an overlay, with `--release`. Prints counts only.
//! Skipped without the variable.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::Path;

use citrustool_archive::members;
use citrustool_h3d as h3d;
use citrustool_model::project::{ModelProject, SceneKind, luts_of, models_of};

/// How many model files of a title have their tables looked up.
const LOOKED_UP: usize = 150;

/// The BCH files in the archives of a Pokémon title.
fn in_garcs(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut folders = vec![root.join("0000/romfs/a")];
    while let Some(folder) = folders.pop() {
        for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = e.path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let mut head = [0; 4];
            let read = std::fs::File::open(&path).and_then(|mut f| f.read_exact(&mut head));
            if read.is_err() || &head != b"CRAG" {
                continue;
            }
            let path = path.strip_prefix(root).unwrap().to_str().unwrap();
            members::walk(root, path, &mut |m| {
                if SceneKind::of(m.head) == Some(SceneKind::Bch) {
                    out.push(m.address.to_string());
                    return members::Step::Skip;
                }
                members::Step::Enter
            })
            .unwrap();
        }
    }
    out
}

#[test]
fn every_light_table_a_bch_material_switches_on_is_named() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut count = |what: String, n: usize| *counts.entry(what).or_default() += n;
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let project = ModelProject::open(&game.path()).unwrap();
        let mut seen = HashSet::new();
        let mut with_tables = Vec::new();
        let mut files = project.files();
        files.extend(project.support_files());
        files.extend(in_garcs(&game.path()));
        for path in files {
            let Ok(bytes) = project.read(&path) else {
                continue;
            };
            if SceneKind::of(&bytes) != Some(SceneKind::Bch) {
                continue;
            }
            for (key, t) in luts_of(&bytes).unwrap_or_default() {
                // where the entry before the seam leads to
                let (last, next) = if t.absolute { (127, 128) } else { (255, 0) };
                let off = (t.values[last] + t.steps[last] - t.values[next]).abs();
                let kind = if t.absolute { "0 to 1" } else { "-1 to 1" };
                count(format!("tables from {kind}"), 1);
                if off > 0.01 {
                    count(format!("tables from {kind} whose seam is off"), 1);
                    eprintln!("{path} {key}: {off}");
                }
            }
            let Ok(bch) = h3d::Bch::parse(&bytes) else {
                continue;
            };
            let compat = bch.header().compat;
            for m in h3d::models(&bch).unwrap_or_default() {
                let Ok(m) = m else { continue };
                for m in &m.materials {
                    let Some(p) = &m.params else { continue };
                    if !seen.insert((p.name.clone(), p.at, format!("{:?}", p.light))) {
                        continue;
                    }
                    let l = p.light;
                    let named = |i: usize| p.lut_sets[i].is_some() && p.lut_samplers[i].is_some();
                    let on = [
                        l.flags >> 2 & 1 != 0,
                        l.flags >> 3 & 1 != 0,
                        l.fresnel != 0,
                        l.flags >> 4 & 1 != 0,
                    ];
                    count(format!("{compat:#04x} materials"), 1);
                    for (i, on) in on.into_iter().enumerate() {
                        let what = ["D0", "D1", "Fresnel", "reflection"][i];
                        match (on, named(i)) {
                            (true, true) => count(format!("{compat:#04x} {what}"), 1),
                            (true, false) => count(format!("{compat:#04x} {what} unnamed"), 1),
                            (false, true) => count(format!("{compat:#04x} {what} named, off"), 1),
                            _ => {}
                        }
                    }
                    if l.bump != 0 {
                        let unit = usize::from(l.bump_unit);
                        let there = m.textures.get(unit).is_some_and(Option::is_some);
                        count(format!("{compat:#04x} bump {} there {there}", l.bump), 1);
                    }
                }
            }
            if let Ok(models) = models_of(&bytes)
                && models.iter().any(|m| !m.table_keys().is_empty())
            {
                with_tables.push(path.clone());
            }
        }
        if with_tables.is_empty() {
            continue;
        }
        let index = project.texture_index();
        let step = with_tables.len().div_ceil(LOOKED_UP);
        for path in with_tables.iter().step_by(step) {
            let models = project.models(path).unwrap();
            let models: Vec<_> = models.iter().collect();
            let found = project.textures(path, &models, Some(&index)).unwrap();
            for key in models.iter().flat_map(|m| m.table_keys()) {
                let there = found.luts.contains_key(&key);
                count(format!("looked up, found {there}"), 1);
                if !there {
                    eprintln!("not found: {key} of {path}");
                }
            }
        }
    }
    for (what, n) in &counts {
        eprintln!("0x00 {what}: {n}");
    }
    // the tables of an object of Mario Golf's courses come with the hole it stands on
    let looked_up = |found: bool| {
        let n = counts.get(&format!("looked up, found {found}"));
        n.copied().unwrap_or(0)
    };
    assert!(looked_up(false) <= looked_up(true) / 5);
    // some materials switch on a table they do not name (a seventh of Mario Party: Star Rush's);
    // the Fresnel table is often left out
    for what in ["D0", "D1", "reflection"] {
        let sum = |end: &str| -> usize {
            (counts.iter().filter(|(k, _)| k.ends_with(end)))
                .map(|(_, n)| n)
                .sum()
        };
        let (named, unnamed) = (sum(&format!(" {what}")), sum(&format!(" {what} unnamed")));
        assert!(unnamed <= 5 + named / 6, "{what}: {unnamed} of {named}");
    }
}
