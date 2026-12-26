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
//! bit read are counted.
//!
//! The mesh check: in every distinct BCH whose models read, the first model with a mesh is
//! exported to GLB and its first mesh imported back from it. In place, it must read back with the
//! same index count, the other meshes as they were, and only that mesh's buffers, count words
//! and box may differ; refusals are counted by reason. Only counts are printed: no names, paths
//! or addresses.
//!
//! The growth check (0x22): the first mesh comes back with one triangle more; it grows or fits,
//! reads back with it, and the grown file passes the relocation check.
//!
//! The animation check (criterion 5): see [`anim_check`].

use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::members::{self, Hooks, MAX_MEMBER, Seen, Step};
use citrustool_archive::wrap;
use citrustool_h3d::{self as h3d, Section, Slot, Support};
use citrustool_model::bch_write::{edit_noted, import};
use citrustool_model::export::{Format, Options};
use citrustool_model::import::{ImportOptions, Level};
use citrustool_model::patch::{ColorEdit, ColorSlot, Edits};
use citrustool_model::render::Textures;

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
    // 0x04's parameters read since plan A, but its edits are refused: left out as before
    if h3d::support(compat, Slot::Materials) != Support::Read
        || h3d::support(compat, Slot::Models) != Support::Read
        || compat == 0x04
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
    let (new, rgba) = other(p.colors.unwrap()[2]);
    match edit_noted(b, &m.name, &colour(ColorSlot::Diffuse, rgba)) {
        Ok(e) if !e.notes.is_empty() => t.fail(format!("{c} diffuse: notes")),
        Ok(e) if !only(b, &e.bytes, &[base + 96]) => t.fail(format!("{c} diffuse: other bytes")),
        Ok(e) => match reread(&e.bytes) {
            Some(after) if after.colors.is_some_and(|c| c[2] == new) => {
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
type Check = fn(&[u8], &Mutex<HashSet<(u64, usize)>>, &mut Tally);

fn visit(
    check: Check,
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

/// Runs `check` over every distinct BCH of the sample projects; None without them.
fn run(check: Check) -> Option<Tally> {
    let dir = std::env::var_os("CITRUSTOOL_CIA_DIR")?;
    let projects = Path::new(&dir).join("projects");
    if !projects.is_dir() {
        eprintln!("no projects in CITRUSTOOL_CIA_DIR; skipped");
        return None;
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
                        visit(check, &roots[*i], rel, path, *len, &seen, &mut t);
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
    Some(t)
}

/// Prints the counts and fails on any failure.
fn report(t: &Tally) {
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
    assert!(files > 0, "no BCH found");
    assert!(t.errors.is_empty(), "{:#?}", t.errors);
}

#[test]
#[ignore = "real check over the sample projects"]
fn bch_material_edits_write_back_in_place_in_the_samples() {
    let Some(t) = run(check) else {
        eprintln!("CITRUSTOOL_CIA_DIR not set; skipped");
        return;
    };
    report(&t);
}

/// An import report's reason without the model's, its meshes' or its bones' names: the slots
/// the reasons put a name in, then every longer name as a whole word.
fn scrub_names(why: &str, m: &citrustool_model::scene::Model) -> String {
    let mut why = why.to_string();
    for (before, ends) in [
        ("the bone ", &[' ', ','][..]),
        ("another mesh (", &[')'][..]),
    ] {
        let mut out = String::new();
        let mut rest = why.as_str();
        while let Some(at) = rest.find(before) {
            let from = at + before.len();
            let Some(len) = rest[from..].find(ends) else {
                break;
            };
            out.push_str(&rest[..from]);
            out.push_str("<name>");
            rest = &rest[from + len..];
        }
        out.push_str(rest);
        why = out;
    }
    if let Some(at) = why.find(" has no mesh to export") {
        why = format!("<name>{}", &why[at..]);
    }
    let mut names: Vec<&str> = std::iter::once(m.name.as_str())
        .chain(m.meshes.iter().map(|x| x.name.as_str()))
        .chain(m.bones.iter().map(|b| b.name.as_str()))
        .filter(|n| n.len() > 5)
        .collect();
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    for n in names {
        let mut out = String::new();
        let mut rest = why.as_str();
        while let Some(at) = rest.find(n) {
            let whole =
                !word(rest[..at].chars().next_back()) && !word(rest[at + n.len()..].chars().next());
            out.push_str(&rest[..at]);
            out.push_str(if whole { "<name>" } else { n });
            rest = &rest[at + n.len()..];
        }
        out.push_str(rest);
        why = out;
    }
    why
}

/// Whether a main word of `flag` is followed by an index count in `compat`: 0x22's flags 7 and
/// 8, 0x08's 8 and 9 (survey §12.3, §13.7).
fn count_pair(compat: u8, flag: u8) -> bool {
    matches!((compat, flag), (0x22, 7 | 8) | (0x08, 8 | 9))
}

/// One BCH: its first model with a mesh exported to GLB, and that model's first mesh brought
/// back from it. In place, it must read back with the same index count, and only its buffers,
/// count words and box may change.
fn mesh_check(b: &[u8], seen: &Mutex<HashSet<(u64, usize)>>, t: &mut Tally) {
    let Some(compat) = b.get(4).copied() else {
        return;
    };
    if h3d::support(compat, Slot::Models) != Support::Read {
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
    let Some(hm) = models.iter().flatten().find(|m| !m.meshes.is_empty()) else {
        return t.add(format!("{c} files without a mesh"));
    };
    let Ok(read) = citrustool_model::bch::read(b) else {
        return t.fail(format!("{c} scene not read"));
    };
    let Some(model) = read.models.iter().find(|s| s.name == hm.name) else {
        return t.fail(format!("{c} model not in the scene"));
    };
    t.add(format!("{c} files"));
    let options = Options {
        format: Format::Glb,
        textures: false,
        hidden_meshes: true,
        ..Options::default()
    };
    let glb = match citrustool_model::export::files(model, &Textures::default(), &options, &[]) {
        Ok((out, _)) => out.into_iter().next().unwrap().bytes,
        // the export's own refusal (a model without triangles), outside the import: counted
        Err(e) => {
            return t.add(format!(
                "{c} first mesh not exported: {}",
                scrub_names(&e.to_string(), model)
            ));
        }
    };
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let mut gltf = match citrustool_model::gltf_in::parse(
        &glb[20..20 + json_len],
        &glb[20 + json_len + 8..],
    ) {
        Ok(g) => g,
        Err(_) => {
            return t.add(format!(
                "{c} first mesh not exported: its glTF does not parse"
            ));
        }
    };
    gltf.meshes.retain(|m| m.source == Some(0));
    if gltf.meshes.is_empty() {
        return t.add(format!("{c} first mesh not in the export (no triangles)"));
    }
    let done = match import(b, &hm.name, &gltf, &ImportOptions::default()) {
        Ok(d) => d,
        Err(e) => {
            return t.fail(format!(
                "{c} import: {}",
                scrub_names(&e.to_string(), model)
            ));
        }
    };
    for (_, why) in &done.report.refused {
        t.add(format!("{c} refused: {}", scrub_names(why, model)));
    }
    if done.report.done.is_empty() {
        if done.bytes != b {
            t.fail(format!("{c} refused, yet bytes changed"));
        }
        return;
    }
    if done.report.done.iter().any(|m| m.level != Level::InPlace) || done.bytes.len() != b.len() {
        return t.fail(format!("{c} not in place"));
    }
    // what may differ: the first mesh's buffers, its count words (and their main copies), its
    // box and centre
    let Ok(after) = h3d::Bch::parse(&done.bytes) else {
        return t.fail(format!("{c} does not parse after"));
    };
    let Some(new_hm) = h3d::models(&after)
        .ok()
        .and_then(|v| v.into_iter().flatten().find(|m| m.name == hm.name))
    else {
        return t.fail(format!("{c} model gone after"));
    };
    let main = bch.span(Section::Main).offset as usize;
    let commands = bch.span(Section::Commands).offset as usize;
    let data = bch.span(Section::Data).offset as usize;
    let (x, y) = (&hm.meshes[0], &new_hm.meshes[0]);
    let mut allowed: Vec<std::ops::Range<usize>> = Vec::new();
    if let Some(s) = y.layout.start {
        let s = s as usize;
        allowed.push(s..s + (y.vertices * y.layout.stride) as usize);
    }
    for (p, sub) in y.places.submeshes.iter().zip(&y.submeshes) {
        for (d, draw) in p.draws.iter().zip(&sub.draws) {
            let s = data + d.offset as usize;
            allowed.push(s..s + draw.indices.len() * usize::from(d.width));
        }
        if let Some((list, words)) = p.list
            && let Ok(found) =
                h3d::command_words(b, commands + list as usize, words as usize, 0x228)
        {
            allowed.extend(found.iter().map(|w| w.at..w.at + 4));
        }
    }
    for r in bch.relocs() {
        if r.source() == 0 && count_pair(compat, r.flag) {
            let at = main + r.position() as usize + 4;
            allowed.push(at..at + 4);
        }
    }
    if let Some(v) = x.places.box_at {
        allowed.push(main + v as usize..main + v as usize + 60);
    }
    let at = main + x.places.at as usize;
    allowed.push(at + 32..at + 44);
    let outside = (0..b.len())
        .filter(|&k| b[k] != done.bytes[k] && !allowed.iter().any(|r| r.contains(&k)))
        .count();
    if outside > 0 {
        return t.fail(format!("{c} bytes changed outside the mesh"));
    }
    if done.bytes == b {
        t.add(format!("{c} re-imported byte for byte"));
    }
    let Some(back) = citrustool_model::bch::read(&done.bytes)
        .ok()
        .and_then(|r| r.models.into_iter().find(|m| m.name == hm.name))
    else {
        return t.fail(format!("{c} scene not read after"));
    };
    let (old, new) = (&model.meshes[0], &back.meshes[0]);
    if old.indices.len() != new.indices.len() {
        return t.fail(format!("{c} index count differs"));
    }
    t.add(format!("{c} first mesh re-imported in place"));
    match new.positions.len().cmp(&old.positions.len()) {
        std::cmp::Ordering::Equal => t.add(format!("{c} vertex count read back the same")),
        std::cmp::Ordering::Less => t.add(format!("{c} vertex count lower: alike vertices merged")),
        std::cmp::Ordering::Greater => t.fail(format!("{c} vertex count higher")),
    }
    for d in &done.report.done {
        for n in &d.notes {
            t.add(format!("{c} note: {}", scrub_names(n, model)));
        }
    }
    corners(&c, old, new, t);
    for (k, (p, q)) in model.meshes.iter().zip(&back.meshes).enumerate().skip(1) {
        if format!("{p:?}") != format!("{q:?}") {
            return t.fail(format!("{c} mesh {k} changed"));
        }
    }
}

#[test]
#[ignore = "real check over the sample projects"]
fn bch_meshes_come_back_in_place_in_the_samples() {
    let Some(t) = run(mesh_check) else {
        eprintln!("CITRUSTOOL_CIA_DIR not set; skipped");
        return;
    };
    report(&t);
}

/// Corner by corner (each index's vertex), what the first mesh read back with against what it
/// had. Other positions, colours or joints fail; so do other UVs unless the set came back zero
/// (the import says so: no map uses it). Normals the file did not keep at unit length and
/// weights it did not sum to one come back as glTF holds them: counted, not failed.
fn corners(
    c: &str,
    old: &citrustool_model::scene::Mesh,
    new: &citrustool_model::scene::Mesh,
    t: &mut Tally,
) {
    fn off<const N: usize>(a: &[[f32; N]], b: &[[f32; N]], i: usize, j: usize, tol: f32) -> bool {
        match (a.get(i), b.get(j)) {
            (Some(x), Some(y)) => x.iter().zip(y).any(|(x, y)| (x - y).abs() > tol),
            (None, None) => false,
            _ => true,
        }
    }
    let extent = old
        .positions
        .iter()
        .flat_map(|p| p.iter().map(|v| v.abs()))
        .fold(1.0f32, f32::max);
    let pairs = |m: &citrustool_model::scene::Mesh, i: usize| {
        let mut pairs: Vec<(u16, f32)> = match (m.joints.get(i), m.weights.get(i)) {
            (Some(j), Some(w)) => j
                .iter()
                .zip(w)
                .filter(|(_, w)| **w > 0.005)
                .map(|(j, w)| (*j, *w))
                .collect(),
            _ => Vec::new(),
        };
        pairs.sort_by_key(|p| p.0);
        pairs
    };
    let unit =
        |n: &[f32; 3]| ((n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() - 1.0).abs() < 0.005;
    let zero = |set: usize| new.uvs[set].iter().all(|u| *u == [0.0, 0.0]);
    let mut seen = std::collections::BTreeSet::new();
    for (&i, &j) in old.indices.iter().zip(&new.indices) {
        let (i, j) = (i as usize, j as usize);
        if off(&old.positions, &new.positions, i, j, 1e-3 * extent) {
            seen.insert("FAIL positions");
        }
        if off(&old.colors, &new.colors, i, j, 2.5 / 255.0) {
            seen.insert("FAIL colours");
        }
        for set in 0..2 {
            if off(&old.uvs[set], &new.uvs[set], i, j, 2e-3) {
                seen.insert(match (set, zero(set)) {
                    (0, true) => "UV set 0 zero (no map uses it)",
                    (1, true) => "UV set 1 zero (no map uses it)",
                    _ => "FAIL UVs",
                });
            }
        }
        if off(&old.normals, &new.normals, i, j, 0.02) {
            seen.insert(match (old.normals.get(i), new.normals.get(j)) {
                (Some(n), Some(m)) if !unit(n) => {
                    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                    if len < 1e-6 {
                        "normals of zero length came back with a direction"
                    } else if n.iter().zip(m).all(|(n, m)| (n / len - m).abs() <= 0.02) {
                        "normals made unit length (the file's were not)"
                    } else {
                        "FAIL normals"
                    }
                }
                _ => "FAIL normals",
            });
        }
        let (x, y) = (pairs(old, i), pairs(new, j));
        if x.is_empty() && !old.joints.is_empty() {
            // every weight of the file's vertex zero: the import puts it on its part's one bone
            // whole, and says so
            let first = old.joints[i][0];
            seen.insert(
                if y.len() == 1 && y[0].0 == first && (y[0].1 - 1.0).abs() < 0.02 {
                    "weights all zero, now whole on the part's bone"
                } else {
                    "FAIL joints"
                },
            );
        } else if x.iter().map(|p| p.0).ne(y.iter().map(|p| p.0)) {
            seen.insert("FAIL joints");
        } else if x.iter().zip(&y).any(|(x, y)| (x.1 - y.1).abs() > 0.02) {
            let sum: f32 = x.iter().map(|p| p.1).sum();
            let scaled = x
                .iter()
                .zip(&y)
                .all(|(x, y)| (x.1 / sum - y.1).abs() <= 0.02);
            seen.insert(if (sum - 1.0).abs() > 0.02 && scaled {
                "weights made to sum to one (the file's did not)"
            } else {
                "FAIL weights"
            });
        }
    }
    if seen.is_empty() {
        t.add(format!("{c} read back the same, corner by corner"));
    }
    for what in seen {
        match what.strip_prefix("FAIL ") {
            Some(what) => t.fail(format!("{c} read back with other {what}")),
            None => t.add(format!("{c} read back with {what}")),
        }
    }
}

/// `model` exported to GLB and read back as an import reads it; None (counted) when it does not
/// export.
fn exported_glb(
    c: &str,
    model: &citrustool_model::scene::Model,
    t: &mut Tally,
) -> Option<citrustool_model::gltf_in::GltfFile> {
    let options = Options {
        format: Format::Glb,
        textures: false,
        hidden_meshes: true,
        ..Options::default()
    };
    let glb = match citrustool_model::export::files(model, &Textures::default(), &options, &[]) {
        Ok((out, _)) => out.into_iter().next()?.bytes,
        Err(e) => {
            t.add(format!(
                "{c} model not exported: {}",
                scrub_names(&e.to_string(), model)
            ));
            return None;
        }
    };
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    match citrustool_model::gltf_in::parse(&glb[20..20 + json_len], &glb[20 + json_len + 8..]) {
        Ok(g) => Some(g),
        Err(_) => {
            t.fail(format!("{c} model's glTF does not parse"));
            None
        }
    }
}

/// Criterion 3 of the BCH extension (spec §5), in 0x08, 0x04 and 0x20: every model of every
/// distinct BCH exported to GLB and imported back unchanged gives the file byte for byte; then
/// the first mesh that went back loses its last triangle, goes back in place, reads back with
/// three indices fewer and the same corners, and changes no byte outside its buffers, count
/// words, pair words, box and centre.
fn old_mesh_check(b: &[u8], seen: &Mutex<HashSet<(u64, usize)>>, t: &mut Tally) {
    let Some(compat) = b.get(4).copied() else {
        return;
    };
    if !matches!(compat, 0x08 | 0x04 | 0x20) || !seen.lock().unwrap().insert(hash_of(b)) {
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
    let Ok(read) = citrustool_model::bch::read(b) else {
        return t.fail(format!("{c} scene not read"));
    };
    let with_meshes: Vec<&h3d::H3dModel> = models
        .iter()
        .flatten()
        .filter(|m| !m.meshes.is_empty())
        .collect();
    if with_meshes.is_empty() {
        return t.add(format!("{c} files without a mesh"));
    }
    t.add(format!("{c} files"));
    // the first mesh done: its model, its place and its glTF mesh
    let mut first: Option<(usize, usize, citrustool_model::gltf_in::GltfFile)> = None;
    for (k, hm) in with_meshes.iter().enumerate() {
        let Some(model) = read.models.iter().find(|s| s.name == hm.name) else {
            t.fail(format!("{c} model not in the scene"));
            continue;
        };
        for _ in &hm.meshes {
            t.add(format!("{c} meshes"));
        }
        let Some(gltf) = exported_glb(&c, model, t) else {
            continue;
        };
        let missing = hm.meshes.len()
            - gltf
                .meshes
                .iter()
                .filter_map(|m| m.source)
                .collect::<HashSet<_>>()
                .len();
        for _ in 0..missing {
            t.add(format!("{c} meshes not in the export (no triangles)"));
        }
        let done = match import(b, &hm.name, &gltf, &ImportOptions::default()) {
            Ok(d) => d,
            Err(e) => {
                t.fail(format!(
                    "{c} import: {}",
                    scrub_names(&e.to_string(), model)
                ));
                continue;
            }
        };
        for _ in &done.report.done {
            t.add(format!("{c} meshes back unchanged"));
        }
        for (_, why) in &done.report.refused {
            t.add(format!("{c} refused: {}", scrub_names(why, model)));
        }
        if done.bytes != b {
            t.fail(format!("{c} unchanged import changed bytes"));
            continue;
        }
        if first.is_none()
            && let Some(m) = done.report.done.first()
            && let Some(place) = gltf
                .meshes
                .iter()
                .find(|g| g.name == m.name)
                .and_then(|g| g.source)
        {
            let mut one = gltf.clone();
            one.meshes.retain(|g| g.source == Some(place));
            first = Some((k, place, one));
        }
    }
    let Some((k, place, mut gltf)) = first else {
        return t.add(format!("{c} files with no mesh back"));
    };
    t.add(format!("{c} files byte for byte"));
    let hm = with_meshes[k];
    let model = read.models.iter().find(|s| s.name == hm.name).unwrap();
    let m = &mut gltf.meshes[0];
    if m.indices.len() < 6 {
        return t.add(format!("{c} first mesh back has one triangle: not changed"));
    }
    m.indices.truncate(m.indices.len() - 3);
    let done = match import(b, &hm.name, &gltf, &ImportOptions::default()) {
        Ok(d) => d,
        Err(e) => {
            return t.fail(format!(
                "{c} changed import: {}",
                scrub_names(&e.to_string(), model)
            ));
        }
    };
    if done.report.done.len() != 1 || done.report.done[0].level != Level::InPlace {
        return t.fail(format!(
            "{c} changed mesh not in place: {:?}",
            done.report
                .refused
                .iter()
                .map(|(_, w)| scrub_names(w, model))
                .collect::<Vec<_>>()
        ));
    }
    let Ok(after) = h3d::Bch::parse(&done.bytes) else {
        return t.fail(format!("{c} does not parse after"));
    };
    let Some(new_hm) = h3d::models(&after)
        .ok()
        .and_then(|v| v.into_iter().flatten().find(|m| m.name == hm.name))
    else {
        return t.fail(format!("{c} model gone after"));
    };
    let main = bch.span(Section::Main).offset as usize;
    let commands = bch.span(Section::Commands).offset as usize;
    let data = bch.span(Section::Data).offset as usize;
    let (x, y) = (&hm.meshes[place], &new_hm.meshes[place]);
    let mut allowed: Vec<std::ops::Range<usize>> = Vec::new();
    if let Some(s) = y.layout.start {
        let s = s as usize;
        allowed.push(s..s + (y.vertices * y.layout.stride) as usize);
    }
    for (p, sub) in x.places.submeshes.iter().zip(&x.submeshes) {
        for (d, draw) in p.draws.iter().zip(&sub.draws) {
            let s = data + d.offset as usize;
            allowed.push(s..s + draw.indices.len() * usize::from(d.width));
        }
        if let Some((list, words)) = p.list
            && let Ok(found) =
                h3d::command_words(b, commands + list as usize, words as usize, 0x228)
        {
            allowed.extend(found.iter().map(|w| w.at..w.at + 4));
        }
    }
    for r in bch.relocs() {
        if r.source() == 0 && count_pair(compat, r.flag) {
            let at = main + r.position() as usize + 4;
            allowed.push(at..at + 4);
        }
    }
    if let Some(v) = x.places.box_at {
        allowed.push(main + v as usize..main + v as usize + 60);
    }
    let at = main + x.places.at as usize;
    allowed.push(at + 32..at + 44);
    if done.bytes.len() != b.len()
        || (0..b.len()).any(|k| b[k] != done.bytes[k] && !allowed.iter().any(|r| r.contains(&k)))
    {
        return t.fail(format!("{c} bytes changed outside the mesh"));
    }
    let Some(back) = citrustool_model::bch::read(&done.bytes)
        .ok()
        .and_then(|r| r.models.into_iter().find(|m| m.name == hm.name))
    else {
        return t.fail(format!("{c} scene not read after"));
    };
    let (old, new) = (&model.meshes[place], &back.meshes[place]);
    if new.indices.len() + 3 != old.indices.len() {
        return t.fail(format!("{c} changed mesh's index count is not 3 fewer"));
    }
    t.add(format!("{c} changed mesh read back as imported"));
    corners(&c, old, new, t);
    for (j, (p, q)) in model.meshes.iter().zip(&back.meshes).enumerate() {
        if j != place && format!("{p:?}") != format!("{q:?}") {
            return t.fail(format!("{c} another mesh changed"));
        }
    }
}

#[test]
#[ignore = "real check over the sample projects"]
fn bch_meshes_of_0x08_0x04_0x20_round_trip_in_the_samples() {
    let Some(t) = run(old_mesh_check) else {
        eprintln!("CITRUSTOOL_CIA_DIR not set; skipped");
        return;
    };
    report(&t);
}

/// The growth check (0x22, survey §12.6/§12.7): in every distinct 0x22 BCH whose models read, the
/// first model with a mesh is exported to GLB and its first mesh imported back with one more
/// triangle (a copy of its first). It must grow by a multiple of 0x80 or fit in place, read back
/// with the extra triangle and the other meshes as they were, keep every byte past the old data
/// end (moved whole), and pass the relocation check with as many entries as before.
fn grow_check(b: &[u8], seen: &Mutex<HashSet<(u64, usize)>>, t: &mut Tally) {
    if b.get(4) != Some(&0x22) || !seen.lock().unwrap().insert(hash_of(b)) {
        return;
    }
    let extent = h3d::stated_extent(b).map_or(b.len(), |e| (e as usize).min(b.len()));
    let b = &b[..extent];
    let Ok(bch) = h3d::Bch::parse(b) else {
        return t.add("0x22 does not parse");
    };
    let Ok(models) = h3d::models(&bch) else {
        return t.add("0x22 model slot not read");
    };
    let Some(hm) = models.iter().flatten().find(|m| !m.meshes.is_empty()) else {
        return t.add("0x22 files without a mesh");
    };
    let Ok(read) = citrustool_model::bch::read(b) else {
        return t.fail("0x22 scene not read");
    };
    let Some(model) = read.models.iter().find(|s| s.name == hm.name) else {
        return t.fail("0x22 model not in the scene");
    };
    t.add("0x22 files");
    let options = Options {
        format: Format::Glb,
        textures: false,
        hidden_meshes: true,
        ..Options::default()
    };
    let Ok((out, _)) = citrustool_model::export::files(model, &Textures::default(), &options, &[])
    else {
        return t.add("0x22 first mesh not exported");
    };
    let glb = &out[0].bytes;
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let Ok(mut gltf) =
        citrustool_model::gltf_in::parse(&glb[20..20 + json_len], &glb[20 + json_len + 8..])
    else {
        return t.add("0x22 first mesh not exported");
    };
    gltf.meshes.retain(|m| m.source == Some(0));
    let Some(m) = gltf.meshes.first_mut() else {
        return t.add("0x22 first mesh not in the export (no triangles)");
    };
    let first: Vec<u32> = m.indices[..3].to_vec();
    m.indices.extend(first);
    let done = match import(b, &hm.name, &gltf, &ImportOptions::default()) {
        Ok(d) => d,
        Err(e) => {
            return t.fail(format!(
                "0x22 import: {}",
                scrub_names(&e.to_string(), model)
            ));
        }
    };
    for (_, why) in &done.report.refused {
        t.add(format!("0x22 refused: {}", scrub_names(why, model)));
    }
    let Some(report) = done.report.done.first() else {
        if done.bytes != b {
            t.fail("0x22 refused, yet bytes changed");
        }
        return;
    };
    let new = &done.bytes;
    match report.level {
        Level::InPlace if new.len() == b.len() => t.add("0x22 fit in place"),
        Level::Appended(n) if n > 0 && n % 0x80 == 0 && new.len() == b.len() + n => {
            t.add("0x22 grew");
            let data = bch.span(Section::Data);
            let end = (data.offset + data.len) as usize;
            // past the old data end only the first mesh's vertex buffer, where it lies in the
            // extended data and is written in place
            let x = &hm.meshes[0];
            let own = match x.places.buffer {
                Some((Section::Extended, o)) => {
                    let s = (bch.span(Section::Extended).offset + o) as usize;
                    s..s + (x.vertices * x.layout.stride) as usize
                }
                _ => 0..0,
            };
            if own.start > 0 {
                t.add("0x22 grew, its vertex buffer written in place in the extended data");
            }
            let outside = (end..b.len())
                .filter(|&k| b[k] != new[k + n] && !own.contains(&k))
                .count();
            if outside > 0 {
                return t.fail("0x22 bytes past the old data end changed");
            }
            let Ok(after) = h3d::Bch::parse(new) else {
                return t.fail("0x22 does not parse after growth");
            };
            if after.span(Section::Data).len != data.len + n as u32 {
                return t.fail("0x22 data length not grown by n");
            }
        }
        _ => return t.fail("0x22 level and length disagree"),
    }
    match (h3d::reloc_check(b), h3d::reloc_check(new)) {
        (Ok(x), Ok(y)) if y.outside == 0 && x.entries == y.entries => {
            t.add("0x22 relocation check clean")
        }
        _ => return t.fail("0x22 relocation check not clean"),
    }
    let Some(back) = citrustool_model::bch::read(new)
        .ok()
        .and_then(|r| r.models.into_iter().find(|m| m.name == hm.name))
    else {
        return t.fail("0x22 scene not read after");
    };
    let (old, now) = (&model.meshes[0], &back.meshes[0]);
    if now.indices.len() != old.indices.len() + 3 {
        return t.fail("0x22 extra triangle not read back");
    }
    // the triangles at the first one's corners: one more than before (a part may draw it)
    let scale = old
        .positions
        .iter()
        .flat_map(|p| p.iter().map(|v| v.abs()))
        .fold(1.0f32, f32::max);
    let first: Vec<[f32; 3]> = (0..3)
        .map(|k| old.positions[old.indices[k] as usize])
        .collect();
    let copies = |m: &citrustool_model::scene::Mesh| {
        m.indices
            .chunks_exact(3)
            .filter(|tri| {
                tri.iter().zip(&first).all(|(&i, q)| {
                    let p = m.positions[i as usize];
                    p.iter().zip(q).all(|(x, y)| (x - y).abs() <= 1e-3 * scale)
                })
            })
            .count()
    };
    if copies(now) != copies(old) + 1 {
        return t.fail("0x22 extra triangle not where its copy is");
    }
    t.add("0x22 extra triangle read back");
    for (k, (p, q)) in model.meshes.iter().zip(&back.meshes).enumerate().skip(1) {
        if format!("{p:?}") != format!("{q:?}") {
            return t.fail(format!("0x22 mesh {k} changed"));
        }
    }
}

#[test]
#[ignore = "real check over the sample projects"]
fn bch_meshes_grow_in_0x22_in_the_samples() {
    let Some(t) = run(grow_check) else {
        eprintln!("CITRUSTOOL_CIA_DIR not set; skipped");
        return;
    };
    report(&t);
}

/// A refusal's reason without its numbers.
fn reason(why: &str) -> String {
    why.chars()
        .map(|c| if c.is_ascii_digit() { '#' } else { c })
        .collect()
}

/// The curves of slots 8 and 9, each once (a curve several channels name is visited for the
/// first): (slot, animation, element, channel, curve).
fn anim_curves(bch: &h3d::Bch) -> Vec<(u8, usize, usize, usize, std::sync::Arc<h3d::H3dCurve>)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for slot in [8u8, 9] {
        let Ok(list) = h3d::animations(bch, Slot::Raw(slot)) else {
            continue;
        };
        for (a, (_, anim)) in list.iter().enumerate() {
            let Ok(anim) = anim else { continue };
            for (e, el) in anim.elements.iter().enumerate() {
                let channels: Vec<&h3d::Channel> = match &el.value {
                    h3d::H3dValue::Transform(c) => c.iter().collect(),
                    h3d::H3dValue::Channels(c) => c.iter().collect(),
                    h3d::H3dValue::Baked(_) | h3d::H3dValue::Shown(_) => continue,
                };
                for (ch, c) in channels.into_iter().enumerate() {
                    if let h3d::Channel::Curve(curve) = c
                        && seen.insert(std::sync::Arc::as_ptr(curve))
                    {
                        out.push((slot, a, e, ch, curve.clone()));
                    }
                }
            }
        }
    }
    out
}

/// The format of each key of a curve, in order.
fn key_formats(c: &h3d::H3dCurve) -> Vec<(u8, f32)> {
    c.segments
        .iter()
        .flat_map(|s| s.keys.iter().map(move |_| (s.format, s.value_scale)))
        .collect()
}

/// The animation check (criterion 5, survey §13.13): in every distinct BCH whose slot 8 or 9
/// reads, (1) every key of every curve is set to its own value and frame in one patch: the
/// file must come back byte for byte. Then, per animation and key format (the first curve and
/// segment holding it), the middle key: (2) takes another value inside the segment's range;
/// (3) goes past the range, which re-quantises the segment, whose other keys must stay within
/// half the new step with frames and slopes kept; (4) an inner key's frame moves one step (half
/// way to the next key in the f32 formats). Each must read back changed, with only the edited
/// keys and scales different ([`citrustool_h3d::AnimPatch::finish`] checks both). Counted per
/// version and key format; refusals by reason.
fn anim_check(b: &[u8], seen: &Mutex<HashSet<(u64, usize)>>, t: &mut Tally) {
    let Some(compat) = b.get(4).copied() else {
        return;
    };
    if !matches!(compat, 0x22 | 0x21 | 0x08 | 0x07 | 0x04 | 0x20) {
        return;
    }
    if !seen.lock().unwrap().insert(hash_of(b)) {
        return;
    }
    let c = format!("{compat:#04x}");
    let extent = h3d::stated_extent(b).map_or(b.len(), |e| (e as usize).min(b.len()));
    let b = &b[..extent];
    let Ok(bch) = h3d::Bch::parse(b) else {
        return;
    };
    if bch.header().relocated() {
        return;
    }
    let curves = anim_curves(&bch);
    if curves.is_empty() {
        return;
    }
    t.add(format!("{c} files"));
    let edit = |slot, animation, element, channel, key, value, frame| h3d::KeyEdit {
        slot,
        animation,
        element,
        channel,
        key,
        value,
        frame,
    };
    // (1) every key to itself
    let mut p = match h3d::AnimPatch::new(b) {
        Ok(p) => p,
        Err(e) => return t.fail(format!("{c} patch: {}", reason(&e.to_string()))),
    };
    for (slot, a, e, ch, curve) in &curves {
        t.add(format!("{c} curves"));
        let formats = key_formats(curve);
        for (k, key) in curve.keys().enumerate() {
            let f = formats[k].0;
            match p.set(&edit(
                *slot,
                *a,
                *e,
                *ch,
                k,
                Some(key.value),
                Some(key.frame),
            )) {
                Ok(n) => {
                    t.add(format!("{c} format {f} keys rewritten"));
                    if n.kept {
                        t.add(format!(
                            "{c} format {f} keys kept (rounding gave another raw)"
                        ));
                    }
                }
                Err(why) => {
                    t.add(format!("{c} curves refused: {}", reason(&why.to_string())));
                    break;
                }
            }
        }
    }
    match p.finish() {
        Ok(done) if done.bytes == b => t.add(format!("{c} files rewritten byte for byte")),
        Ok(_) => t.fail(format!("{c} an unchanged rewrite changed bytes")),
        Err(e) => t.fail(format!("{c} unchanged rewrite: {}", reason(&e.to_string()))),
    }
    // the animations with curves
    let animations: HashSet<(u8, usize)> = curves.iter().map(|x| (x.0, x.1)).collect();
    for _ in &animations {
        t.add(format!("{c} animations with curves"));
    }
    for pass in [Pass::Value, Pass::Requantise, Pass::Frame] {
        let what = pass.word();
        let Ok(mut p) = h3d::AnimPatch::new(b) else {
            return;
        };
        // one key per (animation, format), in the first curve and segment that hold the format
        let mut done_for = HashSet::new();
        let mut asked = Vec::new();
        for (slot, a, e, ch, curve) in &curves {
            let mut first = 0usize;
            for (si, seg) in curve.segments.iter().enumerate() {
                let from = first;
                first += seg.keys.len();
                let f = seg.format;
                if seg.keys.is_empty() || done_for.contains(&(*slot, *a, f)) {
                    continue;
                }
                let quantised = matches!(f, 1 | 2 | 4 | 5 | 7);
                let high = seg.keys.iter().map(|x| x.value).fold(f32::MIN, f32::max);
                let low = seg.keys.iter().map(|x| x.value).fold(f32::MAX, f32::min);
                let k = seg.keys.len() / 2;
                let key = seg.keys[k];
                let (value, frame) = match pass {
                    Pass::Value if quantised && high > low => {
                        // inside the range: its middle, or its bottom for a key near the middle
                        let mid = low + (high - low) / 2.0;
                        let v = if (key.value - mid).abs() > (high - low) / 8.0 {
                            mid
                        } else {
                            low
                        };
                        (Some(v), None)
                    }
                    Pass::Value => (Some(key.value + key.value.abs().max(1.0) * 1e-3), None),
                    Pass::Requantise if quantised => (Some(high + (high - low).max(1.0)), None),
                    Pass::Requantise => continue,
                    Pass::Frame => {
                        // an inner key with room: one step on (or back), or half way on (f32)
                        if f == 8 || seg.keys.len() < 3 {
                            continue;
                        }
                        let (prev, next) = (seg.keys[k - 1].frame, seg.keys[k + 1].frame);
                        let step = match f {
                            4 => seg.frame_scale / 32.0,
                            1 | 2 | 5 | 7 => seg.frame_scale,
                            _ => 0.0,
                        };
                        let to = if step == 0.0 {
                            key.frame + (next - key.frame) / 2.0
                        } else if key.frame + step < next {
                            key.frame + step
                        } else {
                            key.frame - step
                        };
                        if !(prev < to && to < next) || to == key.frame {
                            continue;
                        }
                        (None, Some(to))
                    }
                };
                match p.set(&edit(*slot, *a, *e, *ch, from + k, value, frame)) {
                    Ok(n) => {
                        done_for.insert((*slot, *a, f));
                        asked.push((f, n, (*slot, *a, *e, *ch), si, k, seg.clone()));
                    }
                    Err(why) => t.add(format!("{c} {what} refused: {}", reason(&why.to_string()))),
                }
            }
        }
        let done = match p.finish() {
            Ok(done) => done,
            Err(e) => return t.fail(format!("{c} {what}: {}", reason(&e.to_string()))),
        };
        let after = h3d::Bch::parse(&done.bytes).ok();
        for (f, n, (slot, a, e, ch), si, k, old) in asked {
            if n.after == n.before {
                t.fail(format!("{c} format {f} a {what} key reads as before"));
                continue;
            }
            match pass {
                Pass::Value if n.requantised => {
                    // a segment of one value takes no other in range
                    t.add(format!(
                        "{c} format {f} {what} keys read back (re-quantised)"
                    ));
                }
                Pass::Requantise if !n.requantised => {
                    t.fail(format!("{c} format {f} {what}: not re-quantised"))
                }
                Pass::Requantise => {
                    // the other keys moved by up to half the new step, frames and slopes kept
                    let now = after
                        .as_ref()
                        .and_then(|b| segment_of(b, slot, a, e, ch, si));
                    let Some(now) = now else {
                        t.fail(format!(
                            "{c} format {f} {what}: the curve does not read back"
                        ));
                        continue;
                    };
                    let half = now.value_scale.abs() * 0.5;
                    let near = old
                        .keys
                        .iter()
                        .zip(&now.keys)
                        .enumerate()
                        .all(|(j, (x, y))| {
                            x.frame == y.frame
                                && x.in_slope == y.in_slope
                                && x.out_slope == y.out_slope
                                && (j == k
                                    || (x.value - y.value).abs()
                                        <= half + x.value.abs() * 1e-6 + 1e-6)
                        });
                    if near && old.keys.len() == now.keys.len() {
                        t.add(format!("{c} format {f} {what} keys read back"));
                    } else {
                        t.fail(format!("{c} format {f} {what}: another key moved too far"));
                    }
                }
                _ => t.add(format!("{c} format {f} {what} keys read back")),
            }
        }
        let animations_done: HashSet<(u8, usize)> =
            done_for.iter().map(|&(s, a, _)| (s, a)).collect();
        for _ in animations_done {
            t.add(format!("{c} animations with a {what} key"));
        }
    }
}

#[derive(Clone, Copy)]
enum Pass {
    Value,
    Requantise,
    Frame,
}

impl Pass {
    fn word(self) -> &'static str {
        match self {
            Pass::Value => "changed",
            Pass::Requantise => "re-quantised",
            Pass::Frame => "moved-frame",
        }
    }
}

/// Segment `si` of the curve at (slot, animation, element, channel) as `b` reads.
fn segment_of(
    b: &h3d::Bch,
    slot: u8,
    a: usize,
    e: usize,
    ch: usize,
    si: usize,
) -> Option<h3d::H3dSegment> {
    let list = h3d::animations(b, Slot::Raw(slot)).ok()?;
    let anim = list.get(a)?.1.as_ref().ok()?;
    let channel = match &anim.elements.get(e)?.value {
        h3d::H3dValue::Transform(c) => c.get(ch)?.clone(),
        h3d::H3dValue::Channels(c) => c.get(ch)?.clone(),
        h3d::H3dValue::Baked(_) | h3d::H3dValue::Shown(_) => return None,
    };
    match channel {
        h3d::Channel::Curve(c) => c.segments.get(si).cloned(),
        _ => None,
    }
}

#[test]
#[ignore = "real check over the sample projects"]
fn bch_animation_keys_write_in_place_in_the_samples() {
    let Some(t) = run(anim_check) else {
        eprintln!("CITRUSTOOL_CIA_DIR not set; skipped");
        return;
    };
    report(&t);
}
