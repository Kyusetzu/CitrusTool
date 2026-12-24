//! CGFX animations: dictionaries 9 to 13 of the DATA block. An animation is a list of elements,
//! each naming what it moves and holding curves, baked frames or flags. What the names mean to a
//! model is the business of [`crate::pose`].

use std::cell::Cell;
use std::sync::Arc;

use crate::ModelError;
use crate::bin::Reader;
use crate::cgfx::{bad, data_block};

/// More keys or frames than any real curve: a broken count must not ask for all memory.
const MAX_KEYS: usize = 1 << 20;
/// What one file may unpack to, in keys, flags, frames and names. A curve is small on disk, but any
/// number of elements can link to the same one.
const MAX_UNPACKED: usize = 1 << 24;
/// Frames of one animation, far beyond any real one. Exports and pictures run through them all.
const MAX_FRAMES: f32 = 65536.0;
/// More stretches than a curve would have.
const MAX_SEGMENTS: usize = 1 << 12;
/// The DATA block's dictionaries of animations.
const FIRST_DICT: usize = 9;

/// What an animation drives, from the dictionary that holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Skeletal,
    Material,
    Visibility,
    Camera,
    Light,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::Skeletal,
        Kind::Material,
        Kind::Visibility,
        Kind::Camera,
        Kind::Light,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Kind::Skeletal => "skeleton",
            Kind::Material => "material",
            Kind::Visibility => "visibility",
            Kind::Camera => "camera",
            Kind::Light => "light",
        }
    }
}

/// What a curve does outside its range.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    None,
    Repeat,
    Mirror,
    /// Repeats, each round going on from where the last one ended.
    Relative,
}

impl Repeat {
    fn of(code: u8) -> Repeat {
        match code {
            1 => Repeat::Repeat,
            2 => Repeat::Mirror,
            3 => Repeat::Relative,
            _ => Repeat::None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Interpolation {
    Step,
    Linear,
    #[default]
    Hermite,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Key {
    pub frame: f32,
    pub value: f32,
    pub in_slope: f32,
    pub out_slope: f32,
}

/// A stretch of a curve, with keys of one way of running. Their frames count from the animation's
/// start, though the file counts them from the segment's.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Segment {
    pub start: f32,
    pub interpolation: Interpolation,
    pub keys: Vec<Key>,
}

/// One number over time. A constant is a curve of one key.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Curve {
    pub start: f32,
    pub end: f32,
    pub before: Repeat,
    pub after: Repeat,
    pub segments: Vec<Segment>,
    /// What it plays is held inside this range (BCH colours, as the game clamps them).
    pub clamp: Option<[f32; 2]>,
    /// Where a BCH curve is stored, so that its keys can be written back; None for CGFX curves
    /// and BCH constants.
    pub origin: Option<CurveOrigin>,
}

/// A BCH curve's place: its slot (8 skeletal, 9 material), the animation's place in the slot,
/// the element's place in the animation and the channel's place in the element, as
/// [`citrustool_h3d::KeyEdit`] takes them. Its keys are counted as [`Curve::segments`] list them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CurveOrigin {
    pub slot: u8,
    pub animation: usize,
    pub element: usize,
    pub channel: usize,
}

/// Where a frame falls inside a range, and how many whole rounds lie before it.
fn wrap(frame: f32, start: f32, end: f32, before: Repeat, after: Repeat) -> (f32, f32) {
    let span = end - start;
    if span <= 0.0 || !frame.is_finite() {
        return (frame, 0.0);
    }
    let repeat = if frame < start {
        before
    } else if frame > end {
        after
    } else {
        return (frame, 0.0);
    };
    if repeat == Repeat::None {
        return (frame.clamp(start, end), 0.0);
    }
    let rounds = ((frame - start) / span).floor();
    let inside = frame - start - rounds * span;
    let inside = if repeat == Repeat::Mirror && (rounds as i64).rem_euclid(2) == 1 {
        span - inside
    } else {
        inside
    };
    (start + inside, rounds)
}

impl Curve {
    pub(crate) fn constant(value: f32) -> Curve {
        Curve {
            segments: vec![Segment {
                keys: vec![Key {
                    value,
                    ..Key::default()
                }],
                ..Segment::default()
            }],
            ..Curve::default()
        }
    }

    pub fn at(&self, frame: f32) -> f32 {
        let (frame, rounds) = wrap(frame, self.start, self.end, self.before, self.after);
        let inside = self.inside(frame);
        let relative = (frame >= self.start && self.after == Repeat::Relative && rounds > 0.0)
            || (self.before == Repeat::Relative && rounds < 0.0);
        let v = if relative {
            inside + rounds * (self.inside(self.end) - self.inside(self.start))
        } else {
            inside
        };
        match self.clamp {
            Some([low, high]) => v.clamp(low, high),
            None => v,
        }
    }

    fn inside(&self, frame: f32) -> f32 {
        // where two overlap, the later one has it
        let after = self.segments.partition_point(|s| s.start <= frame);
        match self.segments.get(after.saturating_sub(1)) {
            Some(segment) => segment.at(frame),
            None => 0.0,
        }
    }
}

impl Segment {
    fn at(&self, frame: f32) -> f32 {
        let keys = &self.keys;
        let Some(last) = keys.last() else { return 0.0 };
        let next = keys.partition_point(|k| k.frame <= frame);
        if next == 0 {
            return keys[0].value;
        }
        if next == keys.len() {
            return last.value;
        }
        let (a, b) = (&keys[next - 1], &keys[next]);
        let span = b.frame - a.frame;
        if span <= 0.0 {
            return a.value;
        }
        let t = (frame - a.frame) / span;
        match self.interpolation {
            Interpolation::Step => a.value,
            Interpolation::Linear => a.value + (b.value - a.value) * t,
            Interpolation::Hermite => {
                let (t2, t3) = (t * t, t * t * t);
                a.value * (2.0 * t3 - 3.0 * t2 + 1.0)
                    + b.value * (3.0 * t2 - 2.0 * t3)
                    + span * (a.out_slope * (t3 - 2.0 * t2 + t) + b.in_slope * (t3 - t2))
            }
        }
    }
}

/// Three axes, each with or without a curve.
pub type Axes = [Option<Curve>; 3];

/// Flags over time, one per frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Flags {
    pub start: f32,
    pub end: f32,
    pub before: Repeat,
    pub after: Repeat,
    pub values: Vec<bool>,
}

impl Flags {
    pub fn at(&self, frame: f32) -> bool {
        let (frame, _) = wrap(frame, self.start, self.end, self.before, self.after);
        let last = self.values.len().saturating_sub(1);
        let index = (frame - self.start).max(0.0) as usize;
        self.values.get(index.min(last)).copied().unwrap_or(true)
    }
}

/// A bone's frames as they were baked: one list per part, a single entry when constant, empty when
/// the part does not move.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Baked {
    pub scale: Vec<[f32; 3]>,
    /// X, Y, Z, W.
    pub rotation: Vec<[f32; 4]>,
    pub translation: Vec<[f32; 3]>,
}

/// Where a frame falls in a list of `len` baked values: the value at, the next and how far between.
/// A frame before the start (or not a number) plays the first; one past the end holds the last.
fn place(len: usize, frame: f32) -> Option<(usize, usize, f32)> {
    let last = len.checked_sub(1)?;
    let frame = if frame.is_nan() { 0.0 } else { frame.max(0.0) };
    let at = (frame as usize).min(last);
    let next = (at + 1).min(last);
    Some((at, next, (frame - at as f32).clamp(0.0, 1.0)))
}

fn sample<const N: usize>(list: &[[f32; N]], frame: f32) -> Option<[f32; N]> {
    let (at, next, t) = place(list.len(), frame)?;
    let mut out = list[at];
    for (o, b) in out.iter_mut().zip(&list[next]) {
        *o += (*b - *o) * t;
    }
    Some(out)
}

/// One baked channel at a frame, as the pose plays it; nothing is 0.
pub(crate) fn sample_one(values: &[f32], frame: f32) -> f32 {
    place(values.len(), frame).map_or(0.0, |(at, next, t)| {
        values[at] + (values[next] - values[at]) * t
    })
}

#[cfg(test)]
mod place_tests {
    use super::*;

    #[test]
    fn baked_frames_outside_hold_their_end() {
        let values = [1.0, 2.0, 4.0];
        assert_eq!(sample_one(&values, f32::NAN), 1.0);
        assert_eq!(sample_one(&values, -3.0), 1.0);
        assert_eq!(sample_one(&values, 1.5), 3.0);
        assert_eq!(sample_one(&values, f32::INFINITY), 4.0);
        assert_eq!(
            sample(&[[1.0f32], [2.0], [4.0]], f32::INFINITY),
            Some([4.0])
        );
        assert_eq!(sample_one(&[], 1.0), 0.0);
    }
}

impl Baked {
    pub fn scale_at(&self, frame: f32) -> Option<[f32; 3]> {
        sample(&self.scale, frame)
    }

    pub fn translation_at(&self, frame: f32) -> Option<[f32; 3]> {
        sample(&self.translation, frame)
    }

    /// Between two frames the shorter way round, of unit length.
    pub fn rotation_at(&self, frame: f32) -> Option<[f32; 4]> {
        let last = self.rotation.len().checked_sub(1)?;
        let frame = frame.max(0.0);
        let at = (frame as usize).min(last);
        let (a, mut b) = (self.rotation[at], self.rotation[(at + 1).min(last)]);
        if a.iter().zip(&b).map(|(x, y)| x * y).sum::<f32>() < 0.0 {
            b = b.map(|v| -v);
        }
        let t = (frame - at as f32).clamp(0.0, 1.0);
        let mut q = [0.0; 4];
        for i in 0..4 {
            q[i] = a[i] + (b[i] - a[i]) * t;
        }
        let length = q.iter().map(|v| v * v).sum::<f32>().sqrt();
        Some(if length > 1e-6 {
            q.map(|v| v / length)
        } else {
            [0.0, 0.0, 0.0, 1.0]
        })
    }
}

/// A bone's curves: its scale, its rotation and its translation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Transform {
    pub scale: Axes,
    pub rotation: Axes,
    pub translation: Axes,
    /// The rotation is an axis as long as half the angle, not Euler angles. An axis without a
    /// curve is 0 then.
    pub half_axis: bool,
}

impl Transform {
    /// The rotation at `frame` as X, Y, Z, W, where it is an axis ([`Self::half_axis`]) and turns.
    pub fn axis_at(&self, frame: f32) -> Option<[f32; 4]> {
        if !self.half_axis || self.rotation.iter().all(Option::is_none) {
            return None;
        }
        let v = (self.rotation.each_ref()).map(|c| c.as_ref().map_or(0.0, |c| c.at(frame)));
        let half = v.iter().map(|v| v * v).sum::<f32>().sqrt();
        let (sin, cos) = half.sin_cos();
        // sin(x) / x is 1 at 0
        let part = if half > 1e-6 { sin / half } else { 1.0 };
        Some([v[0] * part, v[1] * part, v[2] * part, cos])
    }
}

/// What an element holds.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// One to four numbers: a float, a vector or a colour.
    Numbers(Vec<Option<Curve>>),
    Flags(Flags),
    Transform(Box<Transform>),
    Baked(Baked),
    /// A curve picking from a list of textures.
    Texture {
        index: Curve,
        /// One list for all that pick from it.
        names: Arc<[String]>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// A bone's name, or a path such as `Materials["m"].MaterialColor.Diffuse`.
    pub name: String,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Animation {
    pub name: String,
    pub kind: Kind,
    pub frames: f32,
    pub looping: bool,
    pub elements: Vec<Element>,
}

impl Animation {
    /// Forgets where its curves lie in the file, so that none of them is changed there.
    pub(crate) fn detach(&mut self) {
        for e in &mut self.elements {
            let curves: Vec<&mut Curve> = match &mut e.value {
                Value::Numbers(v) => v.iter_mut().flatten().collect(),
                Value::Transform(t) => [&mut t.scale, &mut t.rotation, &mut t.translation]
                    .into_iter()
                    .flatten()
                    .flatten()
                    .collect(),
                Value::Texture { index, .. } => vec![index],
                Value::Flags(_) | Value::Baked(_) => Vec::new(),
            };
            curves.into_iter().for_each(|c| c.origin = None);
        }
    }
}

/// What is left of [`MAX_UNPACKED`] while a file is read.
struct Budget(Cell<usize>);

impl Budget {
    fn spend(&self, n: usize) -> Option<()> {
        self.0.set(self.0.get().checked_sub(n)?);
        Some(())
    }
}

/// Every animation of a CGFX file.
pub fn animations(bytes: &[u8]) -> Result<Vec<Animation>, ModelError> {
    let r = Reader::new(bytes);
    let data = data_block(&r)?;
    let budget = Budget(Cell::new(MAX_UNPACKED));
    let mut out = Vec::new();
    for (i, kind) in Kind::ALL.into_iter().enumerate() {
        let at = data + 8 + (FIRST_DICT + i) * 8;
        let dict = r
            .dict(at)
            .ok_or_else(|| bad("an animations' dictionary cannot be read"))?;
        for (name, at) in dict {
            out.push(animation(&r, &budget, kind, &name, at).ok_or_else(|| {
                bad(format!(
                    "the {} animation {name} cannot be read",
                    kind.word()
                ))
            })?);
        }
    }
    Ok(out)
}

fn animation(r: &Reader, budget: &Budget, kind: Kind, name: &str, at: usize) -> Option<Animation> {
    if r.slice(at, 4)? != b"CANM" {
        return None;
    }
    let frames = r.f32(at + 0x14)?;
    if !frames.is_finite() || !(0.0..=MAX_FRAMES).contains(&frames) {
        return None;
    }
    let mut elements = Vec::new();
    for (_, e) in r.dict(at + 0x18)? {
        budget.spend(1)?;
        if let Some(element) = element(r, budget, e)? {
            elements.push(element);
        }
    }
    Some(Animation {
        name: name.to_string(),
        kind,
        frames,
        looping: r.u32(at + 0x10)? == 1,
        elements,
    })
}

/// `None` when broken, `Some(None)` for a kind nothing here uses.
fn element(r: &Reader, budget: &Budget, at: usize) -> Option<Option<Element>> {
    let flags = r.u32(at)?;
    let name = r.name(at + 4)?;
    let content = at + 12;
    let value = match r.u32(at + 8)? {
        0 => Value::Numbers(numbers(r, budget, content, flags, 1)?),
        2 => Value::Flags(boolean(r, budget, content)?),
        3 => Value::Numbers(numbers(r, budget, content, flags, 2)?),
        4 => Value::Numbers(numbers(r, budget, content, flags, 3)?),
        5 => transform(r, budget, content, flags)?,
        6 => Value::Numbers(numbers(r, budget, content, flags, 4)?),
        7 => texture(r, budget, content, flags)?,
        8 => Value::Baked(baked(r, budget, content, flags)?),
        _ => return Some(None),
    };
    Some(Some(Element { name, value }))
}

/// A word of an element's content: nothing, a number in place, or a link to a curve.
fn word(
    r: &Reader,
    budget: &Budget,
    at: usize,
    constant: bool,
    absent: bool,
) -> Option<Option<Curve>> {
    if absent {
        return Some(None);
    }
    if constant {
        let value = r.f32(at)?;
        return value.is_finite().then(|| Some(Curve::constant(value)));
    }
    curve(r, budget, r.pointer(at)?).map(Some)
}

fn numbers(
    r: &Reader,
    budget: &Budget,
    at: usize,
    flags: u32,
    n: usize,
) -> Option<Vec<Option<Curve>>> {
    (0..n)
        .map(|i| {
            word(
                r,
                budget,
                at + 4 * i,
                flags >> i & 1 != 0,
                flags >> (n + i) & 1 != 0,
            )
        })
        .collect()
}

fn transform(r: &Reader, budget: &Budget, at: usize, flags: u32) -> Option<Value> {
    // the seventh word would be a rotation's W, which Euler angles do not have
    let part = |first: usize| -> Option<Axes> {
        let mut out: Axes = Default::default();
        for (i, slot) in out.iter_mut().enumerate() {
            let w = first + i;
            *slot = word(
                r,
                budget,
                at + 4 * w,
                flags >> (6 + w) & 1 != 0,
                flags >> (16 + w) & 1 != 0,
            )?;
        }
        Some(out)
    };
    Some(Value::Transform(Box::new(Transform {
        scale: part(0)?,
        rotation: part(3)?,
        translation: part(7)?,
        half_axis: false,
    })))
}

fn curve(r: &Reader, budget: &Budget, group: usize) -> Option<Curve> {
    let start = r.f32(group)?;
    let end = r.f32(group + 4)?;
    if !start.is_finite() || !end.is_finite() {
        return None;
    }
    let (before, after) = (Repeat::of(r.u8(group + 8)?), Repeat::of(r.u8(group + 9)?));
    let shell = Curve {
        start,
        end,
        before,
        after,
        ..Curve::default()
    };
    if r.u32(group + 12)? & 2 != 0 {
        let value = r.f32(group + 16)?;
        return value.is_finite().then(|| Curve {
            ..Curve::constant(value)
        });
    }
    let list = r.u32(group + 16)? as usize;
    if list > MAX_SEGMENTS {
        return None;
    }
    let segments = (0..list)
        .map(|i| segment(r, budget, r.pointer(group + 20 + 4 * i)?))
        .collect::<Option<Vec<Segment>>>()?;
    Some(Curve { segments, ..shell })
}

fn segment(r: &Reader, budget: &Budget, c: usize) -> Option<Segment> {
    let start = r.f32(c)?;
    if !start.is_finite() {
        return None;
    }
    let format = r.u32(c + 8)?;
    if format & 1 != 0 {
        // one value, where the count of keys would be
        let value = r.f32(c + 12)?;
        return value.is_finite().then(|| Segment {
            start,
            keys: vec![Key {
                frame: start,
                value,
                ..Key::default()
            }],
            ..Segment::default()
        });
    }
    let count = r.u32(c + 12)? as usize;
    if count > MAX_KEYS {
        return None;
    }
    budget.spend(count)?;
    let code = format >> 5;
    let size = [16, 8, 6, 12, 6, 4, 8, 4].get(code as usize).copied()?;
    let scaled = !matches!(code, 0 | 3 | 6);
    let (scale, offset, frame_scale) = if scaled {
        (r.f32(c + 20)?, r.f32(c + 24)?, r.f32(c + 28)?)
    } else {
        (1.0, 0.0, 1.0)
    };
    let first = c + if scaled { 32 } else { 20 };
    r.slice(first, count.checked_mul(size)?)?;
    let mut keys = Vec::with_capacity(count);
    for i in 0..count {
        let k = key(r, first + i * size, code)?;
        let k = Key {
            frame: start + k.frame * frame_scale,
            value: k.value * scale + offset,
            ..k
        };
        let finite = [k.frame, k.value, k.in_slope, k.out_slope];
        if finite.iter().any(|v| !v.is_finite()) {
            return None;
        }
        keys.push(k);
    }
    Some(Segment {
        start,
        interpolation: if code < 6 {
            Interpolation::Hermite
        } else if format & 4 != 0 {
            Interpolation::Linear
        } else {
            Interpolation::Step
        },
        keys,
    })
}

/// A key in one of the eight formats, before its scale.
fn key(r: &Reader, at: usize, code: u32) -> Option<Key> {
    let u24 = |at: usize| -> Option<u32> {
        let b = r.slice(at, 3)?;
        Some(u32::from(b[0]) | u32::from(b[1]) << 8 | u32::from(b[2]) << 16)
    };
    let i16_at = |at: usize| r.u16(at).map(|v| f32::from(v as i16));
    // twelve bits with a sign, in thirty-seconds
    let slope5 = |bits: u32| (((bits << 20) as i32) >> 20) as f32 / 32.0;
    let key = |frame: f32, value: f32, a: f32, b: f32| Key {
        frame,
        value,
        in_slope: a,
        out_slope: b,
    };
    Some(match code {
        0 => key(r.f32(at)?, r.f32(at + 4)?, r.f32(at + 8)?, r.f32(at + 12)?),
        1 => {
            let both = r.u32(at)?;
            key(
                (both & 0xFFF) as f32,
                (both >> 12) as f32,
                i16_at(at + 4)? / 256.0,
                i16_at(at + 6)? / 256.0,
            )
        }
        2 => {
            let slopes = u24(at + 3)?;
            key(
                f32::from(r.u8(at)?),
                f32::from(r.u16(at + 1)?),
                slope5(slopes),
                slope5(slopes >> 12),
            )
        }
        3 => {
            let slope = r.f32(at + 8)?;
            key(r.f32(at)?, r.f32(at + 4)?, slope, slope)
        }
        4 => {
            let slope = i16_at(at + 4)? / 256.0;
            key(
                f32::from(r.u16(at)?) / 32.0,
                f32::from(r.u16(at + 2)?),
                slope,
                slope,
            )
        }
        5 => {
            let both = u24(at + 1)?;
            let slope = slope5(both >> 12);
            key(f32::from(r.u8(at)?), (both & 0xFFF) as f32, slope, slope)
        }
        6 => key(r.f32(at)?, r.f32(at + 4)?, 0.0, 0.0),
        _ => {
            let both = r.u32(at)?;
            key((both & 0xFFF) as f32, (both >> 12) as f32, 0.0, 0.0)
        }
    })
}

fn boolean(r: &Reader, budget: &Budget, at: usize) -> Option<Flags> {
    let group = r.pointer(at)?;
    let start = r.f32(group)?;
    let end = r.f32(group + 4)?;
    if !start.is_finite() || !end.is_finite() {
        return None;
    }
    let bits = r.pointer(group + 12)?;
    // a range of nothing is a constant: its one flag still follows
    let count = ((end - start).max(1.0) as usize).min(MAX_KEYS);
    budget.spend(count)?;
    r.slice(bits, count.div_ceil(32) * 4)?;
    let values = (0..count)
        .map(|i| Some(r.u32(bits + i / 32 * 4)? >> (i % 32) & 1 != 0))
        .collect::<Option<Vec<bool>>>()?;
    Some(Flags {
        start,
        end,
        before: Repeat::of(r.u8(group + 8)?),
        after: Repeat::of(r.u8(group + 9)?),
        values,
    })
}

fn texture(r: &Reader, budget: &Budget, at: usize, flags: u32) -> Option<Value> {
    let index = word(r, budget, at, flags & 1 != 0, flags & 2 != 0)?.unwrap_or_default();
    let links = r.pointers(at + 4)?;
    let names = links
        .into_iter()
        .map(|t| {
            let name = r.name(t + 0x18)?;
            // any number of links can name one long text
            budget.spend(1 + name.len() / 16)?;
            Some(name)
        })
        .collect::<Option<_>>()?;
    Some(Value::Texture { index, names })
}

fn frames<const N: usize>(r: &Reader, budget: &Budget, at: usize) -> Option<Vec<[f32; N]>> {
    let (start, end) = (r.f32(at)?, r.f32(at + 4)?);
    if !start.is_finite() || !end.is_finite() {
        return None;
    }
    let constant = r.u32(at + 12)? != 0;
    let count = if constant {
        1
    } else {
        (end - start).max(0.0) as usize
    };
    if count > MAX_KEYS {
        return None;
    }
    budget.spend(count)?;
    let stride = N * 4 + 4;
    r.slice(at + 16, count.checked_mul(stride)?)?;
    (0..count)
        .map(|i| {
            let mut v = [0.0; N];
            for (c, slot) in v.iter_mut().enumerate() {
                *slot = r.f32(at + 16 + i * stride + c * 4)?;
                if !slot.is_finite() {
                    return None;
                }
            }
            Some(v)
        })
        .collect()
}

fn baked(r: &Reader, budget: &Budget, at: usize, flags: u32) -> Option<Baked> {
    let mut out = Baked::default();
    if flags & (1 << 4) == 0 {
        out.rotation = frames(r, budget, r.pointer(at)?)?;
    }
    if flags & (1 << 3) == 0 {
        out.translation = frames(r, budget, r.pointer(at + 4)?)?;
    }
    if flags & (1 << 5) == 0 {
        out.scale = frames(r, budget, r.pointer(at + 8)?)?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    fn one_curve(format: u32, linear: bool, repeat: u8, keys: &[testing::TestKey]) -> Curve {
        let list = animations(&testing::cgfx_curve(format, linear, repeat, keys)).unwrap();
        let Value::Numbers(n) = &list[0].elements[0].value else {
            panic!("a number");
        };
        n[0].clone().unwrap()
    }

    #[test]
    fn every_key_format_gives_its_keys_back() {
        // whole frames and values fit all eight; the stored form differs
        let keys = [[1.0, 3.0, 0.5, 0.5], [9.0, 5.0, -0.25, -0.25]];
        for format in 0..6 {
            let c = one_curve(format, false, 0, &keys);
            let s = &c.segments[0];
            assert_eq!(s.interpolation, Interpolation::Hermite, "{format}");
            assert_eq!(s.keys.len(), 2, "{format}");
            assert_eq!(s.keys[1].frame, 9.0, "{format}");
            assert_eq!(s.keys[1].value, 5.0, "{format}");
            assert_eq!(s.keys[1].in_slope, -0.25, "{format}");
            assert_eq!(s.keys[1].out_slope, -0.25, "{format}");
            assert_eq!(s.keys[0].out_slope, 0.5, "{format}");
        }
        for format in [6, 7] {
            for (linear, interpolation) in
                [(true, Interpolation::Linear), (false, Interpolation::Step)]
            {
                let c = one_curve(format, linear, 0, &keys);
                assert_eq!(c.segments[0].interpolation, interpolation);
                assert_eq!(c.segments[0].keys[1].value, 5.0, "{format}");
            }
        }
    }

    #[test]
    fn two_slopes_stay_apart() {
        let keys = [[1.0, 3.0, 0.5, -0.5], [9.0, 5.0, 1.5, -1.5]];
        for format in 0..3 {
            let c = one_curve(format, false, 0, &keys);
            let k = &c.segments[0].keys;
            assert_eq!(k[0].in_slope, 0.5, "{format}");
            assert_eq!(k[0].out_slope, -0.5, "{format}");
            assert_eq!(k[1].in_slope, 1.5, "{format}");
            assert_eq!(k[1].out_slope, -1.5, "{format}");
        }
    }

    fn line(interpolation: Interpolation, before: Repeat, after: Repeat) -> Curve {
        Curve {
            start: 0.0,
            end: 10.0,
            before,
            after,
            clamp: None,
            origin: None,
            segments: vec![Segment {
                start: 0.0,
                interpolation,
                keys: vec![
                    Key {
                        frame: 0.0,
                        value: 1.0,
                        ..Key::default()
                    },
                    Key {
                        frame: 10.0,
                        value: 3.0,
                        ..Key::default()
                    },
                ],
            }],
        }
    }

    #[test]
    fn a_curve_of_several_segments_runs_through_them_all() {
        // keys count from their segment's start; each has its own way of running
        let bytes = testing::cgfx_segments(&[
            (
                0.0,
                6,
                true,
                vec![[0.0, 0.0, 0.0, 0.0], [10.0, 10.0, 0.0, 0.0]],
            ),
            (
                10.0,
                6,
                false,
                vec![[0.0, 10.0, 0.0, 0.0], [2.0, 20.0, 0.0, 0.0]],
            ),
            (
                15.0,
                0,
                false,
                vec![[0.0, 30.0, 1.0, 1.0], [10.0, 40.0, 1.0, 1.0]],
            ),
            (30.0, testing::ONE_VALUE, false, vec![[0.0, 50.0, 0.0, 0.0]]),
        ]);
        let list = animations(&bytes).unwrap();
        let Value::Numbers(n) = &list[0].elements[0].value else {
            panic!("a number");
        };
        let c = n[0].as_ref().unwrap();
        assert_eq!(c.segments.len(), 4);
        assert_eq!(c.segments[2].keys[1].frame, 25.0);
        assert!((c.at(5.0) - 5.0).abs() < 1e-5, "straight");
        assert_eq!(c.at(11.0), 10.0, "steps");
        assert_eq!(c.at(12.0), 20.0, "steps on");
        assert_eq!(c.at(14.0), 20.0, "holds to the next");
        assert!(
            (c.at(20.0) - 35.0).abs() < 1e-4,
            "a straight line by its slopes"
        );
        assert_eq!(c.at(28.0), 40.0, "holds to the next");
        assert_eq!(c.at(99.0), 50.0, "a segment of one value");
    }

    #[test]
    fn curves_step_run_straight_and_ease() {
        let step = line(Interpolation::Step, Repeat::None, Repeat::None);
        assert_eq!(step.at(9.9), 1.0);
        assert_eq!(step.at(10.0), 3.0);
        let straight = line(Interpolation::Linear, Repeat::None, Repeat::None);
        assert!((straight.at(2.5) - 1.5).abs() < 1e-5);
        let ease = line(Interpolation::Hermite, Repeat::None, Repeat::None);
        assert!((ease.at(5.0) - 2.0).abs() < 1e-5);
        assert!(ease.at(2.5) < 1.5, "flat slopes start slowly");
    }

    #[test]
    fn hermite_follows_its_slopes() {
        let mut c = line(Interpolation::Hermite, Repeat::None, Repeat::None);
        let k = &mut c.segments[0].keys;
        k[0].value = 0.0;
        k[1].value = 10.0;
        k[0].out_slope = 1.0;
        k[1].in_slope = 1.0;
        for frame in [1.0, 3.5, 7.0] {
            assert!((c.at(frame) - frame).abs() < 1e-4, "a straight line");
        }
    }

    #[test]
    fn outside_its_range_a_curve_does_what_it_says() {
        let hold = line(Interpolation::Linear, Repeat::None, Repeat::None);
        assert_eq!(hold.at(-5.0), 1.0);
        assert_eq!(hold.at(50.0), 3.0);
        let again = line(Interpolation::Linear, Repeat::Repeat, Repeat::Repeat);
        assert!((again.at(12.5) - 1.5).abs() < 1e-5);
        assert!((again.at(-7.5) - 1.5).abs() < 1e-5);
        let mirror = line(Interpolation::Linear, Repeat::None, Repeat::Mirror);
        assert!((mirror.at(12.5) - 2.5).abs() < 1e-5);
        let on = line(Interpolation::Linear, Repeat::Relative, Repeat::Relative);
        assert!((on.at(12.5) - 3.5).abs() < 1e-5, "goes on from 3");
        assert!((on.at(-2.5) - 0.5).abs() < 1e-5, "and back from 1");
    }

    #[test]
    fn a_curve_without_keys_or_range_stays_calm() {
        assert_eq!(Curve::default().at(3.0), 0.0);
        let mut c = line(Interpolation::Hermite, Repeat::Repeat, Repeat::Repeat);
        c.end = c.start;
        assert_eq!(c.at(f32::NAN), 1.0);
        let k = &mut c.segments[0].keys;
        k[1].frame = k[0].frame;
        assert_eq!(c.at(0.0), 3.0);
    }

    #[test]
    fn the_animations_of_a_file_come_back() {
        let list = animations(&testing::cgfx_animated()).unwrap();
        let wave = list.iter().find(|a| a.name == "wave").unwrap();
        assert_eq!(wave.kind, Kind::Skeletal);
        assert_eq!(wave.frames, 10.0);
        assert!(wave.looping);
        let arm = wave.elements.iter().find(|e| e.name == "arm").unwrap();
        let Value::Transform(t) = &arm.value else {
            panic!("a transform");
        };
        let Transform {
            scale,
            rotation,
            translation,
            half_axis,
        } = &**t;
        assert!(!half_axis);
        assert_eq!(scale[0].as_ref().unwrap().at(4.0), 3.0);
        assert!(scale[1].is_none() && scale[2].is_none());
        assert!(rotation[0].is_none() && rotation[1].is_none());
        assert!((rotation[2].as_ref().unwrap().at(5.0) - 0.5).abs() < 1e-5);
        assert_eq!(translation[1].as_ref().unwrap().at(0.0), 2.0);
        assert!(translation[0].is_none() && translation[2].is_none());
        let root = wave.elements.iter().find(|e| e.name == "root").unwrap();
        let Value::Baked(baked) = &root.value else {
            panic!("baked");
        };
        assert!(baked.scale.is_empty(), "absent");
        assert_eq!(baked.rotation.len(), 2);
        assert_eq!(baked.translation_at(7.0), Some([0.0, 5.0, 0.0]));

        let shine = list.iter().find(|a| a.name == "shine").unwrap();
        assert_eq!(shine.kind, Kind::Material);
        assert!(!shine.looping);
        let swap = shine
            .elements
            .iter()
            .find(|e| e.name.contains("Mappers[0]"))
            .unwrap();
        let Value::Texture { index, names } = &swap.value else {
            panic!("a texture");
        };
        assert_eq!(names[..], ["skin", "other"]);
        assert_eq!(index.at(1.0), 0.0);
        assert_eq!(index.at(2.0), 1.0);
        let fixed = shine
            .elements
            .iter()
            .find(|e| e.name.contains("Mappers[1]"))
            .unwrap();
        let Value::Texture { index, names } = &fixed.value else {
            panic!("a texture");
        };
        assert_eq!(names[..], ["held"]);
        assert_eq!(index.at(5.0), 0.0);
        let colour = shine
            .elements
            .iter()
            .find(|e| e.name.ends_with(".Diffuse"))
            .unwrap();
        let Value::Numbers(rgba) = &colour.value else {
            panic!("numbers");
        };
        assert_eq!(rgba.len(), 4);
        assert!(rgba[..3].iter().all(Option::is_none));
        assert!((rgba[3].as_ref().unwrap().at(2.0) - 0.5).abs() < 1e-5);

        let blink = list.iter().find(|a| a.name == "blink").unwrap();
        assert_eq!(blink.kind, Kind::Visibility);
        let Value::Flags(constant) = &blink.elements[0].value else {
            panic!("flags");
        };
        assert_eq!(constant.values, [false]);
        assert!(!constant.at(3.0));
        let Value::Flags(pattern) = &blink.elements[1].value else {
            panic!("flags");
        };
        assert_eq!(pattern.values, [true, false, true, false]);
        assert!(pattern.at(2.0) && !pattern.at(3.0));
    }

    #[test]
    fn baked_rotations_take_the_short_way_and_stay_whole() {
        let b = Baked {
            rotation: vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, -1.0]],
            ..Baked::default()
        };
        assert_eq!(b.rotation_at(0.5), Some([0.0, 0.0, 0.0, 1.0]));
        let b = Baked {
            rotation: vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 0.0]],
            ..Baked::default()
        };
        let q = b.rotation_at(0.5).unwrap();
        assert!((q.iter().map(|v| v * v).sum::<f32>() - 1.0).abs() < 1e-5);
        assert_eq!(b.rotation_at(99.0), Some([0.0, 0.0, 1.0, 0.0]));
        assert_eq!(Baked::default().rotation_at(1.0), None);
    }

    #[test]
    fn a_file_without_animations_has_none() {
        assert!(animations(&testing::cgfx_model()).unwrap().is_empty());
    }

    #[test]
    fn broken_files_give_errors_not_panics() {
        let good = testing::cgfx_animated();
        for at in 0..good.len() {
            for flip in [0xFF, 0x80, 0x01] {
                let mut bytes = good.clone();
                bytes[at] ^= flip;
                let _ = animations(&bytes);
            }
        }
        for len in 0..good.len() {
            let _ = animations(&good[..len]);
        }
    }

    #[test]
    fn one_curve_named_many_times_is_refused_for_what_it_would_unpack_to() {
        // four megabytes on disk, tens of millions of keys in memory
        let bytes = testing::cgfx_aliased_animation(1 << 20, 64);
        assert!(bytes.len() < 1 << 23);
        assert!(animations(&bytes).is_err());
        assert_eq!(
            animations(&testing::cgfx_aliased_animation(4, 3)).unwrap()[0]
                .elements
                .len(),
            3
        );
    }

    #[test]
    fn an_absurd_length_is_refused() {
        let mut bytes = testing::cgfx_curve(6, true, 0, &[[0.0, 1.0, 0.0, 0.0]]);
        let at = bytes.windows(4).position(|w| w == b"CANM").unwrap();
        bytes[at + 0x14..at + 0x18].copy_from_slice(&1e9f32.to_le_bytes());
        assert!(animations(&bytes).is_err());
        bytes[at + 0x14..at + 0x18].copy_from_slice(&60000f32.to_le_bytes());
        assert!(animations(&bytes).is_ok());
    }
}
