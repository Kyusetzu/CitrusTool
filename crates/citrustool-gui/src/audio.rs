//! The GUI's state for CitrusTool-Audio: a project's audio pane (the open file's items, the
//! selected item's samples and waveform, the expert view's edits) and the Audio card's export
//! and import jobs.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Color32};

use citrustool::front::text::count;
use citrustool_audio::edit::{self, Edit, LoopChoice};
use citrustool_audio::folder::{self, Filter, ImportReport};
use citrustool_audio::inspect::{Levels, Section, StreamFacts};
use citrustool_audio::project::{AudioItem, AudioProject, Holder, Others, Placement, Target};
use citrustool_audio::score::Listing;
use citrustool_audio::spectrum::Spectrogram;
use citrustool_audio::wav::Audio;

use crate::state::{GuiState, Status};

/// Panes kept open at once.
const PANES: usize = 2;
/// Columns of a waveform.
pub const PEAKS: usize = 1024;

/// A waveform: for each column, the lowest and highest sample (-1 to 1) of every channel mixed.
pub fn peaks(pcm: &[Vec<i16>], columns: usize) -> Vec<(f32, f32)> {
    let len = pcm.first().map_or(0, Vec::len);
    peaks_of(pcm, (0, len), columns)
}

/// The waveform of the samples `range` (start, end) only.
pub fn peaks_of(pcm: &[Vec<i16>], range: (usize, usize), columns: usize) -> Vec<(f32, f32)> {
    let len = pcm.first().map_or(0, Vec::len);
    let (start, end) = (range.0.min(len), range.1.min(len));
    if start >= end || columns == 0 {
        return Vec::new();
    }
    let span = end - start;
    (0..columns)
        .map(|c| {
            let a = start + c * span / columns;
            let b = (start + (c + 1) * span / columns).max(a + 1).min(end);
            let mut lo = 0.0f32;
            let mut hi = 0.0f32;
            for ch in pcm {
                for &v in &ch[a.min(b)..b] {
                    let v = f32::from(v) / 32768.0;
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            (lo, hi)
        })
        .collect()
}

/// The fewest samples a zoomed waveform shows.
pub const MIN_VIEW: usize = 64;

/// The part `view` (start, end) of `len` samples zoomed by `factor` (below 1 zooms in), keeping
/// the sample `around` where it is on screen.
pub fn zoom(view: (usize, usize), len: usize, around: usize, factor: f32) -> (usize, usize) {
    let span = view.1.saturating_sub(view.0).max(1);
    let new = ((span as f32 * factor).round() as usize).clamp(MIN_VIEW.min(len), len.max(1));
    let around = around.clamp(view.0, view.1);
    let frac = (around - view.0) as f64 / span as f64;
    let start = (around as f64 - frac * new as f64).round().max(0.0) as usize;
    let start = start.min(len.saturating_sub(new));
    (start, start + new)
}

/// `view` moved by `by` samples, within `len`.
pub fn pan(view: (usize, usize), len: usize, by: isize) -> (usize, usize) {
    let span = view.1.saturating_sub(view.0);
    let start = view
        .0
        .saturating_add_signed(by)
        .min(len.saturating_sub(span));
    (start, start + span)
}

/// The expert view's edits, in samples of the item's rate.
#[derive(Debug, Clone, PartialEq)]
pub struct EditForm {
    /// For which item (its key) the form was filled.
    pub key: String,
    pub trim: (usize, usize),
    pub gain_db: f32,
    pub normalise: bool,
    pub looping: bool,
    pub loop_range: (usize, usize),
}

impl EditForm {
    /// The form for `item` of `len` samples, as it is now.
    pub fn of(item: &AudioItem, len: usize) -> EditForm {
        let looping = item.looping.map(|(s, e)| (s as usize, e as usize));
        EditForm {
            key: item.key(),
            trim: (0, len),
            gain_db: 0.0,
            normalise: false,
            looping: looping.is_some(),
            loop_range: looping.unwrap_or((0, len)),
        }
    }

    /// The edit it asks for; the loop is given in the trimmed audio's time.
    pub fn edit(&self) -> Edit {
        let (start, end) = self.trim;
        Edit {
            trim: Some((start, end)),
            gain_db: self.gain_db,
            normalise: self.normalise.then_some(0.98),
            looping: if self.looping {
                let (a, b) = self.loop_range;
                LoopChoice::At(a.saturating_sub(start), b.min(end).saturating_sub(start))
            } else {
                LoopChoice::Off
            },
        }
    }
}

/// The file shown in a project's audio pane.
pub struct OpenAudio {
    pub path: String,
    pub holder: Holder,
    /// The file's modification time when read.
    pub stamp: Option<std::time::SystemTime>,
    pub changed: bool,
    pub items: Vec<AudioItem>,
    pub selected: usize,
    /// The archive list's filter.
    pub filter: String,
    /// The list's scroll offset and height last drawn, and whether the item chosen by key takes
    /// the focus when next drawn.
    pub list_view: (f32, f32),
    pub list_focus: bool,
    /// The selected item's samples as the file holds them now, and as unpacked.
    pub pcm: Option<(usize, Arc<Vec<Vec<i16>>>)>,
    /// The item whose samples did not decode (not tried again every frame).
    pub pcm_failed: Option<usize>,
    /// Where Save as WAV writes once the spectrum's worker has decoded the item.
    pub pending_save: Option<PathBuf>,
    pub original: Option<(usize, Arc<Vec<Vec<i16>>>)>,
    /// The selected item's waveform.
    pub peaks: Option<(usize, Vec<(f32, f32)>)>,
    /// The expert view's edits.
    pub form: Option<EditForm>,
    /// The form as it was filled: edits differ from it until written.
    pub form_fresh: Option<EditForm>,
    /// Which tracks to listen to and to draw (all when the list is shorter).
    pub listen_tracks: Vec<bool>,
    /// Where the expert view's "Import file…" goes.
    pub import_target: Target,
    /// A file picked for a whole piece of a stream with several tracks, waiting for the choice of
    /// what happens to the other tracks.
    pub pending_file: Option<PathBuf>,
    /// Where a click on the waveform put the playhead, in samples: the next play starts there.
    pub cursor: Option<usize>,
    /// The part of the expert waveform shown (start, end), when zoomed in.
    pub view: Option<(usize, usize)>,
    /// The expert waveform's samples, kept between frames.
    pub source_wave: Option<SourceWave>,
    /// A stream's or a wave's layout as its header holds it (read once per read of the file).
    pub facts: Option<StreamFacts>,
    /// A stream's or a wave's sections, regions and first bytes (read with `facts`).
    pub file: Option<FileFacts>,
    /// A video's pictures, one line for each of its streams.
    pub pictures: Vec<String>,
    /// A video's pictures as shown.
    pub screening: Option<crate::video::Screening>,
    /// Why a video's pictures cannot be shown.
    pub no_pictures: Option<String>,
    /// The expert's "Snap to block": a loop start moved by hand lands on a block.
    pub snap: bool,
    /// The spectrogram of the selected item, running or done.
    pub spectrum: Option<SpectrumRun>,
    /// What plays the file, once known ([`AudioPane::played_by`]); an error when the lookup
    /// failed.
    pub played: Option<Result<Vec<String>, String>>,
    /// A sound archive's or a wave archive's tree of sounds (read with `file`).
    pub tree: Option<crate::sound_tree::SoundTree>,
}

/// What the File tab shows of a stream or a wave, read once per read of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFacts {
    /// The file's size in bytes.
    pub size: usize,
    /// Its first bytes.
    pub head: Vec<u8>,
    pub sections: Vec<Section>,
    /// A stream's region entries, raw; `None` when it has no REGN block (or is a wave).
    pub regions: Option<Vec<Vec<u8>>>,
}

impl FileFacts {
    /// The facts of `bytes`.
    pub fn of(bytes: &[u8]) -> FileFacts {
        FileFacts {
            size: bytes.len(),
            head: bytes[..bytes.len().min(HEAD)].to_vec(),
            sections: citrustool_audio::inspect::sections(bytes),
            regions: citrustool_audio::inspect::regions(bytes),
        }
    }
}

/// Bytes of a file's start the File tab shows.
pub const HEAD: usize = 128;

/// The selected item's source mixed as listened to, and the peaks of the part last drawn.
pub struct SourceWave {
    selected: usize,
    tracks: Vec<bool>,
    pcm: Vec<Vec<i16>>,
    /// The peaks of each channel of the part last drawn.
    peaks: Option<((usize, usize), Vec<Peaks>)>,
    /// Each channel's peak and RMS level.
    levels: Vec<Levels>,
}

/// A waveform's lowest and highest sample per column.
type Peaks = Vec<(f32, f32)>;

/// One project's audio.
pub struct AudioPane {
    pub project: PathBuf,
    pub audio: AudioProject,
    pub open: Option<OpenAudio>,
    /// A file that could not be read, and why.
    pub load_error: Option<(String, String)>,
    /// A write into the project happened that the explorer has not taken in yet.
    pub wrote: bool,
    /// The expert view is open, showing the open file's selected item.
    pub expert: bool,
    /// The last line of Export, Import, Apply or Restore.
    pub status: Option<Status>,
    /// A checked import of the file's folder, waiting for Apply.
    pub checked: Option<(String, ImportReport)>,
    /// The expert tab of a stream or a wave.
    pub tab: StreamTab,
    /// The expert tab of a sound archive or a wave archive.
    pub archive_tab: ArchiveTab,
    /// The spectrogram's frequencies on a log scale (else linear).
    pub log_scale: bool,
    /// The streams the project's sound archives name, read once when first asked (see
    /// [`stream_users`]); `None` in the slot while it is read.
    stream_users: Option<Arc<Mutex<Option<StreamUsers>>>>,
    /// How an item is decoded ([`AudioProject::pcm`]; tests put in their own).
    pub decoder: Decoder,
    /// The sequence or bank last listed: its path, when it was changed, the listing.
    score: Option<Score>,
    /// A running [`AudioPane::export_midi`].
    midi: Option<MidiRun>,
    /// The sequence asked for last.
    pub(crate) song: Option<crate::song::Song>,
    /// Sequences left while they were worked out to be saved.
    pub(crate) song_saves: Vec<crate::song::Song>,
    /// What became of those: archive, sequence, what it said.
    pub(crate) songs_left: Vec<(String, String, Status)>,
    /// A running [`AudioPane::save_film`].
    pub(crate) saving: Option<crate::video::SaveRun>,
}

type Score = (
    String,
    Option<std::time::SystemTime>,
    Result<Listing, String>,
);

/// Decodes an item's samples as the file holds them now.
pub type Decoder = fn(&AudioProject, &AudioItem) -> Result<Vec<Vec<i16>>, String>;

fn decode(audio: &AudioProject, item: &AudioItem) -> Result<Vec<Vec<i16>>, String> {
    audio.pcm(item).map_err(|e| e.to_string())
}

impl AudioPane {
    pub fn open(project: &std::path::Path) -> Result<AudioPane, String> {
        Ok(AudioPane {
            project: project.to_path_buf(),
            audio: AudioProject::open(project).map_err(|e| e.to_string())?,
            open: None,
            load_error: None,
            wrote: false,
            expert: false,
            status: None,
            checked: None,
            tab: StreamTab::default(),
            archive_tab: ArchiveTab::default(),
            log_scale: true,
            stream_users: None,
            decoder: decode,
            score: None,
            midi: None,
            song: None,
            song_saves: Vec::new(),
            songs_left: Vec::new(),
            saving: None,
        })
    }

    /// When the file at `path` last changed: a member's top file, which every write rewrites.
    fn stamp(&self, path: &str) -> Option<std::time::SystemTime> {
        let file = path.split_once("::").map_or(path, |(f, _)| f);
        std::fs::metadata(self.project.join(file))
            .and_then(|m| m.modified())
            .ok()
    }

    /// The listing of the BCSEQ or BCBNK at `path`, read again when it changed on disk.
    pub fn score(&mut self, path: &str) -> &Result<Listing, String> {
        let stamp = self.stamp(path);
        let kept = self
            .score
            .take()
            .filter(|(p, s, _)| p == path && *s == stamp);
        let score = kept.unwrap_or_else(|| {
            let listing = self
                .audio
                .bytes(path)
                .and_then(|b| citrustool_audio::score::of_file(&b))
                .map_err(|e| e.to_string());
            (path.to_string(), stamp, listing)
        });
        &self.score.insert(score).2
    }

    /// Shows the file at `path`, read again when it changed on disk.
    pub fn choose(&mut self, path: &str) {
        let stamp = self.stamp(path);
        if self
            .open
            .as_ref()
            .is_some_and(|o| o.path == path && o.stamp == stamp)
            || self.load_error.as_ref().is_some_and(|(p, _)| p == path)
        {
            return;
        }
        self.put_song_away();
        self.song = None;
        let kept = self.open.take().filter(|o| o.path == path);
        // the file is read once for its items, facts, sections and tree
        match self.audio.read_items(path) {
            Ok((holder, bytes, items)) => {
                self.load_error = None;
                let bytes = (holder != Holder::Banner).then_some(bytes);
                let tree = bytes
                    .as_deref()
                    .and_then(|b| crate::sound_tree::sound_tree(holder, b, &items));
                let facts = bytes
                    .as_deref()
                    .and_then(citrustool_audio::inspect::stream_facts);
                let file = bytes.as_deref().map(FileFacts::of);
                let pictures = (bytes.as_deref())
                    .filter(|_| holder == Holder::Video)
                    .and_then(|b| citrustool_audio::moflex::read(b).ok())
                    .map_or_else(Vec::new, |m| m.pictures());
                let film = (bytes.filter(|_| holder == Holder::Video))
                    .map(citrustool_video::film::Film::read);
                let (screening, no_pictures) = match film {
                    Some(Ok(film)) => (Some(crate::video::Screening::new(film)), None),
                    Some(Err(e)) => (None, Some(e.to_string())),
                    None => (None, None),
                };
                let mut open = OpenAudio {
                    path: path.to_string(),
                    holder,
                    stamp,
                    changed: self.audio.changed(path),
                    items,
                    selected: 0,
                    filter: String::new(),
                    list_view: (0.0, 0.0),
                    list_focus: false,
                    pcm: None,
                    pcm_failed: None,
                    pending_save: None,
                    original: None,
                    peaks: None,
                    form: None,
                    form_fresh: None,
                    listen_tracks: Vec::new(),
                    import_target: Target::Whole,
                    pending_file: None,
                    cursor: None,
                    view: None,
                    source_wave: None,
                    facts,
                    file,
                    pictures,
                    screening,
                    no_pictures,
                    snap: false,
                    spectrum: None,
                    played: None,
                    tree,
                };
                if let Some(old) = kept {
                    open.selected = old.selected.min(open.items.len().saturating_sub(1));
                    open.filter = old.filter;
                    open.snap = old.snap;
                    if let (Some(new), Some(old)) = (open.tree.as_mut(), old.tree.as_ref()) {
                        new.keep_from(old);
                    }
                }
                self.open = Some(open);
            }
            Err(err) => {
                self.open = None;
                self.load_error = Some((path.to_string(), err.to_string()));
            }
        }
    }

    /// The selected item.
    pub fn item(&self) -> Option<&AudioItem> {
        let open = self.open.as_ref()?;
        open.items.get(open.selected)
    }

    /// Selects item `i`.
    pub fn select(&mut self, i: usize) {
        if let Some(open) = self.open.as_mut()
            && i < open.items.len()
            && i != open.selected
        {
            open.selected = i;
            open.pcm = None;
            open.pcm_failed = None;
            open.pending_save = None;
            open.original = None;
            open.peaks = None;
            open.form = None;
            open.cursor = None;
            open.view = None;
            open.source_wave = None;
            open.listen_tracks.clear();
            open.import_target = Target::Whole;
            open.pending_file = None;
            // a spectrogram of the item before is dropped, which cancels it
            open.spectrum = None;
            // what plays a wave is the item's own
            open.played = None;
        }
    }

    /// Samples between the places the open stream's loop may start at (`None` for anything else).
    pub fn loop_step(&self) -> Option<u32> {
        self.open
            .as_ref()?
            .facts
            .as_ref()
            .and_then(citrustool::front::audio::loop_step)
    }

    /// Whether track `t` of the selected item is listened to.
    pub fn listens_to(&self, t: usize) -> bool {
        self.open
            .as_ref()
            .and_then(|o| o.listen_tracks.get(t).copied())
            .unwrap_or(true)
    }

    /// Turns listening to track `t` on or off; the waveform follows.
    pub fn set_listen(&mut self, t: usize, on: bool) {
        let Some(n) = self.item().map(|i| i.tracks.len()) else {
            return;
        };
        if let Some(open) = self.open.as_mut() {
            open.listen_tracks.resize(n, true);
            if let Some(v) = open.listen_tracks.get_mut(t) {
                *v = on;
            }
            open.peaks = None;
        }
    }

    /// `pcm` of the selected item as stereo of the tracks listened to, as the game mixes them.
    pub fn mixed(&self, pcm: &[Vec<i16>]) -> Vec<Vec<i16>> {
        let Some(item) = self.item() else {
            return Vec::new();
        };
        let chosen: Vec<bool> = (0..item.tracks.len()).map(|t| self.listens_to(t)).collect();
        let tracks = if item.tracks.len() > 1 {
            item.tracks.as_slice()
        } else {
            &[]
        };
        let mut mixed = citrustool_audio::edit::mix(pcm, tracks, &item.track_volumes, &chosen);
        // the pictures of a video go on after its sound
        let sound = mixed.first().map_or(0, Vec::len);
        let long = self.with_pictures(sound, item.rate);
        mixed.iter_mut().for_each(|c| c.resize(long, 0));
        mixed
    }

    /// How many samples at `rate` the open file plays whose sound has `sound`: as many as the
    /// pictures last, if it is a video.
    pub fn with_pictures(&self, sound: usize, rate: u32) -> usize {
        let screening = self.open.as_ref().and_then(|o| o.screening.as_ref());
        let pictures = screening.map_or(0.0, |s| s.film.length() * f64::from(rate));
        // a sound that is over ten minutes early is no mistake of seconds
        let most = sound.saturating_add(600 * rate as usize);
        sound.max((pictures.ceil() as usize).min(most))
    }

    /// Whether the selected item's samples cannot be decoded.
    pub fn undecoded(&self) -> bool {
        (self.open.as_ref()).is_some_and(|o| o.pcm_failed == Some(o.selected))
    }

    /// The selected item's samples now (decoded once).
    pub fn pcm(&mut self) -> Option<Arc<Vec<Vec<i16>>>> {
        let item = self.item()?.clone();
        let open = self.open.as_mut()?;
        if let Some((i, pcm)) = &open.pcm
            && *i == open.selected
        {
            return Some(pcm.clone());
        }
        if open.pcm_failed == Some(open.selected) {
            return None;
        }
        // the spectrum's worker decodes this item: its samples are waited for, not decoded twice
        let from_worker = open
            .spectrum
            .as_ref()
            .filter(|r| r.selected == open.selected && r.decodes)
            .and_then(|r| r.decoded.lock().ok().map(|d| d.clone()));
        let decoded = match from_worker {
            Some(None) => return None,
            Some(Some(done)) => done,
            // a panic is a failed decode too
            None => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (self.decoder)(&self.audio, &item)
            }))
            .unwrap_or_else(|_| Err("the decoder stopped".into()))
            .map(Arc::new),
        };
        match decoded {
            Ok(pcm) => {
                open.pcm = Some((open.selected, pcm.clone()));
                if let Some(out) = open.pending_save.take() {
                    self.write_wav(&item, &pcm, &out);
                }
                Some(pcm)
            }
            Err(err) => {
                open.pcm_failed = Some(open.selected);
                open.pending_save = None;
                self.status = Some(Status::Error(format!("Cannot decode {}: {err}", item.name)));
                None
            }
        }
    }

    /// True while the spectrum's worker decodes the selected item.
    pub fn decoding(&self) -> bool {
        self.open.as_ref().is_some_and(|o| {
            o.spectrum
                .as_ref()
                .filter(|r| r.selected == o.selected && r.decodes)
                .is_some_and(|r| r.decoded.lock().is_ok_and(|d| d.is_none()))
        })
    }

    /// The selected item's samples as unpacked.
    pub fn original(&mut self) -> Option<Arc<Vec<Vec<i16>>>> {
        let item = self.item()?.clone();
        let open = self.open.as_mut()?;
        if let Some((i, pcm)) = &open.original
            && *i == open.selected
        {
            return Some(pcm.clone());
        }
        let pcm = Arc::new(self.audio.original_pcm(&item).ok()?);
        open.original = Some((open.selected, pcm.clone()));
        Some(pcm)
    }

    /// The selected item's waveform.
    pub fn peaks(&mut self) -> Option<Vec<(f32, f32)>> {
        if let Some(open) = &self.open
            && let Some((i, p)) = &open.peaks
            && *i == open.selected
        {
            return Some(p.clone());
        }
        let pcm = self.pcm()?;
        let p = peaks(&self.mixed(&pcm), PEAKS);
        let open = self.open.as_mut()?;
        open.peaks = Some((open.selected, p.clone()));
        Some(p)
    }

    /// The selected item's audio before edits: its last import, else what the file holds.
    pub fn source(&mut self) -> Option<Audio> {
        let item = self.item()?.clone();
        if let Some(a) = self.audio.source(&item) {
            return Some(a);
        }
        let pcm = self.original()?;
        // without an import, the edits start from the file as unpacked, loop included
        let looping = self
            .audio
            .unpacked(&item)
            .map_or(item.looping, |u| u.looping);
        Some(Audio {
            rate: item.rate,
            channels: pcm
                .iter()
                .map(|c| c.iter().map(|&v| f32::from(v) / 32768.0).collect())
                .collect(),
            looping: looping.map(|(s, e)| (s as usize, e as usize)),
        })
    }

    /// The expert form for the selected item, filled from its source when first needed.
    pub fn form(&mut self) -> Option<&mut EditForm> {
        let key = self.item()?.key();
        let fresh = self
            .open
            .as_ref()?
            .form
            .as_ref()
            .is_none_or(|f| f.key != key);
        if fresh {
            let item = self.item()?.clone();
            let len = self.source().map_or(item.samples as usize, |a| a.len());
            let mut form = EditForm::of(&item, len);
            if let Some(a) = self.source() {
                form.looping = a.looping.is_some();
                form.loop_range = a.looping.unwrap_or((0, len));
            }
            let open = self.open.as_mut()?;
            open.form_fresh = Some(form.clone());
            open.form = Some(form);
        }
        self.open.as_mut()?.form.as_mut()
    }

    /// The expert waveforms: the length of the selected item's source and the peaks of each
    /// channel of its part `view` (all of it when `None`), mixed as listened to.
    pub fn source_peaks(&mut self, view: Option<(usize, usize)>) -> Option<(usize, Vec<Peaks>)> {
        let open = self.open.as_ref()?;
        let (selected, tracks) = (open.selected, open.listen_tracks.clone());
        let fresh = open
            .source_wave
            .as_ref()
            .is_none_or(|w| w.selected != selected || w.tracks != tracks);
        if fresh {
            let a = self.source()?;
            let pcm: Vec<Vec<i16>> = a
                .channels
                .iter()
                .map(|c| c.iter().map(|&v| (v * 32767.0) as i16).collect())
                .collect();
            let pcm = self.mixed(&pcm);
            let levels = pcm
                .iter()
                .map(|c| citrustool_audio::inspect::levels(c))
                .collect();
            self.open.as_mut()?.source_wave = Some(SourceWave {
                selected,
                tracks,
                pcm,
                peaks: None,
                levels,
            });
        }
        let wave = self.open.as_mut()?.source_wave.as_mut()?;
        let len = wave.pcm.first().map_or(0, Vec::len);
        let view = view.unwrap_or((0, len));
        if wave.peaks.as_ref().is_none_or(|(v, _)| *v != view) {
            let each = wave
                .pcm
                .iter()
                .map(|c| peaks_of(std::slice::from_ref(c), view, PEAKS))
                .collect();
            wave.peaks = Some((view, each));
        }
        Some((len, wave.peaks.as_ref()?.1.clone()))
    }

    /// Each channel's level of the expert waveforms (after [`AudioPane::source_peaks`]).
    pub fn source_levels(&self) -> Option<&[Levels]> {
        let open = self.open.as_ref()?;
        let wave = open
            .source_wave
            .as_ref()
            .filter(|w| w.selected == open.selected)?;
        Some(&wave.levels)
    }

    /// A click on a waveform at sample `at`: the next play starts there, and what plays of the
    /// selected item now (`playing`, the player's key) goes on from there. Returns where the
    /// player should go, in the samples it plays.
    pub fn click_at(&mut self, at: usize, playing: Option<&str>) -> Option<usize> {
        let key = self.item()?.key();
        let open = self.open.as_mut()?;
        open.cursor = Some(at);
        let playing = playing?;
        if playing == format!("{key}#preview") {
            // the preview starts at the trim start
            let start = open.form.as_ref().map_or(0, |f| f.trim.0);
            Some(at.saturating_sub(start))
        } else if playing == key || playing == format!("{key}#original") {
            Some(at)
        } else {
            None
        }
    }

    /// The selected item's source with the form's edits, as it would be written.
    pub fn preview(&mut self) -> Option<edit::Prepared> {
        let audio = self.source()?;
        let e = self.form()?.edit();
        edit::apply(&audio, &e).ok()
    }

    /// The file was written: read it again, keep the selection.
    fn reload(&mut self) {
        let Some(path) = self.open.as_ref().map(|o| o.path.clone()) else {
            return;
        };
        if let Some(open) = self.open.as_mut() {
            open.stamp = None;
        }
        self.choose(&path);
        if let Some(open) = self.open.as_mut() {
            open.pcm = None;
            open.original = None;
            open.peaks = None;
            open.form = None;
            open.cursor = None;
            open.view = None;
            open.source_wave = None;
        }
    }

    /// Writes the form's edits into the file.
    pub fn apply_edits(&mut self) {
        let (Some(item), Some(e)) = (self.item().cloned(), self.form().map(|f| f.edit())) else {
            return;
        };
        self.wrote = true;
        self.status = Some(match self.audio.edit(&item, &e) {
            Ok(()) => Status::Info(format!("Wrote {} with the edits", item.name)),
            Err(err) => Status::Error(format!("Not written: {err}")),
        });
        self.reload();
    }

    /// Replaces the selected item with the audio file at `path`.
    pub fn import_source(&mut self, path: &std::path::Path, placement: Placement) {
        let Some(item) = self.item().cloned() else {
            return;
        };
        let read = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                let ext = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase());
                citrustool_audio::decode::read(&bytes, ext.as_deref()).map_err(|e| e.to_string())
            })
            .and_then(|audio| {
                self.audio
                    .replace_placed(&item, &audio, &Edit::default(), placement)
                    .map_err(|e| e.to_string())
            });
        let what = match placement.target {
            Target::Track(t) => format!("track {} of {}", t + 1, item.name),
            Target::Whole => item.name.clone(),
        };
        self.wrote = true;
        self.status = Some(match read {
            Ok(()) => Status::Info(format!(
                "Replaced {what} with {}",
                path.file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            )),
            Err(err) => Status::Error(format!("Not replaced: {err}")),
        });
        self.reload();
    }

    /// The simple view's replace: the selected item becomes the audio file at `file`, converted
    /// to its rate, channels and loop. A stream of several tracks first asks what happens to the
    /// other tracks (`pending_file`).
    pub fn replace_with(&mut self, file: &std::path::Path) {
        let several = self.item().is_some_and(|i| i.tracks.len() > 1);
        if several {
            if let Some(open) = self.open.as_mut() {
                open.pending_file = Some(file.to_path_buf());
            }
        } else {
            self.import_source(file, Placement::default());
        }
    }

    /// Writes the selected item, decoded as the file holds it now, as a WAV at `out` (its loop
    /// in the WAV's sampler chunk).
    pub fn save_wav(&mut self, out: &std::path::Path) {
        if self.decoding() {
            // written when the worker hands the samples over
            let name = self.item().map(|i| i.name.clone()).unwrap_or_default();
            if let Some(open) = self.open.as_mut() {
                open.pending_save = Some(out.to_path_buf());
            }
            self.status = Some(Status::Info(format!("Saving {name} once it is decoded…")));
            return;
        }
        let (Some(item), Some(pcm)) = (self.item().cloned(), self.pcm()) else {
            return;
        };
        self.write_wav(&item, &pcm, out);
    }

    fn write_wav(&mut self, item: &AudioItem, pcm: &[Vec<i16>], out: &std::path::Path) {
        let looping = item.looping.map(|(a, b)| (a as usize, b as usize));
        let bytes = citrustool_audio::wav::write(item.rate, pcm, looping);
        let file = out
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        self.status = Some(match std::fs::write(out, bytes) {
            Ok(()) => Status::Info(format!("Saved {} as {file}", item.name)),
            Err(err) => Status::Error(format!("Not saved: {err}")),
        });
    }

    /// Writes the sequence or bank `name` of the sound archive at `path`, or the sequence that is
    /// the file at `path`, for other programs: a sequence as MIDI at `out`, and the SoundFont it
    /// plays with beside it under the same name (one that is there already stays).
    pub fn save_midi(&mut self, path: &str, name: Option<&str>, out: &std::path::Path) {
        let shown = |p: &std::path::Path| {
            p.file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
        };
        let write = || -> Result<Vec<String>, String> {
            let bytes = self.audio.bytes(path).map_err(|e| e.to_string())?;
            let files = citrustool::front::audio::midi_files(&bytes, path, name, &[])
                .map_err(|e| e.to_string())?;
            let mut said = Vec::new();
            for (n, f) in files.iter().enumerate() {
                let to = match n {
                    0 => out.to_path_buf(),
                    _ => out.with_extension("sf2"),
                };
                let there = n > 0 && to.exists();
                if there && std::fs::read(&to).ok().as_ref() != Some(&f.bytes) {
                    said.push(format!("{} was there already and stays", shown(&to)));
                    continue;
                }
                std::fs::write(&to, &f.bytes).map_err(|e| format!("{}: {e}", shown(&to)))?;
                said.push(format!("Saved {}", shown(&to)));
                said.extend(f.notes.iter().cloned());
            }
            Ok(said)
        };
        self.status = Some(match write() {
            Ok(said) => Status::Info(said.join("; ")),
            Err(err) => Status::Error(format!("Not saved: {err}")),
        });
    }

    /// Where [`AudioPane::export_midi`] writes.
    pub fn midi_folder(&self) -> Option<PathBuf> {
        let folder = self.file_folder()?;
        let name = folder.file_name()?.to_string_lossy().into_owned();
        Some(folder.with_file_name(format!("{name} MIDI")))
    }

    /// Writes all sequences of the open sound archive as MIDI, with their SoundFonts, to
    /// [`AudioPane::midi_folder`]; a folder that is not empty is left alone. With `threads`, off
    /// the UI thread; [`AudioPane::midi_runs`] says when it is done.
    pub fn export_midi(&mut self, threads: bool) {
        if self.midi.is_some() {
            return;
        }
        let (Some(open), Some(out)) = (self.open.as_ref(), self.midi_folder()) else {
            return;
        };
        if out.exists() && std::fs::read_dir(&out).is_ok_and(|mut d| d.next().is_some()) {
            self.status = Some(Status::Error(format!(
                "{} is not empty: move or delete it first",
                out.display()
            )));
            return;
        }
        let run = MidiRun::default();
        let (cancel, slot) = (run.cancel.clone(), run.slot.clone());
        self.midi = Some(run);
        self.status = None;
        let (audio, path) = (self.audio.clone(), open.path.clone());
        let work = move || {
            let write = || {
                let bytes = audio.bytes(&path)?;
                citrustool::front::audio::midi_folder(&bytes, &out, &[], &cancel)
            };
            // a panic ends the run with an error rather than the view waiting
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(write));
            let said = match done {
                Ok(Ok(lines)) => {
                    let mut text = lines[0].replacen("wrote", "Wrote", 1);
                    if lines.len() > 1 {
                        text.push_str(&format!(
                            "; {} more, the first {}",
                            lines.len() - 1,
                            lines[1]
                        ));
                    }
                    Status::Info(text)
                }
                Ok(Err(citrustool_audio::AudioError::Cancelled)) => {
                    Status::Info("Stopped: no MIDI files were written".into())
                }
                Ok(Err(err)) => Status::Error(format!("Not exported: {err}")),
                Err(_) => Status::Error("Not exported: the sequences could not be read".into()),
            };
            if let Ok(mut s) = slot.lock() {
                *s = Some(said);
            }
        };
        if threads {
            std::thread::spawn(work);
        } else {
            work();
            self.midi_runs();
        }
    }

    /// Whether an [`AudioPane::export_midi`] runs; one that is done leaves what it says in
    /// [`AudioPane::status`].
    pub fn midi_runs(&mut self) -> bool {
        let Some(run) = &self.midi else {
            return false;
        };
        let said = match run.slot.lock() {
            Ok(mut s) => s.take(),
            Err(_) => Some(Status::Error("Not exported".into())),
        };
        if said.is_none() {
            return true;
        }
        self.status = said;
        self.midi = None;
        false
    }

    /// Whether an [`AudioPane::export_midi`] was running when last asked.
    pub(crate) fn writes_midi(&self) -> bool {
        self.midi.is_some()
    }

    /// An export that runs until its slot is filled.
    #[cfg(test)]
    pub(crate) fn midi_waiting(
        &mut self,
    ) -> (citrus_core::output::Cancel, Arc<Mutex<Option<Status>>>) {
        let run = MidiRun::default();
        let parts = (run.cancel.clone(), run.slot.clone());
        self.midi = Some(run);
        parts
    }

    /// Stops a running [`AudioPane::export_midi`] after the song it writes.
    pub fn stop_midi(&mut self) {
        if let Some(run) = &self.midi {
            run.cancel.cancel();
        }
    }

    /// Starts the spectrogram of the selected item, as the file holds it now, unless one ran or
    /// runs for it. With `threads`, off the UI thread.
    pub fn start_spectrum(&mut self, threads: bool) {
        self.start_spectrum_with(threads, spectrograms);
    }

    /// [`AudioPane::start_spectrum`] with `work` (the channels, the rate, whether to go on; None
    /// once told to stop). A panic in it ends the run with an error, so the view never waits.
    pub fn start_spectrum_with(
        &mut self,
        threads: bool,
        work: impl FnOnce(&[Vec<i16>], u32, &dyn Fn() -> bool) -> Option<Vec<Spectrogram>>
        + Send
        + 'static,
    ) {
        let Some(selected) = self.open.as_ref().map(|o| o.selected) else {
            return;
        };
        if self
            .open
            .as_ref()
            .and_then(|o| o.spectrum.as_ref())
            .is_some_and(|s| s.selected == selected)
        {
            return;
        }
        let Some(item) = self.item().cloned() else {
            return;
        };
        let rate = item.rate;
        let cancel = Arc::new(AtomicBool::new(false));
        let decoded = Arc::new(Mutex::new(None));
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if open.pcm_failed == Some(selected) {
            // kept, so the decode is not tried again every frame
            open.spectrum = Some(SpectrumRun {
                selected,
                cancel,
                slot: Arc::new(Mutex::new(Some(Err("the audio does not decode".into())))),
                decoded,
                decodes: false,
                textures: None,
            });
            return;
        }
        // samples not decoded yet are decoded by the worker too, off the UI thread
        let cached = open
            .pcm
            .as_ref()
            .filter(|(i, _)| *i == selected)
            .map(|(_, p)| p.clone());
        let decodes = cached.is_none();
        let (audio, decoder) = (self.audio.clone(), self.decoder);
        let slot = Arc::new(Mutex::new(None));
        let run = {
            let (slot, cancel, decoded) = (slot.clone(), cancel.clone(), decoded.clone());
            move || {
                let pcm = match cached {
                    Some(pcm) => pcm,
                    // a panic is a failed decode, not a view waiting for ever
                    None => match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        decoder(&audio, &item)
                    }))
                    .unwrap_or_else(|_| Err("the decoder stopped".into()))
                    {
                        Ok(pcm) => {
                            let pcm = Arc::new(pcm);
                            if let Ok(mut d) = decoded.lock() {
                                *d = Some(Ok(pcm.clone()));
                            }
                            pcm
                        }
                        Err(err) => {
                            // the view takes the failure from here, without decoding again
                            if let Ok(mut d) = decoded.lock() {
                                *d = Some(Err(err.clone()));
                            }
                            if let Ok(mut s) = slot.lock() {
                                *s = Some(Err(format!("the audio does not decode: {err}")));
                            }
                            return;
                        }
                    },
                };
                let go_on = || !cancel.load(Ordering::Relaxed);
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    work(&pcm, rate, &go_on)
                }));
                let result = match result {
                    Ok(Some(s)) => Ok(Arc::new(s)),
                    // cancelled: nobody waits for it
                    Ok(None) => return,
                    Err(_) => Err("the spectrum could not be worked out".to_string()),
                };
                if let Ok(mut s) = slot.lock() {
                    *s = Some(result);
                }
            }
        };
        if let Some(open) = self.open.as_mut() {
            open.spectrum = Some(SpectrumRun {
                selected,
                cancel,
                slot,
                decoded,
                decodes,
                textures: None,
            });
        }
        if threads {
            std::thread::spawn(run);
        } else {
            run();
        }
    }

    /// The selected item's spectrogram: None while none runs for it, Some(None) while it runs.
    pub fn spectra(&self) -> Option<Option<Spectra>> {
        let open = self.open.as_ref()?;
        let run = open
            .spectrum
            .as_ref()
            .filter(|s| s.selected == open.selected)?;
        Some(match run.slot.lock() {
            Ok(s) => s.clone(),
            Err(_) => Some(Err("the spectrum could not be worked out".into())),
        })
    }

    /// Drops a spectrogram still running (another tab, the view left); one done is kept.
    pub fn cancel_spectrum(&mut self) {
        if self.spectra() == Some(None)
            && let Some(open) = self.open.as_mut()
        {
            open.spectrum = None;
        }
    }

    /// Starts reading which streams the project's sound archives name, unless it ran; with
    /// `threads`, off the UI thread. `work` gets the project folder.
    pub fn scan_players_with(
        &mut self,
        threads: bool,
        work: impl FnOnce(&std::path::Path) -> StreamUsers + Send + 'static,
    ) {
        if self.stream_users.is_some() {
            return;
        }
        let slot = Arc::new(Mutex::new(None));
        self.stream_users = Some(slot.clone());
        let project = self.project.clone();
        let run = move || {
            // a panic leaves the list empty rather than the view waiting
            let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&project)))
                .unwrap_or_default();
            if let Ok(mut s) = slot.lock() {
                *s = Some(found);
            }
        };
        if threads {
            std::thread::spawn(run);
        } else {
            run();
        }
    }

    /// What plays the open file, once known: for a stream the sounds of the project's sound
    /// archives that name it ("game.bcsar, BGM_TOWN"), for a wave in an archive the sounds and
    /// banks that use the selected wave; empty when none is known, an error when the lookup
    /// failed. `None` while the archives are read (started here, off the UI thread with
    /// `threads`).
    pub fn played_by(&mut self, threads: bool) -> Option<Result<&[String], &str>> {
        let (path, holder, known) = self
            .open
            .as_ref()
            .map(|o| (o.path.clone(), o.holder, o.played.is_some()))?;
        if !known {
            let played = if holder == Holder::Stream {
                self.scan_players_with(threads, stream_users);
                match self.stream_users.as_ref()?.lock() {
                    Ok(slot) => {
                        let found = slot.clone()?;
                        let lower = path.to_ascii_lowercase();
                        Ok(found
                            .into_iter()
                            .filter(|(named, _)| lower.ends_with(named.as_str()))
                            .map(|(_, who)| who)
                            .collect())
                    }
                    // the reading broke off: said once, not waited for
                    Err(_) => Err("The sound archives could not be read.".to_string()),
                }
            } else {
                Ok(self.item().map(|i| i.used_by.clone()).unwrap_or_default())
            };
            self.open.as_mut()?.played = Some(played);
        }
        self.open
            .as_ref()?
            .played
            .as_ref()
            .map(|r| r.as_deref().map_err(String::as_str))
    }

    /// Puts the open file back as unpacked.
    pub fn restore(&mut self) {
        let Some(path) = self.open.as_ref().map(|o| o.path.clone()) else {
            return;
        };
        self.wrote = true;
        let audio = &self.audio;
        let said =
            citrustool::front::restore_said_by(&self.project, &path, "CitrusTool-Audio", || {
                audio.restore(&path)
            });
        self.status = Some(match said {
            Ok(line) => Status::Info(line.trim().to_string()),
            Err(err) => Status::Error(format!("Not restored: {err}")),
        });
        self.reload();
    }

    /// The open file's own folder in "<project> audio" next to the project.
    pub fn file_folder(&self) -> Option<PathBuf> {
        let open = self.open.as_ref()?;
        let name = self
            .project
            .file_name()
            .map_or_else(|| "project".into(), |n| n.to_string_lossy().into_owned());
        let file = open.path.rsplit('/').next().unwrap_or(&open.path);
        Some(
            self.project
                .parent()
                .unwrap_or(&self.project)
                .join(format!("{name} audio"))
                .join(file),
        )
    }

    /// Exports the open file's items to [`AudioPane::file_folder`]; a folder that is not empty is
    /// left alone.
    pub fn export_file(&mut self) {
        let (Some(open), Some(out)) = (self.open.as_ref(), self.file_folder()) else {
            return;
        };
        if out.exists() && std::fs::read_dir(&out).is_ok_and(|mut d| d.next().is_some()) {
            self.status = Some(Status::Error(format!(
                "{} is not empty: its WAVs may hold your edits; import or move them first",
                out.display()
            )));
            return;
        }
        let filter = Filter {
            prefix: Some(open.path.clone()),
            ..Filter::default()
        };
        self.status = Some(
            match folder::export(&self.audio, &filter, &out, &Default::default()) {
                Ok(report) => Status::Info(format!(
                    "Exported {} to {}",
                    count(report.items, "item", "items"),
                    out.display()
                )),
                Err(err) => Status::Error(format!("Not exported: {err}")),
            },
        );
    }

    /// Imports the changed files of [`AudioPane::file_folder`]: a check first (kept in
    /// `checked`), then with `apply` the writing.
    pub fn import_file(&mut self, apply: bool, others: Option<Others>) {
        let (Some(path), Some(dir)) = (
            self.open.as_ref().map(|o| o.path.clone()),
            self.file_folder(),
        ) else {
            return;
        };
        self.checked = None;
        if !dir.join(folder::MANIFEST).is_file() {
            self.status = Some(Status::Error(format!(
                "Nothing to import: Export this file first, edit its WAVs in {}, then Import",
                dir.display()
            )));
            return;
        }
        let report = match folder::import(&self.audio, &dir, apply, others, &Default::default()) {
            Ok(report) => report,
            Err(err) => {
                self.status = Some(Status::Error(format!("Not imported: {err}")));
                return;
            }
        };
        let changes = count(report.changes.len(), "change", "changes");
        let mut line = if apply {
            format!("Imported {changes}")
        } else if report.changes.is_empty() {
            format!("No changed audio files in {}", dir.display())
        } else {
            let names: Vec<&str> = report
                .changes
                .iter()
                .take(5)
                .map(|c| c.1.as_str())
                .collect();
            format!("{changes} ready: {}", names.join(", "))
        };
        for (file, why) in &report.refused {
            line.push_str(&format!("\nrefused: {file}: {why}"));
        }
        self.status = Some(if report.refused.is_empty() {
            Status::Info(line)
        } else {
            Status::Error(line)
        });
        if apply {
            self.wrote = true;
            self.reload();
        } else if !report.changes.is_empty() {
            self.checked = Some((path, report));
        }
    }
}

/// What [`stream_users`] finds: ("/path/they/name", "archive, sound").
pub type StreamUsers = Vec<(String, String)>;

/// The streams the sound archives of the project at `project` name: ("/path/they/name" in lower
/// case, "archive, sound"), to match the end of a stream's path.
pub fn stream_users(project: &std::path::Path) -> StreamUsers {
    let Ok(audio) = AudioProject::open(project) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for file in audio.loose_files() {
        if file.holder != Holder::Archive {
            continue;
        }
        let Ok(bytes) = std::fs::read(project.join(&file.path)) else {
            continue;
        };
        let Ok(archive) = citrustool_audio::csar::read(&bytes) else {
            continue;
        };
        let name = file.path.rsplit('/').next().unwrap_or(&file.path);
        for (n, sound) in archive.sounds.iter().enumerate() {
            let entry = archive.files.get((sound.file & 0x00FF_FFFF) as usize);
            if let Some(citrustool_audio::csar::FileData::External(named)) = entry.map(|e| &e.data)
            {
                let named = named.trim_start_matches("./").trim_start_matches('/');
                if named.is_empty() {
                    continue;
                }
                let who = sound.name.clone().unwrap_or_else(|| format!("sound {n}"));
                out.push((
                    format!("/{}", named.to_ascii_lowercase()),
                    format!("{name}, {who}"),
                ));
            }
        }
    }
    out
}

/// The expert tabs of a sound archive or a wave archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArchiveTab {
    #[default]
    Sounds,
    File,
}

impl ArchiveTab {
    pub const ALL: [ArchiveTab; 2] = [ArchiveTab::Sounds, ArchiveTab::File];

    pub fn label(self) -> &'static str {
        match self {
            ArchiveTab::Sounds => "Sounds",
            ArchiveTab::File => "File",
        }
    }

    /// The tab `step` places on, going round.
    pub fn step(self, step: isize) -> ArchiveTab {
        let at = ArchiveTab::ALL.iter().position(|t| *t == self).unwrap_or(0) as isize;
        let n = ArchiveTab::ALL.len() as isize;
        ArchiveTab::ALL[(at + step).rem_euclid(n) as usize]
    }
}

/// The expert tabs of a stream or a single wave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StreamTab {
    #[default]
    Wave,
    Spectrum,
    File,
}

impl StreamTab {
    pub const ALL: [StreamTab; 3] = [StreamTab::Wave, StreamTab::Spectrum, StreamTab::File];

    pub fn label(self) -> &'static str {
        match self {
            StreamTab::Wave => "Wave and stream",
            StreamTab::Spectrum => "Spectrum and regions",
            StreamTab::File => "File",
        }
    }

    /// The tab `step` places on (Ctrl Tab is 1, Ctrl Shift Tab -1), going round.
    pub fn step(self, step: isize) -> StreamTab {
        let at = StreamTab::ALL.iter().position(|t| *t == self).unwrap_or(0) as isize;
        let n = StreamTab::ALL.len() as isize;
        StreamTab::ALL[(at + step).rem_euclid(n) as usize]
    }
}

/// `at` moved onto the nearest start of a block of `block` samples.
pub fn snap_to_block(at: usize, block: usize) -> usize {
    if block == 0 {
        return at;
    }
    (at + block / 2) / block * block
}

/// Where the writer puts a loop start of `at`: the next start of a block of `block` samples.
pub fn written_loop_start(at: usize, block: usize) -> usize {
    if block == 0 {
        return at;
    }
    at.div_ceil(block) * block
}

/// An item's samples, channel by channel.
pub type Samples = Arc<Vec<Vec<i16>>>;

/// A spectrogram run's result: one spectrogram per channel, or why there is none.
pub type Spectra = Result<Arc<Vec<Spectrogram>>, String>;

/// An export of a sound archive's sequences; dropping it (the project closed) stops it between
/// two songs.
#[derive(Default)]
struct MidiRun {
    cancel: citrus_core::output::Cancel,
    /// What it did, once it is done.
    slot: Arc<Mutex<Option<Status>>>,
}

impl Drop for MidiRun {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// A spectrogram run on one item; dropping it (another item, another file, a write) cancels it
/// between two frames.
pub struct SpectrumRun {
    /// For which item.
    pub selected: usize,
    pub cancel: Arc<AtomicBool>,
    slot: Arc<Mutex<Option<Spectra>>>,
    /// The samples the worker decoded (or why it could not), when none were cached; taken by
    /// [`AudioPane::pcm`].
    decoded: Arc<Mutex<Option<Result<Samples, String>>>>,
    /// True when the worker decodes the item itself.
    decodes: bool,
    /// The result drawn: on a log scale or not, in which colour ramp (it follows the seed and
    /// theme), one texture per channel.
    pub textures: Option<(bool, [Color32; 3], Vec<egui::TextureHandle>)>,
}

impl Drop for SpectrumRun {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// The spectrogram's window, in samples.
pub const SPECTRUM_WINDOW: usize = 1024;
/// The most columns a spectrogram has: with 513 bins of 4 bytes, about 4 MiB a channel however
/// long it is.
pub const SPECTRUM_FRAMES: usize = 2048;
/// Rows of a spectrogram's picture.
pub const SPECTRUM_ROWS: usize = 256;
/// The levels a spectrogram's picture spans, in dB below full scale.
pub const SPECTRUM_RANGE_DB: f32 = 96.0;
/// The lowest frequency the log scale shows, in Hz.
pub const LOG_FLOOR_HZ: f32 = 20.0;

/// The hop between spectrogram columns for a channel of `len` samples.
pub fn spectrum_hop(len: usize) -> usize {
    (len / SPECTRUM_FRAMES).max(SPECTRUM_WINDOW / 4)
}

/// The spectrogram of each channel of `pcm`; None once `go_on` says no.
pub fn spectrograms(
    pcm: &[Vec<i16>],
    rate: u32,
    go_on: &dyn Fn() -> bool,
) -> Option<Vec<Spectrogram>> {
    let hop = spectrum_hop(pcm.first().map_or(0, Vec::len));
    let stop = || !go_on();
    pcm.iter()
        .map(|c| citrustool_audio::spectrum::spectrogram(c, rate, SPECTRUM_WINDOW, hop, &stop))
        .collect()
}

/// The frequency at height `frac` (0 at the bottom, 1 at the top) of a spectrogram up to
/// `nyquist` Hz, on a log scale from [`LOG_FLOOR_HZ`] or linear from 0.
pub fn frequency_at(frac: f32, nyquist: f32, log: bool) -> f32 {
    let frac = frac.clamp(0.0, 1.0);
    if log && nyquist > LOG_FLOOR_HZ {
        LOG_FLOOR_HZ * (nyquist / LOG_FLOOR_HZ).powf(frac)
    } else {
        frac * nyquist
    }
}

/// The colour of a level `db` (dB below full scale) between `quiet` and `loud`: the loudest
/// [`SPECTRUM_RANGE_DB`] go from one to the other through `middle`.
pub fn level_colour(db: f32, ramp: [Color32; 3]) -> Color32 {
    let t = ((db + SPECTRUM_RANGE_DB) / SPECTRUM_RANGE_DB).clamp(0.0, 1.0);
    let (a, b, u) = if t < 0.5 {
        (ramp[0], ramp[1], t * 2.0)
    } else {
        (ramp[1], ramp[2], t * 2.0 - 1.0)
    };
    // premultiplied colours mix linearly, a veil of the dark look included
    let mix = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * u).round() as u8;
    Color32::from_rgba_premultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

/// `s` as a picture of [`SPECTRUM_ROWS`] rows (high frequencies at the top), one column per
/// frame, coloured by [`level_colour`].
pub fn spectrum_image(s: &Spectrogram, log: bool, ramp: [Color32; 3]) -> egui::ColorImage {
    let width = s.frames.max(1);
    let nyquist = s.rate as f32 / 2.0;
    let bins: Vec<usize> = (0..SPECTRUM_ROWS)
        .map(|row| {
            let frac = 1.0 - (row as f32 + 0.5) / SPECTRUM_ROWS as f32;
            let f = frequency_at(frac, nyquist, log);
            ((f / nyquist.max(1.0)) * s.bins.saturating_sub(1) as f32).round() as usize
        })
        .collect();
    let mut pixels = vec![ramp[0]; width * SPECTRUM_ROWS];
    for (row, &bin) in bins.iter().enumerate() {
        for frame in 0..s.frames {
            if let Some(&db) = s.db.get(frame * s.bins + bin.min(s.bins.saturating_sub(1))) {
                pixels[row * width + frame] = level_colour(db, ramp);
            }
        }
    }
    egui::ColorImage::new([width, SPECTRUM_ROWS], pixels)
}

/// What to listen to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listen {
    /// The selected item as the file holds it now.
    Now,
    /// As unpacked.
    Original,
    /// With the expert form's edits, before they are written.
    Preview,
}

/// Plays the pane's selected item through `player`.
pub fn listen(pane: &mut AudioPane, player: &mut crate::player::Player, how: Listen) {
    let Some(item) = pane.item().cloned() else {
        return;
    };
    let (pcm, looping, tag) = match how {
        Listen::Now => (
            pane.pcm(),
            item.looping.map(|(s, e)| (s as usize, e as usize)),
            "",
        ),
        Listen::Original => (pane.original(), None, "#original"),
        Listen::Preview => match pane.preview() {
            Some(p) => (Some(Arc::new(p.pcm)), p.looping, "#preview"),
            None => (None, None, ""),
        },
    };
    if let Some(pcm) = pcm {
        let stereo = Arc::new(pane.mixed(&pcm));
        let key = format!("{}{tag}", item.key());
        player.play(key.clone(), stereo, item.rate, looping);
        // a click on the waveform said where to start
        if let Some(at) = pane.open.as_ref().and_then(|o| o.cursor)
            && let Some(at) = pane.click_at(at, Some(&key))
        {
            player.seek(at);
        }
    }
}

/// What the Audio card does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AudioTask {
    #[default]
    Export,
    Import,
}

/// The Audio card's fields and last results.
#[derive(Debug, Clone)]
pub struct AudioCard {
    pub task: AudioTask,
    pub output: String,
    pub only_changed: bool,
    pub streams: bool,
    pub effects: bool,
    /// Only this RomFS folder; all when empty.
    pub only_folder: String,
    pub folder: String,
    /// The last export: its project and line.
    pub exported: Option<(PathBuf, String)>,
    /// The last import: its project and folder, the report, and whether it was applied.
    pub import: Option<(PathBuf, String, ImportReport, bool)>,
}

impl Default for AudioCard {
    fn default() -> Self {
        AudioCard {
            task: AudioTask::default(),
            output: String::new(),
            only_changed: false,
            streams: true,
            effects: true,
            only_folder: String::new(),
            folder: String::new(),
            exported: None,
            import: None,
        }
    }
}

/// What a finished Audio card job hands back.
#[derive(Debug, Clone)]
pub enum AudioDone {
    Exported(PathBuf, String),
    Imported(PathBuf, String, ImportReport, bool),
}

impl GuiState {
    /// The selected project's audio pane, opened when first needed.
    pub fn audio_pane(&mut self) -> Option<&mut AudioPane> {
        let project = self.text_project()?;
        if !self.audio_panes.iter().any(|t| t.project == project) {
            let pane = AudioPane::open(&project).ok()?;
            // one that still saves something stays
            while self.audio_panes.len() >= PANES
                && let Some(i) = self.audio_panes.iter().position(|t| !t.saves())
            {
                self.audio_panes.remove(i);
            }
            self.audio_panes.push(pane);
        }
        self.audio_panes.iter_mut().find(|t| t.project == project)
    }

    fn audio_start(
        &mut self,
        what: String,
        f: impl FnOnce(&citrus_core::output::Cancel) -> anyhow::Result<AudioDone> + Send + 'static,
    ) {
        let slot = self.audio_slot.clone();
        self.audio_job = true;
        self.start(what, move |cancel| {
            let done = f(cancel)?;
            let text = match &done {
                AudioDone::Exported(_, line) => line.clone(),
                AudioDone::Imported(_, _, report, applied) => {
                    if *applied {
                        format!(
                            "Imported: {} written",
                            count(report.written.len(), "file", "files")
                        )
                    } else {
                        format!(
                            "Checked: {} change",
                            count(report.changes.len(), "item", "items")
                        )
                    }
                }
            };
            if let Ok(mut slot) = slot.lock() {
                *slot = Some(done);
            }
            Ok(citrustool::ops::Outcome {
                text: format!("{text}\n"),
                ..Default::default()
            })
        });
    }

    /// Exports the selected project's audio to the card's folder in the background.
    pub fn audio_export(&mut self) {
        let Some(project) = self.text_project() else {
            return;
        };
        let output = PathBuf::from(self.audio_card.output.trim());
        if output.as_os_str().is_empty() || !(self.audio_card.streams || self.audio_card.effects) {
            return;
        }
        let only = self
            .audio_card
            .only_folder
            .trim()
            .trim_matches('/')
            .to_string();
        let filter = Filter {
            prefix: None,
            romfs: (!only.is_empty()).then_some(only),
            only_changed: self.audio_card.only_changed,
            streams: self.audio_card.streams,
            effects: self.audio_card.effects,
        };
        self.audio_start("export the audio".into(), move |cancel| {
            let audio = AudioProject::open(&project)?;
            if output.exists() && std::fs::read_dir(&output)?.next().is_some() {
                anyhow::bail!("{} is not empty: choose a new folder", output.display());
            }
            let report = folder::export(&audio, &filter, &output, cancel)?;
            let mut line = format!(
                "Exported {} of {} to {}",
                count(report.items, "item", "items"),
                count(report.files, "file", "files"),
                output.display()
            );
            if !report.skipped.is_empty() {
                line.push_str(&format!(
                    " ({} could not be read)",
                    count(report.skipped.len(), "item", "items")
                ));
            }
            Ok(AudioDone::Exported(project, line))
        });
    }

    /// Checks (or with `apply` writes) the import of the card's folder in the background.
    pub fn audio_import(&mut self, apply: bool, others: Option<Others>) {
        let Some(project) = self.text_project() else {
            return;
        };
        let folder_path = self.audio_card.folder.trim().to_string();
        if folder_path.is_empty() {
            return;
        }
        let what = if apply {
            "import the audio"
        } else {
            "check the audio import"
        };
        self.audio_start(what.into(), move |cancel| {
            let audio = AudioProject::open(&project)?;
            let report = folder::import(
                &audio,
                std::path::Path::new(&folder_path),
                apply,
                others,
                cancel,
            )?;
            Ok(AudioDone::Imported(project, folder_path, report, apply))
        });
    }

    /// Runs the card's task (its primary button).
    pub fn run_audio_card(&mut self) {
        match self.audio_card.task {
            AudioTask::Export => self.audio_export(),
            AudioTask::Import => self.audio_import(false, None),
        }
    }

    /// Takes a finished Audio card job's result (from [`GuiState::tick`]).
    pub(crate) fn audio_done(&mut self) {
        let Some(done) = self.audio_slot.lock().ok().and_then(|mut s| s.take()) else {
            return;
        };
        match done {
            AudioDone::Exported(project, line) => {
                self.audio_card.exported = Some((project, line));
            }
            AudioDone::Imported(project, folder_path, report, applied) => {
                if applied {
                    for pane in self.audio_panes.iter_mut().filter(|t| t.project == project) {
                        pane.open = None;
                        pane.load_error = None;
                    }
                    if let Some(files) = self.files.as_mut().filter(|f| f.project == project) {
                        files.stamp = None;
                    }
                }
                self.audio_card.import = Some((project, folder_path, report, applied));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaks_of_a_range_cover_only_it() {
        let pcm = vec![vec![0i16, 16_384, -16_384, 0]];
        assert_eq!(peaks_of(&pcm, (2, 4), 2), vec![(-0.5, 0.0), (0.0, 0.0)]);
        // more columns than samples: each column shows the sample under it
        assert_eq!(peaks_of(&pcm, (1, 2), 2), vec![(0.0, 0.5), (0.0, 0.5)]);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        assert_eq!(zoom((0, 1000), 1000, 500, 0.5), (250, 750));
        assert_eq!(zoom((0, 1000), 1000, 0, 0.5), (0, 500));
        // never past the ends, never narrower than the minimum, never wider than the whole
        assert_eq!(zoom((900, 1000), 1000, 1000, 4.0), (600, 1000));
        assert_eq!(
            zoom((0, 100), 1000, 50, 0.01),
            (50 - MIN_VIEW / 2, 50 + MIN_VIEW / 2)
        );
        assert_eq!(zoom((0, 1000), 1000, 500, 8.0), (0, 1000));
        assert_eq!(pan((100, 300), 1000, -500), (0, 200));
        assert_eq!(pan((100, 300), 1000, 900), (800, 1000));
    }

    #[test]
    fn peaks_follow_the_samples() {
        let pcm = vec![vec![0i16, 16_384, -16_384, 0]];
        assert_eq!(peaks(&pcm, 2), vec![(0.0, 0.5), (-0.5, 0.0)]);
        assert!(peaks(&[], 4).is_empty());
    }

    #[test]
    fn loops_snap_to_the_nearest_block_and_are_written_on_the_next() {
        assert_eq!(snap_to_block(20_000, 14_336), 14_336);
        assert_eq!(snap_to_block(22_000, 14_336), 28_672);
        assert_eq!(snap_to_block(3_000, 14_336), 0);
        assert_eq!(written_loop_start(20_000, 14_336), 28_672);
        assert_eq!(written_loop_start(14_336, 14_336), 14_336);
        assert_eq!((snap_to_block(5, 0), written_loop_start(5, 0)), (5, 5));
    }

    #[test]
    fn tabs_step_round() {
        assert_eq!(StreamTab::Wave.step(1), StreamTab::Spectrum);
        assert_eq!(StreamTab::Wave.step(-1), StreamTab::File);
        assert_eq!(StreamTab::File.step(1), StreamTab::Wave);
    }

    #[test]
    fn frequencies_on_both_scales() {
        assert_eq!(frequency_at(0.0, 16_000.0, false), 0.0);
        assert_eq!(frequency_at(0.5, 16_000.0, false), 8_000.0);
        assert_eq!(frequency_at(0.0, 16_000.0, true), LOG_FLOOR_HZ);
        assert!((frequency_at(1.0, 16_000.0, true) - 16_000.0).abs() < 1.0);
        // the middle of the log scale is the geometric mean
        assert!((frequency_at(0.5, 16_000.0, true) - (20.0f32 * 16_000.0).sqrt()).abs() < 1.0);
    }

    #[test]
    fn a_tone_lights_its_row_of_the_picture() {
        let rate = 32_000;
        let tone = citrustool_audio::testing::tone(8_192, rate, 4_000.0, 16_000.0);
        let s = spectrograms(&[tone], rate, &|| true).unwrap().remove(0);
        assert!(s.frames <= SPECTRUM_FRAMES);
        let ramp = [Color32::BLACK, Color32::GRAY, Color32::WHITE];
        let image = spectrum_image(&s, false, ramp);
        assert_eq!(image.size, [s.frames, SPECTRUM_ROWS]);
        // 4 kHz of 16 kHz: a quarter of the way up
        let row = SPECTRUM_ROWS - SPECTRUM_ROWS / 4;
        let bright = |r: usize| image.pixels[r * s.frames + s.frames / 2].r();
        assert!(bright(row) > 200, "{}", bright(row));
        assert!(bright(10) < 60, "{}", bright(10));
        assert_eq!(level_colour(0.0, ramp), Color32::WHITE);
        assert_eq!(level_colour(-200.0, ramp), Color32::BLACK);
        // told to stop: no spectrogram
        assert!(spectrograms(&[vec![0; 4096]], rate, &|| false).is_none());
        // a long stream stays at most SPECTRUM_FRAMES columns
        assert!(10 * 60 * 32_000 / spectrum_hop(10 * 60 * 32_000) <= SPECTRUM_FRAMES);
    }

    #[test]
    fn another_item_cancels_the_spectrum() {
        let dir = citrustool_audio::testing::sample_project();
        let mut pane = AudioPane::open(dir.path()).unwrap();
        pane.choose(citrustool_audio::testing::ARCHIVE);
        pane.start_spectrum_with(false, |pcm, _, _| Some(vec![spectrum_of(pcm)]));
        let cancel = pane
            .open
            .as_ref()
            .unwrap()
            .spectrum
            .as_ref()
            .unwrap()
            .cancel
            .clone();
        assert!(matches!(pane.spectra(), Some(Some(Ok(_)))));
        // done for this item: not again
        pane.start_spectrum_with(false, |_, _, _| panic!("worked out twice"));
        pane.select(1);
        assert!(cancel.load(Ordering::Relaxed));
        assert!(pane.spectra().is_none());
    }

    #[test]
    fn played_by_follows_the_selected_wave() {
        let dir = citrustool_audio::testing::sample_project();
        let mut pane = AudioPane::open(dir.path()).unwrap();
        pane.choose(citrustool_audio::testing::ARCHIVE);
        let first = pane.item().unwrap().used_by.clone();
        assert_eq!(pane.played_by(false), Some(Ok(first.as_slice())));
        pane.select(2);
        let third = pane.item().unwrap().used_by.clone();
        assert_ne!(first, third);
        assert_eq!(pane.played_by(false), Some(Ok(third.as_slice())));
    }

    #[test]
    fn a_broken_lookup_says_so_and_waits_no_more() {
        let dir = citrustool_audio::testing::sample_project();
        let mut pane = AudioPane::open(dir.path()).unwrap();
        pane.choose(citrustool_audio::testing::STREAM);
        let slot: Arc<Mutex<Option<StreamUsers>>> = Arc::new(Mutex::new(None));
        let held = slot.clone();
        let _ = std::thread::spawn(move || {
            let _guard = held.lock().unwrap();
            panic!("poisons the slot");
        })
        .join();
        assert!(slot.is_poisoned());
        pane.stream_users = Some(slot);
        assert_eq!(
            pane.played_by(false),
            Some(Err("The sound archives could not be read."))
        );
    }

    #[test]
    fn a_failed_decode_is_kept_not_tried_every_frame() {
        let dir = citrustool_audio::testing::sample_project();
        let mut pane = AudioPane::open(dir.path()).unwrap();
        let stream = citrustool_audio::testing::STREAM;
        pane.choose(stream);
        // the samples go, the header stays
        let path = dir.path().join(stream);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..0x200]).unwrap();
        pane.start_spectrum(false);
        assert!(matches!(pane.spectra(), Some(Some(Err(_)))));
        // the run is kept: starting again neither decodes nor works anything out
        pane.start_spectrum_with(false, |_, _, _| panic!("worked out again"));
        assert!(matches!(pane.spectra(), Some(Some(Err(_)))));
    }

    #[test]
    fn no_spectrum_means_none_started_and_a_failed_decode_is_an_error() {
        let dir = citrustool_audio::testing::sample_project();
        let mut pane = AudioPane::open(dir.path()).unwrap();
        let stream = citrustool_audio::testing::STREAM;
        pane.choose(stream);
        assert!(pane.spectra().is_none(), "nothing started");
        std::fs::write(dir.path().join(stream), b"CSTM").unwrap();
        pane.start_spectrum(false);
        assert!(matches!(pane.spectra(), Some(Some(Err(_)))));
    }

    #[test]
    fn the_ui_waits_for_the_workers_decode() {
        use std::sync::atomic::AtomicUsize;
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        static OPEN: AtomicBool = AtomicBool::new(false);
        fn gated(a: &AudioProject, i: &AudioItem) -> Result<Vec<Vec<i16>>, String> {
            CALLS.fetch_add(1, Ordering::SeqCst);
            for _ in 0..2000 {
                if OPEN.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            a.pcm(i).map_err(|e| e.to_string())
        }
        let dir = citrustool_audio::testing::sample_project();
        let mut pane = AudioPane::open(dir.path()).unwrap();
        pane.choose(citrustool_audio::testing::STREAM);
        pane.decoder = gated;
        pane.start_spectrum_with(true, |pcm, _, _| Some(vec![spectrum_of(pcm)]));
        // while the worker decodes, the view waits instead of decoding too
        assert!(pane.decoding());
        assert!(pane.pcm().is_none());
        assert!(pane.peaks().is_none());
        let out = dir.path().join("saved.wav");
        pane.save_wav(&out);
        assert!(!out.exists());
        OPEN.store(true, Ordering::SeqCst);
        for _ in 0..500 {
            if !pane.decoding() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(pane.pcm().is_some());
        assert!(
            out.exists(),
            "the waiting save is written once the samples come"
        );
        assert_eq!(CALLS.load(Ordering::SeqCst), 1, "decoded once");
    }

    #[test]
    fn a_failed_worker_decode_is_remembered() {
        use std::sync::atomic::AtomicUsize;
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        fn failing(_: &AudioProject, _: &AudioItem) -> Result<Vec<Vec<i16>>, String> {
            CALLS.fetch_add(1, Ordering::SeqCst);
            Err("broken".into())
        }
        let dir = citrustool_audio::testing::sample_project();
        let mut pane = AudioPane::open(dir.path()).unwrap();
        pane.choose(citrustool_audio::testing::STREAM);
        pane.decoder = failing;
        pane.start_spectrum_with(false, |_, _, _| panic!("nothing to work out"));
        assert!(matches!(pane.spectra(), Some(Some(Err(_)))));
        assert!(pane.pcm().is_none());
        assert!(pane.pcm().is_none());
        assert_eq!(CALLS.load(Ordering::SeqCst), 1, "not decoded again");
        assert!(pane.status.is_some());
        assert_eq!(pane.open.as_ref().unwrap().pcm_failed, Some(0));
    }

    #[test]
    fn a_decoder_panic_is_a_failed_decode() {
        use std::sync::atomic::AtomicUsize;
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        fn panicking(_: &AudioProject, _: &AudioItem) -> Result<Vec<Vec<i16>>, String> {
            CALLS.fetch_add(1, Ordering::SeqCst);
            panic!("a decoder bug");
        }
        let dir = citrustool_audio::testing::sample_project();
        let mut pane = AudioPane::open(dir.path()).unwrap();
        pane.choose(citrustool_audio::testing::STREAM);
        pane.decoder = panicking;
        assert!(pane.pcm().is_none());
        assert!(pane.pcm().is_none());
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
        assert!(pane.status.is_some());
    }

    #[test]
    fn a_failed_decode_is_remembered_for_the_item() {
        let dir = citrustool_audio::testing::sample_project();
        let mut pane = AudioPane::open(dir.path()).unwrap();
        let stream = citrustool_audio::testing::STREAM;
        pane.choose(stream);
        let path = dir.path().join(stream);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..0x200]).unwrap();
        assert!(pane.pcm().is_none());
        assert!(pane.status.is_some());
        pane.status = None;
        // the next frames neither decode again nor write the status again
        assert!(pane.pcm().is_none());
        assert!(pane.status.is_none(), "decoded again");
    }

    #[test]
    fn the_spectrum_decodes_off_the_ui_thread_and_hands_the_samples_back() {
        let dir = citrustool_audio::testing::sample_project();
        let mut pane = AudioPane::open(dir.path()).unwrap();
        let stream = citrustool_audio::testing::STREAM;
        pane.choose(stream);
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        pane.start_spectrum_with(true, move |pcm, _, _| {
            rx.recv().ok();
            Some(vec![spectrum_of(pcm)])
        });
        // nothing was decoded on this thread
        assert!(pane.open.as_ref().unwrap().pcm.is_none());
        tx.send(()).unwrap();
        for _ in 0..500 {
            if matches!(pane.spectra(), Some(Some(_))) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(matches!(pane.spectra(), Some(Some(Ok(_)))));
        // the worker's samples are taken, not decoded again: the file is gone by now
        std::fs::remove_file(dir.path().join(stream)).unwrap();
        let pcm = pane.pcm().expect("the samples the worker decoded");
        assert_eq!(pcm[0].len(), 30_000);
    }

    #[test]
    fn cri_waves_play_and_replace_in_the_simple_view() {
        use citrustool_audio::project::Holder;
        let dir = citrustool_audio::testing::cri_project();
        let mut pane = AudioPane::open(dir.path()).unwrap();
        let bank = citrustool_audio::project::AudioProject::open(dir.path())
            .unwrap()
            .files()
            .into_iter()
            .find(|f| f.holder == Holder::CriBank)
            .unwrap()
            .path;
        pane.choose(&bank);
        let open = pane.open.as_ref().unwrap();
        assert_eq!(open.items[0].name, "song");
        assert!(!open.changed);
        assert_eq!(pane.pcm().unwrap()[0].len(), 9000);
        let wav = dir.path().join("mine.wav");
        let tone = citrustool_audio::testing::cri_tone(16_000, 500.0);
        std::fs::write(&wav, citrustool_audio::wav::write(32_000, &[tone], None)).unwrap();
        pane.replace_with(&wav);
        let open = pane.open.as_ref().unwrap();
        assert!(open.changed, "{:?}", pane.status);
        assert_eq!(
            (open.items[0].name.as_str(), open.items[0].samples),
            ("song", 16_000)
        );
    }

    #[test]
    fn opening_reads_the_file_once() {
        let dir = citrustool_audio::testing::sample_project();
        let mut pane = AudioPane::open(dir.path()).unwrap();
        let reads = citrustool_audio::project::file_reads();
        pane.choose(citrustool_audio::testing::ARCHIVE);
        assert_eq!(citrustool_audio::project::file_reads() - reads, 1);
        assert!(pane.open.as_ref().unwrap().tree.is_some());
    }

    fn spectrum_of(pcm: &[Vec<i16>]) -> Spectrogram {
        citrustool_audio::spectrum::spectrogram(&pcm[0], 16_000, 64, 64, &|| false).unwrap()
    }

    #[test]
    fn the_form_turns_into_an_edit_in_trimmed_time() {
        let item = AudioItem {
            file: "f".into(),
            wave: None,
            name: "f".into(),
            rate: 1000,
            channels: 1,
            samples: 1000,
            looping: Some((200, 1000)),
            tracks: Vec::new(),
            track_volumes: Vec::new(),
            used_by: Vec::new(),
            codec: None,
        };
        let mut f = EditForm::of(&item, 1000);
        assert_eq!(f.loop_range, (200, 1000));
        f.trim = (100, 900);
        assert_eq!(f.edit().looping, LoopChoice::At(100, 800));
        f.looping = false;
        assert_eq!(f.edit().looping, LoopChoice::Off);
    }
}
