//! Opt-in: in the project at `CITRUSTOOL_GARC_MEMBER_PROJECT` (a scratch copy: this writes), every
//! sub-file of every GARC, and the first member of every pack, takes a one-byte change and is
//! restored; the archive must come back byte for byte with no original left. Prints counts only.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use citrustool_archive::{Address, format, lz11, members, pack, read_sub, read_tables};

const ORIGINALS: &str = ".citrus/test/original";

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.file_name().is_some_and(|n| n == ".citrus") {
            continue;
        }
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn change_and_restore(root: &Path, address: &str, before: &[u8]) {
    let mut bytes = members::read(root, address).unwrap();
    if bytes.is_empty() {
        return;
    }
    bytes[0] ^= 0xFF;
    let orig = Path::new(ORIGINALS);
    assert!(
        members::write(root, address, &bytes, orig).unwrap(),
        "{address}"
    );
    assert_eq!(members::read(root, address).unwrap(), bytes, "{address}");
    assert!(members::restore(root, address, orig).unwrap(), "{address}");
    let file = address.split_once("::").unwrap().0;
    assert_eq!(std::fs::read(root.join(file)).unwrap(), before, "{address}");
    assert!(!root.join(ORIGINALS).join(file).exists(), "{address}");
}

#[test]
fn real_members_change_and_restore() {
    let Some(root) = std::env::var_os("CITRUSTOOL_GARC_MEMBER_PROJECT") else {
        return;
    };
    let root = PathBuf::from(root);
    let mut files = Vec::new();
    walk(&root, &mut files);
    let (mut archives, mut subs, mut packed, mut packs) = (0, 0, 0, 0);
    for full in files {
        let rel = full
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if !members::is_member(&root, &format!("{rel}::0")) {
            continue;
        }
        archives += 1;
        let before = std::fs::read(&full).unwrap();
        let mut r = BufReader::new(File::open(&full).unwrap());
        let g = read_tables(&mut r).unwrap();
        for (e, entry) in g.entries.iter().enumerate() {
            for k in 0..entry.subs.len() {
                let a = Address {
                    file: rel.clone(),
                    entry: e,
                    sub: k,
                    member: None,
                };
                let stored = read_sub(&mut r, &g, e, k).unwrap();
                packed += usize::from(lz11::is_lz11(&stored));
                change_and_restore(&root, &format(&a), &before);
                subs += 1;
                if pack(&members::read(&root, &format(&a)).unwrap()).is_some() {
                    let m = Address {
                        member: Some(0),
                        ..a
                    };
                    change_and_restore(&root, &format(&m), &before);
                    packs += 1;
                }
            }
        }
    }
    println!("{archives} archives, {subs} sub-files ({packed} LZ11), {packs} packs: all restored");
}
