//! BCH models in the neutral form, read through `citrustool-h3d` to the layouts of
//! the BCH structure survey (survey B), in the compat values its gate
//! table reads ([`h3d::support`]); 0x04's material colours are not read yet and take the
//! display's (white diffuse and ambient). The functions mirror their
//! [`crate::cgfx`] namesakes, so the renderer, the exports, the project and the front ends take
//! BCH as they take CGFX.
//!
//! - **Vertices** are scaled by the float uniforms the vertex list uploads (W0–W11, written
//!   w, z, y, x): positions × W7 + (W3, W2, W1), normals × W6, colours × W4, texture
//!   coordinates × W11, W10 and W9 (which is 1 in every file with a third set), bone weights
//!   × W8; bone indices are taken as stored.
//! - **Skinning** by the submesh's kind: 0, the whole submesh follows its first palette bone
//!   (positions in model space, as the samples' boxes show); 1, smooth (positions in model
//!   space, weighted bones); 2, rigid (positions in the space of their one bone, moved by its
//!   world matrix; baked without bones where the bone's stored inverse does not undo it).
//! - **Materials** render from the combiner and fragment registers their command list stores.
//!   The constant-colour selector only says which colour a stage's constant follows when a
//!   material animation changes it. The fragment light reads the tables the parameters name and
//!   switch on; they lie in the model's file or in another of the title. What the survey leaves
//!   `raw` or `bounds-only` stays at the neutral default: no vertex light, no billboard.
//! - **Texture coordinates** come from the set the command list names (number 10) and move by the
//!   matrix it holds (numbers 11 to 18), which the tool that wrote the file worked out of the
//!   coordinate's scale, rotation and translation by the formula CGFX files use (every one of
//!   the samples' 294,000 moved coordinates).
//! - **Visibility:** a mesh is shown where its bit of the model's bit set is set (survey
//!   §12.1, proven for 0x22); in the other compat values, and where it names no bit read, it is
//!   shown.

use std::sync::Arc;

use citrustool_h3d::{
    self as h3d, Bch, H3dError, H3dMaterial, H3dMesh, H3dModel, H3dParams, Slot, Support,
    skeleton::UNIT_SCALE,
};

use crate::ModelError;
use crate::anim::{
    Animation, Axes, Baked, Curve, CurveOrigin, Element, Flags, Interpolation, Key, Kind, Repeat,
    Segment, Transform, Value,
};
use crate::cgfx::{self, Lut};
use crate::fog::{Fog, FogKind};
use crate::light::Light;
use crate::render::Camera;
use crate::scene::{
    Billboard, Blend, Bone, Collapsed, Cull, Factor, LightTable, LightTables, MapRole, Mapping,
    Material, Mesh, Model, Stage, TextureMap, Wrap,
};

const WHAT: &str = "BCH";

fn err(e: H3dError) -> ModelError {
    ModelError::format(WHAT, e.to_string())
}

fn bad(why: impl Into<String>) -> ModelError {
    ModelError::format(WHAT, why)
}

/// Whether the file's compat value has its models read; a file without models has none to read
/// in any compat value.
fn gate(bch: &Bch) -> Result<bool, ModelError> {
    let compat = bch.header().compat;
    if h3d::support(compat, Slot::Models) == Support::Read {
        return Ok(true);
    }
    if h3d::head_count(bch.body(), Slot::Models).unwrap_or(0) == 0 {
        return Ok(false);
    }
    Err(err(H3dError::NotReadYet {
        compat,
        slot: Slot::Models,
    }))
}

/// The models of a BCH file that read, and those that do not (by name, with why): one broken
/// model fails only itself.
#[derive(Debug, Clone, Default)]
pub struct BchModels {
    pub models: Vec<Model>,
    pub failed: Vec<(String, String)>,
}

/// What a model that reads holds and is not read or not checked: its materials' colours in
/// 0x04 (bounds-only), which take the display's; skinned positions in 0x08, which take 0x22's
/// rule while the survey proves only their bounds.
fn notes(compat: u8, m: &h3d::H3dModel) -> Vec<String> {
    let mut out = Vec::new();
    if m.materials.iter().any(|x| x.params.is_none()) {
        out.push("materials: not read yet".to_string());
    } else if m
        .materials
        .iter()
        .any(|x| x.params.as_ref().is_some_and(|p| p.colors.is_none()))
    {
        out.push("material colours: not read yet".to_string());
    }
    let skinned = m
        .meshes
        .iter()
        .flat_map(|x| &x.submeshes)
        .any(|s| matches!(s.skinning, 1 | 2));
    if compat == 0x08 && skinned {
        out.push("skinned positions: not checked".to_string());
    }
    out
}

/// The models of a BCH file. An error means the file's model slot cannot be read at all.
pub fn read(bytes: &[u8]) -> Result<BchModels, ModelError> {
    let bch = Bch::parse(bytes).map_err(err)?;
    let mut out = BchModels::default();
    if !gate(&bch)? {
        return Ok(out);
    }
    let names = bch.entries(Slot::Models).map_err(err)?;
    let compat = bch.header().compat;
    for (entry, m) in names.into_iter().zip(h3d::models(&bch).map_err(err)?) {
        let notes = m.as_ref().map_or_else(|_| Vec::new(), |m| notes(compat, m));
        match m.map_err(err).and_then(|m| model(bch.body(), m)) {
            Ok(mut m) => {
                m.notes = notes;
                out.models.push(m)
            }
            Err(e) => out.failed.push((entry.name, e.to_string())),
        }
    }
    Ok(out)
}

/// What of a BCH file does not read, item by item ("light sun", why): models, shaders, lights,
/// fogs, light tables and textures. The other items of each slot still read.
pub fn unread(bytes: &[u8]) -> Result<Vec<(String, String)>, ModelError> {
    fn failed<T>(out: &mut Vec<(String, String)>, what: &str, items: Vec<h3d::Named<T>>) {
        for (name, item) in items {
            if let Err(e) = item {
                out.push((format!("{what} {name}"), e.to_string()));
            }
        }
    }
    let bch = Bch::parse(bytes).map_err(err)?;
    let compat = bch.header().compat;
    let mut out = Vec::new();
    let named = |what: &str, list: Vec<(String, String)>| {
        list.into_iter()
            .map(|(name, why)| (format!("{what} {name}"), why))
            .collect::<Vec<_>>()
    };
    out.extend(named("model", read(bytes)?.failed));
    out.extend(named("shader", read_shaders(bytes)?.failed));
    if slot_read(&bch, Slot::Raw(5))? {
        failed(&mut out, "light", h3d::lights(&bch).map_err(err)?);
    }
    if slot_read(&bch, Slot::Raw(7))? {
        failed(&mut out, "fog", h3d::fogs(&bch).map_err(err)?);
    }
    if h3d::support(compat, Slot::Luts) == Support::Read {
        failed(&mut out, "light table", h3d::luts(&bch).map_err(err)?);
    }
    if h3d::support(compat, Slot::Textures) == Support::Read {
        failed(&mut out, "texture", h3d::textures(&bch).map_err(err)?);
    }
    Ok(out)
}

/// The names of the models in a BCH file that read ([`read`]).
pub fn model_names(bytes: &[u8]) -> Result<Vec<String>, ModelError> {
    Ok(read(bytes)?.models.into_iter().map(|m| m.name).collect())
}

/// Every model in a BCH file that reads ([`read`] says which do not).
pub fn models(bytes: &[u8]) -> Result<Vec<Model>, ModelError> {
    Ok(read(bytes)?.models)
}

/// The light tables of a BCH file, by "item/sampler".
pub fn luts(bytes: &[u8]) -> Result<Vec<(String, Lut)>, ModelError> {
    let bch = Bch::parse(bytes).map_err(err)?;
    let compat = bch.header().compat;
    if h3d::support(compat, Slot::Luts) != Support::Read {
        return Ok(Vec::new());
    }
    // an item that does not read gives no tables; the rest still do
    Ok(h3d::luts(&bch)
        .map_err(err)?
        .into_iter()
        .filter_map(|(_, item)| item.ok())
        .flatten()
        .map(|(key, t)| (key, Lut::of_words(t.absolute, &t.words)))
        .collect())
}

/// Whether the file's compat value has slot `slot` read; a file whose slot is empty has nothing
/// to read in any compat value.
fn slot_read(bch: &Bch, slot: Slot) -> Result<bool, ModelError> {
    let compat = bch.header().compat;
    if h3d::support(compat, slot) == Support::Read {
        return Ok(!bch.header().relocated());
    }
    if h3d::head_count(bch.body(), slot).unwrap_or(0) == 0 {
        return Ok(false);
    }
    Err(err(H3dError::NotReadYet { compat, slot }))
}

/// An RGBA colour word (R in the low byte) as red, green and blue.
fn rgb(c: u32) -> [f32; 3] {
    let [r, g, b, _] = rgba(c);
    [r, g, b]
}

/// The lights a BCH file holds that the viewer can show, by name: the lights of type 9 that
/// are on (byte +41 is not zero), as lights that shine one way. What the code and the samples
/// prove of a light is in `citrustool_h3d::light`: the colour order, the on-flag and the type-9
/// vector (the way the light travels, as the viewer's [`Light::Fragment`] takes it). Lights of
/// the other types (2, 10, 11, and 1 and 6 whose meaning is `raw`) are listed by
/// [`light_names`] and applied to nothing.
pub fn lights(bytes: &[u8]) -> Result<Vec<(String, Light)>, ModelError> {
    let bch = Bch::parse(bytes).map_err(err)?;
    if !slot_read(&bch, Slot::Raw(5))? {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    // a light that does not read shows nothing; the rest still do
    for l in h3d::lights(&bch)
        .map_err(err)?
        .into_iter()
        .filter_map(|(_, l)| l.ok())
    {
        let light = match (l.kind, l.colors.as_slice(), l.direction) {
            (h3d::light::KIND_FIRST_FULL, [_, diffuse, specular0, _], Some(direction))
                if l.on() && direction.iter().all(|v| v.is_finite()) =>
            {
                Some(Light::Fragment {
                    direction,
                    diffuse: rgb(*diffuse),
                    specular: rgb(*specular0),
                })
            }
            _ => None,
        };
        if let Some(light) = light {
            out.push((l.name, light));
        }
    }
    Ok(out)
}

/// Every light of a BCH file by name and type byte, those [`lights`] cannot show included.
pub fn light_names(bytes: &[u8]) -> Result<Vec<(String, u8)>, ModelError> {
    let bch = Bch::parse(bytes).map_err(err)?;
    if !slot_read(&bch, Slot::Raw(5))? {
        return Ok(Vec::new());
    }
    Ok(h3d::lights(&bch)
        .map_err(err)?
        .into_iter()
        .filter_map(|(_, l)| l.ok())
        .map(|l| (l.name, l.kind))
        .collect())
}

/// The cameras of a BCH file: none when its camera slot is empty, "not read yet" when it has
/// cameras, since the survey leaves their slot `raw`.
pub fn cameras(bytes: &[u8]) -> Result<Vec<(String, Camera, f32)>, ModelError> {
    let bch = Bch::parse(bytes).map_err(err)?;
    if h3d::head_count(bch.body(), Slot::Raw(6)).unwrap_or(0) == 0 {
        return Ok(Vec::new());
    }
    Err(err(H3dError::NotReadYet {
        compat: bch.header().compat,
        slot: Slot::Raw(6),
    }))
}

/// The fogs of a BCH file, by name.
pub fn fogs(bytes: &[u8]) -> Result<Vec<(String, Fog)>, ModelError> {
    let bch = Bch::parse(bytes).map_err(err)?;
    if !slot_read(&bch, Slot::Raw(7))? {
        return Ok(Vec::new());
    }
    Ok(h3d::fogs(&bch)
        .map_err(err)?
        .into_iter()
        .filter_map(|(name, f)| Some((name, fog(&f.ok()?)?)))
        .collect())
}

fn fog(f: &h3d::H3dFog) -> Option<Fog> {
    let channel = |i: usize| f32::from(f.color[i]) / 255.0;
    let fog = Fog {
        kind: match f.kind {
            0 => FogKind::Linear,
            1 => FogKind::Exponential,
            2 => FogKind::ExponentialSquared,
            _ => return None,
        },
        color: std::array::from_fn(channel),
        start: f.start,
        end: f.end,
        density: f.density,
    };
    let numbers = [fog.start, fog.end, fog.density];
    numbers.iter().all(|v| v.is_finite()).then_some(fog)
}

/// A shader item of a BCH file with the names its binary holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct H3dShader {
    pub name: String,
    /// The index of its vertex program, and of its geometry program if it has one.
    pub vertex: u16,
    pub geometry: Option<u16>,
    /// The labels of its programs (`main`, `endmain`, …), each once.
    pub programs: Vec<String>,
    /// The uniforms of its programs, each once.
    pub uniforms: Vec<String>,
}

/// The shaders of a BCH file that read, and those that do not (by name, with why): one broken
/// shader fails only itself.
#[derive(Debug, Clone, Default)]
pub struct BchShaders {
    pub shaders: Vec<H3dShader>,
    pub failed: Vec<(String, String)>,
}

/// The shaders of a BCH file. Each item's `DVLB` is read where the item points, bounded by the
/// main section; the file's bytes are not searched for one. An error means the shader slot
/// cannot be read at all.
pub fn read_shaders(bytes: &[u8]) -> Result<BchShaders, ModelError> {
    let bch = Bch::parse(bytes).map_err(err)?;
    let mut out = BchShaders::default();
    if !slot_read(&bch, Slot::Shaders)? {
        return Ok(out);
    }
    for (name, s) in h3d::shaders(&bch).map_err(err)? {
        let s = match s {
            Ok(s) => s,
            Err(e) => {
                out.failed.push((name, e.to_string()));
                continue;
            }
        };
        let names = bch
            .body()
            .get(s.dvlb.clone())
            .and_then(|b| crate::shader::names(b, 0));
        match names {
            Some(names) => out.shaders.push(H3dShader {
                name: s.name,
                vertex: s.vertex,
                geometry: s.geometry,
                programs: names.programs,
                uniforms: names.uniforms,
            }),
            None => out
                .failed
                .push((s.name, "its shader binary cannot be read".into())),
        }
    }
    Ok(out)
}

/// The shaders of a BCH file that read ([`read_shaders`] says which do not).
pub fn shaders(bytes: &[u8]) -> Result<Vec<H3dShader>, ModelError> {
    Ok(read_shaders(bytes)?.shaders)
}

/// What one file's animations may unpack to in keys and baked values once each element has
/// its own copy of the curves it shares: as [`crate::anim`] allows a CGFX file.
const MAX_UNPACKED: usize = 1 << 24;
/// What one animation lists as not played, at most; one more line counts the rest.
const MAX_LISTED: usize = 1024;

/// The animations of a BCH file that play, what is only listed, and what fails.
#[derive(Debug, Clone, Default)]
pub struct BchAnimations {
    /// The skeletal (slot 8), material (slot 9) and visibility (slot 10) animations, as
    /// [`crate::anim`] holds them.
    pub animations: Vec<Animation>,
    /// (animation, what) for what is listed and not played: what the `anim` types cannot hold or
    /// the survey leaves `raw` ("not played yet"), and the items of slots 11–13 ("not read yet").
    pub listed: Vec<(String, String)>,
    /// The animations that do not read, with why.
    pub failed: Vec<(String, String)>,
}

/// The animations of a BCH file (survey §9), mapped onto [`crate::anim`] as CGFX animations
/// are, so that they play and export the same way:
/// - **skeletal** (slot 8): an element names its bone; type 4 gives the scale, Euler rotation
///   (radians) and translation curves, type 7 the baked frames (quaternions x, y, z, w);
/// - **material** (slot 9): an element names its material; the colour targets 1–6 are the
///   constant colours 0–5 (a stage follows the one its +192 selector nibble names), 7–11 the
///   emission, ambient, diffuse, specular 0 and specular 1 colours, 13, 15 and 17 pick the
///   textures of units 0–2 from the animation's list, 19–27 are the scale, rotation and
///   translation of texture coordinates 0–2. The border colours (12, 14, 16) and the blend
///   colour (18) are listed as not played yet;
/// - **visibility** (slot 10): an element names a visibility group, whose meshes are drawn in the
///   frames its bits say.
///
/// Curves keep their keys as stored, those past the end frame included; they play within
/// their frame range. Before and after it, the pre- and post-repeat modes hold (0), repeat (1)
/// or mirror (2) the range (survey §13.2); between the last key and the end frame the last key
/// holds, where the game's seek would run past it. The item's flags (+4) are `raw`, so an
/// animation itself does not loop: its curves do. They play in every version: 0x07, 0x08, 0x20 and 0x04 store their curves as
/// segments (survey §13.1), each a stretch of its own, and their slots 8 and 9 hold the
/// element types of 0x22's (§13.1, table C3), so they take 0x22's slot and target meanings.
pub fn read_animations(bytes: &[u8]) -> Result<BchAnimations, ModelError> {
    let bch = Bch::parse(bytes).map_err(err)?;
    let mut out = BchAnimations::default();
    let mut budget = MAX_UNPACKED;
    let kinds = [
        (8, Kind::Skeletal),
        (9, Kind::Material),
        (10, Kind::Visibility),
    ];
    // which slot a 14-slot header leaves out is not known: there only 8 and 9 are read
    let known = if bch.slot_count() == 15 { 3 } else { 2 };
    for (slot, kind) in kinds.into_iter().take(known) {
        if !slot_read(&bch, Slot::Raw(slot))? {
            continue;
        }
        for (place, (name, a)) in h3d::animations(&bch, Slot::Raw(slot))
            .map_err(err)?
            .into_iter()
            .enumerate()
        {
            let mapped = a
                .map_err(err)
                .and_then(|a| animation(a, (slot, place), kind, &mut out.listed, &mut budget));
            match mapped {
                Ok(a) => out.animations.push(a),
                Err(e) => out.failed.push((name, e.to_string())),
            }
        }
    }
    if bch.header().relocated() {
        return Ok(out);
    }
    // with 15 slots the places of the rest are known; in 14 one of them is missing
    if bch.slot_count() == 15 {
        for slot in 11..14 {
            for e in bch.entries(Slot::Raw(slot)).map_err(err)? {
                out.listed
                    .push((e.name, format!("slot {slot}: not read yet")));
            }
        }
    }
    Ok(out)
}

/// The animations of a BCH file that play ([`read_animations`] says what else there is).
pub fn animations(bytes: &[u8]) -> Result<Vec<Animation>, ModelError> {
    Ok(read_animations(bytes)?.animations)
}

/// The name of the first animation of a BCH file, whether it plays or not.
pub fn animation_name(bytes: &[u8]) -> Option<String> {
    let bch = Bch::parse(bytes).ok()?;
    [9, 10, 8]
        .into_iter()
        .filter(|&slot| slot < bch.slot_count())
        .find_map(|slot| {
            let first = bch
                .entries(Slot::Raw(slot as u8))
                .ok()?
                .into_iter()
                .next()?;
            Some(first.name)
        })
}

/// Takes `n` from what is left to unpack.
fn spend(budget: &mut usize, n: usize) -> Result<(), ModelError> {
    *budget = budget
        .checked_sub(n)
        .ok_or_else(|| bad("the animations unpack to more keys than any real file"))?;
    Ok(())
}

/// A pre- or post-repeat mode (survey §13.2, the game's key functions in every version): 0
/// holds the end value, 1 repeats, 2 mirrors odd rounds; anything else holds.
fn repeat(mode: u8) -> Repeat {
    match mode {
        1 => Repeat::Repeat,
        2 => Repeat::Mirror,
        _ => Repeat::None,
    }
}

/// A channel as a curve; none when absent, unmatched or without keys (a curve of no keys
/// would play 0). `colour` clamps what it plays to 0..1, as the game clamps the type-5 colours
/// it evaluates (a Hermite stretch may overshoot keys that lie inside).
fn channel(
    c: &h3d::Channel,
    colour: bool,
    origin: CurveOrigin,
    budget: &mut usize,
) -> Result<Option<Curve>, ModelError> {
    let clamp = colour.then_some([0.0, 1.0]);
    Ok(match c {
        h3d::Channel::Absent | h3d::Channel::Unmatched(_) => None,
        h3d::Channel::Constant(v) => {
            spend(budget, 1)?;
            Some(Curve {
                segments: vec![Segment {
                    start: f32::MIN,
                    interpolation: Interpolation::Step,
                    keys: vec![Key {
                        value: *v,
                        ..Key::default()
                    }],
                }],
                clamp,
                ..Curve::default()
            })
        }
        h3d::Channel::Curve(c) => {
            // a segment of no keys would play 0: the one before it goes on instead
            let with_keys: Vec<&h3d::H3dSegment> =
                c.segments.iter().filter(|s| !s.keys.is_empty()).collect();
            if with_keys.is_empty() {
                return Ok(None);
            }
            spend(budget, c.keys().count())?;
            let segments = with_keys
                .into_iter()
                .enumerate()
                .map(|(i, s)| Segment {
                    // the first stretch also covers the frames before it: its keys hold there
                    start: if i == 0 { f32::MIN } else { s.start },
                    interpolation: match s.interpolation {
                        0 => Interpolation::Step,
                        1 => Interpolation::Linear,
                        _ => Interpolation::Hermite,
                    },
                    keys: s
                        .keys
                        .iter()
                        .map(|k| Key {
                            frame: k.frame,
                            value: k.value,
                            in_slope: k.in_slope,
                            out_slope: k.out_slope,
                        })
                        .collect(),
                })
                .collect();
            Some(Curve {
                start: c.start,
                end: c.end,
                before: repeat(c.before),
                after: repeat(c.after),
                clamp,
                segments,
                origin: Some(origin),
            })
        }
    })
}

fn channels(
    list: &[h3d::Channel],
    colour: bool,
    origin: CurveOrigin,
    budget: &mut usize,
) -> Result<Vec<Option<Curve>>, ModelError> {
    list.iter()
        .enumerate()
        .map(|(k, c)| {
            channel(
                c,
                colour,
                CurveOrigin {
                    channel: k,
                    ..origin
                },
                budget,
            )
        })
        .collect()
}

/// A type-7 part as [`Baked`] frames counted from frame 0: a track that starts later holds
/// its first value until then. None for a track that starts before 0, between frames or past
/// [`h3d::anim::MAX_TRACK`].
fn baked_part<const N: usize>(
    part: &Option<h3d::Part>,
    budget: &mut usize,
) -> Result<Option<Vec<[f32; N]>>, ModelError> {
    let rows = |values: &[f32]| -> Vec<[f32; N]> {
        values
            .chunks_exact(N)
            .map(|c| std::array::from_fn(|i| c[i]))
            .collect()
    };
    Ok(Some(match part {
        None => Vec::new(),
        Some(h3d::Part::Constant(v)) => rows(v),
        Some(h3d::Part::Track(t)) => {
            if t.start < 0.0
                || t.start.fract() != 0.0
                || t.start > h3d::anim::MAX_TRACK
                || t.width != N
            {
                return Ok(None);
            }
            let lead = t.start as usize;
            spend(budget, lead + t.values.len() / N)?;
            let mut out = rows(&t.values);
            if let Some(&first) = out.first() {
                out.splice(0..0, std::iter::repeat_n(first, lead));
            }
            out
        }
    }))
}

/// The `anim` path of material target `target` of value type `kind`, or why it is not played.
fn material_target(material: &str, target: u16, kind: u16) -> Result<String, String> {
    let colours = ["Emission", "Ambient", "Diffuse", "Specular0", "Specular1"];
    let rest = match (kind, target) {
        (5, 1..=6) => format!("MaterialColor.Constant{}", target - 1),
        (5, 7..=11) => format!("MaterialColor.{}", colours[usize::from(target - 7)]),
        (2, 19 | 22 | 25) => format!("TextureCoordinators[{}].Scale", (target - 19) / 3),
        (0, 20 | 23 | 26) => format!("TextureCoordinators[{}].Rotate", (target - 19) / 3),
        (2, 21 | 24 | 27) => format!("TextureCoordinators[{}].Translate", (target - 19) / 3),
        (5, 12 | 14 | 16) => {
            return Err(format!(
                "border colour of unit {} (target {target})",
                (target - 12) / 2
            ));
        }
        (6, 13 | 15 | 17) => format!("TextureMappers[{}].Texture", (target - 13) / 2),
        (5, 18) => return Err("blend colour (target 18)".into()),
        _ => return Err(format!("target {target} of value type {kind}")),
    };
    Ok(format!("Materials[\"{material}\"].{rest}"))
}

/// One animation of slot 8, 9 or 10 as `anim` holds it; what it cannot hold goes to `listed`.
fn animation(
    a: h3d::H3dAnimation,
    (slot, place): (u8, usize),
    kind: Kind,
    listed: &mut Vec<(String, String)>,
    budget: &mut usize,
) -> Result<Animation, ModelError> {
    let first = listed.len();
    let mut elements = Vec::new();
    let mut more = 0usize;
    let mut skip = |what: String| {
        if listed.len() - first < MAX_LISTED {
            listed.push((a.name.clone(), format!("{what}: not played yet")));
        } else {
            more += 1;
        }
    };
    let list: Arc<[String]> = a.textures.as_slice().into();
    for (element, e) in a.elements.iter().enumerate() {
        let origin = CurveOrigin {
            slot,
            animation: place,
            element,
            channel: 0,
        };
        if e.name.is_empty() {
            skip(format!("an element without a name (target {})", e.target));
            continue;
        }
        let value = match (kind, &e.value) {
            (Kind::Skeletal, h3d::H3dValue::Transform(c)) => {
                let mut axes = |from: usize| -> Result<Axes, ModelError> {
                    let at = |k: usize| CurveOrigin {
                        channel: from + k,
                        ..origin
                    };
                    Ok([
                        channel(&c[from], false, at(0), budget)?,
                        channel(&c[from + 1], false, at(1), budget)?,
                        channel(&c[from + 2], false, at(2), budget)?,
                    ])
                };
                Value::Transform(Box::new(Transform {
                    scale: axes(0)?,
                    rotation: axes(3)?,
                    translation: axes(6)?,
                    half_axis: false,
                }))
            }
            (Kind::Skeletal, h3d::H3dValue::Baked(b)) => {
                let parts = (
                    baked_part::<3>(&b.scale, budget)?,
                    baked_part::<4>(&b.rotation, budget)?,
                    baked_part::<3>(&b.translation, budget)?,
                );
                let (Some(scale), Some(rotation), Some(translation)) = parts else {
                    skip(format!("{}: a baked track off whole frames", e.name));
                    continue;
                };
                Value::Baked(Baked {
                    scale,
                    rotation,
                    translation,
                })
            }
            (Kind::Material, h3d::H3dValue::Channels(c)) => {
                match material_target(&e.name, e.target, e.kind) {
                    Ok(path) if e.kind == 6 => {
                        let index = match c.first() {
                            Some(c) => channel(c, false, origin, budget)?,
                            None => None,
                        };
                        let (Some(index), false) = (index, a.textures.is_empty()) else {
                            skip(format!("{}: a texture from no list", e.name));
                            continue;
                        };
                        elements.push(Element {
                            name: path,
                            value: Value::Texture {
                                index,
                                names: list.clone(),
                            },
                        });
                        continue;
                    }
                    Ok(path) => {
                        elements.push(Element {
                            name: path,
                            value: Value::Numbers(channels(c, e.kind == 5, origin, budget)?),
                        });
                        continue;
                    }
                    Err(what) => {
                        skip(format!("{}: {what}", e.name));
                        continue;
                    }
                }
            }
            (Kind::Visibility, h3d::H3dValue::Shown(s)) => {
                // the number of a visibility group: 50 in 0x22, 47 in every older version
                if !matches!(e.target, 47 | 50) {
                    skip(format!("{}: visibility target {}", e.name, e.target));
                    continue;
                }
                if s.frames.is_empty() {
                    skip(format!("{}: visibility without frames", e.name));
                    continue;
                }
                spend(budget, s.frames.len())?;
                elements.push(Element {
                    name: format!("MeshNodeVisibilities[\"{}\"]", e.name),
                    value: Value::Flags(Flags {
                        start: s.start,
                        end: s.end,
                        before: Repeat::None,
                        after: Repeat::None,
                        values: s.frames.clone(),
                    }),
                });
                continue;
            }
            _ => {
                skip(format!("{}: value type {}", e.name, e.kind));
                continue;
            }
        };
        elements.push(Element {
            name: e.name.clone(),
            value,
        });
    }
    if more > 0 {
        listed.push((a.name.clone(), format!("{more} more: not played yet")));
    }
    Ok(Animation {
        name: a.name,
        kind,
        frames: a.frames,
        looping: false,
        elements,
    })
}

/// How many models the first bytes `head` of a BCH say it holds that this crate reads: 0 for
/// no BCH, a compat value whose models are not read yet, or a file relocated already; `None`
/// when `head` is too short to tell.
pub fn models_known(head: &[u8]) -> Option<usize> {
    if !h3d::is_bch(head) {
        return Some(0);
    }
    let compat = *head.get(4)?;
    let Some(len) = h3d::header_len(compat) else {
        return Some(0);
    };
    if h3d::support(compat, Slot::Models) != Support::Read {
        return Some(0);
    }
    // the model slot's count, at 4 into main
    let len = len as usize;
    if head.len() < len + 8 {
        return None;
    }
    // header flag bit 1: relocated by a loader, its items cannot be read
    if len >= 0x3C && head[len - 4] & 2 != 0 {
        return Some(0);
    }
    Some(h3d::head_count(head, Slot::Models).map_or(0, |n| n as usize))
}

/// Whether the first bytes of a BCH say it holds models this crate reads. When they are too
/// short to tell the answer is yes, and reading the whole file settles it.
pub fn may_hold_models(head: &[u8]) -> bool {
    h3d::is_bch(head) && models_known(head) != Some(0)
}

/// A colour word (R in the low byte) as RGBA.
pub(crate) fn rgba(c: u32) -> [f32; 4] {
    c.to_le_bytes().map(|b| f32::from(b) / 255.0)
}

fn model(body: &[u8], m: H3dModel) -> Result<Model, ModelError> {
    if m.bones.len() > cgfx::MAX_BONES {
        return Err(bad(format!("model {} has too many bones", m.name)));
    }
    let mut bones: Vec<Bone> = m
        .bones
        .iter()
        .map(|b| Bone {
            name: b.name.clone(),
            parent: b.parent.map(usize::from),
            scale: if b.flags & UNIT_SCALE != 0 {
                [1.0; 3]
            } else {
                b.scale
            },
            rotation: b.rotation,
            translation: b.translation,
            world: [[0.0; 4]; 3],
            inverse: b.inverse,
            compensate: false,
            flags: b.flags,
            billboard: Billboard::Off,
        })
        .collect();
    if bones.iter().any(|b| {
        [b.scale, b.rotation, b.translation]
            .iter()
            .flatten()
            .any(|v| !v.is_finite())
    }) {
        return Err(bad(format!(
            "model {}: a bone at an impossible place",
            m.name
        )));
    }
    let worlds = cgfx::world_matrices(&bones)
        .ok_or_else(|| bad(format!("model {}: the bones' parents form a loop", m.name)))?;
    for (bone, world) in bones.iter_mut().zip(worlds) {
        bone.world = world;
    }
    // the model materials in their order, each in the layer of the first mesh that draws it;
    // a copy for each other layer a mesh draws it in
    let mut materials: Vec<Material> = m.materials.iter().map(material).collect();
    let mut layers: Vec<Option<u8>> = vec![None; materials.len()];
    let mut copies: Vec<(usize, u8, usize)> = Vec::new();
    let mut meshes = Vec::with_capacity(m.meshes.len());
    let mut total = 0usize;
    for (i, h) in m.meshes.iter().enumerate() {
        let mut mesh = mesh(body, h, &bones, mesh_name(&m, i))?;
        // drawn at load where its bit is set (survey §12.1); shown where it names no bit read
        mesh.visible = m.shown(h).unwrap_or(true);
        total += mesh.indices.len();
        if total > cgfx::MAX_INDICES {
            return Err(bad(format!("model {} has too many triangles", m.name)));
        }
        let wanted = usize::from(h.material);
        let first = layers
            .get_mut(wanted)
            .ok_or_else(|| bad("a mesh's material is past the materials"))?;
        mesh.material = match *first {
            None => {
                *first = Some(h.layer);
                materials[wanted].layer = h.layer;
                wanted
            }
            Some(layer) if layer == h.layer => wanted,
            Some(_) => match copies
                .iter()
                .find(|&&(mm, layer, _)| mm == wanted && layer == h.layer)
            {
                Some(&(.., at)) => at,
                None => {
                    let mut copy = materials[wanted].clone();
                    copy.layer = h.layer;
                    materials.push(copy);
                    copies.push((wanted, h.layer, materials.len() - 1));
                    materials.len() - 1
                }
            },
        };
        meshes.push(mesh);
    }
    Ok(Model {
        name: m.name,
        meshes,
        materials,
        bones,
        parts: Vec::new(),
        notes: Vec::new(),
    })
}

/// Per model that reads, by name, the meshes whose visibility bit is not read (their
/// visibility cannot change). None of them in a compat value whose bits are not read: there no
/// mesh's visibility changes at all.
pub fn meshes_without_bit(bytes: &[u8]) -> Result<Vec<(String, Vec<usize>)>, ModelError> {
    let bch = Bch::parse(bytes).map_err(err)?;
    if bch.header().compat != 0x22 || !gate(&bch)? {
        return Ok(Vec::new());
    }
    Ok(h3d::models(&bch)
        .map_err(err)?
        .into_iter()
        .flatten()
        .map(|m| {
            let unread = (0..m.meshes.len())
                .filter(|&i| m.shown(&m.meshes[i]).is_none())
                .collect();
            (m.name, unread)
        })
        .collect())
}

/// The name of mesh `i` of `m`: its visibility bit's, or "mesh i" where the bit has none.
pub(crate) fn mesh_name(m: &H3dModel, i: usize) -> String {
    m.meshes
        .get(i)
        .and_then(|h| m.visibility.get(usize::from(h.visibility)))
        .cloned()
        .unwrap_or_else(|| format!("mesh {i}"))
}

fn mesh(body: &[u8], h: &H3dMesh, bones: &[Bone], name: String) -> Result<Mesh, ModelError> {
    let mut baked = false;
    let l = &h.layout;
    let w = l.uniforms;
    let read = |input: u8, v: u32| -> Result<Option<[f32; 4]>, ModelError> {
        match l.attribute(input) {
            Some(a) => l
                .get(body, a, v)
                .map(Some)
                .ok_or_else(|| bad("a vertex lies past the file")),
            None => Ok(None),
        }
    };
    let components = |input: u8| l.attribute(input).map_or(0, |a| usize::from(a.components));
    let mut mesh = Mesh {
        name,
        visible: true,
        ..Mesh::default()
    };
    if h.vertices > 0 && l.attribute(0).is_none() {
        return Err(bad("a mesh has no positions"));
    }
    for sub in &h.submeshes {
        let mut indices = Vec::new();
        for d in &sub.draws {
            cgfx::assemble(d.mode, &d.indices, &mut indices)
                .ok_or_else(|| bad("a fan without its centre"))?;
        }
        if mesh.indices.len().saturating_add(indices.len()) > cgfx::MAX_INDICES {
            return Err(bad("a mesh has too many triangles"));
        }
        let palette: Vec<usize> = sub.bones.iter().map(|&b| usize::from(b)).collect();
        if palette.iter().any(|&b| b >= bones.len()) {
            return Err(bad("a submesh names a bone past the skeleton"));
        }
        if !matches!(sub.skinning, 0..=2) {
            return Err(bad(format!("skinning kind {}", sub.skinning)));
        }
        let skinned = !palette.is_empty();
        let mut seen = std::collections::HashMap::new();
        for index in indices {
            if index >= h.vertices {
                return Err(bad("an index past the vertices"));
            }
            if let Some(&known) = seen.get(&index) {
                mesh.indices.push(known);
                continue;
            }
            let new = u32::try_from(mesh.positions.len()).map_err(|_| bad("too many vertices"))?;
            seen.insert(index, new);
            mesh.indices.push(new);
            let raw = read(0, index)?.unwrap_or_default();
            let mut p = [
                raw[0] * w[7] + w[3],
                raw[1] * w[7] + w[2],
                raw[2] * w[7] + w[1],
            ];
            let mut n = read(1, index)?.map(|a| [a[0] * w[6], a[1] * w[6], a[2] * w[6]]);
            let mut joints = [0u16; 4];
            let mut weights = [0.0f32; 4];
            if skinned {
                let ids = read(7, index)?.unwrap_or_default();
                // bone indices as stored, below the palette's length
                let bone = |e: usize| {
                    let id = ids[e].round();
                    (id >= 0.0)
                        .then(|| palette.get(id as usize).copied())
                        .flatten()
                        .ok_or_else(|| {
                            bad(format!("bone index {id} is past the submesh's palette"))
                        })
                };
                match sub.skinning {
                    1 => {
                        let wt = read(8, index)?;
                        for e in 0..components(7).clamp(1, 4) {
                            joints[e] = bone(e)? as u16;
                            weights[e] = match wt {
                                Some(wt) => wt[e] * w[8],
                                None if e == 0 => 1.0,
                                None => 0.0,
                            };
                        }
                    }
                    0 => {
                        // the whole submesh on its first palette bone, positions in model
                        // space (inside the mesh's box as stored: 125,038 of 125,077 meshes)
                        joints[0] = palette[0] as u16;
                        weights[0] = 1.0;
                    }
                    _ => {
                        // kind 2: positions in the space of the vertex's own bone
                        joints[0] = bone(0)? as u16;
                        weights[0] = 1.0;
                        let on = &bones[usize::from(joints[0])];
                        // the game draws these with the bare world matrix: where the stored
                        // inverse does not undo it, the mesh is baked in place, unskinned
                        if !inverse_agrees(on) {
                            baked = true;
                        }
                        let world = &on.world;
                        if cgfx::determinant(world).abs() < 1e-12 {
                            mesh.collapsed.push(Collapsed {
                                vertex: new,
                                position: p,
                                normal: n.unwrap_or([0.0; 3]),
                            });
                        }
                        p = cgfx::transform(world, p);
                        n = n.map(|a| cgfx::rotate(world, a));
                    }
                }
            }
            if p.iter().any(|v| !v.is_finite()) {
                return Err(bad("a vertex at an impossible place"));
            }
            mesh.positions.push(p);
            if let Some(n) = n {
                mesh.normals.push(n);
            }
            if let Some(c) = read(3, index)? {
                let alpha = if components(3) >= 4 { c[3] * w[4] } else { 1.0 };
                mesh.colors
                    .push([c[0] * w[4], c[1] * w[4], c[2] * w[4], alpha]);
            }
            let sets = [(4u8, w[11]), (5, w[10]), (6, w[9])];
            for (set, (input, scale)) in sets.into_iter().enumerate() {
                if let Some(c) = read(input, index)? {
                    mesh.uvs[set].push([c[0] * scale, c[1] * scale]);
                }
            }
            if skinned {
                // vertices of a submesh before this one, without bones, hang on the root
                mesh.joints.resize(mesh.positions.len() - 1, [0; 4]);
                mesh.weights
                    .resize(mesh.positions.len() - 1, [1.0, 0.0, 0.0, 0.0]);
                mesh.joints.push(joints);
                mesh.weights.push(weights);
            }
        }
    }
    if baked {
        // in place as the game draws it at rest; no bone moves it
        mesh.joints.clear();
        mesh.weights.clear();
        mesh.collapsed.clear();
    }
    if !mesh.joints.is_empty() {
        mesh.joints.resize(mesh.positions.len(), [0; 4]);
        mesh.weights
            .resize(mesh.positions.len(), [1.0, 0.0, 0.0, 0.0]);
    }
    Ok(mesh)
}

/// Whether a bone's stored inverse undoes its world matrix, as the survey measured it (§7.1):
/// within 1 % per entry, the translation column relative to the largest translation.
fn inverse_agrees(bone: &Bone) -> bool {
    let m = cgfx::multiply(&bone.world, &bone.inverse);
    let reach = bone
        .translation
        .iter()
        .chain(bone.inverse.iter().map(|r| &r[3]))
        .fold(1.0f32, |a, v| a.max(v.abs()));
    (0..3).all(|r| {
        (0..4).all(|c| {
            let d = (m[r][c] - if r == c { 1.0 } else { 0.0 }).abs();
            (if c == 3 { d / reach } else { d }) < 1e-2
        })
    })
}

/// A model material as [`Material`]: from its parameters' registers and colours, or the
/// neutral default where its compat value's parameters are not read yet (0x04); its textures
/// and samplers either way.
pub(crate) fn material(h: &H3dMaterial) -> Material {
    let mut out = match &h.params {
        Some(p) => parameters(&h.name, p),
        None => Material {
            name: h.name.clone(),
            ..Material::default()
        },
    };
    let units = h.unit_register(0x080).unwrap_or(0);
    add_maps(&mut out, h, units);
    if h.params.is_none() {
        display(&mut out);
    }
    let light = h.params.as_ref().map(|p| p.light).unwrap_or_default();
    let bump = (usize::from(light.bump_unit), u32::from(light.bump));
    cgfx::assign_roles(&mut out, Some(bump).filter(|b| b.1 != 0));
    out
}

/// The display material of a model material whose parameters are not read yet (0x04): texture
/// 0 × vertex colour (the vertex colour alone without a texture), the later stages passing it
/// on, every scale 1, white diffuse and ambient, depth test and write on. A display choice that
/// claims nothing about the file; the model's note says its materials are not read yet.
fn display(m: &mut Material) {
    m.stages = display_stages(m.maps[0].is_some());
    m.diffuse = [1.0; 4];
    m.ambient = [1.0; 4];
    m.depth_test = true;
    m.depth_write = true;
}

/// The stages of [`display`]: texture 0 × vertex colour, or the vertex colour alone.
pub(crate) fn display_stages(texture: bool) -> [Stage; 6] {
    use crate::scene::{Combine, Source};
    let pass = Stage {
        color_sources: [Source::Previous; 3],
        alpha_sources: [Source::Previous; 3],
        color_scale: 1.0,
        alpha_scale: 1.0,
        ..Stage::default()
    };
    let mut first = pass;
    if texture {
        first.color_sources = [Source::Texture(0), Source::Primary, Source::Previous];
        first.alpha_sources = first.color_sources;
        first.color_combine = Combine::Modulate;
        first.alpha_combine = Combine::Modulate;
    } else {
        first.color_sources = [Source::Primary; 3];
        first.alpha_sources = [Source::Primary; 3];
    }
    [first, pass, pass, pass, pass, pass]
}

/// Combiner stage `s` from the five words the GPU takes for it (sources, operands, combine,
/// constant, scale) and the register that says which stages fill the buffer (0x0E0).
pub(crate) fn stage(words: [u32; 5], s: usize, update: u32) -> Stage {
    let [sources, operands, combine, constant, scale] = words;
    let mut out = Stage {
        color_scale: cgfx::scale(scale),
        alpha_scale: cgfx::scale(scale >> 16),
        color_combine: cgfx::combine(combine),
        alpha_combine: cgfx::combine(combine >> 16),
        constant: rgba(constant),
        constant_source: usize::MAX,
        buffer_color: s < 4 && update & (1 << (8 + s)) != 0,
        buffer_alpha: s < 4 && update & (1 << (12 + s)) != 0,
        ..Stage::default()
    };
    for i in 0..3 {
        out.color_sources[i] = cgfx::source(sources >> (4 * i));
        out.alpha_sources[i] = cgfx::source(sources >> (16 + 4 * i));
        out.color_operands[i] = cgfx::color_operand(operands >> (4 * i));
        out.alpha_operands[i] = cgfx::alpha_operand(operands >> (12 + 4 * i));
    }
    out
}

/// A material from its parameters (survey §6).
fn parameters(name: &str, h: &H3dParams) -> Material {
    let reg = |r: u16| h.register(r);
    let update = reg(0x0E0).unwrap_or(0);
    let stages = std::array::from_fn(|s| {
        let st = &h.stages[s];
        let words = [st.sources, st.operands, st.combine, st.constant, st.scale];
        let nibble = (h.selector >> (4 * s) & 0xF) as usize;
        Stage {
            // the selector's number of a constant; nothing that follows another colour
            constant_source: if nibble <= 5 { nibble } else { usize::MAX },
            ..stage(words, s, update)
        }
    });
    let mut blend = Blend {
        enabled: reg(0x100).is_some_and(|v| v >> 8 & 1 == 1),
        src: Factor::One,
        dst: Factor::Zero,
        src_alpha: Factor::One,
        dst_alpha: Factor::Zero,
        equation: 0,
        alpha_equation: 0,
        color: rgba(h.blend_color),
    };
    if let Some(v) = reg(0x101) {
        cgfx::blend_function(&mut blend, v);
    }
    let depth = reg(0x107).unwrap_or(0);
    // colours not read (0x04) are the display's: white diffuse and ambient, no emission or
    // specular; the model's note says they are not read
    let neutral = Material::default();
    let colors = h.colors.map(|c| c.map(rgba)).unwrap_or([
        neutral.emission,
        [1.0; 4],
        [1.0; 4],
        neutral.specular,
        neutral.specular2,
    ]);
    Material {
        name: name.to_string(),
        tables: light_tables(h),
        fog: h.flags & 16 != 0,
        emission: colors[0],
        ambient: colors[1],
        diffuse: colors[2],
        specular: colors[3],
        specular2: colors[4],
        stages,
        buffer_color: rgba(reg(0x0FD).unwrap_or(0)),
        alpha_test: cgfx::alpha_test(reg(0x104).unwrap_or(0)),
        blend,
        depth_test: depth & 1 != 0,
        depth_write: depth & (1 << 12) != 0,
        cull: match reg(0x040).unwrap_or(0) & 3 {
            0 => Cull::Never,
            1 => Cull::Front,
            _ => Cull::Back,
        },
        ..Material::default()
    }
}

/// The light tables a material switches on (survey of the parameters: +6 and +164 on).
fn light_tables(h: &H3dParams) -> LightTables {
    let light = &h.light;
    let table = |pair: usize, shift: u32| {
        let (set, sampler) = (h.lut_sets[pair].as_ref()?, h.lut_samplers[pair].as_ref()?);
        Some(LightTable {
            key: format!("{set}/{sampler}"),
            input: (light.inputs >> shift & 7) as u8,
            scale: cgfx::table_scale(light.scales >> shift),
        })
    };
    let on = |bit: u8| light.flags >> bit & 1 != 0;
    LightTables {
        distribution0: table(0, 0).filter(|_| on(2)),
        distribution1: table(1, 4).filter(|_| on(3)),
        fresnel: table(2, 12).filter(|_| light.fresnel & 3 != 0),
        // red, green and blue lie at the top of the registers, downwards
        reflection: std::array::from_fn(|i| table(3 + i, 24 - 4 * i as u32).filter(|_| on(4))),
        fresnel_selector: light.fresnel & 3,
        clamp_highlight: on(1),
        geometric: [on(5), on(6)],
    }
}

/// What a model material's textures add to `out`.
fn add_maps(out: &mut Material, h: &H3dMaterial, units: u32) {
    for (unit, texture) in h.textures.iter().enumerate() {
        let Some(texture) = texture else { continue };
        // unit 2 takes coordinate 1 when register 0x080 bit 13 says so
        let coordinate = match unit {
            2 if units & (1 << 13) != 0 => 1,
            u => u,
        };
        let mut map = TextureMap {
            texture: texture.clone(),
            role: MapRole::Base,
            mapping: Mapping::Uv,
            uv_set: coordinate,
            coordinate,
            scale: [1.0, 1.0],
            rotation: 0.0,
            translation: [0.0, 0.0],
            transform_style: 0,
            matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            wrap_u: Wrap::Repeat,
            wrap_v: Wrap::Repeat,
            linear_mag: true,
            linear_min: true,
            linear_mip: false,
        };
        if let Some(p) = &h.params {
            place_map(&mut map, p);
        }
        if let Some(value) = h.unit_register([0x083, 0x093, 0x09B][unit]) {
            map.linear_mag = value & 2 != 0;
            map.linear_min = value & 4 != 0;
            map.wrap_v = cgfx::wrap(value >> 8);
            map.wrap_u = cgfx::wrap(value >> 12);
            map.linear_mip = value & (1 << 24) != 0;
        }
        out.maps[unit] = Some(map);
    }
}

/// The first of the vertex program's numbers that hold the matrix of texture coordinate `c`: two
/// rows of (x, y, z, offset), three numbers apart.
pub(crate) fn matrix_number(c: usize) -> u8 {
    11 + 3 * c as u8
}

/// The number that says which of the mesh's sets each texture coordinate takes.
const SOURCES: u8 = 10;

/// Where the coordinate of `map` comes from and how it moves, by the material's parameters.
fn place_map(map: &mut TextureMap, p: &H3dParams) {
    let c = map.coordinate;
    if let Some(sources) = p.uniform(SOURCES) {
        // 0 to 2 name a set; 3 to 5 stand for what the game makes itself
        if let Some(set) = [0.0, 1.0, 2.0].iter().position(|n| *n == sources[c]) {
            map.uv_set = set;
        }
    }
    let record = &p.coords[c];
    map.mapping = cgfx::mapping(u32::from(record.mapping));
    // a coordinate of scale 0 is not used: the unit's texture then lies as the mesh has it
    if record.scale == [0.0, 0.0] {
        return;
    }
    map.scale = record.scale;
    map.rotation = record.rotation;
    map.translation = record.translation;
    map.transform_style = u32::from(record.style);
    let first = matrix_number(c);
    map.matrix = match (p.uniform(first), p.uniform(first + 1)) {
        // the list's own, where it holds one: a few materials were given another by hand
        (Some(u), Some(v)) if u != [0.0; 4] || v != [0.0; 4] => {
            [[u[0], u[1], u[3]], [v[0], v[1], v[3]]]
        }
        _ => map.computed_matrix(),
    };
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::export::{self, Format, Options};
    use crate::light;
    use crate::project::ModelProject;
    use crate::render::{self, Camera, Settings};
    use crate::scene::Model;
    use crate::testing::{cgfx_triangle, project};
    use citrustool_h3d::testing::{bch_model, bch_triangle};
    use citrustool_h3d::{Bch, textures};

    #[test]
    fn a_bch_is_read_by_its_extent_not_its_tail() {
        let plain = bch_model();
        let mut short = plain.clone();
        short.extend([0u8; 1000]);
        let packed = citrustool_archive::lz11::compress(&short);
        let dir = project(&BTreeMap::from([
            ("0000/romfs/s.bch", short),
            ("0000/romfs/p.bin", packed),
            ("0000/romfs/big.bch", plain.clone()),
        ]));
        // a tail past 64 MiB, sparse: the BCH itself is small
        std::fs::OpenOptions::new()
            .write(true)
            .open(dir.path().join("0000/romfs/big.bch"))
            .unwrap()
            .set_len(65 << 20)
            .unwrap();
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(p.read("0000/romfs/big.bch").unwrap(), plain);
        assert_eq!(p.models("0000/romfs/big.bch").unwrap().len(), 1);
        // a short tail is not held, plain or packed
        assert_eq!(p.read("0000/romfs/s.bch").unwrap(), plain);
        assert_eq!(p.read("0000/romfs/p.bin").unwrap(), plain);
    }

    #[test]
    fn a_bch_model_renders_like_its_cgfx_twin() {
        let bch = bch_triangle();
        let t = textures(&Bch::parse(&bch).unwrap())
            .unwrap()
            .remove(0)
            .1
            .unwrap();
        let pixels = bch[t.offset as usize..(t.offset + t.size) as usize].to_vec();
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a.bch", bch.clone()),
            ("0000/romfs/b.bcres", cgfx_triangle(&pixels)),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let ours = p.models("0000/romfs/a.bch").unwrap();
        let theirs = p.models("0000/romfs/b.bcres").unwrap();
        assert_eq!(ours, theirs);
        assert_eq!(p.model_names("0000/romfs/a.bch").unwrap(), ["tri"]);
        let found = |path: &str, models: &[Model]| {
            let refs: Vec<&Model> = models.iter().collect();
            p.textures(path, &refs, None).unwrap()
        };
        let (a, b) = (
            found("0000/romfs/a.bch", &ours),
            found("0000/romfs/b.bcres", &theirs),
        );
        assert!(a.map.contains_key("tex"));
        assert_eq!(a, b);
        let camera = Camera::framing(&ours[0]);
        let settings = Settings::default();
        let image = render::render(&ours[0], &a, &camera, &settings, 64, 64);
        assert_eq!(
            image,
            render::render(&theirs[0], &b, &camera, &settings, 64, 64)
        );
        // the triangle is drawn: not every pixel is the background
        let empty = render::background_image(&settings, 64, 64);
        assert_ne!(image, empty);
    }

    /// The triangle fixture with the lit scene's lights, fog and shader added.
    #[test]
    fn unread_names_a_broken_light_table_and_shader() {
        use citrustool_h3d::testing::{bch_lit, bch_model, break_item};
        assert!(unread(&bch_model()).unwrap().is_empty());
        let lut = unread(&break_item(&bch_model(), 4, 0)).unwrap();
        assert!(
            lut.iter().all(|(w, _)| w.starts_with("light table ")),
            "{lut:?}"
        );
        assert_eq!(lut.len(), 1);
        let shader = unread(&break_item(&bch_lit(), 2, 0)).unwrap();
        assert!(
            shader.iter().any(|(w, _)| w.starts_with("shader ")),
            "{shader:?}"
        );
    }

    fn lit_triangle() -> Vec<u8> {
        use citrustool_h3d::testing::{lit_scene, scene, triangle_scene};
        let mut sc = triangle_scene();
        let lit = lit_scene();
        (sc.lights, sc.fogs, sc.shaders) = (lit.lights, lit.fogs, lit.shaders);
        scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &sc)
    }

    #[test]
    fn a_lit_bch_applies_its_light() {
        let bch = lit_triangle();
        // only the directional light that is on shows: type 2 is `raw`, the lamp (type 11) has no
        // place in the viewer's model of light, and the "dim" type-9 light is off (+41 = 0)
        let found = lights(&bch).unwrap();
        let names: Vec<&str> = found.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["sun"]);
        assert_eq!(
            found[0].1,
            Light::Fragment {
                direction: [0.0, -1.0, 0.0],
                diffuse: [1.0, 1.0, 1.0],
                specular: [128.0 / 255.0; 3],
            }
        );
        assert_eq!(
            light_names(&bch).unwrap(),
            [
                ("ambient".to_string(), 2),
                ("sun".to_string(), 9),
                ("dim".to_string(), 9),
                ("lamp".to_string(), 11)
            ]
        );
        let all: Vec<Light> = found.into_iter().map(|(_, l)| l).collect();
        let mut settings = Settings {
            headlight: true,
            shading: render::Shading::Clay,
            ..Settings::default()
        };
        light::apply(&all, &mut settings);
        assert!(!settings.headlight);
        assert!((settings.light_pitch - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        // the light changes the picture of the model
        let models = models(&bch).unwrap();
        let dir = project(&BTreeMap::from([("0000/romfs/a.bch", bch.clone())]));
        let p = ModelProject::open(dir.path()).unwrap();
        let refs: Vec<&Model> = models.iter().collect();
        let textures = p.textures("0000/romfs/a.bch", &refs, None).unwrap();
        let camera = Camera::framing(&models[0]);
        let plain = Settings {
            shading: render::Shading::Clay,
            ..Settings::default()
        };
        let lit = render::render(&models[0], &textures, &camera, &settings, 64, 64);
        assert_ne!(
            lit,
            render::render(&models[0], &textures, &camera, &plain, 64, 64)
        );
        // the project lists them by name
        assert_eq!(p.support("0000/romfs/a.bch").unwrap().lights, ["sun"]);
    }

    #[test]
    fn bch_cameras_are_not_read_yet() {
        // a BCH with cameras: "not read yet"; one without: none, as a CGFX gives
        use citrustool_h3d::testing::{scene, triangle_scene};
        let mut with = lit_triangle();
        let main = Bch::parse(&with).unwrap().header().main.offset as usize;
        // the camera slot (6) claims one item
        with[main + 6 * 12 + 4..main + 6 * 12 + 8].copy_from_slice(&1u32.to_le_bytes());
        let e = cameras(&with).unwrap_err().to_string();
        assert!(e.contains("not read yet"), "{e}");
        assert!(cameras(&lit_triangle()).unwrap().is_empty());
        let plain = scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &triangle_scene());
        assert!(cameras(&plain).unwrap().is_empty());
    }

    #[test]
    fn a_broken_shader_fails_only_itself_and_names_lose_control_characters() {
        use citrustool_h3d::testing::{ShaderSpec, dvlb, lit_scene, scene, triangle_scene};
        let mut sc = triangle_scene();
        sc.shaders = vec![
            ShaderSpec {
                name: "broken".into(),
                vertex: 0,
                geometry: -1,
                dvlb: b"DVLBjunkjunk".to_vec(),
            },
            ShaderSpec {
                name: "fine".into(),
                vertex: 0,
                geometry: -1,
                dvlb: dvlb(&["main", "end\x07main"], &["c\x1bProj"]),
            },
        ];
        let _ = lit_scene;
        let b = scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &sc);
        let r = read_shaders(&b).unwrap();
        assert_eq!(r.failed.len(), 1);
        assert_eq!(r.failed[0].0, "broken");
        assert_eq!(r.shaders.len(), 1);
        assert_eq!(r.shaders[0].name, "fine");
        assert_eq!(r.shaders[0].programs, ["main", "endmain"]);
        assert_eq!(r.shaders[0].uniforms, ["cProj"]);
        assert_eq!(shaders(&b).unwrap().len(), 1);
        // the project counts the one that reads
        let dir = project(&BTreeMap::from([("0000/romfs/a.bch", b)]));
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(p.support("0000/romfs/a.bch").unwrap().shaders, 1);
    }

    #[test]
    fn bch_fog_reads_back() {
        let list = fogs(&lit_triangle()).unwrap();
        assert_eq!(list.len(), 1);
        let (name, f) = &list[0];
        assert_eq!(name, "mist");
        assert_eq!(
            (f.kind, f.start, f.end, f.density),
            (FogKind::Exponential, 1000.0, 5000.0, 1.0)
        );
        // a file without fog has none; a compat value not read yet is refused
        assert!(fogs(&bch_triangle()).unwrap().is_empty());
    }

    #[test]
    fn bch_shader_names_list() {
        let list = shaders(&lit_triangle()).unwrap();
        assert_eq!(
            list,
            [H3dShader {
                name: "main_shader".into(),
                vertex: 0,
                geometry: None,
                programs: vec!["main".into(), "endmain".into()],
                uniforms: vec!["iPos.xyz".into(), "cProj".into()],
            }]
        );
        assert!(shaders(&bch_triangle()).unwrap().is_empty());
        // the project counts them without scanning the file's bytes for a DVLB
        let dir = project(&BTreeMap::from([("0000/romfs/a.bch", lit_triangle())]));
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(p.support("0000/romfs/a.bch").unwrap().shaders, 1);
    }

    #[test]
    fn a_dvlb_lying_in_the_data_is_not_a_shader() {
        // the file's bytes are never searched for a DVLB: only the shader slot's items point
        // to one
        let mut b = bch_triangle();
        let bch = Bch::parse(&b).unwrap();
        let data = bch.header().data.offset as usize;
        let planted = citrustool_h3d::testing::dvlb(&["x"], &["y"]);
        b[data..data + planted.len()].copy_from_slice(&planted);
        assert!(shaders(&b).unwrap().is_empty());
        let dir = project(&BTreeMap::from([("0000/romfs/a.bch", b)]));
        let p = ModelProject::open(dir.path()).unwrap();
        assert_eq!(p.support("0000/romfs/a.bch").unwrap().shaders, 0);
    }

    #[test]
    fn a_skinned_bch_model_renders_like_its_cgfx_twin() {
        use crate::testing::cgfx_skinned_triangle;
        use citrustool_h3d::testing::bch_skinned_triangle;
        let bch = bch_skinned_triangle();
        let t = textures(&Bch::parse(&bch).unwrap())
            .unwrap()
            .remove(0)
            .1
            .unwrap();
        let pixels = bch[t.offset as usize..(t.offset + t.size) as usize].to_vec();
        let ours = models(&bch).unwrap();
        let theirs = crate::cgfx::models(&cgfx_skinned_triangle(&pixels)).unwrap();
        assert_eq!(ours, theirs);
        assert_eq!(ours[0].meshes[0].weights[0], [0.5, 0.5, 0.0, 0.0]);
        // posed: the arm moved, both bend the same way
        let mut posed = ours[0].clone();
        posed.bones[1].translation = [1.0, 2.0, 0.0];
        posed.bones[1].world = crate::cgfx::world_matrices(&posed.bones).unwrap()[1];
        let mut their_posed = theirs[0].clone();
        their_posed.bones[1] = posed.bones[1].clone();
        let camera = Camera::framing(&ours[0]);
        let settings = Settings::default();
        let none = crate::render::Textures::default();
        assert_eq!(
            render::render(&posed, &none, &camera, &settings, 64, 64),
            render::render(&their_posed, &none, &camera, &settings, 64, 64)
        );
    }

    #[test]
    fn a_mesh_with_a_third_set_of_coordinates_has_it() {
        let mut scene = citrustool_h3d::testing::model_scene();
        let mesh = &mut scene.models[0].meshes[0];
        let third = [[0.25, 0.5], [0.75, 0.5], [0.25, 1.0]];
        mesh.third_uvs = third.to_vec();
        let first = mesh.uvs.clone();
        let list = models(&citrustool_h3d::testing::scene(0x22, 15, &[], &scene)).unwrap();
        let read = &list[0].meshes[0].uvs;
        assert_eq!((&read[0][..], read[1].len()), (&first[..], 0));
        assert_eq!(read[2], third);
    }

    #[test]
    fn light_tables_go_by_their_pairs_and_switches() {
        use citrustool_h3d::H3dFragmentLight;
        use citrustool_h3d::testing::{model_scene, scene};
        let tables = |compat: u8, flags: u8, fresnel: u8| {
            let mut s = model_scene();
            s.luts[0].absolute = true;
            let m = &mut s.models[0].materials[0];
            m.luts = std::array::from_fn(|i| Some(("LutSet".into(), format!("t{i}"))));
            m.light = H3dFragmentLight {
                flags,
                fresnel,
                // N·H, V·H, N·V for D0, D1 and Fresnel; L·N, then 4 and 5 for red to blue
                inputs: 0x10 | 2 << 12 | 5 << 16 | 4 << 20 | 3 << 24,
                scales: 1 | 7 << 4 | 2 << 12 | 6 << 24,
                ..H3dFragmentLight::default()
            };
            let b = scene(compat, 15, &[], &s);
            // 0x20 has none in any file
            assert!(compat == 0x20 || luts(&b).unwrap()[0].1.absolute);
            models(&b).unwrap().remove(0).materials.remove(0).tables
        };
        for compat in [0x04, 0x07, 0x08, 0x20, 0x21, 0x22] {
            let t = tables(compat, 0b101_1110, 3);
            let all = [&t.distribution0, &t.distribution1, &t.fresnel];
            let read: Vec<_> = all
                .into_iter()
                .chain(&t.reflection)
                .map(|t| t.as_ref().unwrap())
                .map(|t| (t.key.as_str(), t.input, t.scale))
                .collect();
            let want = [
                ("LutSet/t0", 0, 2.0),
                ("LutSet/t1", 1, 0.5),
                ("LutSet/t2", 2, 4.0),
                ("LutSet/t3", 3, 0.25),
                ("LutSet/t4", 4, 1.0),
                ("LutSet/t5", 5, 1.0),
            ];
            assert_eq!(read, want, "{compat:#x}");
            assert_eq!((t.fresnel_selector, t.clamp_highlight), (3, true));
            assert_eq!(t.geometric, [false, true]);
        }
        // a table named but not switched on is none
        assert_eq!(tables(0x22, 0, 0), LightTables::default());
    }

    #[test]
    fn a_bump_map_is_the_unit_the_material_says() {
        let mut s = citrustool_h3d::testing::model_scene();
        let role = |s: &citrustool_h3d::testing::Scene| {
            let b = citrustool_h3d::testing::scene(0x22, 15, &[("tex", 8, 8, 0, 1)], s);
            let m = models(&b).unwrap().remove(0).materials.remove(0);
            m.maps[0].as_ref().unwrap().role
        };
        assert_eq!(role(&s), MapRole::Base);
        for (mode, want) in [(1, MapRole::Normal), (2, MapRole::Tangent)] {
            s.models[0].materials[0].light.bump = mode;
            assert_eq!(role(&s), want);
        }
    }

    #[test]
    fn bch_skinning_follows_the_survey() {
        let list = models(&bch_model()).unwrap();
        assert_eq!(list.len(), 1);
        let m = &list[0];
        assert_eq!(m.name, "thing");
        let names: Vec<_> = m.bones.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["root", "arm"]);
        assert_eq!(m.bones[1].parent, Some(0));
        assert_eq!(m.bones[1].world[1][3], 2.0);
        // kind 2 (rigid): positions in the arm's space, moved by its world matrix
        let rigid = &m.meshes[0];
        assert_eq!(rigid.name, "arm");
        assert_eq!(
            rigid.positions,
            [[0.0, 2.0, 0.0], [1.0, 2.0, 0.0], [0.0, 3.0, 0.0]]
        );
        assert_eq!(rigid.joints, [[1, 0, 0, 0]; 3]);
        assert_eq!(rigid.weights, [[1.0, 0.0, 0.0, 0.0]; 3]);
        assert_eq!(rigid.uvs[0][1], [1.0, 0.0]);
        // kind 1 (smooth): positions in model space (× 0.5, + (0, 0, 1)), two weighted bones
        let smooth = &m.meshes[1];
        assert_eq!(smooth.name, "body");
        // vertices in the order the triangles first use them: 0 1 3 2
        assert_eq!(smooth.positions[3], [2.0, 2.0, 1.0]);
        assert_eq!(smooth.joints[0], [0, 1, 0, 0]);
        assert_eq!(smooth.weights[0], [0.5, 0.5, 0.0, 0.0]);
        assert_eq!(smooth.colors[0], [0.25, 0.5, 0.75, 1.0]);
        // a strip 0 1 3 2: (0 1 3) and (3 1 2)
        assert_eq!(smooth.indices.len(), 6);
        // the material: colours, stage 0, the fragment operations
        let mat = &m.materials[smooth.material];
        assert_eq!(mat.name, "skin");
        assert_eq!(
            mat.diffuse,
            [32.0 / 255.0, 64.0 / 255.0, 128.0 / 255.0, 1.0]
        );
        assert_eq!(
            mat.stages[0].color_sources[0],
            crate::scene::Source::Texture(0)
        );
        assert_eq!(mat.stages[0].color_combine, crate::scene::Combine::Modulate);
        assert_eq!(mat.stages[0].constant, [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(mat.alpha_test, crate::scene::AlphaTest::Greater(0x20));
        assert_eq!(mat.cull, crate::scene::Cull::Back);
        assert!(mat.depth_test && mat.depth_write);
        let map = mat.maps[0].as_ref().unwrap();
        assert_eq!(map.texture, "tex");
        assert_eq!(map.wrap_u, crate::scene::Wrap::Mirror);
        assert_eq!(map.wrap_v, crate::scene::Wrap::ClampToEdge);
        // meshes of layer 1 draw with a material of layer 1
        assert_eq!(m.materials[rigid.material].layer, 0);
        assert_eq!(mat.layer, 1);
        // the lookup table
        let tables = luts(&bch_model()).unwrap();
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].0, "LutSet/glow");
        assert_eq!(tables[0].1.values[255], 1.0);
        assert!(!tables[0].1.absolute);
    }

    /// [`bch_model`] with a second model "other" of its own material.
    fn two_models() -> Vec<u8> {
        let mut scene = citrustool_h3d::testing::model_scene();
        let mut second = scene.models[0].clone();
        second.name = "other".into();
        second.materials[0].name = "skin2".into();
        scene.models.push(second);
        citrustool_h3d::testing::scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &scene)
    }

    fn put(b: &mut [u8], at: usize, v: u32) {
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    fn word(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn one_failing_model_fails_only_itself() {
        let mut b = two_models();
        let h = citrustool_h3d::header(&b).unwrap();
        let main = h.main.offset as usize;
        let table = word(&b, main) as usize;
        let second = main + word(&b, main + table + 4) as usize;
        // its mesh array at the end of main
        put(&mut b, second + 64, h.main.len);
        let read = read(&b).unwrap();
        let names: Vec<_> = read.models.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["thing"]);
        assert_eq!(read.failed.len(), 1);
        assert_eq!(read.failed[0].0, "other");
        assert_eq!(models(&b).unwrap().len(), 1);
        assert_eq!(model_names(&b).unwrap(), ["thing"]);
    }

    /// Where the first byte of the rigid mesh's bone index (v7) of vertex `v` lies.
    fn bone_index_at(b: &[u8], v: u32) -> usize {
        let bch = Bch::parse(b).unwrap();
        let m = citrustool_h3d::models(&bch).unwrap().remove(0).unwrap();
        let l = &m.meshes[0].layout;
        let citrustool_h3d::model::Source::Buffer(offset) = l.attribute(7).unwrap().source else {
            panic!("a fixed bone index")
        };
        (l.start.unwrap() + v * l.stride + offset) as usize
    }

    #[test]
    fn a_bone_index_past_the_palette_is_an_error() {
        let mut b = bch_model();
        let at = bone_index_at(&b, 1);
        b[at] = 1;
        let read = read(&b).unwrap();
        assert!(read.models.is_empty());
        assert!(read.failed[0].1.contains("palette"), "{:?}", read.failed);
    }

    #[test]
    fn a_kind_0_submesh_stays_in_model_space_on_its_bone() {
        // the rigid mesh as kind 0 on the arm (moved by (0, 2, 0)): its positions lie in its
        // box as stored, which the samples show for kind 0 (125,038 of 125,077 meshes)
        let mut scene = citrustool_h3d::testing::model_scene();
        scene.models[0].meshes[0].skinning = 0;
        let b = citrustool_h3d::testing::scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &scene);
        let m = models(&b).unwrap().remove(0);
        let mesh = &m.meshes[0];
        assert_eq!(
            mesh.positions,
            [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
        );
        assert_eq!(mesh.joints, [[1, 0, 0, 0]; 3]);
        assert_eq!(mesh.weights, [[1.0, 0.0, 0.0, 0.0]; 3]);
    }

    #[test]
    fn a_rigid_mesh_on_a_bone_whose_inverse_disagrees_is_baked() {
        let mut scene = citrustool_h3d::testing::model_scene();
        scene.models[0].bones[1].inverse[1][3] = -5.0;
        let b = citrustool_h3d::testing::scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &scene);
        let m = models(&b).unwrap().remove(0);
        let rigid = &m.meshes[0];
        // where the game draws it at rest: in the arm's place, with no bone to follow
        assert_eq!(rigid.positions[1], [1.0, 2.0, 0.0]);
        assert!(rigid.joints.is_empty() && rigid.weights.is_empty());
        // the smooth mesh keeps its bones
        assert!(!m.meshes[1].joints.is_empty());
    }

    #[test]
    fn a_bch_model_exports_to_gltf() {
        let list = models(&bch_model()).unwrap();
        let options = Options {
            format: Format::Glb,
            ..Options::default()
        };
        let (out, missing) =
            export::files(&list[0], &crate::render::Textures::default(), &options, &[]).unwrap();
        assert_eq!(missing, ["tex"]);
        let glb = out.iter().find(|o| o.path.ends_with(".glb")).unwrap();
        assert!(glb.bytes.starts_with(b"glTF"));
        let text = String::from_utf8_lossy(&glb.bytes);
        assert!(text.contains("\"joints\""), "the skeleton goes with it");
    }

    #[test]
    fn a_bch_animation_exports_with_its_model() {
        let b = citrustool_h3d::testing::bch_animated();
        let model = models(&b).unwrap().remove(0);
        let clips: Vec<export::Clip> = animations(&b)
            .unwrap()
            .into_iter()
            .map(|a| export::Clip {
                name: a.name.clone(),
                frames: a.frames,
                animations: vec![a],
            })
            .collect();
        let options = Options {
            format: Format::Glb,
            ..Options::default()
        };
        let (out, _) = export::files_with(
            &model,
            &crate::render::Textures::default(),
            &options,
            &[],
            &clips,
        )
        .unwrap();
        let glb = out.iter().find(|o| o.path.ends_with(".glb")).unwrap();
        let text = String::from_utf8_lossy(&glb.bytes);
        assert!(text.contains("\"animations\""), "the clips go with it");
        assert!(text.contains("\"wave\""));
    }

    #[test]
    fn a_baked_track_that_starts_far_away_is_listed_not_padded() {
        // the rotation track of `root` in `wave` starts at frame 10,000,000
        let mut b = citrustool_h3d::testing::bch_animated();
        let h = citrustool_h3d::header(&b).unwrap();
        let main = h.main.offset as usize;
        let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let table = word(&b, main + 8 * 12) as usize;
        let item = main + word(&b, main + table) as usize;
        let elements = main + word(&b, item + 12) as usize;
        let root = main + word(&b, elements + 4) as usize;
        let track = main + word(&b, root + 16) as usize;
        b[track..track + 4].copy_from_slice(&1e7f32.to_bits().to_le_bytes());
        b[track + 4..track + 8].copy_from_slice(&(1e7f32 + 2.0).to_bits().to_le_bytes());
        let read = read_animations(&b).unwrap();
        assert!(read.failed.is_empty(), "{:?}", read.failed);
        assert!(
            read.listed.contains(&(
                "wave".to_string(),
                "root: a baked track off whole frames: not played yet".to_string()
            )),
            "{:?}",
            read.listed
        );
        assert!(read.animations[0].elements.iter().all(|e| e.name != "root"));
    }

    #[test]
    fn a_bch_lists_in_the_project() {
        use citrustool_archive::testing::sarc_bytes;
        let textures_only = citrustool_h3d::testing::bch(0x22, &[("t", 8, 8, 0, 1)]);
        let older =
            citrustool_h3d::testing::scene(0x07, 15, &[], &citrustool_h3d::testing::model_scene());
        let sarc = sarc_bytes(
            false,
            0x80,
            &[("m.bch", &bch_model()), ("t.bch", &textures_only)],
        );
        let dir = project(&BTreeMap::from([
            ("0000/romfs/a.bch", bch_model()),
            ("0000/romfs/b.bin", bch_model()),
            ("0000/romfs/old.bch", older),
            ("0000/romfs/t.bch", textures_only.clone()),
            ("0000/romfs/s.sarc", sarc),
            (
                "0000/romfs/p_LZ.bin",
                citrustool_texture::lz11::compress(&bch_model()),
            ),
        ]));
        let p = ModelProject::open(dir.path()).unwrap();
        let want = [
            "0000/romfs/a.bch",
            "0000/romfs/b.bin",
            "0000/romfs/old.bch",
            "0000/romfs/p_LZ.bin",
            "0000/romfs/s.sarc::m.bch",
        ];
        assert_eq!(p.files(), want);
        // a second listing judges from the kept verdicts
        let again = ModelProject::open(dir.path()).unwrap();
        assert_eq!(again.files(), want);
        assert_eq!(p.loose_files(), want[..4]);
        for path in want {
            assert_eq!(p.model_names(path).unwrap(), ["thing"], "{path}");
            assert_eq!(p.models(path).unwrap().len(), 1, "{path}");
        }
        // what lists no models
        assert!(p.model_names("0000/romfs/t.bch").unwrap().is_empty());
        // the head tells, in every compat value whose models are read
        let head = &bch_model()[..0x100];
        assert!(may_hold_models(head));
        assert_eq!(models_known(head), Some(1));
        for compat in [0x04, 0x07, 0x08, 0x20, 0x21] {
            let b = citrustool_h3d::testing::scene(
                compat,
                15,
                &[],
                &citrustool_h3d::testing::model_scene(),
            );
            assert_eq!(models_known(&b[..0x100]), Some(1), "{compat:#x}");
        }
        assert!(!may_hold_models(&textures_only));
        assert_eq!(models_known(&textures_only), Some(0));
        assert_eq!(models_known(&bch_model()[..0x40]), None);
        // a BCH of light tables alone is no support file: no tool lists it, as the file view
        // opens it in hex; its tables still read
        let tables = citrustool_h3d::testing::Scene {
            models: Vec::new(),
            luts: citrustool_h3d::testing::model_scene().luts,
            ..Default::default()
        };
        let only = citrustool_h3d::testing::scene(0x22, 15, &[], &tables);
        std::fs::write(dir.path().join("0000/romfs/l.bch"), only).unwrap();
        let p = ModelProject::open(dir.path()).unwrap();
        assert!(p.support_files().is_empty(), "{:?}", p.support_files());
        let support = p.support("0000/romfs/l.bch").unwrap();
        assert_eq!(support.light_tables, ["LutSet/glow"]);
        // a BCH is written back only as one that reads
        assert!(p.save("0000/romfs/a.bch", &bch_model()).is_ok());
        assert!(p.save("0000/romfs/a.bch", b"BCH\0other").is_err());
    }

    fn element<'a>(a: &'a crate::anim::Animation, name: &str) -> &'a crate::anim::Element {
        a.elements
            .iter()
            .find(|e| e.name == name)
            .unwrap_or_else(|| panic!("no {name} in {:?}", a.elements))
    }

    fn keys(c: &Option<crate::anim::Curve>) -> usize {
        c.as_ref()
            .map_or(0, |c| c.segments.iter().map(|s| s.keys.len()).sum())
    }

    #[test]
    fn skeletal_and_material_bch_animations_read() {
        use crate::anim::{Kind, Value};
        let read = read_animations(&citrustool_h3d::testing::bch_animated()).unwrap();
        assert!(read.failed.is_empty(), "{:?}", read.failed);
        let kinds: Vec<(&str, Kind)> = read
            .animations
            .iter()
            .map(|a| (a.name.as_str(), a.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("wave", Kind::Skeletal),
                ("glow", Kind::Material),
                ("blink", Kind::Visibility)
            ]
        );
        let wave = &read.animations[0];
        assert_eq!((wave.frames, wave.looping), (20.0, false));
        let Value::Transform(arm) = &element(wave, "arm").value else {
            panic!()
        };
        assert!(arm.scale.iter().all(Option::is_none));
        assert_eq!(keys(&arm.rotation[2]), 2);
        assert_eq!(keys(&arm.rotation[0]), 1);
        assert_eq!(arm.translation[1].as_ref().unwrap().at(7.0), 2.0);
        let Value::Baked(root) = &element(wave, "root").value else {
            panic!()
        };
        assert!(root.scale.is_empty());
        assert_eq!(root.rotation, vec![[0.0, 0.0, 0.0, 1.0]; 3]);
        assert_eq!(root.translation, vec![[0.0; 3]]);

        let glow = &read.animations[1];
        assert_eq!(glow.frames, 10.0);
        let names: Vec<&str> = glow.elements.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Materials[\"skin\"].MaterialColor.Constant0",
                "Materials[\"skin\"].TextureCoordinators[0].Scale",
                "Materials[\"skin\"].TextureCoordinators[0].Rotate",
                "Materials[\"skin\"].TextureMappers[0].Texture",
            ]
        );
        let Value::Numbers(red) = &glow.elements[0].value else {
            panic!()
        };
        assert_eq!(red.len(), 4);
        assert_eq!(keys(&red[0]), 2);
        assert!(red[1..].iter().all(Option::is_none));
        let Value::Texture { index, names } = &glow.elements[3].value else {
            panic!()
        };
        assert_eq!((index.at(0.0), names.len()), (1.0, 2));
        // what `anim` cannot hold is listed
        let glowing: Vec<&str> = read
            .listed
            .iter()
            .filter(|(n, _)| n == "glow")
            .map(|(_, w)| w.as_str())
            .collect();
        assert_eq!(glowing, ["skin: blend colour (target 18): not played yet"]);
        assert_eq!(
            animations(&citrustool_h3d::testing::bch_animated()).unwrap(),
            read.animations
        );
    }

    #[test]
    fn a_visibility_bch_animation_hides_its_group() {
        use citrustool_h3d::testing::{WordSpec, animated_scene, scene};
        let b = citrustool_h3d::testing::bch_animated();
        let model = models(&b).unwrap().remove(0);
        let blink = animations(&b).unwrap().remove(2);
        assert_eq!((blink.name.as_str(), blink.frames), ("blink", 4.0));
        let shown = |frame: f32| -> Vec<(String, bool)> {
            crate::pose::apply(&model, &[&blink], frame)
                .meshes
                .iter()
                .map(|m| (m.name.clone(), m.visible))
                .collect()
        };
        for (frame, want) in [
            (0.0, true),
            (1.0, true),
            (2.0, false),
            (3.5, false),
            (9.0, true),
        ] {
            for (name, visible) in shown(frame) {
                assert_eq!(visible, name != "body" || want, "{name} at {frame}");
            }
        }
        assert!(shown(0.0).iter().any(|(n, _)| n == "body"));
        // another target, and an element without frames, are listed
        let mut s = animated_scene();
        s.animations[2].elements[0].target = 51;
        let mut empty = s.animations[2].elements[0].clone();
        empty.target = 47;
        empty.words[3] = WordSpec::Word(0);
        s.animations[2].elements.push(empty);
        let read = read_animations(&scene(0x22, 15, &[], &s)).unwrap();
        let said: Vec<&str> = read
            .listed
            .iter()
            .filter(|(n, _)| n == "blink")
            .map(|(_, w)| w.as_str())
            .collect();
        assert_eq!(
            said,
            [
                "body: visibility target 51: not played yet",
                "body: visibility without frames: not played yet"
            ]
        );
    }

    #[test]
    fn light_camera_fog_bch_animation_slots_are_not_read_yet() {
        let b = citrustool_h3d::testing::bch_animated();
        let read = read_animations(&b).unwrap();
        for (name, slot) in [("lamp", 11), ("eye", 12), ("haze", 13)] {
            let what = format!("slot {slot}: not read yet");
            assert!(
                read.listed.contains(&(name.to_string(), what)),
                "{:?}",
                read.listed
            );
            let bch = Bch::parse(&b).unwrap();
            assert!(matches!(
                citrustool_h3d::animations(&bch, citrustool_h3d::Slot::Raw(slot)),
                Err(H3dError::NotReadYet { .. })
            ));
        }
        // the other animations of the same file still read
        assert_eq!(read.animations.len(), 3);
    }

    #[test]
    fn a_skeletal_bch_animation_poses_the_model() {
        let b = citrustool_h3d::testing::bch_animated();
        let model = models(&b).unwrap().remove(0);
        let wave = animations(&b).unwrap().remove(0);
        let posed = crate::pose::apply(&model, &[&wave], 10.0);
        let arm = posed.bones.iter().find(|b| b.name == "arm").unwrap();
        assert!(
            (arm.rotation[2] - std::f32::consts::FRAC_PI_4).abs() < 1e-6,
            "{arm:?}"
        );
        assert_eq!(arm.translation, [0.0, 2.0, 0.0]);
        // the rigid mesh on the arm turns with it: its vertex at (1, 0, 0) of the bone goes to
        // (cos 45°, 2 + sin 45°, 0)
        let rest = &model.meshes[0].positions;
        let now = &posed.meshes[0].positions;
        assert_ne!(rest, now);
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-5);
        assert!(near(now[1], [h, 2.0 + h, 0.0]), "{:?}", now[1]);
    }

    /// The anim curve of a one-curve skeletal BCH: `interpolation`, repeat bytes `repeat`, keys
    /// (0, 0) and (10, 10) with out-slope 2 on the first key and in-slope 0 on the second.
    fn bch_curve(interpolation: u8, repeat: [u8; 2]) -> crate::anim::Curve {
        use citrustool_h3d::testing::{AnimSpec, CurveSpec, ElementSpec, Scene, WordSpec};
        let mut curve = CurveSpec::floats(
            0.0,
            10.0,
            interpolation,
            &[[0.0, 0.0, 0.0, 2.0], [10.0, 10.0, 0.0, 0.0]],
        );
        curve.repeat = repeat;
        let mut words = vec![WordSpec::Zero; 9];
        words[5] = WordSpec::Curve(curve);
        let scene = Scene {
            animations: vec![AnimSpec {
                slot: 8,
                name: "a".into(),
                frames: 10.0,
                repeat: 0,
                textures: Vec::new(),
                elements: vec![ElementSpec {
                    name: "bone".into(),
                    target: 0,
                    kind: 4,
                    flags: 0x70000 | 0x1C00000 | 3 << 9,
                    words,
                }],
            }],
            ..Scene::default()
        };
        let b = citrustool_h3d::testing::scene(0x22, 15, &[], &scene);
        let mut a = animations(&b).unwrap();
        let crate::anim::Value::Transform(t) = a.remove(0).elements.remove(0).value else {
            panic!()
        };
        t.rotation[2].clone().unwrap()
    }

    #[test]
    fn bch_keys_keep_their_interpolation() {
        use crate::anim::{Interpolation, Repeat};
        for (code, interpolation, at_5) in [
            (0, Interpolation::Step, 0.0),
            (1, Interpolation::Linear, 5.0),
            // key 0's out-slope 2 and key 1's in-slope 0: 5 + 10 × 2 × 0.125
            (2, Interpolation::Hermite, 7.5),
        ] {
            let c = bch_curve(code, [0, 0]);
            assert_eq!(c.segments[0].interpolation, interpolation);
            assert!((c.at(5.0) - at_5).abs() < 1e-5, "{code}: {}", c.at(5.0));
            // within the range only: the curve holds outside it
            assert_eq!((c.before, c.after), (Repeat::None, Repeat::None));
            assert_eq!(c.at(25.0), c.at(10.0));
        }
        // mode 2 mirrors
        let c = bch_curve(1, [2, 2]);
        assert_eq!((c.before, c.after), (Repeat::Mirror, Repeat::Mirror));
        assert!((c.at(13.0) - 7.0).abs() < 1e-5);
        assert!((c.at(-3.0) - 3.0).abs() < 1e-5);
        // mode 1 repeats the range on either side
        let c = bch_curve(1, [1, 1]);
        assert_eq!((c.before, c.after), (Repeat::Repeat, Repeat::Repeat));
        for x in [0.5, 3.0, 7.25] {
            assert!((c.at(10.0 + x) - c.at(x)).abs() < 1e-5, "{x}");
            assert!((c.at(30.0 + x) - c.at(x)).abs() < 1e-5, "{x}");
            assert!((c.at(x - 10.0) - c.at(x)).abs() < 1e-5, "{x}");
        }
        // 1 before and 0 after: loops before its start, holds after its end
        let c = bch_curve(1, [1, 0]);
        assert!((c.at(-7.0) - c.at(3.0)).abs() < 1e-5);
        assert_eq!(c.at(17.0), c.at(10.0));
        // a mode past 2 holds
        let c = bch_curve(1, [3, 7]);
        assert_eq!((c.before, c.after), (Repeat::None, Repeat::None));
    }

    #[test]
    fn a_material_bch_animation_reaches_its_stage_and_map() {
        use citrustool_h3d::testing::{animated_scene, scene};
        // stage 1's constant follows constant colour 2 (selector nibble 2); the animation
        // changes constant colour 2 (target 3)
        let mut s = animated_scene();
        s.models[0].materials[0].selector = 0x20;
        s.animations[1].elements[0].target = 3;
        let b = scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &s);
        let model = models(&b).unwrap().remove(0);
        let glow = animations(&b).unwrap().remove(1);
        assert_eq!(
            glow.elements[0].name,
            "Materials[\"skin\"].MaterialColor.Constant2"
        );
        let posed = crate::pose::apply(&model, &[&glow], 5.0);
        let m = &posed.materials[0];
        assert!(
            (m.stages[1].constant[0] - 0.5).abs() < 1e-6,
            "{:?}",
            m.stages[1]
        );
        // stage 0 follows constant colour 0: as stored
        assert_eq!(m.stages[0].constant, model.materials[0].stages[0].constant);
        // coordinate 0 is scaled by (2, 3), and turned by 1 from frame 5 on
        let map = m.maps[0].as_ref().unwrap();
        assert_eq!((map.scale, map.rotation), ([2.0, 3.0], 1.0));
        assert_eq!(map.matrix, map.computed_matrix());
        assert_eq!(map.texture, "tex");
    }

    #[test]
    fn a_bch_texture_swap_picks_from_the_animations_list() {
        use citrustool_h3d::testing::{WordSpec, animated_scene, scene};
        let mut s = animated_scene();
        s.animations[1].elements[4].words = vec![WordSpec::Value(0.0)];
        let b = scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &s);
        let model = models(&b).unwrap().remove(0);
        let glow = animations(&b).unwrap().remove(1);
        assert_eq!(crate::pose::texture_names(&[&glow]), ["other", "tex"]);
        let posed = crate::pose::apply(&model, &[&glow], 0.0);
        let map = posed.materials[0].maps[0].as_ref().unwrap();
        assert_eq!(map.texture, "other");
        // however many swaps there are, the list is held once
        let mut many = s.clone();
        let swap = many.animations[1].elements[4].clone();
        many.animations[1].elements.extend(vec![swap; 50]);
        let glow = animations(&scene(0x22, 15, &[], &many)).unwrap().remove(1);
        let lists: Vec<_> = glow
            .elements
            .iter()
            .filter_map(|e| match &e.value {
                Value::Texture { names, .. } => Some(names),
                _ => None,
            })
            .collect();
        assert_eq!(lists.len(), 51);
        assert!(lists.iter().all(|l| Arc::ptr_eq(l, lists[0])));
        // without a list there is nothing to pick from
        s.animations[1].textures.clear();
        let read = read_animations(&scene(0x22, 15, &[], &s)).unwrap();
        assert_eq!(read.animations[1].elements.len(), 3);
        assert!(read.listed.contains(&(
            "glow".to_string(),
            "skin: a texture from no list: not played yet".to_string()
        )));
    }

    #[test]
    fn bch_texture_coordinates_come_from_their_set_and_move_by_their_matrix() {
        use citrustool_h3d::testing::{CoordSpec, model_scene, scene};
        let moved = CoordSpec {
            scale: [2.0, 1.0],
            rotation: 0.5,
            translation: [0.25, -0.5],
            source: 2.0,
            ..CoordSpec::default()
        };
        let map_of = |compat: u8, c: CoordSpec, uniforms: bool| {
            let mut s = model_scene();
            s.models[0].materials[0].coords[0] = c;
            s.models[0].materials[0].uniforms = uniforms;
            let b = scene(compat, 15, &[("tex", 8, 8, 0, 1)], &s);
            let m = models(&b).unwrap().remove(0);
            m.materials[0].maps[0].clone().unwrap()
        };
        for compat in [0x04, 0x07, 0x08, 0x20, 0x21, 0x22] {
            for uniforms in [true, false] {
                let map = map_of(compat, moved, uniforms);
                assert_eq!(map.scale, [2.0, 1.0], "{compat:#x}");
                assert_eq!((map.rotation, map.translation), (0.5, [0.25, -0.5]));
                assert_eq!(map.matrix, moved.rows(), "{compat:#x}");
                // the set is named in the list alone
                assert_eq!(map.uv_set, if uniforms { 2 } else { 0 });
            }
        }
        let made = |mapping, source| {
            let c = CoordSpec {
                mapping,
                ..CoordSpec::plain(source)
            };
            map_of(0x22, c, true)
        };
        assert_eq!(made(1, 3.0).mapping, Mapping::CubeEnvironment);
        assert_eq!(made(2, 4.0).mapping, Mapping::SphereEnvironment);
        assert_eq!(made(2, 4.0).role, crate::scene::MapRole::Environment);
        assert_eq!(made(3, 0.0).mapping, Mapping::Projection);
        assert_eq!(made(3, 5.0).uv_set, 0);
        // a coordinate of scale 0 is unused: the texture lies as the mesh has it
        let unused = map_of(0x22, CoordSpec::default(), true);
        assert_eq!(unused.matrix, [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
        assert_eq!(unused.scale, [1.0, 1.0]);
    }

    #[test]
    fn bch_colours_are_clamped_as_the_game_clamps_them() {
        use citrustool_h3d::testing::{CurveSpec, WordSpec, animated_scene, scene};
        // constant colour 0's red from -1 to 3, its green a constant 2
        let mut s = animated_scene();
        let e = &mut s.animations[1].elements[0];
        e.flags = 0xC02;
        e.words[0] = WordSpec::Curve(CurveSpec::floats(
            0.0,
            10.0,
            1,
            &[[0.0, -1.0, 0.0, 0.0], [10.0, 3.0, 0.0, 0.0]],
        ));
        e.words[1] = WordSpec::Value(2.0);
        let b = scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &s);
        let glow = animations(&b).unwrap().remove(1);
        let crate::anim::Value::Numbers(c) = &glow.elements[0].value else {
            panic!()
        };
        let red = c[0].as_ref().unwrap();
        assert_eq!((red.at(0.0), red.at(10.0)), (0.0, 1.0));
        assert_eq!(c[1].as_ref().unwrap().at(3.0), 1.0);
    }

    #[test]
    fn a_clip_past_65536_frames_is_refused_by_export() {
        let b = citrustool_h3d::testing::bch_animated();
        let model = models(&b).unwrap().remove(0);
        let mut wave = animations(&b).unwrap().remove(0);
        wave.frames = 70000.0;
        let clip = export::Clip {
            name: "long".into(),
            frames: 70000.0,
            animations: vec![wave],
        };
        let options = Options {
            format: Format::Glb,
            ..Options::default()
        };
        let e = export::files_with(
            &model,
            &crate::render::Textures::default(),
            &options,
            &[],
            &[clip],
        )
        .unwrap_err();
        assert!(e.to_string().contains("65,536 frames"), "{e}");
    }

    #[test]
    fn what_one_animation_lists_is_capped() {
        use citrustool_h3d::testing::{WordSpec, animated_scene, scene};
        // 3,000 blend colours (not played), each listed until the cap
        let mut s = animated_scene();
        let blend = s.animations[1].elements[3].clone();
        assert_eq!(blend.target, 18);
        s.animations[1].elements = vec![
            citrustool_h3d::testing::ElementSpec {
                words: vec![WordSpec::Value(0.0); 4],
                ..blend
            };
            3000
        ];
        let b = scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &s);
        let read = read_animations(&b).unwrap();
        let glow: Vec<&String> = read
            .listed
            .iter()
            .filter(|(n, _)| n == "glow")
            .map(|(_, w)| w)
            .collect();
        assert_eq!(glow.len(), MAX_LISTED + 1);
        assert_eq!(
            glow.last().unwrap().as_str(),
            format!("{} more: not played yet", 3000 - MAX_LISTED)
        );
    }

    #[test]
    fn older_bch_animations_play_as_0x22s() {
        use citrustool_h3d::testing::{animated_scene, scene};
        let modern =
            read_animations(&scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &animated_scene())).unwrap();
        for compat in [0x04, 0x07, 0x08, 0x20] {
            let b = scene(compat, 15, &[("tex", 8, 8, 0, 1)], &animated_scene());
            let read = read_animations(&b).unwrap();
            assert!(read.failed.is_empty(), "{compat:#x}: {:?}", read.failed);
            assert_eq!(read.animations, modern.animations, "{compat:#x}");
            assert_eq!(read.listed, modern.listed, "{compat:#x}");
        }
        // 0x21 plays its animations as 0x22 does
        let mut b = citrustool_h3d::testing::bch_animated();
        let played = animations(&b).unwrap();
        b[4] = 0x21;
        assert_eq!(animations(&b).unwrap(), played);
    }

    #[test]
    fn an_element_without_a_name_is_listed_not_played() {
        use citrustool_h3d::testing::{animated_scene, scene};
        let mut s = animated_scene();
        s.animations[1].elements[0].name = String::new();
        let read = read_animations(&scene(0x07, 15, &[], &s)).unwrap();
        assert!(read.failed.is_empty(), "{:?}", read.failed);
        assert!(read.listed.contains(&(
            "glow".to_string(),
            "an element without a name (target 1): not played yet".to_string()
        )));
    }

    #[test]
    fn a_0x04_bch_model_reads_its_materials_without_their_colours() {
        use citrustool_h3d::testing::{model_scene, scene};
        let b = scene(0x04, 15, &[("tex", 8, 8, 0, 1)], &model_scene());
        let read = read(&b).unwrap();
        assert!(read.failed.is_empty(), "{:?}", read.failed);
        assert_eq!(read.models.len(), 1);
        let m = &read.models[0];
        assert_eq!(m.notes, ["material colours: not read yet"]);
        let mat = &m.materials[0];
        assert_eq!(mat.name, "skin");
        assert_eq!(mat.maps[0].as_ref().unwrap().texture, "tex");
        // the stages, blend and depth come from the registers, as 0x22's do; the five colours
        // are the display's: white diffuse and ambient
        let modern = models(&scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &model_scene())).unwrap();
        let twin = &modern[0].materials[0];
        assert_eq!(
            (&mat.stages, &mat.blend, mat.depth_test, mat.depth_write),
            (&twin.stages, &twin.blend, twin.depth_test, twin.depth_write)
        );
        assert_eq!((mat.diffuse, mat.ambient), ([1.0; 4], [1.0; 4]));
        // and it draws: the model's pixels are not black
        let dir = project(&BTreeMap::from([("0000/romfs/a.bch", b.clone())]));
        let p = ModelProject::open(dir.path()).unwrap();
        let models = p.models("0000/romfs/a.bch").unwrap();
        let refs: Vec<&Model> = models.iter().collect();
        let textures = p.textures("0000/romfs/a.bch", &refs, None).unwrap();
        let settings = Settings::default();
        let image = render::render(
            &models[0],
            &textures,
            &Camera::framing(&models[0]),
            &settings,
            64,
            64,
        );
        let empty = render::background_image(&settings, 64, 64);
        // the model's pixels: those that stand out of the background; few of them black
        let apart: Vec<_> = image
            .pixels
            .iter()
            .zip(&empty.pixels)
            .filter(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) > 32))
            .map(|(a, _)| *a)
            .collect();
        let black = apart
            .iter()
            .filter(|p| p[..3].iter().all(|&c| c < 16))
            .count();
        assert!(apart.len() > 100, "{} pixels drawn", apart.len());
        assert!(
            black * 10 < apart.len(),
            "{black} of {} drawn pixels black",
            apart.len()
        );
        // the 0x22 twin reads its parameters
        assert!(read_twin_has_no_unread());
    }

    fn read_twin_has_no_unread() -> bool {
        read(&bch_model()).unwrap().models[0].notes.is_empty()
    }

    #[test]
    fn skinned_positions_of_0x08_are_marked_not_checked() {
        use citrustool_h3d::testing::{model_scene, scene};
        for (compat, skinning, noted) in [
            (0x08, 1, true),
            (0x08, 2, true),
            (0x08, 0, false),
            (0x22, 1, false),
            (0x07, 2, false),
        ] {
            let mut s = model_scene();
            for m in &mut s.models[0].meshes {
                m.skinning = skinning;
            }
            let b = scene(compat, 15, &[("tex", 8, 8, 0, 1)], &s);
            let read = read(&b).unwrap();
            assert!(read.failed.is_empty(), "{compat:#x}: {:?}", read.failed);
            let notes = &read.models[0].notes;
            assert_eq!(
                notes.iter().any(|n| n == "skinned positions: not checked"),
                noted,
                "{compat:#x} kind {skinning}: {notes:?}"
            );
        }
    }

    #[test]
    fn slot_10_of_a_14_slot_file_is_not_read() {
        let b = citrustool_h3d::testing::scene(
            0x04,
            14,
            &[],
            &citrustool_h3d::testing::animated_scene(),
        );
        let read = read_animations(&b).unwrap();
        assert!(read.failed.is_empty(), "{:?}", read.failed);
        let slots: Vec<&str> = read.listed.iter().map(|(_, w)| w.as_str()).collect();
        // slots 8 and 9 play
        assert_eq!(read.animations.len(), 2, "{slots:?}");
        assert!(!slots.iter().any(|w| w.starts_with("slot 10")), "{slots:?}");
    }

    #[test]
    fn bch_colours_clamp_what_hermite_overshoots() {
        use citrustool_h3d::testing::{CurveSpec, animated_scene, scene};
        // constant colour 0's red from 0 to 1, both keys in range, with slopes that overshoot
        let mut s = animated_scene();
        let e = &mut s.animations[1].elements[0];
        e.words[0] = citrustool_h3d::testing::WordSpec::Curve(CurveSpec::floats(
            0.0,
            10.0,
            2,
            &[[0.0, 0.0, 1.0, 1.0], [10.0, 1.0, 1.0, 1.0]],
        ));
        let b = scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &s);
        let glow = animations(&b).unwrap().remove(1);
        let crate::anim::Value::Numbers(c) = &glow.elements[0].value else {
            panic!()
        };
        let red = c[0].as_ref().unwrap();
        for f in 0..=10 {
            let v = red.at(f as f32);
            assert!((0.0..=1.0).contains(&v), "frame {f}: {v}");
        }
        // inside the range the Hermite still bends: no clamp of the keys alone gives that
        assert!(red.at(2.0) > 0.2 + 1e-3, "{}", red.at(2.0));
    }

    #[test]
    fn a_mesh_on_a_clear_bit_reads_hidden() {
        use citrustool_h3d::testing::{model_scene, scene};
        for compat in [0x07u8, 0x08, 0x20, 0x21, 0x22, 0x04] {
            let mut s = model_scene();
            s.models[0].hidden = vec![1];
            let b = scene(compat, 15, &[("tex", 8, 8, 0, 1)], &s);
            let m = models(&b).unwrap().remove(0);
            // mesh 0 is on bit 1 ("arm"); the bits are read in 0x22 alone: elsewhere shown
            let hidden = compat == 0x22;
            assert_eq!(m.meshes[0].visible, !hidden, "{compat:#x}");
            assert!(m.meshes[1].visible, "{compat:#x}");
        }
    }
}
