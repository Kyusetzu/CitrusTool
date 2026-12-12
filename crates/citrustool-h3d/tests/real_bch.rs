//! Real check of `citrustool-h3d` against the sample projects (`$CITRUSTOOL_CIA_DIR/projects/`,
//! read only; skipped without it). Run it in release with `--nocapture`.
//!
//! Every BCH at any depth is found as the BCH survey A found it: loose files, loose files behind
//! a codec, and every member of every container through `members::walk_admitted` (whole views,
//! no walk cache, so nothing is written). For each occurrence the header must parse, the extent
//! must fit the entry and every relocation of a settled flag must lie inside its sections; for
//! each texture the slot's name tree must name it as its item does. The counts per compat value,
//! per place and per texture format must equal the survey's (tables 1, 2 and 4, §4.2).
//!
//! Every distinct texture (by format, size and pixels) decodes through `citrustool-texture`,
//! every level. The smoothness statistic then compares level 0 as stored against the other
//! readings: width and height swapped for textures that are not square, and every other format
//! of the same bits per pixel. The statistic of an image is the mean over its distinct channels
//! that are not constant of (mean absolute difference between neighbouring pixels) / (mean
//! absolute deviation from the channel's mean); the reading with the lower value wins. Equal
//! values are ties (formats with the same layout, such as L8 and A8, always tie), images with no
//! channel that varies are flat.
//!
//! Every 0x22 BCH's models and lookup tables are read (survey B): per occurrence the counts of
//! models, model materials, meshes, submeshes, bones and lookup tables must equal the survey's,
//! with no model failing. Per occurrence the positions are checked against each mesh's type-4
//! box and the weights' sums, at the survey's rates. Per distinct BCH the models go through
//! `citrustool-model`: the normals' length and each bone's world × inverse matrix are checked
//! against the survey's rates, each model renders one 64×64 frame, and one model in 100 exports to GLB in a
//! temporary folder. Every distinct 0x22 BCH also passes the relocation check (survey §12.7)
//! and grows its data by 0x80 (§12.6): the grown file parses with the same item counts and a
//! clean check, and only the file with a flag-4 value at the data end is refused. Only counts
//! are printed: no names, paths or addresses.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use citrustool_archive::container::Kind;
use citrustool_archive::members::{self, Hooks, MAX_MEMBER, Seen, Step};
use citrustool_archive::wrap::{self, Wrap};
use citrustool_h3d::{self as h3d, Bch, Section, Slot, Support};
use citrustool_texture::pica::{self, Format, Rgba};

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

/// What one worker counted.
#[derive(Default, Clone)]
struct Tally {
    counts: BTreeMap<String, u64>,
    errors: BTreeMap<String, u64>,
}

impl Tally {
    fn add(&mut self, key: impl Into<String>) {
        *self.counts.entry(key.into()).or_default() += 1;
    }
    fn add_n(&mut self, key: impl Into<String>, n: usize) {
        *self.counts.entry(key.into()).or_default() += n as u64;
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
    fn get(&self, key: &str) -> u64 {
        self.counts.get(key).copied().unwrap_or(0)
    }
    /// The counts of a compat value other than 0x22 under their own keys: "0x22" in a key
    /// becomes the compat value, every other key gets it appended; errors name it in front.
    fn keyed(self, c: u8) -> Tally {
        if c == 0x22 {
            return self;
        }
        let tag = format!("{c:#04x}");
        let mut out = Tally::default();
        for (k, v) in self.counts {
            let k = if k.contains("0x22") {
                k.replace("0x22", &tag)
            } else {
                format!("{k} {tag}")
            };
            *out.counts.entry(k).or_default() += v;
        }
        for (k, v) in self.errors {
            *out.errors.entry(format!("{tag}: {k}")).or_default() += v;
        }
        out
    }
}

fn hash_of(b: &[u8]) -> (u64, usize) {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.hash(&mut h);
    (h.finish(), b.len())
}

/// The statistic of an image; None when no channel varies.
fn roughness(img: &Rgba) -> Option<f64> {
    let (w, h) = (img.width, img.height);
    let mut planes: Vec<Vec<u8>> = Vec::new();
    for c in 0..4 {
        let p: Vec<u8> = img.pixels.iter().map(|px| px[c]).collect();
        if p.iter().all(|&v| v == p[0]) || planes.contains(&p) {
            continue;
        }
        planes.push(p);
    }
    if planes.is_empty() {
        return None;
    }
    let mut sum = 0.0;
    for p in &planes {
        let mean = p.iter().map(|&v| f64::from(v)).sum::<f64>() / p.len() as f64;
        let dev = p.iter().map(|&v| (f64::from(v) - mean).abs()).sum::<f64>() / p.len() as f64;
        let (mut n, mut pairs) = (0u64, 0u64);
        for y in 0..h {
            for x in 0..w {
                let v = i32::from(p[y * w + x]);
                if x + 1 < w {
                    n += u64::from((v - i32::from(p[y * w + x + 1])).unsigned_abs());
                    pairs += 1;
                }
                if y + 1 < h {
                    n += u64::from((v - i32::from(p[(y + 1) * w + x])).unsigned_abs());
                    pairs += 1;
                }
            }
        }
        sum += (n as f64 / pairs as f64) / dev;
    }
    Some(sum / planes.len() as f64)
}

fn compare(own: Option<f64>, other: Option<f64>) -> &'static str {
    match (own, other) {
        (Some(a), Some(b)) if (a - b).abs() <= 1e-9 * a.abs().max(b.abs()) => "tie",
        (Some(a), Some(b)) if a < b => "win",
        (Some(_), Some(_)) => "loss",
        _ => "flat",
    }
}

/// Shared between the workers: the distinct BCH and textures seen, and what the models of each
/// distinct 0x22 BCH counted (merged again for each further occurrence).
struct Seen2 {
    bch: Mutex<HashSet<(u64, usize)>>,
    textures: Mutex<HashSet<(u64, usize)>>,
    models: Mutex<HashMap<(u64, usize), Tally>>,
    /// What the relocation check and the growth of each distinct 0x22 BCH counted.
    grown: Mutex<HashMap<(u64, usize), Tally>>,
    /// Models rendered so far: every 100th is exported.
    rendered: AtomicUsize,
}

/// The models, lookup tables, scene slots and animations of one BCH occurrence (survey B),
/// under keys of its compat value ([`Tally::keyed`]).
fn check_models(b: &[u8], bch: &Bch, seen: &Seen2, t: &mut Tally) {
    let key = hash_of(b);
    if let Some(known) = seen.models.lock().unwrap().get(&key).cloned() {
        t.merge(known);
        return;
    }
    // per occurrence (kept for the next ones), and what is done once per distinct file
    let (mut own, mut once) = (Tally::default(), Tally::default());
    count_models(b, bch, seen, &mut own, &mut once);
    let own = own.keyed(bch.header().compat);
    seen.models.lock().unwrap().insert(key, own.clone());
    t.merge(own);
    t.merge(once);
}

/// Stage 3 (survey §12.6, §12.7), once per distinct 0x22 BCH and counted per occurrence: the
/// relocation check is clean, and growing the data by 0x80 gives a file that parses with the
/// same item count in every slot and a clean check. The files with a flag-4 value at the data
/// end are refused with their own error and counted apart.
fn check_growth(b: &[u8], seen: &Seen2, t: &mut Tally) {
    let key = hash_of(b);
    if let Some(known) = seen.grown.lock().unwrap().get(&key).cloned() {
        t.merge(known);
        return;
    }
    let mut own = Tally::default();
    grow_once(b, &mut own);
    let first = seen
        .grown
        .lock()
        .unwrap()
        .insert(key, own.clone())
        .is_none();
    if first && own.get("growth refused 0x22 (flag 4 at the data end)") > 0 {
        t.add("growth refused distinct 0x22");
    }
    t.merge(own);
}

/// The registers stage 3's writers touch: the texture units' size, levels, address and format,
/// the combiner constants, the blend colour, the vertex buffer and the index buffer and count.
const WRITTEN: [u16; 22] = [
    0x082, 0x084, 0x085, 0x08E, 0x092, 0x094, 0x095, 0x096, 0x09A, 0x09C, 0x09D, 0x09E, 0x0C3,
    0x0CB, 0x0D3, 0x0DB, 0x0F3, 0x0FB, 0x103, 0x203, 0x227, 0x228,
];

/// The byte masks of every write of [`WRITTEN`] in the command section, read as one stream of
/// commands from its start (lists are 8-byte aligned and follow each other). That the stream
/// meets every list is counted: each main word relocated into the commands (a list start) must
/// fall on a command of the stream.
fn count_masks(bch: &Bch, t: &mut Tally) {
    let c = bch.header().compat;
    let cmds = bch.section(Section::Commands);
    let word = |i: usize| u32::from_le_bytes(cmds[i * 4..i * 4 + 4].try_into().unwrap());
    let words = cmds.len() / 4;
    let mut starts = HashSet::new();
    let mut i = 0;
    while i + 2 <= words {
        starts.insert(i * 4);
        let head = word(i + 1);
        let register = (head & 0xFFFF) as u16;
        let mask = (head >> 16) & 0xF;
        let extra = ((head >> 20) & 0xFF) as usize;
        let consecutive = head >> 31 == 1;
        if i + 2 + extra > words {
            t.add(format!("mask scan runs past the section {c:#04x}"));
            break;
        }
        for k in 0..=extra {
            let reg = if consecutive {
                register.wrapping_add(k as u16)
            } else {
                register
            };
            if WRITTEN.contains(&reg) {
                let kind = match mask {
                    0xF => "whole",
                    0 => "none",
                    _ => "partial",
                };
                t.add(format!("mask {c:#04x} {reg:#05x} {kind}"));
            }
        }
        i += 2 + extra + (extra & 1);
    }
    let main = bch.section(Section::Main);
    for r in bch.relocs() {
        if h3d::target(c, r.flag) != Some((Section::Main, Section::Commands)) {
            continue;
        }
        let at = r.position() as usize;
        let Some(v) = main.get(at..at + 4) else {
            continue;
        };
        let v = u32::from_le_bytes(v.try_into().unwrap()) as usize;
        let on = if starts.contains(&v) { "on" } else { "off" };
        t.add(format!(
            "mask scan flag {} start {on} a command {c:#04x}",
            r.flag
        ));
    }
}

/// The item count of every slot of a BCH.
fn slot_counts(bch: &Bch) -> Vec<Result<usize, String>> {
    (0..bch.slot_count() as u8)
        .map(|k| {
            let slot = match k {
                0 => Slot::Models,
                1 => Slot::Materials,
                2 => Slot::Shaders,
                3 => Slot::Textures,
                4 => Slot::Luts,
                n => Slot::Raw(n),
            };
            bch.entries(slot)
                .map(|e| e.len())
                .map_err(|e| e.to_string())
        })
        .collect()
}

fn grow_once(b: &[u8], t: &mut Tally) {
    let check = match h3d::reloc_check(b) {
        Ok(c) => c,
        Err(e) => {
            t.fail(format!("reloc check: {e}"));
            return;
        }
    };
    t.add("reloc checked 0x22");
    t.add_n("reloc entries 0x22", check.entries);
    if check.outside > 0 {
        t.fail("reloc check: entries outside");
        return;
    }
    let bch = Bch::parse(b).unwrap();
    let before = slot_counts(&bch);
    let old_len = bch.header().data.len;
    let mut p = match h3d::BchPatch::new(b) {
        Ok(p) => p,
        Err(e) => {
            t.fail(format!("patch: {e}"));
            return;
        }
    };
    let start = match p.grow_data(0x80, 0x80) {
        Ok(start) => start,
        Err(h3d::H3dError::DataEndPointer { .. }) => {
            t.add("growth refused 0x22 (flag 4 at the data end)");
            return;
        }
        Err(e) => {
            t.fail(format!("grow: {e}"));
            return;
        }
    };
    let out = match p.finish() {
        Ok(out) => out,
        Err(e) => {
            t.fail(format!("finish: {e}"));
            return;
        }
    };
    let n = (start - old_len + 0x80).next_multiple_of(0x80) as usize;
    if out.len() != b.len() + n {
        t.fail("grown: the length did not grow by n");
    }
    match h3d::reloc_check(&out) {
        Ok(c)
            if c == (h3d::RelocCheck {
                outside: 0,
                ..check
            }) => {}
        Ok(_) => t.fail("grown: the relocation check differs"),
        Err(e) => t.fail(format!("grown reloc check: {e}")),
    }
    match Bch::parse(&out) {
        Ok(g) if slot_counts(&g) == before => t.add("grown 0x22"),
        Ok(_) => t.fail("grown: the item counts differ"),
        Err(e) => t.fail(format!("grown parse: {e}")),
    }
}

fn read_in(bch: &Bch, slot: Slot) -> bool {
    h3d::support(bch.header().compat, slot) == Support::Read
}

/// The slots a compat value neither reads nor lists, by files and items (the textures are
/// counted apart).
fn count_unread(bch: &Bch, t: &mut Tally) {
    let c = bch.header().compat;
    for k in 0..bch.slot_count() as u8 {
        let slot = match k {
            0 => Slot::Models,
            1 => Slot::Materials,
            2 => Slot::Shaders,
            3 => continue,
            4 => Slot::Luts,
            n => Slot::Raw(n),
        };
        if h3d::support(c, slot) == Support::Read || h3d::animation_listing(c, slot).is_some() {
            continue;
        }
        match bch.entries(slot) {
            Ok(e) if !e.is_empty() => {
                t.add(format!("not read yet slot {k} files"));
                t.add_n(format!("not read yet slot {k} items"), e.len());
            }
            Ok(_) => {}
            Err(e) => t.fail(format!("slot {k} entries: {e}")),
        }
    }
}

fn count_models(b: &[u8], bch: &Bch, seen: &Seen2, t: &mut Tally, once: &mut Tally) {
    count_unread(bch, t);
    count_scene(b, bch, t);
    count_animations(b, bch, t, once);
    match bch.entries(Slot::Luts) {
        Ok(e) if !e.is_empty() => {
            t.add("lut files 0x22");
            t.add_n("lut items 0x22", e.len());
        }
        Ok(_) => {}
        Err(e) => t.fail(format!("lut entries: {e}")),
    }
    if read_in(bch, Slot::Luts) {
        match each(h3d::luts(bch), t, "lut item")
            .map(|l| l.into_iter().flatten().collect::<Vec<_>>())
        {
            Ok(l) => {
                t.add_n("lut samplers 0x22", l.len());
                // the survey counted the samplers of files with materials
                if bch.entries(Slot::Materials).is_ok_and(|m| !m.is_empty()) {
                    t.add_n("lut samplers 0x22 with materials", l.len());
                }
            }
            Err(e) => t.fail(format!("luts: {e}")),
        }
    }
    let list = match h3d::models(bch) {
        Ok(l) => l,
        Err(e) => {
            t.fail(format!("models: {e}"));
            return;
        }
    };
    if !list.is_empty() {
        t.add("model files 0x22");
    }
    // the neutral form, whose bones' world matrices the box check uses
    let neutral = match citrustool_model::bch::read(b) {
        Ok(r) => r,
        Err(e) => {
            t.fail(format!("neutral: {e}"));
            return;
        }
    };
    for (_, why) in &neutral.failed {
        t.fail(format!("neutral: {why}"));
    }
    for what in neutral.models.iter().flat_map(|m| &m.notes) {
        t.add(format!("neutral models unread {what}"));
    }
    for m in &list {
        let m = match m {
            Ok(m) => m,
            Err(e) => {
                t.fail(format!("model: {e}"));
                continue;
            }
        };
        let worlds: Vec<[[f32; 4]; 3]> = neutral
            .models
            .iter()
            .find(|n| n.name == m.name)
            .map(|n| n.bones.iter().map(|b| b.world).collect())
            .unwrap_or_default();
        for mesh in &m.meshes {
            mesh_facts(b, mesh, &worlds, t);
        }
        t.add("models 0x22");
        t.add_n("model materials 0x22", m.materials.len());
        t.add_n(
            "model materials 0x22 with parameters",
            m.materials.iter().filter(|x| x.params.is_some()).count(),
        );
        t.add_n("meshes 0x22", m.meshes.len());
        t.add_n("bones 0x22", m.bones.len());
        if m.meshes.is_empty() {
            t.add("models without meshes 0x22");
        }
        for mesh in &m.meshes {
            t.add_n("submeshes 0x22", mesh.submeshes.len());
            for sub in &mesh.submeshes {
                t.add(format!("skinning kind {}", sub.skinning));
                for d in &sub.draws {
                    t.add(format!("draw mode {}", d.mode));
                    // the index width (survey table 3): every list bounded, and 16-bit lists
                    // that reach past index 255
                    t.add(format!("draw wide {}", d.wide));
                    if d.wide && d.indices.iter().any(|&i| i >= 256) {
                        t.add("draw wide past index 255");
                    }
                }
                if sub.draws.is_empty() {
                    t.add("submeshes without a draw");
                }
            }
            // integer normals × W6 have unit length (±5 %) in every vertex
            let l = &mesh.layout;
            if let Some(a) = l
                .attribute(1)
                .filter(|a| a.kind != 3 && matches!(a.source, h3d::model::Source::Buffer(_)))
                && mesh.vertices > 0
            {
                let unit = (0..mesh.vertices).all(|v| {
                    l.get(b, a, v).is_some_and(|n| {
                        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() * l.uniforms[6];
                        (len - 1.0).abs() <= 0.05
                    })
                });
                t.add(if unit {
                    "normals unit"
                } else {
                    "normals not unit"
                });
            }
        }
    }
    // the neutral form: bones, a frame, and every 100th model exported
    let models = neutral.models;
    for model in &models {
        for bone in &model.bones {
            // as the survey measured: the translation column relative to the largest translation
            let m = citrustool_model::cgfx::multiply(&bone.world, &bone.inverse);
            let reach = bone
                .translation
                .iter()
                .chain(bone.inverse.iter().map(|r| &r[3]))
                .fold(1.0f32, |a, v| a.max(v.abs()));
            let off = (0..3)
                .flat_map(|r| (0..4).map(move |c| (r, c)))
                .map(|(r, c)| {
                    let d = (m[r][c] - if r == c { 1.0 } else { 0.0 }).abs();
                    if c == 3 { d / reach } else { d }
                })
                .fold(0.0f32, f32::max);
            t.add(match off {
                o if o < 1e-2 => "bone world × inverse identity",
                o if o < 1e-1 => "bone world × inverse near",
                _ => "bone world × inverse off",
            });
        }
    }
    let textures = own_textures(b);
    for model in &models {
        let camera = citrustool_model::render::Camera::framing(model);
        let settings = citrustool_model::render::Settings::default();
        let image = citrustool_model::render::render(model, &textures, &camera, &settings, 64, 64);
        if image.pixels.len() == 64 * 64 {
            once.add("models rendered");
        }
        if seen.rendered.fetch_add(1, Ordering::Relaxed) % 100 != 0 {
            continue;
        }
        let dir = tempfile::tempdir().expect("a temporary folder");
        let options = citrustool_model::export::Options::default();
        match citrustool_model::export::export(model, &textures, &options, &[], dir.path()) {
            Ok(report)
                if report
                    .written
                    .iter()
                    .any(|p| p.extension().is_some_and(|e| e == "glb")) =>
            {
                once.add("models exported to GLB")
            }
            Ok(_) => once.fail("an export without a GLB"),
            Err(citrustool_model::ModelError::Export(e))
                if e.ends_with("has no mesh to export") =>
            {
                once.add("models with no mesh to export")
            }
            Err(e) => once.fail(format!("export: {e}")),
        }
    }
}

/// What the survey measured of a mesh's vertices (§5.2): positions against the type-4 box
/// (as stored, and moved by the first palette bone's world matrix), weights × W8 summing to 1,
/// and the scales colours and texture coordinates take.
fn mesh_facts(b: &[u8], mesh: &h3d::H3dMesh, worlds: &[[[f32; 4]; 3]], t: &mut Tally) {
    use h3d::model::Source;
    let l = &mesh.layout;
    let w = l.uniforms;
    let n = mesh.vertices;
    let kind = mesh.submeshes.first().map_or(0, |s| s.skinning);
    let class = |worst: f32| match worst {
        x if x <= 1e-3 => "in",
        x if x < 0.05 => "near",
        _ => "out",
    };
    if let (Some(bounds), Some(a)) = (mesh.bounds, l.attribute(0))
        && n > 0
        && matches!(a.source, Source::Buffer(_))
    {
        let points: Vec<[f32; 3]> = (0..n)
            .filter_map(|v| l.get(b, a, v))
            .map(|r| [r[0] * w[7] + w[3], r[1] * w[7] + w[2], r[2] * w[7] + w[1]])
            .collect();
        let worst = |ps: &mut dyn Iterator<Item = [f32; 3]>| {
            ps.map(|p| bounds.excess(p)).fold(0.0f32, f32::max)
        };
        t.add(format!(
            "box kind {kind} as stored {}",
            class(worst(&mut points.iter().copied()))
        ));
        let first = mesh.submeshes.first().and_then(|s| s.bones.first());
        if let Some(world) = first.and_then(|&i| worlds.get(usize::from(i))) {
            let moved = worst(
                &mut points
                    .iter()
                    .map(|&p| citrustool_model::cgfx::transform(world, p)),
            );
            t.add(format!("box kind {kind} by palette[0] {}", class(moved)));
            let identity = (0..3).all(|r| {
                (0..4).all(|c| (world[r][c] - if r == c { 1.0 } else { 0.0 }).abs() < 1e-4)
            });
            if identity {
                t.add(format!("box kind {kind} palette[0] identity"));
            }
        }
    }
    // weights × W8 sum to 1 (±0.02) in every vertex
    if let Some(a) = l
        .attribute(8)
        .filter(|a| matches!(a.source, Source::Buffer(_)))
        && n > 0
    {
        let sums = (0..n).all(|v| {
            l.get(b, a, v).is_some_and(|x| {
                let sum: f32 = x.iter().take(usize::from(a.components)).sum();
                (sum * w[8] - 1.0).abs() <= 0.02
            })
        });
        t.add(if sums {
            "weights sum to 1"
        } else {
            "weights do not sum to 1"
        });
    }
    // the scales of colours and texture coordinates
    if let Some(a) = l.attribute(3) {
        let (what, want) = match a.source {
            Source::Fixed(_) => ("fixed colour W4 = 1", 1.0),
            Source::Buffer(_) if a.kind == 1 => ("ubyte colour W4 = 1/255", 1.0 / 255.0),
            Source::Buffer(_) => ("other colour W4 = 1/255", 1.0 / 255.0),
        };
        t.add(format!("{what}: {}", (w[4] - want).abs() < 1e-6));
    }
    if let Some(a) = l.attribute(4).filter(|a| a.kind == 2) {
        let _ = a;
        t.add(format!(
            "short uv0 W11 = 1/32768: {}",
            (w[11] - 1.0 / 32768.0).abs() < 1e-9
        ));
    }
}

/// The level 0 of each texture of a BCH, by name.
fn own_textures(b: &[u8]) -> citrustool_model::render::Textures {
    let mut out = citrustool_model::render::Textures::default();
    for x in citrustool_texture::bch::textures(b).unwrap_or_default() {
        let size = x.width * x.height * x.format.bits() / 8;
        if let Some(Ok(img)) = b
            .get(x.offset..x.offset + size)
            .map(|d| pica::decode(x.format, d, x.width, x.height))
        {
            out.map.insert(
                x.name,
                citrustool_model::render::Texture { levels: vec![img] },
            );
        }
    }
    out
}

/// Checks one BCH occurrence `b`, found at `place` ("loose", "NARC>NARC [Camelot 0x60]", …).
fn check(b: &[u8], place: &str, camelot: bool, seen: &Seen2, t: &mut Tally) {
    let bch = match Bch::parse(b) {
        Ok(bch) => bch,
        Err(e) => {
            t.fail(format!("parse: {e}"));
            return;
        }
    };
    // a broken relocation fails only the item that reads its word: counted as a failure here
    for &(i, r) in bch.broken() {
        t.fail(format!("relocation: {}", bch.why(i, r)));
    }
    let h = bch.header();
    let c = h.compat;
    t.add("bch");
    t.add(format!("compat {c:#04x}"));
    t.add(format!("place {c:#04x} {place}"));
    if camelot {
        t.add(format!("camelot {c:#04x}"));
    }
    if h.extent() as usize > b.len() {
        t.fail("extent past the entry");
    }
    if h.relocated() {
        t.add("relocated already");
    }
    if bch.tail_len() > 0 {
        t.add("with a tail");
    }
    t.add(format!("slots {}", bch.slot_count()));
    if h.stored_data() != h.data {
        t.add(format!("data runs into the relocation table {c:#04x}"));
    }
    if c == 0x22 {
        check_growth(b, seen, t);
    }
    if !h.relocated() {
        count_masks(&bch, t);
    }
    if !h.relocated() {
        check_models(b, &bch, seen, t);
    }
    if h3d::support(c, Slot::Textures) != Support::Read {
        t.add(format!("textures not read {c:#04x}"));
        return;
    }
    let list = match h3d::textures(&bch) {
        Ok(list) => list,
        Err(e) => {
            t.fail(format!("textures {c:#04x}: {e}"));
            return;
        }
    };
    // each item reads or fails by itself
    let list: Vec<h3d::BchTexture> = list
        .into_iter()
        .filter_map(|(_, x)| {
            x.map_err(|e| t.fail(format!("textures {c:#04x}: {e}")))
                .ok()
        })
        .collect();
    match bch.entries(Slot::Textures) {
        Ok(entries) => {
            let same = entries.len() == list.len()
                && entries.iter().zip(&list).all(|(e, x)| e.name == x.name);
            if !same {
                t.fail("the name tree names a texture otherwise than its item");
            }
        }
        Err(e) => t.fail(format!("entries: {e}")),
    }
    for x in &list {
        t.add(format!("textures {c:#04x}"));
        t.add(format!("format {c:#04x} {}", x.format));
        if camelot {
            t.add(format!("camelot textures {c:#04x}"));
            t.add(format!("camelot format {c:#04x} {}", x.format));
        }
        let ext = bch.span(Section::Extended);
        if ext.len > 0 && x.offset >= ext.offset {
            t.add("textures in the extended data");
        }
    }
    if !seen.bch.lock().unwrap().insert(hash_of(b)) {
        return;
    }
    // a distinct BCH: decode its distinct textures through citrustool-texture
    let decoded = match citrustool_texture::bch::textures(b) {
        Ok(d) => d,
        Err(e) => {
            t.fail(format!("texture crate: {e}"));
            return;
        }
    };
    for x in decoded {
        let (w, hh, f) = (x.width, x.height, x.format);
        let level0 = w * hh * f.bits() / 8;
        let px = &b[x.offset..x.offset + level0];
        let mut hs = std::collections::hash_map::DefaultHasher::new();
        (f, w, hh, px).hash(&mut hs);
        if !seen.textures.lock().unwrap().insert((hs.finish(), level0)) {
            continue;
        }
        t.add("distinct textures");
        let mut at = x.offset;
        let mut own = None;
        for level in 0..x.levels {
            let (lw, lh) = pica::level_size(w, hh, level);
            let size = lw * lh * f.bits() / 8;
            match b.get(at..at + size).map(|d| pica::decode(f, d, lw, lh)) {
                Some(Ok(img)) if level == 0 => own = Some(img),
                Some(Ok(_)) => {}
                Some(Err(e)) => t.fail(format!("decode: {e}")),
                None => t.fail("a level runs past the BCH"),
            }
            at += size;
        }
        if at > x.offset + x.size {
            t.fail("levels run past the texture's size");
        }
        let Some(own) = own else { continue };
        let own = roughness(&own);
        if w != hh {
            let swapped = pica::decode(f, px, hh, w).ok().and_then(|i| roughness(&i));
            t.add(format!("stat dims {}", compare(own, swapped)));
        }
        for alt in (0..14).filter_map(Format::from_pica) {
            if alt == f || alt.bits() != f.bits() {
                continue;
            }
            let other = pica::decode(alt, px, w, hh)
                .ok()
                .and_then(|i| roughness(&i));
            t.add(format!(
                "stat format {} vs {} {}",
                f.name(),
                alt.name(),
                compare(own, other)
            ));
        }
    }
}

/// Every BCH of one project file: the file itself (plain or behind a codec) and every member.
fn visit(root: &Path, rel: &str, path: &Path, len: u64, seen: &Seen2, t: &mut Tally) {
    let mut head = [0u8; 16];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    let head = &head[..n];
    // a plain BCH is read whatever its size (a few are near 280 MB); a packed one up to the
    // unpack limit
    let maybe = h3d::is_bch(head)
        || (len <= MAX_MEMBER && (wrap::detect(head).is_some() || wrap::by_type(head).is_some()));
    if maybe {
        if let Ok(b) = std::fs::read(path) {
            if h3d::is_bch(&b) {
                check(&b, "loose", false, seen, t);
            } else if let Some(w) = wrap::detect(&b)
                && let Ok((Some(_), plain)) = wrap::unwrap(&b)
                && h3d::is_bch(&plain)
            {
                check(
                    &plain,
                    &format!("loose [{}]", w.name()),
                    w == Wrap::Camelot,
                    seen,
                    t,
                );
            }
        }
    }
    let kinds: std::cell::RefCell<HashMap<String, Kind>> = Default::default();
    let mut listed = |address: &str, k: Kind, _: &[citrustool_archive::Member], _: bool| {
        kinds.borrow_mut().insert(address.to_string(), k);
    };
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
        // the kinds of the containers on the way, outermost first
        let mut chain = Vec::new();
        let mut at = s.address.rsplit_once("::").map_or(rel, |x| x.0).to_string();
        loop {
            if let Some(k) = kinds.borrow().get(&at) {
                chain.push(k.name().to_string());
            }
            match at.rsplit_once("::") {
                Some((up, _)) => at = up.to_string(),
                None => break,
            }
        }
        chain.reverse();
        let mut place = chain.join(">");
        if let Some(w) = s.codec {
            place.push_str(&format!(" [{}]", w.name()));
        }
        check(s.head, &place, s.codec == Some(Wrap::Camelot), seen, t);
        Step::Skip
    });
}

fn rate(t: &Tally, key: &str) -> (u64, u64, u64, u64, f64) {
    let (w, l) = (t.get(&format!("{key} win")), t.get(&format!("{key} loss")));
    let (tie, flat) = (t.get(&format!("{key} tie")), t.get(&format!("{key} flat")));
    (w, l, tie, flat, w as f64 / (w + l).max(1) as f64)
}

#[test]
fn every_bch_of_the_samples_reads_as_the_survey_says() {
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
    // the largest first, so no worker ends with one late
    jobs.sort_by_key(|j| std::cmp::Reverse(j.3));
    let seen = Seen2 {
        bch: Mutex::default(),
        textures: Mutex::default(),
        models: Mutex::default(),
        grown: Mutex::default(),
        rendered: AtomicUsize::new(0),
    };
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
    let stats: Vec<String> = t
        .counts
        .keys()
        .filter_map(|k| k.strip_prefix("stat "))
        .filter_map(|k| k.rsplit_once(' ').map(|(key, _)| format!("stat {key}")))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    for key in &stats {
        let (w, l, tie, flat, r) = rate(&t, key);
        println!("{key}: win {w}, loss {l}, tie {tie}, flat {flat}, win rate {r:.4}");
    }
    assert!(t.errors.is_empty(), "{:#?}", t.errors);

    // survey A, table 1 and §1
    assert_eq!(t.get("bch"), 1_571_639);
    // stage 3 (survey §12.6, §12.7): every 0x22 file checked, every one grown but the one
    // distinct file with a flag-4 value at the data end
    let refused = t.get("growth refused 0x22 (flag 4 at the data end)");
    assert_eq!(t.get("reloc checked 0x22"), 210_083);
    assert_eq!(t.get("grown 0x22") + refused, 210_083);
    assert_eq!(t.get("growth refused distinct 0x22"), 1);
    for (compat, n) in [
        (0x04, 2_143),
        (0x07, 632_726),
        (0x08, 71_047),
        (0x20, 48),
        (0x21, 655_592),
        (0x22, 210_083),
    ] {
        assert_eq!(t.get(&format!("compat {compat:#04x}")), n, "{compat:#x}");
    }
    assert_eq!(t.get("camelot 0x08"), 70_675);
    assert_eq!(t.get("camelot 0x07"), 466);
    // §4.2: where the 0x08 BCH lie
    assert_eq!(t.get("place 0x08 NARC [Camelot 0x60]"), 60_755);
    assert_eq!(t.get("place 0x08 loose [Camelot 0x60]"), 6_267);
    assert_eq!(t.get("place 0x08 NARC>NARC [Camelot 0x60]"), 3_653);
    assert_eq!(t.get("place 0x08 loose"), 372);
    assert_eq!(t.get("place 0x07 NARC [Camelot 0x60]"), 466);
    // the data runs into the relocation table: 458 + 63,879 + 48
    assert_eq!(t.get("data runs into the relocation table 0x07"), 458);
    assert_eq!(t.get("data runs into the relocation table 0x08"), 63_879);
    assert_eq!(t.get("data runs into the relocation table 0x20"), 48);
    // header flag bit 1 is never set in a file
    assert_eq!(t.get("relocated already"), 0);
    // table 2: the 14-entry content headers
    assert_eq!(t.get("slots 14"), 13);
    assert_eq!(t.get("slots 15"), 1_571_626);

    // table 4 and §4.1: textures per compat value and per format
    for (compat, n) in [
        (0x04, 1_749),
        (0x07, 389_907),
        (0x08, 54_848),
        (0x20, 267),
        (0x21, 344_114),
        (0x22, 253_872),
    ] {
        assert_eq!(t.get(&format!("textures {compat:#04x}")), n, "{compat:#x}");
    }
    assert_eq!(t.get("camelot textures 0x07"), 207);
    assert_eq!(t.get("textures in the extended data"), 5_269);
    // by PICA format number 0–13: the earlier survey's §2.4 (0x07 with the Camelot ones),
    // survey A §4.1 for 0x08
    let formats: [(u8, [u64; 14]); 4] = [
        (
            0x22,
            [
                385, 257, 4_783, 14_059, 33_049, 1_904, 2_118, 3_664, 1_431, 3_214, 2_751, 1_041,
                57_294, 127_922,
            ],
        ),
        (
            0x21,
            [
                64_920, 92_160, 380, 17_390, 1_070, 7_550, 0, 49_150, 750, 90, 1_350, 140, 70_404,
                38_760,
            ],
        ),
        (
            0x07,
            [
                64_280,
                89_040,
                2_210,
                20_310,
                4_690,
                13_700,
                0,
                50_340,
                1_800,
                50,
                2_520,
                530,
                81_460 + 188,
                58_770 + 19,
            ],
        ),
        (
            0x08,
            [
                119, 34, 8, 480, 575, 125, 25, 44, 15, 0, 0, 15_448, 27_949, 10_026,
            ],
        ),
    ];
    for (compat, counts) in formats {
        for (format, n) in counts.into_iter().enumerate() {
            assert_eq!(
                t.get(&format!("format {compat:#04x} {format}")),
                n,
                "{compat:#x} format {format}"
            );
        }
    }
    // 0x04 and 0x20 together: ETC1 1,161 and ETC1A4 855, nothing else
    let both = |format: u8| {
        t.get(&format!("format 0x04 {format}")) + t.get(&format!("format 0x20 {format}"))
    };
    assert_eq!((both(12), both(13)), (1_161, 855));
    assert_eq!(t.get("textures 0x04") + t.get("textures 0x20"), 1_161 + 855);
    assert_eq!(t.get("camelot format 0x07 12"), 188);
    assert_eq!(t.get("camelot format 0x07 13"), 19);

    // survey B, tables 2, 5–8 and §7.2: the models, their parts and the lookup tables of 0x22
    for (key, n) in [
        ("models 0x22", 93_012),
        ("model files 0x22", 38_617),
        ("model materials 0x22", 256_203),
        ("meshes 0x22", 341_826),
        ("submeshes 0x22", 338_759),
        ("bones 0x22", 430_932),
        ("lut items 0x22", 9_645),
        ("lut files 0x22", 6_866),
        ("lut samplers 0x22 with materials", 55_380),
        // table 2: lights (slot 5), fog (slot 7) and shaders (slot 2)
        ("lights 0x22", 15_266),
        ("light files 0x22", 4_037),
        ("fogs 0x22", 2_930),
        ("fog files 0x22", 2_795),
        ("shaders 0x22", 2_542),
        ("shader files 0x22", 70),
        // §8.1: fog types, start <= end and density; the lights' types, attenuation names
        // (exactly with flag bit 1) and distances; the shaders' programs
        ("fog type 0", 77),
        ("fog type 1", 2_077),
        ("fog type 2", 776),
        ("fog start <= end", 2_923),
        ("fog density > 0", 2_874),
        ("light type 2", 3_678),
        ("light type 9", 8_023),
        ("light type 10", 2_464),
        ("light type 11", 20),
        ("light type 9 names false", 8_023),
        ("light type 10 names true", 2_167),
        ("light type 10 names false", 297),
        ("light type 11 names true", 20),
        ("light type 11 spot names true", 20),
        ("light type 10 spot names false", 2_464),
        ("light distance", 2_187),
        ("light distance start < end", 2_187),
        ("shader program at the pointer", 2_542),
        ("shader vertex program below the count", 2_542),
        ("shader names read true", 2_542),
        ("shader uniforms read true", 2_542),
    ] {
        assert_eq!(t.get(key), n, "{key}");
    }
    // the direction at +64 (measured, not in the survey): a unit vector in every light of
    // types 9 to 11
    assert_eq!(
        (
            t.get("light direction unit true"),
            t.get("light direction unit false")
        ),
        (10_507, 0)
    );
    // §5.2: positions × W7 + (W3, W2, W1) inside the type-4 box. Kind 0 and kind 1 as stored
    // (model space; the first palette bone's world matrix puts most kind-0 meshes out of their
    // box), kind 2 in the space of its bone
    assert_eq!(t.get("box kind 0 as stored in"), 125_038);
    assert_eq!(t.get("box kind 0 as stored near"), 36);
    assert_eq!(t.get("box kind 0 as stored out"), 3);
    assert_eq!(t.get("box kind 1 as stored in"), 8_929);
    assert!(t.get("box kind 0 by palette[0] in") < t.get("box kind 0 as stored in"));
    assert!(t.get("box kind 2 by palette[0] in") > 8 * t.get("box kind 2 as stored in"));
    // weights × W8 sum to 1 (±0.02): 10,461 of 10,461 meshes
    assert_eq!(
        (t.get("weights sum to 1"), t.get("weights do not sum to 1")),
        (10_461, 0)
    );
    // the readings the survey checked: normals × W6 of unit length (86,895 of 87,214 meshes),
    // world × inverse = identity (429,255 of 430,932 bones)
    let (unit, not) = (t.get("normals unit"), t.get("normals not unit"));
    assert!(
        unit * 100 >= 99 * (unit + not),
        "normals: {unit} unit, {not} not"
    );
    let identity = t.get("bone world × inverse identity");
    assert!(identity * 100 >= 99 * 430_932, "bones: {identity} identity");
    assert_eq!(
        t.get("models rendered"),
        seen.rendered.load(Ordering::Relaxed) as u64
    );
    assert!(t.get("models exported to GLB") > 0);

    // survey B table 2: the animation items of slots 8–13, per occurrence
    for (slot, files, items) in [
        (8, 132_963, 177_174),
        (9, 91_299, 127_298),
        (10, 1_636, 14_609),
        (11, 528, 1_841),
        (12, 2_074, 4_106),
        (13, 7, 7),
    ] {
        assert_eq!(
            t.get(&format!("anim files 0x22 slot {slot}")),
            files,
            "slot {slot}"
        );
        assert_eq!(
            t.get(&format!("anim items 0x22 slot {slot}")),
            items,
            "slot {slot}"
        );
    }
    // every skeletal and material animation reads and maps; its keys are sorted and finite
    assert_eq!(t.get("anim read slot 8"), 177_174);
    assert_eq!(t.get("anim read slot 9"), 127_298);
    assert_eq!(t.get("neutral animations"), 177_174 + 127_298);
    assert_eq!(t.get("anim keys sorted false"), 0);
    assert_eq!(t.get("anim keys finite false"), 0);
    assert_eq!(t.get("neutral curve plays false"), 0);
    assert_eq!(t.get("neutral curve holds past its end false"), 0);
    assert_eq!(t.get("anim posed model finite false"), 0);
    // no real track starts past the bound the neutral form pads to
    assert_eq!(t.get("anim track starts past the bound"), 0);
    // what is listed and not played: slot 10 and slots 11–13 item by item
    assert_eq!(t.get("neutral listed visibility: not played yet"), 14_609);
    for (slot, n) in [(11, 1_841), (12, 4_106), (13, 7)] {
        assert_eq!(
            t.get(&format!("neutral listed slot {slot}: not read yet")),
            n
        );
    }
    for (k, v) in &t.counts {
        if k.starts_with("anim ") || k.starts_with("neutral ") {
            println!("{k}: {v}");
        }
    }

    // survey B, tables 2, 3, 9 and §8.3: the other compat values, read as the gate table says
    // (Task 7). Item counts per occurrence; meshes and draws equal the relocation counts of
    // their vertex and index flags (table 3)
    for (c, models, files, materials, params, meshes, wide, narrow, shaders) in [
        (
            0x21, 53_066, 53_066, 263_410, 263_410, 334_680, 153_178, 218_922, 1_650,
        ),
        (
            0x07, 47_503, 47_503, 229_726, 229_726, 274_505, 120_114, 189_129, 82_240,
        ),
        (
            0x08, 4_999, 4_999, 65_777, 65_777, 75_489, 7_255, 61_516, 320,
        ),
        (0x20, 60, 12, 306, 306, 309, 126, 183, 12),
        // 0x04: 6,573 + 7 models; materials 39,846 + 16 slot-1 items, every one with its
        // parameters read (survey §13.6, plan A); shaders 12 + 36 (the 14-slot files)
        (0x04, 6_580, 190, 39_862, 39_862, 39_868, 15_706, 24_168, 48),
    ] {
        let k = |key: &str| t.get(&format!("{key} {c:#04x}"));
        let got = (
            t.get(&format!("models {c:#04x}")),
            t.get(&format!("model files {c:#04x}")),
            t.get(&format!("model materials {c:#04x}")),
            t.get(&format!("model materials {c:#04x} with parameters")),
            t.get(&format!("meshes {c:#04x}")),
            k("draw wide true"),
            k("draw wide false"),
            t.get(&format!("shaders {c:#04x}")),
        );
        let want = (
            models, files, materials, params, meshes, wide, narrow, shaders,
        );
        assert_eq!(got, want, "{c:#x}");
    }
    for (c, n) in [
        (0x21, 1_521_672),
        (0x07, 1_401_158),
        (0x08, 78_010),
        (0x20, 60),
        (0x04, 6_495),
    ] {
        assert_eq!(t.get(&format!("bones {c:#04x}")), n, "{c:#x}");
    }
    for (c, items, samplers) in [
        (0x21, 25_920, 88_750),
        (0x07, 27_592, 90_550),
        (0x08, 4_026, 3_853),
        (0x04, 2, 4),
    ] {
        assert_eq!(t.get(&format!("lut items {c:#04x}")), items, "{c:#x}");
        assert_eq!(
            t.get(&format!("lut samplers {c:#04x} with materials")),
            samplers,
            "{c:#x}"
        );
    }
    for (key, n) in [
        ("lights 0x08", 6_482),
        ("light files 0x08", 1_668),
        ("fogs 0x08", 2_916),
        ("fog files 0x08", 1_307),
        ("fog start <= end 0x08", 2_916),
        ("fog density > 0 0x08", 2_916),
        (
            "neutral models unread material colours: not read yet 0x04",
            6_580,
        ),
        ("neutral models unread materials: not read yet 0x04", 0),
        ("lights 0x21", 230),
        ("anim read slot 8 0x21", 7_984),
        ("anim read slot 9 0x21", 369_466),
        ("neutral listed visibility: not played yet 0x21", 174_020),
    ] {
        assert_eq!(t.get(key), n, "{key}");
    }
    // the animation items per compat value (table 2): slots 8 and 9 read and play since plan A
    // (survey §13.1), slot 10 is listed
    for (c, slot, items) in [
        (0x07, 8, 5_650),
        (0x07, 9, 353_845),
        (0x07, 10, 169_630),
        (0x08, 8, 12_137),
        (0x08, 9, 48_105),
        (0x08, 10, 45_941),
        (0x20, 9, 33),
        (0x04, 8, 56),
        (0x04, 9, 1_944 + 56),
    ] {
        assert_eq!(t.get(&format!("anim items {c:#04x} slot {slot}")), items);
        let (read, listed) = if slot == 10 { (0, items) } else { (items, 0) };
        assert_eq!(
            t.get(&format!("anim read slot {slot} {c:#04x}")),
            read,
            "{c:#x} slot {slot}"
        );
        assert_eq!(
            t.get(&format!("anim listed slot {slot} {c:#04x}")),
            listed,
            "{c:#x} slot {slot}"
        );
        assert_eq!(
            t.get(&format!(
                "neutral listed slot {slot}: not played yet {c:#04x}"
            )),
            listed
        );
    }
    // every curve of every version reads and plays: segments touch and span their curve,
    // every frame of the range is a number, repeat mode 1 loops (survey §13.1, §13.2)
    for c in ["", " 0x21", " 0x07", " 0x08", " 0x20", " 0x04"] {
        for key in [
            "anim keys sorted false",
            "anim keys finite false",
            "anim segments touch false",
            "anim curve spans its segments false",
            "neutral curve plays false",
            "neutral curve in range finite false",
            "neutral curve loops false",
            "neutral curve holds past its end false",
            "anim posed model finite false",
        ] {
            assert_eq!(t.get(&format!("{key}{c}")), 0, "{key}{c}");
        }
    }
    // 0x08 boxes, read transposed (survey §13.7): the stored positions lie in or near them
    let out08 = t.get("box kind 1 as stored out 0x08") + t.get("box kind 2 as stored out 0x08");
    let in08 = t.get("box kind 1 as stored in 0x08") + t.get("box kind 2 as stored in 0x08");
    assert!(out08 * 100 < in08, "0x08 boxes: {in08} in, {out08} out");
    // what stays not read yet, by slot (table 2)
    for (key, n) in [
        ("not read yet slot 1 items 0x04", 0),
        ("not read yet slot 5 items 0x07", 280),
        ("not read yet slot 5 items 0x21", 0),
        ("not read yet slot 6 items 0x08", 2_105),
        ("not read yet slot 6 items 0x07", 8),
        ("not read yet slot 11 items 0x08", 28),
        ("not read yet slot 12 items 0x08", 2_011),
        ("not read yet slot 12 items 0x07", 8),
        ("not read yet slot 14 items 0x08", 1_614),
    ] {
        assert_eq!(t.get(key), n, "{key}");
    }

    // width and height in register 0x082: the PICA's order wins by far (a wrong order would
    // win about half); the rate is printed above
    let (win, loss, _, _, dims) = rate(&t, "stat dims");
    assert!(
        win >= 20 * loss,
        "dims: {win} wins, {loss} losses, rate {dims:.4}"
    );
}

/// The animation items of slots 8–13 (survey table 2) and, for slots 8 and 9, every element,
/// curve and key (survey §9), one file's worth; then the neutral form: every animation maps
/// onto `citrustool-model`'s `anim`, its curves play within their frame range, and (once per
/// distinct file) a skeletal animation poses the file's first model.
/// Whether the quantised values of a curve look right with the stored value scale and offset
/// applied (+16, +20; survey §9.3 bounds-only) and without them: colours (type 5) in 0–1, and
/// rotations (type 4, channels 3–5) within ±4π.
fn value_scale_stats(kind: u16, channel: usize, c: &h3d::H3dCurve, t: &mut Tally) {
    // one segment in 0x21 and 0x22, where these statistics were taken
    let [seg] = &c.segments[..] else { return };
    if ![1u8, 2, 4, 5, 7].contains(&seg.format) {
        return;
    }
    let what = match (kind, channel) {
        (5, _) => "colour",
        (4, 3..=5) => "rotation",
        _ => {
            t.add(format!(
                "anim scale/offset other identity {}",
                seg.value_scale == 1.0 && seg.value_offset == 0.0
            ));
            return;
        }
    };
    t.add(format!(
        "anim scale/offset {what} identity {}",
        seg.value_scale == 1.0 && seg.value_offset == 0.0
    ));
    let fits = |v: f32| match what {
        "colour" => (-0.01..=1.01).contains(&v),
        _ => v.abs() <= 4.0 * std::f32::consts::PI,
    };
    for k in &seg.keys {
        // the keys hold the value with them applied
        let raw = if seg.value_scale != 0.0 {
            (k.value - seg.value_offset) / seg.value_scale
        } else {
            f32::NAN
        };
        t.add(format!("anim scale/offset {what} keys"));
        if fits(k.value) {
            t.add(format!("anim scale/offset {what} fits applied"));
        }
        if fits(raw) {
            t.add(format!("anim scale/offset {what} fits raw"));
        }
    }
}

fn count_animations(b: &[u8], bch: &Bch, t: &mut Tally, once: &mut Tally) {
    for slot in 8..14u8 {
        match bch.entries(Slot::Raw(slot)) {
            Ok(e) if !e.is_empty() => {
                t.add(format!("anim files 0x22 slot {slot}"));
                t.add_n(format!("anim items 0x22 slot {slot}"), e.len());
            }
            Ok(_) => {}
            Err(e) => t.fail(format!("anim slot {slot} entries: {e}")),
        }
    }
    // the curves seen, kept alive: a dropped one's address may come back for another
    let mut curves: HashMap<*const h3d::H3dCurve, std::sync::Arc<h3d::H3dCurve>> = HashMap::new();
    let mut check_curve = |c: &std::sync::Arc<h3d::H3dCurve>, t: &mut Tally| {
        if curves
            .insert(std::sync::Arc::as_ptr(c), c.clone())
            .is_some()
        {
            t.add("anim curve shared");
            return;
        }
        for s in &c.segments {
            t.add(format!("anim curve format {}", s.format));
            t.add(format!("anim curve interpolation {}", s.interpolation));
        }
        t.add(format!("anim curve segments {}", c.segments.len()));
        t.add_n("anim segments", c.segments.len());
        // survey C1/C2: the wrapper spans its segments, which touch
        let spans = c.segments.first().is_some_and(|s| s.start == c.start)
            && c.segments.last().is_some_and(|s| s.end == c.end);
        t.add(format!("anim curve spans its segments {spans}"));
        let touch = c.segments.windows(2).all(|w| w[0].end == w[1].start);
        t.add(format!("anim segments touch {touch}"));
        for s in &c.segments {
            if s.format == 8 {
                t.add("anim segment constant");
            }
        }
        t.add(format!("anim curve repeat {}/{}", c.before, c.after));
        let keys: Vec<&h3d::H3dKey> = c.keys().collect();
        let sorted = keys.windows(2).all(|w| w[0].frame <= w[1].frame);
        t.add(format!("anim keys sorted {sorted}"));
        if keys.is_empty() {
            t.add("anim curve without keys");
        }
        let past = keys.iter().any(|k| k.frame > c.end + 1e-3);
        if past {
            t.add(format!(
                "anim keys past the end format {}",
                c.segments[0].format
            ));
        }
        let finite = keys
            .iter()
            .all(|k| k.frame.is_finite() && k.value.is_finite() && k.in_slope.is_finite());
        t.add(format!("anim keys finite {finite}"));
    };
    for slot in [8u8, 9, 10] {
        if h3d::animation_listing(bch.header().compat, Slot::Raw(slot)).is_none() {
            continue;
        }
        // a 14-slot header's slot 10 is not listed: count what it holds
        if slot == 10 && bch.slot_count() != 15 {
            let n = bch.entries(Slot::Raw(slot)).map_or(0, |e| e.len());
            t.add_n("anim unlisted slot 10 of 14-slot files", n);
            continue;
        }
        let list = match h3d::animation_items(bch, Slot::Raw(slot)) {
            Ok(list) => list,
            Err(e) => {
                t.fail(format!("anim listed slot {slot}: {e}"));
                continue;
            }
        };
        for (_, a) in list {
            let a = match a {
                Ok(a) => a,
                Err(e) => {
                    t.fail(format!("anim listed slot {slot}: {e}"));
                    continue;
                }
            };
            t.add(format!("anim listed slot {slot}"));
            t.add_n(
                format!("anim listed elements slot {slot}"),
                a.count as usize,
            );
            for e in a.elements.iter().flatten() {
                t.add(format!("anim head slot {slot} type {}", e.kind));
                t.add(format!("anim head named {}", e.name.is_some()));
            }
        }
    }
    for slot in [8u8, 9] {
        if !read_in(bch, Slot::Raw(slot)) {
            continue;
        }
        let list = match h3d::animations(bch, Slot::Raw(slot)) {
            Ok(list) => list,
            Err(e) => {
                t.fail(format!("anim slot {slot}: {e}"));
                continue;
            }
        };
        for (_, a) in list {
            let a = match a {
                Ok(a) => a,
                Err(e) => {
                    t.fail(format!("anim slot {slot}: {e}"));
                    continue;
                }
            };
            t.add(format!("anim read slot {slot}"));
            for e in &a.elements {
                t.add(format!("anim element slot {slot} type {}", e.kind));
                if slot == 9 {
                    t.add(format!("anim material target {} type {}", e.target, e.kind));
                }
                let channels: Vec<&h3d::Channel> = match &e.value {
                    h3d::H3dValue::Transform(c) => c.iter().collect(),
                    h3d::H3dValue::Channels(c) => c.iter().collect(),
                    h3d::H3dValue::Baked(baked) => {
                        for part in [&baked.scale, &baked.rotation, &baked.translation]
                            .into_iter()
                            .flatten()
                        {
                            match part {
                                h3d::Part::Track(tr) => {
                                    t.add(format!("anim track starts at 0 {}", tr.start == 0.0));
                                    if tr.start > h3d::anim::MAX_TRACK {
                                        t.add("anim track starts past the bound");
                                    }
                                }
                                h3d::Part::Constant(_) => t.add("anim baked constant"),
                            }
                        }
                        Vec::new()
                    }
                };
                for (k, c) in channels.into_iter().enumerate() {
                    match c {
                        h3d::Channel::Curve(c) => {
                            value_scale_stats(e.kind, k, c, t);
                            check_curve(c, t)
                        }
                        h3d::Channel::Unmatched(_) => {
                            t.add(format!("anim unmatched type {}", e.kind))
                        }
                        h3d::Channel::Constant(_) => t.add("anim constant"),
                        h3d::Channel::Absent => t.add("anim absent"),
                    }
                }
            }
        }
    }
    // the neutral form
    let read = match citrustool_model::bch::read_animations(b) {
        Ok(read) => read,
        Err(e) => {
            t.fail(format!("neutral animations: {e}"));
            return;
        }
    };
    for (_, why) in &read.failed {
        t.fail(format!("neutral animation: {why}"));
    }
    t.add_n("neutral animations", read.animations.len());
    for (_, what) in &read.listed {
        let what = match what.split_once(": ") {
            Some(_) if what.starts_with("slot ") || what.starts_with("visibility") => what.clone(),
            Some((_, rest)) => rest.to_string(),
            None => what.clone(),
        };
        t.add(format!("neutral listed {what}"));
    }
    for a in &read.animations {
        for e in &a.elements {
            let curves: Vec<&citrustool_model::anim::Curve> = match &e.value {
                citrustool_model::anim::Value::Transform(x) => x
                    .scale
                    .iter()
                    .chain(&x.rotation)
                    .chain(&x.translation)
                    .flatten()
                    .collect(),
                citrustool_model::anim::Value::Numbers(n) => n.iter().flatten().collect(),
                _ => Vec::new(),
            };
            for c in curves {
                // within the range every key plays its value; the frame range bounds playback
                let keys = c.segments.iter().flat_map(|s| &s.keys);
                let plays = keys
                    .filter(|k| (c.start..=c.end).contains(&k.frame))
                    .all(|k| c.at(k.frame).is_finite());
                let held = c.end <= c.start || (c.at(c.end + 100.0) - c.at(c.end)).abs() <= 1e-4;
                t.add(format!("neutral curve plays {plays}"));
                // every frame of the range evaluates to a number
                let span = c.end - c.start;
                let steps = if span > 0.0 && span.is_finite() {
                    16
                } else {
                    0
                };
                let finite = (0..=steps).all(|i| {
                    c.at(c.start + span * i as f32 / steps.max(1) as f32)
                        .is_finite()
                });
                t.add(format!("neutral curve in range finite {finite}"));
                // repeat mode 1 after the end plays the range again (survey §13.2)
                if c.after == citrustool_model::anim::Repeat::Repeat && span > 0.0 {
                    let loops = [0.25f32, 0.5, 0.75].iter().all(|f| {
                        let (a, b) = (c.at(c.start + span * f), c.at(c.end + span * f));
                        (a - b).abs() <= 1e-3 * (1.0 + a.abs())
                    });
                    t.add(format!("neutral curve loops {loops}"));
                }
                if c.after == citrustool_model::anim::Repeat::None {
                    t.add(format!("neutral curve holds past its end {held}"));
                }
            }
        }
    }
    // pose the file's first model with its first skeletal animation (once per distinct file)
    let Some(skeletal) = read
        .animations
        .iter()
        .find(|a| a.kind == citrustool_model::anim::Kind::Skeletal)
    else {
        return;
    };
    let Some(model) = citrustool_model::bch::models(b)
        .ok()
        .and_then(|m| m.into_iter().next())
    else {
        return;
    };
    let fit = citrustool_model::pose::fit(&model, skeletal);
    if fit <= 0.0 {
        once.add("anim pose: no bone of the model");
        return;
    }
    let posed = citrustool_model::pose::apply(&model, &[skeletal], skeletal.frames / 2.0);
    let finite = posed
        .meshes
        .iter()
        .flat_map(|m| &m.positions)
        .all(|p| p.iter().all(|v| v.is_finite()));
    once.add(format!("anim posed model finite {finite}"));
}

/// The items of a slot that read; each one that fails is counted as a failure by itself.
fn each<T>(
    r: Result<Vec<h3d::Named<T>>, h3d::H3dError>,
    t: &mut Tally,
    what: &str,
) -> Result<Vec<T>, h3d::H3dError> {
    Ok(r?
        .into_iter()
        .filter_map(|(_, x)| x.map_err(|e| t.fail(format!("{what}: {e}"))).ok())
        .collect())
}

/// Lights, fog and shader items (survey §8, table 2), one file's worth.
fn count_scene(b: &[u8], bch: &Bch, t: &mut Tally) {
    let luts: HashSet<String> = bch
        .entries(Slot::Luts)
        .map(|e| e.into_iter().map(|e| e.name).collect())
        .unwrap_or_default();
    let lights = if read_in(bch, Slot::Raw(5)) {
        each(h3d::lights(bch), t, "light")
    } else {
        Ok(Vec::new())
    };
    match lights {
        Ok(list) => {
            if !list.is_empty() {
                t.add("light files 0x22");
            }
            for l in &list {
                t.add("lights 0x22");
                t.add(format!("light type {}", l.kind));
                if let Some(d) = l.direction {
                    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                    t.add(format!("light direction unit {}", (len - 1.0).abs() < 0.01));
                }
                let names = l.flags[1] & h3d::light::FLAG_DISTANCE_NAMES != 0;
                if l.kind >= h3d::light::KIND_FIRST_FULL {
                    t.add(format!("light type {} names {names}", l.kind));
                    t.add(format!(
                        "light type {} spot names {}",
                        l.kind,
                        l.spot_tables.is_some()
                    ));
                }
                t.add(format!("light on {}", l.on()));
                if l.kind == h3d::light::KIND_FIRST_FULL {
                    let d = l.direction.unwrap();
                    t.add(format!(
                        "light type 9 on {} travels down {}",
                        l.on(),
                        d[1] < 0.0
                    ));
                    t.add(format!(
                        "light type 9 position zero {}",
                        l.position == [0.0; 3]
                    ));
                }
                if let Some((start, end)) = l.distance.filter(|_| l.has_attenuation()) {
                    t.add("light distance");
                    if start < end {
                        t.add("light distance start < end");
                    }
                }
                for (a, b) in [&l.distance_tables, &l.spot_tables].into_iter().flatten() {
                    t.add("light table pairs");
                    if luts.contains(a) && luts.contains(b) {
                        t.add("light table pairs resolve");
                    }
                    t.add_n("light table names", 2);
                    t.add_n(
                        "light table names resolve",
                        usize::from(luts.contains(a)) + usize::from(luts.contains(b)),
                    );
                }
            }
        }
        Err(e) => t.fail(format!("lights: {e}")),
    }
    let fogs = if read_in(bch, Slot::Raw(7)) {
        each(h3d::fogs(bch), t, "fog")
    } else {
        Ok(Vec::new())
    };
    match fogs {
        Ok(list) => {
            if !list.is_empty() {
                t.add("fog files 0x22");
            }
            for f in &list {
                t.add("fogs 0x22");
                t.add(format!("fog type {}", f.kind));
                if f.start <= f.end {
                    t.add("fog start <= end");
                }
                if f.density > 0.0 {
                    t.add("fog density > 0");
                }
            }
        }
        Err(e) => t.fail(format!("fogs: {e}")),
    }
    match each(h3d::shaders(bch), t, "shader") {
        Ok(list) => {
            if !list.is_empty() {
                t.add("shader files 0x22");
            }
            for s in &list {
                t.add("shaders 0x22");
                match citrustool_model::shader::programs(&b[s.dvlb.start..s.dvlb.end]).first() {
                    Some(p) if p.at == 0 => t.add("shader program at the pointer"),
                    _ => t.fail("a shader's DVLB is not the first in its bytes"),
                }
                if usize::from(s.vertex) < dvlb_entries(&b[s.dvlb.clone()]) {
                    t.add("shader vertex program below the count");
                }
                if s.geometry.is_none() {
                    t.add("shader without a geometry program");
                }
            }
        }
        Err(e) => t.fail(format!("shaders: {e}")),
    }
    // the neutral form: every shader's names read
    match citrustool_model::bch::shaders(b) {
        Ok(list) => {
            for s in &list {
                t.add(format!("shader names read {}", !s.programs.is_empty()));
                t.add(format!("shader uniforms read {}", !s.uniforms.is_empty()));
            }
        }
        Err(e) => t.fail(format!("neutral shaders: {e}")),
    }
    if read_in(bch, Slot::Raw(5))
        && let Err(e) = citrustool_model::bch::lights(b)
    {
        t.fail(format!("neutral lights: {e}"));
    }
    if read_in(bch, Slot::Raw(7))
        && let Err(e) = citrustool_model::bch::fogs(b)
    {
        t.fail(format!("neutral fogs: {e}"));
    }
}

/// How many DVLEs (entries) the DVLB at the start of `b` has.
fn dvlb_entries(b: &[u8]) -> usize {
    b.get(4..8)
        .map_or(0, |w| u32::from_le_bytes(w.try_into().unwrap()) as usize)
}
