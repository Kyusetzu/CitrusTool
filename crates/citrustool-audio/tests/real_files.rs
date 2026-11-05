//! Opt-in: every stream of the ACNL and Tomodachi Life projects in `CITRUSTOOL_CIA_DIR` decodes to
//! its sample count, and a re-encode of some of them keeps the sound and the stream's facts.
//! Skipped without the projects. Run with `--release`; it decodes about 660 MiB of audio.

use std::path::{Path, PathBuf};

use citrustool_audio::cstm;

const GAMES: [&str; 2] = [
    "Animal Crossing - New Leaf - Welcome Amiibo v5.0.0/0000/romfs",
    "Tomodachi Life v2.3.0/0000/romfs",
];

fn romfs() -> Vec<PathBuf> {
    let Some(dir) = std::env::var_os("CITRUSTOOL_CIA_DIR") else {
        return Vec::new();
    };
    GAMES
        .iter()
        .map(|g| Path::new(&dir).join(g))
        .filter(|p| p.is_dir())
        .collect()
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn snr(a: &[i16], b: &[i16]) -> f64 {
    let s: f64 = a.iter().map(|&v| f64::from(v).powi(2)).sum();
    let n: f64 = a
        .iter()
        .zip(b)
        .map(|(&x, &y)| (f64::from(x) - f64::from(y)).powi(2))
        .sum();
    10.0 * (s / n.max(1.0)).log10()
}

#[test]
fn every_stream_decodes_and_a_re_encode_sounds_the_same() {
    for romfs in romfs() {
        let mut files = Vec::new();
        walk(&romfs, &mut files);
        files.retain(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("bcstm"))
        });
        files.sort();
        assert!(!files.is_empty(), "{}", romfs.display());
        let mut worst = f64::MAX;
        for (i, path) in files.iter().enumerate() {
            let bytes = std::fs::read(path).unwrap();
            let (s, pcm) =
                cstm::decode(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert!(pcm.iter().all(|c| c.len() == s.samples as usize));
            if i % 40 != 0 {
                continue;
            }
            let loop_start = s.looping.then_some(s.loop_start);
            let again = cstm::write(&bytes, &pcm, loop_start).unwrap();
            let (t, back) = cstm::decode(&again).unwrap();
            assert_eq!(
                (
                    t.version,
                    t.rate,
                    t.channels,
                    &t.tracks,
                    t.looping,
                    t.loop_start,
                    t.samples
                ),
                (
                    s.version,
                    s.rate,
                    s.channels,
                    &s.tracks,
                    s.looping,
                    s.loop_start,
                    s.samples
                ),
                "{}",
                path.display()
            );
            for (a, b) in pcm.iter().zip(&back) {
                worst = worst.min(snr(a, b));
            }
        }
        eprintln!(
            "{}: {} streams, worst re-encode SNR {worst:.1} dB",
            romfs.display(),
            files.len()
        );
        // a second ADPCM generation: bright material reaches about 29 dB, most 35–40 dB
        assert!(worst > 25.0, "worst SNR {worst:.1}");
    }
}

#[test]
fn every_archive_wave_decodes_and_a_replace_keeps_every_other_file() {
    use citrustool_audio::{csar, cwar, cwav};
    use std::collections::HashMap;
    for romfs in romfs() {
        let mut files = Vec::new();
        walk(&romfs, &mut files);
        files.retain(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("bcsar"))
        });
        assert_eq!(files.len(), 1, "{}", romfs.display());
        let b = std::fs::read(&files[0]).unwrap();
        let a = csar::read(&b).unwrap();
        let waves = a.waves(&b).unwrap();
        let named = waves
            .iter()
            .filter(|w| !w.name.starts_with("WARC_"))
            .count();
        let mut decoded = 0;
        for warc in &a.wave_archives {
            let Some(bytes) = a.file(&b, warc.file) else {
                continue;
            };
            for (at, size) in cwar::waves(bytes).unwrap() {
                let (w, pcm) = cwav::decode(&bytes[at..at + size]).unwrap();
                assert!(pcm.iter().all(|c| c.len() == w.samples as usize));
                decoded += 1;
            }
        }
        assert_eq!(decoded, waves.len());
        eprintln!(
            "{}: {} sounds, {} waves ({} named by a user), {} streams named",
            romfs.display(),
            a.sounds.len(),
            waves.len(),
            named,
            a.streams().len()
        );
        // replace the first wave of the first wave archive inside a group, else the first one
        let target = a
            .wave_archives
            .iter()
            .find(|w| a.groups.iter().any(|g| g.embeds(w.file)))
            .unwrap_or(&a.wave_archives[0])
            .file;
        let old = a.file(&b, target).unwrap().to_vec();
        let new_wave = cwav::write(0x0201_0000, 32_728, &[vec![1000; 20_000]], None).unwrap();
        let new = cwar::replace(&old, &[(0, new_wave)]).unwrap();
        let out = csar::replace(&b, &a, &HashMap::from([(target, new.clone())])).unwrap();
        let back = csar::read(&out).unwrap();
        assert_eq!(back.file(&out, target).unwrap(), &new[..]);
        for id in 0..a.files.len() as u32 {
            if id != target && !a.groups.iter().any(|g| g.file == id && g.embeds(target)) {
                assert_eq!(back.file(&out, id), a.file(&b, id), "file {id}");
            }
        }
        assert_eq!(back.waves(&out).unwrap().len(), waves.len());
    }
}

#[test]
fn replacing_one_track_keeps_every_other_channel_of_every_stream() {
    let mut checked = 0;
    for romfs in romfs() {
        let mut files = Vec::new();
        walk(&romfs, &mut files);
        files.retain(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("bcstm"))
        });
        for path in files {
            let bytes = std::fs::read(&path).unwrap();
            let (s, pcm) = cstm::decode(&bytes).unwrap();
            let tracks = cstm::tracks(&s);
            if tracks.len() < 2 {
                continue;
            }
            let last = tracks.last().unwrap();
            let mut new = pcm.clone();
            let mut keep = vec![true; s.channels];
            for &c in &last.channels {
                new[usize::from(c)] = vec![0; s.samples as usize];
                keep[usize::from(c)] = false;
            }
            let loop_start = s.looping.then_some(s.loop_start);
            let out = cstm::write_keeping(&bytes, &new, loop_start, &keep).unwrap();
            let (t, back) = cstm::decode(&out).unwrap();
            assert_eq!(
                (t.samples, t.looping, t.loop_start),
                (s.samples, s.looping, s.loop_start)
            );
            for c in 0..s.channels {
                if keep[c] {
                    assert_eq!(back[c], pcm[c], "{} channel {c}", path.display());
                } else {
                    assert!(back[c].iter().all(|&v| v == 0));
                }
            }
            checked += 1;
        }
    }
    eprintln!("{checked} streams with several tracks checked");
}
