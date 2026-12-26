//! Plays a sequence: what its tracks did ([`crate::midi::run`]) with the instruments of its
//! banks, worked out the way the console's sound engine does, one frame of 160 samples at a time.
//! How the console's signal processor reads between samples is not known, so that is close, not
//! exact; the shape of the second filter is a fit to what it does, within about 1 decibel (more
//! below 100 Hz); and the reverb a game adds is not there.

use std::f64::consts::PI;
use std::sync::Arc;

use crate::AudioError;
use crate::bank::Region;
use crate::midi::{self, Played, Run, What};
use crate::sf2::{attack, fall_per_ms, sustain};

/// The rate the console mixes at.
pub const RATE: u32 = 32_728;
/// The samples of a frame, and how long one takes, in milliseconds.
const FRAME: usize = 160;
const FRAME_MS: f64 = 160_000.0 / 32_728.498;
/// What envelopes, modulation and sweeps count a frame as, in milliseconds.
const STEP_MS: i32 = 5;
const TRACKS: usize = 16;
/// The voices of the console; a stereo wave takes two.
const VOICES: usize = 24;
/// Silence, in decibels.
const SILENCE: f64 = -90.4;
/// As far as a note that is held can fall, near enough.
const FADED: f64 = -72.0;
/// The most frames played (15 minutes), and the most after a song's end for what still sounds.
const MAX_FRAMES: usize = midi::MOST as usize * RATE as usize / FRAME;
const MAX_TAIL: usize = 10 * RATE as usize / FRAME;
/// How long a song that is cut fades out, in samples.
const FADE: usize = RATE as usize / 2;
/// Over how many samples the end of a round goes over into its start.
const SEAM: usize = 512;
/// Up to which value of its samples nobody hears a song: that of a note whose level has fallen as
/// far as one that is held can.
const FAINT: u16 = 8;
/// Samples before and after a wave that reading between samples needs.
const BEFORE: usize = 1;
const AFTER: usize = 2;

/// A wave as voices read it.
#[derive(Debug, Clone, PartialEq)]
pub struct Pcm {
    rate: u32,
    /// Each with [`BEFORE`] and [`AFTER`] samples more.
    channels: Vec<Vec<f32>>,
    len: usize,
    /// The loop's first sample; it ends with the wave.
    looping: Option<usize>,
}

impl Pcm {
    /// One or two channels; of more, the first two.
    pub fn new(rate: u32, channels: &[Vec<i16>], looping: Option<usize>) -> Pcm {
        let len = channels.iter().take(2).map(Vec::len).min().unwrap_or(0);
        let looping = looping.filter(|&l| l < len);
        let padded = |c: &Vec<i16>| {
            let mut out = vec![0.0; BEFORE];
            out.extend(c[..len].iter().map(|&v| f32::from(v)));
            for n in 0..AFTER {
                out.push(looping.map_or(0.0, |l| f32::from(c[l + n % (len - l)])));
            }
            out
        };
        Pcm {
            rate,
            channels: channels.iter().take(2).map(padded).collect(),
            len,
            looping,
        }
    }
}

/// What a note plays with.
#[derive(Debug, Clone, PartialEq)]
pub struct Tone {
    pub region: Region,
    pub wave: Arc<Pcm>,
}

/// Why a note stays silent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lacks {
    /// The banks have no instrument for it.
    Instrument,
    /// They have one, but its wave is not to be had, for this reason.
    Wave(String),
}

/// What a sequence is played with.
pub struct Setup<'a> {
    pub tone: &'a mut dyn FnMut(Played) -> Result<Tone, Lacks>,
    /// The sound's own volume, of 127.
    pub volume: u8,
    /// How much its notes count for when voices run short, and whether (not 0) they still do
    /// once let go.
    pub priority: [u8; 2],
    /// How a stereo wave takes its place (0: each side moves, 1: balance) and how loud the
    /// middle is, as the sound's entry in its archive gives them.
    pub pan: [u8; 2],
    /// Asked now and then: whether to give up.
    pub stop: &'a dyn Fn() -> bool,
}

/// A song as samples.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    /// Left and right, at [`RATE`].
    pub channels: Vec<Vec<i16>>,
    /// The samples it goes round between: its second round, which has what the first left behind.
    pub looped: Option<(usize, usize)>,
    pub notes: Vec<String>,
    /// It is over sooner than its commands are: nothing is heard any more of what is held.
    pub faded: bool,
}

/// A value that can move over time, in ticks.
#[derive(Debug, Clone, Copy)]
struct Dial {
    from: i32,
    to: i32,
    done: i32,
    over: i32,
}

impl Dial {
    fn at(v: i32) -> Dial {
        Dial {
            from: v,
            to: v,
            done: 0,
            over: 0,
        }
    }

    fn now(self) -> i32 {
        if self.done >= self.over {
            return self.to;
        }
        let way = i64::from(self.to) - i64::from(self.from);
        self.from + (way * i64::from(self.done) / i64::from(self.over)) as i32
    }

    fn turn(&mut self, to: i32, over: i32) {
        *self = Dial {
            from: self.now(),
            to,
            done: 0,
            over,
        };
    }

    fn tick(&mut self) {
        if self.done < self.over {
            self.done += 1;
        }
    }
}

/// What a track gives all its voices, frame by frame.
#[derive(Debug, Clone, Copy)]
struct Held {
    gain: f64,
    /// In semitones.
    bend: f64,
    pan: f64,
    low_pass: i32,
    filter: (i32, i32),
    /// Of the modulation: depth times range, speed in Hz, delay in ms, kind, curve, first phase.
    deep: f64,
    speed: f64,
    delay: i32,
    kind: i32,
    curve: i32,
    phase: f64,
}

struct Track {
    slot: u8,
    program: u32,
    volume: Dial,
    expression: Dial,
    pan: Dial,
    bend: Dial,
    bend_range: i32,
    initial_pan: i32,
    low_pass: i32,
    filter: (i32, i32),
    main_send: i32,
    velocity_range: i32,
    priority: i32,
    depth: i32,
    range: i32,
    speed: i32,
    delay: i32,
    kind: i32,
    curve: i32,
    phase: i32,
    /// Attack, decay, sustain, hold, release where the sequence sets them.
    envelope: [Option<u8>; 5],
    sweep: i32,
    /// Whether notes slide, from which key, and how long.
    slide: bool,
    slide_key: i32,
    slide_time: i32,
    damper: bool,
    tie: bool,
    mono: bool,
    mute: i32,
}

impl Track {
    fn new() -> Track {
        Track {
            slot: 0,
            program: 0,
            volume: Dial::at(127),
            expression: Dial::at(127),
            pan: Dial::at(64),
            bend: Dial::at(0),
            bend_range: 2,
            initial_pan: 64,
            low_pass: 64,
            filter: (0, 0),
            main_send: 127,
            velocity_range: 127,
            priority: 64,
            depth: 0,
            range: 1,
            speed: 16,
            delay: 0,
            kind: 0,
            curve: 0,
            phase: 0,
            envelope: [None; 5],
            sweep: 0,
            slide: false,
            slide_key: 60,
            slide_time: 0,
            damper: false,
            tie: false,
            mono: false,
            mute: 0,
        }
    }

    fn held(&self, master: i32) -> Held {
        let part = |v: i32| f64::from(v.clamp(0, 127)) / 127.0;
        let loud = part(self.volume.now()) * part(self.expression.now()) * part(master);
        let bend = f64::from(self.bend.now().clamp(-128, 127)) / 128.0;
        Held {
            gain: loud * loud * part(self.main_send),
            bend: bend * f64::from(self.bend_range.clamp(0, 255)),
            pan: (f64::from(self.pan.now() - 64) / 63.0).clamp(-1.0, 1.0),
            low_pass: self.low_pass,
            filter: self.filter,
            deep: f64::from(self.depth.clamp(0, 255)) / 128.0 * f64::from(self.range.clamp(0, 255)),
            speed: f64::from(self.speed.clamp(0, 255)) * 100.0 / 256.0,
            delay: self.delay.clamp(0, 32_767) * STEP_MS,
            kind: self.kind,
            curve: self.curve,
            phase: part(self.phase),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Attack,
    Hold,
    Decay,
    Sustain,
    Release,
}

#[derive(Debug, Clone, Copy)]
struct Envelope {
    stage: Stage,
    /// In decibels.
    level: f64,
    /// How long it still holds, in milliseconds: from the end of the attack on.
    rest: i32,
    /// What the level becomes of itself in each millisecond of the attack.
    attack: f64,
    hold: i32,
    /// Decibels per millisecond.
    decay: f64,
    sustain: f64,
    release: f64,
}

impl Envelope {
    fn new() -> Envelope {
        Envelope {
            stage: Stage::Attack,
            level: SILENCE,
            rest: 0,
            attack: 0.0,
            hold: 0,
            decay: 0.0,
            sustain: 0.0,
            release: 0.0,
        }
    }

    /// One that starts, with the rates of `region`.
    fn of(region: &Region) -> Envelope {
        let mut new = Envelope::new();
        let own = region.envelope.unwrap_or([127, 127, 127, 0, 127]);
        new.set(&own.map(|v| Some(v.min(127))));
        new
    }

    /// Takes the rates that are given and leaves the others as they are.
    fn set(&mut self, [a, d, s, h, r]: &[Option<u8>; 5]) {
        if let Some(a) = a {
            // full is counted from this close on
            let ms = attack(*a) * 1000.0;
            self.attack = if ms > 0.0 {
                ((-FULL / -SILENCE).ln() / ms).exp()
            } else {
                0.0
            };
        }
        if let Some(h) = h {
            self.hold = (i32::from(*h) + 1).pow(2) / 4;
        }
        if let Some(d) = d {
            self.decay = fall_per_ms(*d);
        }
        if let Some(s) = s {
            self.sustain = -f64::from(sustain(*s)) / 10.0;
        }
        if let Some(r) = r {
            self.release = fall_per_ms(*r);
        }
    }

    fn step(&mut self) {
        let mut left = STEP_MS;
        while left > 0 {
            match self.stage {
                Stage::Attack => {
                    self.level *= self.attack;
                    left -= 1;
                    if self.level > FULL {
                        self.level = 0.0;
                        self.rest = self.hold;
                        self.stage = Stage::Hold;
                        return;
                    }
                }
                Stage::Hold => {
                    if self.rest > left {
                        self.rest -= left;
                        return;
                    }
                    left -= self.rest;
                    self.stage = Stage::Decay;
                }
                Stage::Decay => {
                    self.level -= self.decay * f64::from(left);
                    if self.level <= self.sustain {
                        self.level = self.sustain;
                        self.stage = Stage::Sustain;
                    }
                    return;
                }
                Stage::Sustain => return,
                Stage::Release => {
                    self.level -= self.release * f64::from(left);
                    return;
                }
            }
        }
    }
}

/// How near to full an attack ends, in decibels.
const FULL: f64 = -0.003_125;

/// The gain of a level in decibels, in steps of a tenth.
fn gain_of(db: f64) -> f64 {
    if db <= SILENCE {
        return 0.0;
    }
    10f64.powf((db.min(6.0) * 10.0).trunc() / 200.0)
}

/// Modulation of a voice.
#[derive(Debug, Clone, Copy, Default)]
struct Wobble {
    waited: i32,
    phase: Option<f64>,
    /// What the random curve holds.
    random: Option<f64>,
}

impl Wobble {
    fn value(&self, h: &Held) -> f64 {
        // a longer delay set meanwhile has to pass first
        let on = h.deep != 0.0 && self.waited >= h.delay;
        let Some(p) = self.phase.filter(|_| on) else {
            return 0.0;
        };
        h.deep
            * match h.curve {
                1 if p < 0.25 => 4.0 * p,
                1 if p < 0.75 => 2.0 - 4.0 * p,
                1 => 4.0 * p - 4.0,
                2 => p,
                3 => f64::from(p >= 0.5),
                4 => self.random.unwrap_or(1.0),
                _ => (2.0 * PI * p).sin(),
            }
    }

    fn step(&mut self, h: &Held, seed: &mut u32) {
        let wait = (h.delay - self.waited).clamp(0, STEP_MS);
        self.waited += wait;
        if self.waited < h.delay {
            return;
        }
        let ms = f64::from(STEP_MS - wait);
        let phase = self.phase.unwrap_or(h.phase) + h.speed * ms / 1000.0;
        if phase >= 1.0 {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            self.random = Some(f64::from(*seed >> 16) / 65_536.0);
        }
        self.phase = Some(phase.fract());
    }
}

/// A glide to a note's key.
#[derive(Debug, Clone, Copy, Default)]
struct Sweep {
    semitones: f64,
    at: i32,
    /// In ms where it runs by itself, else in ticks.
    len: i32,
    ticks: bool,
}

impl Sweep {
    fn now(&self) -> f64 {
        if self.at >= self.len {
            return 0.0;
        }
        self.semitones * f64::from(self.len - self.at) / f64::from(self.len)
    }
}

/// Both filters of one channel.
#[derive(Debug, Clone, Copy, Default)]
struct Filter {
    low: f32,
    x: [f32; 2],
    y: [f32; 2],
}

/// b0, b1, b2, a1, a2, the last two to be added.
type Shape = [f32; 5];

/// What a low-pass at `v` keeps of itself, or nothing where it is open.
fn low_pass(v: i32) -> Option<f32> {
    let x = f64::from(v) / 64.0;
    if x >= 0.9 {
        return None;
    }
    // a third of an octave a step, from 80 Hz on
    let step = ((x - 0.135_614) * 29.999_99).max(0.0).trunc();
    let hz = 80.0 * (step / 3.0).exp2();
    let c = 2.0 - (2.0 * PI * hz / 32_000.0).cos();
    Some((c - (c * c - 1.0).sqrt()) as f32)
}

/// The second filter: `kind` low-pass, high-pass or one of three band-passes, narrower the
/// higher `v`. Where they cut off was measured at a few places from one end of `v` to the other;
/// between those it goes on evenly, in octaves.
fn shape((kind, v): (i32, i32)) -> Option<Shape> {
    let v = f64::from(v.clamp(0, 127)) / 127.0;
    if v == 0.0 {
        return None;
    }
    let along = |v: f64, hz: &[f64]| {
        let at = v * (hz.len() - 1) as f64;
        let n = (at as usize).min(hz.len() - 2);
        hz[n] * (hz[n + 1] / hz[n]).powf(at - n as f64)
    };
    // the sine and cosine of the middle, and how wide it is
    let pass = |hz: &[f64]| {
        let (sin, cos) = (2.0 * PI * along(v, hz) / f64::from(RATE)).sin_cos();
        (cos, sin / (2.0 * STEEP))
    };
    let band = |low: &[f64], high: &[f64]| {
        let edge = |hz: &[f64]| (PI * along(v * (2.0 - v), hz) / f64::from(RATE)).tan();
        let (low, high) = (edge(low), edge(high));
        let middle = low * high;
        (
            (1.0 - middle) / (1.0 + middle),
            (high - low) / (1.0 + middle),
        )
    };
    let (cos, alpha) = match kind {
        1 => pass(&[16_106.0, 5740.0, 1779.0, 536.0, 159.0]),
        2 => pass(&[107.0, 301.0, 852.0, 2427.0, 7299.0]),
        3 => band(
            &[11.5, 17.8, 27.9, 44.6, 74.0, 139.0, 356.0],
            &[12_754.0, 10_373.0, 7829.0, 5430.0, 3433.0, 1878.0, 738.0],
        ),
        4 => band(
            &[5.6, 11.1, 21.7, 43.4, 89.9, 210.0, 723.0],
            &[12_758.0, 10_974.0, 9054.0, 7079.0, 5131.0, 3202.0, 1332.0],
        ),
        5 => band(
            &[11.4, 22.3, 43.6, 86.7, 179.0, 419.0, 1443.0],
            &[
                16_253.0, 14_548.0, 12_877.0, 11_011.0, 8799.0, 6026.0, 2658.0,
            ],
        ),
        _ => return None,
    };
    let b = match kind {
        1 => [(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0].map(|b| b * PEAK),
        2 => [(1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0].map(|b| b * PEAK),
        _ => [alpha, 0.0, -alpha],
    };
    let a0 = 1.0 + alpha;
    Some([b[0], b[1], b[2], 2.0 * cos, alpha - 1.0].map(|v| (v / a0) as f32))
}

/// How steep the low-pass and the high-pass are, and what brings their highest point to 1.
const STEEP: f64 = 0.864;
const PEAK: f64 = 0.944;

/// How loud a side is at `x` (-1 to 1, away from the side), after the curve `curve`.
fn side(curve: u8, x: f64) -> f64 {
    let law = |i: f64| match curve {
        3..=5 => (i * PI / 2.0).cos(),
        6..=8 => 1.0 - i,
        _ => (1.0 - i).sqrt(),
    };
    let i = (0.5 + (x.clamp(-1.0, 1.0) + 1.0) / 2.0 * 256.0).trunc() / 256.0;
    match curve {
        1 | 4 | 7 => (law(i) / law(0.5)).min(2.0),
        2 | 5 | 8 => (law(i) / law(0.5)).min(1.0),
        _ => law(i),
    }
}

/// For each channel of a wave, how loud it is left and right.
type Sides = [[f64; 2]; 2];

fn sides(pan: [u8; 2], p: f64, stereo: bool) -> Sides {
    let both = |p: f64| [side(pan[1], p), side(pan[1], -p)];
    match (stereo, pan[0]) {
        (false, _) => [both(p), [0.0; 2]],
        (true, 1) => {
            let [l, r] = both(p);
            [[l, 0.0], [0.0, r]]
        }
        (true, _) => [both(p - 1.0), both(p + 1.0)],
    }
}

struct Voice {
    track: usize,
    /// Whether the track still has hold of it.
    kept: bool,
    tone: Tone,
    key: i32,
    /// Of the note, without the region's.
    loud: f64,
    /// Ticks to come; below 0 without end.
    length: i32,
    /// How much it counts for, and its turn among those that count the same: the first goes.
    priority: i32,
    turn: u64,
    envelope: Envelope,
    wobble: Wobble,
    sweep: Sweep,
    held: Held,
    pan: f64,
    /// In samples of the wave.
    at: f64,
    filters: [Filter; 2],
    /// How loud it was at the end of the frame before.
    before: Option<Sides>,
    /// It gave its place to another: one frame more to fall silent in.
    cut: bool,
}

impl Voice {
    fn is_of(&self, track: usize) -> bool {
        self.track == track && self.kept && !self.cut
    }

    fn takes(&self) -> usize {
        self.tone.wave.channels.len()
    }

    fn releasing(&self) -> bool {
        self.envelope.stage == Stage::Release
    }

    /// Whether nothing the song does ends it any more, once its tracks are through.
    fn stays(&self) -> bool {
        self.kept && !self.releasing() && self.length < 0 && self.tone.wave.looping.is_some()
    }

    /// Whether its level has fallen to nothing: it is only still held.
    fn faded(&self) -> bool {
        !matches!(self.envelope.stage, Stage::Attack) && self.envelope.level <= FADED
    }

    /// Lets go, as fast as `at` says or as its own release does.
    fn let_go(&mut self, at: Option<u8>, rank: &mut Rank) {
        if let Some(v) = at {
            self.envelope.release = fall_per_ms(v);
        }
        if self.releasing() {
            return;
        }
        self.envelope.stage = Stage::Release;
        if !rank.keeps {
            self.priority = 1;
            self.turn = rank.next();
        }
    }

    /// One frame of it onto `out`; false once it has ended.
    fn frame(&mut self, out: &mut [[f32; 2]; FRAME], with: &Setup, seed: &mut u32) -> bool {
        if self.releasing() && self.envelope.level < SILENCE {
            return false;
        }
        let h = self.held;
        let wobble = self.wobble.value(&h);
        let of = |kind: i32| if h.kind == kind { wobble } else { 0.0 };
        let region = &self.tone.region;
        let keys = self.key - i32::from(region.original_key.unwrap_or(60));
        let semitones = f64::from(keys) + h.bend + self.sweep.now() + of(0);
        let p = self.pan + h.pan + of(2);
        // the steps come between where the note lies and how loud it is
        if !self.sweep.ticks {
            self.sweep.at = self.sweep.at.saturating_add(STEP_MS);
        }
        self.wobble.step(&h, seed);
        self.envelope.step();
        let wobble = self.wobble.value(&h);
        let louder = if h.kind == 1 {
            gain_of(6.0 * wobble)
        } else {
            1.0
        };
        let region_volume = f64::from(region.volume.unwrap_or(127)) / 127.0;
        let gain = self.loud
            * region_volume
            * h.gain
            * (f64::from(with.volume) / 127.0)
            * gain_of(self.envelope.level)
            * louder;
        let gain = if self.cut { 0.0 } else { gain };

        let wave = self.tone.wave.clone();
        let to = sides(with.pan, p, wave.channels.len() == 2).map(|s| s.map(|v| v * gain));
        let from = self.before.replace(to).unwrap_or(to);
        let pitch = f64::from(region.pitch.unwrap_or(1.0));
        let step = f64::from(wave.rate) / 32_728.498
            * pitch
            * ((semitones * 256.0).trunc() / 3072.0).exp2();
        if !step.is_finite() || step < 0.0 || wave.len == 0 {
            return false;
        }
        let ends = self.read(&wave, step, out, from, to);
        !ends && !self.cut
    }

    /// Reads the wave on by `step` a sample, its loudness on the way `from` one `to` the other;
    /// whether it came to its end.
    fn read(
        &mut self,
        wave: &Pcm,
        step: f64,
        out: &mut [[f32; 2]; FRAME],
        from: Sides,
        to: Sides,
    ) -> bool {
        let low = low_pass(self.held.low_pass);
        let shape = shape(self.held.filter);
        let len = wave.len as f64;
        let kind = self.tone.region.interpolation;
        for (n, out) in out.iter_mut().enumerate() {
            if self.at >= len {
                let Some(start) = wave.looping else {
                    return true;
                };
                let start = start as f64;
                self.at = start + (self.at - start) % (len - start);
            }
            // so near its end that the sum above rounds up to it
            let i = (self.at as usize).min(wave.len - 1);
            let part = self.at.fract() as f32;
            let way = (n + 1) as f64 / FRAME as f64;
            for (c, samples) in wave.channels.iter().enumerate() {
                // the samples from the one before on
                let s = &samples[i..i + BEFORE + 1 + AFTER];
                let mut v = match kind {
                    2 => s[1],
                    1 => s[1] + (s[2] - s[1]) * part,
                    _ => between(s, part),
                };
                let f = &mut self.filters[c];
                if let Some(p) = low {
                    f.low = (1.0 - p) * v + p * f.low;
                    v = f.low;
                }
                if let Some([b0, b1, b2, a1, a2]) = shape {
                    let y = b0 * v + b1 * f.x[0] + b2 * f.x[1] + a1 * f.y[0] + a2 * f.y[1];
                    f.x = [v, f.x[0]];
                    f.y = [y, f.y[0]];
                    v = y;
                }
                for s in 0..2 {
                    let gain = from[c][s] + (to[c][s] - from[c][s]) * way;
                    out[s] += v * gain as f32;
                }
            }
            self.at += step;
        }
        false
    }
}

/// The value `part` of the way from the second to the third of four samples.
fn between(s: &[f32], part: f32) -> f32 {
    let [a, b, c, d] = [s[0], s[1], s[2], s[3]];
    let one = (c - a) / 2.0;
    let two = a - 2.5 * b + 2.0 * c - d / 2.0;
    let three = (d - a) / 2.0 + 1.5 * (b - c);
    ((three * part + two) * part + one) * part + b
}

/// What the voices of a sound count for.
struct Rank {
    /// Of the sound itself; a track's comes on top.
    own: i32,
    /// Whether they still do once let go.
    keeps: bool,
    turns: u64,
}

impl Rank {
    fn next(&mut self) -> u64 {
        self.turns += 1;
        self.turns
    }
}

struct Synth {
    tracks: Vec<Track>,
    voices: Vec<Voice>,
    rank: Rank,
    /// The whole song's: tempo, ticks per quarter, volume.
    tempo: i32,
    quarter: i32,
    master: Dial,
    seed: u32,
    /// Notes that an instrument plays, those that none does, and those whose wave is not to be
    /// had, with the first reason.
    heard: usize,
    unheard: usize,
    lacking: usize,
    lacks: String,
}

impl Synth {
    /// Lets a track's voices go: they end by themselves from here on, as the track is now.
    fn let_go(&mut self, track: usize) {
        let held = self.tracks[track].held(self.master.now());
        for v in self.voices.iter_mut().filter(|v| v.is_of(track)) {
            v.held = held;
            v.let_go(None, &mut self.rank);
            v.kept = false;
        }
    }

    fn of(&mut self, track: usize) -> impl Iterator<Item = &mut Voice> {
        self.voices.iter_mut().filter(move |v| v.is_of(track))
    }

    /// What passes with a tick before its commands run.
    fn tick(&mut self) {
        for v in &mut self.voices {
            if v.sweep.ticks {
                v.sweep.at = v.sweep.at.saturating_add(1);
            }
            if v.length > 0 {
                v.length -= 1;
            }
            let held = v.kept && self.tracks[v.track].damper;
            if v.length == 0 && !held && !v.tone.region.whole {
                v.let_go(None, &mut self.rank);
            }
        }
        self.master.tick();
        for t in &mut self.tracks {
            for dial in [&mut t.volume, &mut t.expression, &mut t.pan, &mut t.bend] {
                dial.tick();
            }
        }
    }

    fn act(&mut self, track: usize, what: What, with: &mut Setup) {
        match what {
            // one that runs already goes on with all it was set to
            What::Start | What::End => self.let_go(track),
            What::Note {
                key,
                velocity,
                length,
                ..
            } => self.note(track, key.clamp(0, 127), velocity, length, with),
            What::Set { code, value, over } => self.set(track, code, value, over),
        }
    }

    fn set(&mut self, track: usize, code: u16, v: i32, over: i32) {
        let t = &mut self.tracks[track];
        let byte = |v: i32| u8::try_from(v).ok().filter(|v| *v <= 127);
        let v = midi::kept(code, v);
        match code {
            0x81 => {
                if let Ok(program @ 0..=0xFFFF) = u32::try_from(v) {
                    t.program = program;
                }
            }
            0xB6 => t.slot = v as u8,
            0xE1 => self.tempo = v,
            0xB0 => self.quarter = v,
            0xC2 => self.master.turn(v, over),
            0xC1 => t.volume.turn(v, over),
            0xD5 => t.expression.turn(v, over),
            0xC0 => t.pan.turn(v, over),
            0xC4 => t.bend.turn(v, over),
            0xC5 => t.bend_range = v,
            0xDC => t.initial_pan = v,
            0xD8 => t.low_pass = v,
            0xB4 => t.filter.0 = v,
            0xB5 => t.filter.1 = v,
            0xDB => t.main_send = v,
            0xB3 => t.velocity_range = v,
            0xC6 => t.priority = v,
            0xCA => t.depth = v,
            0xCB => t.speed = v,
            0xCC => t.kind = v,
            0xCD => t.range = v,
            0xE0 => t.delay = v,
            0xBD => t.phase = v,
            0xBE => t.curve = v,
            0xD0 => t.envelope[0] = byte(v),
            0xD1 => t.envelope[1] = byte(v),
            0xD2 => t.envelope[2] = byte(v),
            0xB1 => t.envelope[3] = byte(v),
            0xD3 => t.envelope[4] = byte(v),
            0xFB => t.envelope = [None; 5],
            0xE3 => t.sweep = v,
            0xC9 => (t.slide, t.slide_key) = (true, v),
            0xCE => t.slide = v != 0,
            0xCF => t.slide_time = v,
            0xDF => t.damper = v >= 64,
            0xC8 => {
                t.tie = v != 0;
                self.let_go(track);
            }
            0xB2 => {
                t.mono = v != 0;
                if v != 0 {
                    self.let_go(track);
                }
            }
            0xDD => {
                match v {
                    0..=3 => t.mute = v,
                    // it knows no others
                    _ => return,
                }
                match v {
                    2 => self.let_go(track),
                    3 => self.of(track).for_each(|v| v.cut = true),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn note(&mut self, track: usize, key: i32, velocity: u8, length: i32, with: &mut Setup) {
        let master = self.master.now();
        let t = &mut self.tracks[track];
        if t.mute != 0 {
            return;
        }
        let velocity = i32::from(velocity) * t.velocity_range.clamp(0, 127) / 127;
        let loud = (f64::from(velocity) / 127.0).powi(2);
        let mut semitones = f64::from(t.sweep) / 64.0;
        if t.slide {
            semitones += f64::from(t.slide_key - key);
        }
        t.slide_key = key;
        let own = t.slide_time.clamp(0, 255);
        let sweep = Sweep {
            semitones,
            at: 0,
            len: match own {
                0 => length,
                own => ((f64::from(own * own) * semitones.abs()) as i32 >> 5) * STEP_MS,
            },
            ticks: own == 0,
        };
        let (tie, one, envelope) = (t.tie, t.mono, t.envelope);
        let held = t.held(master);
        let played = Played {
            slot: t.slot,
            program: t.program,
            key: key as u8,
            velocity: velocity as u8,
        };
        let priority = self.rank.own + t.priority;
        let pan = f64::from(t.initial_pan - 64) / 63.0;
        if (tie || one)
            && let Some(v) = self.of(track).last()
        {
            if !v.releasing() {
                (v.key, v.loud, v.sweep) = (key, loud, sweep);
                v.envelope.set(&envelope);
                if one && !tie {
                    v.length = if length > 0 { length } else { -1 };
                }
                return;
            }
            v.cut = true;
        }
        let tone = match (with.tone)(played) {
            Ok(tone) => tone,
            Err(Lacks::Instrument) => {
                self.unheard += 1;
                return;
            }
            Err(Lacks::Wave(why)) => {
                if self.lacking == 0 {
                    self.lacks = why;
                }
                self.lacking += 1;
                return;
            }
        };
        self.heard += 1;
        let group = tone.region.group;
        if group != 0 {
            let voices = self.voices.iter_mut().filter(|v| v.is_of(track));
            for v in voices.filter(|v| v.tone.region.group == group) {
                v.let_go(Some(126), &mut self.rank);
            }
        }
        let room = self.room(tone.wave.channels.len(), priority);
        // what gave way before it was ever heard leaves no trace
        self.voices.retain(|v| !v.cut || v.before.is_some());
        if !room {
            return;
        }
        let mut own = Envelope::of(&tone.region);
        own.set(&envelope);
        self.voices.push(Voice {
            track,
            kept: true,
            key,
            loud,
            length: if length > 0 && !tie { length } else { -1 },
            priority,
            turn: self.rank.next(),
            envelope: own,
            wobble: Wobble::default(),
            sweep,
            held,
            pan: f64::from(i32::from(tone.region.pan.unwrap_or(64)) - 64) / 63.0 + pan,
            at: 0.0,
            filters: [Filter::default(); 2],
            before: None,
            cut: false,
            tone,
        });
    }

    /// Makes room for `needs` voices, at the cost of the least important and oldest; false where
    /// all that sound are more important.
    fn room(&mut self, needs: usize, priority: i32) -> bool {
        loop {
            let sounding = self.voices.iter().filter(|v| !v.cut);
            if sounding.map(Voice::takes).sum::<usize>() + needs <= VOICES {
                return true;
            }
            let voices = self.voices.iter_mut().filter(|v| !v.cut);
            match voices.min_by_key(|v| (v.priority, v.turn)) {
                Some(v) if v.priority <= priority => v.cut = true,
                _ => return false,
            }
        }
    }
}

/// Plays what the tracks did.
pub fn play(run: &Run, mut with: Setup) -> Result<Heard, AudioError> {
    let mut s = Synth {
        tracks: (0..TRACKS).map(|_| Track::new()).collect(),
        voices: Vec::new(),
        rank: Rank {
            own: i32::from(with.priority[0]),
            keeps: with.priority[1] != 0,
            turns: 0,
        },
        tempo: 120,
        quarter: 48,
        master: Dial::at(127),
        seed: 0x1234_5678,
        heard: 0,
        unheard: 0,
        lacking: 0,
        lacks: String::new(),
    };
    // the first tick of the song's second round, and the one that ends it
    let round = run.looped.filter(|(from, to)| from < to);
    let last = round.map(|(from, to)| 2 * to - from);
    let mut acts = run.acts.iter().peekable();
    let mut channels = [Vec::new(), Vec::new()];
    let (mut tick, mut fraction) = (0u64, 0f64);
    let (mut second, mut tail, mut cut, mut stands) = (None, 0, false, false);
    let mut stays = false;
    let mut frames = 0;
    'song: loop {
        if frames % 64 == 0 && (with.stop)() {
            return Err(AudioError::Cancelled);
        }
        if frames == MAX_FRAMES {
            cut = true;
            break;
        }
        let mut rest = FRAME_MS;
        let per_ms = |s: &Synth| {
            f64::from(s.tempo.clamp(0, 1023)) * f64::from(s.quarter.clamp(0, 255)) / 60_000.0
        };
        if per_ms(&s) == 0.0 {
            stands = true;
            tail += 1;
            if s.voices.is_empty() || tail > MAX_TAIL {
                cut = !s.voices.is_empty();
                break;
            }
        }
        while per_ms(&s) > 0.0 {
            let next = fraction / per_ms(&s);
            if next >= rest {
                fraction = (next - rest) * per_ms(&s);
                break;
            }
            rest -= next;
            fraction = 1.0;
            if last == Some(tick) {
                break 'song;
            }
            if round.is_some_and(|(_, to)| to == tick) {
                second = Some(frames * FRAME);
            }
            s.tick();
            while let Some(a) = acts.next_if(|a| a.tick <= tick) {
                s.act(usize::from(a.track) % TRACKS, a.what, &mut with);
            }
            tick += 1;
        }
        if round.is_none() && tick > run.end && acts.peek().is_none() {
            if s.voices.is_empty() {
                break;
            }
            tail += 1;
            // one that a track holds for ever has had its time
            stays = s.voices.iter().any(Voice::stays);
            if tail > MAX_TAIL || stays {
                cut = true;
                break;
            }
        }
        // what a track's commands change, the notes that sound change with
        let master = s.master.now();
        let held: Vec<Held> = s.tracks.iter().map(|t| t.held(master)).collect();
        let mut out = [[0f32; 2]; FRAME];
        let Synth { voices, seed, .. } = &mut s;
        voices.retain_mut(|v| {
            if v.kept {
                v.held = held[v.track];
            }
            v.frame(&mut out, &with, seed)
        });
        for v in out {
            for (channel, v) in channels.iter_mut().zip(v) {
                channel.push(v.round().clamp(-32_768.0, 32_767.0) as i16);
            }
        }
        frames += 1;
    }
    if s.heard == 0 && s.lacking > 0 {
        return Err(AudioError::Audio(format!(
            "none of its waves plays ({})",
            s.lacks
        )));
    }
    if s.heard == 0 && s.unheard > 0 {
        return Err(AudioError::Audio(
            "the banks have no instrument for any of its notes".into(),
        ));
    }
    let len = channels[0].len();
    let mut notes = Vec::new();
    if cut {
        for channel in &mut channels {
            let over = len.min(FADE);
            for (n, v) in channel[len - over..].iter_mut().enumerate() {
                *v = (f64::from(*v) * (1.0 - (n + 1) as f64 / over as f64)) as i16;
            }
        }
        if frames == MAX_FRAMES {
            notes.push("it ends after 15 minutes, the song goes on".to_string());
        }
    }
    let looped = second.map(|at| (at, len));
    let mut looped = looped.filter(|(from, to)| from < to && !cut && !stands);
    // what is held and not heard any more is no sound: neither does it go round nor go on
    let loud = |v: &i16| v.unsigned_abs() > FAINT;
    let idle = looped.filter(|&(from, to)| !channels.iter().any(|c| c[from..to].iter().any(loud)));
    // (what is silent from the start only waits for the game to turn it up)
    let last = channels.iter().filter_map(|c| c.iter().rposition(loud));
    let mut held = s.voices.iter().filter(|v| v.stays());
    let gone = held.all(Voice::faded);
    let over = (last.max()).filter(|last| idle.is_some() || stays && gone && len - last > FADE);
    if let Some(last) = over {
        channels.iter_mut().for_each(|c| c.truncate(last + 1));
        looped = None;
        if !gone {
            notes.push("a note is held on without a sound: only the game turns it up".to_string());
        }
    }
    if let Some((from, to)) = looped {
        // what the first round left sounding does not lie as what the second leaves does: the
        // end goes over into how the first one ended
        let over = from.min(to - from).min(SEAM);
        for channel in &mut channels {
            for n in 0..over {
                let part = (n + 1) as f64 / over as f64;
                let (old, new) = (channel[to - over + n], channel[from - over + n]);
                channel[to - over + n] =
                    (f64::from(old) * (1.0 - part) + f64::from(new) * part).round() as i16;
            }
        }
    }
    if channels.iter().flatten().all(|v| *v == 0) {
        notes.push(
            "nothing is heard: it has no volume, or only the game gives it one while it plays"
                .to_string(),
        );
    }
    if stands {
        notes.push("it ends where its tempo is 0: only the game goes on from there".to_string());
    }
    let count = |n: usize| match n {
        1 => "1 note".to_string(),
        n => format!("{n} notes"),
    };
    if s.unheard > 0 {
        let n = count(s.unheard);
        notes.push(format!("{n} the banks have no instrument for"));
    }
    if s.lacking > 0 {
        let n = count(s.lacking);
        notes.push(format!("{n} without the wave to play: {}", s.lacks));
    }
    Ok(Heard {
        looped,
        channels: channels.into(),
        notes,
        faded: over.is_some(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::Act;

    /// 48 ticks a quarter at 120 a minute: 96 ticks a second.
    const SECOND: u64 = 96;

    fn region() -> Region {
        Region {
            keys: (0, 127),
            velocities: (0, 127),
            wave: 0,
            original_key: Some(60),
            volume: Some(127),
            pan: Some(64),
            pitch: Some(1.0),
            whole: false,
            group: 0,
            interpolation: 0,
            envelope: Some([127, 127, 127, 0, 127]),
        }
    }

    /// A sine of `hz` that goes round, or plays once for `ms`.
    fn wave(hz: f64, once: Option<usize>) -> Arc<Pcm> {
        let rate = 32_000;
        let len = once.map_or(rate, |ms| rate * ms / 1000);
        let samples = (0..len)
            .map(|n| ((2.0 * PI * hz * n as f64 / rate as f64).sin() * 16_000.0) as i16)
            .collect();
        let looping = once.is_none().then_some(0);
        Arc::new(Pcm::new(rate as u32, &[samples], looping))
    }

    fn note(tick: u64, key: i32, velocity: u8, length: i32) -> Act {
        let what = What::Note {
            key,
            velocity,
            length,
            tie: false,
        };
        Act {
            tick,
            track: 0,
            what,
        }
    }

    fn set(tick: u64, code: u16, value: i32, over: i32) -> Act {
        Act {
            tick,
            track: 0,
            what: What::Set { code, value, over },
        }
    }

    fn song(acts: Vec<Act>, end: u64) -> Run {
        Run {
            acts,
            end,
            looped: None,
        }
    }

    fn with(run: &Run, region: &Region, wave: &Arc<Pcm>) -> Heard {
        let mut tone = |_: Played| {
            Ok(Tone {
                region: region.clone(),
                wave: wave.clone(),
            })
        };
        let setup = Setup {
            tone: &mut tone,
            volume: 127,
            priority: [64, 0],
            pan: [0, 0],
            stop: &|| false,
        };
        play(run, setup).unwrap()
    }

    fn heard(acts: Vec<Act>, end: u64) -> Heard {
        with(&song(acts, end), &region(), &wave(440.0, None))
    }

    /// The part of a channel between two times in ms.
    fn part(h: &Heard, channel: usize, from: usize, to: usize) -> &[i16] {
        let at = |ms: usize| (ms * RATE as usize / 1000).min(h.channels[channel].len());
        &h.channels[channel][at(from)..at(to)]
    }

    fn loud(samples: &[i16]) -> f64 {
        let sum: f64 = samples.iter().map(|&v| f64::from(v).powi(2)).sum();
        (sum / samples.len().max(1) as f64).sqrt()
    }

    /// How often it swings, in Hz.
    fn pitch(samples: &[i16]) -> f64 {
        let up = samples.windows(2).filter(|w| w[0] < 0 && w[1] >= 0);
        up.count() as f64 * f64::from(RATE) / samples.len() as f64
    }

    fn near(a: f64, b: f64, of: f64) {
        assert!((a - b).abs() <= of, "{a} is not {b} within {of}");
    }

    #[test]
    fn a_note_sounds_as_long_and_as_high_as_it_says() {
        let h = heard(vec![note(0, 60, 127, 48)], SECOND);
        near(pitch(part(&h, 0, 100, 400)), 440.0, 4.0);
        near(loud(part(&h, 0, 450, 490)), loud(part(&h, 0, 50, 90)), 60.0);
        // half a second, and nothing once it has let go
        assert_eq!(loud(part(&h, 0, 520, 990)), 0.0);
        assert!(h.looped.is_none() && h.notes.is_empty());
        // an octave up, and two semitones of bend
        let h = heard(vec![note(0, 72, 127, 48)], SECOND);
        near(pitch(part(&h, 0, 100, 400)), 880.0, 5.0);
        let h = heard(vec![set(0, 0xC4, 127, 0), note(0, 60, 127, 48)], SECOND);
        near(pitch(part(&h, 0, 100, 400)), 493.0, 5.0);
    }

    #[test]
    fn velocity_and_volume_go_in_squares() {
        let full = heard(vec![note(0, 60, 127, 48)], 48);
        let full = loud(part(&full, 0, 100, 400));
        let of = |acts: Vec<Act>| loud(part(&heard(acts, 48), 0, 100, 400)) / full;
        near(
            of(vec![note(0, 60, 64, 48)]),
            (64.0f64 / 127.0).powi(2),
            0.01,
        );
        for code in [0xC1, 0xC2, 0xD5] {
            let ratio = of(vec![set(0, code, 90, 0), note(0, 60, 127, 48)]);
            near(ratio, (90.0f64 / 127.0).powi(2), 0.01);
        }
        // in 48 ticks from full to nothing: a quarter of it half way
        let h = heard(vec![note(0, 60, 127, 60), set(0, 0xC1, 0, 48)], 60);
        near(loud(part(&h, 0, 240, 260)) / full, 0.25, 0.03);
        assert_eq!(loud(part(&h, 0, 520, 600)), 0.0);
    }

    #[test]
    fn the_envelope_swells_falls_and_lets_go() {
        let mut r = region();
        let tone = wave(440.0, None);
        let long = song(vec![note(0, 60, 127, 48)], SECOND);
        let full = loud(part(&with(&long, &r, &tone), 0, 100, 400));
        // held at 64: the tenths of a decibel its table has
        r.envelope = Some([127, 127, 64, 0, 127]);
        let held = loud(part(&with(&long, &r, &tone), 0, 100, 400));
        near(
            20.0 * (held / full).log10(),
            -f64::from(sustain(64)) / 10.0,
            0.15,
        );
        // a slow attack is quieter at first
        r.envelope = Some([90, 127, 127, 0, 127]);
        let h = with(&long, &r, &tone);
        assert!(loud(part(&h, 0, 0, 20)) < loud(part(&h, 0, 300, 400)) / 2.0);
        // a slow release goes on after the note, and falls by what it says
        r.envelope = Some([127, 127, 127, 0, 100]);
        let h = with(&long, &r, &tone);
        let (a, b) = (loud(part(&h, 0, 520, 560)), loud(part(&h, 0, 720, 760)));
        near(
            20.0 * (a / b).log10(),
            200.0 * fall_per_ms(100) * 5.0 / FRAME_MS,
            0.4,
        );
        // the sequence sets its own
        let own = song(vec![set(0, 0xD3, 127, 0), note(0, 60, 127, 48)], SECOND);
        assert_eq!(loud(part(&with(&own, &r, &tone), 0, 520, 990)), 0.0);
    }

    #[test]
    fn a_note_goes_left_right_and_middle() {
        let of = |pan: i32| {
            let h = heard(vec![set(0, 0xC0, pan, 0), note(0, 60, 127, 48)], 48);
            [0, 1].map(|c| loud(part(&h, c, 100, 400)))
        };
        let [l, r] = of(64);
        near(l, r, 1.0);
        let [l1, r1] = of(1);
        assert!(r1 < 1.0);
        near(l1 / l, 2f64.sqrt(), 0.01);
        let [l2, r2] = of(127);
        assert!(l2 < 1.0);
        near(r2, l1, 60.0);
    }

    #[test]
    fn both_sides_of_a_stereo_wave_stay_on_theirs() {
        let two = Arc::new(Pcm::new(
            32_000,
            &[vec![10_000; 32_000], vec![-5_000; 32_000]],
            Some(0),
        ));
        for mode in [0, 1] {
            let mut tone = |_: Played| {
                Ok(Tone {
                    region: region(),
                    wave: two.clone(),
                })
            };
            let setup = Setup {
                tone: &mut tone,
                volume: 127,
                priority: [64, 0],
                pan: [mode, 1],
                stop: &|| false,
            };
            let h = play(&song(vec![note(0, 60, 127, 48)], 48), setup).unwrap();
            let at = RATE as usize / 4;
            let (l, r) = (f64::from(h.channels[0][at]), f64::from(h.channels[1][at]));
            assert!(l > 0.0 && r < 0.0, "{l} {r}");
            near(l / r, -2.0, 0.02);
        }
    }

    #[test]
    fn modulation_and_slides_move_the_pitch() {
        // two semitones up and down, twice a second
        let acts = vec![
            set(0, 0xCA, 127, 0),
            set(0, 0xCD, 2, 0),
            set(0, 0xCB, 5, 0),
            note(0, 60, 127, 96),
        ];
        let h = heard(acts, 96);
        near(pitch(part(&h, 0, 90, 170)), 493.0, 14.0);
        near(pitch(part(&h, 0, 345, 425)), 392.0, 14.0);
        // from an octave below, over the length of the note
        let acts = vec![set(0, 0xC9, 48, 0), note(0, 60, 127, 96)];
        let h = heard(acts, 96);
        near(pitch(part(&h, 0, 0, 80)), 230.0, 14.0);
        near(pitch(part(&h, 0, 460, 540)), 311.0, 14.0);
        near(pitch(part(&h, 0, 910, 990)), 428.0, 14.0);
    }

    #[test]
    fn filters_take_away_what_they_say() {
        let of = |hz: f64, acts: &[Act]| {
            let mut acts = acts.to_vec();
            acts.push(note(0, 60, 127, 48));
            let h = with(&song(acts, 48), &region(), &wave(hz, None));
            loud(part(&h, 0, 200, 450))
        };
        let open = of(4000.0, &[]);
        let low = [set(0, 0xD8, 30, 0)];
        assert!(of(4000.0, &low) < open / 4.0);
        near(of(100.0, &low) / of(100.0, &[]), 1.0, 0.1);
        // half its power at the measured 1960 Hz and 755 Hz (nearly: it comes a little closer
        // to the console elsewhere)
        for (kind, hz, pass, gone) in [(1, 1960.0, 200.0, 9000.0), (2, 755.0, 6000.0, 80.0)] {
            let on = [set(0, 0xB4, kind, 0), set(0, 0xB5, 64, 0)];
            near(of(hz, &on) / of(hz, &[]), 0.5f64.sqrt(), 0.05);
            near(of(pass, &on) / of(pass, &[]), PEAK, 0.02);
            assert!(of(gone, &on) < of(gone, &[]) / 5.0);
        }
        let band = [set(0, 0xB4, 3, 0), set(0, 0xB5, 127, 0)];
        near(of(513.0, &band) / of(513.0, &[]), 1.0, 0.05);
        near(of(738.0, &band) / of(738.0, &[]), 0.5f64.sqrt(), 0.06);
    }

    #[test]
    fn a_tied_note_goes_on_and_a_group_cuts() {
        let tone = wave(440.0, None);
        let mut slow = region();
        // it takes long to get loud: only one that goes on is
        slow.envelope = Some([20, 127, 127, 0, 127]);
        let two = |tie| {
            let acts = vec![
                set(0, 0xC8, tie, 0),
                note(0, 60, 127, 48),
                note(48, 72, 127, 48),
                set(96, 0xC8, 0, 0),
            ];
            let h = with(&song(acts, 96), &slow, &tone);
            (loud(part(&h, 0, 520, 560)), pitch(part(&h, 0, 700, 900)))
        };
        let ((apart, p), (tied, q)) = (two(0), two(1));
        assert!(tied > 2.0 * apart, "{tied} {apart}");
        near(p, 880.0, 6.0);
        near(q, 880.0, 6.0);

        let both = vec![note(0, 60, 127, 96), note(24, 72, 127, 24)];
        let mut cuts = region();
        cuts.group = 1;
        let run = song(both, 96);
        assert_eq!(loud(part(&with(&run, &cuts, &tone), 0, 600, 900)), 0.0);
        assert!(loud(part(&with(&run, &region(), &tone), 0, 600, 900)) > 1000.0);
    }

    #[test]
    fn no_more_sound_at_once_than_the_console_has_voices() {
        let many = |priorities: &[i32]| {
            let mut acts = Vec::new();
            for &p in priorities {
                acts.extend([set(0, 0xC6, p, 0), note(0, 60, 20, 48)]);
            }
            loud(part(&heard(acts, 48), 0, 100, 400))
        };
        let full = many(&[64; VOICES]);
        near(many(&[64; VOICES / 2]) / full, 0.5, 0.01);
        near(many(&[64; 3 * VOICES]) / full, 1.0, 0.01);
        // the least important make room, or do not start
        let mut later = vec![100; VOICES];
        later.extend([10; 5]);
        near(many(&later) / full, 1.0, 0.01);
    }

    #[test]
    fn a_song_goes_round_in_its_second_round() {
        let acts = (0..6).map(|n| note(n * 48, 60 + n as i32, 127, 40));
        let run = Run {
            acts: acts.collect(),
            end: 144,
            looped: Some((48, 144)),
        };
        let h = with(&run, &region(), &wave(440.0, None));
        let (from, to) = h.looped.unwrap();
        near(from as f64, 1.5 * f64::from(RATE), 2.0 * FRAME as f64);
        near((to - from) as f64, f64::from(RATE), 2.0 * FRAME as f64);
        assert_eq!(to, h.channels[0].len());
        for c in &h.channels {
            assert!((i32::from(c[to - 1]) - i32::from(c[from])).abs() < 3000);
        }
    }

    #[test]
    fn it_ends_whatever_the_song_does() {
        // its tempo is 0 while a note holds, and a note that never ends
        let h = heard(vec![note(0, 60, 127, 48), set(10, 0xE1, 0, 0)], 48);
        assert!(h.notes[0].contains("tempo is 0"), "{:?}", h.notes);
        assert!(h.channels[0].len() < 12 * RATE as usize);
        let mut acts = vec![note(0, 60, 127, 0)];
        acts.push(set(1, 0xC1, 127, 0));
        let h = heard(acts, 48);
        assert!(h.channels[0].len() < 12 * RATE as usize);
        assert_eq!(h.channels[0].last(), Some(&0));
        // turned down all the way, as where only the game turns it up
        let h = heard(vec![set(0, 0xC1, 0, 0), note(0, 60, 127, 48)], 48);
        assert!(h.notes[0].contains("nothing is heard"), "{:?}", h.notes);
        // days of silence
        let h = heard(vec![note(0, 60, 127, 48)], u64::from(u32::MAX));
        assert_eq!(h.channels[0].len(), MAX_FRAMES * FRAME);
        assert!(h.notes[0].contains("15 minutes"), "{:?}", h.notes);

        let run = song(vec![note(0, 60, 127, 48)], 48);
        let of = |tone: &mut dyn FnMut(Played) -> Result<Tone, Lacks>, stop: &dyn Fn() -> bool| {
            let setup = Setup {
                tone,
                volume: 127,
                priority: [64, 0],
                pan: [0, 0],
                stop,
            };
            play(&run, setup)
        };
        let none = of(&mut |_| Err(Lacks::Instrument), &|| false).unwrap_err();
        assert!(none.to_string().contains("no instrument"), "{none}");
        let gone = &mut |_: Played| Err(Lacks::Wave("W is not there".into()));
        let gone = of(gone, &|| false).unwrap_err().to_string();
        assert!(gone.contains("none of its waves plays (W is not there)"));
        let stopped = of(&mut |_| Err(Lacks::Instrument), &|| true).unwrap_err();
        assert!(matches!(stopped, AudioError::Cancelled));
    }

    #[test]
    fn the_second_filter_is_as_steep_as_the_consoles() {
        // by how many decibels a filter turns a tone down, as worked out from the console's
        let down = |kind: i32, v: i32, hz: f64| {
            let [b0, b1, b2, a1, a2] = shape((kind, v)).unwrap().map(f64::from);
            let w = 2.0 * PI * hz / f64::from(RATE);
            let at = |n: f64| ((n * w).cos(), -(n * w).sin());
            let ((c1, s1), (c2, s2)) = (at(1.0), at(2.0));
            let above = (b0 + b1 * c1 + b2 * c2).hypot(b1 * s1 + b2 * s2);
            let below = (1.0 - a1 * c1 - a2 * c2).hypot(a1 * s1 + a2 * s2);
            20.0 * (above / below).log10()
        };
        near(down(2, 32, 100.0), -19.4, 1.0);
        near(down(2, 64, 200.0), -25.2, 1.0);
        near(down(5, 16, 13_900.0), -3.0, 0.5);
        near(down(5, 64, 7500.0), -3.0, 0.5);
        for (kind, lowest) in [(1, 40.0), (2, 14_000.0), (3, 513.0), (5, 1960.0)] {
            near(down(kind, 127, lowest), 0.0, 1.0);
        }
    }

    #[test]
    fn a_track_s_settings_reach_the_notes_it_lets_go() {
        let mut slow = region();
        slow.envelope = Some([127, 127, 127, 0, 40]);
        let end = |acts: Vec<Act>| {
            let h = with(&song(acts, 96), &slow, &wave(440.0, None));
            loud(part(&h, 0, 540, 700))
        };
        let act = |tick, what| Act {
            tick,
            track: 0,
            what,
        };
        let over = |more: &[Act]| {
            let mut acts = vec![note(0, 60, 127, 0)];
            acts.extend(more);
            acts.push(act(48, What::End));
            end(acts)
        };
        assert!(over(&[]) > 3000.0);
        assert_eq!(over(&[set(48, 0xC1, 0, 0)]), 0.0, "turned down as it ends");
        // started again while it runs, it goes on with what it was set to
        let again = |more: &[Act]| {
            let mut acts = vec![set(0, 0xC1, 40, 0)];
            acts.extend(more);
            acts.push(note(24, 60, 127, 96));
            end(acts)
        };
        near(again(&[act(24, What::Start)]), again(&[]), 1.0);
    }

    #[test]
    fn values_out_of_range_do_what_the_console_makes_of_them() {
        let of = |code, value| {
            let h = heard(vec![set(0, code, value, 0), note(0, 60, 127, 48)], 48);
            loud(part(&h, 0, 100, 400))
        };
        let full = of(0xC1, 127);
        assert!(full > 3000.0);
        // a variable nothing set holds -1: the lowest byte of it is loud
        for code in [0xDD, 0xC1, 0xD5, 0xC2, 0xDB, 0xB3] {
            near(of(code, -1), full, 1.0);
        }
        assert_eq!(of(0xDD, 1), 0.0);
        near(of(0xDD, 4), full, 1.0);
        near(of(0xC1, 256 + 127), full, 1.0);
    }

    #[test]
    fn a_tied_note_changes_only_what_the_track_sets() {
        let mut long = region();
        // a hold of 3.6 seconds, then down fast
        long.envelope = Some([127, 90, 1, 120, 110]);
        let after = |more: &[Act], from: usize| {
            let mut acts = vec![set(0, 0xC8, 1, 0), note(0, 60, 127, 48)];
            acts.extend(more);
            acts.extend([note(192, 60, 127, 48), set(240, 0xC8, 0, 0)]);
            let h = with(&song(acts, 240), &long, &wave(440.0, None));
            loud(part(&h, 0, from, from + 100))
        };
        let as_ever = after(&[], 2100);
        assert!(as_ever > 3000.0);
        near(after(&[set(192, 0xB1, 0, 0)], 2100), as_ever, 1.0);
        // a slower release set for the first note stays its own when the track clears it
        let slow = [set(1, 0xD3, 10, 0), note(48, 60, 127, 48)];
        let cleared = [slow[0], slow[1], set(192, 0xFB, 0, 0)];
        let kept = after(&slow, 2700);
        assert!(kept > 1.5 * after(&[], 2700), "{kept}");
        near(after(&cleared, 2700), kept, 1.0);
    }

    #[test]
    fn a_group_cuts_notes_that_fade_already() {
        let mut hat = region();
        hat.group = 1;
        hat.envelope = Some([127, 127, 127, 0, 60]);
        // the second is silent: what is left is the first one's
        let acts = vec![note(0, 60, 127, 24), note(36, 72, 0, 24)];
        let h = with(&song(acts, 96), &hat, &wave(440.0, None));
        assert!(loud(part(&h, 0, 300, 370)) > 1000.0);
        assert_eq!(loud(part(&h, 0, 440, 500)), 0.0);
    }

    #[test]
    fn what_fades_longest_makes_room_first_and_for_any_note() {
        let mut slow = region();
        slow.envelope = Some([127, 127, 127, 0, 0]);
        // 23 quiet notes fade, then the loud one before them does; one more note comes
        let steal = |priority: i32| {
            let mut acts = vec![note(0, 60, 127, 40)];
            acts.extend((1..VOICES).map(|_| note(1, 60, 1, 20)));
            acts.push(set(44, 0xC6, priority, 0));
            acts.push(note(48, 72, 100, 48));
            let h = with(&song(acts, 96), &slow, &wave(440.0, None));
            part(&h, 0, 700, 900).to_vec()
        };
        let both = steal(64);
        assert!(loud(&both) > 6000.0, "{}", loud(&both));
        near(loud(&steal(0)), loud(&both), 1.0);
    }

    #[test]
    fn a_longer_delay_stops_the_modulation_until_it_is_over() {
        let acts = vec![
            set(0, 0xCA, 127, 0),
            set(0, 0xCD, 2, 0),
            set(0, 0xCB, 3, 0),
            note(0, 60, 127, 96),
            set(24, 0xE0, 400, 0),
        ];
        let h = heard(acts, 96);
        assert!(pitch(part(&h, 0, 180, 240)) > 480.0);
        near(pitch(part(&h, 0, 300, 900)), 440.0, 4.0);
    }

    #[test]
    fn a_note_that_only_the_game_stops_ends_with_the_song() {
        let h = heard(vec![note(0, 60, 127, 0)], 2 * SECOND);
        near(h.channels[0].len() as f64, 2.0 * f64::from(RATE), 500.0);
        assert_eq!(h.channels[0].last(), Some(&0), "faded out");
    }

    #[test]
    fn a_held_note_that_has_faded_away_is_over() {
        // it falls to nothing by itself, and nothing lets it go
        let mut faded = region();
        faded.envelope = Some([127, 110, 0, 0, 127]);
        let tone = wave(440.0, None);
        let play = |looped, region: &Region| {
            let run = Run {
                acts: vec![note(0, 60, 127, 0), set(20 * SECOND, 0xC4, 0, 0)],
                end: 10 * SECOND,
                looped,
            };
            with(&run, region, &tone)
        };
        let round = Some((0, 10 * SECOND));
        for looped in [None, round] {
            let h = play(looped, &faded);
            assert_eq!((h.looped, h.faded), (None, true));
            let len = h.channels[0].len();
            assert!((1000..3 * RATE as usize).contains(&len), "{len}");
            assert!(h.channels.iter().all(|c| c.len() == len));
        }
        // one that is held as loud as before goes round, and so does what is silent from the
        // start: the game may turn it up
        let mut silent = region();
        silent.volume = Some(0);
        for region in [region(), silent] {
            let h = play(round, &region);
            assert!(h.looped.is_some() && !h.faded);
            near(h.channels[0].len() as f64, 20.0 * f64::from(RATE), 500.0);
        }
    }

    #[test]
    fn a_held_note_that_is_only_quiet_now_is_not_over() {
        // half a second of a tone in every 2.6: the ten seconds end in its pause
        let mut samples = vec![0; 83_200];
        for (n, v) in samples.iter_mut().take(16_000).enumerate() {
            *v = ((n as f64 / 10.0).sin() * 9000.0) as i16;
        }
        let pauses = Arc::new(Pcm::new(32_000, &[samples], Some(0)));
        let h = with(
            &song(vec![note(0, 60, 127, 0)], 10 * SECOND),
            &region(),
            &pauses,
        );
        assert!(!h.faded);
        near(h.channels[0].len() as f64, 10.0 * f64::from(RATE), 500.0);
        // a short note, and beside it one at volume 0 that the game turns up
        let beside = |act: Act| Act { track: 1, ..act };
        let acts = vec![
            note(0, 60, 127, 12),
            beside(set(0, 0xC1, 0, 0)),
            beside(note(0, 60, 127, 0)),
            set(20 * SECOND, 0xC4, 0, 0),
        ];
        let run = Run {
            looped: Some((0, 10 * SECOND)),
            ..song(acts, 10 * SECOND)
        };
        let h = with(&run, &region(), &wave(440.0, None));
        assert!(h.faded && h.looped.is_none());
        assert!(h.channels[0].len() < RATE as usize);
        assert_eq!(
            h.notes,
            ["a note is held on without a sound: only the game turns it up"]
        );
    }

    #[test]
    fn whatever_the_values_are_it_plays_or_says_why_not() {
        let mut seed = 0x9E37_79B9u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let codes = [
            0x81, 0xB6, 0xE1, 0xB0, 0xC2, 0xC1, 0xD5, 0xC0, 0xC4, 0xC5, 0xDC, 0xD8, 0xB4, 0xB5,
            0xDB, 0xB3, 0xC6, 0xCA, 0xCB, 0xCC, 0xCD, 0xE0, 0xBD, 0xBE, 0xD0, 0xD1, 0xD2, 0xB1,
            0xD3, 0xFB, 0xE3, 0xC9, 0xCE, 0xCF, 0xDF, 0xC8, 0xB2, 0xDD,
        ];
        let pitches = [
            1.0,
            0.0,
            -1.0,
            f32::NAN,
            f32::INFINITY,
            f32::MAX,
            1e-30,
            40.0,
        ];
        for round in 0..120 {
            let mut acts = Vec::new();
            for tick in 0..200u64 {
                for _ in 0..next() % 4 {
                    let value = match next() % 4 {
                        0 => next() as i32,
                        1 => i32::from(next() as i16),
                        _ => (next() % 128) as i32,
                    };
                    let mut act = match next() % 3 {
                        0 => note(tick, value, next() as u8, next() as i32 % 300),
                        _ => {
                            let code = codes[next() as usize % codes.len()];
                            set(tick, code, value, next() as i32 % 100)
                        }
                    };
                    act.track = next() as u8;
                    acts.push(act);
                }
            }
            let len = [0, 1, 2, 700][next() as usize % 4];
            let channel: Vec<i16> = (0..len).map(|_| next() as i16).collect();
            let channels = vec![channel; next() as usize % 4];
            let looping = [None, Some(0), Some(1), Some(699)][next() as usize % 4];
            let pcm = Arc::new(Pcm::new(next() % 100_000, &channels, looping));
            let run = Run {
                acts,
                end: 200,
                looped: (round % 3 == 0).then_some((50, 125)),
            };
            let mut tone = |_: Played| {
                let mut r = region();
                r.pitch = Some(pitches[next() as usize % pitches.len()]);
                r.envelope = (next() % 2 == 0).then(|| std::array::from_fn(|_| next() as u8));
                r.whole = next() % 4 == 0;
                r.group = next() as u8 % 3;
                r.interpolation = next() as u8 % 5;
                r.pan = Some(next() as u8);
                r.original_key = Some(next() as u8);
                Ok(Tone {
                    region: r,
                    wave: pcm.clone(),
                })
            };
            let setup = Setup {
                tone: &mut tone,
                volume: 127,
                priority: [64, 0],
                pan: [round as u8 % 3, round as u8 % 11],
                stop: &|| false,
            };
            match play(&run, setup) {
                Ok(h) => assert_eq!(h.channels[0].len(), h.channels[1].len()),
                Err(e) => assert!(e.to_string().contains("no instrument"), "{e}"),
            }
        }
    }
}
