//! Real check of BCH material edits against the sample projects (`$CITRUSTOOL_CIA_DIR/projects/`,
//! read only; skipped without it). Opt-in: run it in release with
//! `cargo test --release -p citrustool-model --test real_bch_write -- --ignored --nocapture`.
//!
//! Every distinct BCH (by its bytes) at any depth, found as the texture real check finds them,
//! whose compat value has its materials read: in its first model with a material, the first
//! material's diffuse colour is changed; every constant colour a stage's selector picks is
//! changed in turn (stale stage constants counted); the blend colour is changed where 0x103 is
//! set; and the first mesh with a visibility bit is toggled (0x22; elsewhere refused). Each edit, in memory, must read
//! back, and only the words it names may differ. The meshes hidden at load and those with no
//! bit read are counted. Only counts are printed: no names, paths or addresses.

use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::members::{self, Hooks, MAX_MEMBER, Seen, Step};
use citrustool_archive::wrap;
use citrustool_h3d::{self as h3d, Section, Slot, Support};
use citrustool_model::bch_write::edit_noted;
use citrustool_model::patch::{ColorEdit, ColorSlot, Edits};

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

const STAGE_CONSTANTS: [u16; 6] = [0x0C3, 0x0CB, 0x0D3, 0x0DB, 0x0F3, 0x0FB];

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

/// A colour word that differs from `old` in every colour byte, as floats.
fn other(old: u32) -> (u32, [f32; 4]) {
    let new = old ^ 0x00FF_FFFF;
    (new, new.to_le_bytes().map(|v| f32::from(v) / 255.0))
}

/// Whether every byte where `a` and `b` differ lies in one of the words at `words`.
fn only(a: &[u8], b: &[u8], words: &[usize]) -> bool {
    a.len() == b.len()
        && (0..a.len())
            .filter(|&i| a[i] != b[i])
            .all(|i| words.iter().any(|w| (*w..*w + 4).contains(&i)))
}

/// One BCH: its first material's colours and its first mesh's bit, each edited and read back.
fn check(b: &[u8], seen: &Mutex<HashSet<(u64, usize)>>, t: &mut Tally) {
    let Some(compat) = b.get(4).copied() else {
        return;
    };
    if h3d::support(compat, Slot::Materials) != Support::Read
        || h3d::support(compat, Slot::Models) != Support::Read
    {
        return;
    }
    if !seen.lock().unwrap().insert(hash_of(b)) {
        return;
    }
    let c = format!("{compat:#04x}");
    let extent = h3d::stated_extent(b).map_or(b.len(), |e| (e as usize).min(b.len()));
    let b = &b[..extent];
    let Ok(bch) = h3d::Bch::parse(b) else {
        return t.add(format!("{c} does not parse"));
    };
    let Ok(models) = h3d::models(&bch) else {
        return t.add(format!("{c} model slot not read"));
    };
    let main = bch.span(Section::Main).offset as usize;
    let commands = bch.span(Section::Commands).offset as usize;
    // what each read model holds at load, over every model of the file
    let mut lists = HashSet::new();
    let mut shared = false;
    for m in models.iter().flatten() {
        for x in &m.materials {
            if let Some(p) = &x.params
                && !lists.insert(p.list)
            {
                shared = true;
            }
        }
        for mesh in &m.meshes {
            match m.shown(mesh) {
                Some(true) => t.add(format!("{c} meshes shown at load")),
                Some(false) => t.add(format!("{c} meshes hidden at load")),
                None => t.add(format!("{c} meshes with no bit read")),
            }
        }
    }
    if shared {
        t.add(format!("{c} files with a command list two materials share"));
    }
    let Some(m) = models
        .iter()
        .flatten()
        .find(|m| m.materials.first().is_some_and(|x| x.params.is_some()))
    else {
        return t.add(format!("{c} files with no material to edit"));
    };
    let Ok(read) = citrustool_model::bch::read(b) else {
        return t.fail(format!("{c} scene not read"));
    };
    let Some(scene) = read.models.iter().find(|s| s.name == m.name) else {
        return t.fail(format!("{c} model not in the scene"));
    };
    t.add(format!("{c} files"));
    let material = &m.materials[0];
    let p = material.params.as_ref().unwrap();
    let base = main + p.at as usize;
    let list = commands + p.list.0 as usize;
    let colour = |slot, rgba| Edits {
        colors: vec![ColorEdit {
            material: material.name.clone(),
            slot,
            rgba,
        }],
        ..Edits::default()
    };
    let reread = |out: &[u8]| -> Option<h3d::H3dParams> {
        let bch = h3d::Bch::parse(out).ok()?;
        let models = h3d::models(&bch).ok()?;
        let m = models.into_iter().flatten().find(|x| x.name == m.name)?;
        m.materials.into_iter().next()?.params
    };
    // diffuse
    let (new, rgba) = other(p.colors[2]);
    match edit_noted(b, &m.name, &colour(ColorSlot::Diffuse, rgba)) {
        Ok(e) if !e.notes.is_empty() => t.fail(format!("{c} diffuse: notes")),
        Ok(e) if !only(b, &e.bytes, &[base + 96]) => t.fail(format!("{c} diffuse: other bytes")),
        Ok(e) => match reread(&e.bytes) {
            Some(after) if after.colors[2] == new => {
                t.add(format!("{c} diffuse edited and read back"));
            }
            _ => t.fail(format!("{c} diffuse: not read back")),
        },
        Err(e) => t.fail(format!(
            "{c} diffuse: {}",
            scrub(&e.to_string(), m, material)
        )),
    }
    // every constant a stage picks
    let picked: Vec<u32> = {
        let mut v: Vec<u32> = (0..6).map(|s| p.selector >> (4 * s) & 0xF).collect();
        v.retain(|n| *n < 6);
        v.sort_unstable();
        v.dedup();
        v
    };
    for n in picked {
        let (new, rgba) = other(p.constants[n as usize]);
        let mut words = vec![base + 108 + 4 * n as usize];
        let mut stage_words = 0;
        for s in (0..6).filter(|&s| p.selector >> (4 * s) & 0xF == n) {
            let found = h3d::command_words(b, list, p.list.1 as usize, STAGE_CONSTANTS[s]).unwrap();
            stage_words += found.len();
            words.extend(found.iter().map(|w| w.at));
        }
        match edit_noted(b, &m.name, &colour(ColorSlot::Constant(n as u8), rgba)) {
            Ok(e) if !only(b, &e.bytes, &words) => t.fail(format!("{c} constant: other bytes")),
            Ok(e) => {
                let written = words[1..]
                    .iter()
                    .filter(|&&w| word(&e.bytes, w) == new)
                    .count();
                let stale = e.notes.len();
                if written + stale != stage_words {
                    t.fail(format!("{c} constant: words neither written nor reported"));
                }
                match reread(&e.bytes) {
                    Some(after) if after.constants[n as usize] == new => {
                        t.add(format!("{c} constants edited and read back"));
                    }
                    _ => t.fail(format!("{c} constant: not read back")),
                }
                for _ in 0..written {
                    t.add(format!("{c} stage constants written"));
                }
                for note in &e.notes {
                    let why = note.rsplit(": ").next().unwrap_or("");
                    t.add(format!("{c} stage constants left (reported): {why}"));
                }
            }
            Err(e) => t.fail(format!(
                "{c} constant: {}",
                scrub(&e.to_string(), m, material)
            )),
        }
    }
    // the blend colour where 0x103 is set
    if p.register(0x103).is_some() {
        let (new, rgba) = other(p.blend_color);
        let found = h3d::command_words(b, list, p.list.1 as usize, 0x103).unwrap();
        let mut words = vec![base + 132];
        words.extend(found.iter().map(|w| w.at));
        match edit_noted(b, &m.name, &colour(ColorSlot::Blend, rgba)) {
            Ok(e) if !only(b, &e.bytes, &words) => t.fail(format!("{c} blend: other bytes")),
            Ok(e) => {
                let written = words[1..]
                    .iter()
                    .filter(|&&w| word(&e.bytes, w) == new)
                    .count();
                if written + e.notes.len() != found.len() {
                    t.fail(format!("{c} blend: words neither written nor reported"));
                }
                match reread(&e.bytes) {
                    Some(after) if after.blend_color == new => {
                        t.add(format!("{c} blend edited and read back"));
                    }
                    _ => t.fail(format!("{c} blend: not read back")),
                }
                for _ in &e.notes {
                    t.add(format!("{c} blend 0x103 left (reported)"));
                }
            }
            Err(e) => t.fail(format!("{c} blend: {}", scrub(&e.to_string(), m, material))),
        }
    }
    // visibility is read in 0x22 alone: elsewhere its edit is refused
    if compat != 0x22 && !scene.meshes.is_empty() {
        let e = Edits {
            shown: vec![(scene.meshes[0].name.clone(), false)],
            ..Edits::default()
        };
        match edit_noted(b, &m.name, &e) {
            Err(e) if e.to_string().contains("visibility: not read yet") => {
                t.add(format!("{c} visibility refused: not read yet"));
            }
            _ => t.fail(format!("{c} visibility: not refused")),
        }
    }
    // the first mesh with a bit, toggled
    if let Some(i) = m.meshes.iter().position(|x| m.shown(x).is_some()) {
        let was = m.shown(&m.meshes[i]).unwrap();
        let name = scene.meshes[i].name.clone();
        let e = Edits {
            shown: vec![(name.clone(), !was)],
            ..Edits::default()
        };
        match edit_noted(b, &m.name, &e) {
            Ok(e) => {
                let changed = (0..b.len()).filter(|&k| b[k] != e.bytes[k]).count();
                let after = citrustool_model::bch::read(&e.bytes).ok();
                let back = after
                    .as_ref()
                    .and_then(|r| r.models.iter().find(|s| s.name == m.name))
                    .map(|s| s.meshes[i].visible);
                if changed > 1 {
                    t.fail(format!("{c} visibility: more than one byte"));
                } else if back != Some(!was) {
                    t.fail(format!("{c} visibility: not read back"));
                } else {
                    t.add(format!("{c} visibility toggled and read back"));
                }
                for _ in &e.notes {
                    t.add(format!(
                        "{c} visibility: other meshes on the bit (reported)"
                    ));
                }
            }
            Err(e) => t.fail(format!(
                "{c} visibility: {}",
                scrub(&e.to_string(), m, material)
            )),
        }
    }
}

/// An error without the model's or material's name.
fn scrub(why: &str, m: &h3d::H3dModel, x: &h3d::H3dMaterial) -> String {
    let mut why = why.to_string();
    for name in [&m.name, &x.name] {
        if !name.is_empty() {
            why = why.replace(name.as_str(), "<name>");
        }
    }
    why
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
fn bch_material_edits_write_back_in_place_in_the_samples() {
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
    assert!(files > 0, "no BCH with materials found");
    assert!(t.errors.is_empty(), "{:#?}", t.errors);
}
