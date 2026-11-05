//! Opt-in: every flow of the base projects in `CITRUSTOOL_CIA_DIR` reads, its ways lead to nodes, and
//! a new node keeps everything else. Skipped without the projects.

use std::path::Path;

use citrustool_text::flow::{self, Kind, Node};
use citrustool_text::project::TextProject;

const PROJECTS: [(&str, usize); 2] = [
    ("Animal Crossing - New Leaf - Welcome Amiibo v5.0.0", 426),
    ("Tomodachi Life v2.3.0", 2395),
];

#[test]
fn every_flow_reads_and_takes_a_new_node() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("no CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    for (name, want) in PROJECTS {
        let root = Path::new(&dir).join(name);
        if !root.is_dir() {
            continue;
        }
        let project = TextProject::open(&root, None).unwrap();
        let mut seen = 0;
        let mut out_of_range = 0;
        for entry in project.files() {
            if !entry.path.to_ascii_lowercase().ends_with(".msbf") {
                continue;
            }
            seen += 1;
            let (bytes, f) = project
                .flow(&entry.path)
                .unwrap_or_else(|e| panic!("{}: {e}", entry.path));
            for i in 0..f.nodes.len() {
                for t in f.targets(i) {
                    if t != flow::NOWHERE && usize::from(t) >= f.nodes.len() {
                        out_of_range += 1;
                    }
                }
            }
            let new = Node {
                kind: Kind::Event,
                variant: 0,
                params: [0, 0],
                next: flow::NOWHERE,
                a: 0,
                b: 0,
                c: 0,
            };
            let grown = flow::add_node(&bytes, &new, &[]).unwrap();
            let g = flow::read(&grown).unwrap();
            assert_eq!(g.nodes.len(), f.nodes.len() + 1, "{}", entry.path);
            assert_eq!(g.nodes[..f.nodes.len()], f.nodes[..], "{}", entry.path);
            assert_eq!(
                (&g.cases, &g.entries),
                (&f.cases, &f.entries),
                "{}",
                entry.path
            );
            assert_eq!(flow::apply(&bytes, &[]).unwrap(), bytes, "{}", entry.path);
        }
        eprintln!("{name}: {seen} flows, {out_of_range} ways out of range");
        assert_eq!(seen, want, "{name}");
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
fn damaged_flows_do_not_panic() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("no CITRUSTOOL_CIA_DIR; skipped");
        return;
    };
    let new = Node {
        kind: Kind::Event,
        variant: 0,
        params: [0, 0],
        next: flow::NOWHERE,
        a: 0,
        b: 0,
        c: 0,
    };
    for (name, _) in PROJECTS {
        let root = Path::new(&dir).join(name);
        if !root.is_dir() {
            continue;
        }
        let project = TextProject::open(&root, None).unwrap();
        for entry in project.files().iter().step_by(40) {
            if !entry.path.to_ascii_lowercase().ends_with(".msbf") {
                continue;
            }
            let (bytes, _) = project.flow(&entry.path).unwrap();
            damaged(&bytes, 30, |d| {
                if let Ok(f) = flow::read(d) {
                    for i in 0..f.nodes.len() {
                        let _ = f.targets(i);
                    }
                }
                let _ = flow::add_node(d, &new, &[]);
            });
        }
    }
}
