//! Our HCA encoder: the decoder's synthesis run backwards (its transpose), scale factors from each
//! band's peak, the noise level searched so the frame fills, intensity stereo and high-frequency
//! reconstruction where `comp` asks for them.

use super::*;

/// Silent samples put before the sound: one subframe, so the first block has its overlap.
const DELAY: usize = SUB;

/// Bits most significant first, into bytes.
struct Writer {
    b: Vec<u8>,
    pos: usize,
}

impl Writer {
    fn put(&mut self, v: u32, n: usize) {
        for k in (0..n).rev() {
            if self.pos / 8 >= self.b.len() {
                self.b.push(0);
            }
            if v >> k & 1 != 0 {
                self.b[self.pos / 8] |= 0x80 >> (self.pos % 8);
            }
            self.pos += 1;
        }
    }
}

/// The analysis of subframe `g` from its output block `y` and the next one `next`: the spectrum
/// the decoder turns back into them.
pub(super) fn analyze(t: &Imdct, y: &[f32], next: &[f32]) -> [f32; SUB] {
    let half = SUB / 2;
    let mut g = [0f32; SUB];
    for i in 0..half {
        let j = SUB - 1 - i;
        g[half - 1 - i] = -WINDOW[i] * y[i] + WINDOW[j] * y[j];
        g[half + i] = WINDOW[j] * next[i] + WINDOW[i] * next[j];
    }
    let mut x = [0f32; SUB];
    for (n, &gn) in g.iter().enumerate() {
        if gn != 0.0 {
            let row = &t.cos[n * SUB..(n + 1) * SUB];
            for (xk, c) in x.iter_mut().zip(row) {
                *xk += c * gn;
            }
        }
    }
    x
}

/// The smallest scale factor whose step covers `peak`.
fn scale_of(peak: f32) -> u8 {
    if peak <= DEQUANTIZER_SCALING[0] {
        return 0;
    }
    (1..64)
        .find(|&s| DEQUANTIZER_SCALING[s] >= peak)
        .unwrap_or(63) as u8
}

/// The largest magnitude resolution `r` codes.
fn max_q(r: usize) -> i32 {
    match r {
        0 => 0,
        1..=7 => r as i32,
        _ => (1 << (MAX_BITS[r] - 1)) - 1,
    }
}

/// The code (bits, length) of value `q` at resolution `r` (1 to 7).
fn small_code(r: usize, q: i32) -> (u32, usize) {
    let bits = usize::from(MAX_BITS[r]);
    (0..1usize << bits)
        .find(|&j| i32::from(SPECTRUM_VALUE[r * 16 + j]) == q)
        .map(|j| {
            let len = usize::from(SPECTRUM_BITS[r * 16 + j]);
            ((j >> (bits - len)) as u32, len)
        })
        .expect("every value in range has a code")
}

/// The bits of value `q` at resolution `r`.
fn code(r: usize, q: i32) -> (u32, usize) {
    match r {
        0 => (0, 0),
        1..=7 => small_code(r, q),
        _ => {
            let bits = usize::from(MAX_BITS[r]);
            if q == 0 {
                (0, bits - 1)
            } else {
                ((q.unsigned_abs() << 1) | u32::from(q < 0), bits)
            }
        }
    }
}

/// How the scale factors are coded: the delta width and its bit count.
fn scale_coding(sf: &[u8]) -> (usize, usize) {
    if sf.iter().all(|&s| s == 0) {
        return (0, 3);
    }
    let mut best = (6, 3 + 6 * sf.len());
    for db in 1..=5usize {
        let max = (1i32 << db) - 1;
        let half = max >> 1;
        let mut bits = 3 + 6;
        for w in sf.windows(2) {
            let d = i32::from(w[1]) - i32::from(w[0]) + half;
            bits += if (0..max).contains(&d) { db } else { db + 6 };
        }
        if bits < best.1 {
            best = (db, bits);
        }
    }
    best
}

fn write_scales(w: &mut Writer, sf: &[u8], db: usize) {
    w.put(db as u32, 3);
    match db {
        0 => {}
        6 => sf.iter().for_each(|&s| w.put(u32::from(s), 6)),
        _ => {
            let max = (1i32 << db) - 1;
            let half = max >> 1;
            w.put(u32::from(sf[0]), 6);
            for p in sf.windows(2) {
                let d = i32::from(p[1]) - i32::from(p[0]) + half;
                if (0..max).contains(&d) {
                    w.put(d as u32, db);
                } else {
                    w.put(max as u32, db);
                    w.put(u32::from(p[1]), 6);
                }
            }
        }
    }
}

/// One channel's frame: its type, coded bands, scale factors, high-frequency scales,
/// intensities and the 8 subframes' spectra.
struct Chan {
    kind: u8,
    count: usize,
    sf: Vec<u8>,
    hfr: Vec<u8>,
    intensity: [u8; 8],
    spec: Vec<[f32; SUB]>,
}

/// The resolution of each band at noise level `noise`.
fn resolutions(c: &Chan, noise: i32, ath: &[u8; SUB]) -> Vec<usize> {
    (0..c.count)
        .map(|i| {
            let sf = i32::from(c.sf[i]);
            if sf == 0 {
                return 0;
            }
            let s = i32::from(ath[i]) + ((noise + i as i32) >> 8) - ((sf * 5) >> 1) + 2;
            usize::from(RESOLUTION[s.clamp(0, 58) as usize])
        })
        .collect()
}

fn quantize(v: f32, sf: u8, r: usize) -> i32 {
    if r == 0 {
        return 0;
    }
    let step = DEQUANTIZER_SCALING[usize::from(sf)] * QUANT_STEP[r];
    ((v / step).round() as i32).clamp(-max_q(r), max_q(r))
}

/// The noise level for an index: noise = a·256 − e with a in 0..512 and e in 0..128, in order.
fn noise_of(idx: u32) -> (i32, u32, u32) {
    let (a, k) = (idx / 128, idx % 128);
    let e = 127 - k;
    ((a as i32) * 256 - e as i32, a, e)
}

const NOISE_STEPS: u32 = 512 * 128;

/// The bits of one frame's channels at noise level `noise` (header bits per channel included).
fn frame_bits(ch: &[Chan], noise: i32, ath: &[u8; SUB]) -> usize {
    let mut bits = 16 + 16 + 16;
    for c in ch {
        bits += scale_coding(&c.sf).1;
        bits += if c.kind == 2 { 32 } else { 6 * c.hfr.len() };
        let res = resolutions(c, noise, ath);
        for s in &c.spec {
            for (i, &r) in res.iter().enumerate() {
                bits += code(r, quantize(s[i], c.sf[i], r)).1;
            }
        }
    }
    bits
}

fn write_frame(ch: &[Chan], idx: u32, ath: &[u8; SUB], size: usize) -> Vec<u8> {
    let (noise, a, e) = noise_of(idx);
    let mut w = Writer {
        b: Vec::with_capacity(size),
        pos: 0,
    };
    w.put(0xFFFF, 16);
    w.put(a, 9);
    w.put(e, 7);
    for c in ch {
        write_scales(&mut w, &c.sf, scale_coding(&c.sf).0);
        if c.kind == 2 {
            c.intensity.iter().for_each(|&x| w.put(u32::from(x), 4));
        } else {
            c.hfr.iter().for_each(|&x| w.put(u32::from(x), 6));
        }
    }
    let res: Vec<Vec<usize>> = ch.iter().map(|c| resolutions(c, noise, ath)).collect();
    for sub in 0..8 {
        for (c, res) in ch.iter().zip(&res) {
            for (i, &r) in res.iter().enumerate() {
                let (v, n) = code(r, quantize(c.spec[sub][i], c.sf[i], r));
                w.put(v, n);
            }
        }
    }
    let mut b = w.b;
    b.resize(size - 2, 0);
    let crc = crc16(&b);
    b.extend(crc.to_be_bytes());
    b
}

/// Intensity stereo for the pair `l`, `r` over bands `from..to` of subframe `s`: the ratio index
/// with the least error, and the shared spectrum it scales.
fn intensity_of(l: &[f32], r: &[f32]) -> (u8, Vec<f32>) {
    let mut best = (f32::MIN, 0usize);
    for (idx, &k) in INTENSITY[..15].iter().enumerate() {
        let (a, b) = (k, k - 2.0);
        let den = a * a + b * b;
        let gain: f32 = l
            .iter()
            .zip(r)
            .map(|(&x, &y)| (a * x + b * y).powi(2))
            .sum::<f32>()
            / den;
        if gain > best.0 {
            best = (gain, idx);
        }
    }
    let k = INTENSITY[best.1];
    let (a, b) = (k, k - 2.0);
    let den = a * a + b * b;
    (
        best.1 as u8,
        l.iter()
            .zip(r)
            .map(|(&x, &y)| (a * x + b * y) / den)
            .collect(),
    )
}

/// Encodes `pcm` (one vector per channel, all as long) as HCA like `like`: its rate, channels,
/// frame size, `comp` settings and absolute-threshold type. 128 silent samples go before the
/// sound; `looping` (start, end in samples) gives the file a loop chunk.
pub fn encode(
    like: &HcaInfo,
    pcm: &[Vec<i16>],
    looping: Option<(u32, u32)>,
) -> Result<Vec<u8>, AudioError> {
    if pcm.len() != like.channels {
        return Err(AudioError::Audio(format!(
            "this wave has {} channels, not {}",
            like.channels,
            pcm.len()
        )));
    }
    let n = pcm.first().map_or(0, Vec::len);
    if pcm.iter().any(|c| c.len() != n) {
        return Err(AudioError::Audio("the channels differ in length".into()));
    }
    if let Some((s, e)) = looping {
        if s >= e || e as usize > n {
            return Err(AudioError::Audio(format!(
                "the loop {s}..{e} does not fit {n} samples"
            )));
        }
    }
    let frames = (DELAY + n).div_ceil(FRAME_SAMPLES).max(1);
    let padding = frames * FRAME_SAMPLES - DELAY - n;
    if u32::try_from(frames).is_err() || frames * FRAME_SAMPLES * pcm.len() > super::MAX_SAMPLES {
        return Err(AudioError::Audio("the wave is too long".into()));
    }
    let total = frames * FRAME_SAMPLES;
    let y: Vec<Vec<f32>> = pcm
        .iter()
        .map(|c| {
            let mut v = vec![0f32; total + SUB];
            for (k, &s) in c.iter().enumerate() {
                v[DELAY + k] = f32::from(s) / 32768.0;
            }
            v
        })
        .collect();
    let t = Imdct::new();
    let types = like.channel_types();
    let ath = like.ath();
    let size = usize::from(like.frame_size);
    let (base, start, all) = (
        like.base_bands(),
        like.base_bands() + like.stereo_bands(),
        like.total_bands(),
    );
    let mut out = header(like, frames as u32, padding as u16, looping);
    for f in 0..frames {
        let mut ch: Vec<Chan> = types
            .iter()
            .enumerate()
            .map(|(k, &kind)| Chan {
                kind,
                count: like.coded(kind),
                sf: Vec::new(),
                hfr: Vec::new(),
                intensity: [0; 8],
                spec: (0..8)
                    .map(|sub| {
                        let at = (f * 8 + sub) * SUB;
                        analyze(&t, &y[k][at..at + SUB], &y[k][at + SUB..at + 2 * SUB])
                    })
                    .collect(),
            })
            .collect();
        // intensity stereo: the first of each pair carries the shared spectrum above `base`
        for k in 0..ch.len().saturating_sub(1) {
            if ch[k].kind != 1 || like.stereo_bands() == 0 {
                continue;
            }
            for sub in 0..8 {
                let (idx, m) =
                    intensity_of(&ch[k].spec[sub][base..all], &ch[k + 1].spec[sub][base..all]);
                ch[k + 1].intensity[sub] = idx;
                ch[k].spec[sub][base..all].copy_from_slice(&m);
            }
        }
        for c in ch.iter_mut() {
            let peak = |b: usize| c.spec.iter().map(|s| s[b].abs()).fold(0f32, f32::max);
            c.sf = (0..c.count).map(|b| scale_of(peak(b))).collect();
            if c.kind != 2 && like.hfr_bands() > 0 {
                let per = like.hfr_bands();
                c.hfr = (0..like.hfr_groups())
                    .map(|g| {
                        let from = start + g * per;
                        let p = (from..(from + per).min(all)).map(peak).fold(0f32, f32::max);
                        scale_of(p)
                    })
                    .collect();
            }
        }
        // the lowest noise level whose frame fits; failing all, drop bands from the top
        let fits = |ch: &[Chan], idx: u32| frame_bits(ch, noise_of(idx).0, &ath) <= size * 8;
        loop {
            if fits(&ch, NOISE_STEPS - 1) {
                let (mut lo, mut hi) = (0, NOISE_STEPS - 1);
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    if fits(&ch, mid) {
                        hi = mid;
                    } else {
                        lo = mid + 1;
                    }
                }
                out.extend(write_frame(&ch, lo, &ath, size));
                break;
            }
            let Some(top) = ch
                .iter_mut()
                .filter_map(|c| c.sf.iter_mut().rposition(|s| *s != 0).map(|p| (p, c)))
                .max_by_key(|(p, _)| *p)
            else {
                return Err(AudioError::Audio(
                    "the frame size is too small for HCA".into(),
                ));
            };
            top.1.sf[top.0] = 0;
        }
    }
    Ok(out)
}

/// The header for `frames` frames like `like`'s, with its loop chunk if `looping`.
fn header(like: &HcaInfo, frames: u32, padding: u16, looping: Option<(u32, u32)>) -> Vec<u8> {
    let mut h = b"HCA\0".to_vec();
    h.extend(0x0200u16.to_be_bytes());
    h.extend([0, 0]);
    h.extend(b"fmt\0");
    h.extend(((like.channels as u32) << 24 | like.rate).to_be_bytes());
    h.extend(frames.to_be_bytes());
    h.extend((DELAY as u16).to_be_bytes());
    h.extend(padding.to_be_bytes());
    h.extend(b"comp");
    h.extend(like.frame_size.to_be_bytes());
    h.extend(like.comp);
    h.extend([0, 0]);
    if like.ath_type != 0 {
        h.extend(b"ath\0");
        h.extend(like.ath_type.to_be_bytes());
    }
    if let Some((s, e)) = looping {
        let (s, e) = (s as usize + DELAY, e as usize + DELAY);
        let end = (e - 1) / FRAME_SAMPLES;
        h.extend(b"loop");
        h.extend(((s / FRAME_SAMPLES) as u32).to_be_bytes());
        h.extend((end as u32).to_be_bytes());
        h.extend(((s % FRAME_SAMPLES) as u16).to_be_bytes());
        h.extend((((end + 1) * FRAME_SAMPLES - e) as u16).to_be_bytes());
    }
    if like.ciph.is_some() {
        h.extend(b"ciph");
        h.extend(0u16.to_be_bytes());
    }
    if let Some(v) = like.rva {
        h.extend(b"rva\0");
        h.extend(v.to_be_bytes());
    }
    h.extend(b"pad\0");
    // as long as the original's header when that fits
    let len = like.head_len.max(h.len() + 2);
    h.resize(len - 2, 0);
    h[6..8].copy_from_slice(&(len as u16).to_be_bytes());
    let crc = crc16(&h);
    h.extend(crc.to_be_bytes());
    h
}
