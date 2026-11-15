//! A spectrum of decoded audio: an in-place radix-2 FFT and a Hann-windowed spectrogram that a
//! front end computes off its UI thread and can cancel between frames.

use std::f64::consts::PI;

/// The quietest level a spectrogram cell reports, in dB below full scale.
pub const FLOOR_DB: f32 = -120.0;

/// The largest window [`spectrogram`] takes.
pub const MAX_WINDOW: usize = 1 << 20;

/// A spectrogram: `frames` columns of `bins` levels (DC up to half the rate), in dB relative to a
/// full-scale sine, stored frame by frame (`db[frame * bins + bin]`). Frame `f` starts at sample
/// `f * hop`.
#[derive(Debug, Clone, PartialEq)]
pub struct Spectrogram {
    pub bins: usize,
    pub frames: usize,
    pub db: Vec<f32>,
    pub rate: u32,
    pub hop: usize,
}

/// The twiddle factors e^(-2πik/n) for an FFT of length `n`, as (re, im) for k in 0..n/2.
fn twiddles(n: usize) -> Vec<(f32, f32)> {
    (0..n / 2)
        .map(|k| {
            let a = -2.0 * PI * k as f64 / n as f64;
            (a.cos() as f32, a.sin() as f32)
        })
        .collect()
}

/// The FFT of `re` + i·`im` in place, with `tw` from [`twiddles`] for this length.
fn fft_with(re: &mut [f32], im: &mut [f32], tw: &[(f32, f32)]) {
    let n = re.len();
    // bit-reversal permutation
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if j > i {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let half = len / 2;
        let step = n / len;
        for start in (0..n).step_by(len) {
            for k in 0..half {
                let (wr, wi) = tw[k * step];
                let (a, b) = (start + k, start + k + half);
                let (xr, xi) = (re[b] * wr - im[b] * wi, re[b] * wi + im[b] * wr);
                re[b] = re[a] - xr;
                im[b] = im[a] - xi;
                re[a] += xr;
                im[a] += xi;
            }
        }
        len *= 2;
    }
}

/// The discrete Fourier transform of `re` + i·`im`, in place (unscaled, e^-i). The length must be
/// a power of two and both slices equally long; otherwise the input is left as it is.
pub fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    if n != im.len() || n < 2 || !n.is_power_of_two() {
        return;
    }
    fft_with(re, im, &twiddles(n));
}

/// The spectrogram of `channel` at `rate`: Hann windows of `window` samples (rounded up to a power
/// of two, at least 2) every `hop` samples (at least 1); a channel shorter than one window gives
/// one zero-padded frame, an empty one none. `cancel` is asked before every frame; `None` when it
/// said yes, or when `window` is above [`MAX_WINDOW`]. The caller picks `hop`: the result holds
/// frames × bins levels (4 bytes each), so memory grows with the channel's length over `hop`.
pub fn spectrogram(
    channel: &[i16],
    rate: u32,
    window: usize,
    hop: usize,
    cancel: &dyn Fn() -> bool,
) -> Option<Spectrogram> {
    if window > MAX_WINDOW {
        return None;
    }
    let window = window.max(2).next_power_of_two();
    let hop = hop.max(1);
    let bins = window / 2 + 1;
    let frames = match channel.len() {
        0 => 0,
        n if n < window => 1,
        n => (n - window) / hop + 1,
    };
    let hann: Vec<f32> = (0..window)
        .map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / window as f64).cos()) as f32)
        .collect();
    // a full-scale sine of amplitude 1 peaks at sum(hann) / 2 in its bin
    let full = hann.iter().sum::<f32>() / 2.0 * 32768.0;
    let tw = twiddles(window);
    let (mut re, mut im) = (vec![0f32; window], vec![0f32; window]);
    let mut db = Vec::with_capacity(frames.checked_mul(bins)?);
    for f in 0..frames {
        if cancel() {
            return None;
        }
        let start = f * hop;
        for (i, (r, h)) in re.iter_mut().zip(&hann).enumerate() {
            *r = channel.get(start + i).map_or(0.0, |&s| f32::from(s) * h);
        }
        im.fill(0.0);
        fft_with(&mut re, &mut im, &tw);
        db.extend(re[..bins].iter().zip(&im[..bins]).map(|(r, i)| {
            let mag = (r * r + i * i).sqrt() / full;
            if mag > 0.0 {
                (20.0 * mag.log10()).max(FLOOR_DB)
            } else {
                FLOOR_DB
            }
        }));
    }
    Some(Spectrogram {
        bins,
        frames,
        db,
        rate,
        hop,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn fft_of_a_sine_peaks_at_its_bin() {
        let n = 256;
        let mut re: Vec<f32> = (0..n)
            .map(|i| (2.0 * PI * 10.0 * i as f64 / n as f64).sin() as f32)
            .collect();
        let mut im = vec![0f32; n];
        fft(&mut re, &mut im);
        let mag: Vec<f32> = (0..n / 2).map(|k| re[k].hypot(im[k])).collect();
        let peak = (0..n / 2)
            .max_by(|&a, &b| mag[a].total_cmp(&mag[b]))
            .unwrap();
        assert_eq!(peak, 10);
        assert!((mag[10] - n as f32 / 2.0).abs() < 1e-2);
        assert!(mag.iter().enumerate().all(|(k, &m)| k == 10 || m < 1e-2));
    }

    #[test]
    fn fft_matches_a_naive_dft() {
        let n = 64;
        let x: Vec<(f32, f32)> = (0..n)
            .map(|i| (((i * 37) % 17) as f32 - 8.0, ((i * 11) % 7) as f32 - 3.0))
            .collect();
        let (mut re, mut im): (Vec<f32>, Vec<f32>) = x.iter().copied().unzip();
        fft(&mut re, &mut im);
        for k in 0..n {
            let (mut sr, mut si) = (0f64, 0f64);
            for (t, &(xr, xi)) in x.iter().enumerate() {
                let a = -2.0 * PI * (k * t) as f64 / n as f64;
                sr += f64::from(xr) * a.cos() - f64::from(xi) * a.sin();
                si += f64::from(xr) * a.sin() + f64::from(xi) * a.cos();
            }
            assert!((f64::from(re[k]) - sr).abs() < 1e-3, "re[{k}]");
            assert!((f64::from(im[k]) - si).abs() < 1e-3, "im[{k}]");
        }
    }

    #[test]
    fn fft_leaves_bad_lengths_alone() {
        let (mut re, mut im) = (vec![1.0, 2.0, 3.0], vec![0.0; 3]);
        fft(&mut re, &mut im);
        assert_eq!(re, [1.0, 2.0, 3.0]);
        let (mut re, mut im) = (vec![1.0; 4], vec![0.0; 2]);
        fft(&mut re, &mut im);
        assert_eq!(re, [1.0; 4]);
    }

    #[test]
    fn spectrogram_frames_and_bins() {
        let rate = 16_000;
        // 1000 Hz is bin 32 of a 512-sample window at 16 kHz
        let pcm = crate::testing::tone(4096, rate, 1000.0, 32767.0);
        let s = spectrogram(&pcm, rate, 512, 256, &|| false).unwrap();
        assert_eq!((s.bins, s.frames, s.rate, s.hop), (257, 15, rate, 256));
        assert_eq!(s.db.len(), 257 * 15);
        for f in 0..s.frames {
            let col = &s.db[f * s.bins..(f + 1) * s.bins];
            let peak = (0..s.bins)
                .max_by(|&a, &b| col[a].total_cmp(&col[b]))
                .unwrap();
            assert_eq!(peak, 32, "frame {f}");
            assert!(
                col[32].abs() < 0.5,
                "a full-scale sine is about 0 dB: {}",
                col[32]
            );
            assert!(col.iter().all(|&d| (FLOOR_DB..=0.5).contains(&d)));
        }
        // short, empty, odd sizes
        let short = spectrogram(&pcm[..100], rate, 500, 0, &|| false).unwrap();
        assert_eq!((short.bins, short.frames, short.hop), (257, 1, 1));
        let empty = spectrogram(&[], rate, 512, 256, &|| false).unwrap();
        assert_eq!((empty.frames, empty.db.len()), (0, 0));
        let silent = spectrogram(&[0; 1024], rate, 256, 256, &|| false).unwrap();
        assert!(silent.db.iter().all(|&d| d == FLOOR_DB));
    }

    #[test]
    fn spectrogram_cancels() {
        let pcm = crate::testing::tone(8192, 16_000, 440.0, 8000.0);
        let asked = Cell::new(0);
        let cancel = || {
            asked.set(asked.get() + 1);
            asked.get() > 3
        };
        assert!(spectrogram(&pcm, 16_000, 256, 128, &cancel).is_none());
        assert_eq!(
            asked.get(),
            4,
            "asked once per frame, stopping at the first yes"
        );
        assert!(spectrogram(&pcm, 16_000, 256, 128, &|| true).is_none());
        assert!(spectrogram(&pcm, 16_000, MAX_WINDOW + 1, 128, &|| false).is_none());
    }
}
