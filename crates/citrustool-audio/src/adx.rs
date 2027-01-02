//! ADX: CRI's 4-bit ADPCM with a fixed predictor (encoding 3), header versions 3 and 4.
//!
//! The header starts with `80 00`, then the big-endian offset of the copyright string `(c)CRI`;
//! the data follows four bytes after that offset. Byte 4 is the encoding, 5 the block size (18),
//! 6 the bits per sample (4), 7 the channels; then the rate, the sample count, the high-pass
//! cutoff, the version and flags. Version 3 keeps its loop at 0x18, version 4 at 0x24 (flag,
//! start sample, start byte, end sample, end byte). Each block is a 16-bit scale and 32 nibbles;
//! blocks interleave by channel, and a block whose scale has its top bit set ends the stream.

use crate::AudioError;

const WHAT: &str = "ADX";
const COEFF_BITS: u32 = 12;

/// What a file's header says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdxInfo {
    pub channels: usize,
    pub rate: u32,
    pub samples: u32,
    pub cutoff: u16,
    pub version: u8,
    pub block: usize,
    /// Loop start and end sample (end exclusive), as the header states them.
    pub looping: Option<(u32, u32)>,
    /// Where the blocks start.
    pub data: usize,
}

impl AdxInfo {
    /// Samples per block and channel.
    pub fn per_block(&self) -> usize {
        (self.block - 2) * 2
    }

    /// The predictor's two coefficients for this cutoff and rate.
    pub fn coeffs(&self) -> (i32, i32) {
        coeffs(self.cutoff, self.rate)
    }
}

/// The fixed predictor's coefficients (12-bit fixed point) for a high-pass cutoff at `rate`.
pub fn coeffs(cutoff: u16, rate: u32) -> (i32, i32) {
    let a = std::f64::consts::SQRT_2
        - (2.0 * std::f64::consts::PI * f64::from(cutoff) / f64::from(rate)).cos();
    let b = std::f64::consts::SQRT_2 - 1.0;
    let c = (a - ((a + b) * (a - b)).sqrt()) / b;
    let one = f64::from(1u32 << COEFF_BITS);
    // single-precision rounding as the reference does
    (
        ((c * 2.0 * one) as f32).round_ties_even() as i32,
        ((-(c * c) * one) as f32).round_ties_even() as i32,
    )
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Whether `head` starts as an ADX file: the magic and the copyright string where the header
/// says.
pub fn is_adx(head: &[u8]) -> bool {
    head.starts_with(&[0x80, 0x00])
        && be16(head, 2).is_some_and(|o| {
            let o = usize::from(o);
            o >= 6 && head.get(o - 2..o + 4) == Some(b"(c)CRI")
        })
}

/// The header of the ADX file `b`, checked: encoding 3, 4 bits, not encrypted.
pub fn info(b: &[u8]) -> Result<AdxInfo, AudioError> {
    let short = || AudioError::format(WHAT, "the header ends early");
    if !is_adx(b) {
        return Err(AudioError::format(WHAT, "no ADX header"));
    }
    let data = usize::from(be16(b, 2).ok_or_else(short)?) + 4;
    let (encoding, block, bits, channels) = (b[4], usize::from(b[5]), b[6], usize::from(b[7]));
    if encoding != 3 {
        return Err(AudioError::Unsupported(format!("ADX encoding {encoding}")));
    }
    let version = *b.get(18).ok_or_else(short)?;
    let flags = *b.get(19).ok_or_else(short)?;
    if flags != 0 {
        return Err(AudioError::Unsupported("encrypted ADX".into()));
    }
    if bits != 4 || block < 3 || !(1..=8).contains(&channels) {
        return Err(AudioError::format(
            WHAT,
            "the header's values do not fit together",
        ));
    }
    let rate = be32(b, 8).ok_or_else(short)?;
    let samples = be32(b, 12).ok_or_else(short)?;
    let cutoff = be16(b, 16).ok_or_else(short)?;
    if rate == 0 {
        return Err(AudioError::format(WHAT, "a rate of 0"));
    }
    let at = match version {
        3 => Some(0x18),
        4 => Some(0x24),
        _ => {
            return Err(AudioError::Unsupported(format!(
                "ADX header version {version}"
            )));
        }
    };
    let looping = at.and_then(|at| {
        // only when the header is long enough to hold the loop before the copyright
        if at + 0x14 > data - 6 || be32(b, at)? != 1 {
            return None;
        }
        let (s, e) = (be32(b, at + 4)?, be32(b, at + 12)?);
        // a loop backwards or past the samples is no loop
        (s < e && e <= samples).then_some((s, e))
    });
    Ok(AdxInfo {
        channels,
        rate,
        samples,
        cutoff,
        version,
        block,
        looping,
        data,
    })
}

/// The samples of the ADX file `b`, per channel; a stream that ends early is filled with silence.
pub fn decode(b: &[u8]) -> Result<(AdxInfo, Vec<Vec<i16>>), AudioError> {
    let i = info(b)?;
    let (c0, c1) = i.coeffs();
    let n = i.samples as usize;
    let per = i.per_block();
    // the blocks the file holds, and one more filled with silence at most
    let blocks = b.len().saturating_sub(i.data) / (i.block * i.channels).max(1);
    if n > (blocks + 1) * per {
        return Err(AudioError::format(
            WHAT,
            format!(
                "the header counts {n} samples, the file holds {}",
                blocks * per
            ),
        ));
    }
    let mut out = vec![vec![0i16; n]; i.channels];
    let mut prev = vec![(0i32, 0i32); i.channels];
    let mut at = i.data;
    let mut done = 0;
    'blocks: while done < n {
        for (ch, o) in out.iter_mut().enumerate() {
            let Some(block) = b.get(at..at + i.block) else {
                break 'blocks;
            };
            at += i.block;
            let scale = u16::from_be_bytes([block[0], block[1]]);
            if scale & 0x8000 != 0 {
                break 'blocks;
            }
            let scale = i32::from(scale);
            let (mut s1, mut s2) = prev[ch];
            for k in 0..per {
                let byte = block[2 + k / 2];
                let nib = if k % 2 == 0 { byte >> 4 } else { byte & 15 };
                let d = i32::from((nib << 4) as i8 >> 4);
                let s0 = d * scale + ((c0 * s1 + c1 * s2) >> COEFF_BITS);
                s2 = s1;
                s1 = s0.clamp(-32768, 32767);
                if let Some(x) = o.get_mut(done + k) {
                    *x = s1 as i16;
                }
            }
            prev[ch] = (s1, s2);
        }
        done += per;
    }
    Ok((i, out))
}

/// Why an ADX wave with the short header takes no loop.
const NO_LOOP: &str = "this ADX wave has no room for a loop: give the new one none";

/// Where the loop lies in the header, if it is long enough to hold one.
fn loop_field(i: &AdxInfo) -> usize {
    match i.version {
        3 => 0x18,
        _ => 0x24,
    }
}

/// Refuses a loop that no wave like the ADX file `like` can hold.
pub fn takes_loop(like: &[u8]) -> Result<(), AudioError> {
    let i = info(like)?;
    match loop_field(&i) + 0x14 <= i.data - 6 {
        true => Ok(()),
        false => Err(AudioError::Audio(NO_LOOP.into())),
    }
}

/// Encodes `pcm` (one vector per channel, all as long) as ADX with the header of the ADX file
/// `like`: its rate, cutoff, block size and header length; the sample count and the loop are
/// set anew. A loop needs the long header form.
pub fn encode(
    like: &[u8],
    pcm: &[Vec<i16>],
    looping: Option<(u32, u32)>,
) -> Result<Vec<u8>, AudioError> {
    let i = info(like)?;
    if pcm.len() != i.channels {
        return Err(AudioError::Audio(format!(
            "this wave has {} channels, not {}",
            i.channels,
            pcm.len()
        )));
    }
    let n = pcm.first().map_or(0, Vec::len);
    if pcm.iter().any(|c| c.len() != n) {
        return Err(AudioError::Audio("the channels differ in length".into()));
    }
    let loop_at = loop_field(&i);
    let has_loop_field = loop_at + 0x14 <= i.data - 6;
    if looping.is_some() && !has_loop_field {
        return Err(AudioError::Audio(NO_LOOP.into()));
    }
    if let Some((s, e)) = looping
        && (s >= e || e as usize > n)
    {
        return Err(AudioError::Audio(format!(
            "the loop {s}..{e} does not fit {n} samples"
        )));
    }
    if u32::try_from(n).is_err() {
        return Err(AudioError::Audio("the wave is too long".into()));
    }
    let per = i.per_block();
    let blocks = n.div_ceil(per);
    let frame = i.block * i.channels;
    let mut out = like[..i.data].to_vec();
    out[12..16].copy_from_slice(&(n as u32).to_be_bytes());
    if has_loop_field {
        let words = match looping {
            Some((s, e)) => {
                let (s, e) = (s.min(n as u32), e.min(n as u32));
                let at = |x: u32| (i.data + x as usize / per * frame) as u32;
                let end = (i.data + (e as usize).div_ceil(per) * frame) as u32;
                [1, s, at(s), e, end]
            }
            None => [0; 5],
        };
        for (k, w) in words.iter().enumerate() {
            out[loop_at + 4 * k..loop_at + 4 * k + 4].copy_from_slice(&w.to_be_bytes());
        }
    }
    let (c0, c1) = i.coeffs();
    let mut hist = vec![(0i32, 0i32); i.channels];
    for b in 0..blocks {
        for (ch, h) in hist.iter_mut().enumerate() {
            let x: Vec<i32> = (0..per)
                .map(|k| pcm[ch].get(b * per + k).map_or(0, |&v| i32::from(v)))
                .collect();
            let (block, next) = encode_block(&x, *h, c0, c1);
            *h = next;
            out.extend(block);
            out.resize(out.len() + i.block - 2 - per / 2, 0);
        }
    }
    // the end block: a scale with its top bit set, the bytes that follow, then nothing
    out.extend([0x80, 0x01, 0x00, 0x0E]);
    out.extend([0u8; 14]);
    Ok(out)
}

/// One block for samples `x` after history `h`: the scale with the least squared error among a
/// few around the residual's peak, and the history after it.
fn encode_block(x: &[i32], h: (i32, i32), c0: i32, c1: i32) -> (Vec<u8>, (i32, i32)) {
    let run = |scale: i32, write: bool| -> (i64, (i32, i32), Vec<u8>) {
        let (mut s1, mut s2) = h;
        let mut err = 0i64;
        let mut nib = Vec::with_capacity(x.len());
        for &v in x {
            let pred = (c0 * s1 + c1 * s2) >> COEFF_BITS;
            let d = ((f64::from(v - pred) / f64::from(scale)).round() as i32).clamp(-8, 7);
            let s0 = (d * scale + pred).clamp(-32768, 32767);
            err += i64::from(v - s0).pow(2);
            s2 = s1;
            s1 = s0;
            if write {
                nib.push((d & 15) as u8);
            }
        }
        let mut b = (scale as u16).to_be_bytes().to_vec();
        b.extend(
            nib.chunks(2)
                .map(|p| p[0] << 4 | p.get(1).copied().unwrap_or(0)),
        );
        (err, (s1, s2), b)
    };
    // the residual against the input itself, as a first guess
    let mut peak = 0i32;
    let (mut p1, mut p2) = h;
    for &v in x {
        let pred = (c0 * p1 + c1 * p2) >> COEFF_BITS;
        peak = peak.max((v - pred).abs());
        p2 = p1;
        p1 = v;
    }
    let guess = (peak + 6) / 7;
    let mut best = (i64::MAX, 1i32);
    for m in 8..=24 {
        let scale = (guess * m / 16).clamp(1, 0x7FFF);
        let (e, _, _) = run(scale, false);
        if e < best.0 {
            best = (e, scale);
        }
    }
    let (_, next, block) = run(best.1, true);
    (block, next)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A version-4 header for mono 32 kHz, `samples` long, data right after it.
    fn header(samples: u32, looping: Option<(u32, u32)>) -> Vec<u8> {
        let mut h = vec![0x80, 0, 0, 0, 3, 18, 4, 1];
        h.extend(32_000u32.to_be_bytes());
        h.extend(samples.to_be_bytes());
        h.extend(500u16.to_be_bytes());
        h.extend([4, 0]);
        h.resize(0x24, 0);
        let (f, s, e) = match looping {
            Some((s, e)) => (1u32, s, e),
            None => (0, 0, 0),
        };
        for v in [f, s, 0, e, 0] {
            h.extend(v.to_be_bytes());
        }
        let copyright = h.len() + 2;
        h.extend([0, 0]);
        h.extend(b"(c)CRI");
        h[2..4].copy_from_slice(&((copyright + 2) as u16).to_be_bytes());
        h
    }

    #[test]
    fn adx_coeffs_match_the_usual_values() {
        // 500 Hz at 44.1 kHz gives the predictor most ADX files use
        assert_eq!(coeffs(500, 44_100), (7334, -3283));
    }

    #[test]
    fn adx_reads_its_header_and_loop() {
        let b = header(64, Some((8, 40)));
        let i = info(&b).unwrap();
        assert_eq!(
            (i.channels, i.rate, i.samples, i.version),
            (1, 32_000, 64, 4)
        );
        assert_eq!(i.looping, Some((8, 40)));
        assert_eq!(i.data, b.len());
        assert_eq!(info(&header(64, None)).unwrap().looping, None);
    }

    #[test]
    fn adx_decodes_nibbles_with_the_predictor() {
        let mut b = header(32, None);
        let mut block = vec![0, 2];
        block.push(0x1F); // +1, -1
        block.extend([0u8; 15]);
        b.extend(block);
        b.extend([0x80, 0, 0, 0]); // end
        let (i, pcm) = decode(&b).unwrap();
        let (c0, c1) = i.coeffs();
        let s0 = 2;
        let s1 = -2 + ((c0 * s0) >> 12);
        let s2 = (c0 * s1 + c1 * s0) >> 12;
        assert_eq!(&pcm[0][..3], &[s0 as i16, s1 as i16, s2 as i16]);
    }

    fn snr(a: &[i16], b: &[i16]) -> f64 {
        let s: f64 = a.iter().map(|&x| f64::from(x).powi(2)).sum();
        let e: f64 = a
            .iter()
            .zip(b)
            .map(|(&x, &y)| (f64::from(x) - f64::from(y)).powi(2))
            .sum();
        if e == 0.0 {
            f64::INFINITY
        } else {
            10.0 * (s / e).log10()
        }
    }

    #[test]
    fn adx_encode_round_trip() {
        let n = 32_000;
        for (name, sig) in crate::testing::signals(n) {
            for channels in [1usize, 2] {
                let pcm: Vec<Vec<i16>> = (0..channels)
                    .map(|c| {
                        if c == 0 {
                            sig.clone()
                        } else {
                            sig.iter().map(|&x| x / 2).collect()
                        }
                    })
                    .collect();
                let mut like = header(0, None);
                like[7] = channels as u8;
                let b = encode(&like, &pcm, Some((1000, 30_000))).unwrap();
                let (i, out) = decode(&b).unwrap();
                assert_eq!(i.looping, Some((1000, 30_000)));
                for c in 0..channels {
                    let s = snr(&pcm[c], &out[c]);
                    // white noise defeats the fixed predictor: 4 bits of an amplified residual
                    let floor = if name == "noise" { 12.0 } else { 25.0 };
                    assert!(
                        name == "silence" || s >= floor,
                        "{name} {channels}: {s:.1} dB"
                    );
                    if name == "silence" {
                        assert!(out[c].iter().all(|&x| x == 0));
                    }
                }
            }
        }
    }

    #[test]
    fn adx_loop_needs_the_long_header() {
        let mut like = vec![0x80, 0, 0, 0, 3, 18, 4, 1];
        like.extend(32_000u32.to_be_bytes());
        like.extend(0u32.to_be_bytes());
        like.extend(500u16.to_be_bytes());
        like.extend([4, 0, 0, 0]);
        like[2..4].copy_from_slice(&(0x1Cu16).to_be_bytes());
        like.resize(0x1A, 0);
        like.extend(b"(c)CRI");
        assert_eq!(info(&like).unwrap().looping, None);
        let pcm = vec![vec![0i16; 100]];
        assert!(encode(&like, &pcm, None).is_ok());
        let e = encode(&like, &pcm, Some((0, 50))).unwrap_err();
        assert_eq!(e.to_string(), NO_LOOP);
        // what an import asks beforehand
        assert_eq!(takes_loop(&like).unwrap_err().to_string(), NO_LOOP);
        assert!(takes_loop(&header(16, Some((0, 16)))).is_ok());
    }

    #[test]
    fn adx_encode_refuses_a_loop_that_does_not_fit() {
        let like = header(16, Some((0, 16)));
        let pcm = vec![vec![0i16; 64]];
        assert!(encode(&like, &pcm, Some((40, 10))).is_err());
        assert!(encode(&like, &pcm, Some((10, 65))).is_err());
        assert!(encode(&like, &pcm, Some((10, 64))).is_ok());
    }

    #[test]
    fn adx_counts_past_the_file_and_bad_loops_are_refused() {
        // a header claiming four billion samples over no blocks allocates nothing
        let b = header(u32::MAX, None);
        assert!(decode(&b).is_err());
        let b = header(64, Some((40, 10)));
        assert_eq!(info(&b).unwrap().looping, None, "start after end");
        let b = header(64, Some((10, 900)));
        assert_eq!(info(&b).unwrap().looping, None, "end past the samples");
    }

    #[test]
    fn adx_refuses_encrypted_and_other_encodings() {
        let mut b = header(32, None);
        b[19] = 8;
        assert!(matches!(info(&b), Err(AudioError::Unsupported(_))));
        let mut b = header(32, None);
        b[4] = 4;
        assert!(matches!(info(&b), Err(AudioError::Unsupported(_))));
    }
}
