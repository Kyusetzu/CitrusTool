//! Animations (slots 8–13, survey §9 and §11). An animation item (24 bytes)
//! holds its name (+0), raw flags (+4), its frame count (+8, f32) and a kind-0 table of
//! elements with its count (+12, +16); +20 is raw.
//!
//! An element opens with its name (+0), a u16 target code (+4), a u16 value type (+6) and the
//! channel flags (+8); its payload words follow, a fixed number per type (0: 1, 2: 2, 3: 3,
//! 4: 9, 5: 4, 6: 1, 7: 3, 8: 4). Each word is a kind-0 offset, an f32 constant or 0:
//! - type 4 (skeletal transform): scale x, y, z, rotation x, y, z (radians), translation x, y,
//!   z; bits 6–8, 9–11 and 13–15 mark a constant, and any bit of 0x70000, 0x380000 and
//!   0x1C00000 makes its whole group absent;
//! - types 0, 2, 5 and 6 (float, vec2, RGBA, int): channel k is constant with bit k and absent
//!   with bit 8 + k;
//! - type 7 (baked transform): scale (+12), rotation (+16), translation (+20), each a kind-0
//!   offset; bits 2, 1 and 0 mark the offset as pointing to 3, 4 or 3 constant floats, bits 5,
//!   4 and 3 mark the part absent. A track is f32 start (+0), f32 end (+4), a raw u32 (+8) and a
//!   kind-0 offset (+12) to one value per frame (end − start + 1 of them): 3 floats for scale
//!   and translation, 4 for rotation, a quaternion x, y, z, w (the game's quaternion-to-matrix
//!   routine takes the fourth float as the scalar);
//! - type 8 (slot 10) is `raw`.
//!
//! A curve of 0x21 and 0x22 (36 bytes) holds the start and end frames (+0, +4), the pre- and
//! post-repeat modes (+8, +9: 0 hold, 1 repeat, 2 mirror), its index (+10), the interpolation
//! (+12: 0 step, 1 linear, 2 Hermite), the key format (+13, 0–7), the key count (+14), the
//! value scale and offset (+16, +20), the frame scale (+24), 1 / (end − start) (+28) and a
//! kind-0 offset to the keys (+32). The key layouts are in [`key`].
//!
//! In 0x08, 0x07, 0x04 and 0x20 (survey §13.1) a curve word points at a 20-byte wrapper: start
//! and end (+0, +4), the repeat modes (+8, +9), the index (+10), a kind-0 offset to its
//! segments (+12) and their count (+16). A segment (32 bytes) holds its start and end (+0, +4),
//! interpolation (+8), key format (+9: 0–7 as above, or 8, a constant), key count (+10),
//! 1 / (end − start) (+12), value scale, value offset and frame scale (+16–+24) and a kind-0
//! offset to its keys (+28; the constant's f32 in format 8). Its key frames count from its own
//! start; the segments touch, and a frame plays in the first one whose end lies past it.
//!
//! Slots 8 (skeletal) and 9 (material) are read in every version ([`crate::support`]); slot
//! 10's payloads and slots 11–13 are `raw`. In 0x07, 0x20 and 0x04 the items of slot 10 are
//! listed, in 0x08 with their elements' headers ([`animation_items`]).

use std::collections::HashMap;
use std::sync::Arc;

use crate::items::{Ctx, gate, raw};
use crate::{Bch, H3dError, Listing, Slot};

/// What one read of a file may decode in all, in elements, keys and track frames: no real file
/// comes near, and it keeps a file whose tables name one element over and over small.
pub const MAX_UNPACKED: u64 = 1 << 24;
/// Frames of one material animation, far beyond any real one (the samples reach 90,000).
pub const MAX_FRAMES: f32 = (1 << 20) as f32;
/// Frames of one skeletal animation: export steps through every frame and keeps each pose, so
/// they get the bound CGFX animations have.
pub const MAX_SKELETAL_FRAMES: f32 = 65536.0;
/// Frames of one type-7 track, whose values are unpacked one per frame.
pub const MAX_TRACK: f32 = 65536.0;

/// One animation of slot 8 or 9.
#[derive(Debug, Clone, PartialEq)]
pub struct H3dAnimation {
    pub name: String,
    /// +8.
    pub frames: f32,
    pub elements: Vec<H3dElement>,
    /// +4 and +20 as (offset, word).
    pub raw: Vec<(u32, u32)>,
}

/// One element of an animation.
#[derive(Debug, Clone, PartialEq)]
pub struct H3dElement {
    /// A bone's name in slot 8, a material's in slot 9; empty where the element has none (some
    /// 0x07 material elements), which names nothing to play.
    pub name: String,
    pub target: u16,
    /// The value type (+6).
    pub kind: u16,
    pub flags: u32,
    pub value: H3dValue,
}

/// What an element's payload holds.
#[derive(Debug, Clone, PartialEq)]
pub enum H3dValue {
    /// Types 0, 2, 5 and 6: 1, 2, 4 or 1 channels.
    Channels(Vec<Channel>),
    /// Type 4: scale x, y, z, rotation x, y, z, translation x, y, z.
    Transform(Box<[Channel; 9]>),
    /// Type 7.
    Baked(Box<H3dBaked>),
}

/// One channel of an element.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Channel {
    #[default]
    Absent,
    Constant(f32),
    Curve(Arc<H3dCurve>),
    /// A word whose state disagrees with its flags (a curve that is not relocated, or a
    /// constant that is): the survey's residual of type 4. It is not played.
    Unmatched(u32),
}

/// A curve with its keys decoded: frames are absolute (each segment's start included), values
/// scaled. 0x21 and 0x22 store one segment in the curve's own header; the older versions a list
/// of segments that touch (survey §13.1).
#[derive(Debug, Clone, PartialEq)]
pub struct H3dCurve {
    pub start: f32,
    pub end: f32,
    /// +8, +9: the pre- and post-repeat modes, 0 hold, 1 repeat, 2 mirror (survey §13.2).
    pub before: u8,
    pub after: u8,
    pub index: u16,
    /// At least one, in order; one in 0x21 and 0x22.
    pub segments: Vec<H3dSegment>,
}

impl H3dCurve {
    /// Every key of every segment, in order.
    pub fn keys(&self) -> impl Iterator<Item = &H3dKey> {
        self.segments.iter().flat_map(|s| &s.keys)
    }
}

/// A stretch of a curve with its own keys: the whole curve in 0x21 and 0x22.
#[derive(Debug, Clone, PartialEq)]
pub struct H3dSegment {
    pub start: f32,
    pub end: f32,
    /// 0 step, 1 linear, 2 Hermite.
    pub interpolation: u8,
    /// The key format 0–7, or 8: a constant (older versions), one key at the segment's start.
    pub format: u8,
    /// The value scale and offset of the quantised formats, as stored.
    pub value_scale: f32,
    pub value_offset: f32,
    /// The frame scale of the quantised formats, as stored (format 4 stores frames in 1/32 of
    /// it).
    pub frame_scale: f32,
    pub keys: Vec<H3dKey>,
}

/// One key. The slopes are in value units per frame (Hermite tangents), 0 in the formats
/// without one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct H3dKey {
    pub frame: f32,
    pub value: f32,
    pub in_slope: f32,
    pub out_slope: f32,
}

/// Type 7's three parts, each absent (`None`), constant or a track.
#[derive(Debug, Clone, PartialEq)]
pub struct H3dBaked {
    pub scale: Option<Part>,
    /// Quaternions x, y, z, w.
    pub rotation: Option<Part>,
    pub translation: Option<Part>,
}

/// A part of a type-7 element: 3 or 4 floats, constant or per frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Constant(Vec<f32>),
    Track(Arc<Track>),
}

/// A per-frame track: values for frames start, start + 1, …, end, `width` floats each.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub start: f32,
    pub end: f32,
    /// +8.
    pub raw: u32,
    pub width: usize,
    pub values: Vec<f32>,
}

/// An animation item of a compat value whose curves are not read ([`crate::animation_listing`]).
#[derive(Debug, Clone, PartialEq)]
pub struct H3dAnimationItem {
    pub name: String,
    /// +8.
    pub frames: f32,
    /// The element count (+16).
    pub count: u32,
    /// The elements' headers, where they are read (0x08).
    pub elements: Option<Vec<H3dElementHead>>,
    /// +4 and +20 as (offset, word).
    pub raw: Vec<(u32, u32)>,
}

/// An element's header (survey §9.2): its name, target code, value type and channel flags.
#[derive(Debug, Clone, PartialEq)]
pub struct H3dElementHead {
    /// None where the word is not a name (as in slots 11–13 of 0x22).
    pub name: Option<String>,
    pub target: u16,
    pub kind: u16,
    pub flags: u32,
}

/// One listed item by its name, read or failed by itself.
pub type NamedItem = (String, Result<H3dAnimationItem, H3dError>);

/// The items of animation slot `slot` where [`crate::animation_listing`] lists them, each read
/// or failed by itself: their names, frame counts and element counts, and in 0x08 their
/// elements' headers, whose value type must have a known payload size. Everywhere else the
/// slot is refused as not read yet.
pub fn animation_items(bch: &Bch, slot: Slot) -> Result<Vec<NamedItem>, H3dError> {
    let compat = bch.header().compat;
    let Some(listing) = crate::animation_listing(compat, slot) else {
        return Err(H3dError::NotReadYet { compat, slot });
    };
    // which slot a 14-slot header leaves out is not known: past 9 nothing is listed there
    if bch.slot_count() != 15 && matches!(slot, Slot::Raw(10..)) {
        return Err(H3dError::NotReadYet { compat, slot });
    }
    let entries = bch.entries(slot)?;
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let mut r = Reader {
        old: bch.header().compat < 0x21,
        ctx: Ctx::new(bch),
        budget: MAX_UNPACKED,
        frames: MAX_FRAMES,
        curves: HashMap::new(),
        tracks: HashMap::new(),
    };
    Ok(entries
        .into_iter()
        .map(|e| {
            let a = r.item(e.offset, &e.name, listing == Listing::Headers);
            (e.name, a)
        })
        .collect())
}

/// The payload words of each value type (survey §9.2); type 1 has no known layout.
fn payload_words(kind: u16) -> Option<u32> {
    Some(match kind {
        0 | 6 => 1,
        2 => 2,
        3 => 3,
        4 => 9,
        5 | 8 => 4,
        7 => 3,
        _ => return None,
    })
}

/// The bytes of one key of each format (survey §9.3).
const KEY_SIZE: [u32; 8] = [16, 8, 6, 12, 6, 4, 8, 4];

/// Type 4's constant bit of each channel, and the mask that makes its group absent.
const TRANSFORM_CONSTANT: [u32; 9] = [6, 7, 8, 9, 10, 11, 13, 14, 15];
const TRANSFORM_ABSENT: [u32; 3] = [0x70000, 0x38_0000, 0x1C0_0000];

/// One item of an animation slot by its name, read or failed by itself.
pub type NamedAnimation = (String, Result<H3dAnimation, H3dError>);

/// The animations of slot `slot` (8 or 9) of a BCH, in the order of the slot, each read or
/// failed by itself; slots the gate table does not read are refused as not read yet.
pub fn animations(bch: &Bch, slot: Slot) -> Result<Vec<NamedAnimation>, H3dError> {
    gate(bch, slot)?;
    let entries = bch.entries(slot)?;
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let mut r = Reader {
        old: bch.header().compat < 0x21,
        ctx: Ctx::new(bch),
        budget: MAX_UNPACKED,
        frames: if slot == Slot::Raw(8) {
            MAX_SKELETAL_FRAMES
        } else {
            MAX_FRAMES
        },
        curves: HashMap::new(),
        tracks: HashMap::new(),
    };
    Ok(entries
        .into_iter()
        .map(|e| {
            let a = r.animation(e.offset, &e.name);
            (e.name, a)
        })
        .collect())
}

fn bad(what: &'static str, why: impl Into<String>) -> H3dError {
    H3dError::format(what, why)
}

/// A 12-bit field as a signed number.
fn signed12(v: u32) -> f32 {
    (((v & 0xFFF) << 20) as i32 >> 20) as f32
}

/// One read of a slot: the items, what is left of [`MAX_UNPACKED`], the frame bound of the
/// slot, and the curves and tracks decoded so far by offset (elements may share them).
struct Reader<'a> {
    ctx: Ctx<'a>,
    /// 0x04, 0x07, 0x08 and 0x20: curves behind a 20-byte wrapper (survey §13.1).
    old: bool,
    budget: u64,
    frames: f32,
    curves: HashMap<u32, Arc<H3dCurve>>,
    tracks: HashMap<(u32, usize), Arc<Track>>,
}

impl Reader<'_> {
    fn spend(&mut self, n: u64) -> Result<(), H3dError> {
        self.budget = self.budget.checked_sub(n).ok_or_else(|| {
            bad(
                "animation",
                "the file unpacks to more elements, keys and frames than any real one",
            )
        })?;
        Ok(())
    }

    /// An item's frame count, and its element table with the element count (none when the
    /// count is 0), the table paid for: each entry and its payload words.
    fn header(&mut self, at: u32, name: &str) -> Result<(f32, Option<(u32, u32)>), H3dError> {
        let what = "animation";
        self.ctx.item(at, 24, what)?;
        let frames = self.ctx.float(at + 8)?;
        if !frames.is_finite() || !(0.0..=self.frames).contains(&frames) {
            return Err(bad(what, format!("{name}: a frame count of {frames}")));
        }
        let count = self.ctx.word(at + 16)?;
        if count == 0 {
            return Ok((frames, None));
        }
        let table = self
            .ctx
            .offset(at + 12)?
            .ok_or_else(|| bad(what, format!("{name}: its elements have no offset")))?;
        self.ctx.array(table, count, 4, what)?;
        // each entry pays for itself and its words before anything is built (what cannot be
        // read pays 1 and fails below), and an element is read for one entry only: a table
        // that names one element over and over is refused before anything is allocated
        let mut cost = u64::from(count);
        for i in 0..count {
            if let Ok(Some(e)) = self.ctx.offset(table + 4 * i) {
                self.ctx.take(e, "animation element")?;
                if let Ok(word) = self.ctx.word(e + 4)
                    && let Some(words) = payload_words((word >> 16) as u16)
                {
                    cost += u64::from(words);
                }
            }
        }
        self.spend(cost)?;
        Ok((frames, Some((table, count))))
    }

    /// The offset of element `i` of the table at `table`.
    fn element_at(&self, table: u32, i: u32, name: &str) -> Result<u32, H3dError> {
        self.ctx
            .offset(table + 4 * i)?
            .ok_or_else(|| bad("animation", format!("{name}: element {i} has no offset")))
    }

    fn animation(&mut self, at: u32, name: &str) -> Result<H3dAnimation, H3dError> {
        let (frames, table) = self.header(at, name)?;
        let mut elements = Vec::new();
        if let Some((table, count)) = table {
            elements.reserve(count as usize);
            for i in 0..count {
                let e = self.element_at(table, i, name)?;
                elements.push(self.element(e)?);
            }
        }
        Ok(H3dAnimation {
            name: name.to_string(),
            frames,
            elements,
            raw: raw(&self.ctx, at, &[(4, 8), (20, 24)])?,
        })
    }

    /// A listed item: its header, and with `heads` its elements' headers.
    fn item(&mut self, at: u32, name: &str, heads: bool) -> Result<H3dAnimationItem, H3dError> {
        let (frames, table) = self.header(at, name)?;
        let count = table.map_or(0, |(_, n)| n);
        let elements = if heads {
            let mut out = Vec::with_capacity(count as usize);
            if let Some((table, count)) = table {
                for i in 0..count {
                    let e = self.element_at(table, i, name)?;
                    out.push(self.head(e)?);
                }
            }
            Some(out)
        } else {
            None
        };
        Ok(H3dAnimationItem {
            name: name.to_string(),
            frames,
            count,
            elements,
            raw: raw(&self.ctx, at, &[(4, 8), (20, 24)])?,
        })
    }

    /// An element's header, whose value type must have a known payload, all inside main.
    fn head(&mut self, at: u32) -> Result<H3dElementHead, H3dError> {
        let what = "animation element";
        self.ctx.item(at, 12, what)?;
        let name = self.ctx.name(at)?;
        let word = self.ctx.word(at + 4)?;
        let (target, kind) = (word as u16, (word >> 16) as u16);
        let words = payload_words(kind).ok_or_else(|| {
            bad(
                what,
                format!("the element at {at:#x}: value type {kind} has no known layout"),
            )
        })?;
        self.ctx.item(at + 12, 4 * words, what)?;
        Ok(H3dElementHead {
            name,
            target,
            kind,
            flags: self.ctx.word(at + 8)?,
        })
    }

    fn element(&mut self, at: u32) -> Result<H3dElement, H3dError> {
        let what = "animation element";
        self.ctx.item(at, 12, what)?;
        // some 0x07 material elements hold no name (+0 is 0): they read, but name nothing
        let name = self.ctx.name(at)?.unwrap_or_default();
        let word = self.ctx.word(at + 4)?;
        let (target, kind) = (word as u16, (word >> 16) as u16);
        let flags = self.ctx.word(at + 8)?;
        let words = payload_words(kind).ok_or_else(|| {
            bad(
                what,
                format!("{name}: value type {kind} has no known layout"),
            )
        })?;
        self.ctx.item(at + 12, 4 * words, what)?;
        let w = |k: u32| at + 12 + 4 * k;
        let value = match kind {
            4 => {
                let mut channels: [Channel; 9] = Default::default();
                for (k, c) in channels.iter_mut().enumerate() {
                    let absent = flags & TRANSFORM_ABSENT[k / 3] != 0;
                    let constant = flags >> TRANSFORM_CONSTANT[k] & 1 != 0;
                    *c = self.channel(w(k as u32), constant, absent)?;
                }
                H3dValue::Transform(Box::new(channels))
            }
            0 | 2 | 5 | 6 => {
                let mut channels = Vec::with_capacity(words as usize);
                for k in 0..words {
                    let constant = flags >> k & 1 != 0;
                    let absent = flags >> (8 + k) & 1 != 0;
                    channels.push(self.channel(w(k), constant, absent)?);
                }
                H3dValue::Channels(channels)
            }
            7 => {
                // scale, rotation and translation: (constant bit, absent bit, floats)
                let mut parts = [(2, 5, 3), (1, 4, 4), (0, 3, 3)]
                    .into_iter()
                    .enumerate()
                    .map(|(k, (constant, absent, width))| {
                        if flags >> absent & 1 != 0 {
                            return Ok(None);
                        }
                        let target = self.ctx.offset(w(k as u32))?.ok_or_else(|| {
                            bad(what, format!("{name}: a type-7 part has no offset"))
                        })?;
                        if flags >> constant & 1 != 0 {
                            self.ctx.item(target, 4 * width as u32, what)?;
                            let values = (0..width as u32)
                                .map(|i| self.ctx.float(target + 4 * i))
                                .collect::<Result<Vec<f32>, _>>()?;
                            if !values.iter().all(|v| v.is_finite()) {
                                return Err(bad(
                                    what,
                                    format!("{name}: a type-7 constant is not a number"),
                                ));
                            }
                            return Ok(Some(Part::Constant(values)));
                        }
                        self.track(target, width).map(|t| Some(Part::Track(t)))
                    })
                    .collect::<Result<Vec<_>, H3dError>>()?
                    .into_iter();
                H3dValue::Baked(Box::new(H3dBaked {
                    scale: parts.next().flatten(),
                    rotation: parts.next().flatten(),
                    translation: parts.next().flatten(),
                }))
            }
            _ => {
                return Err(bad(
                    what,
                    format!("{name}: value type {kind} is not read in slots 8 and 9"),
                ));
            }
        };
        Ok(H3dElement {
            name,
            target,
            kind,
            flags,
            value,
        })
    }

    /// The channel at word `at`: absent, the constant the word holds, or the curve it points
    /// to.
    fn channel(&mut self, at: u32, constant: bool, absent: bool) -> Result<Channel, H3dError> {
        if absent {
            return Ok(Channel::Absent);
        }
        let offset = self.ctx.offset(at)?;
        if constant {
            // a relocated word holds an offset, whatever the flags say: its bits are no number
            if offset.is_some() {
                return Ok(Channel::Unmatched(self.ctx.word(at)?));
            }
            let v = self.ctx.float(at)?;
            // bits that are no number are not played
            if !v.is_finite() {
                return Ok(Channel::Unmatched(v.to_bits()));
            }
            return Ok(Channel::Constant(v));
        }
        match offset {
            Some(curve) => Ok(Channel::Curve(self.curve(curve)?)),
            None => Ok(Channel::Unmatched(self.ctx.word(at)?)),
        }
    }

    fn track(&mut self, at: u32, width: usize) -> Result<Arc<Track>, H3dError> {
        if let Some(t) = self.tracks.get(&(at, width)) {
            return Ok(t.clone());
        }
        let what = "animation track";
        self.ctx.item(at, 16, what)?;
        let (start, end) = (self.ctx.float(at)?, self.ctx.float(at + 4)?);
        let span = end - start;
        if !start.is_finite() || !span.is_finite() || !(0.0..=MAX_TRACK).contains(&span) {
            return Err(bad(what, format!("frames {start} to {end}")));
        }
        let frames = span.round() as u32 + 1;
        let list = self
            .ctx
            .offset(at + 12)?
            .ok_or_else(|| bad(what, "its values have no offset"))?;
        let floats = frames * width as u32;
        self.ctx.array(list, floats, 4, what)?;
        self.spend(u64::from(floats))?;
        let values = (0..floats)
            .map(|i| self.ctx.float(list + 4 * i))
            .collect::<Result<Vec<f32>, _>>()?;
        if !values.iter().all(|v| v.is_finite()) {
            return Err(bad(what, "a value is not a number"));
        }
        let t = Arc::new(Track {
            start,
            end,
            raw: self.ctx.word(at + 8)?,
            width,
            values,
        });
        self.tracks.insert((at, width), t.clone());
        Ok(t)
    }

    fn curve(&mut self, at: u32) -> Result<Arc<H3dCurve>, H3dError> {
        if let Some(c) = self.curves.get(&at) {
            return Ok(c.clone());
        }
        let c = Arc::new(if self.old {
            self.wrapped(at)?
        } else {
            self.single(at)?
        });
        self.curves.insert(at, c.clone());
        Ok(c)
    }

    /// A 0x21 or 0x22 curve: one segment in a 36-byte header (survey §9.3).
    fn single(&mut self, at: u32) -> Result<H3dCurve, H3dError> {
        let what = "animation curve";
        self.ctx.item(at, 36, what)?;
        let (start, end) = (self.ctx.float(at)?, self.ctx.float(at + 4)?);
        if !start.is_finite() || !end.is_finite() {
            return Err(bad(what, format!("frames {start} to {end}")));
        }
        let interpolation = self.ctx.byte(at + 12)?;
        let format = self.ctx.byte(at + 13)?;
        if interpolation > 2 || format > 7 {
            return Err(bad(
                what,
                format!("interpolation {interpolation}, key format {format}"),
            ));
        }
        let count = u32::from(self.ctx.half(at + 14)?);
        let q = self.scales(at + 16)?;
        let keys = self.keys(at + 32, count, format, start, q)?;
        Ok(H3dCurve {
            start,
            end,
            before: self.ctx.byte(at + 8)?,
            after: self.ctx.byte(at + 9)?,
            index: self.ctx.half(at + 10)?,
            segments: vec![H3dSegment {
                start,
                end,
                interpolation,
                format,
                value_scale: q[0],
                value_offset: q[1],
                frame_scale: q[2],
                keys,
            }],
        })
    }

    /// An older version's curve (survey §13.1): the 20-byte wrapper and its 32-byte segments,
    /// at least one, paid for before they are read, their starts in order.
    fn wrapped(&mut self, at: u32) -> Result<H3dCurve, H3dError> {
        let what = "animation curve";
        self.ctx.item(at, 20, what)?;
        let (start, end) = (self.ctx.float(at)?, self.ctx.float(at + 4)?);
        if !start.is_finite() || !end.is_finite() {
            return Err(bad(what, format!("frames {start} to {end}")));
        }
        let count = self.ctx.word(at + 16)?;
        if count == 0 {
            return Err(bad(what, "it has no segments"));
        }
        let first = self
            .ctx
            .offset(at + 12)?
            .ok_or_else(|| bad(what, "its segments have no offset"))?;
        self.ctx.array(first, count, 32, what)?;
        self.spend(u64::from(count))?;
        let mut segments: Vec<H3dSegment> = Vec::with_capacity(count as usize);
        for i in 0..count {
            let s = self.segment(first + 32 * i)?;
            if segments.last().is_some_and(|p| s.start < p.start) {
                return Err(bad(
                    what,
                    format!("segment {i} starts before the one before it"),
                ));
            }
            segments.push(s);
        }
        Ok(H3dCurve {
            start,
            end,
            before: self.ctx.byte(at + 8)?,
            after: self.ctx.byte(at + 9)?,
            index: self.ctx.half(at + 10)?,
            segments,
        })
    }

    /// A 32-byte segment: start and end (+0, +4), interpolation (+8), format 0–8 (+9), key
    /// count (+10), 1 / (end − start) (+12, not needed), value scale, value offset and frame
    /// scale (+16–+24), and the keys' offset (+28); format 8 holds its constant's f32 there.
    /// Key frames count from the segment's own start.
    fn segment(&mut self, at: u32) -> Result<H3dSegment, H3dError> {
        let what = "animation curve segment";
        let (start, end) = (self.ctx.float(at)?, self.ctx.float(at + 4)?);
        if !start.is_finite() || !end.is_finite() {
            return Err(bad(what, format!("frames {start} to {end}")));
        }
        let interpolation = self.ctx.byte(at + 8)?;
        let format = self.ctx.byte(at + 9)?;
        if interpolation > 2 || format > 8 {
            return Err(bad(
                what,
                format!("interpolation {interpolation}, key format {format}"),
            ));
        }
        let q = self.scales(at + 16)?;
        let keys = if format == 8 {
            if self.ctx.offset(at + 28)?.is_some() {
                return Err(bad(what, "its constant is an offset"));
            }
            let value = self.ctx.float(at + 28)?;
            if !value.is_finite() {
                return Err(bad(what, "its constant is not a number"));
            }
            self.spend(1)?;
            vec![H3dKey {
                frame: start,
                value,
                in_slope: 0.0,
                out_slope: 0.0,
            }]
        } else {
            let count = u32::from(self.ctx.half(at + 10)?);
            self.keys(at + 28, count, format, start, q)?
        };
        Ok(H3dSegment {
            start,
            end,
            interpolation,
            format,
            value_scale: q[0],
            value_offset: q[1],
            frame_scale: q[2],
            keys,
        })
    }

    /// The value scale, value offset and frame scale at `at`, each a number.
    fn scales(&self, at: u32) -> Result<[f32; 3], H3dError> {
        let q = self.ctx.floats::<3>(at)?;
        if !q.iter().all(|v| v.is_finite()) {
            let [scale, offset, frame_scale] = q;
            return Err(bad(
                "animation curve",
                format!("value scale {scale}, offset {offset}, frame scale {frame_scale}"),
            ));
        }
        Ok(q)
    }

    /// `count` keys of `format` at the kind-0 offset in word `list`, paid for before they are
    /// read; their frames count from `start`.
    fn keys(
        &mut self,
        list: u32,
        count: u32,
        format: u8,
        start: f32,
        q: [f32; 3],
    ) -> Result<Vec<H3dKey>, H3dError> {
        let what = "animation curve";
        if count == 0 {
            return Ok(Vec::new());
        }
        let first = self
            .ctx
            .offset(list)?
            .ok_or_else(|| bad(what, "its keys have no offset"))?;
        let size = KEY_SIZE[usize::from(format)];
        self.ctx.array(first, count, size, what)?;
        self.spend(u64::from(count))?;
        let mut keys = Vec::with_capacity(count as usize);
        for i in 0..count {
            let k = key(&self.ctx, first + i * size, format, start, q)?;
            if ![k.frame, k.value, k.in_slope, k.out_slope]
                .iter()
                .all(|v| v.is_finite())
            {
                return Err(bad(what, format!("key {i} is not a number")));
            }
            keys.push(k);
        }
        Ok(keys)
    }
}

/// One key of `format` at `p` (survey §9.3, HHD's samplers). The frame is the stored frame
/// plus the curve's start, times the frame scale first in the quantised formats (1, 2, 4, 5,
/// 7), whose values are the stored integer × scale + offset:
/// - 0: f32 frame, value, in-slope, out-slope;
/// - 1: u32 with the frame in bits 0–11 and the value in bits 12–31, then s16 in- and
///   out-slopes / 256;
/// - 2: u8 frame, u16 value, then 24 bits with the in-slope in bits 0–11 and the out-slope in
///   bits 12–23, signed, / 32;
/// - 3: f32 frame, value and one slope;
/// - 4: u16 frame / 32, u16 value, s16 slope / 256;
/// - 5: u32 with the frame in bits 0–7, the value in bits 8–19 and a signed slope / 32 in bits
///   20–31;
/// - 6: f32 frame and value;
/// - 7: u32 with the frame in bits 0–11 and the value in bits 12–31.
fn key(ctx: &Ctx, p: u32, format: u8, start: f32, q: [f32; 3]) -> Result<H3dKey, H3dError> {
    let [scale, offset, frame_scale] = q;
    let frame = |raw: f32| raw * frame_scale + start;
    let value = |raw: u32| raw as f32 * scale + offset;
    let s16 = |at: u32| -> Result<f32, H3dError> { Ok(f32::from(ctx.half(at)? as i16) / 256.0) };
    let k = |frame, value, in_slope, out_slope| H3dKey {
        frame,
        value,
        in_slope,
        out_slope,
    };
    Ok(match format {
        0 => k(
            ctx.float(p)? + start,
            ctx.float(p + 4)?,
            ctx.float(p + 8)?,
            ctx.float(p + 12)?,
        ),
        1 => {
            let w = ctx.word(p)?;
            k(
                frame((w & 0xFFF) as f32),
                value(w >> 12),
                s16(p + 4)?,
                s16(p + 6)?,
            )
        }
        2 => {
            let slopes = u32::from(ctx.byte(p + 3)?)
                | u32::from(ctx.byte(p + 4)?) << 8
                | u32::from(ctx.byte(p + 5)?) << 16;
            k(
                frame(f32::from(ctx.byte(p)?)),
                value(u32::from(ctx.half(p + 1)?)),
                signed12(slopes) / 32.0,
                signed12(slopes >> 12) / 32.0,
            )
        }
        3 => {
            let slope = ctx.float(p + 8)?;
            k(ctx.float(p)? + start, ctx.float(p + 4)?, slope, slope)
        }
        4 => {
            let slope = s16(p + 4)?;
            k(
                frame(f32::from(ctx.half(p)?) / 32.0),
                value(u32::from(ctx.half(p + 2)?)),
                slope,
                slope,
            )
        }
        5 => {
            let w = ctx.word(p)?;
            let slope = signed12(w >> 20) / 32.0;
            k(
                frame((w & 0xFF) as f32),
                value(w >> 8 & 0xFFF),
                slope,
                slope,
            )
        }
        6 => k(ctx.float(p)? + start, ctx.float(p + 4)?, 0.0, 0.0),
        _ => {
            let w = ctx.word(p)?;
            k(frame((w & 0xFFF) as f32), value(w >> 12), 0.0, 0.0)
        }
    })
}
