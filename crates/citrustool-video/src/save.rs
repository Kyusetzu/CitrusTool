//! Writing a video for other programs: one file they play, or its pictures and its sound.

use std::io;
use std::path::Path;
use std::sync::Arc;

use citrus_core::output::{
    Cancel, DirWriter, OutputError, Replaceable, WriteOptions, write_file_atomic,
    write_file_atomic_seek,
};
use citrustool_audio::wav;

use crate::VideoError;
use crate::avi::{Shape, Writer};
use crate::film::{Film, Look, Projector, Sound};
use crate::jpeg::Encoder;
use crate::picture::Picture;

/// The quality of the pictures in an AVI, from 1 to 100: hard to tell from the original.
const QUALITY: u32 = 92;
/// Pictures decoded at a time for each processor.
const AHEAD: usize = 4;

/// How a save goes: called with the pictures done and all of them.
pub type Progress<'a> = &'a (dyn Fn(usize, usize) + Sync);

/// Calls `done` with every moment's picture packed by `pack`, in their order. Several are packed
/// at the same time.
fn packed<T: Send>(
    film: &Arc<Film>,
    look: Look,
    (progress, cancel): (Progress, &Cancel),
    pack: impl Fn(&Picture) -> Result<T, VideoError> + Sync,
    mut done: impl FnMut(usize, T) -> Result<(), VideoError>,
) -> Result<(), VideoError> {
    let mut projector = Projector::new(film.clone());
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let count = film.moments();
    let mut at = 0;
    while at < count {
        if cancel.is_cancelled() {
            return Err(VideoError::Cancelled);
        }
        let end = (at + threads * AHEAD).min(count);
        let pictures = (at..end)
            .map(|i| projector.picture(i, look))
            .collect::<Result<Vec<_>, _>>()?;
        let share = pictures.len().div_ceil(threads);
        let pack = &pack;
        let results: Vec<Result<T, VideoError>> = std::thread::scope(|scope| {
            let runs: Vec<_> = (pictures.chunks(share))
                .map(|part| scope.spawn(move || part.iter().map(pack).collect::<Vec<_>>()))
                .collect();
            (runs.into_iter())
                .flat_map(|r| r.join().expect("packing does not panic"))
                .collect()
        });
        for (i, result) in results.into_iter().enumerate() {
            done(at + i, result?)?;
        }
        at = end;
        progress(at, count);
    }
    Ok(())
}

/// Turns an error of the crate into one of a write and back, so that nothing half done stays.
fn through(
    write: impl FnOnce(&mut Option<VideoError>) -> Result<(), OutputError>,
) -> Result<(), VideoError> {
    let mut why = None;
    let result = write(&mut why);
    match why {
        Some(e) => Err(e),
        None => Ok(result?),
    }
}

/// Saves the video as an AVI file at `target`: JPEG pictures and plain samples.
pub fn avi(
    film: &Arc<Film>,
    look: Look,
    target: &Path,
    force: bool,
    run: (Progress, &Cancel),
) -> Result<(), VideoError> {
    let sound = film.sound()?;
    let (width, height) = film.size(look);
    let count = film.moments();
    let options = WriteOptions {
        force,
        ..WriteOptions::default()
    };
    through(|why| {
        write_file_atomic_seek(target, &[], options, |out| {
            let mut all = || -> Result<(), VideoError> {
                let fail = |source| VideoError::Io {
                    path: target.to_path_buf(),
                    source,
                };
                let samples = |s: &Sound| s.channels.first().map_or(0, Vec::len);
                let shape = Shape {
                    width,
                    height,
                    step: film.step(),
                    pictures: count,
                    sound: (sound.as_ref()).map(|s| (s.rate, s.channels.len(), samples(s))),
                };
                let mut writer = Writer::new(out, shape).map_err(fail)?;
                let encoder = Encoder::new(QUALITY);
                let pack = |p: &Picture| Ok(encoder.encode(p));
                let mut sent = 0;
                packed(film, look, run, pack, |i, jpeg| {
                    writer.picture(&jpeg).map_err(fail)?;
                    if let Some(sound) = &sound {
                        // the sound up to the next picture, or all of it after the last
                        let all = samples(sound);
                        let until = match i + 1 == count {
                            true => all,
                            false => (film.seconds(i + 1) * f64::from(sound.rate)) as usize,
                        };
                        let until = until.clamp(sent, all);
                        let part: Vec<u8> = (sent..until)
                            .flat_map(|s| sound.channels.iter().map(move |c| c[s]))
                            .flat_map(i16::to_le_bytes)
                            .collect();
                        sent = until;
                        writer.samples(&part).map_err(fail)?;
                    }
                    Ok(())
                })?;
                writer.finish().map_err(fail)
            };
            all().map_err(|e| {
                *why = Some(e);
                io::Error::other("the video was not written")
            })
        })
    })
}

/// Saves one moment as a PNG file at `target`.
pub fn still(
    film: &Arc<Film>,
    look: Look,
    moment: usize,
    target: &Path,
    force: bool,
) -> Result<(), VideoError> {
    let png = Projector::new(film.clone()).picture(moment, look)?.png()?;
    let options = WriteOptions {
        force,
        ..WriteOptions::default()
    };
    write_file_atomic(target, &[], options, |out| out.write_all(&png))?;
    Ok(())
}

/// Saves the sound as a WAV file at `target`.
pub fn sound(film: &Film, target: &Path, force: bool) -> Result<(), VideoError> {
    let sound = film.sound()?.ok_or(VideoError::NoSound)?;
    let options = WriteOptions {
        force,
        ..WriteOptions::default()
    };
    let wav = wav::write(sound.rate, &sound.channels, None);
    write_file_atomic(target, &[], options, |out| out.write_all(&wav))?;
    Ok(())
}

/// What [`pictures`] may replace: only what it wrote itself.
const PICTURES: Replaceable = Replaceable {
    what: "an earlier save of pictures",
    is: |target| {
        let ours = |entry: io::Result<std::fs::DirEntry>| {
            entry.is_ok_and(|entry| {
                let name = entry.file_name();
                let name = name.to_str().unwrap_or_default();
                let number = (name.strip_prefix("picture_")).and_then(|n| n.strip_suffix(".png"));
                let number = number.is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
                (number || name == "sound.wav") && entry.file_type().is_ok_and(|t| t.is_file())
            })
        };
        let own = std::fs::symlink_metadata(target).is_ok_and(|m| m.is_dir());
        own && std::fs::read_dir(target).is_ok_and(|mut entries| entries.all(ours))
    },
};

/// Saves every picture as `picture_00001.png` and so on into the new folder `target`, with the
/// sound beside them as `sound.wav`. With `force` an earlier such folder is replaced, no other.
/// Returns how many pictures a second they are.
pub fn pictures(
    film: &Arc<Film>,
    look: Look,
    target: &Path,
    force: bool,
    run: (Progress, &Cancel),
) -> Result<f64, VideoError> {
    // a sound that cannot be read is told before all the work
    let sound = film.sound()?;
    let folder = DirWriter::create_replacing(target, &[], force, &PICTURES)?;
    packed(film, look, run, Picture::png, |i, png| {
        let name = format!("picture_{:05}.png", i + 1);
        Ok(folder.write_file(Path::new(&name), |out| out.write_all(&png))?)
    })?;
    if let Some(sound) = sound {
        let wav = wav::write(sound.rate, &sound.channels, None);
        folder.write_file(Path::new("sound.wav"), |out| out.write_all(&wav))?;
    }
    folder.commit()?;
    Ok(1e6 / film.step())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film::Eye;
    use crate::testing::film_bytes;

    fn film(eyes: bool, sound: bool) -> Arc<Film> {
        Arc::new(Film::read(film_bytes(eyes, sound)).unwrap())
    }

    const QUIET: Progress = &|_, _| {};

    /// The chunks of an AVI's list at `at`: name, place, size.
    fn chunks(b: &[u8], mut at: usize, end: usize) -> Vec<(String, usize, usize)> {
        let mut out = Vec::new();
        while at < end {
            let size = u32::from_le_bytes(b[at + 4..at + 8].try_into().unwrap()) as usize;
            out.push((String::from_utf8_lossy(&b[at..at + 4]).into(), at + 8, size));
            at += 8 + size.next_multiple_of(2);
        }
        assert_eq!(at, end);
        out
    }

    #[test]
    fn an_avi_holds_every_picture_and_all_the_sound() {
        let dir = tempfile::tempdir().unwrap();
        let film = film(true, true);
        let target = dir.path().join("a.avi");
        let look = Look {
            screen: None,
            eye: Eye::Both,
        };
        let cancel = Cancel::default();
        avi(&film, look, &target, false, (QUIET, &cancel)).unwrap();
        let b = std::fs::read(&target).unwrap();
        let word = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        assert_eq!(word(4) as usize, b.len() - 8);
        let top = chunks(&b, 12, b.len());
        let names: Vec<&str> = top.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, ["LIST", "LIST", "idx1"]);
        let (_, movi, size) = &top[1];
        let parts = chunks(&b, movi + 4, movi + size);
        let pictures: Vec<_> = parts.iter().filter(|p| p.0 == "00dc").collect();
        assert_eq!(pictures.len(), 10);
        assert!(pictures.iter().all(|p| b[p.1..].starts_with(&[0xFF, 0xD8])));
        let sound: usize = parts.iter().filter(|p| p.0 == "01wb").map(|p| p.2).sum();
        assert_eq!(sound, 10_240 * 4);
        // the index names each of them where it is
        let (_, index, size) = top[2];
        assert_eq!(size / 16, parts.len());
        for (i, part) in parts.iter().enumerate() {
            let at = index + 16 * i;
            assert_eq!(&b[at..at + 4], part.0.as_bytes());
            assert_eq!(word(at + 8) as usize + movi + 8, part.1);
            assert_eq!(word(at + 12) as usize, part.2);
        }
        // width, height and the number of pictures
        let head = top[0].1 + 12;
        assert_eq!(
            (word(head + 16), word(head + 32), word(head + 36)),
            (10, 128, 48)
        );
        // it is not written over, and a cancelled one leaves nothing
        assert!(avi(&film, look, &target, false, (QUIET, &cancel)).is_err());
        cancel.cancel();
        let other = dir.path().join("b.avi");
        let err = avi(&film, look, &other, false, (QUIET, &cancel)).unwrap_err();
        assert!(matches!(err, VideoError::Cancelled));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn only_an_earlier_save_of_pictures_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let film = film(false, true);
        let out = dir.path().join("pictures");
        let save = |force| {
            let run: (Progress, &Cancel) = (QUIET, &Cancel::default());
            pictures(&film, Look::default(), &out, force, run).map_err(|e| e.to_string())
        };
        save(false).unwrap();
        std::fs::write(out.join("picture_00011.png"), b"of a longer video").unwrap();
        assert!(save(false).is_err());
        save(true).unwrap();
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 11);
        // a project, or a file of the user's beside the pictures
        for (name, there) in [("citrus.toml", 1), ("picture_1.txt", 12)] {
            if there == 1 {
                std::fs::remove_dir_all(&out).unwrap();
                std::fs::create_dir(&out).unwrap();
            } else {
                std::fs::remove_dir_all(&out).unwrap();
                save(false).unwrap();
            }
            std::fs::write(out.join(name), b"mine").unwrap();
            let err = save(true).unwrap_err();
            assert!(err.contains("not an earlier save of pictures"), "{err}");
            assert_eq!(std::fs::read_dir(&out).unwrap().count(), there);
        }
    }

    #[test]
    fn a_sound_that_cannot_be_read_is_told_before_the_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = citrustool_audio::testing::moflex_with(Some(7));
        let film = Arc::new(Film::read(bytes).unwrap());
        let seen = std::sync::atomic::AtomicBool::new(false);
        let progress = |_, _| seen.store(true, std::sync::atomic::Ordering::Relaxed);
        let run: (Progress, &Cancel) = (&progress, &Cancel::default());
        let err = pictures(&film, Look::default(), &dir.path().join("a"), false, run).unwrap_err();
        assert!(err.to_string().contains("an unknown codec"), "{err}");
        assert!(!seen.into_inner());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_pictures_go_into_a_folder_with_the_sound() {
        let dir = tempfile::tempdir().unwrap();
        let film = film(false, true);
        let out = dir.path().join("pictures");
        let done = std::sync::Mutex::new((0, 0));
        let progress = |a, b| *done.lock().unwrap() = (a, b);
        let run: (Progress, &Cancel) = (&progress, &Cancel::default());
        let rate = pictures(&film, Look::default(), &out, false, run).unwrap();
        assert!((rate - 29.94).abs() < 0.01);
        assert_eq!(*done.lock().unwrap(), (10, 10));
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 11);
        let sound_file = std::fs::read(out.join("sound.wav")).unwrap();
        assert!(sound_file.starts_with(b"RIFF"));
        let first = std::fs::read(out.join("picture_00003.png")).unwrap();
        let one = dir.path().join("one.png");
        still(&film, Look::default(), 2, &one, false).unwrap();
        assert_eq!(std::fs::read(&one).unwrap(), first);
        let wav = dir.path().join("only.wav");
        sound(&film, &wav, false).unwrap();
        assert_eq!(std::fs::read(&wav).unwrap(), sound_file);
        let silent = super::tests::film(false, false);
        let err = sound(&silent, &wav, true).unwrap_err().to_string();
        assert_eq!(err, "the video has no sound");
    }
}
