//! The instruments of banks as a SoundFont 2 file: each program a preset, each region a zone over
//! a wave of the wave archives, so that a sequence written as MIDI ([`crate::midi`]) plays with the
//! sounds of its game.
//!
//! The engine's envelopes and volumes follow formulas; SoundFonts state the same as times and
//! hundredths of a bel. Only the attack has another shape: its length is kept.

use std::collections::HashMap;

use crate::AudioError;
use crate::bank::{Bank, Region};
use crate::midi::place;

/// The most samples a file holds (its sizes are 32 bits wide; this is 512 MiB).
const MAX_SAMPLES: usize = 1 << 28;
/// The silence the format wants after each sample.
const SILENCE: usize = 46;
/// What a loop has at least, for players that read ahead.
const MIN_LOOP: usize = 48;

// the generators used
const PAN: u16 = 17;
const ATTACK: u16 = 34;
const HOLD: u16 = 35;
const DECAY: u16 = 36;
const SUSTAIN: u16 = 37;
const RELEASE: u16 = 38;
const INSTRUMENT: u16 = 41;
const KEYS: u16 = 43;
const VELOCITIES: u16 = 44;
const ATTENUATION: u16 = 48;
const COARSE: u16 = 51;
const FINE: u16 = 52;
const SAMPLE: u16 = 53;
const MODE: u16 = 54;
const GROUP: u16 = 57;
const ROOT: u16 = 58;

/// A wave as a region plays it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wave {
    pub name: String,
    pub rate: u32,
    /// One or two channels of the same length.
    pub channels: Vec<Vec<i16>>,
    /// The loop's first sample; it ends with the wave.
    pub looping: Option<usize>,
}

/// A SoundFont and what it leaves out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Font {
    pub bytes: Vec<u8>,
    pub notes: Vec<String>,
}

/// The length of the attack `v` in seconds, from silence to full.
pub(crate) fn attack(v: u8) -> f64 {
    let ms = |v: f64| 13_148.0 / (v + 1.0) - 25.0;
    let ms = match v {
        0..=108 => ms(f64::from(v)),
        // it falls to nothing at 127
        _ => ms(108.0) * f64::from(127 - v.min(127)) / 19.0,
    };
    ms / 1000.0
}

fn hold(v: u8) -> f64 {
    (f64::from(v) + 1.0).powi(2) / 4000.0
}

/// How many decibels a decay or a release `v` falls in a millisecond.
pub(crate) fn fall_per_ms(v: u8) -> f64 {
    match v {
        // to nothing at once
        127.. => 6553.5,
        126 => 2.4,
        50..=125 => 1.2 / f64::from(126 - v),
        _ => f64::from(2 * u32::from(v) + 1) / 6400.0,
    }
}

/// How long a decay or a release `v` takes for the 100 dB a SoundFont states it for, in seconds.
fn fall(v: u8) -> f64 {
    match v {
        127.. => 0.0,
        _ => 0.1 / fall_per_ms(v),
    }
}

/// How far under full a sustain `v` lies, in hundredths of a bel.
pub(crate) fn sustain(v: u8) -> i16 {
    match v {
        0 => 723,
        1 => 722,
        _ => (400.0 * (127.0 / f64::from(v.min(127))).log10()).round() as i16,
    }
}

/// Seconds as the format's time cents.
fn cents(seconds: f64) -> i16 {
    if seconds <= 0.001 {
        return -12_000;
    }
    (1200.0 * seconds.log2()).round().clamp(-12_000.0, 8_000.0) as i16
}

/// The tables of a file, as they are filled.
#[derive(Default)]
struct Tables {
    samples: Vec<i16>,
    headers: Vec<u8>,
    header_count: usize,
    presets: Vec<u8>,
    preset_bags: Vec<u8>,
    preset_gens: Vec<u8>,
    instruments: Vec<u8>,
    instrument_bags: Vec<u8>,
    instrument_gens: Vec<u8>,
}

/// A name as the tables hold it; of a long one the end, which tells waves apart.
fn text(name: &str) -> [u8; 20] {
    let mut out = [0; 20];
    let left_out = name.chars().count().saturating_sub(19);
    // the last byte stays 0
    for (to, c) in out[..19].iter_mut().zip(name.chars().skip(left_out)) {
        *to = if c.is_ascii() && !c.is_ascii_control() {
            c as u8
        } else {
            b'_'
        };
    }
    out
}

fn too_large() -> AudioError {
    AudioError::Audio("the instruments do not fit into one SoundFont".into())
}

/// A row's number as the tables hold it.
fn row(table: &[u8], size: usize) -> Result<[u8; 2], AudioError> {
    let n = u16::try_from(table.len() / size).map_err(|_| too_large())?;
    Ok(n.to_le_bytes())
}

fn gen_(to: &mut Vec<u8>, what: u16, value: i16) {
    to.extend(what.to_le_bytes());
    to.extend(value.to_le_bytes());
}

impl Tables {
    /// Adds the wave's channels; returns the first one's number and how many there are.
    fn wave(&mut self, w: &Wave) -> Result<(u16, usize), AudioError> {
        let first = u16::try_from(self.header_count).map_err(|_| too_large())?;
        for (i, pcm) in w.channels.iter().enumerate() {
            let start = self.samples.len();
            let len = pcm.len();
            let looping = w.looping.filter(|&at| at < len);
            if start + len + 2 * MIN_LOOP + SILENCE > MAX_SAMPLES {
                return Err(too_large());
            }
            self.samples.extend(pcm);
            let (from, to) = match looping {
                None => (start, start + len),
                Some(at) => {
                    // whole turns until the loop is long enough, and what follows its end
                    let turn = len - at;
                    let turns = MIN_LOOP.div_ceil(turn);
                    for n in 0..(turns - 1) * turn + 8 {
                        self.samples.push(pcm[at + n % turn]);
                    }
                    (start + at, start + at + turns * turn)
                }
            };
            let end = self.samples.len();
            self.samples.extend([0; SILENCE]);
            let name = match (w.channels.len(), i) {
                (1, _) => w.name.clone(),
                (_, 0) => format!("{} L", w.name),
                _ => format!("{} R", w.name),
            };
            self.headers.extend(text(&name));
            for v in [start, end, from, to] {
                self.headers.extend((v as u32).to_le_bytes());
            }
            self.headers.extend(w.rate.to_le_bytes());
            // the key and the tuning stand with the regions; each channel is a sample of its own
            self.headers.extend([60, 0, 0, 0, 1, 0]);
            self.header_count += 1;
        }
        Ok((first, w.channels.len()))
    }

    /// Adds a zone for one channel of a region's wave.
    fn zone(
        &mut self,
        r: &Region,
        sample: u16,
        pan: i16,
        looping: bool,
        quieter: f64,
    ) -> Result<(), AudioError> {
        let at = row(&self.instrument_gens, 4)?;
        self.instrument_bags.extend(at);
        self.instrument_bags.extend([0, 0]);
        let g = &mut self.instrument_gens;
        // the ranges come first, the sample last
        let range = |r: (u8, u8)| i16::from_le_bytes([r.0, r.1]);
        if r.keys != (0, 127) {
            gen_(g, KEYS, range(r.keys));
        }
        if r.velocities != (0, 127) {
            gen_(g, VELOCITIES, range(r.velocities));
        }
        if pan != 0 {
            gen_(g, PAN, pan);
        }
        let [a, d, s, h, release] = r.envelope.unwrap_or([127, 127, 127, 0, 127]);
        for (what, v) in [(ATTACK, attack(a)), (HOLD, hold(h)), (DECAY, fall(d))] {
            if cents(v) != -12_000 {
                gen_(g, what, cents(v));
            }
        }
        if sustain(s) != 0 {
            gen_(g, SUSTAIN, sustain(s));
        }
        // a wave that plays to its end whatever the note does fades out too slowly to hear it
        let release = if r.whole { 8_000 } else { cents(fall(release)) };
        if release != -12_000 {
            gen_(g, RELEASE, release);
        }
        let attenuation = match r.volume.unwrap_or(127) {
            // the most there is
            0 => 1440.0,
            v => (200.0 * (127.0 / f64::from(v)).log10() + quieter).round(),
        };
        if attenuation != 0.0 {
            gen_(g, ATTENUATION, attenuation.clamp(0.0, 1440.0) as i16);
        }
        let pitch = f64::from(r.pitch.unwrap_or(1.0));
        let tune = if pitch.is_finite() && pitch > 0.0 {
            (1200.0 * pitch.log2()).round().clamp(-12_000.0, 12_000.0) as i16
        } else {
            0
        };
        if tune / 100 != 0 {
            gen_(g, COARSE, tune / 100);
        }
        if tune % 100 != 0 {
            gen_(g, FINE, tune % 100);
        }
        if looping {
            gen_(g, MODE, 1);
        }
        if r.group != 0 {
            gen_(g, GROUP, i16::from(r.group));
        }
        gen_(g, ROOT, i16::from(r.original_key.unwrap_or(60).min(127)));
        gen_(g, SAMPLE, sample as i16);
        Ok(())
    }

    /// Closes the tables with the rows that say where the last ones end.
    fn finish(mut self, name: &str) -> Result<Vec<u8>, AudioError> {
        self.presets.extend(text("EOP"));
        self.presets.extend([0; 4]);
        self.presets.extend(row(&self.preset_bags, 4)?);
        self.presets.extend([0; 12]);
        self.instruments.extend(text("EOI"));
        self.instruments.extend(row(&self.instrument_bags, 4)?);
        for (bags, gens) in [
            (&mut self.preset_bags, &mut self.preset_gens),
            (&mut self.instrument_bags, &mut self.instrument_gens),
        ] {
            bags.extend(row(gens, 4)?);
            bags.extend([0, 0]);
            gens.extend([0; 4]);
        }
        self.headers.extend(text("EOS"));
        self.headers.extend([0; 26]);

        let mut info = b"INFO".to_vec();
        chunk(&mut info, b"ifil", &[2, 0, 1, 0]);
        chunk(&mut info, b"isng", b"EMU8000\0");
        let mut title: Vec<u8> = text(name).to_vec();
        title.truncate(title.iter().position(|&c| c == 0).unwrap_or(19) + 1);
        title.resize(title.len().next_multiple_of(2), 0);
        chunk(&mut info, b"INAM", &title);
        let mut data = b"pdta".to_vec();
        for (id, table) in [
            (b"phdr", &self.presets),
            (b"pbag", &self.preset_bags),
            (b"pmod", &vec![0; 10]),
            (b"pgen", &self.preset_gens),
            (b"inst", &self.instruments),
            (b"ibag", &self.instrument_bags),
            (b"imod", &vec![0; 10]),
            (b"igen", &self.instrument_gens),
            (b"shdr", &self.headers),
        ] {
            chunk(&mut data, id, table);
        }
        let mut out = b"sfbk".to_vec();
        chunk(&mut out, b"LIST", &info);
        out.extend(b"LIST");
        out.extend((12 + 2 * self.samples.len() as u32).to_le_bytes());
        out.extend(b"sdtasmpl");
        out.extend((2 * self.samples.len() as u32).to_le_bytes());
        out.extend(self.samples.iter().flat_map(|s| s.to_le_bytes()));
        chunk(&mut out, b"LIST", &data);
        let mut file = b"RIFF".to_vec();
        file.extend((out.len() as u32).to_le_bytes());
        file.extend(out);
        Ok(file)
    }
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], data: &[u8]) {
    out.extend(id);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
}

/// A wave in the file: its first sample's number, its channels, whether it loops.
type Placed = (u16, usize, bool);

/// The instruments of a sound's `banks`, in their order: programs of the first are bank 0, of the
/// second bank 32 and so on, as [`place`] says. `wave` gives the wave at a wave archive's ID and
/// its index, or why it does not play.
pub fn write(
    name: &str,
    banks: &[&Bank],
    wave: &mut dyn FnMut(u32, u32) -> Result<Wave, String>,
) -> Result<Font, AudioError> {
    let mut t = Tables::default();
    let mut waves: HashMap<(u32, u32), Option<Placed>> = HashMap::new();
    let mut missing: Vec<String> = Vec::new();
    // what is louder than full: all else gets quieter instead
    let loudest = (banks.iter())
        .flat_map(|b| b.instruments.iter().flatten().flatten())
        .filter_map(|r| r.volume)
        .fold(127, u8::max);
    let quieter = 200.0 * (f64::from(loudest) / 127.0).log10();
    // presets go by bank and program
    for (slot, b) in banks.iter().enumerate().take(4) {
        for (program, regions) in b.instruments.iter().enumerate() {
            let Some(regions) = regions.as_ref().filter(|r| !r.is_empty()) else {
                continue;
            };
            if program >= 128 * 32 {
                return Err(too_large());
            }
            let first_zone = row(&t.instrument_bags, 4)?;
            let zones = t.instrument_bags.len();
            for r in regions {
                let Some(&at) = b.waves.get(r.wave as usize) else {
                    continue;
                };
                let known = match waves.get(&at) {
                    Some(known) => *known,
                    None => {
                        let new = match wave(at.0, at.1) {
                            Ok(w) if (1..=2).contains(&w.channels.len()) && w.rate > 0 => {
                                let (first, n) = t.wave(&w)?;
                                Some((first, n, w.looping.is_some()))
                            }
                            Ok(w) => {
                                let n = w.channels.len();
                                missing.push(format!("{}: {n} channels", w.name));
                                None
                            }
                            Err(why) => {
                                missing.push(why);
                                None
                            }
                        };
                        waves.insert(at, new);
                        new
                    }
                };
                let Some((first, n, looping)) = known else {
                    continue;
                };
                let pan = (i32::from(r.pan.unwrap_or(64)) - 64) * 500 / 63;
                for c in 0..n {
                    let side = [-500, 500][c];
                    let pan = if n == 1 { pan } else { pan + side };
                    let pan = pan.clamp(-500, 500) as i16;
                    t.zone(r, first + c as u16, pan, looping, quieter)?;
                }
            }
            if t.instrument_bags.len() == zones {
                continue;
            }
            let label = match banks.len() {
                1 => format!("Program {program}"),
                _ => format!("Bank {} program {program}", slot + 1),
            };
            let instrument = row(&t.instruments, 22)?;
            t.instruments.extend(text(&label));
            t.instruments.extend(first_zone);
            let (bank, number) = place(slot as u8, program as u32);
            t.presets.extend(text(&label));
            t.presets.extend([number, 0, bank, 0]);
            t.presets.extend(row(&t.preset_bags, 4)?);
            t.presets.extend([0; 12]);
            t.preset_bags.extend(row(&t.preset_gens, 4)?);
            t.preset_bags.extend([0, 0]);
            gen_(
                &mut t.preset_gens,
                INSTRUMENT,
                i16::from_le_bytes(instrument),
            );
        }
    }
    if t.presets.is_empty() {
        return Err(AudioError::Audio(match missing.first() {
            Some(why) => format!("none of its waves plays ({why})"),
            None => "it has no instruments".into(),
        }));
    }
    let mut notes = Vec::new();
    match missing.as_slice() {
        [] => {}
        [why] => notes.push(format!("a wave is left out: {why}")),
        [why, ..] => notes.push(format!(
            "{} waves are left out, the first: {why}",
            missing.len()
        )),
    }
    Ok(Font {
        bytes: t.finish(name)?,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{BankRegion, SfZone, bank_bytes, sf2_zones};

    fn region(upto: u8, wave: u32) -> BankRegion {
        BankRegion {
            upto,
            wave,
            volume: 127,
            pitch: 1.0,
            group: 0,
        }
    }

    fn wave(samples: usize, channels: usize, looping: Option<usize>) -> Wave {
        let pcm = |c: usize| (0..samples).map(|i| (i * 10 + c) as i16).collect();
        Wave {
            name: "WARC_A/000".into(),
            rate: 22_050,
            channels: (0..channels).map(pcm).collect(),
            looping,
        }
    }

    #[test]
    fn a_program_is_a_preset_and_its_regions_are_zones() {
        let mut low = region(59, 0);
        (low.volume, low.pitch, low.group) = (64, 2.0f32.powf(1.5 / 12.0), 3);
        let b = bank_bytes(
            &[(0x0500_0000, 0), (0x0500_0000, 1)],
            &[None, Some(vec![low, region(127, 1)])],
        );
        let b = crate::bank::read(&b).unwrap();
        let mut asked = Vec::new();
        let font = write("BANK_A", &[&b], &mut |a, i| {
            asked.push((a, i));
            Ok(wave(100, 1, (i == 1).then_some(20)))
        })
        .unwrap();
        assert_eq!(asked, [(0x0500_0000, 0), (0x0500_0000, 1)]);
        assert!(font.notes.is_empty());
        let zones = sf2_zones(&font.bytes);
        assert_eq!(zones.len(), 2);
        let SfZone {
            bank,
            program,
            ref generators,
            ref sample,
            ..
        } = zones[0];
        assert_eq!((bank, program), (0, 1));
        assert_eq!(generators[&KEYS], i16::from_le_bytes([0, 59]));
        // about half the level: 6 dB
        assert_eq!(generators[&ATTENUATION], 60);
        assert_eq!((generators[&COARSE], generators[&FINE]), (1, 50));
        assert_eq!((generators[&GROUP], generators[&ROOT]), (3, 60));
        assert!(!generators.contains_key(&MODE));
        assert_eq!(sample.pcm, wave(100, 1, None).channels[0]);
        assert_eq!(sample.rate, 22_050);
        let looped = &zones[1];
        assert_eq!(looped.generators[&MODE], 1);
        assert_eq!(looped.sample.looping, (20, 100));
        // the wave goes on behind the loop's end as at its start
        assert_eq!(looped.sample.pcm[100..], looped.sample.pcm[20..28]);
    }

    #[test]
    fn short_loops_turn_until_they_are_long_enough_and_stereo_has_two_zones() {
        let b = bank_bytes(&[(5, 0)], &[Some(vec![region(127, 0)])]);
        let b = crate::bank::read(&b).unwrap();
        let font = write("B", &[&b], &mut |_, _| Ok(wave(20, 2, Some(4)))).unwrap();
        let zones = sf2_zones(&font.bytes);
        assert_eq!(zones.len(), 2);
        assert_eq!(zones[0].sample.looping, (4, 4 + 3 * 16));
        assert_eq!(zones[0].sample.pcm[4..20], zones[0].sample.pcm[36..52]);
        assert_eq!(
            (zones[0].generators[&PAN], zones[1].generators[&PAN]),
            (-500, 500)
        );
        assert_eq!(zones[1].sample.name, "WARC_A/000 R");
    }

    #[test]
    fn a_sounds_banks_lie_side_by_side_and_louder_than_full_quiets_the_rest() {
        let mut loud = region(127, 0);
        loud.volume = 254;
        let one = bank_bytes(&[(5, 0)], &[Some(vec![loud])]);
        let mut programs = vec![None; 130];
        programs[129] = Some(vec![region(127, 0)]);
        let two = bank_bytes(&[(5, 0)], &programs);
        let (one, two) = (
            crate::bank::read(&one).unwrap(),
            crate::bank::read(&two).unwrap(),
        );
        let font = write("AB", &[&one, &two], &mut |_, _| Ok(wave(50, 1, None))).unwrap();
        let zones = sf2_zones(&font.bytes);
        assert_eq!((zones[0].bank, zones[0].program), (0, 0));
        assert_eq!((zones[1].bank, zones[1].program), (33, 1));
        assert!(!zones[0].generators.contains_key(&ATTENUATION));
        assert_eq!(zones[1].generators[&ATTENUATION], 60);
        // and no volume is as quiet as it goes
        let mut silent = region(127, 0);
        silent.volume = 0;
        let bank = bank_bytes(&[(5, 0)], &[Some(vec![silent])]);
        let bank = crate::bank::read(&bank).unwrap();
        let font = write("S", &[&bank], &mut |_, _| Ok(wave(50, 1, None))).unwrap();
        assert_eq!(sf2_zones(&font.bytes)[0].generators[&ATTENUATION], 1440);
    }

    #[test]
    fn waves_that_do_not_play_are_left_out_and_said() {
        let b = bank_bytes(
            &[(5, 0), (5, 1)],
            &[Some(vec![region(127, 0)]), Some(vec![region(127, 1)])],
        );
        let b = crate::bank::read(&b).unwrap();
        let mut some = |_, i| match i {
            0 => Err("WARC_A/000 is not in the archive".to_string()),
            _ => Ok(wave(50, 1, None)),
        };
        let font = write("B", &[&b], &mut some).unwrap();
        assert_eq!(sf2_zones(&font.bytes).len(), 1);
        assert_eq!(
            font.notes,
            ["a wave is left out: WARC_A/000 is not in the archive"]
        );
        let none = write("B", &[&b], &mut |_, _| Err("gone".into())).unwrap_err();
        assert!(none.to_string().contains("none of its waves plays (gone)"));
    }

    #[test]
    fn envelopes_follow_the_engines_formulas() {
        // the bank's: attack 127, decay 126, sustain 125, release 124
        assert_eq!(cents(attack(127)), -12_000);
        assert!((attack(0) - 13.123).abs() < 0.01);
        assert!(attack(109) < attack(108) && attack(126) > 0.0);
        assert!((fall(126) - 0.0417).abs() < 0.001);
        assert!((fall(0) - 640.0).abs() < 0.1);
        assert_eq!((sustain(127), sustain(64), sustain(0)), (0, 119, 723));
        assert!((hold(127) - 4.096).abs() < 0.001);
        assert_eq!(cents(1.0), 0);
        assert_eq!(cents(1e9), 8_000);
    }
}
