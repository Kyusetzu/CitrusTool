//! The motions of Pokémon X, Y, Omega Ruby and Alpha Sapphire: a pack of one skeleton and the
//! motions that move it, beside the BCH model whose bones they name.
//!
//! A pack is a count (u32), a place for every slot and the end (u32 each, 0 for an empty slot),
//! then the slots. Slot 0 is the skeleton: how many bones it has with its nameless origin (u8), a
//! byte, three bytes a bone (its parent, flags, how many bones hang on it with itself), the names
//! and the rest pose. Every other slot is a motion: how many codes (u16), how many frames (u16),
//! the codes (three bits each, eight to three bytes), then the frames of the keys, then their
//! values. The first two codes are 0; the others go bone by bone through translation, rotation
//! and scale, x, y and z:
//!
//! | Code | |
//! |---:|---|
//! | 0 | 0.0 |
//! | 1 | the whole vector stays as the model has it |
//! | 2, 3, 4 | a quarter, a half, three quarters of a turn |
//! | 5 | a value |
//! | 6 | keys without slopes |
//! | 7 | keys with slopes, per second at 30 frames |
//!
//! Keys leave out that they start at frame 0 and end at the last. A motion says nothing of
//! looping, nor its name: in a Pokémon's pack the material animations beside it do
//! ([`in_pack`]).

use std::collections::BTreeMap;
use std::f32::consts::{FRAC_PI_2, PI};

use citrustool_archive::pack::pack;

use crate::ModelError;
use crate::anim::{
    Animation, Axes, Curve, Element, Interpolation, Key, Kind, Segment, Transform, Value,
};

const WHAT: &str = "GF motions";
/// More slots than this are not looked for (the games have 273 at most).
const MAX_SLOTS: usize = 0x1000;
/// What one pack may unpack to, in curves and keys.
const MAX_KEYS: usize = 1 << 20;
/// The zeros a pack may end with.
const PADDING: usize = 0x80;
/// Slopes are per second, curves count in frames.
const RATE: f32 = 30.0;

fn bad(why: impl Into<String>) -> ModelError {
    ModelError::format(WHAT, why)
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Where each slot of the pack that starts as `head` and is `len` bytes long starts and ends
/// (nothing for an empty one); `None` when it is none, or `head` ends before the skeleton's bones.
fn slots(head: &[u8], len: u64) -> Option<Vec<Option<(usize, usize)>>> {
    let n = u32_at(head, 0)? as usize;
    if !(2..=MAX_SLOTS).contains(&n) {
        return None;
    }
    let first = 4 * (n + 2);
    if u32_at(head, 4)? as usize != first {
        return None;
    }
    let mut out = vec![None; n];
    let mut open = (0, first);
    for i in 1..=n {
        let at = u32_at(head, 4 + 4 * i)? as usize;
        if at == 0 && i < n {
            continue;
        }
        if at <= open.1 {
            return None;
        }
        out[open.0] = Some((open.1, at));
        open = (i, at);
    }
    let len = usize::try_from(len).ok()?;
    if open.1 > len || len - open.1 >= PADDING {
        return None;
    }
    // each bone hangs on an earlier one; those on the origin hold all of them, one after another
    let count = usize::from(*head.get(first)?).checked_sub(1)?;
    let hang = head.get(first + 2..first + 2 + 3 * count)?;
    let bone = |i: usize| (usize::from(hang[3 * i]), usize::from(hang[3 * i + 2]));
    if (0..count).any(|i| bone(i).0 > i) {
        return None;
    }
    let mut next = 0;
    while next < count {
        let (parent, with_it) = bone(next);
        if parent != 0 || with_it == 0 {
            return None;
        }
        next += with_it;
    }
    (count > 0 && next == count).then_some(out)
}

/// How many motions and bones the pack has that starts as `head` and is `len` bytes long; `None`
/// when it is none.
pub fn counts(head: &[u8], len: u64) -> Option<(usize, usize)> {
    let slots = slots(head, len)?;
    let bones = usize::from(head[slots[0]?.0]) - 1;
    Some((slots.iter().skip(1).flatten().count(), bones))
}

/// Whether something `len` bytes long that starts as `head` is a pack of motions.
pub fn is_motions(head: &[u8], len: u64) -> bool {
    counts(head, len).is_some()
}

/// What the models call the skeleton's nameless first bone.
const ORIGIN: &str = "Origin";

/// The names of the skeleton's bones.
fn bones(b: &[u8]) -> Option<Vec<String>> {
    let count = usize::from(*b.first()?).checked_sub(1)?;
    let mut rest = b.get(2 + 3 * count..)?;
    let mut out = vec![ORIGIN.to_string()];
    for _ in 0..count {
        let end = rest.iter().position(|&c| c == 0)?;
        out.push(String::from_utf8_lossy(&rest[..end]).into_owned());
        rest = &rest[end + 1..];
    }
    Some(out)
}

/// What a channel does before its keys are read.
enum Channel {
    Rest,
    Is(f32),
    Stored,
    Keys { frames: Vec<u16>, slopes: bool },
}

/// The curves of a motion, by bone: its frames and three axes each of
/// translation, rotation and scale.
fn motion(b: &[u8], bones: usize, keys: &mut usize) -> Option<(u16, Vec<[Axes; 3]>)> {
    // two codes that say nothing, then at most one a channel
    let count = Some(usize::from(u16_at(b, 0)?)).filter(|&n| n <= 2 + 9 * bones)?;
    let frames = u16_at(b, 2)?;
    let mut at = 4 + 3 * count.div_ceil(8);
    let packed = b.get(4..at)?;
    let code = |i: usize| {
        let bits = &packed[i / 8 * 3..i / 8 * 3 + 3];
        let word = u32::from_le_bytes([bits[0], bits[1], bits[2], 0]);
        word >> (3 * (i % 8)) & 7
    };
    let mut channels = Vec::with_capacity(count + 2);
    for i in 2..count {
        let whole = channels.len() % 3 == 0;
        let channel = match code(i) {
            0 => Channel::Is(0.0),
            1 if whole => {
                channels.extend([Channel::Rest, Channel::Rest, Channel::Rest]);
                continue;
            }
            1 => return None,
            2 => Channel::Is(FRAC_PI_2),
            3 => Channel::Is(PI),
            4 => Channel::Is(3.0 * FRAC_PI_2),
            5 => Channel::Stored,
            c => {
                let mut list = vec![0];
                let wide = frames > 255;
                let one = |at: &mut usize| -> Option<u16> {
                    let v = if wide {
                        u16_at(b, *at)?
                    } else {
                        u16::from(*b.get(*at)?)
                    };
                    *at += if wide { 2 } else { 1 };
                    Some(v)
                };
                if wide {
                    at = at.next_multiple_of(2);
                }
                let inner = usize::from(one(&mut at)?);
                *keys = keys.checked_sub(inner + 2)?;
                for _ in 0..inner {
                    list.push(one(&mut at)?);
                }
                list.push(frames);
                if list.windows(2).any(|w| w[0] >= w[1]) {
                    return None;
                }
                Channel::Keys {
                    frames: list,
                    slopes: c == 7,
                }
            }
        };
        // a constant takes no byte of the file but its code
        *keys = keys.checked_sub(1)?;
        channels.push(channel);
    }
    at = at.next_multiple_of(4);
    let mut value = || {
        let v = f32::from_bits(u32_at(b, at)?);
        at += 4;
        // some motions hold numbers beyond all reason; none may stop a player
        Some(if v.is_finite() { v } else { 0.0 })
    };
    let mut curves = Vec::with_capacity(channels.len());
    for c in channels {
        curves.push(match c {
            Channel::Rest => None,
            Channel::Is(v) => Some(Curve::constant(v)),
            Channel::Stored => Some(Curve::constant(value()?)),
            Channel::Keys {
                frames: list,
                slopes,
            } => {
                let mut keys = Vec::with_capacity(list.len());
                for frame in list {
                    let v = value()?;
                    let slope = if slopes { value()? / RATE } else { 0.0 };
                    keys.push(Key {
                        frame: f32::from(frame),
                        value: v,
                        in_slope: slope,
                        out_slope: slope,
                    });
                }
                Some(Curve {
                    end: f32::from(frames),
                    segments: vec![Segment {
                        start: 0.0,
                        interpolation: Interpolation::Hermite,
                        keys,
                    }],
                    ..Curve::default()
                })
            }
        });
    }
    if at != b.len() || curves.len() % 9 != 0 {
        return None;
    }
    let mut curves = curves.into_iter();
    let mut out = Vec::new();
    while curves.len() > 0 {
        let mut axes = || -> Axes { std::array::from_fn(|_| curves.next().flatten()) };
        out.push([axes(), axes(), axes()]);
    }
    Some((frames, out))
}

/// The motions of a pack by slot, named by it ("Motion 3"); `keys` is what they may still
/// unpack to.
fn motions(b: &[u8], keys: &mut usize) -> Result<BTreeMap<usize, Animation>, ModelError> {
    let slots = slots(b, b.len() as u64).ok_or_else(|| bad("no pack of motions"))?;
    let part = |(from, to): (usize, usize)| &b[from..to];
    let bones = slots[0]
        .and_then(|s| bones(part(s)))
        .ok_or_else(|| bad("the skeleton cannot be read"))?;
    let mut out = BTreeMap::new();
    for (i, slot) in slots.iter().enumerate().skip(1) {
        let Some(slot) = slot else { continue };
        let broken = || bad(format!("motion {i} cannot be read"));
        let (frames, moved) = motion(part(*slot), bones.len(), keys).ok_or_else(broken)?;
        if moved.len() != bones.len() {
            return Err(broken());
        }
        let elements = bones
            .iter()
            .zip(moved)
            .filter(|(_, m)| m.iter().flatten().any(Option::is_some))
            .map(|(name, [translation, rotation, scale])| Element {
                name: name.clone(),
                value: Value::Transform(Box::new(Transform {
                    scale,
                    rotation,
                    translation,
                    half_axis: false,
                })),
            })
            .collect();
        let animation = Animation {
            name: format!("Motion {i}"),
            kind: Kind::Skeletal,
            frames: f32::from(frames),
            looping: false,
            elements,
        };
        out.insert(i, animation);
    }
    Ok(out)
}

/// The motions of a pack, in the order of its slots.
pub fn animations(b: &[u8]) -> Result<Vec<Animation>, ModelError> {
    Ok(motions(b, &mut { MAX_KEYS })?.into_values().collect())
}

/// What plays in a Game Freak pack (`b`) of two letters: the motions in it and the animations of
/// its BCH files. A Pokémon's pack holds its motions first, then something else, then four equal
/// runs, of visibility, two of material animations and of sounds, one place a motion: what lies
/// there has the motion's name. Their curves do not say where they lie: the pack's address is
/// not the BCH's, so nothing is changed through it. `None` when it is no such pack.
pub fn in_pack(b: &[u8]) -> Option<Vec<Animation>> {
    let members = pack(b)?.members;
    let run = members.len().checked_sub(2).filter(|n| n % 4 == 0);
    let mut out = Vec::new();
    let mut keys = MAX_KEYS;
    for (place, range) in members.iter().enumerate() {
        let member = &b[range.clone()];
        if citrustool_h3d::is_bch(member) {
            let mut read = crate::bch::animations(member).unwrap_or_default();
            read.iter_mut().for_each(Animation::detach);
            out.extend(read);
            continue;
        }
        let Ok(mut found) = motions(member, &mut keys) else {
            continue;
        };
        if let Some(run) = run.map(|n| n / 4).filter(|&n| place == 0 && n > 0) {
            for (slot, motion) in &mut found {
                let name = (0..3)
                    .filter(|_| *slot <= run)
                    .filter_map(|r| members.get(1 + slot + r * run))
                    .find_map(|m| crate::bch::animation_name(&b[m.clone()]));
                if let Some(name) = name {
                    motion.name = name;
                }
            }
        }
        out.extend(found.into_values());
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::GfChannel::{Is, Keys, Rest, Slopes, Turn, Zero};
    use crate::testing::{GfChannel, gf_motion, gf_motions};
    use citrustool_archive::testing::pack_bytes;

    const BONES: [(u8, &str); 3] = [(0, "hips"), (1, "arm"), (0, "tail")];

    /// Three channels nine times over: the origin and [`BONES`] at rest but for the arm.
    fn arm(translation: Vec<GfChannel>, rotation: Vec<GfChannel>) -> Vec<GfChannel> {
        let mut out = vec![Rest; 6];
        out.extend(translation);
        out.extend(rotation);
        out.extend(vec![Rest; 4]);
        out
    }

    fn moved<'a>(a: &'a Animation, bone: &str) -> &'a Transform {
        let e = a.elements.iter().find(|e| e.name == bone).unwrap();
        let Value::Transform(t) = &e.value else {
            panic!("{e:?}")
        };
        t
    }

    #[test]
    fn every_code_reads_as_the_module_says() {
        let first = gf_motion(
            20,
            &arm(
                vec![Zero, Is(2.5), Keys(vec![(0, 1.0), (5, 3.0), (20, 1.0)])],
                vec![
                    Turn(1),
                    Turn(2),
                    Slopes(vec![(0, 0.0, 30.0), (20, 1.0, -60.0)]),
                ],
            ),
        );
        let b = gf_motions(
            &BONES,
            &[Some(first), None, Some(gf_motion(7, &vec![Rest; 12]))],
        );
        assert_eq!(counts(&b, b.len() as u64), Some((2, 3)));
        let read = animations(&b).unwrap();
        let names: Vec<(&str, f32)> = read.iter().map(|a| (a.name.as_str(), a.frames)).collect();
        assert_eq!(names, [("Motion 1", 20.0), ("Motion 3", 7.0)]);
        assert!(read[1].elements.is_empty());
        assert_eq!(read[0].elements.len(), 1);
        let t = moved(&read[0], "arm");
        let at = |axes: &Axes, frame: f32| -> Vec<f32> {
            axes.iter().map(|c| c.as_ref().unwrap().at(frame)).collect()
        };
        assert_eq!(at(&t.translation, 0.0), [0.0, 2.5, 1.0]);
        assert_eq!(at(&t.translation, 5.0), [0.0, 2.5, 3.0]);
        assert_eq!(at(&t.rotation, 20.0), [FRAC_PI_2, PI, 1.0]);
        assert!(t.scale.iter().all(Option::is_none));
        // slopes are a second's: 30 a second are 1 a frame
        let keys = &t.rotation[2].as_ref().unwrap().segments[0].keys;
        assert_eq!((keys[0].out_slope, keys[1].in_slope), (1.0, -2.0));
        // the origin moves by the name models give it, and three quarters of a turn
        let mut whole = vec![Rest; 12];
        whole.splice(1..2, [Turn(3), Zero, Zero]);
        let b = gf_motions(&BONES, &[Some(gf_motion(1, &whole))]);
        let read = animations(&b).unwrap();
        assert_eq!(
            at(&moved(&read[0], ORIGIN).rotation, 0.0),
            [3.0 * FRAC_PI_2, 0.0, 0.0]
        );
    }

    #[test]
    fn a_long_motion_counts_its_frames_in_two_bytes() {
        // wide numbers start on an even place: 14 codes end on one, 20 do not
        for moved_too in [Vec::new(), vec![Zero; 6]] {
            let keys = Keys(vec![(0, 0.0), (299, 4.0), (300, 0.0)]);
            let mut c = moved_too.clone();
            c.extend(vec![Rest; 6 - moved_too.len() / 3]);
            c.extend([Zero, Zero, keys]);
            c.extend(vec![Rest; 5]);
            let b = gf_motions(&BONES, &[Some(gf_motion(300, &c))]);
            let read = animations(&b).unwrap();
            assert_eq!(read[0].frames, 300.0);
            let z = moved(&read[0], "arm").translation[2].as_ref().unwrap();
            assert_eq!((z.at(299.0), z.end), (4.0, 300.0));
        }
    }

    #[test]
    fn a_pack_may_end_in_zeros_and_nothing_else() {
        let b = gf_motions(&BONES, &[Some(gf_motion(7, &vec![Rest; 12]))]);
        let mut padded = b.clone();
        padded.resize(b.len() + PADDING - 1, 0);
        assert!(is_motions(&padded, padded.len() as u64));
        padded.push(0);
        assert!(!is_motions(&padded, padded.len() as u64));
        // the head alone tells, the length given apart
        assert!(is_motions(&b[..60], b.len() as u64));
        assert!(!is_motions(b"", 0));
    }

    #[test]
    fn a_pack_unpacks_to_a_bounded_number_of_curves() {
        // a constant is three bits in the file and a whole curve in memory
        let still = || Some(gf_motion(7, &vec![Zero; 36]));
        let b = gf_motions(&BONES, &[still(), still()]);
        assert!(motions(&b, &mut 72).is_ok());
        assert!(motions(&b, &mut 71).is_err());
        // no more codes than the bones have channels
        let b = gf_motions(&BONES, &[Some(gf_motion(7, &vec![Rest; 15]))]);
        assert!(animations(&b).is_err());
    }

    #[test]
    fn a_damaged_pack_fails_and_never_panics() {
        let motion = gf_motion(
            20,
            &arm(
                vec![Zero, Is(2.5), Keys(vec![(0, 1.0), (5, 3.0), (20, 1.0)])],
                vec![
                    Turn(1),
                    Turn(2),
                    Slopes(vec![(0, 0.0, 30.0), (20, 1.0, -60.0)]),
                ],
            ),
        );
        let b = gf_motions(
            &BONES,
            &[Some(motion), Some(gf_motion(300, &vec![Rest; 12]))],
        );
        assert!(animations(&b).is_ok());
        for n in 0..b.len() {
            assert!(animations(&b[..n]).is_err(), "{n}");
        }
        for at in 0..b.len() {
            for v in [0, 1, 0x7F, 0xFF] {
                let mut broken = b.clone();
                broken[at] = v;
                let _ = animations(&broken);
                let _ = in_pack(&pack_bytes(b"PB", 4, &[&broken]));
            }
        }
        // a value that is no number stops nothing
        let c = arm(vec![Zero, Zero, Is(f32::NAN)], vec![Rest]);
        let read = animations(&gf_motions(&BONES, &[Some(gf_motion(3, &c))])).unwrap();
        let z = moved(&read[0], "arm").translation[2].as_ref().unwrap();
        assert_eq!(z.at(0.0), 0.0);
        // a skeleton that does not fit the motion's channels
        let b = gf_motions(&BONES[..2], &[Some(gf_motion(3, &vec![Rest; 12]))]);
        assert!(animations(&b).unwrap_err().to_string().contains("motion 1"));
    }

    #[test]
    fn a_pokemons_motions_take_the_names_of_what_lies_beside_them() {
        let still = |n: usize| gf_motions(&BONES, &vec![Some(gf_motion(7, &vec![Rest; 12])); n]);
        let named = |name: &str| {
            let mut s = citrustool_h3d::testing::animated_scene();
            s.models.clear();
            s.luts.clear();
            s.animations.retain(|a| a.slot == 9);
            s.animations[0].name = name.to_string();
            citrustool_h3d::testing::scene(0x21, 15, &[], &s)
        };
        // two places a run: visibility, material, material, sounds
        let (a, b) = (named("wait"), named("walk"));
        let pack = |motions: &[u8]| {
            pack_bytes(
                b"PB",
                4,
                &[motions, b"else", b"", b"", b"", &b, &a, b"", b"snd", b"snd"],
            )
        };
        let names = |b: &[u8]| -> Vec<(String, Kind)> {
            let read = in_pack(b).unwrap();
            read.into_iter().map(|a| (a.name, a.kind)).collect()
        };
        let motion = |n: &str| (n.to_string(), Kind::Skeletal);
        let material = |n: &str| (n.to_string(), Kind::Material);
        assert_eq!(
            names(&pack(&still(3))),
            [
                motion("wait"),
                motion("walk"),
                // a motion past the run has nothing beside it
                motion("Motion 3"),
                material("walk"),
                material("wait"),
            ]
        );
        // a pack of another build names nothing
        let other = pack_bytes(b"MM", 4, &[&still(1), &a]);
        assert_eq!(names(&other), [motion("Motion 1"), material("wait")]);
        assert!(in_pack(&still(1)).is_none(), "no pack of two letters");
    }
}
