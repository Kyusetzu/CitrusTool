//! Opt-in: every CTPK under the projects in `CITRUSTOOL_PROJECTS_DIR` (a folder of project
//! folders), loose and inside containers. Each is listed, every texture decoded with all its
//! levels, and each stored image of a lossless format encoded back to its exact bytes. Prints
//! counts only. Skipped without the variable; run it with `--release`.

use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use citrustool_texture::ctpk;
use citrustool_texture::pica;
use citrustool_texture::project::TextureProject;

#[test]
fn every_package_reads_and_goes_back_byte_for_byte() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    let mut roots: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("citrus.toml").is_file())
        .collect();
    roots.sort();
    let mut seen = HashSet::new();
    let mut wrong = Vec::new();
    let mut formats: BTreeMap<&str, usize> = BTreeMap::new();
    for root in roots {
        let project = TextureProject::open(&root).unwrap();
        let (mut loose, mut inside, mut images, mut exact) = (0, 0, 0, 0);
        let mut doubled = 0;
        for file in project.files() {
            if !file.holder.is_ctpk() {
                continue;
            }
            if file.path.contains("::") {
                inside += 1;
            } else {
                loose += 1;
            }
            let read = project
                .stored(&file.path)
                .and_then(|s| Ok((ctpk::textures(&s.bytes)?, s.bytes)));
            let (textures, bytes) = match read {
                Ok(read) => read,
                // one archive of Mario Tennis Open holds two members of one name
                Err(why) if why.to_string().contains("names more than one member") => {
                    doubled += 1;
                    continue;
                }
                Err(why) => {
                    wrong.push(format!("{}: {why}", file.path));
                    continue;
                }
            };
            let mut h = DefaultHasher::new();
            bytes.hash(&mut h);
            if !seen.insert(h.finish()) {
                continue;
            }
            for t in &textures {
                images += 1;
                *formats.entry(t.format.name()).or_default() += 1;
                let mut at = t.offset;
                for level in 0..t.levels {
                    let (w, h) = pica::level_size(t.width, t.height, level);
                    let size = w * h * t.format.bits() / 8;
                    let data = &bytes[at..at + size];
                    at += size;
                    let image = pica::decode(t.format, data, w, h).unwrap();
                    if t.format.lossy() {
                        continue;
                    }
                    if pica::encode(t.format, &image).unwrap() == data {
                        exact += 1;
                    } else {
                        wrong.push(format!("{}: {} level {level}", file.path, t.name));
                    }
                }
                let image = pica::decode(
                    t.format,
                    &bytes[t.offset..t.offset + t.size],
                    t.width,
                    t.height,
                )
                .unwrap();
                let new = ctpk::replace(&bytes, t, &image).unwrap();
                assert_eq!(new.len(), bytes.len());
                assert_eq!(ctpk::textures(&new).unwrap(), textures);
            }
        }
        if loose + inside > 0 {
            eprintln!(
                "{}: {loose} loose, {inside} inside, {images} new textures, {exact} levels exact, \
                 {doubled} under a name of two members",
                root.file_name().unwrap().to_string_lossy()
            );
        }
    }
    eprintln!("{} different packages, {formats:?}", seen.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
