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

    /// Asks for the sequence `name` of the open archive. With `threads`, off the UI thread.
    fn ask_song(&mut self, name: &str, threads: bool) -> Option<&mut Song> {
        if self.song(name).is_none() {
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
        if let Some((now, at)) = player.playing()
            && Some(now) == key
        {
            if let Some(song) = self.song.as_mut() {
                song.cursor = at.or(song.cursor);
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
        self.status = None;
        if let Some(song) = self.ask_song(name, threads) {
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
            return false;
        };
        if song.done.is_none() {
            let done = match song.slot.lock() {
                Ok(mut s) => s.take(),
                Err(_) => Some(Err("it could not be read".into())),
            };
            let Some(done) = done else {
                return true;
            };
            song.done = Some(done.map(|h| Sung {
                peaks: peaks(&h.channels, PEAKS),
                pcm: Arc::new(h.channels),
                looped: h.looped,
                notes: h.notes,
            }));
        }
        let (play, save) = (std::mem::take(&mut song.play), song.save.take());
        let Some(Ok(sung)) = &song.done else {
            return false;
        };
        if play {
            player.play(song.key(), sung.pcm.clone(), RATE, sung.looped);
            if let Some(at) = song.cursor.take() {
                player.seek(at);
            }
        }
        if let Some(out) = save {
            let bytes = song_wav(&sung.pcm, sung.looped);
            let file = out
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            self.status = Some(match std::fs::write(&out, bytes) {
                Ok(()) => Status::Info(format!("Saved {} as {file}", song.name)),
                Err(err) => Status::Error(format!("Not saved: {err}")),
            });
        }
        false
    }

    /// Stops working a sequence out.
    pub fn cancel_song(&mut self) {
        if self.song.as_ref().is_some_and(|s| s.done.is_none()) {
            self.song = None;
        }
    }

    /// Its controls leave the screen: nothing there would stop it.
    pub fn leave_song(&mut self, player: &mut Player) {
        self.cancel_song();
        if plays_a_song(player) {
            player.stop();
        }
    }

    /// A sequence that is worked out until its slot is filled.
    #[cfg(test)]
    pub(crate) fn song_waiting(&mut self, name: &str) -> (Cancel, Slot) {
        let open = self.open.as_ref().unwrap();
        let song = Song {
            path: open.path.clone(),
            name: name.to_string(),
            stamp: open.stamp,
            cancel: Cancel::default(),
            slot: Slot::default(),
            done: None,
            play: true,
            save: None,
            cursor: None,
        };
        let parts = (song.cancel.clone(), song.slot.clone());
        self.song = Some(song);
        parts
    }
}
