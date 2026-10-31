//! Sample-rate conversion: a windowed-sinc filter (Kaiser window, 32 zero crossings each side),
//! its cutoff just below the lower of the two Nyquist frequencies, read from a finely sampled
//! table.

const ZEROS: usize = 32;
const STEPS: usize = 512;
const BETA: f64 = 8.6;

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-12 * sum {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

/// The kernel from 0 to `ZEROS` zero crossings, `STEPS` points per crossing.
fn table() -> Vec<f32> {
    let norm = bessel_i0(BETA);
    (0..=ZEROS * STEPS + 1)
        .map(|i| {
            let x = i as f64 / STEPS as f64;
            if x >= ZEROS as f64 {
                return 0.0;
            }
            let sinc = if i == 0 {
                1.0
            } else {
                (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
            };
            let w = bessel_i0(BETA * (1.0 - (x / ZEROS as f64).powi(2)).max(0.0).sqrt()) / norm;
            (sinc * w) as f32
        })
        .collect()
}

/// `input` at `from` Hz converted to `to` Hz.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let kernel = table();
    let ratio = f64::from(to) / f64::from(from);
    let cutoff = ratio.min(1.0) * 0.97;
    let reach = ZEROS as f64 / cutoff;
    let len = ((input.len() as f64) * ratio).round().max(1.0) as usize;
    let at = |x: f64| {
        let pos = x.abs() * cutoff * STEPS as f64;
        let i = pos as usize;
        if i + 1 >= kernel.len() {
            return 0.0;
        }
        let f = (pos - i as f64) as f32;
        kernel[i] * (1.0 - f) + kernel[i + 1] * f
    };
    (0..len)
        .map(|n| {
            let t = n as f64 / ratio;
            let first = (t - reach).ceil().max(0.0) as usize;
            let last = ((t + reach).floor() as usize).min(input.len() - 1);
            let (mut sum, mut weight) = (0.0f32, 0.0f32);
            for (k, &x) in input.iter().enumerate().take(last + 1).skip(first) {
                let w = at(t - k as f64);
                sum += x * w;
                weight += w;
            }
            if weight.abs() > 1e-6 {
                sum / weight
            } else {
                0.0
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(len: usize, rate: u32, freq: f64) -> Vec<f32> {
        (0..len)
            .map(|i| {
                (0.5 * (2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(rate)).sin())
                    as f32
            })
            .collect()
    }

    /// The level of `freq` in `x` (a single-bin DFT), as an amplitude.
    fn level(x: &[f32], rate: u32, freq: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &v) in x.iter().enumerate() {
            let a = 2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(rate);
            re += f64::from(v) * a.cos();
            im += f64::from(v) * a.sin();
        }
        2.0 * (re * re + im * im).sqrt() / x.len() as f64
    }

    #[test]
    fn a_tone_keeps_its_pitch_and_level() {
        let x = sine(44_100, 44_100, 1000.0);
        let y = resample(&x, 44_100, 32_728);
        assert_eq!(y.len(), 32_728);
        let middle = &y[2000..30_000];
        assert!((level(middle, 32_728, 1000.0) - 0.5).abs() < 0.01);
        assert!(level(middle, 32_728, 1100.0) < 0.01);
    }

    #[test]
    fn tones_above_the_new_nyquist_are_removed() {
        let x = sine(48_000, 48_000, 20_000.0);
        let y = resample(&x, 48_000, 32_000);
        let peak = y[1000..31_000].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak < 0.01, "{peak}");
    }

    #[test]
    fn the_same_rate_is_a_copy() {
        let x = sine(100, 8000, 440.0);
        assert_eq!(resample(&x, 8000, 8000), x);
    }
}
