//! Writing animation keys in place (survey §13.9, table C7): the stored fields of a key as they
//! are, so that what is not changed is written back bit for bit.
//!
//! [`AnimPatch`] edits keys of slots 8 and 9: a key's value and frame, with the same key count,
//! format, segment range, interpolation, slopes and repeat modes. A value inside the segment's
//! quantised range is rounded to its step; one outside it re-quantises the segment (in 0x21 and
//! 0x22 the curve): offset = the smallest value, scale = the span over the raw range, every key
//! re-encoded in its own bytes (owner ruling). The first and last key keep their frames; another
//! key's frame must lie strictly between its neighbours' on a whole step of the frame scale.
//! A value or frame equal to what the key reads as keeps the stored field.

use std::collections::HashMap;

use crate::items::Ctx;
use crate::{Bch, BchPatch, Channel, H3dError, H3dValue, Section, Slot};

/// The bytes of one key of each format (survey §9.3).
pub const KEY_SIZE: [usize; 8] = [16, 8, 6, 12, 6, 4, 8, 4];

/// One key's stored fields: the f32 bits in formats 0, 3 and 6, the integers otherwise. `slopes`
/// holds the in- and out-slope as stored (formats 0, 1, 2); formats 3, 4 and 5 store one slope,
/// in `slopes[0]`; formats 6 and 7 none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RawKey {
    pub frame: u32,
    pub value: u32,
    pub slopes: [u32; 2],
}

/// The bits of a quantised format's value field; None in the f32 formats.
pub fn value_bits(format: u8) -> Option<u32> {
    match format {
        1 | 7 => Some(20),
        2 | 4 => Some(16),
        5 => Some(12),
        _ => None,
    }
}

/// The largest stored frame of a quantised format; None in the f32 formats.
pub fn frame_limit(format: u8) -> Option<u32> {
    match format {
        1 | 7 => Some(0xFFF),
        2 | 5 => Some(0xFF),
        4 => Some(0xFFFF),
        _ => None,
    }
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("four bytes"))
}

fn half(b: &[u8], at: usize) -> u32 {
    u32::from(u16::from_le_bytes(
        b[at..at + 2].try_into().expect("two bytes"),
    ))
}

/// The stored fields of a key of `format` (0–7) at the start of `b`, which holds at least
/// [`KEY_SIZE`] bytes.
pub fn decode_raw(format: u8, b: &[u8]) -> RawKey {
    let k = |frame, value, a, b| RawKey {
        frame,
        value,
        slopes: [a, b],
    };
    match format {
        0 => k(word(b, 0), word(b, 4), word(b, 8), word(b, 12)),
        1 => {
            let w = word(b, 0);
            k(w & 0xFFF, w >> 12, half(b, 4), half(b, 6))
        }
        2 => {
            let s = u32::from(b[3]) | u32::from(b[4]) << 8 | u32::from(b[5]) << 16;
            k(u32::from(b[0]), half(b, 1), s & 0xFFF, s >> 12)
        }
        3 => k(word(b, 0), word(b, 4), word(b, 8), 0),
        4 => k(half(b, 0), half(b, 2), half(b, 4), 0),
        5 => {
            let w = word(b, 0);
            k(w & 0xFF, w >> 8 & 0xFFF, w >> 20, 0)
        }
        6 => k(word(b, 0), word(b, 4), 0, 0),
        _ => {
            let w = word(b, 0);
            k(w & 0xFFF, w >> 12, 0, 0)
        }
    }
}

/// Writes `key` as `format` (0–7) over the first [`KEY_SIZE`] bytes of `b`; the fields must fit
/// their bits.
pub fn encode_raw(format: u8, key: RawKey, b: &mut [u8]) {
    let RawKey {
        frame,
        value,
        slopes: [a, c],
    } = key;
    let mut put = |at: usize, bytes: &[u8]| b[at..at + bytes.len()].copy_from_slice(bytes);
    let h = |v: u32| (v as u16).to_le_bytes();
    match format {
        0 => {
            put(0, &frame.to_le_bytes());
            put(4, &value.to_le_bytes());
            put(8, &a.to_le_bytes());
            put(12, &c.to_le_bytes());
        }
        1 => {
            put(0, &(frame & 0xFFF | value << 12).to_le_bytes());
            put(4, &h(a));
            put(6, &h(c));
        }
        2 => {
            let s = (a & 0xFFF | (c & 0xFFF) << 12).to_le_bytes();
            put(0, &[frame as u8]);
            put(1, &h(value));
            put(3, &s[..3]);
        }
        3 => {
            put(0, &frame.to_le_bytes());
            put(4, &value.to_le_bytes());
            put(8, &a.to_le_bytes());
        }
        4 => {
            put(0, &h(frame));
            put(2, &h(value));
            put(4, &h(a));
        }
        5 => put(
            0,
            &(frame & 0xFF | (value & 0xFFF) << 8 | (a & 0xFFF) << 20).to_le_bytes(),
        ),
        6 => {
            put(0, &frame.to_le_bytes());
            put(4, &value.to_le_bytes());
        }
        _ => put(0, &(frame & 0xFFF | value << 12).to_le_bytes()),
    }
}

/// The versions whose curves are read (survey §13.1), each with the key formats (8: a constant
/// segment) the real check wrote back byte for byte (survey §13.13); a pair no sample holds
/// is refused.
pub fn allowed(compat: u8, format: u8) -> bool {
    match compat {
        0x22 | 0x21 => format <= 7,
        0x08 => format <= 8,
        0x07 => matches!(format, 0 | 1 | 3..=7),
        0x04 => matches!(format, 0 | 1 | 3..=6),
        0x20 => matches!(format, 2 | 3),
        _ => false,
    }
}

/// One key to change: the curve by its slot (8 or 9), the animation's place in the slot, the
/// element's place in the animation and the channel's place in the element (type 4: scale x, y,
/// z, rotation x, y, z, translation x, y, z), and the key's place among all the curve's keys
/// ([`crate::H3dCurve::keys`]). At least one of `value` and `frame` is given; `frame` counts
/// as the reader gives it (the segment's start included).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyEdit {
    pub slot: u8,
    pub animation: usize,
    pub element: usize,
    pub channel: usize,
    pub key: usize,
    pub value: Option<f32>,
    pub frame: Option<f32>,
}

/// What one edit stored.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyNote {
    /// The key as it read before, and as it reads now: (frame, value).
    pub before: (f32, f32),
    pub after: (f32, f32),
    /// Whether the segment was re-quantised to hold the value.
    pub requantised: bool,
    /// Whether the stored raw value was kept for a value it reads as already, where rounding
    /// gives another raw value that reads the same.
    pub kept: bool,
    /// The largest change of another key's value the re-quantising made.
    pub moved: f32,
    /// How many other channels name the same curve: they change too.
    pub shared: usize,
}

/// The edited file.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimEdited {
    pub bytes: Vec<u8>,
    pub notes: Vec<KeyNote>,
}

/// A segment as stored: its header in main, start, format (8: a constant), key count, the first
/// key's position in main, and its value scale, value offset and frame scale.
#[derive(Debug, Clone, Copy)]
struct Seg {
    header: u32,
    /// +16 in both layouts.
    scales: u32,
    start: f32,
    format: u8,
    count: usize,
    keys: Option<u32>,
    shared_keys: bool,
}

/// A curve: its segments, and how many channels of slots 8 and 9 name it.
#[derive(Debug, Clone)]
struct Place {
    segs: Vec<Seg>,
    named: usize,
}

/// A key as read back: its frame, its value and its segment's value step (0 unquantised).
type KeyRead = (f32, f32, f32);

/// Where a channel stands: a curve header, or why it is not one.
type Site = Result<u32, String>;

fn refuse(why: impl Into<String>) -> H3dError {
    H3dError::format("animation key", why)
}

/// Edits of one file's animation keys: slots 8 and 9 read once, then any number of
/// [`AnimPatch::set`], then [`AnimPatch::finish`].
#[derive(Debug, Clone)]
pub struct AnimPatch {
    patch: BchPatch,
    original: Vec<u8>,
    compat: u8,
    main: usize,
    sites: HashMap<(u8, usize, usize, usize), Site>,
    /// What each animation's place reads as, or why it does not.
    animations: HashMap<(u8, usize), Result<(), String>>,
    curves: HashMap<u32, Place>,
    /// The bytes the edits may change: key ranges, +16/+24 of re-quantised segments, format 8's
    /// constant.
    touched: Vec<std::ops::Range<usize>>,
    /// Each edit with the frame and value asked for, and how far its value may lie from it:
    /// half the step it was stored with (a later re-quantising adds half the final step).
    wanted: Vec<(KeyEdit, f32)>,
    notes: Vec<KeyNote>,
    /// The bytes the edit under way overwrote, each with its place: a refused edit puts them
    /// back.
    undo: Vec<(usize, Vec<u8>)>,
}

impl AnimPatch {
    /// Reads slots 8 and 9 of the BCH that `bytes` start with. The file must not be relocated,
    /// and its compat value must read curves.
    pub fn new(bytes: &[u8]) -> Result<AnimPatch, H3dError> {
        let patch = BchPatch::new(bytes)?;
        let bch = Bch::parse(bytes)?;
        let compat = bch.header().compat;
        let main = bch.span(Section::Main).offset as usize;
        let old = compat < 0x21;
        let ctx = Ctx::new(&bch);
        let mut sites = HashMap::new();
        let mut animations = HashMap::new();
        let mut curves: HashMap<u32, Place> = HashMap::new();
        for slot in [8u8, 9] {
            let list = match crate::animations(&bch, Slot::Raw(slot)) {
                Ok(list) => list,
                Err(H3dError::NotReadYet { .. }) => continue,
                Err(e) => return Err(e),
            };
            let entries = bch.entries(Slot::Raw(slot))?;
            for (a, ((_, read), entry)) in list.iter().zip(&entries).enumerate() {
                let anim = match read {
                    Ok(anim) => anim,
                    Err(e) => {
                        animations.insert((slot, a), Err(e.to_string()));
                        continue;
                    }
                };
                animations.insert((slot, a), Ok(()));
                let table = ctx.offset(entry.offset + 12)?;
                for (e, element) in anim.elements.iter().enumerate() {
                    let channels: Vec<&Channel> = match &element.value {
                        H3dValue::Transform(c) => c.iter().collect(),
                        H3dValue::Channels(c) => c.iter().collect(),
                        H3dValue::Baked(_) => {
                            for k in 0..3 {
                                sites.insert(
                                    (slot, a, e, k),
                                    Err("a baked track (type 7) has no keys to write".into()),
                                );
                            }
                            continue;
                        }
                        // slot 10's: it has no curves, and is not written
                        H3dValue::Shown(_) => continue,
                    };
                    let at = match table {
                        Some(t) => ctx.offset(t + 4 * e as u32)?,
                        None => None,
                    };
                    let Some(at) = at else { continue };
                    for (k, c) in channels.into_iter().enumerate() {
                        let site = match c {
                            Channel::Curve(_) => {
                                let header = ctx
                                    .offset(at + 12 + 4 * k as u32)?
                                    .ok_or_else(|| refuse("a curve's word is no offset"))?;
                                match curves.get_mut(&header) {
                                    Some(p) => p.named += 1,
                                    None => {
                                        let segs = if old {
                                            wrapped(&ctx, header)?
                                        } else {
                                            vec![single(&ctx, header)?]
                                        };
                                        curves.insert(header, Place { segs, named: 1 });
                                    }
                                }
                                Ok(header)
                            }
                            Channel::Constant(_) => {
                                Err("a constant, not a curve: it has no keys".into())
                            }
                            Channel::Absent => Err("the channel is absent".into()),
                            Channel::Unmatched(_) => {
                                Err("the channel's word disagrees with its flags".into())
                            }
                        };
                        sites.insert((slot, a, e, k), site);
                    }
                }
            }
        }
        // bytes an edit may write (keys, a quantised segment's scale and offset, a constant)
        // that two segments reach: an edit of one would change the other
        let mut ranges: Vec<(u32, u32, u32, usize)> = curves
            .iter()
            .flat_map(|(&h, p)| {
                p.segs.iter().enumerate().flat_map(move |(i, s)| {
                    let keys = s.keys.and_then(|at| {
                        let len = (s.count * KEY_SIZE[usize::from(s.format)]) as u32;
                        (len > 0).then_some((at, at + len, h, i))
                    });
                    let fields = if s.format == 8 {
                        Some((s.header + 28, s.header + 32, h, i))
                    } else {
                        value_bits(s.format).map(|_| (s.scales, s.scales + 8, h, i))
                    };
                    keys.into_iter().chain(fields)
                })
            })
            .collect();
        ranges.sort_unstable();
        let mut shared = Vec::new();
        let mut reach: Option<(u32, (u32, usize))> = None;
        for &(from, to, h, i) in &ranges {
            if let Some((end, last)) = reach
                && from < end
            {
                shared.push(last);
                shared.push((h, i));
            }
            if reach.is_none_or(|(end, _)| to > end) {
                reach = Some((to, (h, i)));
            }
        }
        for (h, i) in shared {
            if let Some(p) = curves.get_mut(&h) {
                p.segs[i].shared_keys = true;
            }
        }
        Ok(AnimPatch {
            patch,
            original: bytes.to_vec(),
            compat,
            main,
            sites,
            animations,
            curves,
            touched: Vec::new(),
            wanted: Vec::new(),
            notes: Vec::new(),
            undo: Vec::new(),
        })
    }

    fn word(&self, at: u32) -> u32 {
        let p = self.main + at as usize;
        u32::from_le_bytes(self.patch.bytes()[p..p + 4].try_into().expect("in main"))
    }

    fn float(&self, at: u32) -> f32 {
        f32::from_bits(self.word(at))
    }

    fn raw(&self, s: &Seg, i: usize) -> RawKey {
        let size = KEY_SIZE[usize::from(s.format)];
        let p = self.main + s.keys.expect("keys") as usize + i * size;
        decode_raw(s.format, &self.patch.bytes()[p..p + size])
    }

    /// Writes `new` at file position `at`, keeping what it overwrites for [`AnimPatch::set`]
    /// to put back if the edit is refused.
    fn put(&mut self, at: usize, new: &[u8]) -> Result<(), H3dError> {
        let old = self
            .patch
            .bytes()
            .get(at..at + new.len())
            .map(<[u8]>::to_vec);
        self.patch.put(at, new)?;
        self.undo.push((at, old.expect("put checks the range")));
        self.touched.push(at..at + new.len());
        Ok(())
    }

    fn put_raw(&mut self, s: &Seg, i: usize, k: RawKey) -> Result<(), H3dError> {
        let size = KEY_SIZE[usize::from(s.format)];
        let p = self.main + s.keys.expect("keys") as usize + i * size;
        let mut b = self.patch.bytes()[p..p + size].to_vec();
        encode_raw(s.format, k, &mut b);
        self.put(p, &b)
    }

    /// A key's (frame, value) as the reader decodes it.
    fn decoded(&self, s: &Seg, i: usize) -> (f32, f32) {
        if s.format == 8 {
            return (s.start, self.float(s.header + 28));
        }
        let [scale, offset, frame_scale] = [0, 4, 8].map(|d| self.float(s.scales + d));
        let k = self.raw(s, i);
        let f = f32::from_bits;
        match s.format {
            0 | 3 | 6 => (f(k.frame) + s.start, f(k.value)),
            4 => (
                k.frame as f32 / 32.0 * frame_scale + s.start,
                k.value as f32 * scale + offset,
            ),
            _ => (
                k.frame as f32 * frame_scale + s.start,
                k.value as f32 * scale + offset,
            ),
        }
    }

    /// Changes one key; nothing is written past the patch until [`AnimPatch::finish`]. A
    /// refused edit leaves the patch as it was.
    pub fn set(&mut self, e: &KeyEdit) -> Result<KeyNote, H3dError> {
        self.undo.clear();
        let touched = self.touched.len();
        let done = self.edit(e);
        if done.is_err() {
            for (at, old) in std::mem::take(&mut self.undo).into_iter().rev() {
                self.patch.put(at, &old)?;
            }
            self.touched.truncate(touched);
        }
        done
    }

    fn edit(&mut self, e: &KeyEdit) -> Result<KeyNote, H3dError> {
        if e.value.is_none() && e.frame.is_none() {
            return Err(refuse("give a value or a frame"));
        }
        if ![e.value, e.frame].iter().flatten().all(|v| v.is_finite()) {
            return Err(refuse("a value or frame is not a number"));
        }
        if !matches!(e.slot, 8 | 9) {
            return Err(refuse(format!(
                "slot {}: only skeletal (8) and material (9) animations are written",
                e.slot
            )));
        }
        match self.animations.get(&(e.slot, e.animation)) {
            None => {
                return Err(refuse(format!(
                    "slot {} has no animation {}",
                    e.slot, e.animation
                )));
            }
            Some(Err(why)) => return Err(refuse(format!("the animation does not read: {why}"))),
            Some(Ok(())) => {}
        }
        let site = self
            .sites
            .get(&(e.slot, e.animation, e.element, e.channel))
            .cloned()
            .ok_or_else(|| refuse("the animation has no such element or channel"))?;
        let header = site.map_err(refuse)?;
        let place = &self.curves[&header];
        let shared = place.named - 1;
        // the key's segment and its place there
        let mut i = e.key;
        let s = place
            .segs
            .iter()
            .find(|s| {
                let fits = i < s.count;
                if !fits {
                    i -= s.count;
                }
                fits
            })
            .copied()
            .ok_or_else(|| refuse(format!("the curve has no key {}", e.key)))?;
        let compat = self.compat;
        if !allowed(compat, s.format) {
            return Err(refuse(format!(
                "BCH {compat:#04x}: key format {}: not written yet",
                s.format
            )));
        }
        if s.shared_keys {
            return Err(refuse("its keys or segment are shared with another curve"));
        }
        let before = self.decoded(&s, i);
        let mut requantised = false;
        let mut kept = false;
        let mut moved = 0.0f32;
        // what reads as it is keeps its stored field; the key is written all the same
        if let Some(frame) = e.frame {
            if frame != before.0 {
                self.set_frame(&s, i, frame)?;
            } else if s.format < 8 {
                let k = self.raw(&s, i);
                self.put_raw(&s, i, k)?;
            }
        }
        if let Some(value) = e.value {
            if s.format == 8 {
                let at = self.main + s.header as usize + 28;
                let bits = if value == before.1 {
                    self.word(s.header + 28)
                } else {
                    value.to_bits()
                };
                self.put(at, &bits.to_le_bytes())?;
            } else if value_bits(s.format).is_none() {
                let mut k = self.raw(&s, i);
                if value != before.1 {
                    k.value = value.to_bits();
                }
                self.put_raw(&s, i, k)?;
            } else {
                match self.quantised(&s, i, value, value == before.1)? {
                    Some(k) => kept = k,
                    None => {
                        moved = self.requantise(&s, i, value)?;
                        requantised = true;
                    }
                }
            }
        }
        let after = self.decoded(&s, i);
        let scale = if value_bits(s.format).is_some() {
            self.float(s.scales).abs()
        } else {
            0.0
        };
        let note = KeyNote {
            before,
            after,
            requantised,
            kept,
            moved,
            shared,
        };
        let edit = KeyEdit {
            frame: Some(e.frame.unwrap_or(before.0)),
            value: Some(e.value.unwrap_or(before.1)),
            ..*e
        };
        self.wanted.push((edit, scale * 0.5));
        self.notes.push(note);
        Ok(note)
    }

    /// Writes `value` into key `i` inside the segment's quantised range and says whether the
    /// stored raw value was kept (`same`: the key reads as `value` already, and rounding would
    /// give another raw value); None when it lies outside the range.
    fn quantised(
        &mut self,
        s: &Seg,
        i: usize,
        value: f32,
        same: bool,
    ) -> Result<Option<bool>, H3dError> {
        let max = (1u64 << value_bits(s.format).expect("quantised")) - 1;
        let [scale, offset] = [0, 4].map(|d| self.float(s.scales + d));
        let mut k = self.raw(s, i);
        let rounded = if scale == 0.0 || !scale.is_finite() {
            None
        } else {
            let n = ((f64::from(value) - f64::from(offset)) / f64::from(scale)).round();
            (0.0..=max as f64).contains(&n).then_some(n as u32)
        };
        let kept = if same {
            rounded != Some(k.value)
        } else {
            match rounded {
                Some(n) => k.value = n,
                None => return Ok(None),
            }
            false
        };
        self.put_raw(s, i, k)?;
        Ok(Some(kept))
    }

    /// Re-quantises the segment so that key `i` holds `value`: new value scale and offset,
    /// every key's value re-encoded. Returns the largest move of another key.
    fn requantise(&mut self, s: &Seg, i: usize, value: f32) -> Result<f32, H3dError> {
        let bits = value_bits(s.format).expect("quantised");
        let max = ((1u64 << bits) - 1) as f64;
        let old: Vec<f32> = (0..s.count).map(|j| self.decoded(s, j).1).collect();
        let mut values: Vec<f64> = old.iter().map(|&v| f64::from(v)).collect();
        values[i] = f64::from(value);
        let low = values.iter().copied().fold(f64::INFINITY, f64::min);
        let high = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let offset = low as f32;
        let scale = ((high - low) / max) as f32;
        let cannot = || {
            refuse(format!(
                "key format {} cannot hold {value} beside the curve's other values",
                s.format
            ))
        };
        if !offset.is_finite() || !scale.is_finite() || scale < 0.0 {
            return Err(cannot());
        }
        let raws: Vec<u32> = values
            .iter()
            .map(|&v| {
                if scale == 0.0 {
                    0
                } else {
                    ((v - f64::from(offset)) / f64::from(scale))
                        .round()
                        .clamp(0.0, max) as u32
                }
            })
            .collect();
        let back = |n: u32| n as f32 * scale + offset;
        // every key, as the reader decodes it in f32, within half a step of its value: a large
        // offset beside a small step can lose that in the decode
        let off = |n: u32, v: f64| (f64::from(back(n)) - v).abs();
        let slack = |v: f64| f64::from(scale) * 0.5 + v.abs() * 1e-6 + 1e-6;
        if raws
            .iter()
            .zip(&values)
            .any(|(&n, &v)| off(n, v) > slack(v))
        {
            return Err(cannot());
        }
        let at = self.main + s.scales as usize;
        let mut q = scale.to_le_bytes().to_vec();
        q.extend(offset.to_le_bytes());
        self.put(at, &q)?;
        let mut moved = 0.0f32;
        for (j, &n) in raws.iter().enumerate() {
            let mut k = self.raw(s, j);
            k.value = n;
            self.put_raw(s, j, k)?;
            if j != i {
                moved = moved.max((back(n) - old[j]).abs());
            }
        }
        Ok(moved)
    }

    /// Moves key `i` to `frame`: not the first or last, strictly between its neighbours, on a
    /// whole step of the frame scale.
    fn set_frame(&mut self, s: &Seg, i: usize, frame: f32) -> Result<(), H3dError> {
        if s.format == 8 || i == 0 || i + 1 == s.count {
            return Err(refuse(
                "the first and the last key of a segment keep their frames",
            ));
        }
        let mut k = self.raw(s, i);
        let (prev, next) = (self.raw(s, i - 1).frame, self.raw(s, i + 1).frame);
        let between = || {
            refuse(format!(
                "frame {frame} does not lie strictly between the keys beside it ({} and {})",
                self.decoded(s, i - 1).0,
                self.decoded(s, i + 1).0
            ))
        };
        match frame_limit(s.format) {
            None => {
                let rel = frame - s.start;
                let (p, q) = (f32::from_bits(prev), f32::from_bits(next));
                if !(p < rel && rel < q) {
                    return Err(between());
                }
                k.frame = rel.to_bits();
            }
            Some(limit) => {
                let fs = self.float(s.scales + 8);
                let step = if s.format == 4 { fs / 32.0 } else { fs };
                if step == 0.0 || !step.is_finite() {
                    return Err(refuse("the curve's frame scale is 0"));
                }
                let x = (f64::from(frame) - f64::from(s.start)) / f64::from(step);
                let n = x.round();
                if (x - n).abs() * f64::from(step).abs() > 1e-3
                    || !(0.0..=f64::from(limit)).contains(&n)
                {
                    return Err(refuse(format!(
                        "frame {frame} is not a whole step of this curve (steps of {step} frames)"
                    )));
                }
                let n = n as u32;
                if !(prev < n && n < next) {
                    return Err(between());
                }
                k.frame = n;
            }
        }
        self.put_raw(s, i, k)
    }

    /// The edited file, once slots 8 and 9 read again as before, every edited key reads as
    /// stored, and only the bytes the edits name differ.
    pub fn finish(self) -> Result<AnimEdited, H3dError> {
        let AnimPatch {
            patch,
            original,
            touched,
            wanted,
            notes,
            ..
        } = self;
        let bytes = patch.finish()?;
        let wrong = |why: &str| refuse(format!("the changed file would not read back: {why}"));
        // the ranges merged, so that one search finds a byte's
        let mut touched = touched;
        touched.sort_unstable_by_key(|r| r.start);
        let mut merged: Vec<std::ops::Range<usize>> = Vec::with_capacity(touched.len());
        for r in touched {
            match merged.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => merged.push(r),
            }
        }
        let inside = |p: usize| {
            let n = merged.partition_point(|r| r.start <= p);
            n > 0 && merged[n - 1].contains(&p)
        };
        let changed = original
            .iter()
            .zip(&bytes)
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .all(|(p, _)| inside(p));
        if original.len() != bytes.len() || !changed {
            return Err(wrong("bytes changed outside the keys"));
        }
        let (old, new) = (Bch::parse(&original)?, Bch::parse(&bytes)?);
        for slot in [8u8, 9] {
            let read = |b: &Bch| crate::animations(b, Slot::Raw(slot));
            let (Ok(before), Ok(after)) = (read(&old), read(&new)) else {
                continue;
            };
            let shape = |l: &[crate::anim::NamedAnimation]| -> Vec<(String, bool)> {
                l.iter().map(|(n, a)| (n.clone(), a.is_ok())).collect()
            };
            if shape(&before) != shape(&after) {
                return Err(wrong("its animations"));
            }
            // each edited curve's keys with their segment's step, as read now
            let mut keys: HashMap<(usize, usize, usize), Option<Vec<KeyRead>>> = HashMap::new();
            for (e, tolerance) in wanted.iter().filter(|w| w.0.slot == slot) {
                let list = keys
                    .entry((e.animation, e.element, e.channel))
                    .or_insert_with(|| {
                        let channel = after
                            .get(e.animation)
                            .and_then(|(_, a)| a.as_ref().ok())
                            .and_then(|a| a.elements.get(e.element))
                            .and_then(|el| match &el.value {
                                H3dValue::Transform(c) => c.get(e.channel),
                                H3dValue::Channels(c) => c.get(e.channel),
                                H3dValue::Baked(_) | H3dValue::Shown(_) => None,
                            });
                        let Some(Channel::Curve(c)) = channel else {
                            return None;
                        };
                        Some(
                            c.segments
                                .iter()
                                .flat_map(|s| {
                                    let step = if value_bits(s.format).is_some() {
                                        s.value_scale.abs()
                                    } else {
                                        0.0
                                    };
                                    s.keys.iter().map(move |k| (k.frame, k.value, step))
                                })
                                .collect(),
                        )
                    });
                let Some(list) = list else {
                    return Err(wrong("an edited curve"));
                };
                let Some(&(frame, value, step)) = list.get(e.key) else {
                    return Err(wrong("an edited key"));
                };
                let asked = e.value.unwrap_or(value);
                let slack = tolerance + step * 0.5 + asked.abs() * 1e-6 + 1e-6;
                if (value - asked).abs() > slack || (frame - e.frame.unwrap_or(frame)).abs() > 1e-3
                {
                    return Err(wrong("an edited key holds another value"));
                }
            }
        }
        Ok(AnimEdited { bytes, notes })
    }
}

/// A 0x21 or 0x22 curve header as one segment: start (+0), format (+13), count (+14), scales
/// (+16), keys (+32).
fn single(ctx: &Ctx, at: u32) -> Result<Seg, H3dError> {
    let count = usize::from(ctx.half(at + 14)?);
    Ok(Seg {
        header: at,
        scales: at + 16,
        start: ctx.float(at)?,
        format: ctx.byte(at + 13)?,
        count,
        keys: if count > 0 {
            ctx.offset(at + 32)?
        } else {
            None
        },
        shared_keys: false,
    })
}

/// An older version's wrapper (+12 segments, +16 count) and its 32-byte segments: start (+0),
/// format (+9), count (+10), scales (+16), keys or the constant (+28).
fn wrapped(ctx: &Ctx, at: u32) -> Result<Vec<Seg>, H3dError> {
    let first = ctx
        .offset(at + 12)?
        .ok_or_else(|| refuse("a curve's segments have no offset"))?;
    let n = ctx.word(at + 16)?;
    (0..n)
        .map(|i| {
            let s = first + 32 * i;
            let format = ctx.byte(s + 9)?;
            let count = if format == 8 {
                1
            } else {
                usize::from(ctx.half(s + 10)?)
            };
            Ok(Seg {
                header: s,
                scales: s + 16,
                start: ctx.float(s)?,
                format,
                count,
                keys: if format < 8 && count > 0 {
                    ctx.offset(s + 28)?
                } else {
                    None
                },
                shared_keys: false,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::key_bytes;

    /// Edge keys of every format as `key_bytes` takes them: (frame, value, a, b).
    fn edges(format: u8) -> Vec<[u32; 4]> {
        let f = |v: f32| v.to_bits();
        match format {
            0 => vec![
                [f(0.0), f(-1.5), f(3.25), f(-0.0)],
                [f(7.5), f(1e30), f(0.0), f(2.0)],
            ],
            1 => vec![[0, 0, 0x8000, 0x7FFF], [0xFFF, 0xF_FFFF, 0xFFFF, 1]],
            2 => vec![[0, 0, 0x800, 0x7FF], [0xFF, 0xFFFF, 0xFFF, 0]],
            3 => vec![[f(0.0), f(2.0), f(-4.0), 0], [f(9.0), f(-0.5), f(0.0), 0]],
            4 => vec![[0, 0, 0x8000, 0], [0xFFFF, 0xFFFF, 0xFFFF, 0]],
            5 => vec![[0, 0, 0x800, 0], [0xFF, 0xFFF, 0xFFF, 0]],
            6 => vec![[f(0.0), f(1.0), 0, 0], [f(3.0), f(-2.0), 0, 0]],
            _ => vec![[0, 0, 0, 0], [0xFFF, 0xF_FFFF, 0, 0]],
        }
    }

    #[test]
    fn every_format_decodes_and_encodes_back_bit_for_bit() {
        for format in 0..8u8 {
            for k in edges(format) {
                let stored = key_bytes(format, k);
                assert_eq!(stored.len(), KEY_SIZE[usize::from(format)]);
                let raw = decode_raw(format, &stored);
                let mut out = vec![0xAA; stored.len()];
                encode_raw(format, raw, &mut out);
                assert_eq!(out, stored, "format {format}: {k:?}");
            }
        }
    }

    #[test]
    fn encoding_touches_only_the_key() {
        for format in 0..8u8 {
            let size = KEY_SIZE[usize::from(format)];
            let k = edges(format)[1];
            let mut b = vec![0x5Au8; size + 8];
            encode_raw(
                format,
                decode_raw(format, &key_bytes(format, k)),
                &mut b[4..],
            );
            assert!(b[..4].iter().chain(&b[4 + size..]).all(|&x| x == 0x5A));
        }
    }

    #[test]
    fn the_value_and_frame_fields_have_their_bits() {
        assert_eq!(value_bits(1), Some(20));
        assert_eq!(value_bits(5), Some(12));
        assert_eq!(value_bits(0), None);
        assert_eq!(frame_limit(4), Some(0xFFFF));
        assert_eq!(frame_limit(2), Some(0xFF));
        assert_eq!(frame_limit(6), None);
    }

    use crate::testing::{CurveSpec, WordSpec, animated_scene, scene};

    /// A curve of format 7: values 1, 2, 3 (scale 0.5, offset 1) at frames 0, 5, 10.
    fn steps() -> CurveSpec {
        CurveSpec {
            format: 7,
            interpolation: 1,
            scale: 0.5,
            offset: 1.0,
            frame_scale: 1.0,
            keys: vec![[0, 0, 0, 0], [5, 2, 0, 0], [10, 4, 0, 0]],
            ..CurveSpec::floats(0.0, 10.0, 1, &[])
        }
    }

    /// [`animated_scene`] whose bone `arm` (slot 8, animation 0, element 0) turns about x by
    /// [`steps`] (channel 3), about y by f32 keys at frames 0, 5, 10 (channel 4) and about z by
    /// `z` (channel 5); scale and translation are constants (channels 0–2, 6–8).
    fn arm(compat: u8, z: CurveSpec) -> Vec<u8> {
        let mut s = animated_scene();
        let e = &mut s.animations[0].elements[0];
        e.flags = 1 << 6 | 1 << 7 | 1 << 8 | 1 << 13 | 1 << 14 | 1 << 15;
        let floats = CurveSpec::floats(
            0.0,
            10.0,
            1,
            &[
                [0.0, 0.0, 0.0, 0.0],
                [5.0, 1.0, 0.0, 0.0],
                [10.0, 0.5, 0.0, 0.0],
            ],
        );
        e.words = vec![
            WordSpec::Value(1.0),
            WordSpec::Value(1.0),
            WordSpec::Value(1.0),
            WordSpec::Curve(steps()),
            WordSpec::Curve(floats),
            WordSpec::Curve(z),
            WordSpec::Value(0.0),
            WordSpec::Value(0.0),
            WordSpec::Value(0.0),
        ];
        scene(compat, 15, &[("tex", 8, 8, 0, 1)], &s)
    }

    fn key(channel: usize, key: usize, value: Option<f32>, frame: Option<f32>) -> KeyEdit {
        KeyEdit {
            slot: 8,
            animation: 0,
            element: 0,
            channel,
            key,
            value,
            frame,
        }
    }

    /// The keys (frame, value) of channel `channel` of `arm` as the reader gives them.
    fn read_keys(b: &[u8], channel: usize) -> Vec<(f32, f32)> {
        let bch = Bch::parse(b).unwrap();
        let list = crate::animations(&bch, Slot::Raw(8)).unwrap();
        let a = list[0].1.as_ref().unwrap();
        let H3dValue::Transform(c) = &a.elements[0].value else {
            panic!("type 4")
        };
        let Channel::Curve(c) = &c[channel] else {
            panic!("a curve")
        };
        c.keys().map(|k| (k.frame, k.value)).collect()
    }

    fn edited(b: &[u8], edits: &[KeyEdit]) -> Result<AnimEdited, H3dError> {
        let mut p = AnimPatch::new(b)?;
        for e in edits {
            p.set(e)?;
        }
        p.finish()
    }

    #[test]
    fn a_value_inside_the_range_rounds_to_its_step() {
        let b = arm(0x22, steps());
        let out = edited(&b, &[key(3, 1, Some(2.4), None)]).unwrap();
        assert_eq!(
            read_keys(&out.bytes, 3),
            [(0.0, 1.0), (5.0, 2.5), (10.0, 3.0)]
        );
        assert!(!out.notes[0].requantised);
        assert_eq!(out.notes[0].after, (5.0, 2.5));
        // one key's four bytes
        let diff = b.iter().zip(&out.bytes).filter(|(x, y)| x != y).count();
        assert!((1..=4).contains(&diff), "{diff}");
    }

    #[test]
    fn every_key_set_to_itself_changes_nothing() {
        for compat in [0x22, 0x08] {
            let b = arm(compat, steps());
            let mut edits = Vec::new();
            for channel in 3..6 {
                for (k, (frame, value)) in read_keys(&b, channel).into_iter().enumerate() {
                    edits.push(key(channel, k, Some(value), Some(frame)));
                }
            }
            assert_eq!(edited(&b, &edits).unwrap().bytes, b, "{compat:#x}");
        }
    }

    #[test]
    fn a_raw_value_that_reads_as_another_is_kept() {
        // at 1000 an f32 step is larger than the curve's: raw 1 reads as raw 0 does
        let fine = CurveSpec {
            scale: 1e-5,
            offset: 1000.0,
            keys: vec![[0, 1, 0, 0], [10, 0, 0, 0]],
            ..steps()
        };
        let b = arm(0x22, fine);
        let mut p = AnimPatch::new(&b).unwrap();
        let note = p.set(&key(5, 0, Some(1000.0), None)).unwrap();
        assert!(note.kept);
        assert!(!p.set(&key(5, 1, Some(1000.0), None)).unwrap().kept);
        assert_eq!(p.finish().unwrap().bytes, b);
    }

    #[test]
    fn a_value_outside_the_range_requantises_the_curve() {
        let b = arm(0x22, steps());
        // below the offset: values -5 to 3
        let out = edited(&b, &[key(3, 1, Some(-5.0), None)]).unwrap();
        let keys = read_keys(&out.bytes, 3);
        let step = 8.0 / ((1u32 << 20) - 1) as f32;
        assert_eq!(keys[1], (5.0, -5.0));
        for (k, want) in [(0, 1.0), (2, 3.0)] {
            assert!((keys[k].1 - want).abs() <= step, "{keys:?}");
        }
        let n = out.notes[0];
        assert!(n.requantised && n.moved <= step, "{n:?} {step}");
        // a key edited first stays near its value when a later edit re-quantises
        let out = edited(
            &b,
            &[key(3, 2, Some(2.5), None), key(3, 1, Some(-5.0), None)],
        )
        .unwrap();
        assert!((read_keys(&out.bytes, 3)[2].1 - 2.5).abs() <= step);
        // a curve of one value (scale 0, every raw 0) takes another too
        let flat = CurveSpec {
            scale: 0.0,
            offset: 5.0,
            keys: vec![[0, 0, 0, 0], [10, 0, 0, 0]],
            ..steps()
        };
        let b = arm(0x22, flat);
        let out = edited(&b, &[key(5, 0, Some(6.0), None)]).unwrap();
        assert_eq!(read_keys(&out.bytes, 5), [(0.0, 6.0), (10.0, 5.0)]);
    }

    #[test]
    fn frames_move_between_their_neighbours_on_whole_steps() {
        let b = arm(0x22, steps());
        let out = edited(
            &b,
            &[key(4, 1, None, Some(7.0)), key(3, 1, None, Some(6.0))],
        )
        .unwrap();
        assert_eq!(read_keys(&out.bytes, 4)[1], (7.0, 1.0));
        assert_eq!(read_keys(&out.bytes, 3)[1], (6.0, 2.0));
        let why = |e: KeyEdit| edited(&b, &[e]).unwrap_err().to_string();
        assert!(why(key(4, 1, None, Some(12.0))).contains("strictly between"));
        assert!(why(key(4, 0, None, Some(1.0))).contains("first and the last"));
        assert!(why(key(4, 2, None, Some(9.0))).contains("first and the last"));
        assert!(why(key(3, 1, None, Some(7.5))).contains("whole step"));
    }

    #[test]
    fn quantised_frames_move_on_their_own_steps() {
        // format 4 stores frames in 1/32 of the frame scale; formats 2 and 5 in whole ones, 8 bits
        for (format, raw, scale, to, off) in [
            (4u8, [0u32, 64, 320], 1.0f32, 2.5f32, 2.51f32),
            (5, [0, 5, 10], 2.0, 12.0, 11.0),
            (2, [0, 5, 10], 2.0, 14.0, 13.0),
        ] {
            let z = CurveSpec {
                format,
                frame_scale: scale,
                keys: raw.iter().map(|&f| [f, 1, 0, 0]).collect(),
                ..steps()
            };
            let b = arm(0x22, z);
            let out = edited(&b, &[key(5, 1, None, Some(to))]).unwrap();
            assert_eq!(read_keys(&out.bytes, 5)[1].0, to, "format {format}");
            let why = edited(&b, &[key(5, 1, None, Some(off))]).unwrap_err();
            assert!(
                why.to_string().contains("whole step"),
                "format {format}: {why}"
            );
        }
    }

    #[test]
    fn what_is_no_curve_is_refused() {
        let b = arm(0x22, steps());
        let why = |e: KeyEdit| edited(&b, &[e]).unwrap_err().to_string();
        assert!(why(key(0, 0, Some(2.0), None)).contains("a constant"));
        assert!(
            why(KeyEdit {
                element: 1,
                ..key(1, 0, Some(2.0), None)
            })
            .contains("baked")
        );
        assert!(
            why(KeyEdit {
                slot: 10,
                ..key(3, 0, Some(2.0), None)
            })
            .contains("slot 10")
        );
        assert!(
            why(KeyEdit {
                animation: 5,
                ..key(3, 0, Some(2.0), None)
            })
            .contains("no animation")
        );
        assert!(why(key(3, 3, Some(2.0), None)).contains("no key 3"));
        assert!(why(key(9, 0, Some(2.0), None)).contains("no such"));
        assert!(why(key(3, 0, None, None)).contains("give a value"));
        assert!(why(key(3, 0, Some(f32::NAN), None)).contains("not a number"));
    }

    /// The main-relative word of `arm`'s channel `channel` and its curve header.
    fn header_of(p: &AnimPatch, channel: usize) -> u32 {
        p.sites[&(8, 0, 0, channel)].clone().unwrap()
    }

    #[test]
    fn a_format_no_sample_of_its_version_holds_is_refused() {
        // 0x20's samples hold formats 2 and 3 only
        let b = arm(0x20, steps());
        let why = edited(&b, &[key(4, 1, Some(2.0), None)]).unwrap_err();
        assert!(
            why.to_string()
                .contains("BCH 0x20: key format 0: not written yet"),
            "{why}"
        );
        assert!(allowed(0x20, 3) && allowed(0x08, 8) && !allowed(0x07, 8) && !allowed(0x04, 7));
    }

    #[test]
    fn a_shared_curve_says_so_and_shared_keys_are_refused() {
        let b = arm(0x22, steps());
        let p = AnimPatch::new(&b).unwrap();
        let (x, z) = (header_of(&p, 3), header_of(&p, 5));
        // channel 5's word names channel 3's curve
        let bch = Bch::parse(&b).unwrap();
        let main = bch.span(Section::Main).offset as usize;
        let ctx = Ctx::new(&bch);
        let table = ctx
            .offset(bch.entries(Slot::Raw(8)).unwrap()[0].offset + 12)
            .unwrap()
            .unwrap();
        let el = ctx.offset(table).unwrap().unwrap();
        let mut one = b.clone();
        let w = main + (el + 12 + 4 * 5) as usize;
        one[w..w + 4].copy_from_slice(&x.to_le_bytes());
        let out = edited(&one, &[key(5, 1, Some(2.5), None)]).unwrap();
        assert_eq!(out.notes[0].shared, 1);
        assert_eq!(read_keys(&out.bytes, 3)[1].1, 2.5);
        // channel 5's own header reaches channel 3's keys
        let mut two = b.clone();
        let keys = ctx.offset(x + 32).unwrap().unwrap();
        let w = main + (z + 32) as usize;
        two[w..w + 4].copy_from_slice(&keys.to_le_bytes());
        let why = edited(&two, &[key(3, 1, Some(2.5), None)]).unwrap_err();
        assert!(
            why.to_string().contains("shared with another curve"),
            "{why}"
        );
    }

    #[test]
    fn segments_two_older_curves_share_are_refused() {
        // channel 4's wrapper names channel 5's segments: the constant would change both
        let z = CurveSpec {
            end: 10.0,
            segments: vec![CurveSpec {
                format: 8,
                keys: vec![[0, 9.0f32.to_bits(), 0, 0]],
                ..CurveSpec::floats(20.0, 30.0, 0, &[])
            }],
            ..steps()
        };
        let b = arm(0x08, z);
        let p = AnimPatch::new(&b).unwrap();
        let (y, z) = (header_of(&p, 4), header_of(&p, 5));
        let main = Bch::parse(&b).unwrap().span(Section::Main).offset as usize;
        let mut one = b.clone();
        let (from, to) = (main + z as usize + 12, main + y as usize + 12);
        let words = one[from..from + 8].to_vec();
        one[to..to + 8].copy_from_slice(&words);
        assert_eq!(read_keys(&one, 4), read_keys(&one, 5));
        for k in [1, 3] {
            let why = edited(&one, &[key(5, k, Some(4.0), None)]).unwrap_err();
            assert!(
                why.to_string().contains("shared with another curve"),
                "{why}"
            );
        }
    }

    #[test]
    fn a_refused_edit_leaves_nothing_behind() {
        let b = arm(0x22, steps());
        // a span of 6e38 overflows f32 in the decode: the value is refused after the frame moved
        let first = key(3, 0, Some(-3e38), None);
        let mut p = AnimPatch::new(&b).unwrap();
        p.set(&first).unwrap();
        let why = p.set(&key(3, 1, Some(3e38), Some(6.0))).unwrap_err();
        assert!(why.to_string().contains("cannot hold"), "{why}");
        let (got, want) = (p.finish().unwrap(), edited(&b, &[first]).unwrap());
        assert!(got.bytes == want.bytes && got.notes == want.notes);
    }

    #[test]
    fn older_segments_take_keys_by_their_place_and_constants_by_value() {
        let z = CurveSpec {
            end: 10.0,
            segments: vec![
                CurveSpec {
                    format: 6,
                    ..CurveSpec::floats(
                        10.0,
                        20.0,
                        0,
                        &[[0.0, 7.0, 0.0, 0.0], [10.0, 8.0, 0.0, 0.0]],
                    )
                },
                CurveSpec {
                    format: 8,
                    keys: vec![[0, 9.0f32.to_bits(), 0, 0]],
                    ..CurveSpec::floats(20.0, 30.0, 0, &[])
                },
            ],
            ..steps()
        };
        let b = arm(0x08, z);
        assert_eq!(read_keys(&b, 5)[3], (10.0, 7.0));
        let out = edited(
            &b,
            &[
                key(5, 4, Some(8.5), None),
                key(5, 5, Some(4.0), None),
                key(5, 1, Some(2.5), None),
            ],
        )
        .unwrap();
        let keys = read_keys(&out.bytes, 5);
        assert_eq!(
            (keys[1], keys[4], keys[5]),
            ((5.0, 2.5), (20.0, 8.5), (20.0, 4.0))
        );
        let why = edited(&b, &[key(5, 5, None, Some(21.0))]).unwrap_err();
        assert!(why.to_string().contains("first and the last"));
    }
}
