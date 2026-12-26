//! Every video of real titles reads and its sound decodes. Set `CITRUSTOOL_PROJECTS_DIR` to a
//! folder of unpacked projects; without it the test does nothing.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};

use citrustool_audio::moflex::{self, Codec, Kind};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// With `CITRUSTOOL_FFMPEG=1`: how far below the sound its difference from FFmpeg's lies, in
/// decibels. FFmpeg decodes FastAudio in fractions, the games in whole numbers.
fn far_from_ffmpeg(path: &Path, pcm: &[Vec<i16>]) -> Option<f64> {
    std::env::var_os("CITRUSTOOL_FFMPEG")?;
    let run = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-f", "f32le", "-"])
        .output()
        .unwrap();
    let (mut signal, mut noise) = (0.0, 0.0);
    let theirs = run.stdout.chunks_exact(4);
    assert_eq!(theirs.len(), pcm.len() * pcm[0].len());
    for (i, v) in theirs.enumerate() {
        let theirs = f64::from(f32::from_le_bytes(v.try_into().unwrap()));
        let ours = f64::from(pcm[i % pcm.len()][i / pcm.len()]) / 32_768.0;
        signal += ours * ours;
        noise += (theirs.clamp(-1.0, 1.0) - ours).powi(2);
    }
    Some(10.0 * (signal / noise.max(1e-12)).log10())
}

#[test]
fn every_video_reads() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        return;
    };
    let mut files = Vec::new();
    walk(Path::new(&dir), &mut files);
    let mut seen = HashSet::new();
    let mut problems = Vec::new();
    let (mut videos, mut unnamed, mut pictures, mut packets, mut other) = (0, 0, 0, 0, 0);
    let (mut ima, mut fast, mut right, mut all, mut samples) = (0, 0, 0, 0, 0);
    for path in files {
        let mut head = Vec::new();
        let read = std::fs::File::open(&path).and_then(|f| f.take(16).read_to_end(&mut head));
        let named = path.extension().is_some_and(|e| e == "moflex");
        if read.is_err() || !moflex::is(&head) {
            if named {
                problems.push(format!("{}: not known by its start", path.display()));
            }
            continue;
        }
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        let mut h = DefaultHasher::new();
        b.hash(&mut h);
        if !seen.insert(h.finish()) {
            continue;
        }
        let mut wrong = |why: String| problems.push(format!("{}: {why}", path.display()));
        let movie = match moflex::read(&b) {
            Ok(m) => m,
            Err(e) => {
                wrong(e.to_string());
                continue;
            }
        };
        println!(
            "DISTINCT {:016x} {} | {} | {}",
            h.finish(),
            path.file_name().unwrap().to_string_lossy(),
            movie.pictures().join(" / "),
            movie
                .sounds()
                .map(moflex::Stream::facts)
                .collect::<Vec<_>>()
                .join(" / ")
        );
        videos += 1;
        // Mario Sports Superstars calls its videos fs1.dat and so on
        unnamed += usize::from(!named);
        pictures += movie.pictures().len();
        packets += movie.sizes.packets;
        other += movie.sizes.other;
        if movie.sizes.payload + movie.sizes.other != b.len() {
            wrong("bytes left over".into());
        }
        for s in movie.sounds() {
            let Kind::Sound {
                codec,
                rate,
                channels,
            } = s.kind
            else {
                unreachable!()
            };
            // the sound's own times say how many samples each frame holds
            for w in s.frames.windows(2) {
                let n = match codec {
                    Codec::Ima => (w[0].size - 4 * channels) / channels * 2,
                    _ => w[0].size / (40 * channels) * 256,
                };
                let us = n as f64 * 1e6 / f64::from(rate);
                if ((w[1].time - w[0].time) as f64 - us).abs() > 2.0 {
                    wrong(format!(
                        "a step of {} for {n} samples",
                        w[1].time - w[0].time
                    ));
                    break;
                }
            }
            let pcm = movie.decode(&b, s).unwrap();
            assert!(pcm.iter().all(|c| c.len() == s.samples()));
            samples += s.samples();
            if codec == Codec::Ima {
                ima += 1;
                let (r, a) = moflex::states_that_hold(&b, &movie, s);
                (right, all) = (right + r, all + a);
            } else {
                fast += 1;
                if let Some(far) = far_from_ffmpeg(&path, &pcm) {
                    println!("FAR {far:.1} dB below {}", path.display());
                    if far < 20.0 {
                        wrong(format!("other sound than FFmpeg's, {far:.1} dB"));
                    }
                }
            }
        }
    }
    println!(
        "RESULT {videos} videos ({unnamed} under other names), {pictures} picture streams, {packets} packets, {other} other bytes, {ima} IMA (states {right} of {all}), {fast} FastAudio, {samples} samples, {} problems",
        problems.len()
    );
    assert_eq!(right, all);
    assert!(
        problems.is_empty(),
        "{:#?}",
        &problems[..problems.len().min(20)]
    );
}
