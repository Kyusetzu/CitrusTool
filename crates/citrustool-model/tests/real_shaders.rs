//! Opt-in: every shader of the base projects in `CITRUSTOOL_CIA_DIR` goes through text and comes back
//! the same, and particle names read. Skipped without the projects.

use std::path::Path;

use citrustool_model::project::ModelProject;
use citrustool_model::{cgfx, shader};

const PROJECTS: [(&str, usize, usize); 2] = [
    ("Animal Crossing - New Leaf - Welcome Amiibo v5.0.0", 11, 8),
    ("Tomodachi Life v2.3.0", 6, 2),
];

/// What went through: programs, words not known as instructions.
fn through(path: &str, bytes: &[u8]) -> (usize, usize) {
    let mut count = (0, 0);
    for p in shader::programs(bytes) {
        count.0 += 1;
        let text = shader::listing(bytes, &p);
        count.1 += text.lines().filter(|l| l.contains(": word 0x")).count();
        let mut same = bytes.to_vec();
        shader::write_listing(&mut same, &p, &text).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(same, bytes, "{path}");
    }
    count
}

#[test]
fn every_shader_goes_through_text_and_comes_back() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("no CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    for (name, loose, embedded) in PROJECTS {
        let root = Path::new(&dir).join(name);
        if !root.is_dir() {
            continue;
        }
        let project = ModelProject::open(&root).unwrap();
        let files = project.shader_files();
        assert_eq!(files.len(), loose, "{name}");
        let (mut programs, mut unknown) = (0, 0);
        for path in &files {
            let (a, b) = through(path, &project.shader_bytes(path).unwrap());
            programs += a;
            unknown += b;
        }
        let (mut in_models, mut particles) = (0, 0);
        for path in project.cgfx_with_shaders() {
            let (a, b) = through(&path, &project.read(&path).unwrap());
            in_models += a;
            unknown += b;
        }
        for path in project.files() {
            if let Ok(bytes) = project.read(&path) {
                particles += cgfx::particle_names(&bytes).map_or(0, |n| n.len());
            }
        }
        eprintln!(
            "{name}: {programs} programs and {in_models} in models, {unknown} unknown words, \
             {particles} particle names"
        );
        assert_eq!(in_models, embedded, "{name}");
    }
}

/// Damaged copies of `bytes`, the same ones each run.
fn damaged(bytes: &[u8], rounds: usize, mut check: impl FnMut(&[u8])) {
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    for _ in 0..rounds {
        let mut hurt = bytes.to_vec();
        for _ in 0..1 + next() % 8 {
            let at = next() % hurt.len();
            hurt[at] = next() as u8;
        }
        if next() % 8 == 0 {
            hurt.truncate(next() % hurt.len());
        }
        check(&hurt);
    }
}

#[test]
fn damaged_shaders_do_not_panic() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("no CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    for (name, _, _) in PROJECTS {
        let root = Path::new(&dir).join(name);
        if !root.is_dir() {
            continue;
        }
        let project = ModelProject::open(&root).unwrap();
        for path in project.shader_files() {
            let bytes = project.shader_bytes(&path).unwrap();
            damaged(&bytes, 200, |d| {
                for p in shader::programs(d) {
                    let text = shader::listing(d, &p);
                    let mut out = d.to_vec();
                    let _ = shader::write_listing(&mut out, &p, &text);
                }
            });
        }
    }
}
