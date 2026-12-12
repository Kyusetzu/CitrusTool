//! HCA: CRI's transform codec (version 2.0, not encrypted), decoded and encoded.
//!
//! A file is a header of chunks (`HCA`, `fmt`, `comp` or `dec`, optional `vbr`, `ath`, `loop`,
//! `ciph`, `rva`, `comm`, `pad`; big-endian, the magics' top bits may be set) ending in a CRC16,
//! then frames of a fixed size. A frame holds 1,024 samples per channel in 8 subframes of 128: a
//! sync word, a noise level, per channel scale factors (6 bits, delta coded) and, for the second
//! channel of a stereo pair, intensities, else high-frequency scales; then per subframe the
//! quantised spectrum, which an inverse MDCT of 128 turns into samples with a sine-like window.
//! Every frame ends in a CRC16 (polynomial 0x8005) over itself that comes out zero.
//!
//! The decoder follows the public descriptions of the format (the tables in `tables.rs` are its
//! facts); the encoder ([`encode`]) is our own.

mod encode;
mod tables;

pub use encode::encode;

use crate::AudioError;
use tables::*;

const WHAT: &str = "HCA";

/// Samples per frame and per subframe.
pub const FRAME_SAMPLES: usize = 1024;
const SUB: usize = 128;

/// What a file's header says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HcaInfo {
    pub version: u16,
    pub channels: usize,
    pub rate: u32,
    pub frames: u32,
    /// Silent samples the encoder put before the sound and after it.
    pub delay: u16,
    pub padding: u16,
    pub frame_size: u16,
    /// `comp`: minimum and maximum resolution, track count, channel configuration, total, base
    /// and stereo band count, bands per high-frequency group.
    pub comp: [u8; 8],
    /// `loop`: start frame, end frame, start delay, end padding.
    pub loop_chunk: Option<(u32, u32, u16, u16)>,
    pub ath_type: u16,
    pub ciph: Option<u16>,
    /// `rva`: the volume, as its raw bits.
    pub rva: Option<u32>,
    /// Where the frames start (the header's length).
    pub head_len: usize,
}

impl HcaInfo {
    /// The samples per channel, without the encoder's delay and padding.
    pub fn samples(&self) -> u32 {
        let all = u64::from(self.frames) * FRAME_SAMPLES as u64;
        let n = all.saturating_sub(u64::from(self.delay) + u64::from(self.padding));
        u32::try_from(n).unwrap_or(u32::MAX)
    }

    /// The loop in samples (start, end), counted as [`HcaInfo::samples`] counts them.
    pub fn looping(&self) -> Option<(u32, u32)> {
        let (start, end, start_delay, end_padding) = self.loop_chunk?;
        // a loop outside the frames or backwards is no loop
        if start > end || end >= self.frames {
            return None;
        }
        let (f, d) = (FRAME_SAMPLES as u64, u64::from(self.delay));
        let s = (u64::from(start) * f + u64::from(start_delay)).saturating_sub(d);
        let e = ((u64::from(end) + 1) * f).saturating_sub(u64::from(end_padding) + d);
        let e = e.min(u64::from(self.samples()));
        (s < e).then_some((s as u32, e as u32))
    }

    pub(crate) fn total_bands(&self) -> usize {
        usize::from(self.comp[4])
    }
    pub(crate) fn base_bands(&self) -> usize {
        usize::from(self.comp[5])
    }
    pub(crate) fn stereo_bands(&self) -> usize {
        usize::from(self.comp[6])
    }
    pub(crate) fn hfr_bands(&self) -> usize {
        usize::from(self.comp[7])
    }

    /// How many high-frequency scale groups follow the coded bands.
    pub(crate) fn hfr_groups(&self) -> usize {
        let rest = self
            .total_bands()
            .saturating_sub(self.base_bands() + self.stereo_bands());
        match self.hfr_bands() {
            0 => 0,
            b => rest.div_ceil(b),
        }
    }

    /// Each channel's type: 0 discrete, 1 the first of a stereo pair, 2 its second.
    pub(crate) fn channel_types(&self) -> Vec<u8> {
        let tracks = usize::from(self.comp[2]).max(1);
        let per = self.channels / tracks;
        let config = self.comp[3];
        let mut r = vec![0u8; self.channels];
        if self.stereo_bands() > 0 && per > 1 {
            for t in 0..tracks {
                let x = &mut r[t * per..(t + 1) * per];
                match per {
                    2 | 3 => (x[0], x[1]) = (1, 2),
                    4 => {
                        (x[0], x[1]) = (1, 2);
                        if config == 0 {
                            (x[2], x[3]) = (1, 2);
                        }
                    }
                    5 => {
                        (x[0], x[1]) = (1, 2);
                        if config <= 2 {
                            (x[3], x[4]) = (1, 2);
                        }
                    }
                    6 | 7 => (x[0], x[1], x[4], x[5]) = (1, 2, 1, 2),
                    8 => (x[0], x[1], x[4], x[5], x[6], x[7]) = (1, 2, 1, 2, 1, 2),
                    _ => {}
                }
            }
        }
        r
    }

    /// The bands channel type `kind` codes.
    pub(crate) fn coded(&self, kind: u8) -> usize {
        self.base_bands() + if kind == 2 { 0 } else { self.stereo_bands() }
    }

    /// The absolute-threshold curve (`ath` type 1 from the base curve, type 0 flat).
    pub(crate) fn ath(&self) -> [u8; SUB] {
        let mut ath = [0u8; SUB];
        if self.ath_type == 1 {
            let mut acc = 0u32;
            for (i, a) in ath.iter_mut().enumerate() {
                acc += self.rate;
                let index = (acc >> 13) as usize;
                if index >= 654 {
                    ath[i..].fill(0xFF);
                    break;
                }
                *a = ATH_BASE[index];
            }
        }
        ath
    }
}

/// CRC16, polynomial 0x8005, most significant bit first, starting at 0.
pub(crate) fn crc16(b: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &x in b {
        crc ^= u16::from(x) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                crc << 1 ^ 0x8005
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// A chunk's magic without the top bits some files set.
fn magic(b: &[u8], at: usize) -> Option<[u8; 4]> {
    let m = b.get(at..at + 4)?;
    Some([m[0] & 0x7F, m[1] & 0x7F, m[2] & 0x7F, m[3] & 0x7F])
}

/// Whether `head` starts as an HCA file.
pub fn is_hca(head: &[u8]) -> bool {
    magic(head, 0) == Some(*b"HCA\0")
}

/// The header of the HCA file `b`, checked: version 2.0, not encrypted, its CRC.
pub fn info(b: &[u8]) -> Result<HcaInfo, AudioError> {
    let bad = |why: &str| AudioError::format(WHAT, why.to_string());
    let short = || bad("the header ends early");
    if !is_hca(b) {
        return Err(bad("no HCA magic"));
    }
    if b[..4] != *b"HCA\0" {
        return Err(AudioError::Unsupported("a masked HCA header".into()));
    }
    let version = be16(b, 4).ok_or_else(short)?;
    if version != 0x0200 {
        return Err(AudioError::Unsupported(format!(
            "HCA version {version:#06x}"
        )));
    }
    let head_len = usize::from(be16(b, 6).ok_or_else(short)?);
    let head = b.get(..head_len).ok_or_else(short)?;
    if head_len < 8 + 16 + 16 || crc16(head) != 0 {
        return Err(bad("the header's CRC does not hold"));
    }
    if magic(head, 8) != Some(*b"fmt\0") {
        return Err(bad("no fmt chunk"));
    }
    let channels = usize::from(head[12]);
    let rate = be32(head, 12).ok_or_else(short)? & 0x00FF_FFFF;
    let frames = be32(head, 16).ok_or_else(short)?;
    let delay = be16(head, 20).ok_or_else(short)?;
    let padding = be16(head, 22).ok_or_else(short)?;
    if magic(head, 24) != Some(*b"comp") {
        return Err(AudioError::Unsupported(
            "an HCA header without a comp chunk".into(),
        ));
    }
    let frame_size = be16(head, 28).ok_or_else(short)?;
    let mut comp = [0u8; 8];
    comp.copy_from_slice(&head[30..38]);
    let mut i = HcaInfo {
        version,
        channels,
        rate,
        frames,
        delay,
        padding,
        frame_size,
        comp,
        loop_chunk: None,
        ath_type: 0,
        ciph: None,
        rva: None,
        head_len,
    };
    let mut at = 40;
    while at + 4 <= head_len - 2 {
        match &magic(head, at).ok_or_else(short)? {
            b"vbr\0" => at += 8,
            b"ath\0" => {
                i.ath_type = be16(head, at + 4).ok_or_else(short)?;
                at += 6;
            }
            b"loop" => {
                i.loop_chunk = Some((
                    be32(head, at + 4).ok_or_else(short)?,
                    be32(head, at + 8).ok_or_else(short)?,
                    be16(head, at + 12).ok_or_else(short)?,
                    be16(head, at + 14).ok_or_else(short)?,
                ));
                at += 16;
            }
            b"ciph" => {
                i.ciph = Some(be16(head, at + 4).ok_or_else(short)?);
                at += 6;
            }
            b"rva\0" => {
                i.rva = Some(be32(head, at + 4).ok_or_else(short)?);
                at += 8;
            }
            _ => break,
        }
    }
    if i.ciph.is_some_and(|c| c != 0) {
        return Err(AudioError::Unsupported("encrypted HCA".into()));
    }
    if !(1..=16).contains(&channels)
        || rate == 0
        || i.total_bands() > SUB
        || i.total_bands() < i.base_bands()
        || i.base_bands() + i.stereo_bands() + i.hfr_groups() > SUB
        || usize::from(frame_size) < 8
        || i.ath_type > 1
    {
        return Err(bad("the header's values do not fit together"));
    }
    let all = u64::from(frames) * FRAME_SAMPLES as u64;
    if all < u64::from(i.delay) + u64::from(i.padding) {
        return Err(bad("the delay and padding run past the frames"));
    }
    if all * channels as u64 > MAX_SAMPLES as u64 {
        return Err(bad("the wave is too long to decode"));
    }
    if b.len() < head_len + frames as usize * usize::from(frame_size) {
        return Err(bad("the frames run past the file"));
    }
    Ok(i)
}

/// Bits most significant first.
pub(crate) struct Bits<'a> {
    b: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn read(&mut self, n: usize) -> u32 {
        let mut v = 0u32;
        for _ in 0..n {
            let byte = self.b.get(self.pos / 8).copied().unwrap_or(0);
            v = v << 1 | u32::from(byte >> (7 - self.pos % 8) & 1);
            self.pos += 1;
        }
        v
    }
}

/// One channel's state across frames.
#[derive(Clone)]
pub(crate) struct Channel {
    kind: u8,
    count: usize,
    scale_factors: [u8; SUB],
    scale: [u8; SUB],
    intensity: [u8; 8],
    hfr_scale: [u8; SUB],
    base: [f32; SUB],
    spectrum: [f32; SUB],
    prev: [f32; SUB],
}

/// The inverse MDCT of 128 bins, the half that overlaps: `cos[n][k]` for output `n`.
pub(crate) struct Imdct {
    cos: Vec<f32>,
}

impl Imdct {
    pub(crate) fn new() -> Imdct {
        let mut cos = vec![0f32; SUB * SUB];
        for n in 0..SUB {
            for k in 0..SUB {
                let x = std::f64::consts::PI / SUB as f64 * (n as f64 + 128.5) * (k as f64 + 0.5);
                // negated, as the reference decoders produce it
                cos[n * SUB + k] = (-x.cos() / 8.0) as f32;
            }
        }
        Imdct { cos }
    }

    /// `spectrum` to 128 samples into `out`, overlapped with the channel's previous half.
    fn run(&self, spectrum: &[f32; SUB], prev: &mut [f32; SUB], out: &mut [f32]) {
        let mut cur = [0f32; SUB];
        for (n, c) in cur.iter_mut().enumerate() {
            let row = &self.cos[n * SUB..(n + 1) * SUB];
            *c = row.iter().zip(spectrum).map(|(a, b)| a * b).sum();
        }
        let half = SUB / 2;
        for i in 0..half {
            let j = SUB - 1 - i;
            let (s0, s1) = (prev[half + i], cur[half - 1 - i]);
            let (wi, wj) = (WINDOW[i], WINDOW[j]);
            out[i] = s0 * wj - s1 * wi;
            out[j] = s0 * wi + s1 * wj;
        }
        *prev = cur;
    }
}

/// Decodes the frames of `b` (described by `i`), all of them, as floats per channel: the
/// encoder's delay and padding still in.
pub fn decode_untrimmed(b: &[u8], i: &HcaInfo) -> Result<Vec<Vec<f32>>, AudioError> {
    let types = i.channel_types();
    let mut ch: Vec<Channel> = types
        .iter()
        .map(|&kind| Channel {
            kind,
            count: i.coded(kind),
            scale_factors: [0; SUB],
            scale: [0; SUB],
            intensity: [0; 8],
            hfr_scale: [0; SUB],
            base: [0.0; SUB],
            spectrum: [0.0; SUB],
            prev: [0.0; SUB],
        })
        .collect();
    let ath = i.ath();
    let imdct = Imdct::new();
    let total = i.frames as usize * FRAME_SAMPLES;
    let mut out = vec![vec![0f32; total]; i.channels];
    let fs = usize::from(i.frame_size);
    for f in 0..i.frames as usize {
        let frame = &b[i.head_len + f * fs..i.head_len + (f + 1) * fs];
        if crc16(frame) != 0 {
            return Err(AudioError::format(
                WHAT,
                format!("frame {f}: its CRC does not hold"),
            ));
        }
        let mut r = Bits { b: frame, pos: 0 };
        if r.read(16) != 0xFFFF {
            return Err(AudioError::format(WHAT, format!("frame {f}: no sync word")));
        }
        let a = r.read(9) as i32;
        let e = r.read(7) as i32;
        let noise = (a << 8) - e;
        for c in ch.iter_mut() {
            unpack(c, &mut r, i.hfr_groups(), noise, &ath);
        }
        for sub in 0..8 {
            for c in ch.iter_mut() {
                dequantize(c, &mut r);
            }
            for c in ch.iter_mut() {
                reconstruct_hfr(c, i);
            }
            for k in 0..ch.len().saturating_sub(1) {
                let (l, rr) = ch.split_at_mut(k + 1);
                intensity(&mut l[k], &mut rr[0], sub, i);
            }
            for (n, c) in ch.iter_mut().enumerate() {
                let at = f * FRAME_SAMPLES + sub * SUB;
                imdct.run(&c.spectrum, &mut c.prev, &mut out[n][at..at + SUB]);
            }
        }
    }
    Ok(out)
}

#[allow(clippy::needless_range_loop)] // several arrays share one index
fn unpack(c: &mut Channel, r: &mut Bits, hfr_groups: usize, noise: i32, ath: &[u8; SUB]) {
    let delta_bits = r.read(3) as usize;
    if delta_bits > 5 {
        for i in 0..c.count {
            c.scale_factors[i] = r.read(6) as u8;
        }
    } else if delta_bits > 0 {
        let mut factor = r.read(6) as i32;
        let max = (1i32 << delta_bits) - 1;
        let half = max >> 1;
        c.scale_factors[0] = factor as u8;
        for i in 1..c.count {
            let delta = r.read(delta_bits) as i32;
            if delta == max {
                factor = r.read(6) as i32;
            } else {
                factor += delta - half;
            }
            factor = factor.clamp(0, 63);
            c.scale_factors[i] = factor as u8;
        }
    } else {
        c.scale_factors = [0; SUB];
    }
    if c.kind == 2 {
        c.intensity[0] = r.read(4) as u8;
        if c.intensity[0] < 15 {
            for k in 1..8 {
                c.intensity[k] = r.read(4) as u8;
            }
        }
    } else {
        for g in 0..hfr_groups {
            c.hfr_scale[g] = r.read(6) as u8;
        }
    }
    for i in 0..c.count {
        let sf = i32::from(c.scale_factors[i]);
        c.scale[i] = if sf != 0 {
            let s = i32::from(ath[i]) + ((noise + i as i32) >> 8) - ((sf * 5) >> 1) + 2;
            RESOLUTION[s.clamp(0, 58) as usize]
        } else {
            0
        };
    }
    c.scale[c.count..].fill(0);
    for i in 0..c.count {
        c.base[i] = DEQUANTIZER_SCALING[usize::from(c.scale_factors[i])]
            * QUANT_STEP[usize::from(c.scale[i])];
    }
}

fn dequantize(c: &mut Channel, r: &mut Bits) {
    for i in 0..c.count {
        let scale = usize::from(c.scale[i]);
        let bits = usize::from(MAX_BITS[scale]);
        let mut value = r.read(bits) as i32;
        let factor = if scale > 7 {
            value = (1 - ((value & 1) << 1)) * (value >> 1);
            if value == 0 {
                r.pos -= 1;
            }
            value as f32
        } else {
            let at = value as usize + (scale << 4);
            r.pos = r.pos + usize::from(SPECTRUM_BITS[at]) - bits;
            f32::from(SPECTRUM_VALUE[at])
        };
        c.spectrum[i] = factor * c.base[i];
    }
    c.spectrum[c.count..].fill(0.0);
}

fn reconstruct_hfr(c: &mut Channel, i: &HcaInfo) {
    let per = i.hfr_bands();
    if c.kind == 2 || per == 0 {
        return;
    }
    let start = i.base_bands() + i.stereo_bands();
    let total = i.total_bands();
    let (mut k, mut l) = (start, start as isize - 1);
    for g in 0..i.hfr_groups() {
        let mut j = 0;
        while j < per && k < total && l >= 0 {
            let d =
                (i32::from(c.hfr_scale[g]) - i32::from(c.scale_factors[l as usize])).clamp(-64, 63);
            c.spectrum[k] = SCALE_CONVERSION[(64 + d) as usize] * c.spectrum[l as usize];
            j += 1;
            k += 1;
            l -= 1;
        }
    }
    c.spectrum[SUB - 1] = 0.0;
}

fn intensity(c1: &mut Channel, c2: &mut Channel, sub: usize, i: &HcaInfo) {
    if c1.kind != 1 || i.stereo_bands() == 0 {
        return;
    }
    let l = INTENSITY[usize::from(c2.intensity[sub])];
    let r = l - 2.0;
    let base = i.base_bands();
    for k in base..base + (i.total_bands() - base) {
        c2.spectrum[k] = c1.spectrum[k] * r;
        c1.spectrum[k] *= l;
    }
}

/// The most samples, over all channels, a wave may hold (512 MiB of decoded floats).
pub const MAX_SAMPLES: usize = 1 << 27;

/// A float sample as a 16-bit one.
pub fn to_i16(x: f32) -> i16 {
    (x * 32768.0).round().clamp(-32768.0, 32767.0) as i16
}

/// The samples of the HCA file `b`, per channel, without the encoder's delay and padding.
pub fn decode(b: &[u8]) -> Result<(HcaInfo, Vec<Vec<i16>>), AudioError> {
    let i = info(b)?;
    let raw = decode_untrimmed(b, &i)?;
    let (from, n) = (usize::from(i.delay), i.samples() as usize);
    let pcm = raw
        .iter()
        .map(|c| c[from..from + n].iter().map(|&x| to_i16(x)).collect())
        .collect();
    Ok((i, pcm))
}

#[cfg(test)]
mod tests;
