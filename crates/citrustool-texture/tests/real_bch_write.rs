//! Real check of BCH texture writes against the sample projects (`$CITRUSTOOL_CIA_DIR/projects/`,
//! read only; skipped without it). Opt-in: run it in release with
//! `cargo test --release -p citrustool-texture --test real_bch_write -- --ignored --nocapture`.
//!
//! Every distinct BCH (by its bytes) at any depth, found as the h3d real check finds them
//! (loose files, loose files behind a codec, every member of every container through
//! `members::walk_admitted` with whole views and no walk cache, so nothing is written), whose
//! compat value has its textures read: the first texture that reads is decoded and encoded
//! again to its own pixels through [`bch::pixels`] and written with [`bch::replace`], in memory.
//! The file must read back with an identical texture list (the textures and the ones that fail),
//! and only that texture's bytes may differ. Only counts are printed: no names, paths or
//! addresses.

use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::members::{self, Hooks, MAX_MEMBER, Seen, Step};
use citrustool_archive::wrap;
use citrustool_h3d::{self as h3d, Slot, Support};
use citrustool_texture::bch;
use citrustool_texture::pica;

fn files(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == ".citrus") {
            continue;
        }
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            files(&p, out);
        } else if t.is_file() {
            out.push((p, e.metadata().map_or(0, |m| m.len())));
        }
    }
}

#[derive(Default)]
struct Tally {
    counts: BTreeMap<String, u64>,
    errors: BTreeMap<String, u64>,
}

impl Tally {
    fn add(&mut self, key: impl Into<String>) {
        *self.counts.entry(key.into()).or_default() += 1;
    }
    fn fail(&mut self, why: impl Into<String>) {
        *self.errors.entry(why.into()).or_default() += 1;
    }
    fn merge(&mut self, other: Tally) {
        for (k, v) in other.counts {
            *self.counts.entry(k).or_default() += v;
        }
        for (k, v) in other.errors {
            *self.errors.entry(k).or_default() += v;
        }
    }
}

fn hash_of(b: &[u8]) -> (u64, usize) {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.hash(&mut h);
    (h.finish(), b.len())
}

/// One BCH: its first texture encoded again to its own pixels, written and read back.
fn check(b: &[u8], seen: &Mutex<HashSet<(u64, usize)>>, t: &mut Tally) {
    let Some(compat) = b.get(4).copied() else {
        return;
    };
    if h3d::support(compat, Slot::Textures) != Support::Read {
        return;
    }
    if !seen.lock().unwrap().insert(hash_of(b)) {
        return;
    }
    let c = format!("{compat:#04x}");
    let extent = h3d::stated_extent(b).map_or(b.len(), |e| (e as usize).min(b.len()));
    let Ok(before) = bch::read(&b[..extent]) else {
        t.add(format!("{c} texture slot not read"));
        return;
    };
    let Some(first) = before.textures.first() else {
        t.add(format!("{c} no texture"));
        return;
    };
    t.add(format!("{c} files"));
    let level0 = first.width * first.height * first.format.bits() / 8;
    let image = match b
        .get(first.offset..first.offset + level0)
        .map(|px| pica::decode(first.format, px, first.width, first.height))
    {
        Some(Ok(image)) => image,
        Some(Err(e)) => return t.fail(format!("{c} decode: {e}")),
        None => return t.fail(format!("{c} level 0 runs past the file")),
    };
    let out = match bch::pixels(b, first, &image).and_then(|d| bch::replace(b, first, &d)) {
        Ok(out) => out,
        Err(e) => {
            // the reason without any texture's name
            let mut why = e.to_string();
            let names = before.textures.iter().map(|x| &x.name);
            for name in names.chain(before.failed.iter().map(|(n, _)| n)) {
                if !name.is_empty() {
                    why = why.replace(name.as_str(), "<name>");
                }
            }
            return t.fail(format!("{c} not written: {why}"));
        }
    };
    t.add(format!("{c} re-encoded"));
    let (at, end) = (first.offset, first.offset + first.size);
    if out.len() != b.len() || out[..at] != b[..at] || out[end..] != b[end..] {
        return t.fail(format!("{c} bytes outside the texture changed"));
    }
    if out[at..end] == b[at..end] {
        t.add(format!("{c} pixels unchanged by the re-encode"));
    }
    match bch::read(&out[..extent]) {
        Ok(after) if after.textures == before.textures && after.failed == before.failed => {
            t.add(format!("{c} read back identical"));
        }
        Ok(_) => t.fail(format!("{c} texture list differs")),
        Err(e) => t.fail(format!("{c} not read back: {e}")),
    }
}

/// Every BCH of one project file: the file itself (plain or behind a codec) and every member.
fn visit(
    root: &Path,
    rel: &str,
    path: &Path,
    len: u64,
    seen: &Mutex<HashSet<(u64, usize)>>,
    t: &mut Tally,
) {
    let mut head = [0u8; 16];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    let head = &head[..n];
    let maybe = h3d::is_bch(head)
        || (len <= MAX_MEMBER && (wrap::detect(head).is_some() || wrap::by_type(head).is_some()));
    if maybe && let Ok(b) = std::fs::read(path) {
        if h3d::is_bch(&b) {
            check(&b, seen, t);
        } else if wrap::detect(&b).is_some()
            && let Ok((Some(_), plain)) = wrap::unwrap(&b)
            && h3d::is_bch(&plain)
        {
            check(&plain, seen, t);
        }
    }
    let mut listed = |_: &str, _, _: &[citrustool_archive::Member], _: bool| {};
    let mut admit = |_: &str, _: u64| true;
    let mut hooks = Hooks {
        admit: &mut admit,
        listed: &mut listed,
        whole: true,
    };
    let _ = members::walk_admitted(root, rel, false, &mut hooks, &mut |s: &Seen| {
        if !h3d::is_bch(s.head) {
            return Step::Enter;
        }
        check(s.head, seen, t);
        Step::Skip
    });
}

#[test]
#[ignore = "real check over the sample projects"]
fn bch_textures_write_back_in_place_in_the_samples() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        eprintln!("CITRUSTOOL_CIA_DIR not set; skipped");
        return;
    };
    let projects = Path::new(&dir).join("projects");
    if !projects.is_dir() {
        eprintln!("no projects in CITRUSTOOL_CIA_DIR; skipped");
        return;
    }
    let mut roots: Vec<PathBuf> = std::fs::read_dir(&projects)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    roots.sort();
    let mut jobs = Vec::new();
    for (i, root) in roots.iter().enumerate() {
        let mut found = Vec::new();
        files(root, &mut found);
        for (path, len) in found {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if rel != "citrus.toml" {
                jobs.push((i, rel, path, len));
            }
        }
    }
    jobs.sort_by_key(|j| std::cmp::Reverse(j.3));
    let seen = Mutex::default();
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    let mut t = Tally::default();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut t = Tally::default();
                    loop {
                        let k = next.fetch_add(1, Ordering::Relaxed);
                        let Some((i, rel, path, len)) = jobs.get(k) else {
                            break;
                        };
                        visit(&roots[*i], rel, path, *len, &seen, &mut t);
                    }
                    t
                })
            })
            .collect();
        for h in handles {
            t.merge(h.join().unwrap());
        }
    });
    println!("{} project files", jobs.len());
    for (k, v) in &t.counts {
        println!("{v:>10}  {k}");
    }
    for (k, v) in &t.errors {
        println!("{v:>10}  FAILED {k}");
    }
    let files: u64 = t
        .counts
        .iter()
        .filter(|(k, _)| k.ends_with(" files"))
        .map(|(_, v)| v)
        .sum();
    assert!(files > 0, "no BCH with textures found");
    assert!(t.errors.is_empty(), "{:#?}", t.errors);
}
