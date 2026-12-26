//! Opt-in: every GF texture under the projects in `CITRUSTOOL_PROJECTS_DIR` (a folder of project
//! folders), at any depth of their GARCs. Each is told apart by its content, read with all its
//! levels, and each image of a lossless format encodes back to its exact bytes. A walk keeps a
//! cache in the project, so run it on a copy or an overlay, with `--release`. Prints counts only.
//! Skipped without the variable.

use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::ArchiveError;
use citrustool_archive::members::{self, Step};
use citrustool_texture::project::Holder;
use citrustool_texture::{gftex, pica};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            files(&e.path(), out);
        } else if t.is_file() {
            out.push(e.path());
        }
    }
}

#[derive(Default)]
struct Sums {
    textures: usize,
    exact: usize,
    formats: BTreeMap<&'static str, usize>,
    seen: HashSet<u64>,
}

fn check(b: &[u8], address: &str, sums: &Mutex<Sums>) {
    // a member has no name of its own
    assert_eq!(Holder::of("", b), Some(Holder::GfTexture), "{address}");
    let t = &gftex::textures(b).unwrap()[0];
    let mut h = DefaultHasher::new();
    b[..t.offset + t.size].hash(&mut h);
    {
        let mut sums = sums.lock().unwrap();
        sums.textures += 1;
        if !sums.seen.insert(h.finish()) {
            return;
        }
        *sums.formats.entry(t.format.name()).or_default() += 1;
    }
    let (mut exact, mut at) = (0, t.offset);
    for level in 0..t.levels {
        let (w, h) = pica::level_size(t.width, t.height, level);
        let size = w * h * t.format.bits() / 8;
        let data = &b[at..at + size];
        let image = pica::decode(t.format, data, w, h).unwrap();
        if !t.format.lossy() {
            assert!(pica::encode(t.format, &image).unwrap() == data, "{address}");
            exact += 1;
        }
        at += size;
    }
    sums.lock().unwrap().exact += exact;
}

#[test]
fn every_gf_texture_reads_and_goes_back_byte_for_byte() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let root = game.path();
        let mut all = Vec::new();
        files(&root.join("0000/romfs"), &mut all);
        let next = AtomicUsize::new(0);
        let sums = Mutex::new(Sums::default());
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while let Some(path) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let file = path.strip_prefix(&root).unwrap().to_str().unwrap();
                        let walked = members::walk(&root, file, &mut |m| {
                            // by the magic and the section's name, not by the reader itself
                            let magic = m.head.get(..4).unwrap_or_default();
                            let dated = [[0x13, 0x12, 0x04, 0x15], [0x00, 0x04, 0x11, 0x14]];
                            if !dated.iter().any(|d| magic == d)
                                || m.head.get(8..15) != Some(b"texture")
                            {
                                return Step::Enter;
                            }
                            if !m.whole {
                                return Step::Whole;
                            }
                            check(m.head, m.address, &sums);
                            Step::Skip
                        });
                        // an empty file, a CRO and so on is no container
                        assert!(matches!(walked, Ok(()) | Err(ArchiveError::Missing(_))));
                    }
                });
            }
        });
        let sums = sums.into_inner().unwrap();
        eprintln!(
            "{}: {} textures, {} different, {} levels exact, {:?}",
            game.file_name().to_string_lossy(),
            sums.textures,
            sums.seen.len(),
            sums.exact,
            sums.formats
        );
    }
}
