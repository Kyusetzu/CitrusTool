//! Every picture of every video of real titles decodes. Set `CITRUSTOOL_PROJECTS_DIR` to a folder
//! of unpacked projects; without it the test does nothing. With `CITRUSTOOL_FFMPEG=1` each
//! picture is also compared, byte by byte, with what an installed FFmpeg makes of it.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use citrustool_audio::moflex::{self, Kind};
use citrustool_video::mobiclip::Decoder;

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

#[test]
fn every_picture_decodes() {
    let Some(dir) = std::env::var_os("CITRUSTOOL_PROJECTS_DIR") else {
        return;
    };
    let compare = std::env::var_os("CITRUSTOOL_FFMPEG").is_some();
    let mut files = Vec::new();
    walk(Path::new(&dir), &mut files);
    let mut seen = HashSet::new();
    let mut problems = Vec::new();
    let (mut streams, mut pictures, mut keys, mut same) = (0, 0, 0, 0);
    let mut took = 0.0;
    for path in files {
        let mut head = Vec::new();
        let read = std::fs::File::open(&path).and_then(|f| f.take(16).read_to_end(&mut head));
        if read.is_err() || !moflex::is(&head) {
            continue;
        }
        let b = std::fs::read(&path).unwrap();
        let mut h = DefaultHasher::new();
        b.hash(&mut h);
        if !seen.insert(h.finish()) {
            continue;
        }
        let movie = moflex::read(&b).unwrap();
        let videos = (movie.streams.iter()).filter(|s| matches!(s.kind, Kind::Video { .. }));
        for (n, stream) in videos.enumerate() {
            let Kind::Video { width, height, .. } = stream.kind else {
                unreachable!()
            };
            streams += 1;
            let mut other = compare.then(|| {
                let mut run = Command::new("ffmpeg")
                    .args(["-v", "error", "-nostdin", "-i"])
                    .arg(&path)
                    .args(["-map", &format!("0:v:{n}"), "-fps_mode", "passthrough"])
                    .args(["-f", "rawvideo", "-pix_fmt", "yuv420p", "-"])
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                (run.stdout.take().unwrap(), run)
            });
            let mut decoder = Decoder::new(width.into(), height.into()).unwrap();
            let mut theirs = vec![0; usize::from(width) * usize::from(height) * 3 / 2];
            let mut wrong = None;
            for (i, frame) in stream.frames.iter().enumerate() {
                let start = Instant::now();
                let bytes = movie.frame(&b, frame);
                let picture = match decoder.picture(&bytes) {
                    Ok(p) => p,
                    Err(e) => {
                        problems.push(format!("{} picture {i}: {e}", path.display()));
                        break;
                    }
                };
                took += start.elapsed().as_secs_f64();
                pictures += 1;
                keys += usize::from(frame.key);
                if let Some((out, _)) = &mut other {
                    if out.read_exact(&mut theirs).is_err() {
                        problems.push(format!("{}: {i} pictures by FFmpeg", path.display()));
                        break;
                    }
                    let ours: Vec<u8> = (0..3)
                        .flat_map(|p| picture.rows(p))
                        .flatten()
                        .copied()
                        .collect();
                    if ours == theirs {
                        same += 1;
                    } else {
                        wrong.get_or_insert(i);
                    }
                }
            }
            if let Some(i) = wrong {
                problems.push(format!("{}: another picture {i}", path.display()));
            }
            if let Some((out, mut run)) = other {
                drop(out);
                run.wait().unwrap();
            }
        }
    }
    println!(
        "RESULT {} videos, {streams} streams, {pictures} pictures, {keys} key pictures, {same} the same by FFmpeg, {:.0} pictures a second, {} problems",
        seen.len(),
        f64::from(pictures) / took.max(1e-9),
        problems.len()
    );
    assert!(
        problems.is_empty(),
        "{:#?}",
        &problems[..problems.len().min(20)]
    );
}
