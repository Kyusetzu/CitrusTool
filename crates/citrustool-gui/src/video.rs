//! The pictures of a video in the audio pane: which moment shows, decoded off the UI thread, a
//! clock for videos without sound, and saving a film for other programs.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use citrus_core::output::Cancel;
use citrustool::front::text::count;
use citrustool::front::video::saved;
use citrustool_video::VideoError;
use citrustool_video::film::{Film, Look, Projector};
use citrustool_video::save;
use eframe::egui::{self, ColorImage};

use crate::audio::AudioPane;
use crate::state::Status;

/// A moment asked for or shown.
type Asked = (usize, Look);

/// The picture of a moment, or why there is none.
type Shown = Result<ColorImage, String>;

/// Decodes pictures: the newest asked for wins, and at most one thread runs.
#[derive(Default)]
struct Booth {
    /// The projector, unless the thread has it.
    projector: Option<Projector>,
    next: Option<Asked>,
    done: Option<(Asked, Shown)>,
}

/// A film as the view shows it.
pub struct Screening {
    pub film: Arc<Film>,
    pub look: Look,
    booth: Arc<Mutex<Booth>>,
    asked: Option<Asked>,
    /// The picture last decoded, and why the newest one could not be.
    texture: Option<egui::TextureHandle>,
    pub wrong: Option<String>,
    /// Where the film's own clock stands, in seconds, and since when it runs (the UI's time):
    /// that of a film without sound, or whose sound cannot be heard.
    at: f64,
    since: Option<f64>,
    /// Its sound was heard last time.
    heard: bool,
}

fn project(projector: &mut Projector, (moment, look): Asked) -> Shown {
    // a panic is a picture that cannot be shown, not the end of the view
    let picture = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        projector.picture(moment, look).map(|p| {
            let size = [p.width, p.height];
            ColorImage::from_rgb(size, &p.rgb())
        })
    }));
    match picture {
        Ok(Ok(image)) => Ok(image),
        Ok(Err(VideoError::Damaged(why))) => Err(why),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("the decoder stopped".into()),
    }
}

impl Screening {
    pub fn new(film: Film) -> Screening {
        let film = Arc::new(film);
        let booth = Booth {
            projector: Some(Projector::new(film.clone())),
            ..Booth::default()
        };
        Screening {
            film,
            look: Look::default(),
            booth: Arc::new(Mutex::new(booth)),
            asked: None,
            texture: None,
            wrong: None,
            at: 0.0,
            since: None,
            heard: false,
        }
    }

    /// Asks for the picture `seconds` from the start; with `wake`, off the UI thread, which is
    /// woken once it is there.
    pub fn ask(&mut self, seconds: f64, wake: Option<egui::Context>) {
        let wanted = (self.film.moment_at(seconds), self.look);
        if self.asked == Some(wanted) {
            return;
        }
        self.asked = Some(wanted);
        let Ok(mut booth) = self.booth.lock() else {
            return;
        };
        booth.next = Some(wanted);
        // the thread that has the projector sees what is next
        let Some(mut projector) = booth.projector.take() else {
            return;
        };
        drop(booth);
        let threads = wake.is_some();
        let shared = self.booth.clone();
        let work = move || {
            loop {
                let Ok(mut booth) = shared.lock() else { return };
                let Some(next) = booth.next.take() else {
                    booth.projector = Some(projector);
                    return;
                };
                drop(booth);
                let shown = project(&mut projector, next);
                if let Ok(mut booth) = shared.lock() {
                    booth.done = Some((next, shown));
                }
                if let Some(ctx) = &wake {
                    ctx.request_repaint();
                }
            }
        };
        if threads {
            std::thread::spawn(work);
        } else {
            work();
        }
    }

    /// The picture to draw: the newest one there is.
    pub fn picture(&mut self, ctx: &egui::Context) -> Option<&egui::TextureHandle> {
        let done = self.booth.lock().ok().and_then(|mut b| b.done.take());
        match done {
            Some((_, Ok(image))) => {
                self.wrong = None;
                let options = egui::TextureOptions::LINEAR;
                match &mut self.texture {
                    Some(t) if t.size() == image.size => t.set(image, options),
                    t => *t = Some(ctx.load_texture("video", image, options)),
                }
            }
            Some((_, Err(why))) => {
                self.wrong = Some(why);
                self.texture = None;
            }
            None => {}
        }
        self.texture.as_ref()
    }

    /// Whether its sound, which `plays` or not, has ended by itself since this was last asked.
    pub fn sound_ended(&mut self, plays: bool) -> bool {
        std::mem::replace(&mut self.heard, plays) && !plays
    }

    /// Its view is left, or its sound is paused: it stays where it is.
    pub fn pause(&mut self) {
        self.heard = false;
        if self.since.take().is_some()
            && let Some((moment, _)) = self.asked
        {
            self.at = self.film.seconds(moment);
        }
    }

    /// Where the film's own clock stands at `now`; it stops at its end.
    pub fn silent_at(&mut self, now: f64) -> f64 {
        if let Some(since) = self.since {
            let at = self.at + (now - since).max(0.0);
            if at < self.film.length() {
                return at;
            }
            self.since = None;
            self.at = self.film.length();
        }
        self.at
    }

    pub fn silent_runs(&self) -> bool {
        self.since.is_some()
    }

    /// Plays a film by its own clock, or pauses it where it is. At its end it starts again.
    pub fn silent_toggle(&mut self, now: f64) {
        self.at = self.silent_at(now);
        self.since = match self.since {
            Some(_) => None,
            None => {
                if self.at >= self.film.length() {
                    self.at = 0.0;
                }
                Some(now)
            }
        };
    }

    /// Goes to `seconds` by the film's own clock.
    pub fn silent_seek(&mut self, seconds: f64, now: f64) {
        self.at = seconds.clamp(0.0, self.film.length());
        self.since = self.since.map(|_| now);
    }
}

/// What a film is saved as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saves {
    /// One file, pictures and sound.
    Avi,
    /// A folder with every picture, and the sound.
    Pictures,
}

/// A film being saved; dropping it stops that.
pub struct SaveRun {
    /// The film's path in its project.
    pub path: String,
    pub cancel: Cancel,
    /// Pictures done, and all of them.
    progress: Arc<(AtomicUsize, AtomicUsize)>,
    /// What it did, once it is done.
    slot: Arc<Mutex<Option<Status>>>,
}

impl SaveRun {
    /// How much is done, from 0 to 1.
    pub fn share(&self) -> f32 {
        let (done, all) = (&self.progress.0, &self.progress.1);
        done.load(Ordering::Relaxed) as f32 / all.load(Ordering::Relaxed).max(1) as f32
    }

    #[cfg(test)]
    pub(crate) fn slot(&self) -> Arc<Mutex<Option<Status>>> {
        self.slot.clone()
    }

    /// One that waits for its slot to be filled.
    #[cfg(test)]
    pub(crate) fn waiting(path: &str) -> SaveRun {
        SaveRun {
            path: path.into(),
            cancel: Cancel::default(),
            progress: Arc::default(),
            slot: Arc::default(),
        }
    }
}

impl Drop for SaveRun {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn shown(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

impl AudioPane {
    fn outside(&self, out: &Path) -> Result<(), String> {
        match citrus_core::output::lies_inside(&self.project, out) {
            Ok(false) => Ok(()),
            Ok(true) => Err("choose a place outside the project".into()),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Saves the open film as `what` at `out`, unless another save runs. With `threads`, off the
    /// UI thread; [`AudioPane::film_saves`] says when it is done.
    pub fn save_film(&mut self, what: Saves, out: PathBuf, threads: bool) {
        if self.saving.is_some() {
            return;
        }
        let Some(open) = self.open.as_ref() else {
            return;
        };
        let Some(screening) = open.screening.as_ref() else {
            return;
        };
        let place = self.outside(&out).and_then(|()| {
            // of a file the dialog has asked whether it goes
            if what == Saves::Pictures && out.exists() {
                let out = out.display();
                return Err(format!("{out} already exists: move or delete it first"));
            }
            Ok(())
        });
        if let Err(why) = place {
            self.status = Some(Status::Error(format!("Not saved: {why}")));
            return;
        }
        let run = SaveRun {
            path: open.path.clone(),
            cancel: Cancel::default(),
            progress: Arc::default(),
            slot: Arc::default(),
        };
        let (cancel, progress, slot) = (run.cancel.clone(), run.progress.clone(), run.slot.clone());
        let (film, look) = (screening.film.clone(), screening.look);
        self.saving = Some(run);
        self.status = None;
        let work = move || {
            let tell = |done, all| {
                progress.1.store(all, Ordering::Relaxed);
                progress.0.store(done, Ordering::Relaxed);
            };
            let write = || match what {
                // the dialog has asked whether a file that is there goes
                Saves::Avi => save::avi(&film, look, &out, true, (&tell, &cancel))
                    .map(|()| format!("Saved {}: {}", shown(&out), saved(&film, look))),
                Saves::Pictures => {
                    save::pictures(&film, look, &out, false, (&tell, &cancel)).map(|rate| {
                        let pictures = count(film.moments(), "picture", "pictures");
                        format!("Saved {pictures} in {}, {rate:.3} a second", shown(&out))
                    })
                }
            };
            // a panic ends the run with an error rather than the view waiting
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(write));
            let said = match done {
                Ok(Ok(text)) => Status::Info(text),
                Ok(Err(VideoError::Cancelled)) => Status::Info("Stopped: nothing was saved".into()),
                Ok(Err(e)) => Status::Error(format!("Not saved: {e}")),
                Err(_) => Status::Error("Not saved: the video could not be read".into()),
            };
            if let Ok(mut s) = slot.lock() {
                *s = Some(said);
            }
        };
        if threads {
            std::thread::spawn(work);
        } else {
            work();
            self.film_saves();
        }
    }

    /// Whether a film or a folder of MIDI files is being written.
    pub fn writes(&self) -> bool {
        self.saving.is_some() || self.writes_midi()
    }

    /// Whether anything is worked out to be saved, on the screen or not.
    pub fn saves(&self) -> bool {
        self.writes() || !self.song_saves.is_empty()
    }

    /// Takes over what was saved off the UI thread, whatever is on the screen. What came of it is
    /// for the window to say where nothing here does: the file it is from is not `shown`.
    pub fn step_saves(&mut self, shown: bool) -> Option<Status> {
        let before = (self.saving.is_some(), self.writes_midi());
        self.film_saves();
        self.midi_runs();
        let ended = before != (self.saving.is_some(), self.writes_midi());
        let said = self.status.clone().filter(|_| ended && !shown);
        match (said, self.step_song_saves()) {
            (said, Some(song)) => Some(Status::both(said, song)),
            (said, None) => said,
        }
    }

    /// Stops all that is being saved; what is being written still needs a moment to clean up.
    pub fn stop_saves(&mut self) {
        if let Some(run) = &self.saving {
            run.cancel.cancel();
        }
        self.stop_midi();
        self.song_saves.clear();
    }

    /// The film being saved; one that is done leaves what it says in [`AudioPane::status`].
    pub fn film_saves(&mut self) -> Option<&SaveRun> {
        let said = match self.saving.as_ref()?.slot.lock() {
            Ok(mut s) => s.take(),
            Err(_) => Some(Status::Error("Not saved".into())),
        };
        if said.is_some() {
            self.status = said;
            self.saving = None;
        }
        self.saving.as_ref()
    }

    /// Saves the picture `seconds` from the start of the open film as a PNG at `out`.
    pub fn save_picture(&mut self, seconds: f64, out: &Path) {
        let Some(screening) = self.open.as_ref().and_then(|o| o.screening.as_ref()) else {
            return;
        };
        let (film, look) = (&screening.film, screening.look);
        let saved = self.outside(out).and_then(|()| {
            save::still(film, look, film.moment_at(seconds), out, true).map_err(|e| e.to_string())
        });
        self.status = Some(match saved {
            Ok(()) => Status::Info(format!("Saved the picture as {}", shown(out))),
            Err(why) => Status::Error(format!("Not saved: {why}")),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool_video::film::Eye;
    use citrustool_video::testing::film_bytes;

    fn screening() -> Screening {
        Screening::new(Film::read(film_bytes(true, false)).unwrap())
    }

    #[test]
    fn the_newest_moment_asked_for_shows() {
        let ctx = egui::Context::default();
        let mut s = screening();
        assert!(s.picture(&ctx).is_none());
        s.ask(0.0, None);
        assert_eq!(s.picture(&ctx).unwrap().size(), [64, 48]);
        s.look.eye = Eye::Both;
        s.ask(0.1, None);
        assert_eq!(s.picture(&ctx).unwrap().size(), [128, 48]);
        // off the thread, however many are asked for, the last one comes
        for i in 0..200 {
            s.look.eye = [Eye::Both, Eye::Right][i % 2];
            s.ask(f64::from(i as u32 % 10) / 29.0, Some(ctx.clone()));
        }
        for _ in 0..500 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            let booth = s.booth.lock().unwrap();
            if booth.projector.is_some() && booth.next.is_none() {
                break;
            }
        }
        assert_eq!(s.booth.lock().unwrap().done.as_ref().unwrap().0.0, 9);
        assert_eq!(s.picture(&ctx).unwrap().size(), [64, 48]);
    }

    #[test]
    fn a_film_without_sound_has_its_own_clock() {
        let mut s = screening();
        let end = s.film.length();
        assert_eq!((s.silent_at(5.0), s.silent_runs()), (0.0, false));
        s.silent_toggle(5.0);
        assert!((s.silent_at(5.1) - 0.1).abs() < 1e-9);
        s.silent_seek(0.2, 5.1);
        assert!((s.silent_at(5.2) - 0.3).abs() < 1e-9);
        s.silent_toggle(5.2);
        assert!((s.silent_at(9.0) - 0.3).abs() < 1e-9 && !s.silent_runs());
        // it waits where it was seen last while another view shows
        s.silent_toggle(9.0);
        s.ask(s.film.seconds(4), None);
        s.pause();
        assert!((s.silent_at(99.0) - s.film.seconds(4)).abs() < 1e-9 && !s.silent_runs());
        // at its end it stops, and starts again from there
        s.silent_toggle(9.0);
        assert_eq!(s.silent_at(99.0), end);
        assert!(!s.silent_runs());
        s.silent_toggle(100.0);
        assert_eq!(s.silent_at(100.0), 0.0);
        assert!(s.silent_runs());
    }
}
