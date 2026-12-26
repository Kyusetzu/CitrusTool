//! Listings of what sequences play and of the instruments they play with, and both as files
//! other programs play (MIDI, SoundFont): a loose BCSEQ or BCBNK, or a sequence sound or a bank
//! of a sound archive.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::csar::{self, Archive, Sound, SoundKind, index};
use crate::folder::safe;
use crate::midi::{Played, Wave};
use crate::synth::{self, Heard, Lacks, Pcm, Tone};
use crate::{AudioError, bank, cwar, cwav, midi, seq, sf2};

/// A listing as front ends show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// Of a bank's instruments, not of a sequence.
    pub bank: bool,
    /// "3 tracks, 120 BPM, 214 commands, 96 notes".
    pub facts: String,
    pub lines: Vec<String>,
}

/// A sequence sound or a bank of a sound archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub bank: bool,
    /// Its facts, or why it does not read.
    pub facts: Result<String, String>,
}

/// Whether a file with this start has a listing of its own.
pub fn is_score(head: &[u8]) -> bool {
    seq::is_sequence(head) || bank::is_bank(head)
}

/// The listing of a whole BCSEQ or BCBNK.
pub fn of_file(b: &[u8]) -> Result<Listing, AudioError> {
    if bank::is_bank(b) {
        return Ok(bank_listing(&bank::read(b)?, &HashMap::new()));
    }
    let s = seq::read(b)?;
    let all: Vec<usize> = (0..s.commands.len()).collect();
    Ok(sequence_listing(&s, &all))
}

fn sequence_listing(s: &seq::Sequence, commands: &[usize]) -> Listing {
    let names = s.names();
    Listing {
        bank: false,
        facts: s.facts(commands),
        lines: s
            .rows(commands)
            .into_iter()
            .map(|r| s.text(r, &names))
            .collect(),
    }
}

/// `names`: what a wave of a wave archive is called, by the archive's place and its own.
fn bank_listing(b: &bank::Bank, names: &HashMap<(usize, usize), String>) -> Listing {
    let name = |warc: u32, i: u32| {
        let warc = (warc & 0x00FF_FFFF) as usize;
        names
            .get(&(warc, i as usize))
            .cloned()
            .unwrap_or_else(|| format!("WARC_{warc}/{i:03}"))
    };
    Listing {
        bank: true,
        facts: b.facts(),
        lines: b.lines(&name),
    }
}

/// Why a sequence or a bank of the archive has no bytes.
pub fn missing(a: &Archive) -> AudioError {
    AudioError::Audio(if a.outside() > 0 {
        "it lies in a loose group file that is not there".into()
    } else {
        "the archive has no file for it".into()
    })
}

fn bytes<'a>(a: &Archive, b: &'a [u8], file: u32) -> Result<&'a [u8], AudioError> {
    a.file(b, file)
        .filter(|f| !f.is_empty())
        .ok_or_else(|| missing(a))
}

/// What the sequence `file` plays from `start` on.
pub fn sequence(file: &[u8], start: u32) -> Result<Listing, AudioError> {
    let s = seq::read(file)?;
    let commands = s.reached(start);
    if commands.is_empty() {
        return Err(AudioError::Audio(
            "it starts where its sequence has no command".into(),
        ));
    }
    Ok(sequence_listing(&s, &commands))
}

/// The instruments of the bank `file`; `names` as [`wave_names`] gives them.
pub fn instruments(
    file: &[u8],
    names: &HashMap<(usize, usize), String>,
) -> Result<Listing, AudioError> {
    Ok(bank_listing(&bank::read(file)?, names))
}

/// What each wave of the archive is called, by its wave archive's place and its own.
pub fn wave_names(a: &Archive, b: &[u8]) -> HashMap<(usize, usize), String> {
    a.waves(b)
        .unwrap_or_default()
        .into_iter()
        .map(|w| ((w.archive, w.index), w.name))
        .collect()
}

fn named(name: &Option<String>, what: &str, n: usize) -> String {
    name.clone().unwrap_or_else(|| format!("{what} {n}"))
}

/// The archive's sequence sounds, then its banks.
pub fn entries(b: &[u8]) -> Result<Vec<Entry>, AudioError> {
    let a = csar::read(b)?;
    // a made-up archive may lead to the same bytes from any number of places: real files lie once
    let again = || AudioError::Audio("the archive leads to the same bytes too often".into());
    let mut room = b.len().saturating_mul(4);
    let mut steps = b.len().saturating_mul(64).max(1 << 20);
    let mut take = |file| {
        let own = bytes(&a, b, file)?;
        room = room.checked_sub(own.len()).ok_or_else(again)?;
        Ok(own)
    };
    // many sounds share one sequence: each is read once, and one at a time is kept
    let mut starts: BTreeMap<u32, BTreeMap<u32, String>> = BTreeMap::new();
    for s in a.sounds.iter().filter(|s| s.kind == SoundKind::Sequence) {
        let of_file = starts.entry(s.file).or_default();
        of_file.insert(s.start.unwrap_or(0), String::new());
    }
    let mut unread: HashMap<u32, String> = HashMap::new();
    for (&file, starts) in &mut starts {
        let q = match take(file).and_then(seq::read) {
            Ok(q) => q,
            Err(e) => {
                unread.insert(file, e.to_string());
                continue;
            }
        };
        for (&start, facts) in starts {
            let commands = q.reached(start);
            match steps.checked_sub(commands.len()) {
                Some(left) => steps = left,
                None => {
                    unread.insert(file, again().to_string());
                    break;
                }
            }
            *facts = q.facts(&commands);
        }
    }
    let mut out = Vec::new();
    for (n, s) in a.sounds.iter().enumerate() {
        if s.kind != SoundKind::Sequence {
            continue;
        }
        out.push(Entry {
            name: named(&s.name, "sound", n),
            bank: false,
            facts: match unread.get(&s.file) {
                Some(why) => Err(why.clone()),
                None => Ok(starts[&s.file][&s.start.unwrap_or(0)].clone()),
            },
        });
    }
    for (n, x) in a.banks.iter().enumerate() {
        out.push(Entry {
            name: named(&x.name, "bank", n),
            bank: true,
            facts: take(x.file)
                .and_then(bank::read)
                .map(|k| k.facts())
                .map_err(|e| e.to_string()),
        });
    }
    Ok(out)
}

/// The listing of the sequence sound or bank `name` of the sound archive `b`.
pub fn find(b: &[u8], name: &str) -> Result<Listing, AudioError> {
    let a = csar::read(b)?;
    for (n, s) in a.sounds.iter().enumerate() {
        if s.kind == SoundKind::Sequence && named(&s.name, "sound", n) == name {
            return sequence(bytes(&a, b, s.file)?, s.start.unwrap_or(0));
        }
    }
    for (n, x) in a.banks.iter().enumerate() {
        if named(&x.name, "bank", n) == name {
            return instruments(bytes(&a, b, x.file)?, &wave_names(&a, b));
        }
    }
    Err(AudioError::Audio(format!(
        "the archive has no sequence sound or bank called {name}"
    )))
}

/// A file written for other programs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    /// With its extension; no path.
    pub file: String,
    pub bytes: Vec<u8>,
    /// What it does not hold as the game plays it.
    pub notes: Vec<String>,
}

/// A name as a file can have it.
fn file_name(name: &str) -> String {
    safe(name).chars().take(120).collect()
}

/// A BCSEQ of its own, called `name`, as MIDI: it does not say which instruments it plays with.
/// `set`: the variables the game sets before (see [`midi::Setup`]).
pub fn file_as_midi(b: &[u8], name: &str, set: &[(u8, i16)]) -> Result<Written, AudioError> {
    if bank::is_bank(b) {
        return Err(AudioError::Audio(
            "a bank of its own does not hold the waves its instruments play".into(),
        ));
    }
    let lasts = &|_| Wave::Unknown;
    let song = midi::write(&seq::read(b)?, 0, &midi::Setup { name, lasts, set })?;
    Ok(Written {
        file: format!("{}.mid", file_name(name)),
        bytes: song.bytes,
        notes: song.notes,
    })
}

/// Writes the sequences of a sound archive as MIDI and its banks as SoundFonts.
pub struct Writer<'a> {
    b: &'a [u8],
    a: Archive,
    names: HashMap<(usize, usize), String>,
    /// Where the waves of each wave archive read so far lie.
    archives: HashMap<usize, Option<Table<'a>>>,
}

/// The most samples of waves decoded for one song (the largest real one needs far less).
const MAX_DECODED: usize = 1 << 26;

/// A sequence sound and what it plays with.
struct Piece {
    sound: Sound,
    sequence: seq::Sequence,
    /// As far as they read.
    banks: Vec<Option<bank::Bank>>,
    /// How long each wave plays as recorded.
    waves: HashMap<(u32, u32), Wave>,
}

impl Piece {
    fn region(&self, p: Played) -> Option<(&bank::Bank, &bank::Region)> {
        let bank = self.banks.get(usize::from(p.slot))?.as_ref()?;
        let regions = bank.instruments.get(p.program as usize)?.as_ref()?;
        let within = |r: (u8, u8), v: u8| (r.0..=r.1).contains(&v);
        let region = regions
            .iter()
            .find(|r| within(r.keys, p.key) && within(r.velocities, p.velocity))?;
        Some((bank, region))
    }

    /// How long a note plays that ends with its wave.
    fn lasts(&self, p: Played) -> Wave {
        let Some((bank, region)) = self.region(p) else {
            // a bank the archive does not have may well play it
            return match self.banks.get(usize::from(p.slot)) {
                Some(None) => Wave::Unknown,
                _ => Wave::Nothing,
            };
        };
        let wave = bank.waves.get(region.wave as usize);
        let recorded = match wave.and_then(|w| self.waves.get(w)) {
            Some(Wave::Ends(recorded)) => recorded,
            Some(other) => return *other,
            None => return Wave::Unknown,
        };
        let keys = f64::from(p.key) - f64::from(region.original_key.unwrap_or(60));
        let faster = f64::from(region.pitch.unwrap_or(1.0)) * (keys / 12.0).exp2();
        match recorded / faster {
            s if s.is_finite() => Wave::Ends(s),
            _ => Wave::Unknown,
        }
    }
}

/// A wave archive and where its waves lie.
type Table<'a> = (&'a [u8], Vec<(usize, usize)>);

impl<'a> Writer<'a> {
    pub fn new(b: &'a [u8]) -> Result<Writer<'a>, AudioError> {
        let a = csar::read(b)?;
        Ok(Writer {
            names: wave_names(&a, b),
            archives: HashMap::new(),
            a,
            b,
        })
    }

    /// The names of the archive's sequence sounds, then of its banks.
    pub fn names(&self) -> (Vec<String>, Vec<String>) {
        let sounds = self.a.sounds.iter().enumerate();
        (
            sounds
                .filter(|(_, s)| s.kind == SoundKind::Sequence)
                .map(|(n, s)| named(&s.name, "sound", n))
                .collect(),
            (self.a.banks.iter().enumerate())
                .map(|(n, x)| named(&x.name, "bank", n))
                .collect(),
        )
    }

    /// What a wave is called.
    fn label(&self, archive: u32, i: u32) -> String {
        match self.names.get(&(index(archive), i as usize)) {
            Some(name) => name.clone(),
            None => format!("WARC_{}/{i:03}", index(archive)),
        }
    }

    fn wave(&mut self, archive: u32, i: u32) -> Option<&'a [u8]> {
        let at = index(archive);
        let table = self.archives.entry(at).or_insert_with(|| {
            let file = self.a.wave_archives.get(at)?.file;
            let b = self.a.file(self.b, file)?;
            Some((b, cwar::waves(b).ok()?))
        });
        let (b, waves) = table.as_ref()?;
        let &(at, size) = waves.get(i as usize)?;
        b.get(at..at + size)
    }

    /// The banks a sound plays with, as far as they read.
    fn banks(&self, s: &Sound) -> Vec<Option<bank::Bank>> {
        let one = |id: &u32| {
            let file = self.a.banks.get(index(*id))?.file;
            bank::read(bytes(&self.a, self.b, file).ok()?).ok()
        };
        s.banks.iter().take(4).map(one).collect()
    }

    /// The sequence sound `name` with what it plays with.
    fn piece(&mut self, name: &str) -> Result<Piece, AudioError> {
        let sounds = self.a.sounds.iter().enumerate();
        let sound = sounds
            .filter(|(_, s)| s.kind == SoundKind::Sequence)
            .find(|(n, s)| named(&s.name, "sound", *n) == name)
            .map(|(_, s)| s.clone())
            .ok_or_else(|| AudioError::Audio(format!("no sequence sound called {name}")))?;
        let sequence = seq::read(bytes(&self.a, self.b, sound.file)?)?;
        let banks = self.banks(&sound);
        let mut waves = HashMap::new();
        for w in banks.iter().flatten().flat_map(|b| &b.waves) {
            waves.entry(*w).or_insert_with(|| {
                match self.wave(w.0, w.1).and_then(|b| cwav::read(b).ok()) {
                    Some(w) if w.looping => Wave::GoesOn,
                    Some(w) => Wave::Ends(f64::from(w.samples) / f64::from(w.rate)),
                    None => Wave::Unknown,
                }
            });
        }
        Ok(Piece {
            sound,
            sequence,
            banks,
            waves,
        })
    }

    /// The sequence sound `name` as MIDI; `set` as for [`file_as_midi`].
    pub fn midi(&mut self, name: &str, set: &[(u8, i16)]) -> Result<Written, AudioError> {
        let piece = self.piece(name)?;
        let lasts = &|p| piece.lasts(p);
        let song = midi::write(
            &piece.sequence,
            piece.sound.start.unwrap_or(0),
            &midi::Setup { name, lasts, set },
        )?;
        Ok(Written {
            file: format!("{}.mid", file_name(name)),
            bytes: song.bytes,
            notes: song.notes,
        })
    }

    /// The sequence sound `name` as the console plays it; `set` as for [`file_as_midi`], `stop`
    /// asked now and then whether to give up.
    pub fn heard(
        &mut self,
        name: &str,
        set: &[(u8, i16)],
        stop: &dyn Fn() -> bool,
    ) -> Result<Heard, AudioError> {
        let piece = self.piece(name)?;
        if piece.banks.iter().all(Option::is_none) {
            return Err(AudioError::Audio(
                "the archive does not have the instruments it plays with".into(),
            ));
        }
        let lasts = &|p| piece.lasts(p);
        let song = midi::run(
            &piece.sequence,
            piece.sound.start.unwrap_or(0),
            &midi::Setup { name, lasts, set },
        )?;
        if song.played == 0 {
            return Err(AudioError::Audio(match song.notes.first() {
                Some(why) => format!("it plays no note: {why}"),
                None => "it plays no note".into(),
            }));
        }
        let mut room = MAX_DECODED;
        let mut waves: HashMap<(u32, u32), Result<Arc<Pcm>, String>> = HashMap::new();
        let mut tone = |p: Played| {
            let (bank, region) = piece.region(p).ok_or(Lacks::Instrument)?;
            let at = bank.waves.get(region.wave as usize);
            let at = *at.ok_or_else(|| Lacks::Wave("its bank does not name one".into()))?;
            let wave = waves.entry(at).or_insert_with(|| {
                let label = self.label(at.0, at.1);
                let b = self.wave(at.0, at.1);
                let b = b.ok_or_else(|| format!("{label} is not in the archive"))?;
                let failed = |e: AudioError| format!("{label}: {e}");
                let samples = cwav::read(b).map_err(failed)?.samples as usize;
                room = (room.checked_sub(samples)).ok_or("more waves than any real song has")?;
                let (w, channels) = cwav::decode(b).map_err(failed)?;
                let looping = w.looping.then_some(w.loop_start as usize);
                Ok(Arc::new(Pcm::new(w.rate, &channels, looping)))
            });
            Ok(Tone {
                region: region.clone(),
                wave: wave.clone().map_err(Lacks::Wave)?,
            })
        };
        // some are at 0 there, and only the game turns them up
        let own = piece.sound.volume.unwrap_or(127);
        let mut heard = synth::play(
            &song.bytes,
            synth::Setup {
                tone: &mut tone,
                volume: if own == 0 { 127 } else { own },
                priority: piece.sound.voice,
                pan: piece.sound.pan,
                stop,
            },
        )?;
        if own == 0 {
            let note = "its volume in the archive is 0: here it plays at full volume";
            heard.notes.insert(0, note.into());
        }
        let mut notes = song.notes;
        if heard.faded {
            // nobody hears those go on
            notes.retain(|n| !n.contains(midi::GOES_ON));
        }
        heard.notes.splice(0..0, notes);
        Ok(heard)
    }

    /// The banks the sequence sound `name` plays with, as [`Writer::font`] takes them.
    pub fn banks_of(&self, name: &str) -> Vec<usize> {
        let sounds = self.a.sounds.iter().enumerate();
        sounds
            .filter(|(_, s)| s.kind == SoundKind::Sequence)
            .find(|(n, s)| named(&s.name, "sound", *n) == name)
            .map(|(_, s)| s.banks.iter().take(4).map(|&b| index(b)).collect())
            .unwrap_or_default()
    }

    /// The bank called `name`.
    pub fn bank(&self, name: &str) -> Option<usize> {
        let mut banks = self.a.banks.iter().enumerate();
        banks
            .find(|(n, x)| named(&x.name, "bank", *n) == name)
            .map(|b| b.0)
    }

    /// The SoundFont of `banks` (places in the archive), the first, second, … of a sound.
    pub fn font(&mut self, banks: &[usize]) -> Result<Written, AudioError> {
        let mut read = Vec::new();
        let mut names = Vec::new();
        for &n in banks {
            let x = self
                .a
                .banks
                .get(n)
                .ok_or_else(|| AudioError::Audio(format!("no bank {n}")))?;
            names.push(named(&x.name, "bank", n));
            read.push(bank::read(bytes(&self.a, self.b, x.file)?)?);
        }
        let name = names.join("+");
        let font = sf2::write(
            &name,
            &read.iter().collect::<Vec<_>>(),
            &mut |archive, i| {
                let label = self.label(archive, i);
                let b = self
                    .wave(archive, i)
                    .ok_or_else(|| format!("{label} is not in the archive"))?;
                let (w, channels) = cwav::decode(b).map_err(|e| format!("{label}: {e}"))?;
                Ok(sf2::Wave {
                    name: label,
                    rate: w.rate,
                    channels,
                    looping: w.looping.then_some(w.loop_start as usize),
                })
            },
        )?;
        Ok(Written {
            file: format!("{}.sf2", file_name(&name)),
            bytes: font.bytes,
            notes: font.notes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ArchiveSpec, csar_bytes, cwar_bytes, sample_sequence, tone};

    fn archive() -> Vec<u8> {
        archive_of(None)
    }

    fn archive_of(looping: Option<(usize, usize)>) -> Vec<u8> {
        let wave = crate::cwav::write(
            0x0201_0000,
            16_000,
            &[tone(300, 16_000, 200.0, 9000.0)],
            looping,
        )
        .unwrap();
        let warc = cwar_bytes(&[wave.clone(), wave]);
        csar_bytes(&ArchiveSpec {
            wave_archives: vec![warc.clone(), warc],
            extra_sounds: 0,
        })
    }

    #[test]
    fn a_sequence_sounds_like_its_wave() {
        let b = archive();
        let heard = Writer::new(&b)
            .unwrap()
            .heard("SE_SEQ", &[], &|| false)
            .unwrap();
        // two notes of 48 ticks at 120 beats a minute, the first at the key of the wave: 200 Hz,
        // as long as its 300 samples last
        assert!(heard.notes.is_empty(), "{:?}", heard.notes);
        let left = &heard.channels[0];
        let loud = |from: usize| left[from..from + 200].iter().any(|v| v.abs() > 500);
        let second = synth::RATE as usize / 2;
        assert!(loud(100) && !loud(second / 2) && loud(second + 400));
        let mut w = Writer::new(&b).unwrap();
        for wrong in ["BANK_A", "SE_WAVE", "none"] {
            assert!(w.heard(wrong, &[], &|| false).is_err());
        }
        assert!(matches!(
            w.heard("SE_SEQ", &[], &|| true),
            Err(AudioError::Cancelled)
        ));
    }

    #[test]
    fn a_note_that_has_faded_away_is_not_said_to_go_on() {
        let heard = |stream: &[u8]| {
            let mut b = archive_of(Some((0, 300)));
            let own = [
                0xE1, 0, 120, 0x81, 0, 60, 100, 48, 64, 90, 48, 0x89, 0, 0, 8,
            ];
            let at = b.windows(own.len()).position(|w| w == own).unwrap();
            b[at..at + own.len()].fill(0xFF);
            b[at..at + stream.len()].copy_from_slice(stream);
            let mut w = Writer::new(&b).unwrap();
            w.heard("SE_SEQ", &[], &|| false).unwrap()
        };
        // a note until its wave ends, which goes round
        let h = heard(&[0x81, 0, 60, 100, 0]);
        assert!(h.notes[0].contains("until the game stops it: here for 10 seconds"));
        assert!(h.channels[0].len() > 9 * synth::RATE as usize);
        // and one that falls to nothing by itself
        let h = heard(&[0x81, 0, 0xD1, 110, 0xD2, 0, 60, 100, 0]);
        assert!(h.notes.is_empty(), "{:?}", h.notes);
        assert!(h.faded && h.channels[0].len() < 3 * synth::RATE as usize);
    }

    #[test]
    fn waves_that_do_not_play_are_told_from_instruments_that_are_not_there() {
        let mut b = archive();
        for at in 0..b.len() - 4 {
            if &b[at..at + 4] == b"CWAV" {
                b[at..at + 4].copy_from_slice(b"none");
            }
        }
        let err = Writer::new(&b).unwrap().heard("SE_SEQ", &[], &|| false);
        let err = err.unwrap_err().to_string();
        assert!(err.contains("none of its waves plays ("), "{err}");
        assert!(!err.contains("no instrument"), "{err}");
    }

    #[test]
    fn a_sound_archive_lists_what_its_sequences_play_and_with_what() {
        let b = archive();
        let all = entries(&b).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].name, "SE_SEQ");
        assert_eq!(
            all[0].facts.as_deref(),
            Ok("1 track, 120 BPM, 5 commands, 2 notes")
        );
        assert!(all[1].bank);
        assert_eq!(all[1].facts.as_deref(), Ok("1 program, 1 region, 2 waves"));
        // the sound's own part, not the sequence's other sound
        let l = find(&b, "SE_SEQ").unwrap();
        assert_eq!(
            l.lines,
            [
                "SE_SEQ:",
                "  0003  tempo 120 BPM",
                "  0006  program 0",
                "  0008  note C4, velocity 100, 48 ticks",
                "  000B  note E4, velocity 90, 48 ticks",
                "  000E  jump to 0008",
            ]
        );
        let l = find(&b, "BANK_A").unwrap();
        assert_eq!(l.lines[0], "Program 0:");
        assert!(l.lines[1].starts_with("  all keys: BANK_A/000, original key C4"));
        assert!(find(&b, "SE_WAVE").is_err(), "a wave sound has no listing");
    }

    #[test]
    fn a_sequence_sound_is_written_as_midi_and_its_bank_as_a_soundfont() {
        let b = archive();
        let mut w = Writer::new(&b).unwrap();
        assert_eq!(
            w.names(),
            (vec!["SE_SEQ".to_string()], vec!["BANK_A".to_string()])
        );
        let song = w.midi("SE_SEQ", &[]).unwrap();
        assert_eq!(song.file, "SE_SEQ.mid");
        // the sound's own part, not the sequence's other sound
        let (_, events) = crate::testing::midi_events(&song.bytes);
        let on: Vec<(u64, u8)> = (events.iter())
            .filter(|e| e.2[0] == 0x90)
            .map(|e| (e.1, e.2[1]))
            .collect();
        assert_eq!(on, [(0, 60), (48, 64)]);
        let banks = w.banks_of("SE_SEQ");
        assert_eq!((banks.as_slice(), w.bank("BANK_A")), (&[0][..], Some(0)));
        let font = w.font(&banks).unwrap();
        assert_eq!((font.file.as_str(), font.notes.len()), ("BANK_A.sf2", 0));
        let zones = crate::testing::sf2_zones(&font.bytes);
        assert_eq!(zones.len(), 1);
        assert_eq!(
            (zones[0].sample.rate, zones[0].sample.pcm.len()),
            (16_000, 300)
        );
        assert_eq!(zones[0].sample.name, "BANK_A/000");
        assert!(w.midi("SE_WAVE", &[]).is_err() && w.font(&[7]).is_err());
    }

    #[test]
    fn a_loose_sequence_is_written_as_midi_and_a_loose_bank_is_not() {
        let song = file_as_midi(&sample_sequence(), "0012: a", &[]).unwrap();
        assert_eq!(song.file, "0012__a.mid");
        crate::testing::midi_events(&song.bytes);
        let bank = crate::testing::cbnk_bytes(&[(0, 0)]);
        assert!(file_as_midi(&bank, "x", &[]).is_err());
    }

    #[test]
    fn a_loose_sequence_lists_whole() {
        let l = of_file(&sample_sequence()).unwrap();
        assert_eq!(l.lines.len(), 10, "{:?}", l.lines);
        assert_eq!(l.lines[0], "SE_OTHER:");
        assert!(of_file(b"CSTM").is_err());
    }

    #[test]
    fn a_cut_archive_says_where_its_sequence_is() {
        let mut b = archive();
        // the sequence is the archive's last file
        let cut = b.windows(4).rposition(|w| w == b"CSEQ").unwrap();
        b.truncate(cut);
        let all = entries(&b).unwrap();
        assert_eq!(
            all[0].facts.as_ref().unwrap_err(),
            "it lies in a loose group file that is not there"
        );
        assert!(all[1].facts.is_ok());
    }

    #[test]
    fn an_archive_that_leads_to_one_sequence_over_and_over_is_listed_in_bounds() {
        // 16 KiB of one-byte commands
        let mut stream = vec![0xFB; (1 << 14) - 1];
        stream.push(0xFF);
        let sequence = crate::testing::cseq_bytes(&stream, &[]);
        // many files of the same bytes; many places in one of them
        for (files, first) in [(1000, true), (1, false)] {
            let b = crate::testing::crafted_archive(1000, files, &sequence);
            let all = entries(&b).unwrap();
            assert_eq!(all.len(), 1000);
            assert_eq!(all[0].facts.is_ok(), first, "{:?}", all[0].facts);
            let last = all[999].facts.as_ref().unwrap_err();
            assert!(last.contains("too often"), "{last}");
        }
        // a few places are fine
        let b = crate::testing::crafted_archive(20, 1, &sequence);
        assert!(entries(&b).unwrap().iter().all(|e| e.facts.is_ok()));
    }
}
