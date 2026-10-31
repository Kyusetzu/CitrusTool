//! Getting imported audio into an item's shape, and the edits on top: the original's rate and
//! channel layout, then trim, gain and loop, then 16-bit samples for the encoder.

use crate::AudioError;
use crate::dsp::FRAME_SAMPLES;
use crate::resample::resample;
use crate::wav::Audio;

/// The channels an item has, and which play together as tracks (pairs are stereo).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub channels: usize,
    pub tracks: Vec<Vec<u8>>,
}

/// What the loop becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoopChoice {
    /// The audio's own loop.
    #[default]
    Keep,
    Off,
    /// From the first sample to the one before the second.
    At(usize, usize),
}

/// The edits: trim (start, end), gain in dB, normalise to a peak (0–1), the loop.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Edit {
    pub trim: Option<(usize, usize)>,
    pub gain_db: f32,
    pub normalise: Option<f32>,
    pub looping: LoopChoice,
}

/// Whether audio of `source` channels can go into an item of `layout` (see [`convert`]).
pub fn fits(source: usize, layout: &Layout) -> Result<(), AudioError> {
    let target = layout.channels;
    if source == 0 || source == target || source <= 2 {
        return Ok(());
    }
    Err(AudioError::Audio(format!(
        "{source} channels cannot go into an item of {target}; use mono, stereo or {target} channels"
    )))
}

/// `audio` at `rate` with `layout`'s channels: mono goes to every channel; stereo goes to each
/// two-channel track as left and right and to each one-channel track (and channel outside a
/// track) as a mono mix; audio with the item's own channel count stays as it is.
pub fn convert(audio: &Audio, rate: u32, layout: &Layout) -> Result<Audio, AudioError> {
    let source = audio.channels.len();
    if source == 0 || audio.is_empty() {
        return Err(AudioError::Audio("the audio is empty".into()));
    }
    let channels: Vec<Vec<f32>> = audio
        .channels
        .iter()
        .map(|c| resample(c, audio.rate, rate))
        .collect();
    let mix = || -> Vec<f32> {
        let n = channels.len() as f32;
        (0..channels[0].len())
            .map(|i| channels.iter().map(|c| c[i]).sum::<f32>() / n)
            .collect()
    };
    let target = layout.channels;
    let mapped = if source == target {
        channels.clone()
    } else if source == 1 {
        vec![channels[0].clone(); target]
    } else if source == 2 {
        let mut out = vec![None; target];
        let tracks: Vec<Vec<u8>> = if layout.tracks.is_empty() {
            (0..target)
                .step_by(2)
                .map(|c| (c..(c + 2).min(target)).map(|c| c as u8).collect())
                .collect()
        } else {
            layout.tracks.clone()
        };
        for t in &tracks {
            match t.as_slice() {
                [l, r] => {
                    out[usize::from(*l)] = Some(channels[0].clone());
                    out[usize::from(*r)] = Some(channels[1].clone());
                }
                [m] => out[usize::from(*m)] = Some(mix()),
                _ => {}
            }
        }
        out.into_iter().map(|c| c.unwrap_or_else(mix)).collect()
    } else {
        fits(source, layout)?;
        unreachable!("fits refuses every other count")
    };
    let scale = f64::from(rate) / f64::from(audio.rate);
    let len = mapped[0].len();
    let looping = audio.looping.map(|(s, e)| {
        let at = |v: usize| ((v as f64 * scale).round() as usize).min(len);
        (at(s), at(e))
    });
    Ok(Audio {
        rate,
        channels: mapped,
        looping: looping.filter(|(s, e)| s < e),
    })
}

/// Audio ready for the encoder: 16-bit samples per channel and the loop (start on a 14-sample
/// frame, end exclusive).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub pcm: Vec<Vec<i16>>,
    pub looping: Option<(usize, usize)>,
}

/// `audio` (already in the item's shape) with `edit` applied.
pub fn apply(audio: &Audio, edit: &Edit) -> Result<Prepared, AudioError> {
    let len = audio.len();
    let (start, end) = edit.trim.unwrap_or((0, len));
    let (start, end) = (start.min(len), end.min(len));
    if start >= end {
        return Err(AudioError::Audio("the trim leaves no audio".into()));
    }
    let mut channels: Vec<Vec<f32>> = audio
        .channels
        .iter()
        .map(|c| c[start..end].to_vec())
        .collect();
    let mut gain = 10f32.powf(edit.gain_db / 20.0);
    if let Some(target) = edit.normalise {
        let peak = channels
            .iter()
            .flatten()
            .fold(0.0f32, |m, v| m.max(v.abs()));
        if peak > 0.0 {
            gain = target.clamp(0.0, 1.0) / peak;
        }
    }
    let new_len = end - start;
    let looping = match edit.looping {
        LoopChoice::Off => None,
        LoopChoice::At(s, e) => Some((s, e)),
        LoopChoice::Keep => audio
            .looping
            .map(|(s, e)| (s.saturating_sub(start), e.saturating_sub(start))),
    };
    let looping = looping
        .map(|(s, e)| {
            let e = e.min(new_len);
            (s / FRAME_SAMPLES * FRAME_SAMPLES, e)
        })
        .filter(|(s, e)| s < e);
    for c in channels.iter_mut() {
        c.iter_mut().for_each(|v| *v *= gain);
    }
    let pcm = channels
        .iter()
        .map(|c| {
            c.iter()
                .map(|&v| (v * 32768.0).round().clamp(-32768.0, 32767.0) as i16)
                .collect()
        })
        .collect();
    Ok(Prepared { pcm, looping })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio(channels: usize, len: usize, rate: u32) -> Audio {
        Audio {
            rate,
            channels: (0..channels)
                .map(|c| {
                    (0..len)
                        .map(|i| ((i + c * 7) % 50) as f32 / 100.0 - 0.25)
                        .collect()
                })
                .collect(),
            looping: None,
        }
    }

    fn layout(channels: usize, tracks: &[&[u8]]) -> Layout {
        Layout {
            channels,
            tracks: tracks.iter().map(|t| t.to_vec()).collect(),
        }
    }

    #[test]
    fn mono_goes_everywhere_and_stereo_into_every_track() {
        let mono = convert(&audio(1, 100, 8000), 8000, &layout(4, &[])).unwrap();
        assert!(mono.channels.iter().all(|c| *c == mono.channels[0]));
        let st = audio(2, 100, 8000);
        let four = convert(&st, 8000, &layout(4, &[&[0, 1], &[2, 3]])).unwrap();
        assert_eq!(four.channels[2], st.channels[0]);
        assert_eq!(four.channels[3], st.channels[1]);
        // a three-channel stream: a stereo track and a mono one
        let three = convert(&st, 8000, &layout(3, &[&[0, 1], &[2]])).unwrap();
        assert_eq!(three.channels[1], st.channels[1]);
        assert!(
            (three.channels[2][5] - (st.channels[0][5] + st.channels[1][5]) / 2.0).abs() < 1e-6
        );
        let mono_item = convert(&st, 8000, &layout(1, &[])).unwrap();
        assert_eq!(mono_item.channels.len(), 1);
    }

    #[test]
    fn other_channel_counts_are_refused_unless_they_match() {
        assert!(convert(&audio(3, 10, 8000), 8000, &layout(2, &[])).is_err());
        assert_eq!(
            convert(&audio(3, 10, 8000), 8000, &layout(3, &[]))
                .unwrap()
                .channels
                .len(),
            3
        );
    }

    #[test]
    fn the_rate_changes_and_the_loop_moves_with_it() {
        let mut a = audio(1, 44_100, 44_100);
        a.looping = Some((22_050, 44_100));
        let c = convert(&a, 32_728, &layout(1, &[])).unwrap();
        assert_eq!(c.len(), 32_728);
        assert_eq!(c.looping, Some((16_364, 32_728)));
    }

    #[test]
    fn trim_gain_normalise_and_loop() {
        let mut a = audio(1, 1000, 8000);
        a.looping = Some((300, 1000));
        let Prepared { pcm, looping: l } = apply(
            &a,
            &Edit {
                trim: Some((100, 900)),
                ..Edit::default()
            },
        )
        .unwrap();
        assert_eq!(pcm[0].len(), 800);
        assert_eq!(l, Some((196, 800)));
        let Prepared { pcm: loud, .. } = apply(
            &a,
            &Edit {
                gain_db: 6.0206,
                ..Edit::default()
            },
        )
        .unwrap();
        let Prepared { pcm: plain, .. } = apply(&a, &Edit::default()).unwrap();
        assert_eq!(loud[0][10], plain[0][10] * 2);
        let Prepared { pcm: norm, .. } = apply(
            &a,
            &Edit {
                normalise: Some(1.0),
                ..Edit::default()
            },
        )
        .unwrap();
        assert!(norm[0].iter().any(|&v| v.unsigned_abs() >= 32_700));
        let Prepared { looping: off, .. } = apply(
            &a,
            &Edit {
                looping: LoopChoice::Off,
                ..Edit::default()
            },
        )
        .unwrap();
        assert_eq!(off, None);
        let Prepared { looping: at, .. } = apply(
            &a,
            &Edit {
                looping: LoopChoice::At(29, 500),
                ..Edit::default()
            },
        )
        .unwrap();
        assert_eq!(at, Some((28, 500)));
        assert!(
            apply(
                &a,
                &Edit {
                    trim: Some((500, 500)),
                    ..Edit::default()
                }
            )
            .is_err()
        );
    }
}
