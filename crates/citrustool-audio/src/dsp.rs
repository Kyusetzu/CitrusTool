//! DSP-ADPCM, the codec of every stream and wave seen: frames of 8 bytes for 14 samples. A
//! frame's first byte holds the coefficient pair (high nibble) and the scale's exponent (low
//! nibble); seven bytes of signed 4-bit residuals follow. Each channel has 8 coefficient pairs
//! (11-bit fixed point) and a decoder history of the last two samples.

/// Samples per frame.
pub const FRAME_SAMPLES: usize = 14;
/// Bytes per frame.
pub const FRAME_BYTES: usize = 8;

/// A channel's 8 coefficient pairs, stored pair by pair: `[c1₀, c2₀, c1₁, c2₁, …]`.
pub type Coefs = [i16; 16];

/// The decoder's state at a sample: the frame header there and the two samples before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Context {
    pub header: u8,
    pub hist1: i16,
    pub hist2: i16,
}

/// Bytes for `samples` samples.
pub fn bytes_for(samples: usize) -> usize {
    samples.div_ceil(FRAME_SAMPLES) * FRAME_BYTES
}

/// The bytes that hold `samples` samples when the last frame is cut after its last sample (as
/// some streams store their last block): its header and the bytes of its nibbles.
pub fn bytes_needed(samples: usize) -> usize {
    let rest = samples % FRAME_SAMPLES;
    samples / FRAME_SAMPLES * FRAME_BYTES + if rest > 0 { 1 + rest.div_ceil(2) } else { 0 }
}

/// The samples `bytes` bytes hold, the last frame cut or not.
pub fn samples_in(bytes: usize) -> usize {
    let rest = bytes % FRAME_BYTES;
    bytes / FRAME_BYTES * FRAME_SAMPLES + rest.saturating_sub(1) * 2
}

/// `samples` samples from `frames`, starting with history `hist1`, `hist2`; missing frames
/// decode as silence.
pub fn decode(frames: &[u8], coefs: &Coefs, samples: usize, hist1: i16, hist2: i16) -> Vec<i16> {
    let mut out = Vec::with_capacity(samples);
    let (mut h1, mut h2) = (i64::from(hist1), i64::from(hist2));
    for chunk in frames.chunks(FRAME_BYTES) {
        if out.len() >= samples {
            break;
        }
        // a last frame cut after its last sample reads as if padded with zeros
        let mut frame = [0u8; FRAME_BYTES];
        frame[..chunk.len()].copy_from_slice(chunk);
        let pair = usize::from(frame[0] >> 4) & 7;
        let scale = 1i64 << (frame[0] & 0xF);
        let (c1, c2) = (i64::from(coefs[pair * 2]), i64::from(coefs[pair * 2 + 1]));
        for k in 0..FRAME_SAMPLES {
            if out.len() >= samples {
                break;
            }
            let byte = frame[1 + k / 2];
            let nibble = if k % 2 == 0 { byte >> 4 } else { byte & 0xF };
            let residual = i64::from(((nibble << 4) as i8) >> 4);
            let v = clamp16((((residual * scale) << 11) + 1024 + c1 * h1 + c2 * h2) >> 11);
            out.push(v as i16);
            (h2, h1) = (h1, v);
        }
    }
    out.resize(samples, 0);
    out
}

fn clamp16(v: i64) -> i64 {
    v.clamp(-32768, 32767)
}

/// One frame's prediction statistics: for a predictor `a = (a1, a2)` the residual energy is
/// `r0 - 2·(a·r) + aᵀ·m·a`.
#[derive(Clone, Copy, Default)]
struct Stats {
    r0: f64,
    r: [f64; 2],
    m: [[f64; 2]; 2],
}

impl Stats {
    fn add(&mut self, o: &Stats) {
        self.r0 += o.r0;
        for i in 0..2 {
            self.r[i] += o.r[i];
            for j in 0..2 {
                self.m[i][j] += o.m[i][j];
            }
        }
    }

    fn error(&self, a: [f64; 2]) -> f64 {
        let ar = a[0] * self.r[0] + a[1] * self.r[1];
        let ama = a[0] * (self.m[0][0] * a[0] + self.m[0][1] * a[1])
            + a[1] * (self.m[1][0] * a[0] + self.m[1][1] * a[1]);
        self.r0 - 2.0 * ar + ama
    }

    /// The predictor with the least residual energy (ridge-regularised against singular frames),
    /// limited to what the 16-bit coefficients hold.
    fn solve(&self) -> [f64; 2] {
        let ridge = 1e-6 * (self.m[0][0] + self.m[1][1]) + 1e-9;
        let (a, b, c, d) = (
            self.m[0][0] + ridge,
            self.m[0][1],
            self.m[1][0],
            self.m[1][1] + ridge,
        );
        let det = a * d - b * c;
        if det.abs() < 1e-12 {
            return [0.0, 0.0];
        }
        let x = (d * self.r[0] - b * self.r[1]) / det;
        let y = (a * self.r[1] - c * self.r[0]) / det;
        [x.clamp(-15.99, 15.99), y.clamp(-15.99, 15.99)]
    }
}

/// Coefficients fitted to `pcm`: each frame's prediction statistics are clustered into 8
/// predictors by Lloyd iterations on the residual energy itself (grown 1 → 2 → 4 → 8 by
/// splitting), so every pair is the least-squares predictor of the frames it serves.
pub fn coefficients(pcm: &[i16]) -> Coefs {
    let x = |i: isize| {
        if i < 0 {
            0.0
        } else {
            f64::from(pcm[i as usize])
        }
    };
    let mut frames = Vec::new();
    for start in (0..pcm.len()).step_by(FRAME_SAMPLES) {
        let mut s = Stats::default();
        for n in start..(start + FRAME_SAMPLES).min(pcm.len()) {
            let n = n as isize;
            let (x0, x1, x2) = (x(n), x(n - 1), x(n - 2));
            s.r0 += x0 * x0;
            s.r[0] += x0 * x1;
            s.r[1] += x0 * x2;
            s.m[0][0] += x1 * x1;
            s.m[0][1] += x1 * x2;
            s.m[1][0] += x1 * x2;
            s.m[1][1] += x2 * x2;
        }
        if s.r0 > 0.0 {
            frames.push(s);
        }
    }
    let mut all = Stats::default();
    frames.iter().for_each(|f| all.add(f));
    let mut centres = vec![all.solve()];
    while centres.len() < 8 {
        centres = centres
            .iter()
            .flat_map(|c| [*c, [c[0] - 0.01, c[1] + 0.01]])
            .collect();
        for _ in 0..12 {
            let mut sums = vec![Stats::default(); centres.len()];
            for f in &frames {
                let best = (0..centres.len())
                    .min_by(|&i, &j| f.error(centres[i]).total_cmp(&f.error(centres[j])))
                    .unwrap_or(0);
                sums[best].add(f);
            }
            for (c, s) in centres.iter_mut().zip(&sums) {
                if s.r0 > 0.0 {
                    *c = s.solve();
                }
            }
        }
    }
    let mut coefs = [0i16; 16];
    for (i, c) in centres.iter().enumerate() {
        coefs[i * 2] = (c[0] * 2048.0).round().clamp(-32768.0, 32767.0) as i16;
        coefs[i * 2 + 1] = (c[1] * 2048.0).round().clamp(-32768.0, 32767.0) as i16;
    }
    coefs
}

/// One frame of `pcm` (up to 14 samples) after history `h1`, `h2`: every pair and scale is tried
/// as the decoder would decode it, and the one with the least squared error is kept. Returns the
/// frame and the new history.
fn encode_frame(pcm: &[i16], coefs: &Coefs, h1: i64, h2: i64) -> ([u8; FRAME_BYTES], i64, i64) {
    let mut best = (f64::MAX, [0u8; FRAME_BYTES], h1, h2);
    for pair in 0..8 {
        let (c1, c2) = (i64::from(coefs[pair * 2]), i64::from(coefs[pair * 2 + 1]));
        for shift in 0..=12u8 {
            let scale = 1i64 << shift;
            let (mut a, mut b) = (h1, h2);
            let mut error = 0.0;
            let mut frame = [0u8; FRAME_BYTES];
            frame[0] = ((pair as u8) << 4) | shift;
            for (k, &sample) in pcm.iter().enumerate() {
                let predicted = c1 * a + c2 * b;
                // the decoder floors (x + 1024) / 2048, so x = sample·2048 lands mid-bin
                let wanted = (i64::from(sample) << 11) - predicted;
                let residual = ((wanted as f64) / ((scale << 11) as f64))
                    .round()
                    .clamp(-8.0, 7.0) as i64;
                let v = clamp16((((residual * scale) << 11) + 1024 + predicted) >> 11);
                error += ((i64::from(sample) - v) as f64).powi(2);
                if error >= best.0 {
                    break;
                }
                let nibble = (residual & 0xF) as u8;
                frame[1 + k / 2] |= if k % 2 == 0 { nibble << 4 } else { nibble };
                (b, a) = (a, v);
            }
            if error < best.0 {
                best = (error, frame, a, b);
            }
        }
    }
    (best.1, best.2, best.3)
}

/// `pcm` encoded with `coefs`, starting from silence.
pub fn encode(pcm: &[i16], coefs: &Coefs) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes_for(pcm.len()));
    let (mut h1, mut h2) = (0, 0);
    for chunk in pcm.chunks(FRAME_SAMPLES) {
        let (frame, a, b) = encode_frame(chunk, coefs, h1, h2);
        out.extend_from_slice(&frame);
        (h1, h2) = (a, b);
    }
    out
}

/// The decoder's state at `sample` (a multiple of 14) of `decoded`, the audio `frames` decode to.
pub fn context_at(frames: &[u8], decoded: &[i16], sample: usize) -> Context {
    let at = |i: usize| sample.checked_sub(i).map_or(0, |n| decoded[n]);
    Context {
        header: frames
            .get(sample / FRAME_SAMPLES * FRAME_BYTES)
            .copied()
            .unwrap_or(0),
        hist1: at(1),
        hist2: at(2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn tone(len: usize, rate: f64, freq: f64, amp: f64) -> Vec<i16> {
        (0..len)
            .map(|i| (amp * (2.0 * std::f64::consts::PI * freq * i as f64 / rate).sin()) as i16)
            .collect()
    }

    fn sweep(len: usize, rate: f64) -> Vec<i16> {
        let mut phase = 0.0f64;
        (0..len)
            .map(|i| {
                let freq = 50.0 + 12_000.0 * i as f64 / len as f64;
                phase += 2.0 * std::f64::consts::PI * freq / rate;
                (12_000.0 * phase.sin()) as i16
            })
            .collect()
    }

    fn snr(original: &[i16], decoded: &[i16]) -> f64 {
        let signal: f64 = original.iter().map(|&s| f64::from(s).powi(2)).sum();
        let noise: f64 = original
            .iter()
            .zip(decoded)
            .map(|(&a, &b)| (f64::from(a) - f64::from(b)).powi(2))
            .sum();
        10.0 * (signal / noise.max(1.0)).log10()
    }

    fn round_trip(pcm: &[i16]) -> Vec<i16> {
        let coefs = coefficients(pcm);
        let bytes = encode(pcm, &coefs);
        assert_eq!(bytes.len(), bytes_for(pcm.len()));
        decode(&bytes, &coefs, pcm.len(), 0, 0)
    }

    #[test]
    fn a_tone_round_trips_cleanly() {
        let pcm = tone(32_728, 32_728.0, 1000.0, 20_000.0);
        let back = round_trip(&pcm);
        assert!(snr(&pcm, &back) >= 60.0, "{}", snr(&pcm, &back));
    }

    #[test]
    fn a_sweep_round_trips_cleanly() {
        let pcm = sweep(65_536, 32_728.0);
        let back = round_trip(&pcm);
        assert!(snr(&pcm, &back) >= 35.0, "{}", snr(&pcm, &back));
    }

    #[test]
    fn silence_stays_silent_and_odd_lengths_work() {
        let pcm = vec![0i16; 1000];
        assert_eq!(round_trip(&pcm), pcm);
        let pcm = tone(29, 32_728.0, 440.0, 8000.0);
        assert_eq!(round_trip(&pcm).len(), 29);
    }

    #[test]
    fn decoding_a_known_frame() {
        // pair 0 = (1.0, 0.0) in 11-bit fixed point, scale 2^1, residuals +1 then -1 …
        let mut coefs = [0i16; 16];
        coefs[0] = 2048;
        let frame = [0x01, 0x1F, 0x1F, 0x1F, 0x1F, 0x1F, 0x1F, 0x1F];
        let out = decode(&frame, &coefs, 14, 0, 0);
        assert_eq!(&out[..4], &[2, 0, 2, 0]);
    }

    #[test]
    fn the_context_matches_decoding_from_there() {
        let pcm = sweep(14 * 300, 32_728.0);
        let coefs = coefficients(&pcm);
        let bytes = encode(&pcm, &coefs);
        let decoded = decode(&bytes, &coefs, pcm.len(), 0, 0);
        let at = 14 * 120;
        let c = context_at(&bytes, &decoded, at);
        assert_eq!(c.header, bytes[120 * FRAME_BYTES]);
        let rest = decode(
            &bytes[120 * FRAME_BYTES..],
            &coefs,
            pcm.len() - at,
            c.hist1,
            c.hist2,
        );
        assert_eq!(rest, decoded[at..]);
    }

    #[test]
    fn a_cut_last_frame_decodes_fully() {
        let pcm = tone(14 * 3 + 5, 32_728.0, 440.0, 9000.0);
        let coefs = coefficients(&pcm);
        let bytes = encode(&pcm, &coefs);
        let full = decode(&bytes, &coefs, pcm.len(), 0, 0);
        let cut = &bytes[..bytes_needed(pcm.len())];
        assert_eq!(cut.len(), 3 * 8 + 1 + 3);
        assert_eq!(decode(cut, &coefs, pcm.len(), 0, 0), full);
    }
}
