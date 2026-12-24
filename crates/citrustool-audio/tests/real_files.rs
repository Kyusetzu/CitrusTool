//! Opt-in: every stream of the ACNL and Tomodachi Life projects in `CITRUSTOOL_CIA_DIR` decodes to
//! its sample count, and a re-encode of some of them keeps the sound and the stream's facts.
//! Skipped without the projects. Run with `--release`; it decodes about 660 MiB of audio.

use std::path::{Path, PathBuf};

use citrustool_audio::{cstm, golf};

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

/// Every stream of the projects in `CITRUSTOOL_PROJECTS_DIR` reads, but for those without a
/// block. One with regions is refused in words, one that says 127 samples more than it counts is
/// written as one that does not, and a moved loop is written down where the version keeps it.
#[test]
fn streams_of_other_games_read_and_write() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        return;
    };
    let mut projects: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    projects.sort();
    for project in projects {
        let mut files = Vec::new();
        walk(&project, &mut files);
        files.retain(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("bcstm"))
        });
        files.sort();
        let (mut read, mut empty, mut songs, mut loops) = (0, 0, 0, 0);
        let (mut tails, mut regions, mut written) = (0, 0, 0);
        for path in &files {
            let b = std::fs::read(path).unwrap();
            // a test of their own reads these
            if golf::is(&b) {
                continue;
            }
            let u32_at =
                |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
            let base = u32_at(&b, 0x18) as usize + 8;
            let si = base + u32_at(&b, base + 4) as usize;
            let (end, blocks) = (u32_at(&b, si + 12), u32_at(&b, si + 16));
            if blocks == 0 {
                assert!(cstm::read(&b).is_err());
                empty += 1;
                continue;
            }
            let s = cstm::read(&b).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            read += 1;
            // the songs of two games: IMA-ADPCM, whose decoder state at the loop start the stream
            // info keeps
            if s.codec == 3 {
                songs += 1;
                let (_, pcm) = cstm::decode(&b).unwrap();
                for (c, pcm) in pcm.iter().enumerate() {
                    assert_eq!(pcm.len(), s.samples as usize);
                    assert!(pcm.iter().all(|&v| v > i16::MIN && v < i16::MAX));
                    let state = u32_at(&b, si + 0x28 + 4 * c) as u16 as i16;
                    if s.looping && s.loop_start > 0 {
                        let before = pcm[s.loop_start as usize - 1];
                        assert_eq!(before, state, "{} channel {c}", path.display());
                        loops += 1;
                    }
                }
                // its own audio gives its own file again
                let looped = s.looping.then_some(s.loop_start);
                assert!(
                    cstm::write(&b, &pcm, looped).unwrap() == b,
                    "{}",
                    path.display()
                );
                continue;
            }
            let counted = (blocks - 1) * u32_at(&b, si + 24) + u32_at(&b, si + 32);
            let tail = counted != end;
            assert!(counted <= s.samples && s.samples <= end);
            tails += usize::from(tail);
            let marks = b[si + 3] > 0;
            regions += usize::from(marks);
            // the first of each kind is written, and a few more
            let few = if tail { tails } else { read - tails } % 200 == 1;
            if !(few || marks) || s.codec != 2 {
                continue;
            }
            let (_, pcm) = cstm::decode(&b).unwrap();
            let keep = vec![true; s.channels];
            let looped = s.looping.then_some(s.loop_start);
            let again = cstm::write_keeping(&b, &pcm, looped, &keep);
            if marks {
                assert!(again.unwrap_err().to_string().contains("regions"));
                continue;
            }
            let again = again.unwrap();
            let (t, back) = cstm::decode(&again).unwrap();
            assert_eq!((&t, &back), (&s, &pcm), "{}", path.display());
            written += 1;
            // the loop as it was before it was moved, in the versions that keep it
            if s.version < 0x0203_0000 {
                continue;
            }
            let was = |b: &[u8]| (u32_at(b, si + 0x44), u32_at(b, si + 0x48));
            assert_eq!(was(&again), was(&b), "{}", path.display());
            let from = s.samples / 3 + 1;
            let moved = cstm::write(&b, &pcm, Some(from)).unwrap();
            assert_eq!(was(&moved), (from, s.samples), "{}", path.display());
            // the tables behind the stream info stay as they are
            assert_eq!(cstm::read(&moved).unwrap().tracks, s.tracks);
        }
        println!(
            "{}: {} streams, {read} read, {empty} without a block, {songs} in IMA-ADPCM ({loops} loop \
             states right), {tails} with a tail, {regions} with regions, {written} written again",
            project.file_name().unwrap().to_string_lossy(),
            files.len()
        );
    }
}

/// Mario Golf: World Tour: every stream is taken out of the game's form and put back byte for
/// byte, plays without a clipped sample (the songs), and takes its own audio: every file comes out
/// as it was.
#[test]
fn the_streams_of_mario_golf_read_and_write() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        return;
    };
    let mut files = Vec::new();
    walk(Path::new(&dir), &mut files);
    files.retain(|p| p.extension().is_some_and(|e| e == "bcstm"));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut n = [0usize; 5];
        while let Some(path) = files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            let b = std::fs::read(path).unwrap();
            if !golf::is(&b) {
                continue;
            }
            let at = path.display();
            let plain = golf::plain(&b).unwrap_or_else(|e| panic!("{at}: {e}"));
            assert!(golf::wrapped(&plain).unwrap() == b, "{at}");
            let (s, pcm) = cstm::decode(&b).unwrap_or_else(|e| panic!("{at}: {e}"));
            assert!(pcm.iter().all(|c| c.len() == s.samples as usize));
            let clipped = |c: &Vec<i16>| c.iter().any(|&v| v == i16::MIN || v == i16::MAX);
            let looped = s.looping.then_some(s.loop_start);
            n[0] += 1;
            if s.codec == 3 {
                n[1] += 1;
                assert!(!pcm.iter().any(clipped), "{at}");
                assert!(cstm::write(&b, &pcm, looped).unwrap() == b, "{at}");
                continue;
            }
            n[2] += usize::from(s.looping);
            n[3] += usize::from(pcm.iter().any(clipped));
            // its own coded samples, in a file of the same form
            let again = cstm::write_keeping(&b, &pcm, looped, &vec![true; s.channels]).unwrap();
            assert!(again == b, "{at}");
            n[4] += 1;
        }
        n
    };
    let n = std::thread::scope(|s| {
        let threads: Vec<_> = (0..4).map(|_| s.spawn(work)).collect();
        threads.into_iter().fold([0; 5], |mut sum, t| {
            for (a, b) in sum.iter_mut().zip(t.join().unwrap()) {
                *a += b;
            }
            sum
        })
    });
    println!(
        "{} streams, {} songs and {} short ones ({} loop, {} clip): each gives its own file again",
        n[0], n[1], n[4], n[2], n[3]
    );
}
