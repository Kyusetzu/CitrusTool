//! `citrustool video`: list a project's videos and save them for other programs.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use citrus_core::output::{Cancel, lies_inside};
use citrustool_audio::project::{AudioProject, Holder};
use citrustool_video::film::{Film, Look};
use citrustool_video::save;

use crate::front::audio::open;
use crate::front::text::count;
use crate::front::video::{avi_path, clock, saved, screen_word};

fn print(text: String) -> Result<()> {
    crate::stdout().write_all(text.as_bytes())?;
    Ok(())
}

fn film(project: &AudioProject, file: &str) -> Result<Arc<Film>> {
    if project.holder(file)? != Holder::Video {
        bail!("{file} is not a video");
    }
    let film = Film::read(project.bytes(file)?).with_context(|| file.to_string())?;
    Ok(Arc::new(film))
}

/// The paths of the project's videos.
fn videos(project: &AudioProject) -> Vec<String> {
    let files = project.files().into_iter();
    files
        .filter(|f| f.holder == Holder::Video)
        .map(|f| f.path)
        .collect()
}

/// The videos, or what `file` shows and plays.
pub fn list_videos(dir: &Path, file: Option<&str>) -> Result<String> {
    let project = open(dir)?;
    let mut out = String::new();
    let Some(file) = file else {
        let videos = videos(&project);
        for path in &videos {
            let line = match film(&project, path) {
                Ok(film) => film.screens()[0].facts.clone(),
                Err(e) => format!("cannot be read: {e:#}"),
            };
            out.push_str(&format!("{path}  {line}\n"));
        }
        out.push_str(&format!("{}\n", count(videos.len(), "video", "videos")));
        return Ok(out);
    };
    let film = film(&project, file)?;
    let screens = film.screens();
    for (i, screen) in screens.iter().enumerate() {
        out.push_str(&format!(
            "{:<14} {}\n",
            screen_word(i, screens.len()),
            screen.facts
        ));
    }
    let sounds = project.items(file)?;
    for sound in &sounds {
        out.push_str(&format!("{:<14} {}\n", "Sound", sound.facts()));
    }
    if sounds.is_empty() {
        out.push_str("No sound\n");
    }
    Ok(out)
}

pub fn run_list(dir: &Path, file: Option<&str>) -> Result<()> {
    print(list_videos(dir, file)?)
}

/// The screen chosen, counted from 1.
fn look_of(film: &Film, mut look: Look) -> Result<Look> {
    if let Some(n) = look.screen {
        let all = film.screens().len();
        if !(1..=all).contains(&n) {
            bail!("no screen {n}: it has {}", count(all, "screen", "screens"));
        }
        look.screen = Some(n - 1);
    }
    Ok(look)
}

fn outside(dir: &Path, out: &Path) -> Result<()> {
    if lies_inside(dir, out)? {
        bail!(
            "{} lies inside the project: write it elsewhere",
            out.display()
        );
    }
    Ok(())
}

/// Saves a video to `out`: its ending says as what. `look` counts screens from 1.
pub fn save_video(
    dir: &Path,
    file: &str,
    out: &Path,
    look: Look,
    at: Option<f64>,
    force: bool,
    cancel: &Cancel,
) -> Result<String> {
    let project = open(dir)?;
    let film = film(&project, file)?;
    let look = look_of(&film, look)?;
    outside(dir, out)?;
    let ending = out.extension().map(|e| e.to_ascii_lowercase());
    let ending = ending.as_ref().and_then(|e| e.to_str()).unwrap_or_default();
    if at.is_some() && ending != "png" {
        bail!("--at is for one picture: give an output that ends in .png");
    }
    let run: (save::Progress, &Cancel) = (&|_, _| {}, cancel);
    let what = match ending {
        "avi" => {
            save::avi(&film, look, out, force, run)?;
            saved(&film, look)
        }
        "png" => {
            let moment = film.moment_at(at.unwrap_or(0.0));
            save::still(&film, look, moment, out, force)?;
            format!("the picture at {}", clock(film.seconds(moment)))
        }
        "wav" => {
            save::sound(&film, out, force)?;
            "its sound".into()
        }
        "" => {
            let rate = save::pictures(&film, look, out, force, run)?;
            let sound = if film.has_sound() {
                " and its sound"
            } else {
                ""
            };
            format!(
                "{}{sound}, {rate:.3} pictures a second",
                count(film.moments(), "picture", "pictures")
            )
        }
        other => bail!(
            "a video goes out as .avi, .png (one picture), .wav (its sound) or into a folder, \
             not as .{other}"
        ),
    };
    Ok(format!("{file}: {what}\nWritten to {}\n", out.display()))
}

/// Saves every video whose path starts with `only` as an AVI in the folder `out`. `look` counts
/// screens from 1.
pub fn export_videos(
    dir: &Path,
    out: &Path,
    only: Option<&str>,
    look: Look,
    force: bool,
    cancel: &Cancel,
) -> Result<String> {
    let project = open(dir)?;
    outside(dir, out)?;
    let mut text = String::new();
    let (mut written, mut failed) = (0, 0);
    for path in videos(&project) {
        if only.is_some_and(|o| !path.starts_with(o)) {
            continue;
        }
        let one = || -> Result<String> {
            let film = film(&project, &path)?;
            // a video of one screen has no second
            let screen = look.screen.filter(|_| film.screens().len() > 1);
            let look = look_of(&film, Look { screen, ..look })?;
            let to = avi_path(out, &path);
            save::avi(&film, look, &to, force, (&|_, _| {}, cancel))?;
            Ok(saved(&film, look))
        };
        match one() {
            Ok(line) => {
                written += 1;
                text.push_str(&format!("{path}: {line}\n"));
            }
            Err(e) if cancel.is_cancelled() => return Err(e),
            Err(e) => {
                failed += 1;
                text.push_str(&format!("{path}: not written: {e:#}\n"));
            }
        }
    }
    text.push_str(&format!(
        "{} written to {}\n",
        count(written, "video", "videos"),
        out.display()
    ));
    if failed > 0 {
        crate::stdout().write_all(text.as_bytes())?;
        bail!("{} not written", count(failed, "video", "videos"));
    }
    Ok(text)
}

/// Runs `save` with a signal's cancel and prints what it says.
pub fn run(save: impl FnOnce(&Cancel) -> Result<String>) -> Result<()> {
    let cancel = Cancel::default();
    crate::signals::install(&cancel)?;
    print(save(&cancel)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool_audio::testing::sample_project;
    use citrustool_video::film::Eye;
    use citrustool_video::testing::film_bytes;

    const FILM: &str = "0000/romfs/Movie/op.moflex";
    const SILENT: &str = "0000/romfs/Movie/fs2.dat";

    fn project() -> tempfile::TempDir {
        let dir = sample_project();
        std::fs::create_dir_all(dir.path().join("0000/romfs/Movie")).unwrap();
        std::fs::write(dir.path().join(FILM), film_bytes(true, true)).unwrap();
        std::fs::write(dir.path().join(SILENT), film_bytes(false, false)).unwrap();
        dir
    }

    #[test]
    fn videos_are_listed_with_what_they_show() {
        let dir = project();
        let all = list_videos(dir.path(), None).unwrap();
        assert!(
            all.contains(&format!("{FILM}  64 x 48, 29.9 pictures a second")),
            "{all}"
        );
        assert!(all.ends_with("2 videos\n"), "{all}");
        let one = list_videos(dir.path(), Some(FILM)).unwrap();
        assert!(one.starts_with("Screen 1       64 x 48"), "{one}");
        assert!(one.contains("Sound          IMA-ADPCM"), "{one}");
        assert!(
            list_videos(dir.path(), Some(SILENT))
                .unwrap()
                .ends_with("No sound\n")
        );
        let song = "0000/romfs/Sound/game.bcsar";
        let err = list_videos(dir.path(), Some(song)).unwrap_err().to_string();
        assert!(err.contains("is not a video"), "{err}");
    }

    #[test]
    fn a_video_goes_out_as_its_ending_says() {
        let dir = project();
        let out = tempfile::tempdir().unwrap();
        let cancel = Cancel::default();
        let go = |file: &str, name: &str, look: Look, at| {
            let to = out.path().join(name);
            save_video(dir.path(), file, &to, look, at, false, &cancel).map_err(|e| e.to_string())
        };
        let both = Look {
            screen: None,
            eye: Eye::Both,
        };
        let said = go(FILM, "a.avi", both, None).unwrap();
        assert!(said.contains("128 x 48, 0:00.334, both eyes"), "{said}");
        let said = go(FILM, "a.png", Look::default(), Some(0.11)).unwrap();
        assert!(said.contains("the picture at 0:00.100"), "{said}");
        assert!(go(FILM, "a.wav", both, None).unwrap().contains("its sound"));
        let said = go(SILENT, "all", Look::default(), None).unwrap();
        assert!(said.contains("10 pictures, 29.9"), "{said}");
        for (name, look, at, why) in [
            ("a.avi", both, None, "already exists"),
            ("b.mp4", both, None, "not as .mp4"),
            ("b.avi", both, Some(1.0), "--at is for one picture"),
            (
                "b.avi",
                Look {
                    screen: Some(2),
                    eye: Eye::Left,
                },
                None,
                "no screen 2: it has 1 screen",
            ),
        ] {
            let err = go(FILM, name, look, at).unwrap_err();
            assert!(err.contains(why), "{err}");
        }
        assert!(
            go(SILENT, "b.wav", both, None)
                .unwrap_err()
                .contains("no sound")
        );
        let inside = dir.path().join("x.avi");
        let look = Look::default();
        assert!(save_video(dir.path(), FILM, &inside, look, None, true, &cancel).is_err());
        // all of them
        let stop = Cancel::default();
        stop.cancel();
        let never = out.path().join("never.avi");
        let err = save_video(dir.path(), FILM, &never, look, None, false, &stop).unwrap_err();
        assert!(crate::is_cancelled(&err) && !never.exists());
        let folder = out.path().join("videos");
        let text = export_videos(dir.path(), &folder, None, look, false, &cancel).unwrap();
        assert!(text.contains("2 videos written"), "{text}");
        assert!(folder.join("0000/romfs/Movie/fs2.avi").is_file());
        let only = Some("0000/romfs/Movie/op");
        let text = export_videos(dir.path(), &folder, only, look, true, &cancel).unwrap();
        assert!(text.contains("1 video written"), "{text}");
        assert!(export_videos(dir.path(), &folder, None, look, false, &cancel).is_err());
    }
}
