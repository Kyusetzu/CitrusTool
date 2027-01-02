//! Listening to audio in the app: the samples go to the system's default output (cpal) on its own
//! thread, resampled to the device's rate, looping when the item loops. Tests use a player
//! without a device, which only keeps track of what would play.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

/// What is playing.
#[derive(Default)]
struct Shared {
    /// What the UI asked for ("file" or "file#wave", plus "original" for the unpacked sound).
    key: Option<String>,
    /// Interleaved frames at the device's rate, ready once resampled.
    frames: Vec<f32>,
    channels: usize,
    /// The loop (start, end) in device frames.
    looping: Option<(usize, usize)>,
    position: usize,
    /// Device frames per source sample.
    ratio: f64,
    ready: bool,
    /// Counts plays, so a slow resample of an earlier one never replaces a later one.
    generation: u64,
}

impl Shared {
    /// The position in samples of the source.
    fn at(&self) -> usize {
        (self.position as f64 / self.ratio.max(1e-9)) as usize
    }
}

/// What a stream does on an error: what played is over, and the next sound opens an output anew.
/// ALSA also reports a moment without samples this way, after which it goes on.
fn failed(lost: Arc<AtomicBool>, shared: Arc<Mutex<Shared>>) -> impl FnMut(cpal::StreamError) {
    move |err| {
        eprintln!("audio output: {err}");
        lost.store(true, Ordering::SeqCst);
        let ends = cfg!(windows) || matches!(err, cpal::StreamError::DeviceNotAvailable);
        if ends && let Ok(mut s) = shared.lock() {
            s.key = None;
        }
    }
}

/// Plays one sound at a time.
pub struct Player {
    shared: Arc<Mutex<Shared>>,
    /// The open output; `None` until the first sound, or without a device.
    stream: Option<cpal::Stream>,
    /// (rate, channels) of the device, once opened.
    device: Option<(u32, usize)>,
    /// The name of that device: another default one is opened in its place.
    name: Option<String>,
    /// The output failed (an unplugged headset): nothing comes out of it any more.
    lost: Arc<AtomicBool>,
    /// Whether to use the system's output at all (tests do not).
    system: bool,
    /// As on a computer without an output.
    #[cfg(test)]
    pub(crate) no_output: bool,
    /// Why nothing can be heard.
    pub error: Option<String>,
}

impl Player {
    /// A player for the system's default output.
    pub fn system() -> Player {
        Player {
            system: true,
            ..Player::silent()
        }
    }

    /// A player without a device: it keeps track of what would play.
    pub fn silent() -> Player {
        Player {
            shared: Arc::default(),
            stream: None,
            device: None,
            name: None,
            lost: Arc::default(),
            system: false,
            #[cfg(test)]
            no_output: false,
            error: None,
        }
    }

    /// The open output, if sound still comes out of it where the system plays its sound now
    /// (`name`); else it is closed.
    fn opened(&mut self, name: Option<&str>) -> Option<(u32, usize)> {
        if self.lost.load(Ordering::SeqCst) || self.name.as_deref() != name {
            self.stream = None;
            self.device = None;
        }
        self.device
    }

    fn open(&mut self) -> Result<(u32, usize), String> {
        let host = cpal::default_host();
        let device = host.default_output_device();
        let name = device.as_ref().and_then(|d| d.name().ok());
        if let Some(d) = self.opened(name.as_deref()) {
            return Ok(d);
        }
        let device = device.ok_or("no audio output device found")?;
        let config = device
            .default_output_config()
            .map_err(|e| format!("the audio output cannot be used: {e}"))?;
        let rate = config.sample_rate().0;
        let channels = usize::from(config.channels());
        let shared = self.shared.clone();
        let fill = move |out: &mut [f32]| {
            let Ok(mut s) = shared.lock() else {
                out.fill(0.0);
                return;
            };
            if !s.ready || s.key.is_none() || s.channels == 0 {
                out.fill(0.0);
                return;
            }
            let from = s.channels;
            for frame in out.chunks_mut(channels) {
                if s.position * from >= s.frames.len() {
                    match s.looping {
                        Some((start, _)) => s.position = start,
                        None => {
                            frame.fill(0.0);
                            s.key = None;
                            continue;
                        }
                    }
                }
                let at = s.position * from;
                for (c, v) in frame.iter_mut().enumerate() {
                    *v = s.frames[at + c.min(from - 1)];
                }
                s.position += 1;
                if let Some((start, end)) = s.looping
                    && s.position >= end
                {
                    s.position = start;
                }
            }
        };
        // one flag for each stream: an old one's end says nothing of the next
        self.lost = Arc::default();
        let error = failed(self.lost.clone(), self.shared.clone());
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => device.build_output_stream(
                &config.config(),
                move |out: &mut [f32], _| fill(out),
                error,
                None,
            ),
            cpal::SampleFormat::I16 => {
                let mut buffer = Vec::new();
                device.build_output_stream(
                    &config.config(),
                    move |out: &mut [i16], _| {
                        buffer.resize(out.len(), 0.0);
                        fill(&mut buffer);
                        for (o, v) in out.iter_mut().zip(&buffer) {
                            *o = (v * 32767.0) as i16;
                        }
                    },
                    error,
                    None,
                )
            }
            other => return Err(format!("the audio output wants {other} samples")),
        }
        .map_err(|e| format!("the audio output cannot be opened: {e}"))?;
        stream
            .play()
            .map_err(|e| format!("the audio output does not start: {e}"))?;
        self.stream = Some(stream);
        self.device = Some((rate, channels));
        self.name = name;
        Ok((rate, channels))
    }

    /// Plays `pcm` at `rate` (the first two channels: a multi-track stream's first track),
    /// looping over `looping` (start, end) in samples.
    pub fn play(
        &mut self,
        key: String,
        pcm: Arc<Vec<Vec<i16>>>,
        rate: u32,
        looping: Option<(usize, usize)>,
    ) {
        self.error = None;
        #[cfg(test)]
        if self.no_output {
            self.error = Some("no audio output device found".into());
            return;
        }
        let device_rate = if self.system {
            match self.open() {
                Ok((r, _)) => r,
                Err(e) => {
                    self.error = Some(e);
                    return;
                }
            }
        } else {
            rate
        };
        let ratio = f64::from(device_rate) / f64::from(rate.max(1));
        let mut generation = 0;
        if let Ok(mut s) = self.shared.lock() {
            generation = s.generation + 1;
            *s = Shared {
                key: Some(key.clone()),
                ratio,
                generation,
                ..Shared::default()
            };
        }
        let shared = self.shared.clone();
        // resampling a long stream takes a moment: off the UI thread
        std::thread::spawn(move || {
            let used: Vec<&Vec<i16>> = pcm.iter().take(2).collect();
            let channels: Vec<Vec<f32>> = used
                .iter()
                .map(|c| {
                    let f: Vec<f32> = c.iter().map(|&v| f32::from(v) / 32768.0).collect();
                    citrustool_audio::resample::resample(&f, rate, device_rate)
                })
                .collect();
            let len = channels.first().map_or(0, Vec::len);
            let mut frames = Vec::with_capacity(len * channels.len());
            for i in 0..len {
                for c in &channels {
                    frames.push(c[i]);
                }
            }
            let at = |v: usize| ((v as f64 * ratio).round() as usize).min(len);
            if let Ok(mut s) = shared.lock()
                && s.generation == generation
                && s.key.as_deref() == Some(key.as_str())
            {
                s.channels = channels.len();
                s.frames = frames;
                // a seek before the samples were ready
                s.position = s.position.min(len);
                s.looping = looping.map(|(a, b)| (at(a), at(b))).filter(|(a, b)| a < b);
                s.ready = true;
            }
        });
    }

    /// Goes on playing from sample `at` of the source (within it).
    pub fn seek(&mut self, at: usize) {
        if let Ok(mut s) = self.shared.lock()
            && s.key.is_some()
        {
            s.position = (at as f64 * s.ratio).round() as usize;
            if s.ready {
                let frames = s.frames.len() / s.channels.max(1);
                s.position = s.position.min(frames);
            }
        }
    }

    /// Stops, and lets the samples go: a long sound takes a hundred megabytes.
    pub fn stop(&mut self) {
        if let Ok(mut s) = self.shared.lock() {
            s.key = None;
        }
        self.tidy();
    }

    /// Lets the samples go once nothing plays any more: not on the output's thread, which has to
    /// keep time, nor while that one waits.
    fn tidy(&self) {
        let old = match self.shared.lock() {
            Ok(mut s) if s.key.is_none() => {
                s.ready = false;
                std::mem::take(&mut s.frames)
            }
            _ => return,
        };
        drop(old);
    }

    /// The sound is over, as the output's thread says it.
    #[cfg(test)]
    pub(crate) fn end(&mut self) {
        self.shared.lock().unwrap().key = None;
    }

    /// What plays now, and where (in samples of the source), once it has started.
    pub fn playing(&self) -> Option<(String, Option<usize>)> {
        self.tidy();
        let s = self.shared.lock().ok()?;
        let key = s.key.clone()?;
        Some((key, s.ready.then(|| s.at())))
    }

    /// Where what plays now is or will start, also while its samples are made ready.
    pub fn place(&self) -> Option<usize> {
        let s = self.shared.lock().ok()?;
        s.key.is_some().then(|| s.at())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_player_tracks_what_would_play() {
        let mut p = Player::silent();
        assert!(p.playing().is_none());
        p.play("a".into(), Arc::new(vec![vec![0; 100]]), 8000, None);
        assert_eq!(p.playing().map(|(k, _)| k), Some("a".to_string()));
        p.stop();
        assert!(p.playing().is_none());
    }

    #[test]
    fn an_output_that_is_gone_is_opened_anew() {
        let mut p = Player::silent();
        let open = |p: &mut Player| {
            p.device = Some((48_000, 2));
            p.name = Some("headset".into());
        };
        open(&mut p);
        assert_eq!(p.opened(Some("headset")), Some((48_000, 2)));
        // the system plays elsewhere now
        assert_eq!(p.opened(Some("speakers")), None);
        // unplugged while it plays: that is over, and the output is not used again
        open(&mut p);
        p.play("a".into(), Arc::new(vec![vec![0; 100]]), 8000, None);
        failed(p.lost.clone(), p.shared.clone())(cpal::StreamError::DeviceNotAvailable);
        assert!(p.playing().is_none());
        assert_eq!(p.opened(Some("headset")), None);
    }

    #[test]
    fn a_seek_moves_what_plays() {
        let mut p = Player::silent();
        p.play("a".into(), Arc::new(vec![vec![0; 1000]]), 8000, None);
        p.seek(600);
        for _ in 0..100 {
            if p.playing().is_some_and(|(_, at)| at.is_some()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(p.playing(), Some(("a".to_string(), Some(600))));
        p.seek(5000);
        assert_eq!(p.playing(), Some(("a".to_string(), Some(1000))));
    }

    #[test]
    fn what_stopped_or_ended_takes_no_memory() {
        let mut p = Player::silent();
        let ready = |p: &Player| p.playing().is_some_and(|(_, at)| at.is_some());
        for ends in [false, true] {
            p.play("a".into(), Arc::new(vec![vec![1; 1000]]), 8000, None);
            for _ in 0..500 {
                if ready(&p) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(p.shared.lock().unwrap().frames.len(), 1000);
            if ends {
                // the output's thread only says that it is over
                p.shared.lock().unwrap().key = None;
                assert!(p.playing().is_none());
            } else {
                p.stop();
            }
            let s = p.shared.lock().unwrap();
            assert_eq!((s.frames.capacity(), s.ready), (0, false));
        }
    }

    #[test]
    fn the_place_is_known_before_the_samples_are_ready() {
        let mut p = Player::silent();
        assert_eq!(p.place(), None);
        p.play("a".into(), Arc::new(vec![vec![0; 1000]]), 8000, None);
        p.shared.lock().unwrap().ready = false;
        p.seek(600);
        assert_eq!(p.place(), Some(600));
        p.stop();
        assert_eq!(p.place(), None);
    }

    #[test]
    fn a_late_resample_of_an_earlier_play_does_not_win() {
        let mut p = Player::silent();
        // the first play's samples take far longer to prepare than the second's
        p.play(
            "a".into(),
            Arc::new(vec![vec![1; 30_000_000], vec![1; 30_000_000]]),
            8000,
            None,
        );
        p.play("a".into(), Arc::new(vec![vec![2; 10]]), 8000, None);
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let s = p.shared.lock().unwrap();
        assert_eq!(s.frames.len(), 10);
    }
}
