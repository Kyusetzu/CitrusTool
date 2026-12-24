//! A sequence of a sound archive, played with its instruments: worked out off the UI thread
//! once it is asked for, then heard or saved.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use citrus_core::output::Cancel;
use citrustool::front::audio::{heard, song_wav};
use citrustool_audio::AudioError;
use citrustool_audio::synth::{Heard, RATE};

use crate::audio::{AudioPane, PEAKS, Samples, peaks};
use crate::player::Player;
use crate::state::Status;

type Slot = Arc<Mutex<Option<Result<Heard, String>>>>;

/// A sequence being worked out, or done; dropping it stops the work.
pub struct Song {
    path: String,
    name: String,
    /// When its archive was changed.
    stamp: Option<SystemTime>,
    cancel: Cancel,
    slot: Slot,
    done: Option<Result<Sung, String>>,
    /// What to do once it is done.
    play: bool,
    save: Option<PathBuf>,
    /// Where Pause left it.
    pub cursor: Option<usize>,
    /// What saving it did.
    pub status: Option<Status>,
}

/// What a sequence sounds like.
pub struct Sung {
    pub pcm: Samples,
    pub looped: Option<(usize, usize)>,
    pub notes: Vec<String>,
    pub peaks: Vec<(f32, f32)>,
}

impl Sung {
    pub fn len(&self) -> usize {
        self.pcm.first().map_or(0, Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Drop for Song {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Song {
    /// What the player knows it by; no wave's key begins so.
    pub fn key(&self) -> String {
        format!("{PREFIX}{}#{}", self.path, self.name)
    }

    pub fn done(&self) -> Option<&Result<Sung, String>> {
        self.done.as_ref()
    }

    fn is(&self, path: &str, name: &str, stamp: Option<SystemTime>) -> bool {
        self.path == path && self.name == name && self.stamp == stamp
    }

    /// Takes over what was worked out; whether it is done.
    fn step(&mut self) -> bool {
        if self.done.is_none() {
            let done = match self.slot.lock() {
                Ok(mut s) => s.take(),
                Err(_) => Some(Err("it could not be read".into())),
            };
            self.done = done.map(|done| {
                done.map(|h| Sung {
                    peaks: peaks(&h.channels, PEAKS),
                    pcm: Arc::new(h.channels),
                    looped: h.looped,
                    notes: h.notes,
                })
            });
        }
        self.done.is_some()
    }

    /// Writes the WAV file that was asked for, once it is done; what that did.
    fn write(&mut self) -> Option<Status> {
        let done = self.done.as_ref()?;
        let out = self.save.take()?;
        let file = out
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let sung = match done {
            Ok(sung) => sung,
            Err(why) => return Some(Status::Error(format!("Not saved as {file}: {why}"))),
        };
        Some(
            match std::fs::write(&out, song_wav(&sung.pcm, sung.looped)) {
                Ok(()) => Status::Info(format!("Saved {} as {file}", self.name)),
                Err(err) => Status::Error(format!("Not saved as {file}: {err}")),
            },
        )
    }
}

const PREFIX: &str = "song ";

fn plays_a_song(player: &Player) -> bool {
    player
        .playing()
        .is_some_and(|(key, _)| key.starts_with(PREFIX))
}

impl AudioPane {
    /// The sequence `name` of the open archive, if it was asked for last and has not changed.
    pub fn song(&self, name: &str) -> Option<&Song> {
        let open = self.open.as_ref()?;
        (self.song.as_ref()).filter(|s| s.is(&open.path, name, open.stamp))
    }

    /// What saving the sequence `name` of the open archive did, also where that went on after it
    /// was left.
    pub fn song_status(&self, name: &str) -> Option<&Status> {
        let path = &self.open.as_ref()?.path;
        let own = self.song(name).and_then(|s| s.status.as_ref());
        let left = || self.songs_left.iter().find(|s| s.0 == *path && s.1 == name);
        own.or_else(|| left().map(|s| &s.2))
    }

    /// Asks for the sequence `name` of the open archive. With `threads`, off the UI thread.
    fn ask_song(&mut self, name: &str, threads: bool) -> Option<&mut Song> {
        // what became of an earlier save counts no longer
        if let Some(open) = &self.open {
            (self.songs_left).retain(|s| s.0 != open.path || s.1 != name);
        }
        if self.song(name).is_none() {
            self.put_song_away();
            let open = self.open.as_ref()?;
            let song = Song {
                path: open.path.clone(),
                name: name.to_string(),
                stamp: open.stamp,
                cancel: Cancel::default(),
                slot: Slot::default(),
                done: None,
                play: false,
                save: None,
                cursor: None,
                status: None,
            };
            let (cancel, slot) = (song.cancel.clone(), song.slot.clone());
            let (audio, path, name) = (self.audio.clone(), song.path.clone(), name.to_string());
            let work = move || {
                let write = || -> Result<Heard, AudioError> {
                    heard(&audio.bytes(&path)?, &name, &[], &cancel)
                };
                // a panic ends the work with an error rather than the view waiting
                let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(write));
                if let Ok(mut s) = slot.lock() {
                    *s = Some(match done {
                        Ok(done) => done.map_err(|e| e.to_string()),
                        Err(_) => Err("it could not be read".into()),
                    });
                }
            };
            self.song = Some(song);
            if threads {
                std::thread::spawn(work);
            } else {
                work();
            }
        }
        self.song.as_mut()
    }

    /// Plays the sequence `name`, or pauses it where it is: the next play goes on from there.
    pub fn toggle_song(&mut self, name: &str, player: &mut Player, threads: bool) {
        let key = self.song(name).map(Song::key);
        if let Some((now, _)) = player.playing()
            && Some(now) == key
        {
            // also while the player still makes the samples ready
            if let Some(song) = self.song.as_mut() {
                song.cursor = player.place();
            }
            player.stop();
            return;
        }
        player.stop();
        if let Some(song) = self.ask_song(name, threads) {
            song.play = true;
        }
        self.step_song(player);
    }

    /// Writes the sequence `name` as it sounds to the WAV file `out`, once it is worked out.
    pub fn save_song(&mut self, name: &str, out: &Path, player: &mut Player, threads: bool) {
        if let Some(song) = self.ask_song(name, threads) {
            song.status = None;
            song.save = Some(out.to_path_buf());
        }
        self.step_song(player);
    }

    /// Goes on from sample `at`, where the song plays; else the next play starts there.
    pub fn seek_song(&mut self, at: usize, player: &mut Player) {
        let Some(song) = self.song.as_mut() else {
            return;
        };
        if player.playing().is_some_and(|(key, _)| key == song.key()) {
            player.seek(at);
        } else {
            song.cursor = Some(at);
        }
    }

    /// Takes over what was worked out and does what was asked for; whether it still runs.
    pub fn step_song(&mut self, player: &mut Player) -> bool {
        let Some(song) = self.song.as_mut() else {
            // its archive changed: nothing on screen would stop it
            if plays_a_song(player) {
                player.stop();
            }
            return false;
        };
        if !song.step() {
            return true;
        }
        if std::mem::take(&mut song.play)
            && let Some(Ok(sung)) = &song.done
        {
            player.play(song.key(), sung.pcm.clone(), RATE, sung.looped);
            if let Some(at) = song.cursor.take() {
                player.seek(at);
            }
        }
        if let Some(said) = song.write() {
            song.status = Some(said);
        }
        false
    }

    /// Stops working a sequence out, and what was to be done with it.
    pub fn cancel_song(&mut self) {
        if self.song.as_ref().is_some_and(|s| s.done.is_none()) {
            self.song = None;
        }
    }

    /// Lets a sequence that is still worked out go, unless it is to be saved: that goes on (see
    /// [`AudioPane::step_song_saves`]).
    pub fn put_song_away(&mut self) {
        let Some(mut song) = self.song.take_if(|s| s.done.is_none()) else {
            return;
        };
        if song.save.is_some() {
            song.play = false;
            self.song_saves.push(song);
        }
    }

    /// Its controls leave the screen: nothing there would stop it.
    pub fn leave_song(&mut self, player: &mut Player) {
        self.put_song_away();
        if plays_a_song(player) {
            player.stop();
        }
    }

    /// The sequence `name` of the open archive shows: if it is still being saved, that is what
    /// shows.
    pub fn show_song(&mut self, name: &str) {
        let Some(open) = self.open.as_ref() else {
            return;
        };
        let kept = (self.song_saves.iter()).position(|s| s.is(&open.path, name, open.stamp));
        if let Some(i) = kept {
            let song = self.song_saves.remove(i);
            self.put_song_away();
            self.song = Some(song);
        }
    }

    /// Writes the sequences that were left while they were worked out to be saved, once they are;
    /// what that did is for the window to say too: their controls are gone. It also stands there
    /// for whoever comes back (see [`AudioPane::song_status`]).
    pub fn step_song_saves(&mut self) -> Option<Status> {
        let mut said: Option<Status> = None;
        let left = &mut self.songs_left;
        self.song_saves.retain_mut(|song| {
            if !song.step() {
                return true;
            }
            if let Some(new) = song.write() {
                left.retain(|s| s.0 != song.path || s.1 != song.name);
                left.push((song.path.clone(), song.name.clone(), new.clone()));
                said = Some(Status::both(said.take(), new));
            }
            false
        });
        said
    }

    /// A sequence that is worked out until its slot is filled.
    #[cfg(test)]
    pub(crate) fn song_waiting(&mut self, name: &str, save: Option<PathBuf>) -> (Cancel, Slot) {
        let open = self.open.as_ref().unwrap();
        let song = Song {
            path: open.path.clone(),
            name: name.to_string(),
            stamp: open.stamp,
            cancel: Cancel::default(),
            slot: Slot::default(),
            done: None,
            play: true,
            save,
            cursor: None,
            status: None,
        };
        let parts = (song.cancel.clone(), song.slot.clone());
        self.song = Some(song);
        parts
    }
}
