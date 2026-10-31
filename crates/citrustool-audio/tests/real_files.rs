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
