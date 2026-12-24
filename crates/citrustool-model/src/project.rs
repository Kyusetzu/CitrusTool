//! The models of an unpacked project: which files hold them, reading them, and finding their
//! textures, which often live in other files (found by name, the nearest file first).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use citrus_core::output::{Cancel, lies_inside};
use citrustool_archive::verdicts::{Stamp, Verdicts};
use citrustool_archive::{members, wrap};
use citrustool_h3d as h3d;
use citrustool_texture::{bch as texture_bch, cbmd, cgfx as texture_cgfx, gftex, lz11, pica};
use serde::Deserialize;

use crate::ModelError;
use crate::anim::{self, Animation, Kind};
use crate::export::{Clip, Options, export, safe_name};
use crate::fog::{self, Fog};
use crate::light::{self, Light};
use crate::pose;
use crate::render::{Camera, Texture, Textures};
use crate::scene::Model;
use crate::{bch, cgfx, div, gfanim, gfmodel, gfmotion, kcl};

mod gf;

/// A file larger than this is not a model file of a 3DS game.
const MAX_FILE: u64 = 64 * 1024 * 1024;
/// How much of a file is read to tell whether it holds models.
const HEAD: u64 = 64 * 1024;

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    content: Vec<ManifestContent>,
}

#[derive(Deserialize)]
struct ManifestContent {
    folder: String,
}

/// Where the first change of a file keeps its original.
pub const ORIGINALS: &str = ".citrus/model/original";

/// Where a texture lives: a file, by path from the project's root.
#[derive(Debug, Clone, Default)]
pub struct TextureIndex {
    by_name: HashMap<String, Vec<String>>,
    /// The same for light tables, by "sampler/table".
    tables: HashMap<String, Vec<String>>,
}

impl TextureIndex {
    /// Takes in what the file at `path` holds.
    fn add(&mut self, path: &str, bytes: &[u8]) {
        for texture in texture_names(bytes) {
            let files = self.by_name.entry(texture).or_default();
            files.push(path.to_string());
        }
        for (key, _) in luts_of(bytes).unwrap_or_default() {
            self.tables.entry(key).or_default().push(path.to_string());
        }
    }

    /// The file nearest to `near` that holds the texture or table.
    fn nearest<'a>(
        files: &'a HashMap<String, Vec<String>>,
        name: &str,
        near: &str,
    ) -> Option<&'a String> {
        (files.get(name)?.iter()).max_by_key(|f| shared_folders(f, near))
    }

    /// The files holding the texture of this name, by path from the project's root.
    pub fn files(&self, name: &str) -> &[String] {
        self.by_name.get(name).map_or(&[], Vec::as_slice)
    }

    /// The light table that takes the place of `wanted` ("set/table") where no file holds the set:
    /// the one of the same name in another set, and the file with it nearest to `folder`. Happy
    /// Home Designer's materials name sets of their own (`Lut_furniture`), and its files hold
    /// every table those name in one set for the whole game.
    fn stand_in(&self, wanted: &str, folder: &str) -> Option<(&String, &String)> {
        let name = |k: &str| k.rsplit_once('/').map(|(_, n)| n.to_string());
        let table = name(wanted)?;
        let key = (self.tables.keys())
            .filter(|k| name(k).as_ref() == Some(&table))
            .min()?;
        let files = self.tables.get(key)?;
        Some((key, files.iter().max_by_key(|f| shared_folders(f, folder))?))
    }

    /// The texture of the project whose name is most like this one, and a file that holds it; for a
    /// name found nowhere. At least half of it must match, from its start.
    pub fn similar(&self, name: &str) -> Option<(String, String)> {
        let shared = |other: &str| {
            name.bytes()
                .zip(other.bytes())
                .take_while(|(a, b)| a == b)
                .count()
        };
        let best = self
            .by_name
            .keys()
            .filter(|k| k.as_str() != name)
            .max_by_key(|k| (shared(k), std::cmp::Reverse(k.as_str())))?;
        if shared(best) * 2 < name.len().max(1) {
            return None;
        }
        let file = self.by_name.get(best)?.first()?;
        Some((best.clone(), file.clone()))
    }
}

/// What an animation plays with: ACNL keeps a face's material animation beside its body's, as
/// `name_e1`, and Super Mario 3D Land a body's material animations as `name.cmtpa`, `name.cmcla`
/// and `name.cmtsa` (after the files they were made from); the game starts them together. Without
/// another one of that name in the file it stands alone.
fn body_of<'a>(name: &'a str, names: &[&str]) -> &'a str {
    if let Some((base, n)) = name.rsplit_once("_e")
        && !n.is_empty()
        && n.bytes().all(|b| b.is_ascii_digit())
        && names.contains(&base)
    {
        return base;
    }
    let Some(at) = name.rfind('.').filter(|&at| ends_a_body(&name[at..])) else {
        return name;
    };
    let base = &name[..at];
    let with = |n: &&str| *n != name && n.strip_prefix(base).is_some_and(ends_a_body);
    if names.iter().any(with) { base } else { name }
}

/// Whether this is what follows a body's name in the name of what plays with it, or nothing.
fn ends_a_body(rest: &str) -> bool {
    rest.is_empty()
        || rest
            .strip_prefix(".cm")
            .is_some_and(|r| r.len() == 3 && r.ends_with('a'))
}

/// One animation of a project, or what plays together under its name: a file's skeleton, material
/// and visibility animations often share one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnimationInfo {
    pub file: String,
    pub name: String,
    pub frames: f32,
    pub looping: bool,
    pub kinds: Vec<Kind>,
    /// The bones it moves.
    bones: Vec<String>,
    /// The materials it changes.
    materials: Vec<String>,
    /// The meshes it shows and hides, where it names them.
    meshes: Vec<String>,
}

/// The project's animations, without their curves.
#[derive(Debug, Clone, Default)]
pub struct AnimationIndex {
    list: Vec<AnimationInfo>,
    /// The files with lights, with cameras and with fogs.
    lights: Vec<LightSet>,
    cameras: Vec<FileCamera>,
    fogs: Vec<FileFog>,
}

/// A file's lights, which light a scene together.
#[derive(Debug, Clone, PartialEq)]
pub struct LightSet {
    pub file: String,
    pub lights: Vec<Light>,
}

/// One camera of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct FileCamera {
    pub file: String,
    pub name: String,
    pub camera: Camera,
    /// Across the height, in radians.
    pub fov: f32,
}

/// One fog of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct FileFog {
    pub file: String,
    pub name: String,
    pub fog: Fog,
}

/// What lies with a model in its archive.
#[derive(Debug, Clone, Default)]
pub struct Near {
    /// The motions beside a Pokémon's model, which are its own.
    pub sure: Vec<AnimationInfo>,
    /// What all files of its archive hold, its own among them.
    around: std::sync::Arc<Around>,
}

impl Near {
    /// That its archive holds more than was looked through, for the reader.
    pub fn note(&self) -> Option<String> {
        self.around.cut.then(|| {
            format!(
                "its archive holds more than {} MiB of model files: what lies in the last of them \
                 is not listed",
                AROUND >> 20
            )
        })
    }

    /// The files of the archive that hold the texture of this name.
    pub fn texture_files(&self, name: &str) -> &[String] {
        self.around.textures.files(name)
    }
}

/// What the model files of one archive hold.
#[derive(Debug, Clone, Default)]
struct Around {
    textures: TextureIndex,
    animations: AnimationIndex,
    /// The archive holds more than was looked through.
    cut: bool,
}

/// See [`ModelProject::around`]: what was found last.
#[derive(Debug)]
struct KeptAround {
    /// The archive or member looked through.
    key: String,
    /// The archive's size and time then.
    state: (u64, Option<std::time::SystemTime>),
    /// The files looked at.
    looked_at: HashSet<String>,
    found: std::sync::Arc<Around>,
}

fn by_nearness<T>(lists: [&[T]; 2], file: impl Fn(&T) -> &str, near: &str) -> Vec<T>
where
    T: Clone,
{
    let mut out: Vec<&T> = lists.into_iter().flatten().collect();
    out.sort_by_cached_key(|t| {
        (
            file(t) != near,
            std::cmp::Reverse(shared_folders(file(t), near)),
            file(t).to_string(),
        )
    });
    out.into_iter().cloned().collect()
}

impl AnimationIndex {
    /// Takes in what the file at `path` holds.
    fn add(&mut self, path: &str, bytes: &[u8]) {
        let lights = lights_of(bytes).unwrap_or_default();
        if !lights.is_empty() {
            self.lights.push(LightSet {
                file: path.to_string(),
                lights: lights.into_iter().map(|(_, l)| l).collect(),
            });
        }
        for (name, camera, fov) in cameras_of(bytes).unwrap_or_default() {
            self.cameras.push(FileCamera {
                file: path.to_string(),
                name,
                camera,
                fov,
            });
        }
        for (name, fog) in fogs_of(bytes).unwrap_or_default() {
            self.fogs.push(FileFog {
                file: path.to_string(),
                name,
                fog,
            });
        }
        if let Ok(animations) = animations_of(bytes) {
            self.list.extend(together(path, animations));
        }
    }

    /// The sets of lights of the project and of the model's archive, those nearest to its `file`
    /// first.
    pub fn light_sets(&self, file: &str, near: &Near) -> Vec<LightSet> {
        let around = &near.around.animations.lights;
        by_nearness([&self.lights, around], |l| &l.file, file)
    }

    /// The cameras, as [`Self::light_sets`].
    pub fn cameras(&self, file: &str, near: &Near) -> Vec<FileCamera> {
        let around = &near.around.animations.cameras;
        by_nearness([&self.cameras, around], |c| &c.file, file)
    }

    /// The fogs, as [`Self::light_sets`].
    pub fn fogs(&self, file: &str, near: &Near) -> Vec<FileFog> {
        let around = &near.around.animations.fogs;
        by_nearness([&self.fogs, around], |f| &f.file, file)
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// What can play on this model of the file at `file`: its file's own first, then what lies
    /// `near` ([`ModelProject::animations_near`]), then other files' by how near they lie. From
    /// another file an animation must suit the model: most of what it names exists here, and a
    /// skeleton's moves more than a bone or two of it.
    pub fn for_model(&self, model: &Model, file: &str, near: &Near) -> Vec<AnimationInfo> {
        let has_bone = |b: &String| model.bones.iter().any(|x| &x.name == b);
        let has_material = |m: &String| model.materials.iter().any(|x| &x.name == m);
        let mut out: Vec<&AnimationInfo> = self
            .list
            .iter()
            .chain(&near.around.animations.list)
            .filter(|a| {
                let bones = a.bones.iter().filter(|b| has_bone(b)).count();
                let materials = a.materials.iter().filter(|m| has_material(m)).count();
                if a.file == file {
                    return bones > 0 || materials > 0 || a.kinds.contains(&Kind::Visibility);
                }
                if !a.bones.is_empty() {
                    return bones * 2 >= a.bones.len()
                        && bones * 4 >= model.bones.len()
                        && bones > 0;
                }
                materials > 0 && materials * 2 >= a.materials.len()
            })
            .collect();
        out.sort_by_cached_key(|a| {
            (
                a.file != file,
                std::cmp::Reverse(shared_folders(&a.file, file)),
                a.file.clone(),
                a.name.clone(),
            )
        });
        let own = out.iter().take_while(|a| a.file == file).count();
        let has_mesh = |m: &String| model.meshes.iter().any(|x| &x.name == m);
        let suits = |a: &&AnimationInfo| {
            a.bones.iter().any(has_bone)
                || a.materials.iter().any(has_material)
                || a.meshes.iter().any(has_mesh)
        };
        out.splice(own..own, near.sure.iter().filter(suits));
        out.into_iter().cloned().collect()
    }
}

/// `animations` of the file at `path` as what plays together under one name each.
fn together(path: &str, animations: Vec<Animation>) -> Vec<AnimationInfo> {
    let names: Vec<String> = animations.iter().map(|a| a.name.clone()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut list: Vec<AnimationInfo> = Vec::new();
    for a in animations {
        if !matches!(a.kind, Kind::Skeletal | Kind::Material | Kind::Visibility) {
            continue;
        }
        let base = body_of(&a.name, &names);
        let at = list.iter().position(|i| i.name == base);
        let info = match at {
            Some(at) => &mut list[at],
            None => {
                list.push(AnimationInfo {
                    file: path.to_string(),
                    name: base.to_string(),
                    ..AnimationInfo::default()
                });
                list.last_mut().expect("just pushed")
            }
        };
        info.frames = info.frames.max(a.frames);
        info.looping |= a.looping;
        if !info.kinds.contains(&a.kind) {
            info.kinds.push(a.kind);
        }
        for e in &a.elements {
            match a.kind {
                Kind::Skeletal => info.bones.push(e.name.clone()),
                Kind::Material => {
                    if let Some((m, _)) = pose::material_path(&e.name)
                        && !info.materials.iter().any(|x| x == m)
                    {
                        info.materials.push(m.to_string());
                    }
                }
                Kind::Visibility => info
                    .meshes
                    .extend(pose::mesh_node(&e.name).map(str::to_string)),
                _ => {}
            }
        }
    }
    list
}

/// One project's models.
pub struct ModelProject {
    root: PathBuf,
    folders: Vec<String>,
    /// The top file whose members were read last, as plain bytes: going through the models of
    /// one container (a listing does) would unpack it again for each. Valid while its size and
    /// time stay.
    last_top: std::sync::Mutex<Option<LastTop>>,
    /// What the lists found of each loose file ([`Facts`]) and the heads [`head_of`] gave, by
    /// project path, so that the model and support lists of one scan read and unpack each
    /// file's head once. Valid while a file's size, time and state stay. Only heads of at most
    /// [`HEAD_KEPT`] bytes are kept: a plain CGFX's 64 KiB head is read again, which costs no
    /// unpacking.
    heads: std::sync::Mutex<HashMap<String, KeptHead>>,
    /// The verdicts kept from earlier listings ([`citrustool_archive::verdicts`]): the
    /// [`Facts`] of each file, opened by the first file read.
    verdicts: std::sync::Mutex<Option<Verdicts>>,
    /// Where GF models find what they take from another archive.
    gf: std::sync::Mutex<gf::Entries>,
    /// What the files of the archive hold that was looked through last ([`Self::around`]).
    last_around: std::sync::Mutex<Option<KeptAround>>,
    /// [`AROUND`], less in tests.
    around_limit: u64,
    /// How often a top file was unpacked for its members.
    #[cfg(test)]
    unpacks: std::sync::atomic::AtomicUsize,
}

/// See [`ModelProject::heads`]: a file's size, time and full state ([`Stamp::current`]) when
/// read, its state for the kept verdicts, what was found of it and its head (when kept).
type KeptHead = (
    (u64, Option<std::time::SystemTime>, Option<Stamp>),
    Option<Stamp>,
    Facts,
    Option<Vec<u8>>,
);

/// What the model lists found of one loose file: whether it is a CGFX or a BCH ([`head_of`]
/// gave a head of that kind), whether that head may hold models ([`cgfx::may_hold_models`],
/// [`bch::may_hold_models`]), and whether it is a support file, once asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Facts {
    kind: Option<SceneKind>,
    models: bool,
    support: Option<bool>,
}

impl Facts {
    /// The kinds by their numbers in a kept verdict, from 1 on.
    const KINDS: [SceneKind; 4] = [
        SceneKind::Cgfx,
        SceneKind::Bch,
        SceneKind::Kcl,
        SceneKind::Gf,
    ];

    /// The three bytes a kept verdict holds of them.
    fn encode(self) -> Vec<u8> {
        let kind = Facts::KINDS.iter().position(|k| Some(*k) == self.kind);
        vec![
            kind.map_or(0, |k| k as u8 + 1),
            u8::from(self.models),
            self.support.map_or(2, u8::from),
        ]
    }

    /// What a kept verdict's bytes say ([`Self::encode`]); None for bytes that are none.
    fn decode(b: &[u8]) -> Option<Facts> {
        let [kind, models, support] = *b else {
            return None;
        };
        let kind = match kind {
            0 => None,
            n => Some(*Facts::KINDS.get(usize::from(n) - 1)?),
        };
        let flag = |v: u8| (v < 2).then_some(v == 1);
        let support = if support == 2 {
            None
        } else {
            Some(flag(support)?)
        };
        let models = flag(models)?;
        (kind.is_some() || !models && support.is_none()).then_some(Facts {
            kind,
            models,
            support,
        })
    }
}

/// The tool name of the model lists' kept verdicts.
const VERDICT_TOOL: &str = "model";

/// The version of the model lists' judging code ([`head_of`], [`cgfx::may_hold_models`], what
/// a support file is) the kept verdicts are made by: bumped with any change to it, so verdicts
/// of the version before are dropped. 2: an NDCF file's head is
/// read as far as its deflate tables take ([`wrap::read_head`]). 3: a container's members with
/// models kept under its path and [`MEMBERS_KEY`]. 4: BCH files and members with 0x22 models
/// ([`bch::may_hold_models`]), and [`Facts::bch`]. 5: the gate table reads 0x22 lights, fog and
/// shaders. 6: it reads 0x22 skeletal and material animations, and a BCH of them alone is a
/// support file. 7: the gate table reads 0x21, 0x07, 0x08, 0x20 and 0x04 as survey B's table 9
/// says, and a BCH of animations it lists alone is a support file. 8: a BCH of light tables
/// alone is no support file. 9: the gate table of survey C (older versions' animations, 0x21
/// lights, 0x04 materials). 10: collision files (KCL). 12: GF models, and [`Facts::kind`] as one
/// number.
const VERDICT_JUDGE: u32 = 12;

/// What the verdict of a container's members with models is kept under: its path and this
/// (no path holds a NUL byte).
const MEMBERS_KEY: &str = "\u{0}members";

/// The addresses `found` (each below the container `path`) as a verdict keeps them: a 0xFF tag,
/// then per address its part after `path::` with its length (u16 LE). None when one is not below
/// `path` or does not fit; [`Verdicts::put`] drops a value past its own bound.
fn encode_members(found: &[String], path: &str) -> Option<Vec<u8>> {
    let below = format!("{path}{}", citrustool_archive::address::JOIN);
    let mut b = vec![0xFF];
    for a in found {
        let rest = a.strip_prefix(&below)?.as_bytes();
        b.extend(u16::try_from(rest.len()).ok()?.to_le_bytes());
        b.extend(rest);
    }
    Some(b)
}

/// The addresses a verdict of [`encode_members`] holds for the container `path`; None for bytes
/// that are no such verdict.
fn decode_members(b: &[u8], path: &str) -> Option<Vec<String>> {
    let below = format!("{path}{}", citrustool_archive::address::JOIN);
    let (&tag, mut rest) = b.split_first()?;
    if tag != 0xFF {
        return None;
    }
    let mut out = Vec::new();
    while !rest.is_empty() {
        let n = usize::from(u16::from_le_bytes(rest.get(..2)?.try_into().ok()?));
        let part = std::str::from_utf8(rest.get(2..2 + n)?).ok()?;
        if part.is_empty() {
            return None;
        }
        out.push(format!("{below}{part}"));
        rest = &rest[2 + n..];
    }
    Some(out)
}

/// The largest head [`ModelProject::heads`] keeps: what [`head_of`] unpacks of a packed file.
const HEAD_KEPT: usize = 4096;

/// See [`ModelProject::last_top`].
struct LastTop {
    path: PathBuf,
    size: u64,
    modified: Option<std::time::SystemTime>,
    plain: std::sync::Arc<Vec<u8>>,
}

/// The banner, the one file of a project outside the RomFS with a model.
const BANNER: &str = "exefs/banner.bin";
const BANNER_HEAD: usize = 0x88;

/// The kinds of model files: CGFX, BCH, and the collision a game keeps beside them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneKind {
    Cgfx,
    Bch,
    /// Only read ([`crate::kcl`]).
    Kcl,
    /// A model of Pokémon Sun to Ultra Moon; only read ([`crate::gfmodel`]).
    Gf,
}

impl SceneKind {
    /// The kind plain bytes start as.
    pub fn of(bytes: &[u8]) -> Option<SceneKind> {
        if bytes.starts_with(b"CGFX") {
            Some(SceneKind::Cgfx)
        } else if h3d::is_bch(bytes) {
            Some(SceneKind::Bch)
        } else if kcl::places(bytes).is_some() {
            Some(SceneKind::Kcl)
        } else if gfmodel::is_model(bytes) {
            Some(SceneKind::Gf)
        } else {
            None
        }
    }

    /// Whether a file of this kind that starts as `head` may hold models that read.
    fn may_hold_models(self, head: &[u8]) -> bool {
        match self {
            SceneKind::Cgfx => cgfx::may_hold_models(head),
            SceneKind::Bch => bch::may_hold_models(head),
            SceneKind::Kcl => true,
            SceneKind::Gf => gfmodel::reads(head),
        }
    }

    /// Why a file of this kind is never written; none for one that is.
    pub fn only_read(self) -> Option<&'static str> {
        match self {
            SceneKind::Cgfx | SceneKind::Bch => None,
            SceneKind::Kcl => Some(kcl::ONLY_READ),
            SceneKind::Gf => Some(gfmodel::ONLY_READ),
        }
    }
}

/// Whether plain bytes start as a model file (CGFX or BCH).
fn scene_magic(b: &[u8]) -> bool {
    SceneKind::of(b).is_some()
}

/// Whether `b`, the first bytes of a file of `len` bytes, are a whole plain model file by its own
/// header: a CGFX that states `len` as its size, or a BCH all of whose sections lie in `b` (and
/// within the raw prefix of a BLZ footer, if it ends in one). Such a file is no BLZ.
fn plain_scene(b: &[u8], len: u64) -> bool {
    wrap::plain_sound(b, len)
        || (b.len() as u64 == len && texture_bch::plain_sound(b))
        || kcl::is_kcl(b, len)
}

/// A model file's kind and plain bytes: CGFX or BCH as it is, unpacked from LZ10 or LZ11
/// (Tomodachi Life's `_LZ.bin`), CX LH or BLZ under any name, or the first part of a banner.
pub fn scene_bytes(name: &str, bytes: Vec<u8>) -> Option<(SceneKind, Vec<u8>)> {
    // a BCH's tail past its extent is not held
    let kind = |mut b: Vec<u8>| {
        let k = SceneKind::of(&b)?;
        if k == SceneKind::Bch {
            texture_bch::trim(&mut b);
        }
        Some((k, b))
    };
    // BLZ leaves the start raw: a magic shows through it. A header that states the file's own
    // extent is a plain file; else BLZ is asked, and only a sound file inside counts
    if plain_scene(&bytes, bytes.len() as u64) {
        return kind(bytes);
    }
    if let Some((wrap::Wrap::Blz, inner)) = wrap::head(&bytes, bytes.len(), 16) {
        let n = wrap::unpacked_len(wrap::Wrap::Blz, &bytes);
        let sound =
            scene_magic(&inner) && n.is_some_and(|n| wrap::inner_sound(wrap::Wrap::Blz, &inner, n));
        return if sound {
            lz11::decompress(&bytes).ok().and_then(kind)
        } else {
            None
        };
    }
    if scene_magic(&bytes) {
        return kind(bytes);
    }
    // a banner: the part for all languages holds the model, the others its text
    if is_banner(name, &bytes) {
        let banner = cbmd::read(&bytes).ok()?;
        let out = lz11::decompress(&banner.parts.first()?.bytes).ok()?;
        return out.starts_with(b"CGFX").then_some((SceneKind::Cgfx, out));
    }
    // one whole stream: a chain of streams opens in hex only
    if wrap::detect(&bytes).is_some()
        && wrap::head(&bytes, bytes.len(), 4).is_some_and(|(_, inner)| scene_magic(&inner))
    {
        return lz11::decompress(&bytes).ok().and_then(kind);
    }
    None
}

/// The animations of a model file's plain bytes that play, CGFX or BCH.
pub fn animations_of(bytes: &[u8]) -> Result<Vec<Animation>, ModelError> {
    match SceneKind::of(bytes) {
        Some(SceneKind::Bch) => bch::animations(bytes),
        Some(SceneKind::Kcl | SceneKind::Gf) => Ok(Vec::new()),
        _ => anim::animations(bytes),
    }
}

/// The names of a model file's animations: those that play, and in a BCH those listed only
/// ([`bch::read_animations`]), each once with what keeps it from playing.
fn animation_names(bytes: &[u8]) -> Vec<String> {
    if SceneKind::of(bytes) != Some(SceneKind::Bch) {
        return animations_of(bytes)
            .unwrap_or_default()
            .into_iter()
            .map(|a| a.name)
            .collect();
    }
    let Ok(read) = bch::read_animations(bytes) else {
        return Vec::new();
    };
    let mut out: Vec<String> = read.animations.into_iter().map(|a| a.name).collect();
    for (name, what) in read.listed {
        // only what keeps a whole animation from playing
        let why = match what.as_str() {
            w if w.ends_with(": not read yet") => "not read yet",
            _ => continue,
        };
        out.push(format!("{name} ({why})"));
    }
    out
}

/// What plays of the plain bytes of the file or member at `at`: a model file's animations
/// ([`animations_of`]), the motions of Pokémon X to Alpha Sapphire, or what lies together in
/// one of their packs ([`gfmotion`]), or those of Pokémon Sun to Ultra Moon ([`gfanim`]).
fn animations_in(at: &str, bytes: &[u8]) -> Result<Vec<Animation>, ModelError> {
    if gfanim::is_motions(bytes, bytes.len() as u64) {
        return gfanim::animations(at, bytes);
    }
    if gfmotion::is_motions(bytes, bytes.len() as u64) {
        return gfmotion::animations(bytes);
    }
    gfmotion::in_pack(bytes).map_or_else(|| animations_of(bytes), Ok)
}

/// The files in the plain bytes of an entry of a Game Freak archive: a pack's members, else the
/// entry itself.
fn parts(bytes: &[u8]) -> Vec<&[u8]> {
    match citrustool_archive::pack::pack(bytes) {
        Some(p) => p.members.into_iter().map(|r| &bytes[r]).collect(),
        None => vec![bytes],
    }
}

/// Whether the plain bytes of the entry `at` of an archive are a file with models, or a pack
/// with one at any depth.
fn holds_models(at: &str, bytes: &[u8]) -> bool {
    let models = |head: &[u8]| SceneKind::of(head).is_some_and(|k| k.may_hold_models(head));
    if models(bytes) {
        return true;
    }
    let mut found = false;
    members::walk_in(at, bytes, &mut |m| {
        found |= models(m.head);
        if found {
            members::Step::Skip
        } else {
            members::Step::Enter
        }
    });
    found
}

/// What the model of the collision file at `path` is called: as the file, which says of what
/// course or stage it is; the file has no name in it.
fn ground(path: &str) -> String {
    let file = path.rsplit(['/', ':']).next().unwrap_or_default();
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    match stem {
        "" => kcl::NAME.to_string(),
        // an entry of an archive without names
        n if n.bytes().all(|c| c.is_ascii_digit()) => format!("{} {n}", kcl::NAME),
        _ => stem.to_string(),
    }
}

/// How many entries after a model's own are looked through for what belongs to it: a Pokémon's
/// textures and motions fill eight.
const NEAR: usize = 16;

/// How many plain bytes of the files around a model in its archive are looked through
/// ([`ModelProject::around`]). The largest archives, the fields of Mario & Luigi, hold 800 MiB.
const AROUND: u64 = 1 << 30;

/// The models of a model file's plain bytes, CGFX or BCH.
pub fn models_of(bytes: &[u8]) -> Result<Vec<Model>, ModelError> {
    match SceneKind::of(bytes) {
        Some(SceneKind::Bch) => bch::models(bytes),
        Some(SceneKind::Kcl) => Ok(vec![kcl::read(bytes)?.model(None)]),
        Some(SceneKind::Gf) => Ok(vec![gfmodel::model(bytes, &BTreeMap::new())?]),
        _ => cgfx::models(bytes),
    }
}

/// The names of [`models_of`].
pub fn model_names_of(bytes: &[u8]) -> Result<Vec<String>, ModelError> {
    match SceneKind::of(bytes) {
        Some(SceneKind::Bch) => bch::model_names(bytes),
        Some(SceneKind::Kcl) => Ok(vec![kcl::NAME.to_string()]),
        Some(SceneKind::Gf) => Ok(vec![gfmodel::name(bytes)?]),
        _ => cgfx::model_names(bytes),
    }
}

/// The light tables of a model file's plain bytes, CGFX or BCH.
pub fn luts_of(bytes: &[u8]) -> Result<Vec<(String, cgfx::Lut)>, ModelError> {
    match SceneKind::of(bytes) {
        Some(SceneKind::Bch) => bch::luts(bytes),
        Some(SceneKind::Kcl) => Ok(Vec::new()),
        Some(SceneKind::Gf) => gfmodel::luts(bytes),
        _ => cgfx::luts(bytes),
    }
}

/// The lights of a model file's plain bytes, CGFX or BCH.
pub fn lights_of(bytes: &[u8]) -> Result<Vec<(String, Light)>, ModelError> {
    match SceneKind::of(bytes) {
        Some(SceneKind::Bch) => bch::lights(bytes),
        Some(SceneKind::Kcl | SceneKind::Gf) => Ok(Vec::new()),
        _ => light::lights(bytes),
    }
}

/// The fogs of a model file's plain bytes, CGFX or BCH.
pub fn fogs_of(bytes: &[u8]) -> Result<Vec<(String, Fog)>, ModelError> {
    match SceneKind::of(bytes) {
        Some(SceneKind::Bch) => bch::fogs(bytes),
        Some(SceneKind::Kcl | SceneKind::Gf) => Ok(Vec::new()),
        _ => fog::fogs(bytes),
    }
}

/// The cameras of a model file's plain bytes, CGFX or BCH (a BCH's are not read yet).
pub fn cameras_of(bytes: &[u8]) -> Result<Vec<(String, Camera, f32)>, ModelError> {
    match SceneKind::of(bytes) {
        Some(SceneKind::Bch) => bch::cameras(bytes),
        Some(SceneKind::Kcl | SceneKind::Gf) => Ok(Vec::new()),
        _ => light::cameras(bytes),
    }
}

/// How many shader programs a model file's plain bytes hold: a CGFX's are found in its bytes, a
/// BCH's by its shader items, never by a search of its bytes.
pub fn shaders_of(bytes: &[u8]) -> usize {
    match SceneKind::of(bytes) {
        Some(SceneKind::Bch) => bch::shaders(bytes).map_or(0, |s| s.len()),
        Some(SceneKind::Kcl | SceneKind::Gf) => 0,
        _ => crate::shader::programs(bytes).len(),
    }
}

/// The textures of a model file's plain bytes, CGFX or BCH, or the one of a GF texture.
fn textures_of(bytes: &[u8]) -> Option<Vec<texture_cgfx::CgfxTexture>> {
    match SceneKind::of(bytes) {
        Some(SceneKind::Bch) => texture_bch::textures(bytes).ok(),
        Some(SceneKind::Kcl | SceneKind::Gf) => None,
        None if gftex::is_texture(bytes) == Some(true) => gftex::textures(bytes).ok(),
        _ => texture_cgfx::textures(bytes).ok(),
    }
}

fn is_banner(name: &str, head: &[u8]) -> bool {
    name.eq_ignore_ascii_case("banner.bin") && head.starts_with(b"CBMD")
}

/// Whether a file's name and first bytes say it may hold a model file (CGFX or BCH): whatever
/// its extension (`.bcres`, `.bcmdl`, `.bch` and others), plain or packed.
pub fn may_hold_scene(name: &str, head: &[u8]) -> bool {
    is_banner(name, head) || scene_magic(head) || wrap::by_type(head).is_some()
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("{prefix}/{name}");
        match entry.file_type() {
            Ok(t) if t.is_dir() => walk(&entry.path(), &rel, out),
            Ok(t) if t.is_file() => out.push(rel),
            _ => {}
        }
    }
}

pub(crate) fn read_bounded(path: &Path) -> Result<Vec<u8>, ModelError> {
    use std::io::Read;
    let io = |source| ModelError::Io {
        path: path.to_path_buf(),
        source,
    };
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut bytes))
        .map_err(io)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(ModelError::format(
            "model file",
            format!("{} is larger than 64 MiB", path.display()),
        ));
    }
    Ok(bytes)
}

/// The bytes of a model file: a plain BCH by its extent (its tail neither read nor held, the
/// 64 MiB bound on the BCH rather than the file), any other file whole, at most 64 MiB.
pub(crate) fn read_scene_file(path: &Path) -> Result<Vec<u8>, ModelError> {
    let io = |source| ModelError::Io {
        path: path.to_path_buf(),
        source,
    };
    match texture_bch::read_plain(path, MAX_FILE).map_err(io)? {
        texture_bch::Plain::Bch(bytes, _) => Ok(bytes),
        texture_bch::Plain::TooLarge(_) => Err(ModelError::format(
            "model file",
            format!("the BCH of {} is larger than 64 MiB", path.display()),
        )),
        texture_bch::Plain::Other => read_bounded(path),
    }
}

/// What the shader write paths say of a BCH.
pub(crate) fn read_only() -> ModelError {
    ModelError::Export("a BCH's shaders are read-only for now".into())
}

/// Why a BCH cannot become another file, nor another file a BCH.
fn stays_bch() -> ModelError {
    ModelError::Export("a BCH is written back as a BCH only".into())
}

/// The whole plain file a BCH of `raw` (a file or member as stored: plain, or packed whole)
/// becomes when its extent `old`, as read, changes to `new`: what followed the extent stays
/// after it, and a packed file is packed again with its own codec.
fn bch_whole(path: &str, raw: &[u8], old: &[u8], new: &[u8]) -> Result<Vec<u8>, ModelError> {
    let changed = || ModelError::Export(format!("{path} changed since it was read: not written"));
    if raw.starts_with(old) {
        let mut out = new.to_vec();
        out.extend_from_slice(&raw[old.len()..]);
        return Ok(out);
    }
    // not plain, and not packed with LZ11 either: the file is no longer what was read
    let full = lz11::decompress(raw).map_err(|_| changed())?;
    if !full.starts_with(old) {
        return Err(changed());
    }
    let mut out = new.to_vec();
    out.extend_from_slice(&full[old.len()..]);
    Ok(lz11::repack(raw, out)?)
}

/// How many folders and archives two paths share, counted from the root.
fn shared_folders(a: &str, b: &str) -> usize {
    let folders = |p| str::split(p, ['/', ':']);
    folders(a)
        .zip(folders(b))
        .take_while(|(x, y)| x == y)
        .count()
}

/// The decoded mip levels of a file's textures, by name.
fn decode_textures(bytes: &[u8], names: &[String], out: &mut Textures) {
    let Some(textures) = textures_of(bytes) else {
        return;
    };
    // what a BCH's textures may decode to: items naming one image over and over decode no more
    // than the file could hold (h3d already fails the items past it). A CGFX decodes as it is
    let mut left = if SceneKind::of(bytes) == Some(SceneKind::Bch) {
        (bytes.len() as u64).saturating_mul(h3d::texture::DECODED_PER_BYTE)
    } else {
        u64::MAX
    };
    for t in textures {
        if !names.contains(&t.name) || out.map.contains_key(&t.name) {
            continue;
        }
        let size: u64 = (0..t.levels)
            .map(|level| {
                let (w, h) = pica::level_size(t.width, t.height, level);
                (w * h * 4) as u64
            })
            .sum();
        let Some(rest) = left.checked_sub(size) else {
            break;
        };
        left = rest;
        let mut at = t.offset;
        let mut levels = Vec::new();
        for level in 0..t.levels {
            let (w, h) = pica::level_size(t.width, t.height, level);
            let size = w * h * t.format.bits() / 8;
            let Some(data) = bytes.get(at..at + size) else {
                break;
            };
            let Ok(image) = pica::decode(t.format, data, w, h) else {
                break;
            };
            levels.push(image);
            at += size;
        }
        if !levels.is_empty() {
            out.map.insert(t.name, Texture { levels });
        }
    }
}

/// The light tables of a file that are wanted.
fn decode_tables(bytes: &[u8], keys: &[String], out: &mut Textures) {
    for (key, table) in luts_of(bytes).unwrap_or_default() {
        if keys.contains(&key) {
            out.luts.entry(key).or_insert(table);
        }
    }
}

/// The names of the textures in a model file.
fn texture_names(bytes: &[u8]) -> Vec<String> {
    textures_of(bytes)
        .map(|t| t.into_iter().map(|t| t.name).collect())
        .unwrap_or_default()
}

/// The members of the container at `up` that start as a `.div` ([`div`]).
fn divs(root: &Path, up: &str) -> Result<Vec<String>, ModelError> {
    let mut around = members::open_container(root, up)?;
    let mut out = Vec::new();
    for m in around.members.clone() {
        if m.is_addressable() && around.stored_part(&m, 0, 4)? == div::MAGIC {
            out.push(format!("{up}::{}", m.segment));
        }
    }
    Ok(out)
}

/// What has to go back as unpacked together with the member at `path`, by whichever tool: for a
/// course model its `.div` ([`div`]), when that is not as unpacked. The original archive tells
/// which one it is.
pub fn goes_back_with(root: &Path, path: &str) -> Vec<String> {
    let found = || {
        let (up, _) = path.rsplit_once("::")?;
        let file = path.split("::").next()?;
        let original = members::first_original(root, file).ok()??;
        // the kept file lies in its folder as the file does in the project
        let base = original.ancestors().nth(file.split('/').count())?;
        let divs = divs(base, up).ok().filter(|d| !d.is_empty())?;
        let model = members::read(base, path).ok()?;
        let model = div::of_model(&model).ok()?;
        divs.into_iter().find_map(|at| {
            let then = members::read(base, &at).ok()?;
            if div::read(&then).as_ref() != Some(&model) {
                return None;
            }
            let now = members::read(root, &at).ok()?;
            Some((now != then).then_some(at))
        })?
    };
    found().into_iter().collect()
}

impl ModelProject {
    pub fn open(root: &Path) -> Result<ModelProject, ModelError> {
        let not_project = || {
            ModelError::Project(format!(
                "{} is not an unpacked project (no readable citrus.toml)",
                root.display()
            ))
        };
        let text = citrus_core::output::read_manifest(root).ok_or_else(not_project)?;
        let manifest: Manifest = toml::from_str(&text).map_err(|_| not_project())?;
        Ok(ModelProject {
            root: root.to_path_buf(),
            folders: manifest.content.into_iter().map(|c| c.folder).collect(),
            last_top: std::sync::Mutex::default(),
            heads: std::sync::Mutex::default(),
            verdicts: std::sync::Mutex::default(),
            gf: std::sync::Mutex::default(),
            last_around: std::sync::Mutex::default(),
            around_limit: AROUND,
            #[cfg(test)]
            unpacks: Default::default(),
        })
    }

    /// [`head_of`] of the loose file at the project path `rel` (at `full`): the one this
    /// project's lists read before while the file stays as it is ([`Self::heads`]), else read.
    fn head(&self, rel: &str, full: &Path) -> Option<Vec<u8>> {
        let facts = self.facts(rel, full);
        if !matches!(facts.kind, Some(SceneKind::Cgfx | SceneKind::Bch)) {
            return None;
        }
        let lock = || self.heads.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(head) = lock().get(rel).and_then(|(.., head)| head.clone()) {
            return Some(head);
        }
        let head = head_of(full, rel.rsplit('/').next().unwrap_or(rel));
        if let Some(entry) = lock().get_mut(rel)
            && head.as_ref().is_some_and(|h| h.len() <= HEAD_KEPT)
        {
            entry.3 = head.clone();
        }
        head
    }

    /// What is known of the loose file at `rel`: from this project's memo while the file stays
    /// as it is, else from a kept verdict, else from its head, read now.
    fn facts(&self, rel: &str, full: &Path) -> Facts {
        let key = std::fs::metadata(full)
            .ok()
            .map(|m| (m.len(), m.modified().ok(), Stamp::current(full)));
        let lock = || self.heads.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = key
            && let Some((_, _, facts, _)) = lock().get(rel).filter(|(at, ..)| *at == key)
        {
            return *facts;
        }
        let stamp = key.and_then(|_| Stamp::of(full));
        let kept = stamp
            .and_then(|stamp| self.with_verdicts(|v| v.get(rel, &stamp).and_then(Facts::decode)));
        let (facts, head) = match kept {
            Some(facts) => (facts, None),
            None => {
                let head = head_of(full, rel.rsplit('/').next().unwrap_or(rel));
                let kind = head.as_deref().and_then(SceneKind::of);
                let facts = Facts {
                    kind,
                    models: (head.as_ref().zip(kind)).is_some_and(|(h, k)| k.may_hold_models(h)),
                    support: None,
                };
                self.keep(rel, full, stamp, facts);
                (facts, head.filter(|h| h.len() <= HEAD_KEPT))
            }
        };
        if let Some(key) = key {
            lock().insert(rel.to_string(), (key, stamp, facts, head));
        }
        facts
    }

    /// Notes whether the loose file at `rel` (read by [`Self::facts`]) is a support file.
    fn learn_support(&self, rel: &str, full: &Path, support: bool) {
        let mut memo = self.heads.lock().unwrap_or_else(|e| e.into_inner());
        let Some((_, stamp, facts, _)) = memo.get_mut(rel) else {
            return;
        };
        facts.support = Some(support);
        let (stamp, facts) = (*stamp, *facts);
        drop(memo);
        self.keep(rel, full, stamp, facts);
    }

    /// Keeps a verdict of the file at `rel`, read in the state `stamp`, while it is still in
    /// that state.
    fn keep(&self, rel: &str, full: &Path, stamp: Option<Stamp>, facts: Facts) {
        if let Some(stamp) = stamp.filter(|s| Stamp::of(full).as_ref() == Some(s)) {
            self.with_verdicts(|v| v.put(rel, stamp, facts.encode()));
        }
    }

    fn with_verdicts<T>(&self, f: impl FnOnce(&mut Verdicts) -> T) -> T {
        let mut verdicts = self.verdicts.lock().unwrap_or_else(|e| e.into_inner());
        f(verdicts.get_or_insert_with(|| Verdicts::open(&self.root, VERDICT_TOOL, VERDICT_JUDGE)))
    }

    /// Writes the verdicts after a whole list, without those of files no list asked about.
    fn save_verdicts(&self) {
        if let Some(v) = self
            .verdicts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            v.save_listing();
        }
    }

    #[cfg(test)]
    fn unpacks(&self) -> usize {
        self.unpacks.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The plain bytes of the top file `file` (at most 64 MiB), kept for the next member read of
    /// it; `None` for a larger one, which is read in place.
    fn top_plain(&self, file: &str) -> Result<Option<std::sync::Arc<Vec<u8>>>, ModelError> {
        let full = self.inside(&self.root.join(file), file)?;
        let io = |source| ModelError::Io {
            path: full.clone(),
            source,
        };
        let stat = std::fs::metadata(&full).map_err(io)?;
        if stat.len() > MAX_FILE {
            return Ok(None);
        }
        let (size, modified) = (stat.len(), stat.modified().ok());
        let mut last = self.last_top.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(top) = last
            .as_ref()
            .filter(|t| t.path == full && t.size == size && t.modified == modified)
        {
            return Ok(Some(top.plain.clone()));
        }
        let plain = std::sync::Arc::new(members::top_plain(file, read_bounded(&full)?)?);
        #[cfg(test)]
        self.unpacks
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *last = Some(LastTop {
            path: full.clone(),
            size,
            modified,
            plain: plain.clone(),
        });
        Ok(Some(plain))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn paths(&self) -> Vec<String> {
        let mut out = Vec::new();
        for folder in &self.folders {
            walk(
                &self.root.join(folder).join("romfs"),
                &format!("{folder}/romfs"),
                &mut out,
            );
            if self.root.join(folder).join(BANNER).is_file() {
                out.push(format!("{folder}/{BANNER}"));
            }
        }
        out
    }

    /// The plain bytes of the model file (CGFX or BCH) at `path`.
    pub fn read(&self, path: &str) -> Result<Vec<u8>, ModelError> {
        let refuse = || ModelError::NotModel(path.to_string());
        if path.contains('\\')
            || path.starts_with('/')
            || path
                .split('/')
                .any(|c| c.is_empty() || c == "." || c == "..")
            || !(path.split('/').nth(1).is_some_and(|c| c == "romfs")
                || path.split_once('/').is_some_and(|(_, rest)| rest == BANNER))
        {
            return Err(refuse());
        }
        if let Some(bytes) = self.member_bytes(path)? {
            return scene_bytes("", bytes).map(|(_, b)| b).ok_or_else(refuse);
        }
        self.inside(&self.root.join(path), path)?;
        let name = path.rsplit('/').next().unwrap_or(path);
        let bytes = read_scene_file(&self.root.join(path))?;
        scene_bytes(name, bytes)
            .map(|(_, b)| b)
            .ok_or_else(|| ModelError::NotModel(path.to_string()))
    }

    /// The CGFX files that hold no model, only what models use: animations, light tables, lights,
    /// cameras, shaders. A file's first (plain) bytes tell where its models' dictionary lies in
    /// them ([`cgfx::names_models`]); only a file whose head cannot tell is read whole.
    pub fn support_files(&self) -> Vec<String> {
        let out = self
            .paths()
            .into_iter()
            .filter(|p| {
                let name = p.rsplit('/').next().unwrap_or(p);
                let full = self.root.join(p);
                let facts = self.facts(p, &full);
                if !matches!(facts.kind, Some(SceneKind::Cgfx | SceneKind::Bch)) {
                    return false;
                }
                if let Some(support) = facts.support {
                    return support;
                }
                let Some(head) = self.head(p, &full) else {
                    return false;
                };
                if facts.kind == Some(SceneKind::Bch) {
                    // a BCH without models that holds animations it reads; light tables
                    // alone make none, as the file view opens such a file in hex
                    let compat = head.get(4).copied().unwrap_or(0);
                    let holds = |slot: h3d::Slot| {
                        h3d::support(compat, slot) == h3d::Support::Read
                            && h3d::head_count(&head, slot).is_some_and(|n| n > 0)
                    };
                    // which slot a header of 14 leaves out is not known: 10 is not read there
                    let last = if h3d::head_slots(&head) == Some(15) {
                        10
                    } else {
                        9
                    };
                    let support = !facts.models && (8..=last).map(h3d::Slot::Raw).any(holds);
                    self.learn_support(p, &full, support);
                    return support;
                }
                let support = self
                    .support_by_prefix(&full, name, head)
                    .unwrap_or_else(|| {
                        self.read(p)
                            .is_ok_and(|b| model_names_of(&b).is_ok_and(|n| n.is_empty()))
                    });
                self.learn_support(p, &full, support);
                support
            })
            .collect();
        self.save_verdicts();
        out
    }

    /// Whether the CGFX file at `full` (whose first plain bytes are `head`) is a support file,
    /// told from as few of its plain bytes as its dictionary and model records need
    /// ([`cgfx::support_within`]): a packed one unpacked only that far. `None` when only the
    /// whole file tells (a banner, a stream that ends early).
    fn support_by_prefix(&self, full: &Path, name: &str, head: Vec<u8>) -> Option<bool> {
        let stored_len = std::fs::metadata(full).ok()?.len();
        let plain_cgfx = head.starts_with(b"CGFX") && wrap::plain_sound(&head, stored_len);
        let len = if plain_cgfx {
            usize::try_from(stored_len).ok()?
        } else {
            // a packed file's plain length, from the header its first stored bytes hold
            let mut f = std::fs::File::open(full).ok()?;
            let size = usize::try_from(stored_len).ok()?;
            let first = wrap::read_head(&mut f, 0x40, size, Some(name)).ok()?;
            let w = wrap::codec_of(&first).filter(|_| !is_banner(name, &first))?;
            usize::try_from(wrap::unpacked_len(w, &first)?).ok()?
        };
        let next = |have: &[u8]| match cgfx::support_within(have, len) {
            Ok(support) => Err(Some(support)),
            Err(n) if n > have.len() && n <= len => Ok(n),
            Err(_) => Err(None),
        };
        let mut need = match next(&head) {
            Ok(n) => n,
            Err(told) => return told,
        };
        let bytes = read_bounded(full).ok()?;
        // one decoder across the rounds: a CX LH stream's trees are parsed once
        let mut rounds = wrap::rounds(&bytes, bytes.len());
        for round in 0..4 {
            let have = if plain_cgfx {
                bytes[..need.min(bytes.len())].to_vec()
            } else {
                rounds.head(need)?.1
            };
            if have.len() < need || round == 3 {
                return None;
            }
            need = match next(&have) {
                Ok(n) => n,
                Err(told) => return told,
            };
        }
        None
    }

    /// What a CGFX file holds for models besides models, by name.
    pub fn support(&self, path: &str) -> Result<Support, ModelError> {
        if let Some(b) = self.member_bytes(path)?
            && (gfmotion::is_motions(&b, b.len() as u64) || gfanim::is_motions(&b, b.len() as u64))
        {
            // a motion's bones, materials and meshes are one
            let motions = together(path, animations_in(path, &b)?);
            return Ok(Support {
                animations: motions.into_iter().map(|a| a.name).collect(),
                ..Support::default()
            });
        }
        let bytes = self.read(path)?;
        Ok(Support {
            animations: animation_names(&bytes),
            light_tables: luts_of(&bytes)
                .unwrap_or_default()
                .into_iter()
                .map(|(n, _)| n)
                .collect(),
            lights: lights_of(&bytes)
                .unwrap_or_default()
                .into_iter()
                .map(|(n, _)| n)
                .collect(),
            cameras: cameras_of(&bytes)
                .unwrap_or_default()
                .into_iter()
                .map(|(n, ..)| n)
                .collect(),
            fogs: fogs_of(&bytes)
                .unwrap_or_default()
                .into_iter()
                .map(|(n, _)| n)
                .collect(),
            shaders: shaders_of(&bytes),
        })
    }

    /// The loose shader files, by path: whatever their names, by their first bytes.
    pub fn shader_files(&self) -> Vec<String> {
        use std::io::Read;
        self.paths()
            .into_iter()
            .filter(|p| {
                let mut head = [0u8; 4];
                std::fs::File::open(self.root.join(p))
                    .and_then(|mut f| f.read_exact(&mut head))
                    .is_ok()
                    && head == *b"DVLB"
            })
            .collect()
    }

    /// The CGFX files, models in them or not, that hold shaders. This reads each of them.
    pub fn cgfx_with_shaders(&self) -> Vec<String> {
        self.paths()
            .into_iter()
            .filter(|p| {
                let name = p.rsplit('/').next().unwrap_or(p);
                // a BCH's shaders are its shader items' ([`crate::bch::shaders`]), read only
                path_may_hold(&self.root.join(p), name)
                    && self.read(p).is_ok_and(|b| {
                        SceneKind::of(&b) == Some(SceneKind::Cgfx)
                            && !crate::shader::programs(&b).is_empty()
                    })
            })
            .collect()
    }

    /// The bytes a shader's offsets count in: a loose one as it is, a CGFX unpacked. A BCH is
    /// refused as read-only: its shaders are listed by [`crate::bch::shaders`].
    pub fn shader_bytes(&self, path: &str) -> Result<Vec<u8>, ModelError> {
        let refuse = || ModelError::NotModel(path.to_string());
        if path.contains('\\')
            || path.starts_with('/')
            || path
                .split('/')
                .any(|c| c.is_empty() || c == "." || c == "..")
        {
            return Err(refuse());
        }
        let in_romfs = path.split('/').nth(1) == Some("romfs");
        if members::is_member(&self.root, path) {
            // read once, and only from an archive of the RomFS
            if !in_romfs {
                return Err(refuse());
            }
            let bytes = self.member_bytes(path)?.ok_or_else(refuse)?;
            if bytes.starts_with(b"DVLB") {
                return Ok(bytes);
            }
            return match scene_bytes("", bytes).ok_or_else(refuse)? {
                (SceneKind::Bch, _) => Err(read_only()),
                (SceneKind::Kcl | SceneKind::Gf, _) => Err(refuse()),
                (_, b) => Ok(b),
            };
        }
        if in_romfs {
            self.inside(&self.root.join(path), path)?;
            let bytes = read_scene_file(&self.root.join(path))?;
            if bytes.starts_with(b"DVLB") {
                return Ok(bytes);
            }
        }
        let bytes = self.read(path)?;
        match SceneKind::of(&bytes) {
            Some(SceneKind::Bch) => Err(read_only()),
            Some(SceneKind::Kcl | SceneKind::Gf) => Err(refuse()),
            _ => Ok(bytes),
        }
    }

    /// Writes what `shader_bytes` gave, changed. False when nothing changes.
    pub fn save_shader(&self, path: &str, bytes: &[u8]) -> Result<bool, ModelError> {
        if self.shader_bytes(path)? == bytes {
            return Ok(false);
        }
        if members::is_member(&self.root, path) {
            self.save_member(path, bytes)?;
            return Ok(true);
        }
        if !bytes.starts_with(b"DVLB") {
            self.save(path, bytes)?;
            return Ok(true);
        }
        let target = self.inside(&self.root.join(path), path)?;
        let backup = self.inside(&self.root.join(ORIGINALS).join(path), path)?;
        if members::first_original(&self.root, path)?.is_none() {
            self.write_file(&backup, &read_bounded(&target)?, false)?;
        }
        self.write_file(&target, bytes, true)?;
        Ok(true)
    }

    /// The project's files with models, by path, and those inside DARC, SARC and NARC files at
    /// any depth, by address. Only the first bytes of a loose file are read (at most 1 MiB of a
    /// packed one, to tell one whole stream from a chain), so this stays quick with thousands of
    /// files; of a container its tables and its members' heads.
    pub fn files(&self) -> Vec<String> {
        self.listed(true)
    }

    /// The project's own files with models, without those inside containers: what a front end
    /// lists when its file tree tells it the members (by their kinds) already.
    pub fn loose_files(&self) -> Vec<String> {
        self.listed(false)
    }

    fn listed(&self, inside: bool) -> Vec<String> {
        let mut out = Vec::new();
        for path in self.paths() {
            let full = self.root.join(&path);
            if self.facts(&path, &full).models {
                out.push(path.clone());
            }
            if !inside {
                continue;
            }
            // the members with models of a container walked before, in this state of the file
            let key = format!("{path}{MEMBERS_KEY}");
            let stamp = Stamp::of(&full);
            if let Some(kept) = stamp
                .as_ref()
                .and_then(|s| self.with_verdicts(|v| v.get(&key, s).map(<[u8]>::to_vec)))
                .and_then(|b| decode_members(&b, &path))
            {
                out.extend(kept);
                continue;
            }
            if !members::may_walk(&full) {
                continue;
            }
            let mut found = Vec::new();
            let walked = members::walk(&self.root, &path, &mut |m| {
                let Some(kind) = SceneKind::of(m.head) else {
                    return members::Step::Enter;
                };
                // shown from the walk cache, cut short: judged as without the cache, unless its
                // first bytes settle it
                let known = match kind {
                    SceneKind::Cgfx => cgfx::models_known(m.head).is_some(),
                    SceneKind::Bch => bch::models_known(m.head).is_some(),
                    SceneKind::Kcl | SceneKind::Gf => true,
                };
                if m.short && !m.whole && !known {
                    return members::Step::More;
                }
                // the head settles it: a dictionary past it counts as models
                if kind.may_hold_models(m.head) {
                    found.push(m.address.to_string());
                }
                members::Step::Skip
            });
            // kept for the state the walk began in, none passing too; not after a failed walk
            if walked.is_ok()
                && let Some(stamp) = stamp.filter(|s| Stamp::of(&full).as_ref() == Some(s))
                && let Some(value) = encode_members(&found, &path)
            {
                self.with_verdicts(|v| v.put(&key, stamp, value));
            }
            out.extend(found);
        }
        self.save_verdicts();
        out
    }

    /// The names of the models in the file at `path`.
    pub fn model_names(&self, path: &str) -> Result<Vec<String>, ModelError> {
        let bytes = self.read(path)?;
        match gf::name(path) {
            Some(name) if SceneKind::of(&bytes) == Some(SceneKind::Gf) => {
                gfmodel::name(&bytes)?;
                Ok(vec![name])
            }
            _ if SceneKind::of(&bytes) == Some(SceneKind::Kcl) => {
                kcl::read(&bytes)?;
                Ok(vec![ground(path)])
            }
            _ => model_names_of(&bytes),
        }
    }

    /// The models of the file at `path`.
    pub fn models(&self, path: &str) -> Result<Vec<Model>, ModelError> {
        self.models_in(path, &self.read(path)?)
    }

    /// [`models_of`] the file at `path`, whose plain bytes are `bytes`: a collision file's
    /// surfaces are named by the table beside it, a GF model is drawn with the shaders beside it.
    pub fn models_in(&self, path: &str, bytes: &[u8]) -> Result<Vec<Model>, ModelError> {
        match SceneKind::of(bytes) {
            Some(SceneKind::Kcl) => {}
            Some(SceneKind::Gf) => return Ok(vec![self.gf_model(path, bytes)?]),
            _ => return models_of(bytes),
        }
        let rows = path
            .strip_suffix(".kcl")
            .and_then(|stem| self.beside(&format!("{stem}.pa")))
            .and_then(|b| kcl::Rows::read(&b));
        let mut model = kcl::read(bytes)?.model(rows.as_ref());
        model.name = ground(path);
        Ok(vec![model])
    }

    /// The bytes of a small file or member that need not be there.
    fn beside(&self, path: &str) -> Option<Vec<u8>> {
        if members::is_member(&self.root, path) {
            return self.member_bytes(path).ok()?;
        }
        let full = self.inside(&self.root.join(path), path).ok()?;
        full.is_file().then(|| read_bounded(&full).ok())?
    }

    /// What of the BCH at `path` does not read, item by item with why ([`bch::unread`]); none
    /// for a CGFX, which reads whole or not at all.
    pub fn unread(&self, path: &str) -> Result<Vec<(String, String)>, ModelError> {
        let bytes = self.read(path)?;
        match SceneKind::of(&bytes) {
            Some(SceneKind::Bch) => bch::unread(&bytes),
            _ => Ok(Vec::new()),
        }
    }

    /// The GARC of the member at `path` and where its original is kept, both checked to stay
    /// in the project.
    fn member_paths(&self, path: &str) -> Result<(), ModelError> {
        let file = path.split_once("::").map_or(path, |(f, _)| f);
        self.inside(&self.root.join(file), path)?;
        self.inside(&self.root.join(members::ORIGINALS).join(file), path)?;
        Ok(())
    }

    /// The plain bytes of the GARC member at `path`; `None` when `path` names no member.
    fn member_bytes(&self, path: &str) -> Result<Option<Vec<u8>>, ModelError> {
        if !members::is_member(&self.root, path) {
            return Ok(None);
        }
        self.member_paths(path)?;
        let file = path.split_once("::").map_or(path, |(f, _)| f);
        Ok(Some(match self.top_plain(file)? {
            Some(top) => members::read_in(path, &top)?,
            None => members::read(&self.root, path)?,
        }))
    }

    /// The `.div` beside the model at `path` ([`div`]) and what it has to be once the model `was`
    /// is `now`; none when nothing moved. Which one it is the original archive tells: the one
    /// made from the model there.
    fn culling(
        &self,
        path: &str,
        was: &[u8],
        now: &[u8],
    ) -> Result<Option<(String, Vec<u8>)>, ModelError> {
        let Some((up, _)) = path.rsplit_once("::") else {
            return Ok(None);
        };
        let beside = divs(&self.root, up)?;
        if beside.is_empty() {
            return Ok(None);
        }
        let (Ok(before), after) = (div::of_model(was), div::of_model(now)) else {
            return Ok(None);
        };
        if after.as_ref().is_ok_and(|a| *a == before) {
            return Ok(None);
        }
        let after = after?;
        // an archive changed for the first time is its own original
        let kept = |at: &str| match self.original_member(at) {
            Ok(Some(b)) => Some(b),
            Ok(None) => members::read(&self.root, at).ok(),
            Err(_) => None,
        };
        let Some(model) = kept(path).and_then(|b| div::of_model(&b).ok()) else {
            return Ok(None);
        };
        Ok(beside
            .into_iter()
            .find(|at| kept(at).and_then(|b| div::read(&b)).as_ref() == Some(&model))
            .map(|at| (at, div::write(&after))))
    }

    /// The member at `at` as its archive's kept original has it; none when none is kept.
    fn original_member(&self, at: &str) -> Result<Option<Vec<u8>>, ModelError> {
        let file = at.split_once("::").map_or(at, |(f, _)| f);
        let Some(original) = members::first_original(&self.root, file)? else {
            return Ok(None);
        };
        // the kept file lies in its folder as the file does in the project
        let base = original.ancestors().nth(file.split('/').count());
        Ok(base.map(|base| members::read(base, at)).transpose()?)
    }

    /// Writes `bytes` as the GARC member at `path`; the archive's first change keeps it. A BCH
    /// member takes BCH bytes only, and keeps what follows its extent. The address of the `.div`
    /// that changed with it, if one did ([`ModelProject::culling`]).
    fn save_member(&self, path: &str, bytes: &[u8]) -> Result<Option<String>, ModelError> {
        self.member_paths(path)?;
        let raw = self.member_bytes(path)?;
        let now = raw.clone().and_then(|b| scene_bytes("", b));
        let was_bch = now.as_ref().is_some_and(|(k, _)| *k == SceneKind::Bch);
        if was_bch != (SceneKind::of(bytes) == Some(SceneKind::Bch)) {
            return Err(stays_bch());
        }
        // a BCH was read by its extent: what follows it goes back after the change
        if let (Some(raw), Some((SceneKind::Bch, old))) = (&raw, &now) {
            if h3d::Bch::parse(bytes).is_err() {
                return Err(ModelError::Export(format!(
                    "{path}: the changed BCH would not read back"
                )));
            }
            let out = bch_whole(path, raw, old, bytes)?;
            members::write(&self.root, path, &out)?;
            return Ok(None);
        }
        let beside = match &now {
            Some((_, old)) => self.culling(path, old, bytes)?,
            None => None,
        };
        let Some((at, div)) = beside else {
            members::write(&self.root, path, bytes)?;
            return Ok(None);
        };
        // in one write: the archive never holds the one without the other
        let both = BTreeMap::from([(path.to_string(), bytes.to_vec()), (at.clone(), div)]);
        members::write_all(
            &self.root,
            &both,
            members::Keep::Original,
            &wrap::no_progress,
        )?;
        Ok(Some(at))
    }

    /// Writes a changed BCH (its extent, as [`ModelProject::read`] gave it) at `path`, keeping
    /// the first original. A plain file's tail is copied from one open handle, never held, and
    /// only while the file still starts as it was read; a packed one is packed again.
    fn save_bch(&self, path: &str, old: &[u8], new: &[u8]) -> Result<(), ModelError> {
        use citrustool_texture::project::{copy_streamed, starts_with};
        let target = self.inside(&self.root.join(path), path)?;
        let backup = self.inside(&self.root.join(ORIGINALS).join(path), path)?;
        let io = |source| ModelError::Io {
            path: target.clone(),
            source,
        };
        let first = members::first_original(&self.root, path)?.is_none();
        if let texture_bch::Plain::Bch(..) =
            texture_bch::read_plain(&target, MAX_FILE).map_err(io)?
        {
            let source = std::fs::File::open(&target).map_err(io)?;
            if !starts_with(&source, old).map_err(io)? {
                return Err(ModelError::Export(format!(
                    "{path} changed since it was read: not written"
                )));
            }
            if first {
                copy_streamed(&backup, &[], &source, 0, false)?;
            }
            // given away: closed before the new file replaces the target (Windows needs that)
            copy_streamed(&target, new, source, old.len() as u64, true)?;
            return Ok(());
        }
        let raw = read_bounded(&target)?;
        let out = bch_whole(path, &raw, old, new)?;
        if out.len() as u64 > MAX_FILE {
            return Err(ModelError::Export(format!(
                "{path} would be larger than 64 MiB"
            )));
        }
        if first {
            self.write_file(&backup, &raw, false)?;
        }
        self.write_file(&target, &out, true)
    }

    fn inside(&self, full: &Path, path: &str) -> Result<PathBuf, ModelError> {
        let refuse = || ModelError::NotModel(path.to_string());
        if std::fs::symlink_metadata(full).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(refuse());
        }
        let root = std::fs::canonicalize(&self.root).map_err(|_| refuse())?;
        let existing = full.ancestors().find(|a| a.exists()).ok_or_else(refuse)?;
        let real = std::fs::canonicalize(existing).map_err(|_| refuse())?;
        if real.starts_with(&root) {
            Ok(full.to_path_buf())
        } else {
            Err(refuse())
        }
    }

    fn write_file(&self, target: &Path, bytes: &[u8], force: bool) -> Result<(), ModelError> {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|source| ModelError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        citrus_core::output::write_file_atomic(
            target,
            &[],
            citrus_core::output::WriteOptions {
                force,
                private: false,
            },
            |w| w.write_all(bytes),
        )
        .map_err(|e| ModelError::Export(e.to_string()))
    }

    /// Writes a changed CGFX or BCH file at `path`, packed as the file there is. The first
    /// change keeps the original. The same bytes change nothing. A BCH is its extent as
    /// [`ModelProject::read`] gives it: what follows the extent stays. Meshes that moved take
    /// the course's `.div` beside the model along ([`div`]): its address then.
    pub fn save(&self, path: &str, cgfx: &[u8]) -> Result<Option<String>, ModelError> {
        let now = self.read(path)?;
        if now == cgfx {
            return Ok(None);
        }
        let kind = SceneKind::of(&now);
        let either = [kind, SceneKind::of(cgfx)].into_iter().flatten();
        if let Some(why) = either.into_iter().find_map(SceneKind::only_read) {
            return Err(ModelError::Export(why.into()));
        }
        let bch = kind == Some(SceneKind::Bch);
        if members::is_member(&self.root, path) {
            return self.save_member(path, cgfx);
        }
        if bch {
            if SceneKind::of(cgfx) != Some(SceneKind::Bch) {
                return Err(stays_bch());
            }
            if h3d::Bch::parse(cgfx).is_err() {
                return Err(ModelError::Export(format!(
                    "{path}: the changed BCH would not read back"
                )));
            }
            return self.save_bch(path, &now, cgfx).map(|()| None);
        }
        let target = self.inside(&self.root.join(path), path)?;
        let raw = read_bounded(&target)?;
        let out = if raw.starts_with(b"CGFX") {
            cgfx.to_vec()
        } else if raw.starts_with(b"CBMD") {
            let refuse = |e: citrustool_texture::TextureError| ModelError::Export(e.to_string());
            let mut banner = cbmd::read(&raw).map_err(refuse)?;
            let part = banner
                .parts
                .first_mut()
                .ok_or_else(|| ModelError::NotModel(path.to_string()))?;
            part.bytes = lz11::compress(cgfx);
            banner.write().map_err(refuse)?
        } else {
            lz11::repack(&raw, cgfx.to_vec())?
        };
        // what could not be read again must not be written: packing has a limit of its own
        if out.len() as u64 > MAX_FILE || cgfx.len() as u64 > MAX_FILE {
            return Err(ModelError::Export(format!(
                "{path} would be larger than 64 MiB"
            )));
        }
        let backup = self.inside(&self.root.join(ORIGINALS).join(path), path)?;
        if members::first_original(&self.root, path)?.is_none() {
            self.write_file(&backup, &raw, false)?;
        }
        self.write_file(&target, &out, true)?;
        Ok(None)
    }

    /// Puts the file at `path` back as unpacked; false when it was not changed.
    pub fn restore(&self, path: &str) -> Result<bool, ModelError> {
        // whatever has become of the file: only the way there counts
        if path.split('/').any(|p| p == "..") || Path::new(path).is_absolute() {
            return Err(ModelError::NotModel(path.to_string()));
        }
        if members::is_member(&self.root, path) {
            self.member_paths(path)?;
            let beside = goes_back_with(&self.root, path);
            return Ok(members::restore_with(&self.root, path, &beside)?);
        }
        let backup = self.inside(&self.root.join(ORIGINALS).join(path), path)?;
        self.inside(&self.root.join(path), path)?;
        self.inside(&self.root.join(members::ORIGINALS).join(path), path)?;
        // this tool's own original is the later one (made from the file as it was then), the
        // archive's original from member changes the earlier one: both go, the earlier last
        let own = backup.is_file();
        if own {
            // streamed: a BCH original may carry a tail past what one read holds
            let target = self.inside(&self.root.join(path), path)?;
            let source = std::fs::File::open(&backup).map_err(|source| ModelError::Io {
                path: backup.clone(),
                source,
            })?;
            citrustool_texture::project::copy_streamed(&target, &[], source, 0, true)?;
            std::fs::remove_file(&backup).map_err(|source| ModelError::Io {
                path: backup.clone(),
                source,
            })?;
        } else if let Some(other) = members::tool_original(&self.root, path)? {
            // another tool kept the one original: putting it back undoes its changes too
            members::put_back(&self.root, path, &other)?;
            return Ok(true);
        }
        Ok(members::restore_archive(&self.root, path)? || own)
    }

    /// Refuses an export folder inside the project: its files would end up in a build.
    pub fn check_outside(&self, out: &Path) -> Result<(), ModelError> {
        let inside = lies_inside(&self.root, out).map_err(|source| ModelError::Io {
            path: self.root.clone(),
            source,
        })?;
        if inside {
            return Err(ModelError::Export(format!(
                "{} is inside the project; export to a folder outside it",
                out.display()
            )));
        }
        Ok(())
    }

    /// Whether the file at `path` has been changed here.
    pub fn is_changed(&self, path: &str) -> bool {
        if members::is_member(&self.root, path) {
            return self.member_paths(path).is_ok()
                && members::changed(&self.root, path).unwrap_or(false);
        }
        // an archive changed through its members, compared in pieces
        if members::archive_changed(&self.root, path).unwrap_or(false) {
            return true;
        }
        // this tool's own original, else the one another tool keeps
        let own = self.root.join(ORIGINALS).join(path);
        let backup = if own.is_file() {
            Some(own)
        } else {
            members::tool_original(&self.root, path).ok().flatten()
        };
        backup.is_some_and(|b| std::fs::read(&b).ok() != std::fs::read(self.root.join(path)).ok())
    }

    /// Whether CitrusTool-Texture has changed the file too: a restore here takes that back with it.
    pub fn texture_changed(&self, path: &str) -> bool {
        self.root
            .join(citrustool_texture::project::ORIGINALS)
            .join(path)
            .is_file()
    }

    /// Which files hold which textures (reads every texture file of the project).
    pub fn texture_index(&self) -> TextureIndex {
        let mut index = TextureIndex::default();
        self.each_scene(&mut |path, bytes| index.add(path, bytes));
        index
    }

    /// Which files hold which animations (reads every file that can hold some).
    pub fn animation_index(&self) -> AnimationIndex {
        let mut index = AnimationIndex::default();
        self.each_scene(&mut |path, bytes| index.add(path, bytes));
        index
    }

    /// Shows `take` every loose file that can be a scene, with its plain bytes.
    fn each_scene(&self, take: &mut dyn FnMut(&str, &[u8])) {
        for path in self.paths() {
            let name = path.rsplit('/').next().unwrap_or(&path);
            if path_may_hold(&self.root.join(&path), name)
                && let Ok(bytes) = self.read(&path)
            {
                take(&path, &bytes);
            }
        }
    }

    /// What the files hold that lie with the model at `path` in its archive, at any depth, up to
    /// [`AROUND`] bytes of them; of an archive that only numbers its entries, which holds the
    /// whole game's, just the model's own. Nothing for a loose file.
    fn around(&self, path: &str) -> std::sync::Arc<Around> {
        use citrustool_archive::address;
        let place = (address::split(path)).filter(|_| members::is_member(&self.root, path));
        let Some(place) = place else {
            return std::sync::Arc::default();
        };
        let numbered = (place.segments.first()).is_some_and(|s| address::garc_entry(s).is_some());
        let key = if numbered { path } else { &place.file };
        let stat = std::fs::metadata(self.root.join(&place.file));
        let state = stat.map_or((0, None), |s| (s.len(), s.modified().ok()));
        let mut last = self.last_around.lock().unwrap_or_else(|e| e.into_inner());
        let mut found = Around::default();
        let mut looked_at = HashSet::from([path.to_string()]);
        let mut walk = !numbered;
        if let Some(kept) = last.as_ref().filter(|l| l.key == key && l.state == state) {
            if !kept.found.cut || kept.looked_at.contains(path) {
                return kept.found.clone();
            }
            // only its own is to be added to what is there
            found = Around::clone(&kept.found);
            looked_at.extend(kept.looked_at.iter().cloned());
            walk = false;
        }
        let mut take = |at: &str, bytes: &[u8]| {
            found.textures.add(at, bytes);
            found.animations.add(at, bytes);
        };
        // its own first, so that it is there however much the others hold
        if let Ok(own) = self.read(path) {
            take(path, &own);
        }
        let mut left = self.around_limit;
        let mut cut = found.cut;
        let mut counted = String::new();
        if walk {
            let _ = members::walk(&self.root, &place.file, &mut |m| {
                if m.address == path
                    || !matches!(
                        SceneKind::of(m.head),
                        Some(SceneKind::Cgfx | SceneKind::Bch)
                    )
                {
                    return members::Step::Enter;
                }
                // once each, whether it shows whole at once (unpacked just now) or by its head
                if counted != m.address {
                    let Some(rest) = left.checked_sub(m.len) else {
                        cut = true;
                        return members::Step::Skip;
                    };
                    left = rest;
                }
                if !m.whole {
                    counted = m.address.to_string();
                    return members::Step::Whole;
                }
                looked_at.insert(m.address.to_string());
                take(m.address, m.head);
                members::Step::Skip
            });
        }
        found.cut = cut;
        let found = std::sync::Arc::new(found);
        *last = Some(KeptAround {
            key: key.to_string(),
            state,
            looked_at,
            found: found.clone(),
        });
        found
    }

    /// What belongs to the model at `path` and lies beside it, in the archives of Pokémon games:
    /// the pack it is a member of, then the entries after its own up to the next model. Each with
    /// its address and plain bytes.
    fn near(&self, path: &str) -> Vec<(String, Vec<u8>)> {
        use citrustool_archive::address;
        let mut out = Vec::new();
        if !members::is_member(&self.root, path) {
            return out;
        }
        let is_pack = |b: &[u8]| citrustool_archive::pack::pack(b).is_some();
        if address::split(path).is_some_and(|p| p.segments.len() > 1)
            && let Some(up) = address::parent(path)
            && let Ok(Some(bytes)) = self.member_bytes(up)
            && is_pack(&bytes)
        {
            out.push((up.to_string(), bytes));
        }
        self.after(path, &mut |at, bytes| {
            out.push((at, bytes));
            true
        });
        out
    }

    /// Shows `visit` the entries of the archive that follow the one the model at `path` is in,
    /// with their addresses and plain bytes, up to the next model or until it says no more.
    fn after(&self, path: &str, visit: &mut dyn FnMut(String, Vec<u8>) -> bool) {
        use citrustool_archive::address;
        let Some(place) = address::split(path) else {
            return;
        };
        let Some((entry, _)) = (place.segments.first()).and_then(|s| address::garc_entry(s)) else {
            return;
        };
        let mut left = MAX_FILE;
        for next in entry + 1..=entry + NEAR {
            let at = address::join(&address::Path {
                file: place.file.clone(),
                segments: vec![address::garc_segment(next, 0)],
            });
            let Ok(Some(bytes)) = self.member_bytes(&at) else {
                break;
            };
            let Some(rest) = left.checked_sub(bytes.len() as u64) else {
                break;
            };
            // a few Pokemon have the model of another form left over among their textures
            if !bytes.starts_with(b"PT") && holds_models(&at, &bytes) {
                break;
            }
            left = rest;
            if !visit(at, bytes) {
                break;
            }
        }
    }

    /// What lies with the model at `path` in its archive: the motions beside a Pokémon's
    /// ([`Self::near`]; a GF model's by its own rules, [`gf`]), and what the files around it
    /// hold, its own among them.
    pub fn animations_near(&self, path: &str) -> Near {
        let gf = |b: Vec<u8>| SceneKind::of(&b) == Some(SceneKind::Gf);
        let around = self.around(path);
        let mut sure = if self.member_bytes(path).is_ok_and(|b| b.is_some_and(gf)) {
            self.gf_motions(path)
        } else {
            (self.near(path).into_iter())
                .flat_map(|(at, bytes)| {
                    together(&at, animations_in(&at, &bytes).unwrap_or_default())
                })
                .collect()
        };
        // a pack holds the model's own file too, whose animations are listed as that file's
        let own = |a: &AnimationInfo| {
            (around.animations.list.iter()).any(|b| {
                b.file == path
                    && *a
                        == AnimationInfo {
                            file: a.file.clone(),
                            ..b.clone()
                        }
            })
        };
        sure.retain(|a| !own(a));
        Near { sure, around }
    }

    /// What plays together under this name in the file at `path`.
    pub fn animations(&self, path: &str, name: &str) -> Result<Vec<Animation>, ModelError> {
        let member = self
            .member_bytes(path)?
            .filter(|b| SceneKind::of(b).is_none());
        let mut list = match member.map(|b| animations_in(path, &b)) {
            Some(Ok(list)) => list,
            _ => animations_of(&self.read(path)?)?,
        };
        let names: Vec<String> = list.iter().map(|a| a.name.clone()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        list.retain(|a| {
            body_of(&a.name, &names) == name && !matches!(a.kind, Kind::Camera | Kind::Light)
        });
        Ok(list)
    }

    /// What plays under these animations, to go into an export.
    pub fn clips(&self, infos: &[AnimationInfo]) -> Result<Vec<Clip>, ModelError> {
        infos
            .iter()
            .map(|info| {
                Ok(Clip {
                    name: info.name.clone(),
                    frames: info.frames,
                    animations: self.animations(&info.file, &info.name)?,
                })
            })
            .collect()
    }

    /// The textures `model` in the file at `path` uses: from its own file, else from the nearest
    /// file that holds the name, in the index. Names found nowhere stay out (a game fills some at
    /// runtime).
    pub fn textures(
        &self,
        path: &str,
        models: &[&Model],
        index: Option<&TextureIndex>,
    ) -> Result<Textures, ModelError> {
        self.textures_and(path, models, &[], index)
    }

    /// [`Self::textures`], and the `more` that animations can switch to.
    pub fn textures_and(
        &self,
        path: &str,
        models: &[&Model],
        more: &[String],
        index: Option<&TextureIndex>,
    ) -> Result<Textures, ModelError> {
        let mut names: Vec<String> = more.to_vec();
        for m in models {
            for n in m.texture_names() {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
        let mut keys: Vec<String> = Vec::new();
        for m in models {
            for k in m.table_keys() {
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
        let mut out = Textures::default();
        let own = self.read(path)?;
        decode_textures(&own, &names, &mut out);
        decode_tables(&own, &keys, &mut out);
        if SceneKind::of(&own) == Some(SceneKind::Gf) {
            for bytes in self.gf_beside(path, &own, more)?.textures.values() {
                decode_textures(bytes, &names, &mut out);
            }
        }
        // a Pokémon's lie in the entries after its model's; the first are its usual colours
        if names.iter().any(|n| !out.map.contains_key(n)) {
            for (_, bytes) in self.near(path) {
                for part in parts(&bytes) {
                    decode_textures(part, &names, &mut out);
                    decode_tables(part, &keys, &mut out);
                }
            }
        }
        // nearby files first: most games keep a model's textures in a folder next to it, or
        // with it in its archive
        if names.iter().any(|n| !out.map.contains_key(n))
            || keys.iter().any(|k| !out.luts.contains_key(k))
        {
            let around = self.around(path);
            let folder = path.rsplit_once('/').map_or("", |(f, _)| f);
            let places = [Some((&around.textures, path)), index.map(|i| (i, folder))];
            for (index, near) in places.iter().flatten() {
                self.fill_from(index, near, &names, &keys, &mut out);
            }
            // only what no file holds is taken from another set
            for (index, near) in places.iter().flatten() {
                self.fill_with_others(index, near, &keys, &mut out);
            }
        }
        Ok(out)
    }

    /// Adds the textures and tables still missing, each from the file nearest to `near`.
    fn fill_from(
        &self,
        index: &TextureIndex,
        near: &str,
        names: &[String],
        keys: &[String],
        out: &mut Textures,
    ) {
        let files = |of: &HashMap<String, Vec<String>>, wanted: &[&String]| {
            let mut files: Vec<String> = (wanted.iter())
                .filter_map(|n| TextureIndex::nearest(of, n, near).cloned())
                .collect();
            files.sort();
            files.dedup();
            files
        };
        let wanted: Vec<&String> = keys.iter().filter(|k| !out.luts.contains_key(*k)).collect();
        for file in files(&index.tables, &wanted) {
            if let Ok(bytes) = self.read(&file) {
                decode_tables(&bytes, keys, out);
            }
        }
        let missing: Vec<&String> = names.iter().filter(|n| !out.map.contains_key(*n)).collect();
        let files = files(&index.by_name, &missing);
        let missing: Vec<String> = missing.into_iter().cloned().collect();
        for file in files {
            if let Ok(bytes) = self.read(&file) {
                decode_textures(&bytes, &missing, out);
            }
        }
    }

    /// Adds for each table still missing the one that stands in for it ([`TextureIndex::stand_in`]).
    fn fill_with_others(
        &self,
        index: &TextureIndex,
        near: &str,
        keys: &[String],
        out: &mut Textures,
    ) {
        for wanted in keys {
            if out.luts.contains_key(wanted) {
                continue;
            }
            if let Some((key, file)) = index.stand_in(wanted, near)
                && let Ok(bytes) = self.read(file)
                && let Ok(tables) = luts_of(&bytes)
                && let Some((_, table)) = tables.into_iter().find(|(k, _)| k == key)
            {
                out.luts.insert(wanted.clone(), table);
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many heads [`head_of`] has read on this thread.
    static HEADS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many file heads [`head_of`] has read (and unpacked) on this thread so far: the tests'
/// counting hook.
#[cfg(test)]
fn heads_so_far() -> u64 {
    HEADS.with(std::cell::Cell::get)
}

/// The first bytes of a CGFX or BCH file, unpacked if need be; `None` for any other file.
fn head_of(path: &Path, name: &str) -> Option<Vec<u8>> {
    #[cfg(test)]
    HEADS.with(|h| h.set(h.get() + 1));
    let limit = HEAD_KEPT;
    if !path_may_hold(path, name) {
        return None;
    }
    let len = std::fs::metadata(path).map_or(0, |m| m.len());
    let size = usize::try_from(len).unwrap_or(usize::MAX);
    // a BLZ file comes whole: it is read from the end
    let mut bytes = std::fs::File::open(path)
        .and_then(|mut f| wrap::read_head(&mut f, HEAD as usize, size, Some(name)))
        .ok()?;
    // unpacked once: a BLZ file's raw start may read as a CGFX or BCH of its own
    let packed = if plain_scene(&bytes, len) {
        None
    } else {
        wrap::head(&bytes, size, limit)
    };
    if let Some((wrap::Wrap::Blz, out)) = packed {
        return scene_magic(&out).then_some(out);
    }
    if scene_magic(&bytes) {
        bytes.truncate(HEAD as usize);
        return Some(bytes);
    }
    if is_banner(name, &bytes) {
        // the first part starts right behind the banner's head
        bytes.drain(..BANNER_HEAD.min(bytes.len()));
        let out = lz11::decompress_prefix(&bytes, limit).ok()?;
        return out.starts_with(b"CGFX").then_some(out);
    }
    let (_, out) = packed?;
    scene_magic(&out).then_some(out)
}

/// What a CGFX file holds for models besides models.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Support {
    pub animations: Vec<String>,
    pub light_tables: Vec<String>,
    pub lights: Vec<String>,
    pub cameras: Vec<String>,
    pub fogs: Vec<String>,
    pub shaders: usize,
}

impl Support {
    /// "3 animations, 2 light tables" and so on; "nothing read" when empty.
    pub fn summary(&self) -> String {
        let parts: Vec<String> = [
            (self.animations.len(), "animation", "animations"),
            (self.light_tables.len(), "light table", "light tables"),
            (self.lights.len(), "light", "lights"),
            (self.cameras.len(), "camera", "cameras"),
            (self.fogs.len(), "fog", "fogs"),
            (self.shaders, "shader", "shaders"),
        ]
        .into_iter()
        .filter(|(n, ..)| *n > 0)
        .map(|(n, one, many)| format!("{n} {}", if n == 1 { one } else { many }))
        .collect();
        if parts.is_empty() {
            "nothing read".to_string()
        } else {
            parts.join(", ")
        }
    }
}

/// What a stapled export did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BatchReport {
    pub models: usize,
    pub files: usize,
    /// Files that could not be read or written, with why.
    pub failed: Vec<(String, String)>,
    /// Texture names found nowhere, once each.
    pub missing: Vec<String>,
}

impl ModelProject {
    /// Exports every model of the files under `only` (all when `None`), each into its own folder
    /// under `out`, telling `progress` how far it is.
    pub fn export_all(
        &self,
        only: Option<&str>,
        options: &Options,
        out: &Path,
        cancel: &Cancel,
        mut progress: impl FnMut(usize, usize),
    ) -> Result<BatchReport, ModelError> {
        self.check_outside(out)?;
        let files: Vec<String> = self
            .files()
            .into_iter()
            .filter(|f| only.is_none_or(|p| romfs_path(f).starts_with(p) || f.starts_with(p)))
            .collect();
        let index = self.texture_index();
        let mut report = BatchReport::default();
        let mut folders: HashSet<String> = HashSet::new();
        for (done, file) in files.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(ModelError::Cancelled);
            }
            progress(done, files.len());
            let models = match self.models(file) {
                Ok(m) => m,
                Err(e) => {
                    report.failed.push((file.clone(), e.to_string()));
                    continue;
                }
            };
            for model in &models {
                let textures = match self.textures(file, &[model], Some(&index)) {
                    Ok(t) => t,
                    Err(e) => {
                        report.failed.push((file.clone(), e.to_string()));
                        continue;
                    }
                };
                // two files may hold models of one name: the later gets a number
                let name = safe_name(&model.name);
                let mut folder = name.clone();
                let mut count = 1;
                while !folders.insert(folder.to_ascii_lowercase()) {
                    count += 1;
                    folder = format!("{name}_{count}");
                }
                match export(model, &textures, options, &[], &out.join(folder)) {
                    Ok(done) => {
                        report.models += 1;
                        report.files += done.written.len();
                        for m in done.missing {
                            if !report.missing.contains(&m) {
                                report.missing.push(m);
                            }
                        }
                    }
                    // a model the options leave nothing of is not a failure of the batch
                    Err(ModelError::Export(_)) => {}
                    Err(e) => report.failed.push((file.clone(), e.to_string())),
                }
            }
        }
        progress(files.len(), files.len());
        Ok(report)
    }
}

/// A project path without its "0000/romfs/" part.
pub fn romfs_path(path: &str) -> &str {
    path.split_once("/romfs/").map_or(path, |(_, rest)| rest)
}

/// Whether the file at `path` may hold a CGFX or BCH file: [`may_hold_scene`], and for a packed
/// one a first unpacked magic (read from its first bytes, the whole file only later).
fn path_may_hold(path: &Path, name: &str) -> bool {
    use std::io::Read;
    let len = std::fs::metadata(path).map_or(0, |m| m.len());
    let size = usize::try_from(len).unwrap_or(usize::MAX);
    let Ok(head) =
        std::fs::File::open(path).and_then(|mut f| wrap::read_head(&mut f, 0x40, size, Some(name)))
    else {
        return false;
    };
    if !may_hold_scene(name, &head) {
        return false;
    }
    // a BLZ file (read whole by `read_head`) shows its raw start: only a sound file inside
    if !plain_scene(&head, len)
        && let Some((wrap::Wrap::Blz, inner)) = wrap::head(&head, size, 16)
    {
        return scene_magic(&inner)
            && wrap::unpacked_len(wrap::Wrap::Blz, &head)
                .is_some_and(|n| wrap::inner_sound(wrap::Wrap::Blz, &inner, n));
    }
    if is_banner(name, &head) || scene_magic(&head) {
        return true;
    }
    if !wrap::head(&head, size, 4).is_some_and(|(_, inner)| scene_magic(&inner)) {
        return false;
    }
    if head.len() as u64 >= len {
        return wrap::detect(&head).is_some();
    }
    // CX LH comes in no chains ([`wrap::chain_len`] knows LZ10 and LZ11): its head unpacked to
    // a CGFX tells, as for a file past the probe; opening checks the whole stream
    if head.first() == Some(&0x40) {
        return true;
    }
    // one whole stream: a chain of streams opens in hex only. While listing only a first stream
    // that ends inside the first MiB tells otherwise; opening ([`scene_bytes`]) checks the whole
    let mut head = Vec::new();
    if std::fs::File::open(path)
        .and_then(|f| f.take(wrap::CHAIN_PROBE).read_to_end(&mut head))
        .is_err()
    {
        return false;
    }
    if head.len() as u64 >= len {
        return wrap::detect(&head).is_some();
    }
    !wrap::ends_early(&head, len)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// [`scene_bytes`]' plain bytes.
    fn plain_of(name: &str, bytes: Vec<u8>) -> Option<Vec<u8>> {
        scene_bytes(name, bytes).map(|(_, b)| b)
    }
    use crate::testing::{self, cgfx_model, cgfx_textures_only, project};

    #[test]
    fn a_large_packed_file_is_listed_by_its_head_alone() {
        let mut x = 0x2545_f491u32;
        let noise: Vec<u8> = (0..1_300_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let mut cgfx = b"CGFX".to_vec();
        cgfx.extend(&noise);
        // the header's file size, as real ones state it
        let n = cgfx.len() as u32;
        cgfx[12..16].copy_from_slice(&n.to_le_bytes());
        let mut stored = lz11::compress(&cgfx);
        assert!(stored.len() as u64 > wrap::CHAIN_PROBE + 0x10000);
        // what lies past the head is never read while listing: spoiling it changes nothing
        stored[wrap::CHAIN_PROBE as usize + 0x1000..].fill(0x55);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a_LZ.bin");
        std::fs::write(&path, &stored).unwrap();
        assert!(path_may_hold(&path, "a_LZ.bin"));
        // opening reads it whole, and the stream does not hold
        assert_eq!(plain_of("a_LZ.bin", stored), None);
    }

    #[test]
    fn a_blz_packed_model_is_a_model_file() {
        use citrustool_archive::blz;
        let packed = blz::compress(&cgfx_model()).unwrap();
        assert!(
            packed.starts_with(b"CGFX"),
            "the test needs the magic to show"
        );
        assert_eq!(plain_of("thing.bcrez", packed.clone()), Some(cgfx_model()));
        let file = "0000/romfs/a/thing.bcrez";
        let dir = project(&BTreeMap::from([(file, packed.clone())]));
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(p.files(), [file]);
        assert_eq!(p.model_names(file).unwrap(), ["thing"]);
        // the start alone looks like a CGFX: its size is not the plain length
        let mut fake = cgfx_model();
        fake[12..16].copy_from_slice(&7u32.to_le_bytes());
        let fake = blz::compress(&fake).unwrap();
        assert_eq!(plain_of("fake.bin", fake), None);
    }

    #[test]
    fn it_finds_model_files_also_packed() {
        let packed = lz11::compress(&cgfx_model());
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a/thing.bcres", cgfx_model()),
            ("0000/romfs/a/tex.bcres", cgfx_textures_only()),
            ("0000/romfs/b/thing_LZ.bin", packed),
            ("0000/romfs/b/other.bin", vec![0x11; 32]),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(
            p.files(),
            ["0000/romfs/a/thing.bcres", "0000/romfs/b/thing_LZ.bin"]
        );
        assert_eq!(
            p.model_names("0000/romfs/b/thing_LZ.bin").unwrap(),
            ["thing"]
        );
        assert!(p.read("0000/romfs/../../secret").is_err());
    }

    #[test]
    fn a_chain_of_packed_cgfx_is_no_model_file() {
        // several LZ11 streams one after another, 0xFF between: the file opens in hex only
        let mut chain = lz11::compress(&cgfx_model());
        chain.resize(chain.len().div_ceil(4) * 4, 0xFF);
        chain.extend(lz11::compress(&cgfx_model()));
        assert_eq!(plain_of("a.dat", chain.clone()), None);
        let dir = project(&BTreeMap::from([
            ("0000/romfs/b/chain.dat", chain),
            ("0000/romfs/b/one.dat", lz11::compress(&cgfx_model())),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(p.files(), ["0000/romfs/b/one.dat"]);
    }

    #[test]
    fn textures_and_tables_come_from_its_own_file_or_the_nearest_other() {
        // the same model with its texture renamed away: it finds the name in another file
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a/thing.bcres", cgfx_model()),
            ("0000/romfs/z/far.bcres", cgfx_textures_only()),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let path = "0000/romfs/a/thing.bcres";
        let mut models = p.models(path).unwrap();
        let m = &models[0];
        let t = p.textures(path, &[m], None).unwrap();
        assert_eq!(t.map["skin"].levels[0].width, 8);
        assert!(t.luts.contains_key("Lut_set/glow"));
        let index = p.texture_index();
        models[0].materials[0].maps[0].as_mut().unwrap().texture = "elsewhere".into();
        let t = p.textures(path, &[&models[0]], Some(&index)).unwrap();
        assert!(t.map.is_empty(), "a name found nowhere stays out");
        // a table of a set no file holds is the one of its name in another set
        let wanted = "Lut_other/glow";
        let table = models[0].materials[0].tables.distribution0.as_mut();
        table.unwrap().key = wanted.into();
        let t = p.textures(path, &[&models[0]], None).unwrap();
        assert!(!t.luts.contains_key(wanted));
        let t = p.textures(path, &[&models[0]], Some(&index)).unwrap();
        assert!(t.luts.contains_key(wanted));
        let table = models[0].materials[0].tables.distribution0.as_mut();
        table.unwrap().key = "Lut_other/dark".into();
        let t = p.textures(path, &[&models[0]], Some(&index)).unwrap();
        assert!(!t.luts.contains_key("Lut_other/dark"));
        assert_eq!(shared_folders("a/b/c", "a/b/d"), 2);
    }

    #[test]
    fn a_batch_gives_each_model_a_folder_and_can_be_cancelled() {
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a/thing.bcres", cgfx_model()),
            ("0000/romfs/b/thing.bcres", cgfx_model()),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let out = tempfile::tempdir().unwrap();
        let mut seen = Vec::new();
        let report = p
            .export_all(
                None,
                &Options::default(),
                out.path(),
                &Cancel::default(),
                |a, b| {
                    seen.push((a, b));
                },
            )
            .unwrap();
        assert_eq!(report.models, 2);
        assert!(out.path().join("thing/thing.glb").is_file());
        assert!(out.path().join("thing_2/thing.glb").is_file());
        assert_eq!(seen.last(), Some(&(2, 2)));
        let only = p
            .export_all(
                Some("b/"),
                &Options::default(),
                out.path(),
                &Cancel::default(),
                |_, _| {},
            )
            .unwrap();
        assert_eq!(only.models, 1);
        let cancel = Cancel::default();
        cancel.cancel();
        assert!(matches!(
            p.export_all(None, &Options::default(), out.path(), &cancel, |_, _| {}),
            Err(ModelError::Cancelled)
        ));
    }

    #[test]
    fn a_folder_without_a_manifest_is_no_project() {
        let dir = tempfile::tempdir().unwrap();
        assert!(ModelProject::open(dir.path()).is_err());
    }

    #[test]
    fn a_face_animation_plays_with_its_body() {
        let names = ["dance", "dance_end", "dance_e"];
        assert_eq!(body_of("dance_e1", &names), "dance");
        assert_eq!(body_of("dance_e12", &names), "dance");
        assert_eq!(body_of("dance_end", &names), "dance_end");
        assert_eq!(body_of("dance_e", &names), "dance_e");
        assert_eq!(body_of("dance", &names), "dance");
        assert_eq!(body_of("walk_e1", &names), "walk_e1");
        // the parts of one name, with a skeleton's or without
        let names = [
            "run",
            "run.cmtpa",
            "hit.cmcla",
            "hit.cmtsa",
            "sit.cmtpa",
            "v1.5",
        ];
        let bodies: Vec<&str> = names.iter().map(|n| body_of(n, &names)).collect();
        assert_eq!(bodies, ["run", "run", "hit", "hit", "sit.cmtpa", "v1.5"]);
    }

    #[test]
    fn the_animation_index_knows_what_suits_a_model() {
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a/thing.bcres", testing::cgfx_animated()),
            ("0000/romfs/a/still.bcres", testing::cgfx_model()),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let index = p.animation_index();
        assert_eq!(index.len(), 3);
        let still = p.models("0000/romfs/a/still.bcres").unwrap().remove(0);
        let names: Vec<String> = index
            .for_model(&still, "0000/romfs/a/still.bcres", &Near::default())
            .into_iter()
            .map(|a| a.name)
            .collect();
        // another file's skeleton and material fit; "Meshes[0]" would fit anything
        assert_eq!(names, ["shine", "wave"]);
        let own: Vec<String> = index
            .for_model(&still, "0000/romfs/a/thing.bcres", &Near::default())
            .into_iter()
            .map(|a| a.name)
            .collect();
        assert_eq!(own, ["blink", "shine", "wave"]);
        let other = Model {
            bones: (0..40)
                .map(|i| crate::scene::Bone {
                    name: if i == 0 {
                        "root".into()
                    } else {
                        format!("b{i}")
                    },
                    ..Default::default()
                })
                .collect(),
            ..Model::default()
        };
        assert!(
            index.for_model(&other, "x", &Near::default()).is_empty(),
            "one bone of forty is no fit"
        );
        let list = p.animations("0000/romfs/a/thing.bcres", "wave").unwrap();
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn an_older_bch_of_animations_alone_plays() {
        use citrustool_h3d::testing::{animated_scene, scene};
        let mut only = animated_scene();
        only.models.clear();
        only.luts.clear();
        let dir = project(&BTreeMap::from([(
            "0000/romfs/anim/moves.bch",
            scene(0x07, 15, &[], &only),
        )]));
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(p.support_files(), ["0000/romfs/anim/moves.bch"]);
        let support = p.support("0000/romfs/anim/moves.bch").unwrap();
        assert_eq!(
            support.animations,
            [
                "wave",
                "glow",
                "blink",
                "lamp (not read yet)",
                "eye (not read yet)",
                "haze (not read yet)"
            ]
        );
    }

    #[test]
    fn matching_bch_animations_are_found_for_a_model() {
        use citrustool_h3d::testing::{animated_scene, bch_model, scene};
        // the animations in a BCH of their own, the model in another
        let mut only = animated_scene();
        only.models.clear();
        only.luts.clear();
        let dir = project(&BTreeMap::from([
            ("0000/romfs/m/thing.bch", bch_model()),
            ("0000/romfs/m/anim/moves.bch", scene(0x22, 15, &[], &only)),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        // a BCH of animations alone is a support file, told from its head
        assert_eq!(p.support_files(), ["0000/romfs/m/anim/moves.bch"]);
        let support = p.support("0000/romfs/m/anim/moves.bch").unwrap();
        assert_eq!(
            support.animations,
            [
                "wave",
                "glow",
                "blink",
                "lamp (not read yet)",
                "eye (not read yet)",
                "haze (not read yet)"
            ]
        );
        let index = p.animation_index();
        assert_eq!(index.len(), 3);
        let model = p.models("0000/romfs/m/thing.bch").unwrap().remove(0);
        let found = index.for_model(&model, "0000/romfs/m/thing.bch", &Near::default());
        let names: Vec<(&str, &str)> = found
            .iter()
            .map(|a| (a.file.as_str(), a.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("0000/romfs/m/anim/moves.bch", "glow"),
                ("0000/romfs/m/anim/moves.bch", "wave")
            ]
        );
        let list = p.animations("0000/romfs/m/anim/moves.bch", "wave").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].kind, Kind::Skeletal);
        let clips = p.clips(&found).unwrap();
        assert_eq!(clips.len(), 2);
        assert!(clips.iter().all(|c| c.animations.len() == 1));
    }

    #[test]
    fn the_index_finds_lights_and_cameras_nearest_first() {
        let dir = project(&BTreeMap::from([
            ("0000/romfs/far/lit.bcres", testing::cgfx_lit()),
            ("0000/romfs/near/lit.bcres", testing::cgfx_lit()),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let index = p.animation_index();
        let sets = index.light_sets("0000/romfs/near/thing.bcres", &Near::default());
        assert_eq!(sets[0].file, "0000/romfs/near/lit.bcres");
        assert_eq!(sets.len(), 2);
        assert_eq!(sets[0].lights.len(), 3);
        let cameras = index.cameras("0000/romfs/far/thing.bcres", &Near::default());
        assert_eq!(cameras[0].file, "0000/romfs/far/lit.bcres");
        assert_eq!(cameras[0].name, "shot");
    }

    #[test]
    fn a_missing_texture_finds_its_nearest_name() {
        let dir = project(&BTreeMap::from([(
            "0000/romfs/a/t.bcres",
            cgfx_textures_only(),
        )]));
        let p = ModelProject::open(dir.path()).unwrap();
        let index = p.texture_index();
        let known = index.by_name.keys().next().unwrap().clone();
        let close = format!("{known}x");
        let (name, file) = index.similar(&close).unwrap();
        assert_eq!(name, known);
        assert_eq!(file, "0000/romfs/a/t.bcres");
        assert!(index.similar("nothing like it at all").is_none());
    }

    #[test]
    fn a_face_animation_joins_only_a_body_that_exists() {
        let dir = project(&BTreeMap::from([(
            "0000/romfs/a/n.bcres",
            testing::cgfx_named(&[
                (9, "dance"),
                (10, "dance_e1"),
                (10, "walk_e1"),
                (10, "walk_e2"),
                (9, "turn"),
                (9, "turn_e1"),
            ]),
        )]));
        let p = ModelProject::open(dir.path()).unwrap();
        let index = p.animation_index();
        let mut names: Vec<&str> = index.list.iter().map(|a| a.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["dance", "turn", "walk_e1", "walk_e2"]);
        let dance = index.list.iter().find(|a| a.name == "dance").unwrap();
        assert_eq!(dance.kinds, [Kind::Skeletal, Kind::Material]);
        let turn = index.list.iter().find(|a| a.name == "turn").unwrap();
        assert_eq!(turn.kinds, [Kind::Skeletal], "not named twice");
        let file = "0000/romfs/a/n.bcres";
        assert_eq!(p.animations(file, "dance").unwrap().len(), 2);
        assert_eq!(p.animations(file, "walk_e1").unwrap().len(), 1);
    }

    #[test]
    fn a_change_keeps_the_original_and_restores_exactly() {
        let dir = project(&BTreeMap::from([("0000/romfs/a/t.bcres", cgfx_model())]));
        let p = ModelProject::open(dir.path()).unwrap();
        let file = "0000/romfs/a/t.bcres";
        let first = cgfx_model();
        assert!(!p.restore(file).unwrap(), "nothing to put back");
        p.save(file, &first).unwrap();
        assert!(!p.is_changed(file), "the same bytes change nothing");
        let mut second = first.clone();
        second[0x30] ^= 1;
        p.save(file, &second).unwrap();
        assert!(p.is_changed(file));
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), second);
        let mut third = second.clone();
        third[0x31] ^= 1;
        p.save(file, &third).unwrap();
        assert!(p.restore(file).unwrap());
        assert_eq!(
            std::fs::read(dir.path().join(file)).unwrap(),
            first,
            "the first original"
        );
        assert!(!p.is_changed(file));
    }

    #[test]
    fn a_packed_file_stays_packed() {
        let packed = lz11::compress(&cgfx_model());
        let dir = project(&BTreeMap::from([("0000/romfs/a/t_LZ.bin", packed.clone())]));
        let p = ModelProject::open(dir.path()).unwrap();
        let file = "0000/romfs/a/t_LZ.bin";
        let mut changed = cgfx_model();
        changed[0x30] ^= 1;
        p.save(file, &changed).unwrap();
        let raw = std::fs::read(dir.path().join(file)).unwrap();
        assert_eq!(raw[0], 0x11);
        assert_eq!(p.read(file).unwrap(), changed);
        assert!(p.restore(file).unwrap());
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), packed);
    }

    #[test]
    fn a_path_outside_the_project_is_refused_for_saving() {
        let dir = project(&BTreeMap::from([("0000/romfs/a/t.bcres", cgfx_model())]));
        let p = ModelProject::open(dir.path()).unwrap();
        assert!(p.save("../outside.bcres", &cgfx_model()).is_err());
        assert!(p.restore("../outside.bcres").is_err());
    }

    #[test]
    fn a_file_too_large_is_not_written_and_what_was_saved_can_always_go_back() {
        let dir = project(&BTreeMap::from([("0000/romfs/a/t.bcres", cgfx_model())]));
        let p = ModelProject::open(dir.path()).unwrap();
        let file = "0000/romfs/a/t.bcres";
        let huge = vec![0u8; MAX_FILE as usize + 1];
        let mut valid = cgfx_model();
        valid.extend_from_slice(&huge);
        assert!(p.save(file, &valid).is_err());
        assert!(!p.is_changed(file));
        // a file that has somehow become unreadable still goes back
        let mut changed = cgfx_model();
        changed[0x30] ^= 1;
        p.save(file, &changed).unwrap();
        std::fs::write(dir.path().join(file), b"garbage").unwrap();
        assert!(p.restore(file).unwrap());
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), cgfx_model());
    }

    #[test]
    fn only_files_of_the_romfs_can_be_read() {
        let dir = project(&BTreeMap::from([("0000/romfs/a/t.bcres", cgfx_model())]));
        std::fs::write(dir.path().join("0000/t.bcres"), cgfx_model()).unwrap();
        let p = ModelProject::open(dir.path()).unwrap();
        assert!(p.read("0000/romfs/a/t.bcres").is_ok());
        assert!(p.read("0000/t.bcres").is_err(), "beside the RomFS");
        assert!(p.read("0000/romfs/a\\t.bcres").is_err());
        assert!(p.read("/etc/passwd").is_err());
    }

    #[test]
    fn the_same_bytes_as_the_original_are_no_change() {
        let dir = project(&BTreeMap::from([("0000/romfs/a/t.bcres", cgfx_model())]));
        let p = ModelProject::open(dir.path()).unwrap();
        let file = "0000/romfs/a/t.bcres";
        let mut changed = cgfx_model();
        changed[0x30] ^= 1;
        p.save(file, &changed).unwrap();
        assert!(p.is_changed(file));
        std::fs::write(dir.path().join(file), cgfx_model()).unwrap();
        assert!(!p.is_changed(file), "a backup alone is no change");
    }

    #[test]
    fn an_export_into_the_project_is_refused() {
        let dir = project(&BTreeMap::from([("0000/romfs/a/t.bcres", cgfx_model())]));
        let p = ModelProject::open(dir.path()).unwrap();
        assert!(p.check_outside(&dir.path().join("0000/romfs/out")).is_err());
        let other = tempfile::tempdir().unwrap();
        assert!(p.check_outside(&other.path().join("new/folder")).is_ok());
    }

    #[test]
    fn a_banner_shows_its_model_and_saves_back_into_its_part() {
        let packed = lz11::compress(&cgfx_model());
        let other = vec![0x11, 3, 0, 0, 0, 1, 2, 3];
        let banner =
            citrustool_texture::testing::cbmd_bytes(&[(0, packed), (1, other.clone())], &[7; 64]);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("citrus.toml"),
            "[[content]]\nfolder = \"0000\"\n",
        )
        .unwrap();
        let path = "0000/exefs/banner.bin";
        std::fs::create_dir_all(dir.path().join("0000/exefs")).unwrap();
        std::fs::write(dir.path().join(path), &banner).unwrap();
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(p.files(), [path]);
        let cgfx = p.read(path).unwrap();
        assert_eq!(cgfx, cgfx_model());
        assert!(!p.model_names(path).unwrap().is_empty());
        let mut changed = cgfx.clone();
        changed.extend_from_slice(&[0; 16]);
        p.save(path, &changed).unwrap();
        assert_eq!(p.read(path).unwrap(), changed);
        let now = std::fs::read(dir.path().join(path)).unwrap();
        let read = cbmd::read(&now).unwrap();
        assert_eq!(read.parts[1].bytes, other);
        assert_eq!(read.sound, [7; 64]);
        assert!(p.restore(path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), banner);
        assert!(p.read("0000/exefs/code.bin").is_err());
    }

    #[test]
    fn a_shader_file_is_read_saved_and_restored() {
        let path = "0000/romfs/shader/a.shbin";
        let mut bytes = b"DVLB".to_vec();
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(b"DVLP");
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(0x18u32.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(0x1Cu32.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        bytes.extend((0x22u32 << 26).to_le_bytes());
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("citrus.toml"),
            "[[content]]\nfolder = \"0000\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("0000/romfs/shader")).unwrap();
        std::fs::write(dir.path().join(path), &bytes).unwrap();
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(p.shader_files(), [path]);
        let read = p.shader_bytes(path).unwrap();
        let program = crate::shader::programs(&read)[0];
        assert_eq!(program.words, 1);
        assert!(!p.save_shader(path, &read).unwrap());
        let mut changed = read.clone();
        let text = crate::shader::listing(&read, &program).replace("end", "nop");
        crate::shader::write_listing(&mut changed, &program, &text).unwrap();
        assert!(p.save_shader(path, &changed).unwrap());
        assert_eq!(p.shader_bytes(path).unwrap(), changed);
        assert!(p.restore(path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), bytes);
        assert!(p.shader_bytes("../a.shbin").is_err());
        assert!(p.shader_bytes("0000/exefs/a.shbin").is_err());
    }

    #[test]
    fn a_cgfx_of_no_model_is_a_support_file_whatever_its_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("citrus.toml"),
            "[[content]]\nfolder = \"0000\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("0000/romfs/shaders")).unwrap();
        // a CGFX with an empty data block: no model, nothing else either
        let mut bare = b"CGFX\xff\xfe\x14\x00".to_vec();
        bare.extend(0x0500_0000u32.to_le_bytes());
        bare.extend(0u32.to_le_bytes());
        bare.extend(1u32.to_le_bytes());
        bare.extend(b"DATA");
        bare.extend(0x88u32.to_le_bytes());
        bare.resize(0x14 + 0x88, 0);
        let len = bare.len() as u32;
        bare[0xC..0x10].copy_from_slice(&len.to_le_bytes());
        std::fs::write(dir.path().join("0000/romfs/shaders/a.bcsdr"), &bare).unwrap();
        std::fs::write(dir.path().join("0000/romfs/shaders/m.bcres"), cgfx_model()).unwrap();
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(p.support_files(), ["0000/romfs/shaders/a.bcsdr"]);
        assert_eq!(
            p.support("0000/romfs/shaders/a.bcsdr").unwrap().summary(),
            "nothing read"
        );
        assert_eq!(p.files(), ["0000/romfs/shaders/m.bcres"]);
    }

    const GARC: &str = "0000/romfs/a/0/0/0";

    /// A GARC with a model in entry 0 and, LZ11-packed, a pack holding one in entry 1.
    fn garc_project() -> tempfile::TempDir {
        use citrustool_archive::testing::{garc_bytes, pack_bytes};
        let pack = pack_bytes(b"PK", 0x80, &[b"other", &cgfx_model()]);
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                vec![(0, cgfx_model(), 0)],
                vec![(0, lz11::compress(&pack), 0)],
            ],
        );
        project(&BTreeMap::from([(GARC, garc)]))
    }

    fn changed_model() -> Vec<u8> {
        let mut m = cgfx_model();
        m.extend([0xAB; 8]);
        m
    }

    const NARC: &str = "0000/romfs/n.narc";

    /// A nameless NARC: an unknown file as member 0, a Yaz0-packed SARC as member 1 with a model
    /// and a file of no model in it.
    fn nested_project() -> tempfile::TempDir {
        use citrustool_archive::testing::{narc_bytes, sarc_bytes};
        let sarc = sarc_bytes(
            false,
            0x80,
            &[("m.bcres", &cgfx_model()), ("x.bin", b"plain")],
        );
        let packed = citrustool_archive::yaz0::compress(&sarc);
        let narc = narc_bytes(
            false,
            false,
            4,
            &[("0", b"unknown data".as_slice()), ("1", &packed)],
        );
        project(&BTreeMap::from([(NARC, narc)]))
    }

    #[test]
    fn members_of_one_container_unpack_it_once() {
        let dir = nested_project();
        let p = ModelProject::open(dir.path()).unwrap();
        let path = format!("{NARC}::1::m.bcres");
        for _ in 0..3 {
            assert_eq!(p.model_names(&path).unwrap(), ["thing"]);
        }
        assert!(p.read(&format!("{NARC}::0")).is_err());
        assert_eq!(p.unpacks(), 1, "the top file read once");
        p.save(&path, &changed_model()).unwrap();
        assert_eq!(
            p.read(&path).unwrap(),
            changed_model(),
            "a changed file is read anew"
        );
        assert_eq!(p.unpacks(), 2);
    }

    #[test]
    fn model_lists_cgfx_in_an_lh_packed_sarc_and_an_lh_cgfx() {
        use citrustool_archive::{lh, testing::sarc_bytes};
        // every byte value, so the trees take more than a probe's first 0x40 bytes
        let all: Vec<u8> = (0..=255).collect();
        let sarc = sarc_bytes(false, 0x80, &[("m.bcres", &cgfx_model()), ("x.bin", &all)]);
        let mut cgfx = cgfx_model();
        cgfx.extend(&all);
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a.cx", lh::compress(&sarc)),
            ("0000/romfs/m.cx", lh::compress(&cgfx)),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(p.files(), ["0000/romfs/a.cx::m.bcres", "0000/romfs/m.cx"]);
    }

    #[test]
    fn a_cx_model_is_listed_and_judged_from_its_head_alone() {
        use citrustool_archive::{lh, wrap};
        // a model past the head (stored), within the first MiB: hard to pack
        let mut cgfx = cgfx_model();
        let mut x = 0x2545_f491u32;
        cgfx.extend((0..300_000).map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        }));
        let n = cgfx.len() as u32;
        cgfx[12..16].copy_from_slice(&n.to_le_bytes());
        let stored = lh::compress(&cgfx);
        assert!((stored.len() as u64) < wrap::CHAIN_PROBE);
        let dir = project(&BTreeMap::from([
            ("0000/romfs/m.cx", stored.clone()),
            ("0000/romfs/s.cx", lh::compress(&cgfx_textures_only())),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let (_, before) = wrap::decoded_so_far();
        assert_eq!(p.loose_files(), ["0000/romfs/m.cx"]);
        let support = p.support_files();
        let (_, after) = wrap::decoded_so_far();
        assert_eq!(support, ["0000/romfs/s.cx"]);
        assert!(
            after - before < stored.len() as u64 / 2,
            "{} of {} stored bytes walked",
            after - before,
            stored.len()
        );
    }

    #[test]
    fn model_loose_and_support_read_each_head_once() {
        use citrustool_archive::lh;
        let dir = project(&BTreeMap::from([
            ("0000/romfs/m.cx", lh::compress(&cgfx_model())),
            ("0000/romfs/s.cx", lh::compress(&cgfx_textures_only())),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let before = heads_so_far();
        assert_eq!(p.loose_files(), ["0000/romfs/m.cx"]);
        assert_eq!(p.support_files(), ["0000/romfs/s.cx"]);
        // each file's head is read and unpacked for the first list and kept for the second
        assert_eq!(heads_so_far() - before, 2, "heads read for two files");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_warm_model_listing_takes_the_kept_verdicts() {
        use citrustool_archive::{lh, verdicts, wrap};
        verdicts::trust_fresh_files(true);
        let dir = project(&BTreeMap::from([
            ("0000/romfs/m.cx", lh::compress(&cgfx_model())),
            ("0000/romfs/s.cx", lh::compress(&cgfx_textures_only())),
            ("0000/romfs/x.bin", vec![1, 2, 3]),
        ]));
        let lists = |p: &ModelProject| (p.loose_files(), p.support_files());
        let cold = lists(&ModelProject::open(dir.path()).unwrap());
        let p = ModelProject::open(dir.path()).unwrap();
        let (heads, walks) = (heads_so_far(), wrap::decoded_so_far().0);
        assert_eq!(lists(&p), cold, "warm equals cold");
        assert_eq!(
            (heads_so_far() - heads, wrap::decoded_so_far().0 - walks),
            (0, 0),
            "heads read and stream walks on a warm listing"
        );
        // a write between the listings is seen
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(
            dir.path().join("0000/romfs/m.cx"),
            lh::compress(&cgfx_textures_only()),
        )
        .unwrap();
        let after = lists(&ModelProject::open(dir.path()).unwrap());
        assert!(
            !after.0.contains(&"0000/romfs/m.cx".to_string()),
            "{after:?}"
        );
        assert!(
            after.1.contains(&"0000/romfs/m.cx".to_string()),
            "{after:?}"
        );
        verdicts::trust_fresh_files(false);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_warm_bch_listing_reads_no_head() {
        use citrustool_archive::{testing::sarc_bytes, verdicts, wrap};
        verdicts::trust_fresh_files(true);
        let model = citrustool_h3d::testing::bch_model();
        let sarc = sarc_bytes(false, 0x80, &[("m.bch", &model)]);
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a.bch", model.clone()),
            ("0000/romfs/p_LZ.bin", lz11::compress(&model)),
            ("0000/romfs/s.sarc", sarc),
        ]));
        let cold = ModelProject::open(dir.path()).unwrap().files();
        assert_eq!(cold.len(), 3, "{cold:?}");
        let p = ModelProject::open(dir.path()).unwrap();
        // no head is read and nothing unpacked, so no BCH is parsed (the container probe of a
        // packed file walks its stream as it does for CGFX)
        let (heads, unpacks) = (heads_so_far(), wrap::unpacked_so_far().0);
        assert_eq!(p.files(), cold, "warm equals cold");
        assert_eq!(
            (heads_so_far() - heads, wrap::unpacked_so_far().0 - unpacks),
            (0, 0),
            "heads read and unpacks on a warm listing"
        );
        verdicts::trust_fresh_files(false);
    }

    /// The kept verdicts judge BCH by the gate table of `citrustool-h3d`: a change to the table
    /// changes what lists, so it must come with a bump of [`VERDICT_JUDGE`].
    #[test]
    fn cgfx_textures_sharing_their_data_all_decode() {
        use citrustool_texture::pica::Format;
        // one 256×256 RGBA8 image and 40 more textures made to name its pixels
        let n = 41;
        let names: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
        let specs: Vec<(&str, usize, usize, Format, u32)> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let side = if i == 0 { 256 } else { 8 };
                (name.as_str(), side, side, Format::Rgba8, 1)
            })
            .collect();
        let mut b = citrustool_texture::testing::cgfx_bytes(&specs, &[]);
        let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let txob = 0x9C + 0x1C + 16 * n;
        let big_ptr = txob + 0x40 + 12;
        let pixels = (big_ptr as i64 + i64::from(word(&b, big_ptr) as i32)) as usize;
        for i in 1..n {
            let t = txob + 0x50 * i;
            for k in [0x18, 0x1C] {
                b[t + k..t + k + 4].copy_from_slice(&256u32.to_le_bytes());
            }
            let image = t + 0x40;
            b[image + 8..image + 12].copy_from_slice(&(256u32 * 256 * 4).to_le_bytes());
            let rel = (pixels as i64 - (image + 12) as i64) as i32 as u32;
            b[image + 12..image + 16].copy_from_slice(&rel.to_le_bytes());
        }
        assert!(
            41 * 256 * 256 * 4 > 8 * b.len(),
            "past what a BCH may decode"
        );
        let mut out = Textures::default();
        decode_textures(&b, &names, &mut out);
        assert_eq!(out.map.len(), n, "every CGFX texture decodes as before");
    }

    #[test]
    fn aliased_bch_textures_decode_within_the_budget() {
        for shared_item in [true, false] {
            let b = citrustool_h3d::testing::aliased_textures(512, shared_item);
            let names: Vec<String> = std::iter::once("big".to_string())
                .chain((1..512).map(|i| format!("t{i}")))
                .collect();
            let mut out = Textures::default();
            decode_textures(&b, &names, &mut out);
            let decoded: u64 = out
                .map
                .values()
                .flat_map(|t| &t.levels)
                .map(|l| l.pixels.len() as u64 * 4)
                .sum();
            let budget = h3d::texture::DECODED_PER_BYTE * b.len() as u64;
            assert!(decoded <= budget, "{shared_item}: {decoded} of {budget}");
        }
    }

    #[test]
    fn the_verdict_version_pins_the_bch_gate_table() {
        use h3d::{Slot, Support};
        let mut read = Vec::new();
        for compat in 0..=0xFFu8 {
            for k in 0..16u8 {
                let slot = match k {
                    0 => Slot::Models,
                    1 => Slot::Materials,
                    2 => Slot::Shaders,
                    3 => Slot::Textures,
                    4 => Slot::Luts,
                    n => Slot::Raw(n),
                };
                if h3d::support(compat, slot) == Support::Read {
                    read.push(format!("{compat:02x}:{k}"));
                }
            }
        }
        assert_eq!(
            (VERDICT_JUDGE, read.join(" ").as_str()),
            (
                12,
                "04:0 04:1 04:2 04:3 04:4 04:8 04:9 04:10 07:0 07:1 07:2 07:3 07:4 07:8 07:9 \
                 07:10 08:0 08:1 08:2 08:3 08:4 08:5 08:7 08:8 08:9 08:10 20:0 20:1 20:2 20:3 \
                 20:8 20:9 20:10 21:0 21:1 21:2 21:3 21:4 21:5 21:8 21:9 21:10 22:0 22:1 22:2 \
                 22:3 22:4 22:5 22:7 22:8 22:9 22:10"
            ),
            "the gate table changed: bump VERDICT_JUDGE with it"
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_warm_listing_of_a_container_unpacks_nothing() {
        use citrustool_archive::{lz11, verdicts, wrap};
        verdicts::trust_fresh_files(true);
        // a chain of a model, a packed CGFX that needs more than its short head, and a blob;
        // and one whose members hold no model
        let chain = |parts: &[&[u8]]| {
            let mut b = Vec::new();
            for p in parts {
                b.extend(lz11::compress(p));
                b.resize(b.len().div_ceil(4) * 4, 0);
            }
            b
        };
        let dir = project(&BTreeMap::from([
            (
                "0000/romfs/g.bin",
                chain(&[&cgfx_model(), &cgfx_textures_only(), b"just some bytes"]),
            ),
            (
                "0000/romfs/n.bin",
                chain(&[b"no model here", b"nor here, nor here"]),
            ),
        ]));
        let cold = ModelProject::open(dir.path()).unwrap().files();
        assert_eq!(cold, ["0000/romfs/g.bin::0"]);
        let p = ModelProject::open(dir.path()).unwrap();
        let (unpacks, decodes) = (wrap::unpacked_so_far().0, wrap::decoded_so_far().0);
        assert_eq!(p.files(), cold, "warm equals cold");
        assert_eq!(
            (
                wrap::unpacked_so_far().0 - unpacks,
                wrap::decoded_so_far().0 - decodes
            ),
            (0, 0),
            "unpacks and stream walks on a warm listing"
        );
        // a change of the file is seen
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(
            dir.path().join("0000/romfs/g.bin"),
            chain(&[b"no model", &cgfx_model()]),
        )
        .unwrap();
        assert_eq!(
            ModelProject::open(dir.path()).unwrap().files(),
            ["0000/romfs/g.bin::1"]
        );
        verdicts::trust_fresh_files(false);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn kept_model_verdicts_hold_facts_not_heads() {
        use citrustool_archive::{lh, verdicts};
        verdicts::trust_fresh_files(true);
        let dir = project(&BTreeMap::from([
            ("0000/romfs/m.cx", lh::compress(&cgfx_model())),
            ("0000/romfs/s.cx", lh::compress(&cgfx_textures_only())),
            ("0000/romfs/p.bcres", cgfx_model()),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let cold = (p.loose_files(), p.support_files());
        let kept = std::fs::read(dir.path().join(verdicts::VERDICTS).join("model.bin")).unwrap();
        assert!(
            !kept.windows(4).any(|w| w == b"CGFX"),
            "a head kept in {} bytes",
            kept.len()
        );
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!((p.loose_files(), p.support_files()), cold);
        verdicts::trust_fresh_files(false);
    }

    #[test]
    fn a_head_written_between_the_lists_is_read_again() {
        use citrustool_archive::lh;
        let dir = project(&BTreeMap::from([(
            "0000/romfs/m.cx",
            lh::compress(&cgfx_model()),
        )]));
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(p.loose_files(), ["0000/romfs/m.cx"]);
        let path = dir.path().join("0000/romfs/m.cx");
        std::fs::write(&path, lh::compress(&cgfx_textures_only())).unwrap();
        assert_eq!(p.support_files(), ["0000/romfs/m.cx"]);
    }

    #[test]
    fn model_lists_cgfx_in_narc_and_sarc() {
        let dir = nested_project();
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(p.files(), [format!("{NARC}::1::m.bcres")]);
    }

    #[test]
    fn model_reads_a_nested_member() {
        let dir = nested_project();
        let p = ModelProject::open(dir.path()).unwrap();
        let path = format!("{NARC}::1::m.bcres");
        assert_eq!(p.model_names(&path).unwrap(), ["thing"]);
        for other in ["::0", "::1::x.bin"] {
            assert!(
                matches!(
                    p.read(&format!("{NARC}{other}")),
                    Err(ModelError::NotModel(_))
                ),
                "{other} holds no model"
            );
        }
    }

    #[test]
    fn model_saves_two_levels_deep() {
        let dir = nested_project();
        let before = std::fs::read(dir.path().join(NARC)).unwrap();
        let p = ModelProject::open(dir.path()).unwrap();
        let path = format!("{NARC}::1::m.bcres");
        p.save(&path, &changed_model()).unwrap();
        assert_eq!(p.read(&path).unwrap(), changed_model());
        let read = |at: &str| citrustool_archive::members::read(dir.path(), at).unwrap();
        assert_eq!(read(&format!("{NARC}::0")), b"unknown data");
        assert_eq!(read(&format!("{NARC}::1::x.bin")), b"plain");
        let kept = dir
            .path()
            .join(citrustool_archive::members::ORIGINALS)
            .join(NARC);
        assert_eq!(
            std::fs::read(kept).unwrap(),
            before,
            "one original, kept whole"
        );
        assert!(p.is_changed(&path));
    }

    #[test]
    fn model_restores_a_nested_member() {
        let dir = nested_project();
        let before = std::fs::read(dir.path().join(NARC)).unwrap();
        let p = ModelProject::open(dir.path()).unwrap();
        let path = format!("{NARC}::1::m.bcres");
        assert!(!p.restore(&path).unwrap(), "nothing kept yet");
        p.save(&path, &changed_model()).unwrap();
        assert!(p.restore(&path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(NARC)).unwrap(), before);
        assert!(!p.is_changed(&path));
    }

    #[test]
    fn a_second_tool_tells_and_restores_a_file_another_tool_kept() {
        let file = "0000/romfs/m.bcres";
        let dir = project(&BTreeMap::from([(file, cgfx_model())]));
        let other = dir.path().join(".citrus/texture/original").join(file);
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, cgfx_model()).unwrap();
        let p = ModelProject::open(dir.path()).unwrap();
        p.save(file, &changed_model()).unwrap();
        assert!(
            !dir.path().join(ORIGINALS).join(file).exists(),
            "one original"
        );
        assert!(p.is_changed(file), "marked changed here too");
        assert!(
            p.restore(file).unwrap(),
            "restored through the other tool's original"
        );
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), cgfx_model());
        assert!(
            !dir.path().join(".citrus/texture/original/0000").exists(),
            "no empty folders"
        );
        assert!(!p.is_changed(file));
    }

    #[test]
    fn loose_files_leave_members_to_the_file_tree() {
        let dir = nested_project();
        let p = ModelProject::open(dir.path()).unwrap();
        assert!(p.loose_files().is_empty());
        assert_eq!(p.files().len(), 1);
    }

    #[test]
    fn model_reads_a_member() {
        let dir = garc_project();
        let p = ModelProject::open(dir.path()).unwrap();
        for at in ["::0000", "::0001::1"] {
            let path = format!("{GARC}{at}");
            assert_eq!(p.model_names(&path).unwrap(), ["thing"], "{at}");
        }
        assert!(p.read(&format!("{GARC}::0001::0")).is_err(), "no model");
        assert!(p.read(&format!("{GARC}::0002")).is_err());
        assert!(p.read("0000/romfs/../x::0000").is_err());
    }

    /// An archive as Pokémon X has one of its Pokémon: a model's pack, its textures, its motions
    /// with a named material animation, then the next model and what is that one's.
    fn pokemon_project() -> tempfile::TempDir {
        use crate::testing::{GfChannel, gf_motion, gf_motions};
        use citrustool_archive::testing::{garc_bytes, pack_bytes};
        use citrustool_h3d::testing::{animated_scene, bch_model, scene};
        let turn = |frames| {
            let mut c = vec![GfChannel::Rest; 7];
            c.extend([GfChannel::Zero, GfChannel::Zero, GfChannel::Turn(1)]);
            c.push(GfChannel::Rest);
            gf_motion(frames, &c)
        };
        let moves = |frames: &[u16]| {
            let motions: Vec<_> = frames.iter().map(|&f| Some(turn(f))).collect();
            gf_motions(&[(0, "root"), (1, "arm")], &motions)
        };
        let mut glow = animated_scene();
        glow.models.clear();
        glow.luts.clear();
        glow.animations.retain(|a| a.name == "glow");
        let glow = scene(0x22, 15, &[], &glow);
        let textures = scene(
            0x22,
            15,
            &[("tex", 8, 8, 0, 1)],
            &citrustool_h3d::testing::Scene::default(),
        );
        let model = pack_bytes(b"PC", 4, &[&bch_model()]);
        let entries: Vec<Vec<u8>> = vec![
            model.clone(),
            // the second with a model left over
            pack_bytes(b"PT", 4, &[&textures, &bch_model()]),
            pack_bytes(b"PB", 4, &[&moves(&[12, 9]), b"", b"", &glow, b"", b"snd"]),
            model,
            pack_bytes(b"PB", 4, &[&moves(&[5])]),
        ];
        let entries: Vec<_> = entries.into_iter().map(|b| vec![(0, b, 0)]).collect();
        project(&BTreeMap::from([(GARC, garc_bytes(0x0400, 4, &entries))]))
    }

    #[test]
    fn what_lies_with_a_model_in_its_archive_belongs_to_it() {
        use citrustool_archive::testing::{garc_bytes, narc_bytes, sarc_bytes};
        let (animated, still) = (testing::cgfx_animated(), cgfx_model());
        let (lit, textures) = (testing::cgfx_lit(), cgfx_textures_only());
        let inner = sarc_bytes(false, 0x80, &[("lit.bcres", &lit)]);
        let files: [(&str, &[u8]); 4] = [
            ("animated.bcres", &animated),
            ("inner.sarc", &inner),
            ("still.bcres", &still),
            ("textures.bcres", &textures),
        ];
        const FILE: &str = "0000/romfs/a/pack.narc";
        let dir = project(&BTreeMap::from([
            (FILE, narc_bytes(false, true, 0x80, &files)),
            ("0000/romfs/loose.bcres", cgfx_model()),
            (
                GARC,
                garc_bytes(
                    0x0400,
                    4,
                    &[vec![(0, animated.clone(), 0)], vec![(0, still.clone(), 0)]],
                ),
            ),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let index = AnimationIndex::default();
        let offered = |path: &str| {
            let near = p.animations_near(path);
            let model = p.models(path).unwrap().remove(0);
            let list = index.for_model(&model, path, &near);
            let said: Vec<String> = (list.iter())
                .map(|a| format!("{}@{}", a.name, a.file.rsplit("::").next().unwrap()))
                .collect();
            (said, near)
        };
        // its own file's are all there, those of a file beside it as far as they suit
        let (own, _) = offered(&format!("{FILE}::animated.bcres"));
        assert_eq!(own.len(), 3, "{own:?}");
        let still = format!("{FILE}::still.bcres");
        let (beside, near) = offered(&still);
        assert_eq!(beside, ["shine@animated.bcres", "wave@animated.bcres"]);
        // lights, cameras and fogs of a file deeper in the archive
        let lit = format!("{FILE}::inner.sarc::lit.bcres");
        assert_eq!(index.fogs(&still, &near)[0].file, lit);
        assert_eq!(index.light_sets(&still, &near)[0].file, lit);
        assert_eq!(index.cameras(&still, &near)[0].file, lit);
        // textures too, without the project's index
        let mut model = p.models(&still).unwrap().remove(0);
        let name = texture_names(&textures).remove(0);
        model.materials[0].maps[0].as_mut().unwrap().texture = name.clone();
        assert!(
            near.texture_files(&name)
                .contains(&format!("{FILE}::textures.bcres"))
        );
        let found = p.textures(&still, &[&model], None).unwrap();
        assert!(found.map.contains_key(&name));
        // a loose model gets nothing from the archive, one in a numbered archive its own only
        assert!(offered("0000/romfs/loose.bcres").0.is_empty());
        assert_eq!(offered(&format!("{GARC}::0000")).0.len(), 3);
        assert!(offered(&format!("{GARC}::0001")).0.is_empty());
        // of an archive with more than is looked through, each model has its own file's all the same
        let mut p = ModelProject::open(dir.path()).unwrap();
        p.around_limit = 0;
        let offered = |path: &str| {
            let near = p.animations_near(path);
            index
                .for_model(&p.models(path).unwrap()[0], path, &near)
                .len()
        };
        assert_eq!(offered(&still), 0);
        assert_eq!(offered(&format!("{FILE}::animated.bcres")), 3);
        assert_eq!(offered(&still), 2, "what is there is kept");
        assert!(p.animations_near(&still).note().is_some());
        // a changed archive is looked through again
        let one: [(&str, &[u8]); 1] = [("still.bcres", files[2].1)];
        std::fs::write(dir.path().join(FILE), narc_bytes(false, true, 0x80, &one)).unwrap();
        assert_eq!(offered(&still), 0);
    }

    #[test]
    fn a_packed_archive_offers_the_same_each_time() {
        use citrustool_archive::testing::narc_bytes;
        // two files of 600 KiB, of which one fits; packed they take little
        let mut large = testing::cgfx_animated();
        large.resize(600 << 10, 0);
        let packed = lz11::compress(&large);
        let still = cgfx_model();
        let files: [(&str, &[u8]); 3] = [
            ("a.bcres", &packed),
            ("b.bcres", &packed),
            ("still.bcres", &still),
        ];
        let dir = project(&BTreeMap::from([(
            "0000/romfs/a/pack.narc",
            narc_bytes(false, true, 0x80, &files),
        )]));
        let offered = || {
            let mut p = ModelProject::open(dir.path()).unwrap();
            p.around_limit = 1 << 20;
            let near = p.animations_near("0000/romfs/a/pack.narc::still.bcres");
            assert!(near.note().is_some());
            near.around.animations.list.len()
        };
        // unpacked on the first walk, from the walk cache on the second
        assert_eq!((offered(), offered()), (3, 3));
    }

    #[test]
    fn the_very_table_comes_before_one_of_another_set() {
        use citrustool_archive::testing::narc_bytes;
        let model = cgfx_model();
        // the same table in a set of another name, with another first value
        let mut exact = model.clone();
        let names: Vec<usize> = (exact.windows(7).enumerate())
            .filter(|(_, w)| *w == b"Lut_set")
            .map(|(i, _)| i)
            .collect();
        for at in names {
            exact[at..at + 7].copy_from_slice(b"Lut_alt");
        }
        // its second value, after the header of the command that loads them
        let load = 0x0FFF_01C8u32.to_le_bytes();
        let at = exact.windows(4).position(|w| w == load).unwrap() + 4;
        exact[at] ^= 0xFF;
        let table = |b: &[u8]| luts_of(b).unwrap().remove(0).1;
        assert_ne!(table(&exact), table(&model));
        const FILE: &str = "0000/romfs/a/pack.narc";
        let dir = project(&BTreeMap::from([
            (
                FILE,
                narc_bytes(false, true, 0x80, &[("m.bcres", &model[..])]),
            ),
            ("0000/romfs/a/tables.bcres", exact.clone()),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let path = format!("{FILE}::m.bcres");
        let mut m = p.models(&path).unwrap().remove(0);
        let wanted = "Lut_alt/glow";
        let asks = m.materials[0].tables.distribution0.as_mut().unwrap();
        asks.key = wanted.into();
        let index = p.texture_index();
        let found = |index| p.textures(&path, &[&m], index).unwrap().luts[wanted].clone();
        assert_eq!(found(Some(&index)), table(&exact));
        assert_eq!(found(None), table(&model), "without it the archive's own");
    }

    #[test]
    fn what_a_pack_holds_of_its_model_is_listed_once() {
        use citrustool_archive::testing::{garc_bytes, pack_bytes};
        use citrustool_h3d::testing::{animated_scene, scene};
        let both = scene(0x22, 15, &[], &animated_scene());
        let pack = pack_bytes(b"PC", 4, &[&both]);
        let entries = [vec![(0, pack, 0)]];
        let dir = project(&BTreeMap::from([(GARC, garc_bytes(0x0400, 4, &entries))]));
        let p = ModelProject::open(dir.path()).unwrap();
        let path = format!("{GARC}::0000::0");
        let near = p.animations_near(&path);
        let model = p.models(&path).unwrap().remove(0);
        let list = AnimationIndex::default().for_model(&model, &path, &near);
        let mut names: Vec<&str> = list.iter().map(|a| a.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["blink", "glow", "wave"]);
        assert!(list.iter().all(|a| a.file == path));
    }

    #[test]
    fn what_follows_a_pokemons_model_is_its_own() {
        let dir = pokemon_project();
        let p = ModelProject::open(dir.path()).unwrap();
        let path = format!("{GARC}::0000::0");
        let near = p.animations_near(&path);
        let said: Vec<(&str, &str, f32)> = (near.sure)
            .iter()
            .map(|a| {
                (
                    a.file.rsplit("::").next().unwrap(),
                    a.name.as_str(),
                    a.frames,
                )
            })
            .collect();
        // the next model's motion of 5 frames is not among them
        assert_eq!(
            said,
            [("0002", "glow", 12.0), ("0002", "Motion 2", 9.0)],
            "the first motion and its material animation play as one"
        );
        assert_eq!(near.sure[0].kinds, [Kind::Skeletal, Kind::Material]);
        // its curves lie in a file of the pack, not in the pack: none is offered to be changed
        let glow = p.animations(&near.sure[0].file, "glow").unwrap();
        let glow = glow.iter().find(|a| a.kind == Kind::Material).unwrap();
        let crate::anim::Value::Numbers(curves) = &glow.elements[0].value else {
            panic!("{glow:?}")
        };
        assert!(curves.iter().flatten().all(|c| c.origin.is_none()));
        let second = p.animations_near(&format!("{GARC}::0003::0"));
        assert_eq!(second.sure.len(), 1);
        assert_eq!(second.sure[0].frames, 5.0);
        // both parts play under the name, and the model's texture comes from the entry between
        let model = p.models(&path).unwrap().remove(0);
        let glow = p.animations(&near.sure[0].file, "glow").unwrap();
        assert_eq!(glow.len(), 2);
        let clips: Vec<&Animation> = glow.iter().collect();
        let posed = pose::apply(&model, &clips, 3.0);
        let arm = posed.bones.iter().find(|b| b.name == "arm").unwrap();
        assert_eq!(arm.rotation[2], std::f32::consts::FRAC_PI_2);
        let textures = p.textures(&path, &[&model], None).unwrap();
        assert!(textures.map.contains_key("tex"));
        // offered for the model, those beside it first
        let index = p.animation_index();
        let list = index.for_model(&model, &path, &near);
        let names: Vec<&str> = list.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["glow", "Motion 2"]);
        // the motions' own file names them by their slots
        let support = p.support(&format!("{GARC}::0002::0")).unwrap();
        assert_eq!(support.animations, ["Motion 1", "Motion 2"]);
        assert!(p.support(&format!("{GARC}::0002::5")).is_err());
        // a loose model has nothing beside it
        let loose = p.animations_near("0000/romfs/m.bch");
        assert!(loose.sure.is_empty() && loose.around.animations.is_empty());
    }

    #[test]
    fn model_saves_a_member_and_the_archive_rebuilds() {
        let dir = garc_project();
        let before = std::fs::read(dir.path().join(GARC)).unwrap();
        let p = ModelProject::open(dir.path()).unwrap();
        let path = format!("{GARC}::0001::1");
        p.save(&path, &changed_model()).unwrap();
        assert_eq!(
            p.read(&path).unwrap()[..changed_model().len()],
            changed_model()
        );
        assert_eq!(p.read(&format!("{GARC}::0000")).unwrap(), cgfx_model());
        assert_eq!(
            std::fs::read(
                dir.path()
                    .join(citrustool_archive::members::ORIGINALS)
                    .join(GARC)
            )
            .unwrap(),
            before
        );
        p.save_shader(&format!("{GARC}::0000"), &changed_model())
            .unwrap();
        assert_eq!(p.read(&format!("{GARC}::0000")).unwrap(), changed_model());
    }

    /// The model with its first shape reaching further, as an import leaves it.
    fn wider_model() -> Vec<u8> {
        let model = cgfx_model();
        let was = div::of_model(&model).unwrap();
        let far = was[0].boxes[0][2].to_le_bytes();
        (0..model.len() - 4)
            .filter(|&at| model[at..at + 4] == far)
            .find_map(|at| {
                let mut wider = model.clone();
                wider[at..at + 4].copy_from_slice(&50.0f32.to_le_bytes());
                let now = div::of_model(&wider).ok()?;
                (now[0].boxes[0][2] == 50.0).then_some(wider)
            })
            .expect("a vertex at the edge")
    }

    /// The course of Mario Kart 7 has its `.div` follow the model, and only its own.
    #[test]
    fn a_div_follows_its_model_and_goes_back_with_it() {
        use citrustool_archive::testing::sarc_bytes;
        let own = div::write(&div::of_model(&cgfx_model()).unwrap());
        let mut other = div::read(&own).unwrap();
        other[0].boxes[0][0] -= 1.0;
        let sarc = sarc_bytes(
            false,
            0x80,
            &[
                ("a.div", &div::write(&other)[..]),
                ("c.bcmdl", &cgfx_model()),
                ("c.div", &own),
                ("t.txt", b"text"),
            ],
        );
        const SARC: &str = "0000/romfs/Course/c.szs";
        let packed = citrustool_archive::yaz0::compress(&sarc);
        let dir = project(&BTreeMap::from([(SARC, packed.clone())]));
        let p = ModelProject::open(dir.path()).unwrap();
        let at = |m: &str| format!("{SARC}::{m}");
        let bytes = |m: &str| members::read(dir.path(), &at(m)).unwrap();
        // a change that moves nothing leaves it alone
        assert_eq!(p.save(&at("c.bcmdl"), &changed_model()).unwrap(), None);
        assert_eq!(bytes("c.div"), own);
        for _ in 0..2 {
            let wide = wider_model();
            assert_eq!(p.save(&at("c.bcmdl"), &wide).unwrap(), Some(at("c.div")));
            assert_eq!(bytes("c.bcmdl"), wide);
            assert_eq!(bytes("c.div"), div::write(&div::of_model(&wide).unwrap()));
            assert_eq!(bytes("a.div"), div::write(&other));
            // moved back by hand, or by its original
            assert_eq!(
                p.save(&at("c.bcmdl"), &cgfx_model()).unwrap(),
                Some(at("c.div"))
            );
            assert_eq!(bytes("c.div"), own);
        }
        p.save(&at("c.bcmdl"), &wider_model()).unwrap();
        assert!(p.restore(&at("c.bcmdl")).unwrap());
        assert_eq!(std::fs::read(dir.path().join(SARC)).unwrap(), packed);
        assert!(!p.is_changed(&at("c.bcmdl")));
        // the `.div` alone still changed, or no longer one: it goes back all the same
        for broken in [div::write(&other), b"gone".to_vec()] {
            p.save(&at("c.bcmdl"), &wider_model()).unwrap();
            members::write(dir.path(), &at("c.div"), &broken).unwrap();
            members::write(dir.path(), &at("c.bcmdl"), &cgfx_model()).unwrap();
            assert_eq!(
                goes_back_with(dir.path(), &at("c.bcmdl")),
                [at("c.div")],
                "for every tool"
            );
            assert!(goes_back_with(dir.path(), &at("t.txt")).is_empty());
            assert!(p.restore(&at("c.bcmdl")).unwrap());
            assert_eq!(std::fs::read(dir.path().join(SARC)).unwrap(), packed);
        }
        assert!(goes_back_with(dir.path(), &at("c.bcmdl")).is_empty());
    }

    #[test]
    fn model_restores_a_member() {
        let dir = garc_project();
        let before = std::fs::read(dir.path().join(GARC)).unwrap();
        let p = ModelProject::open(dir.path()).unwrap();
        let path = format!("{GARC}::0001::1");
        assert!(!p.restore(&path).unwrap());
        p.save(&path, &changed_model()).unwrap();
        assert!(p.restore(&path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(GARC)).unwrap(), before);
        assert!(
            !dir.path()
                .join(citrustool_archive::members::ORIGINALS)
                .join(GARC)
                .exists()
        );
    }

    #[test]
    fn model_tells_a_changed_member_and_refuses_members_outside_the_romfs() {
        let dir = garc_project();
        let p = ModelProject::open(dir.path()).unwrap();
        let path = format!("{GARC}::0000");
        assert!(!p.is_changed(&path));
        p.save(&path, &changed_model()).unwrap();
        assert!(p.is_changed(&path));
        assert!(!p.is_changed(&format!("{GARC}::0001::1")));
        assert!(p.is_changed(GARC));
        // the same archive outside the RomFS is no model file of the project
        let outside = "0000/exefs/a";
        std::fs::create_dir_all(dir.path().join("0000/exefs")).unwrap();
        std::fs::copy(dir.path().join(GARC), dir.path().join(outside)).unwrap();
        assert!(p.shader_bytes(&format!("{outside}::0000")).is_err());
        assert!(
            p.save_shader(&format!("{outside}::0000"), b"DVLBxxxx")
                .is_err()
        );
    }

    #[test]
    fn cgfx_as_bcmdl_opens_in_model() {
        let lz10 = citrustool_archive::lz10::compress(&cgfx_model());
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a/thing.bcmdl", cgfx_model()),
            ("0000/romfs/b/thing.cmp", lz10.clone()),
            ("0000/romfs/b/other.bin", vec![0x10; 32]),
            ("0000/romfs/b/more.bin", vec![0x11; 32]),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        for raw in ["0000/romfs/b/other.bin", "0000/romfs/b/more.bin"] {
            let full = dir.path().join(raw);
            assert!(!path_may_hold(&full, "other.bin"), "{raw}");
        }
        assert!(p.support_files().is_empty());
        assert!(p.cgfx_with_shaders().is_empty());
        assert_eq!(
            p.files(),
            ["0000/romfs/a/thing.bcmdl", "0000/romfs/b/thing.cmp"]
        );
        for path in p.files() {
            assert_eq!(p.model_names(&path).unwrap(), ["thing"], "{path}");
        }
        // written back with the codec it had; the same model leaves the bytes alone
        let path = "0000/romfs/b/thing.cmp";
        let cgfx = p.read(path).unwrap();
        p.save(path, &cgfx).unwrap();
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), lz10);
        let mut changed = cgfx.clone();
        changed.extend([0u8; 16]);
        p.save(path, &changed).unwrap();
        let now = std::fs::read(dir.path().join(path)).unwrap();
        assert_eq!(
            citrustool_archive::wrap::detect(&now),
            Some(citrustool_archive::wrap::Wrap::Lz10)
        );
        assert_eq!(p.read(path).unwrap(), changed);
    }

    /// A diffuse edit of the BCH fixture's material.
    fn bch_diffuse(plain: &[u8]) -> Vec<u8> {
        use crate::patch::{ColorEdit, ColorSlot, Edits};
        let e = Edits {
            colors: vec![ColorEdit {
                material: "skin".into(),
                slot: ColorSlot::Diffuse,
                rgba: [1.0, 0.0, 0.0, 1.0],
            }],
            ..Edits::default()
        };
        crate::bch_write::edit(plain, "thing", &e).unwrap()
    }

    /// `plain` grown as a mesh import grows a 0x22 BCH (survey §12.6).
    fn bch_grown(plain: &[u8]) -> Vec<u8> {
        let mut patch = citrustool_h3d::BchPatch::new(plain).unwrap();
        let at = patch.grow_data(10, 4).unwrap();
        let data = citrustool_h3d::Bch::parse(patch.bytes())
            .unwrap()
            .span(citrustool_h3d::Section::Data)
            .offset as usize;
        patch.put(data + at as usize, &[0xA5; 10]).unwrap();
        patch.finish().unwrap()
    }

    #[test]
    fn a_bch_edit_saves_with_its_tail_and_restores() {
        bch_saves_with_its_tail_and_restores(bch_diffuse);
    }

    #[test]
    fn a_grown_bch_saves_with_its_tail_and_restores() {
        bch_saves_with_its_tail_and_restores(bch_grown);
    }

    fn bch_saves_with_its_tail_and_restores(change: fn(&[u8]) -> Vec<u8>) {
        use citrustool_archive::members;
        use citrustool_archive::testing::narc_bytes;
        let plain = citrustool_h3d::testing::bch_model();
        let mut tailed = plain.clone();
        tailed.extend([0x3Cu8; 40]);
        let packed = lz11::compress(&tailed);
        let camelot = citrustool_archive::camelot::compress(&tailed).unwrap();
        let inner = narc_bytes(
            false,
            false,
            4,
            &[("a", b"sibling".as_slice()), ("b", &camelot)],
        );
        let outer = narc_bytes(
            false,
            false,
            4,
            &[("x", b"other".as_slice()), ("y", &inner)],
        );
        let files = [
            ("0000/romfs/a/plain.bch", tailed.clone(), None),
            ("0000/romfs/a/packed.bin", packed, None),
            (
                "0000/romfs/a/one.narc",
                inner.clone(),
                Some("0000/romfs/a/one.narc::1"),
            ),
            (
                "0000/romfs/a/two.narc",
                outer,
                Some("0000/romfs/a/two.narc::1::1"),
            ),
        ];
        for (file, bytes, member) in files {
            let dir = project(&BTreeMap::from([(file, bytes.clone())]));
            let root = dir.path();
            let p = ModelProject::open(root).unwrap();
            let path = member.unwrap_or(file);
            let now = p.read(path).unwrap();
            assert_eq!(now, plain, "{path}: read by its extent");
            let new = change(&now);
            p.save(path, &new).unwrap();
            let again = ModelProject::open(root).unwrap();
            assert_eq!(again.read(path).unwrap(), new, "{path}");
            // the whole plain file: the tail stays after the changed extent
            let whole = match member {
                Some(m) => members::read(root, m).unwrap(),
                None => std::fs::read(root.join(file)).unwrap(),
            };
            let whole = if whole.starts_with(b"BCH") {
                whole
            } else {
                lz11::decompress(&whole).unwrap()
            };
            assert_eq!(
                whole.len(),
                tailed.len() + new.len() - plain.len(),
                "{path}"
            );
            assert_eq!(&whole[..new.len()], &new[..], "{path}");
            assert_eq!(&whole[new.len()..], &tailed[plain.len()..], "{path}: tail");
            if member.is_some() {
                let sibling = format!("{}::0", path.rsplit_once("::").unwrap().0);
                assert_eq!(members::read(root, &sibling).unwrap(), b"sibling", "{path}");
            }
            assert!(again.restore(path).unwrap(), "{path}");
            assert_eq!(std::fs::read(root.join(file)).unwrap(), bytes, "{path}");
        }
    }
    /// The first image of the BCH at `path`, made white by the texture tool.
    fn bch_white(root: &Path, path: &str) {
        use citrustool_texture::project::TextureProject;
        let t = TextureProject::open(root).unwrap();
        let (entry, mut image) = t.images(path).unwrap().remove(0);
        image.pixels.iter_mut().for_each(|px| *px = [255; 4]);
        t.replace(path, &[(entry, image)]).unwrap();
    }

    #[test]
    fn three_saves_then_restore_give_the_original() {
        use citrustool_archive::members;
        use citrustool_archive::testing::narc_bytes;
        let plain = citrustool_h3d::testing::bch_model();
        let mut tailed = plain.clone();
        tailed.extend([0x3Cu8; 40]);
        let narc = narc_bytes(
            false,
            false,
            4,
            &[("a", b"sibling".as_slice()), ("b", &tailed)],
        );
        let files = [
            ("0000/romfs/a/plain.bch", tailed.clone(), None),
            (
                "0000/romfs/a/one.narc",
                narc.clone(),
                Some("0000/romfs/a/one.narc::1"),
            ),
        ];
        for (file, bytes, member) in files {
            let dir = project(&BTreeMap::from([(file, bytes.clone())]));
            let root = dir.path();
            let path = member.unwrap_or(file);
            let p = ModelProject::open(root).unwrap();
            // 1: a colour, 2: a grown mesh buffer, 3: a texture
            let first = bch_diffuse(&p.read(path).unwrap());
            p.save(path, &first).unwrap();
            let second = bch_grown(&p.read(path).unwrap());
            assert!(second.len() > first.len());
            p.save(path, &second).unwrap();
            bch_white(root, path);
            let now = ModelProject::open(root).unwrap();
            assert!(now.is_changed(path), "{path}");
            let read = now.read(path).unwrap();
            assert_eq!(
                read.len(),
                second.len(),
                "{path}: the texture keeps the size"
            );
            assert_ne!(read, second, "{path}: the texture changed");
            // one restore undoes all three
            assert!(now.restore(path).unwrap(), "{path}");
            let back = match member {
                Some(m) => members::read(root, m).unwrap(),
                None => std::fs::read(root.join(file)).unwrap(),
            };
            assert_eq!(back, tailed, "{path}");
            if member.is_some() {
                assert_eq!(
                    std::fs::read(root.join(file)).unwrap(),
                    bytes,
                    "{path}: the archive"
                );
            }
            assert!(!now.is_changed(path), "{path}");
            assert!(!now.restore(path).unwrap(), "{path}");
        }
    }

    #[test]
    fn a_file_packed_when_read_and_plain_now_is_changed_not_a_format_error() {
        let plain = citrustool_h3d::testing::bch_model();
        let packed = lz11::compress(&plain);
        let dir = project(&BTreeMap::from([("0000/romfs/a/p.bin", packed)]));
        let p = ModelProject::open(dir.path()).unwrap();
        let path = "0000/romfs/a/p.bin";
        let read = p.read(path).unwrap();
        assert_eq!(read, plain);
        // something else made the file plain between the read and the save
        std::fs::write(dir.path().join(path), cgfx_model()).unwrap();
        let err = p.save_bch(path, &read, &bch_diffuse(&read)).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("changed since it was read"), "{text}");
        assert!(!text.contains("LZ11"), "{text}");
    }

    #[test]
    fn a_texture_save_then_a_mesh_growth_restore_from_either_tool() {
        use citrustool_archive::members;
        use citrustool_archive::testing::narc_bytes;
        use citrustool_texture::project::TextureProject;
        let plain = citrustool_h3d::testing::bch_model();
        let mut tailed = plain.clone();
        tailed.extend([0x3Cu8; 40]);
        let narc = narc_bytes(
            false,
            false,
            4,
            &[("a", b"sibling".as_slice()), ("b", &tailed)],
        );
        let files = [
            ("0000/romfs/a/plain.bch", tailed.clone(), None),
            (
                "0000/romfs/a/one.narc",
                narc,
                Some("0000/romfs/a/one.narc::1"),
            ),
        ];
        for by_texture in [false, true] {
            for (file, bytes, member) in &files {
                let dir = project(&BTreeMap::from([(*file, bytes.clone())]));
                let root = dir.path();
                let path = member.unwrap_or(file);
                let tag = format!(
                    "{path} (restore by {})",
                    if by_texture { "texture" } else { "model" }
                );
                // 1: a texture, 2: a grown mesh buffer
                bch_white(root, path);
                let p = ModelProject::open(root).unwrap();
                let grown = bch_grown(&p.read(path).unwrap());
                p.save(path, &grown).unwrap();
                assert!(ModelProject::open(root).unwrap().is_changed(path), "{tag}");
                let restored = if by_texture {
                    TextureProject::open(root).unwrap().restore(path).unwrap()
                } else {
                    ModelProject::open(root).unwrap().restore(path).unwrap()
                };
                assert!(restored, "{tag}");
                let back = match member {
                    Some(m) => members::read(root, m).unwrap(),
                    None => std::fs::read(root.join(file)).unwrap(),
                };
                assert_eq!(back, tailed, "{tag}");
                assert_eq!(
                    std::fs::read(root.join(file)).unwrap(),
                    if member.is_some() {
                        bytes.clone()
                    } else {
                        tailed.clone()
                    },
                    "{tag}: the file"
                );
                assert!(!ModelProject::open(root).unwrap().is_changed(path), "{tag}");
            }
        }
    }

    #[test]
    fn shaders_of_a_bch_stay_read_only() {
        let lit = citrustool_h3d::testing::bch_lit();
        let dir = project(&BTreeMap::from([("0000/romfs/a/l.bch", lit.clone())]));
        let p = ModelProject::open(dir.path()).unwrap();
        let path = "0000/romfs/a/l.bch";
        let err = p.shader_bytes(path).unwrap_err();
        assert!(
            err.to_string()
                .contains("a BCH's shaders are read-only for now"),
            "{err}"
        );
        let err = p.save_shader(path, &lit).unwrap_err();
        assert!(
            err.to_string()
                .contains("a BCH's shaders are read-only for now"),
            "{err}"
        );
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), lit);
    }
}

#[cfg(test)]
mod kcl_tests {
    use super::*;
    use crate::testing::kcl_bytes;

    #[test]
    fn collision_lists_and_reads_and_is_not_written() {
        let ground = kcl_bytes(true);
        let sarc = citrustool_archive::testing::sarc_bytes(
            false,
            0x80,
            &[("course.kcl", &ground[..]), ("other.bin", b"plain bytes")],
        );
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("0000/romfs")).unwrap();
        std::fs::write(root.join("citrus.toml"), "[[content]]\nfolder = \"0000\"\n").unwrap();
        std::fs::write(root.join("0000/romfs/Boo.kcl"), &ground).unwrap();
        std::fs::write(root.join("0000/romfs/race.szs"), &sarc).unwrap();
        let project = ModelProject::open(root).unwrap();
        let paths = ["0000/romfs/Boo.kcl", "0000/romfs/race.szs::course.kcl"];
        // read, then from the kept verdicts
        for _ in 0..2 {
            assert_eq!(project.files(), paths);
            assert!(project.support_files().is_empty());
        }
        for (path, name) in paths.into_iter().zip(["Boo", "course"]) {
            assert_eq!(project.model_names(path).unwrap(), [name]);
            let models = project.models(path).unwrap();
            assert_eq!(models[0].name, name);
            assert_eq!(models[0].meshes.len(), 3);
            assert!(project.unread(path).unwrap().is_empty());
            let why = project.save(path, b"CGFX").unwrap_err().to_string();
            assert_eq!(why, kcl::ONLY_READ);
        }
        // nor does a model become one
        let bytes = project.read(paths[0]).unwrap();
        assert!(animations_of(&bytes).unwrap().is_empty());
        assert!(luts_of(&bytes).unwrap().is_empty() && lights_of(&bytes).unwrap().is_empty());
        assert_eq!(shaders_of(&bytes), 0);
        assert_eq!(crate::inspect::sections(&bytes)[3].count, Some(4));
        assert!(root.join("0000/romfs/Boo.kcl").metadata().unwrap().len() == ground.len() as u64);
        assert!(!root.join(ORIGINALS).exists());
    }

    #[test]
    fn the_table_beside_a_collision_file_is_found() {
        let ground = kcl_bytes(false);
        let table = crate::testing::pa_bytes(&[3; 300]);
        let files = [("a.kcl", &ground[..]), ("a.pa", &table[..])];
        let sarc = citrustool_archive::testing::sarc_bytes(false, 0x80, &files);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("0000/romfs")).unwrap();
        std::fs::write(root.join("citrus.toml"), "[[content]]\nfolder = \"0000\"\n").unwrap();
        for (name, b) in files {
            std::fs::write(root.join("0000/romfs").join(name), b).unwrap();
        }
        std::fs::write(root.join("0000/romfs/race.szs"), &sarc).unwrap();
        let project = ModelProject::open(root).unwrap();
        for path in ["0000/romfs/a.kcl", "0000/romfs/race.szs::a.kcl"] {
            let model = project.models(path).unwrap().remove(0);
            assert_eq!(model.meshes[0].name, "sound 3");
        }
        std::fs::remove_file(root.join("0000/romfs/a.pa")).unwrap();
        let model = project.models("0000/romfs/a.kcl").unwrap().remove(0);
        assert_eq!(model.meshes[0].name, "Ground");
        assert_eq!(super::ground("0000/romfs/a/0/1::0007::2"), "Collision 2");
    }

    #[test]
    fn collision_exports_with_a_material_per_surface() {
        let model = kcl::read(&kcl_bytes(true)).unwrap().model(None);
        let out = tempfile::tempdir().unwrap();
        let options = Options::default();
        let report = export(&model, &Textures::default(), &options, &[], out.path()).unwrap();
        let text = std::fs::read(&report.written[0]).unwrap();
        let text = String::from_utf8_lossy(&text);
        assert!(text.contains("Ground_0x0100") || text.contains("Ground 0x0100"));
        assert!(text.contains("baseColorFactor"));
    }
}
