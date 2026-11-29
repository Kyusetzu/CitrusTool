//! Real check of the FARC name set against the sample projects (`$CITRUSTOOL_CIA_DIR/projects/`,
//! read only): for each project with a hashed FARC, the set [`farc_names::collect`] gathers
//! (nothing is written) is matched against the hashes of its hashed FARCs. Counts the distinct
//! hashes, those resolved within each project, and those a set pooled over all projects
//! resolves. Prints counts only; run with `--release -- --ignored`.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use citrustool::front::farc_names::{self, FarcNames};
use citrustool_archive::container::{self, Kind};
use citrustool_archive::farc::{self, NameSet};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == ".citrus") {
            continue;
        }
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            walk(&p, out);
        } else if t.is_file() {
            out.push(p);
        }
    }
}

/// The hashes of the hashed FARCs among `files`.
fn hashes(files: &[PathBuf]) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    for p in files {
        let mut magic = [0u8; 4];
        if File::open(p)
            .and_then(|mut f| f.read_exact(&mut magic))
            .is_err()
            || &magic != farc::MAGIC
        {
            continue;
        }
        let len = fs::metadata(p).unwrap().len();
        let mut r = BufReader::new(File::open(p).unwrap());
        if let Ok(m) = container::list(Kind::Farc, &mut r, len) {
            out.extend(m.iter().filter_map(|m| m.hash));
        }
    }
    out
}

#[test]
#[ignore = "needs CITRUSTOOL_CIA_DIR with the sample projects"]
fn real_farc_names() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        panic!("CITRUSTOOL_CIA_DIR is not set");
    };
    let projects = Path::new(&dir).join("projects");
    let mut all_hashes = BTreeSet::new();
    let mut resolved_per_project = BTreeSet::new();
    let mut resolved_sum = 0usize;
    let mut pooled_names: Vec<String> = Vec::new();
    let mut with_hashed = 0usize;
    let mut set_sizes = Vec::new();
    let started = std::time::Instant::now();
    let mut dirs: Vec<PathBuf> = fs::read_dir(&projects)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for root in &dirs {
        let mut files = Vec::new();
        walk(root, &mut files);
        let h = hashes(&files);
        if h.is_empty() {
            continue;
        }
        with_hashed += 1;
        let names = farc_names::collect(root);
        set_sizes.push(names.len());
        let here: BTreeSet<u32> = h
            .iter()
            .copied()
            .filter(|&x| names.name_of(x).is_some())
            .collect();
        resolved_sum += here.len();
        resolved_per_project.extend(here);
        pooled_names.extend(names.names().map(str::to_string));
        all_hashes.extend(h);
    }
    let pooled = FarcNames::from_names(pooled_names);
    let resolved_pooled = all_hashes
        .iter()
        .filter(|&&x| pooled.name_of(x).is_some())
        .count();
    println!("projects with a hashed FARC: {with_hashed}");
    println!("name set sizes: {set_sizes:?}");
    println!("distinct hashes: {}", all_hashes.len());
    println!(
        "resolved within their project (distinct over all): {}",
        resolved_per_project.len()
    );
    println!("resolved within their project (summed per project): {resolved_sum}");
    println!("resolved by the pooled set: {resolved_pooled}");
    println!("seconds: {}", started.elapsed().as_secs());
    assert!(with_hashed > 0);
}
