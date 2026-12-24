//! The motions of Pokémon Sun, Moon, Ultra Sun and Ultra Moon, which lie beside the GF models
//! ([`crate::gfmodel`]) they move.
//!
//! A motion is a version (0x00060000), a count and a table of its sections (kind, length, place;
//! u32 each), then the sections, one after another by rising kind. Section 0 (0x24 bytes) says how
//! many frames it has and whether it loops. The others hold, after the names they move:
//!
//! | Kind | |
//! |---:|---|
//! | 1 | bones: scale, rotation, translation |
//! | 3 | texture coordinates of materials: scale, rotation, translation |
//! | 5 | constant colours of materials |
//! | 6 | whether meshes show, a bit a frame |
//! | 4, 7 to 11 | textures switched (three motions only), events, lights, a camera, fog, an effect: not read |
//!
//! What moves is a word of three bits a channel, the length of what follows and the channels'
//! curves:
//!
//! | Code | |
//! |---:|---|
//! | 0 | stays as the model has it |
//! | 1, 2 | 0.0, 1.0 |
//! | 3 | a value |
//! | 4 | keys of 16 bits, with slopes a frame |
//! | 5 | keys of floats, with slopes a frame |
//!
//! A rotation is the axis times half the angle, or Euler angles where bit 31 says so. A pack holds
//! many motions: a count, a place for each slot (counted from byte 4; 0 for an empty one), then
//! the motions.

use citrustool_archive::address;

use crate::ModelError;
use crate::anim::{
    Animation, Axes, Curve, Element, Flags, Interpolation, Key, Kind, Segment, Transform, Value,
};

const WHAT: &str = "GF motions";
const VERSION: u32 = 0x0006_0000;
/// The kinds of sections, 0 with them.
const KINDS: usize = 12;
/// The length of section 0.
const FIRST: usize = 0x24;
/// More slots than this are not looked for (the games have 273 at most).
const MAX_SLOTS: usize = 0x1000;
/// What one file may unpack to, in curves: a channel takes three bits.
const MAX_CURVES: usize = 1 << 20;
/// How many frames of a mesh count as a curve. The longest motion hides and shows 319 meshes for
/// 9,601 frames.
const FLAGS_PER_CURVE: usize = 16;
/// The zeros a file may end with.
const PADDING: usize = 0x80;

fn bad(why: impl Into<String>) -> ModelError {
    ModelError::format(WHAT, why)
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// A section: its kind, its place and its length.
type Section = (u32, usize, usize);

/// The sections of the motion that starts as `head`, and where it ends; `None` when it is none,
/// or `head` ends inside the table.
fn table(head: &[u8]) -> Option<(Vec<Section>, usize)> {
    if u32_at(head, 0)? != VERSION {
        return None;
    }
    let n = u32_at(head, 4)? as usize;
    if !(1..=KINDS).contains(&n) {
        return None;
    }
    let mut out: Vec<Section> = Vec::with_capacity(n);
    let mut end = 8 + 12 * n;
    for i in 0..n {
        let row = |k: usize| u32_at(head, 8 + 12 * i + 4 * k);
        let (kind, len, at) = (row(0)?, row(1)? as usize, row(2)? as usize);
        let rises = out.last().is_none_or(|(before, ..)| kind > *before);
        let first = (kind == 0) == (i == 0) && (i > 0 || len == FIRST);
        if at != end || !rises || !first || kind as usize >= KINDS {
            return None;
        }
        out.push((kind, at, len));
        end = end.checked_add(len)?;
    }
    Some((out, end))
}

/// Whether a file `len` bytes long may end at `end`: some zeros may follow.
fn ends(end: usize, len: u64) -> bool {
    len.checked_sub(end as u64)
        .is_some_and(|rest| rest < PADDING as u64)
}

/// Where the motions of the pack start that starts as `head` and is `len` bytes long, by slot;
/// `None` when it is none, or `head` ends before the first motion's sections.
fn slots(head: &[u8], len: u64) -> Option<Vec<(usize, usize)>> {
    let n = u32_at(head, 0)? as usize;
    if !(1..=MAX_SLOTS).contains(&n) {
        return None;
    }
    let mut out: Vec<(usize, usize)> = Vec::new();
    for i in 0..n {
        let place = u32_at(head, 4 + 4 * i)? as usize;
        if place == 0 {
            continue;
        }
        let at = place.checked_add(4)?;
        let next = match out.last() {
            None => at == 4 + 4 * n,
            Some((_, before)) => at > *before,
        };
        if !next || at as u64 >= len {
            return None;
        }
        out.push((i, at));
    }
    let (_, first) = *out.first()?;
    let (_, end) = table(head.get(first..)?)?;
    let room = match out.get(1) {
        Some((_, second)) => first + end == *second,
        None => ends(first + end, len),
    };
    room.then_some(out)
}

/// How many motions there are in the file that starts as `head` and is `len` bytes long, a motion
/// or a pack of them; `None` when it is neither.
pub fn count(head: &[u8], len: u64) -> Option<usize> {
    match table(head) {
        Some((_, end)) => ends(end, len).then_some(1),
        None => slots(head, len).map(|s| s.len()),
    }
}

/// Whether something `len` bytes long that starts as `head` is a motion or a pack of them.
pub fn is_motions(head: &[u8], len: u64) -> bool {
    count(head, len).is_some()
}

/// What is left of a section while it is read.
struct Cut<'a> {
    b: &'a [u8],
    at: usize,
    /// Curves the file may still unpack to.
    left: &'a mut usize,
    frames: u32,
}

impl<'a> Cut<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let out = self.b.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(out)
    }

    fn u32(&mut self) -> Option<u32> {
        let v = u32_at(self.b, self.at)?;
        self.at += 4;
        Some(v)
    }

    fn u16(&mut self) -> Option<u16> {
        let v = self.take(2)?;
        Some(u16::from_le_bytes([v[0], v[1]]))
    }

    /// Some motions hold numbers beyond all reason; none may stop a player.
    fn f32(&mut self) -> Option<f32> {
        let v = f32::from_bits(self.u32()?);
        Some(if v.is_finite() { v } else { 0.0 })
    }

    fn spend(&mut self, n: usize) -> Option<()> {
        *self.left = self.left.checked_sub(n)?;
        Some(())
    }

    /// The names in a table of `size` bytes, `n` of them.
    fn names(&mut self, n: usize, size: usize) -> Option<Vec<String>> {
        let table = self.take(size)?;
        let mut at = 0;
        let mut out = Vec::new();
        for _ in 0..n {
            let len = usize::from(*table.get(at)?);
            let name = table.get(at + 1..at + 1 + len)?;
            out.push(String::from_utf8_lossy(name).into_owned());
            at += 1 + len;
        }
        Some(out)
    }

    /// The curves of `N` channels, after the word that says how each is written.
    fn curves<const N: usize>(&mut self) -> Option<(u32, [Option<Curve>; N])> {
        self.spend(N)?;
        let flags = self.u32()?;
        let len = self.u32()? as usize;
        let end = self.at.checked_add(len)?;
        let mut out = [const { None }; N];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = match flags >> (3 * i) & 7 {
                0 => None,
                1 => Some(Curve::constant(0.0)),
                2 => Some(Curve::constant(1.0)),
                3 => Some(Curve::constant(self.f32()?)),
                4 => Some(self.keys(false)?),
                5 => Some(self.keys(true)?),
                _ => return None,
            };
        }
        (self.at == end).then_some((flags, out))
    }

    fn keys(&mut self, floats: bool) -> Option<Curve> {
        let n = self.u32()? as usize;
        let wide = self.frames > 255;
        let list = self.take(n.checked_mul(if wide { 2 } else { 1 })?)?;
        self.at = self.at.next_multiple_of(4);
        let frames: Vec<u16> = if wide {
            let pairs = list.chunks_exact(2);
            pairs.map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
        } else {
            list.iter().map(|&c| u16::from(c)).collect()
        };
        if frames.is_empty() || frames.windows(2).any(|w| w[0] >= w[1]) {
            return None;
        }
        let [scale, offset, slope_scale, slope_offset] = if floats {
            [0.0; 4]
        } else {
            [self.f32()?, self.f32()?, self.f32()?, self.f32()?]
        };
        let mut keys = Vec::with_capacity(n);
        for frame in frames {
            let (value, slope) = if floats {
                (self.f32()?, self.f32()?)
            } else {
                let part = |raw: u16| f32::from(raw) / f32::from(u16::MAX);
                (
                    part(self.u16()?) * scale + offset,
                    part(self.u16()?) * slope_scale + slope_offset,
                )
            };
            keys.push(Key {
                frame: f32::from(frame),
                value,
                in_slope: slope,
                out_slope: slope,
            });
        }
        Some(Curve {
            end: self.frames as f32,
            segments: vec![Segment {
                start: 0.0,
                interpolation: Interpolation::Hermite,
                keys,
            }],
            ..Curve::default()
        })
    }
}

/// The bones a motion moves.
fn bones(cut: &mut Cut) -> Option<Vec<Element>> {
    let (n, size) = (cut.u32()? as usize, cut.u32()? as usize);
    let names = cut.names(n, size)?;
    let mut out = Vec::new();
    for name in names {
        let (flags, curves) = cut.curves::<9>()?;
        if curves.iter().all(Option::is_none) {
            continue;
        }
        let mut curves = curves.into_iter();
        let mut axes = || -> Axes { std::array::from_fn(|_| curves.next().flatten()) };
        let value = Value::Transform(Box::new(Transform {
            scale: axes(),
            rotation: axes(),
            translation: axes(),
            half_axis: flags >> 31 == 0,
        }));
        out.push(Element { name, value });
    }
    Some(out)
}

/// The names of the materials of a section, each as often as it has elements.
fn materials(cut: &mut Cut) -> Option<Vec<String>> {
    let (n, size) = (cut.u32()? as usize, cut.u32()? as usize);
    let each: Vec<usize> = (cut.take(n.checked_mul(4)?)?.chunks_exact(4))
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]) as usize)
        .collect();
    let names = cut.names(n, size)?;
    let mut out = Vec::new();
    for (name, each) in names.into_iter().zip(each) {
        // an element takes 12 bytes
        if each > cut.b.len() / 12 {
            return None;
        }
        cut.spend(each)?;
        out.extend(std::iter::repeat_n(name, each));
    }
    Some(out)
}

/// How the texture coordinates of materials move.
fn coordinates(cut: &mut Cut) -> Option<Vec<Element>> {
    let mut out = Vec::new();
    for name in materials(cut)? {
        let unit = cut.u32()?;
        let (_, [su, sv, r, tu, tv]) = cut.curves::<5>()?;
        for (what, curves) in [
            ("Scale", vec![su, sv]),
            ("Rotate", vec![r]),
            ("Translate", vec![tu, tv]),
        ] {
            if curves.iter().any(Option::is_some) {
                out.push(Element {
                    name: format!("Materials[\"{name}\"].TextureCoordinators[{unit}].{what}"),
                    value: Value::Numbers(curves),
                });
            }
        }
    }
    Some(out)
}

/// How the constant colours of materials change.
fn colours(cut: &mut Cut) -> Option<Vec<Element>> {
    let mut out = Vec::new();
    for name in materials(cut)? {
        let number = cut.u32()?;
        let (_, curves) = cut.curves::<4>()?;
        if curves.iter().any(Option::is_some) {
            out.push(Element {
                name: format!("Materials[\"{name}\"].MaterialColor.Constant{number}"),
                value: Value::Numbers(curves.into()),
            });
        }
    }
    Some(out)
}

/// When meshes show: a bit a frame, each mesh from a new byte on.
fn meshes(cut: &mut Cut) -> Option<Vec<Element>> {
    let (n, size) = (cut.u32()? as usize, cut.u32()? as usize);
    let names = cut.names(n, size)?;
    let each = cut.frames as usize + 1;
    let all = n.checked_mul(each)?;
    cut.spend(all / FLAGS_PER_CURVE + n)?;
    let row = each.div_ceil(8);
    let bits = cut.take(n.checked_mul(row)?)?;
    let shows = |m: usize, f: usize| bits[m * row + f / 8] >> (f % 8) & 1 != 0;
    let element = |(m, name): (usize, String)| Element {
        name: format!("MeshNodeVisibilities[\"{name}\"].IsVisible"),
        value: Value::Flags(Flags {
            end: cut.frames as f32,
            values: (0..each).map(|f| shows(m, f)).collect(),
            ..Flags::default()
        }),
    };
    Some(names.into_iter().enumerate().map(element).collect())
}

/// What one motion moves, under `name`: up to three animations, of its bones, its materials and
/// its meshes. One that moves nothing is a motion of the skeleton without bones.
fn motion(b: &[u8], name: &str, left: &mut usize) -> Option<Vec<Animation>> {
    let (sections, _) = table(b)?;
    let (_, first, _) = *sections.first()?;
    let frames = u32_at(b, first)?;
    // whole numbers up to here are exact in the curves, and frames are 16 bits
    if frames > u32::from(u16::MAX) {
        return None;
    }
    let looping = b.get(first + 4..first + 6)? != [0, 0];
    let mut found: [Vec<Element>; 3] = Default::default();
    for (kind, at, len) in sections {
        let mut cut = Cut {
            b: b.get(at..at + len)?,
            at: 0,
            left,
            frames,
        };
        match kind {
            1 => found[0].extend(bones(&mut cut)?),
            3 => found[1].extend(coordinates(&mut cut)?),
            5 => found[1].extend(colours(&mut cut)?),
            6 => found[2].extend(meshes(&mut cut)?),
            _ => {}
        }
    }
    let nothing = found.iter().all(Vec::is_empty);
    let kinds = [Kind::Skeletal, Kind::Material, Kind::Visibility];
    let animations = kinds
        .into_iter()
        .zip(found)
        .filter(|(kind, elements)| !elements.is_empty() || nothing && *kind == Kind::Skeletal)
        .map(|(kind, elements)| Animation {
            name: name.to_string(),
            kind,
            frames: frames as f32,
            looping,
            elements,
        });
    Some(animations.collect())
}

/// What the motions of the file at `path` do, named by their slots in its pack ("Motion 3"), a
/// single motion by its own place in the archive around it. A motion's bones, materials and
/// meshes are animations of one name.
pub fn animations(path: &str, b: &[u8]) -> Result<Vec<Animation>, ModelError> {
    let mut left = MAX_CURVES;
    if table(b).is_some() {
        let place = path.rsplit_once(address::JOIN).map(|(_, last)| last);
        let name = match place.map(|p| (p, p.parse::<u32>())) {
            Some((_, Ok(n))) => format!("Motion {n}"),
            Some((p, _)) => format!("Motion {p}"),
            None => "Motion".to_string(),
        };
        return motion(b, &name, &mut left).ok_or_else(|| bad("the motion cannot be read"));
    }
    let slots = slots(b, b.len() as u64).ok_or_else(|| bad("no pack of motions"))?;
    let mut out = Vec::new();
    for (i, (slot, at)) in slots.iter().enumerate() {
        let end = slots.get(i + 1).map_or(b.len(), |(_, next)| *next);
        let read = motion(&b[*at..end], &format!("Motion {slot}"), &mut left);
        out.extend(read.ok_or_else(|| bad(format!("motion {slot} cannot be read")))?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::GfCurve::{Floats, Is, Keys, One, Rest, Zero};
    use crate::testing::{
        GfCurve, gf_anim, gf_anim_bones, gf_anim_materials, gf_anim_meshes, gf_anims,
    };
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

    const REST: [GfCurve; 9] = [const { Rest }; 9];

    /// A bone at rest but for some of its channels.
    fn bone(changes: &[(usize, GfCurve)]) -> [GfCurve; 9] {
        let mut out = REST;
        for (i, c) in changes {
            out[*i] = c.clone();
        }
        out
    }

    fn whole() -> Vec<u8> {
        let keys = vec![(0, -1.0, 0.0), (4, 3.0, 0.5), (20, 1.0, 0.0)];
        gf_anim(
            20,
            true,
            &[
                gf_anim_bones(
                    20,
                    &[
                        ("hips", false, REST),
                        (
                            "arm",
                            true,
                            bone(&[(0, One), (3, Is(1.5)), (4, Zero), (6, Keys(keys.clone()))]),
                        ),
                        ("tail", false, bone(&[(5, Is(FRAC_PI_4))])),
                    ],
                ),
                gf_anim_materials(
                    20,
                    3,
                    &[(
                        "eye",
                        vec![
                            (0, vec![Rest, Rest, Rest, Is(0.5), Floats(keys)]),
                            (2, vec![Is(2.0), One, Zero, Rest, Rest]),
                        ],
                    )],
                ),
                gf_anim_materials(20, 5, &[("eye", vec![(4, vec![One, Zero, Is(0.5), One])])]),
                gf_anim_meshes(&[
                    ("shut", (0..=20).map(|f| f >= 5).collect()),
                    ("open", (0..=20).map(|f| f < 5).collect()),
                ]),
                (7, vec![0; 4]),
            ],
        )
    }

    #[test]
    fn each_mesh_starts_on_a_byte() {
        let mut b = Vec::new();
        [2u32, 4].iter().for_each(|w| b.extend(w.to_le_bytes()));
        b.extend([1, b'a', 1, b'b']);
        // five flags each: the first never shows, the second always
        b.extend([0x00, 0x1F, 0, 0]);
        let read = animations("a", &gf_anim(4, false, &[(6, b)])).unwrap();
        for (element, shows) in read[0].elements.iter().zip([false, true]) {
            let Value::Flags(flags) = &element.value else {
                panic!("no flags")
            };
            assert_eq!(flags.values, [shows; 5], "{}", element.name);
        }
    }

    #[test]
    fn every_code_reads_as_the_module_says() {
        let b = whole();
        assert_eq!(count(&b, b.len() as u64), Some(1));
        let read = animations("0000/romfs/a/0/0/1::0005::3", &b).unwrap();
        let kinds: Vec<Kind> = read.iter().map(|a| a.kind).collect();
        assert_eq!(kinds, [Kind::Skeletal, Kind::Material, Kind::Visibility]);
        assert!(read.iter().all(|a| a.name == "Motion 3"));
        assert!(read.iter().all(|a| a.looping && a.frames == 20.0));
        let bones = &read[0].elements;
        assert_eq!((bones.len(), bones[0].name.as_str()), (2, "arm"));
        let Value::Transform(arm) = &bones[0].value else {
            panic!("{bones:?}")
        };
        let at = |c: &Option<Curve>, frame| c.as_ref().map(|c: &Curve| c.at(frame));
        assert_eq!(at(&arm.scale[0], 7.0), Some(1.0));
        assert_eq!(at(&arm.scale[1], 7.0), None);
        assert_eq!(at(&arm.rotation[0], 7.0), Some(1.5));
        assert_eq!(at(&arm.rotation[1], 7.0), Some(0.0));
        assert!(!arm.half_axis);
        for (frame, v) in [(0.0, -1.0), (4.0, 3.0), (20.0, 1.0), (30.0, 1.0)] {
            let x = at(&arm.translation[0], frame).unwrap();
            assert!((x - v).abs() < 1e-3, "{frame}: {x}");
        }
        let key = arm.translation[0].as_ref().unwrap().segments[0].keys[1];
        assert!((key.out_slope - 0.5).abs() < 1e-3);
        let names: Vec<&str> = read[1].elements.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Materials[\"eye\"].TextureCoordinators[0].Translate",
                "Materials[\"eye\"].TextureCoordinators[2].Scale",
                "Materials[\"eye\"].TextureCoordinators[2].Rotate",
                "Materials[\"eye\"].MaterialColor.Constant4",
            ]
        );
        let Value::Numbers(moved) = &read[1].elements[0].value else {
            panic!("{names:?}")
        };
        assert_eq!(
            (at(&moved[0], 1.0), at(&moved[1], 4.0)),
            (Some(0.5), Some(3.0))
        );
        let Value::Flags(shut) = &read[2].elements[0].value else {
            panic!("no flags")
        };
        let Value::Flags(open) = &read[2].elements[1].value else {
            panic!("no flags")
        };
        assert_eq!(
            (shut.at(4.0), shut.at(5.0), shut.values.len()),
            (false, true, 21)
        );
        assert_eq!(
            (open.at(4.0), open.at(5.0), open.at(20.0)),
            (true, false, false)
        );
    }

    #[test]
    fn a_rotation_is_an_axis_as_long_as_half_the_angle() {
        let read = animations("a", &whole()).unwrap();
        assert_eq!(read[0].name, "Motion");
        let mut model = crate::scene::Model::default();
        model.bones.push(crate::scene::Bone {
            name: "tail".into(),
            rotation: [1.0, 1.0, 1.0],
            scale: [1.0; 3],
            ..Default::default()
        });
        let moved = crate::pose::apply(&model, &[&read[0]], 0.0);
        let [x, y, z] = moved.bones[0].rotation;
        assert!(x.abs() < 1e-5 && y.abs() < 1e-5, "{x} {y}");
        assert!((z - FRAC_PI_2).abs() < 1e-5, "{z}");
        // no angle at all is no axis to divide by
        let still = Transform {
            rotation: [Some(Curve::constant(0.0)), None, None],
            half_axis: true,
            ..Transform::default()
        };
        assert_eq!(still.axis_at(3.0), Some([0.0, 0.0, 0.0, 1.0]));
    }

    #[test]
    fn a_long_motion_counts_its_frames_in_two_bytes() {
        let keys = Keys(vec![(0, 0.0, 0.0), (299, 4.0, 0.0), (300, 0.0, 0.0)]);
        let moved = gf_anim_bones(300, &[("hips", false, bone(&[(6, keys)]))]);
        let read = animations("a", &gf_anim(300, false, &[moved])).unwrap();
        assert!(!read[0].looping);
        let Value::Transform(t) = &read[0].elements[0].value else {
            panic!("no bone")
        };
        let x = t.translation[0].as_ref().unwrap();
        assert!((x.at(299.0) - 4.0).abs() < 1e-3);
        assert_eq!(x.end, 300.0);
    }

    #[test]
    fn a_pack_names_its_motions_by_their_slots() {
        let still = gf_anim(3, false, &[]);
        let mut b = gf_anims(&[None, Some(whole()), None, Some(still)]);
        assert_eq!(count(&b, b.len() as u64), Some(2));
        let read = animations("0000/romfs/a/0/0/1::0005::3", &b).unwrap();
        let names: Vec<&str> = read.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Motion 1", "Motion 1", "Motion 1", "Motion 3"]);
        assert!(read[3].elements.is_empty());
        // zeros may follow, nothing else, and a pack of nothing is none
        b.extend([0; 0x40]);
        assert!(is_motions(&b, b.len() as u64));
        assert!(!is_motions(&b[..0x14], b.len() as u64));
        let empty = gf_anims(&[None, None]);
        assert!(!is_motions(&empty, empty.len() as u64));
        let one = gf_anim(3, false, &[]);
        assert!(!is_motions(&one, one.len() as u64 + 0x80));
    }

    #[test]
    fn damaged_files_are_refused_and_never_panic() {
        let one = whole();
        let pack = gf_anims(&[Some(gf_anim(3, false, &[])), Some(one.clone())]);
        for b in [&one, &pack] {
            for n in 0..b.len() {
                let _ = (animations("a", &b[..n]), count(&b[..n], b.len() as u64));
            }
            for at in 0..b.len() {
                for with in [0xFF, 0x7F, 0] {
                    let mut b = b.clone();
                    b[at] = with;
                    let _ = (animations("a", &b), count(&b, b.len() as u64));
                }
            }
            for at in (0..b.len() - 4).step_by(4) {
                let mut b = b.clone();
                b[at..at + 4].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
                let _ = animations("a", &b);
            }
        }
    }

    #[test]
    fn a_motion_that_unpacks_to_too_much_is_refused() {
        // three bits a channel, all of them constants without a byte of their own
        let many: Vec<(&str, bool, [GfCurve; 9])> =
            vec![("b", false, [const { One }; 9]); MAX_CURVES / 9 + 1];
        let b = gf_anim(1, false, &[gf_anim_bones(1, &many)]);
        assert!(animations("a", &b).is_err());
    }
}
