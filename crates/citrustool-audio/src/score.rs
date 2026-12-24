//! Listings of what sequences play and of the instruments they play with: a loose BCSEQ or
//! BCBNK, or a sequence sound or a bank of a sound archive.

use std::collections::{BTreeMap, HashMap};

use crate::csar::{self, Archive, SoundKind};
use crate::{AudioError, bank, seq};

/// A listing as front ends show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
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
        facts: b.facts(),
        lines: b.lines(&name),
    }
}

/// Why a sequence or a bank of the archive has no bytes.
pub fn missing(a: &Archive) -> AudioError {
    AudioError::Audio(if a.outside() > 0 {
        "it lies past the archive's end; the game keeps such files in loose group files beside \
         it, which are not read yet"
            .into()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ArchiveSpec, csar_bytes, cwar_bytes, sample_sequence, tone};

    fn archive() -> Vec<u8> {
        let wave = crate::cwav::write(
            0x0201_0000,
            16_000,
            &[tone(300, 16_000, 200.0, 9000.0)],
            None,
        )
        .unwrap();
        let warc = cwar_bytes(&[wave.clone(), wave]);
        csar_bytes(&ArchiveSpec {
            wave_archives: vec![warc.clone(), warc],
            extra_sounds: 0,
        })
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
            "it lies past the archive's end; the game keeps such files in loose group files \
             beside it, which are not read yet"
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
