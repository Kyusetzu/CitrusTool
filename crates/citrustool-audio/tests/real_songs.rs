//! Opt-in: every sequence sound of the projects in `CITRUSTOOL_PROJECTS_DIR` (a folder of project
//! folders) plays with its instruments. A walk keeps a cache in the project, so run it on a copy
//! or an overlay, with `--release`. Prints counts only. Skipped without the variable.

use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Instant;

use citrustool_audio::project::AudioProject;
use citrustool_audio::score::Writer;
use citrustool_audio::synth::RATE;

fn hash(b: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

/// Whether going round makes a step larger than what is around it.
fn rough(channel: &[i16], from: usize, to: usize) -> bool {
    let step = |a: i16, b: i16| (i32::from(a) - i32::from(b)).abs();
    let around = |at: usize| {
        let part = &channel[at.saturating_sub(400)..(at + 400).min(channel.len())];
        part.windows(2).map(|w| step(w[0], w[1])).max().unwrap_or(0)
    };
    step(channel[to - 1], channel[from]) > 2 * around(from).max(around(to - 1)) + 200
}

#[test]
fn every_sequence_plays() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        eprintln!("no CITRUSTOOL_PROJECTS_DIR; skipped");
        return;
    };
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut slowest = (0.0, 0);
    let mut seconds = 0;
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
            let mut w = Writer::new(&b).unwrap();
            for name in w.names().0 {
                let mut count = |what: String| *counts.entry(what).or_default() += 1;
                let start = Instant::now();
                let song = match w.heard(&name, &[], &|| false) {
                    Ok(song) => song,
                    Err(e) => {
                        let e = e.to_string();
                        let e: String = e.chars().filter(|c| !c.is_ascii_digit()).collect();
                        count(format!("not played: {}", e.split(" (").next().unwrap()));
                        continue;
                    }
                };
                let took = start.elapsed().as_secs_f64();
                let len = song.channels[0].len();
                assert_eq!(song.channels[1].len(), len);
                seconds += len / RATE as usize;
                if took > slowest.0 {
                    slowest = (took, len / RATE as usize);
                }
                let loud = |v: &i16| v.unsigned_abs() > 32_000;
                if song.channels.iter().flatten().all(|v| *v == 0) {
                    eprintln!("silent: {} {name}: {:?}", f.path, song.notes);
                }
                let peak = song
                    .channels
                    .iter()
                    .flatten()
                    .map(|v| v.unsigned_abs())
                    .max();
                count(match (song.looped, peak.unwrap_or(0)) {
                    (_, 0) => "silent".into(),
                    (Some(_), _) => "songs that go round".into(),
                    (None, _) => "songs that end".into(),
                });
                if song.channels.iter().flatten().filter(|v| loud(v)).count() * 1000 > 2 * len {
                    count("too loud for its samples at times".into());
                }
                if let Some((from, to)) = song.looped {
                    assert!(from < to && to == len);
                    if song.channels.iter().any(|c| rough(c, from, to)) {
                        count("a step where it goes round".into());
                    }
                }
                for n in &song.notes {
                    let n: String = n.chars().filter(|c| !c.is_ascii_digit()).collect();
                    let n = n.split(" (variable").next().unwrap();
                    let n = n.split(", the sequence").next().unwrap();
                    count(format!("note: {n}"));
                }
            }
        }
    }
    for (what, n) in &counts {
        eprintln!("0x00 {what}: {n}");
    }
    eprintln!("0x00 seconds played: {seconds}");
    eprintln!("0x00 slowest: {:.1} s for {} s", slowest.0, slowest.1);
}
