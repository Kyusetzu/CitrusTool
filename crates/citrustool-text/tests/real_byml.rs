//! Opt-in: every BYML under the projects in `CITRUSTOOL_PROJECTS_DIR` (a folder of project
//! folders), loose or in an archive, goes to YAML and back byte for byte, and each number in it
//! takes a new value and its old one again. It only reads. Prints counts only. Skipped without
//! the variable.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use citrustool_archive::members;
use citrustool_text::byml;

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn hash(b: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

/// `yaml` with every whole number one higher, and how many there are.
fn counted_up(yaml: &str) -> (String, usize) {
    let (mut out, mut numbers) = (String::new(), 0);
    for line in yaml.lines() {
        let at = line.rfind(' ').map_or(0, |i| i + 1);
        match line[at..].parse::<i32>() {
            Ok(n) if at > 0 && !line.ends_with('"') => {
                numbers += 1;
                out.push_str(&format!("{}{}\n", &line[..at], n.wrapping_add(1)));
            }
            _ => out.push_str(&format!("{line}\n")),
        }
    }
    (out, numbers)
}

fn problem_of(b: &[u8], numbers: &mut usize) -> Result<(), String> {
    let yaml = byml::to_yaml(b).map_err(|e| e.to_string())?;
    let back = byml::from_yaml(b, &yaml).map_err(|e| e.to_string())?;
    if back != b {
        return Err("other bytes".into());
    }
    let (up, n) = counted_up(&yaml);
    *numbers += n;
    let changed = byml::from_yaml(b, &up).map_err(|e| format!("changed: {e}"))?;
    if changed.len() != b.len() || (n > 0) == (changed == b) {
        return Err("a change that is none, or moves something".into());
    }
    if byml::to_yaml(&changed).map_err(|e| e.to_string())? != up {
        return Err("another text after a change".into());
    }
    if byml::from_yaml(&changed, &yaml).map_err(|e| e.to_string())? != b {
        return Err("not undone".into());
    }
    Ok(())
}

#[test]
fn every_byml_goes_through_yaml_byte_for_byte() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        return;
    };
    let mut files = Vec::new();
    walk(Path::new(&dir), &mut files);
    let (mut archives, mut seen) = (HashSet::new(), HashSet::new());
    let (mut all, mut bytes, mut numbers, mut others, mut large) = (0, 0, 0, 0, 0);
    let mut problems = Vec::new();
    let mut check = |name: &str, b: &[u8]| {
        all += 1;
        if seen.insert(hash(b)) {
            bytes += b.len();
            if let Err(why) = problem_of(b, &mut numbers) {
                problems.push(format!("{name}: {why}"));
            }
        }
    };
    for path in files {
        let name = path.to_string_lossy().into_owned();
        // the largest archive of such files is far below this
        if path.metadata().map_or(true, |m| m.len() > 32 << 20) {
            large += 1;
            continue;
        }
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        if b.starts_with(b"YB") {
            check(&name, &b);
            continue;
        }
        if !b.starts_with(b"Yaz0") && !b.starts_with(b"NARC") && !b.starts_with(b"SARC")
            || !archives.insert(hash(&b))
        {
            continue;
        }
        // a packed file that is no archive
        let Ok(b) = members::top_plain(&name, b) else {
            others += 1;
            continue;
        };
        let mut inside = Vec::new();
        members::walk_in(&name, &b, &mut |m| {
            if m.head.starts_with(b"YB") {
                inside.push(m.address.to_string());
                return members::Step::Skip;
            }
            members::Step::Enter
        });
        for address in inside {
            match members::read_in(&address, &b) {
                Ok(b) => check(&address, &b),
                Err(e) => panic!("{address}: {e}"),
            }
        }
    }
    let distinct = seen.len();
    // for a sum over parts that ran on their own
    if let Some(list) = std::env::var_os("CITRUSTOOL_HASHES") {
        let lines: String = seen.iter().map(|h| format!("{h:016x}\n")).collect();
        std::fs::write(list, lines).unwrap();
    }
    println!(
        "RESULT {all} files, {distinct} distinct, {bytes} bytes, {numbers} whole numbers, {} archives, {others} packed files that are none, {large} files over 32 MiB not looked at, {} problems",
        archives.len() - others,
        problems.len()
    );
    assert!(
        problems.is_empty(),
        "{} problems: {:#?}",
        problems.len(),
        &problems[..problems.len().min(12)]
    );
}
