//! Opt-in: every sequence sound of the projects in `CITRUSTOOL_PROJECTS_DIR` (a folder of project
//! folders) becomes a MIDI file and every set of banks they play with a SoundFont, and both read
//! back. A walk keeps a cache in the project, so run it on a copy or an overlay, with `--release`.
//! Prints counts only. Skipped without the variable.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use citrustool_archive::members::{self, Step};
use citrustool_audio::AudioError;
use citrustool_audio::project::AudioProject;
use citrustool_audio::score::{Writer, Written, file_as_midi};
use citrustool_audio::testing::{midi_events, sf2_zones};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            files(&e.path(), out);
        } else if t.is_file() {
            out.push(e.path());
        }
    }
}

fn hash(b: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

/// What a file's notes say, without their numbers.
fn said(w: &Written, what: &str, counts: &mut BTreeMap<String, usize>) {
    if w.notes.is_empty() {
        *counts
            .entry(format!("{what} as the game plays"))
            .or_default() += 1;
    }
    for n in &w.notes {
        let n = n.split(", the first").next().unwrap();
        let n = n.split(", the sequence").next().unwrap();
        let n = n.split(" (variable").next().unwrap();
        let n: String = n.chars().filter(|c| !c.is_ascii_digit()).collect();
        let n = n.split(": W").next().unwrap();
        *counts.entry(format!("{what}: {n}")).or_default() += 1;
    }
}

fn song(w: Result<Written, AudioError>, counts: &mut BTreeMap<String, usize>) {
    let w = match w {
        Ok(w) => w,
        Err(e) => {
            *counts.entry(format!("song not written: {e}")).or_default() += 1;
            return;
        }
    };
    let (_, events) = midi_events(&w.bytes);
    let mut on = BTreeMap::new();
    let mut notes = 0;
    let end = events.iter().map(|e| e.1).max().unwrap();
    for (track, tick, m) in &events {
        let key = (*track, m.get(1).copied());
        match m[0] & 0xF0 {
            0x90 => {
                assert_eq!(on.insert(key, *tick), None, "a key twice at once");
                notes += 1;
            }
            0x80 => assert!(on.remove(&key).expect("a note that ends began") < *tick),
            _ => {}
        }
    }
    assert!(on.is_empty(), "every note ends");
    let looped = events.iter().any(|e| e.2.ends_with(b"loopEnd"));
    let kind = match (notes, looped) {
        (0, _) if w.notes.iter().any(|n| n.contains("decision")) => {
            "song without a note that asks for variables"
        }
        (0, _) => "song without a note",
        (_, true) => "song that starts over",
        (_, false) => "song that ends",
    };
    *counts.entry(kind.into()).or_default() += 1;
    let longest = counts
        .entry("the longest song in ticks".into())
        .or_default();
    *longest = (*longest).max(end as usize);
    said(&w, "song", counts);
}

#[test]
fn every_sequence_becomes_midi_and_every_bank_a_soundfont() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    let mut counts = BTreeMap::new();
    for game in std::fs::read_dir(&dir).unwrap().flatten() {
        let Ok(project) = AudioProject::open(&game.path()) else {
            continue;
        };
        let mut seen = HashSet::new();
        for f in project.files() {
            let Ok(b) = project.bytes(&f.path) else {
                continue;
            };
            if !b.starts_with(b"CSAR") || !seen.insert(hash(&b)) {
                continue;
            }
            *counts.entry("archives".into()).or_default() += 1;
            let mut w = Writer::new(&b).unwrap();
            let mut sets = BTreeSet::new();
            for name in w.names().0 {
                song(w.midi(&name, &[]), &mut counts);
                sets.insert(w.banks_of(&name));
            }
            for set in sets {
                match w.font(&set) {
                    Err(e) => {
                        let e = e.to_string();
                        let e = e.split(" (").next().unwrap();
                        *counts.entry(format!("font not written: {e}")).or_default() += 1;
                    }
                    Ok(font) => {
                        let zones = sf2_zones(&font.bytes);
                        *counts.entry("fonts".into()).or_default() += 1;
                        *counts.entry("zones".into()).or_default() += zones.len();
                        let most = counts.entry("the largest font".into()).or_default();
                        *most = (*most).max(font.bytes.len());
                        said(&font, "font", &mut counts);
                    }
                }
            }
        }
        // the sequences of Pokemon titles lie in an archive, without their banks
        let root = game.path();
        let mut all = Vec::new();
        files(&root.join("0000/romfs"), &mut all);
        for path in all {
            let file = path.strip_prefix(&root).unwrap().to_str().unwrap();
            let _ = members::walk(&root, file, &mut |m| {
                if !m.head.starts_with(b"CSEQ") {
                    return Step::Enter;
                }
                if !m.whole {
                    return Step::Whole;
                }
                if seen.insert(hash(m.head)) {
                    *counts.entry("sequences of their own".into()).or_default() += 1;
                    song(file_as_midi(m.head, "sequence", &[]), &mut counts);
                }
                Step::Skip
            });
        }
    }
    for (what, n) in &counts {
        eprintln!("0x00 {what}: {n}");
    }
}
