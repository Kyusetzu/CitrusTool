//! The GUI's state for CitrusTool-Audio: a project's audio pane (the open file's items, the
//! selected item's samples and waveform, the expert view's edits) and the Audio card's export
//! and import jobs.

use std::path::PathBuf;
use std::sync::Arc;

use citrustool::front::text::count;
use citrustool_audio::edit::{self, Edit, LoopChoice};
use citrustool_audio::folder::{self, Filter, ImportReport};
use citrustool_audio::inspect::StreamFacts;
use citrustool_audio::project::{AudioItem, AudioProject, Holder, Others, Placement, Target};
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
    /// The selected item's samples as the file holds them now, and as unpacked.
    pub pcm: Option<(usize, Arc<Vec<Vec<i16>>>)>,
    pub original: Option<(usize, Arc<Vec<Vec<i16>>>)>,
    /// The selected item's waveform.
    pub peaks: Option<(usize, Vec<(f32, f32)>)>,
    /// The expert view's edits.
    pub form: Option<EditForm>,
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
    /// A stream's layout as its header holds it (read once per read of the file).
    pub facts: Option<StreamFacts>,
}

/// The selected item's source mixed as listened to, and the peaks of the part last drawn.
pub struct SourceWave {
    selected: usize,
    tracks: Vec<bool>,
    pcm: Vec<Vec<i16>>,
    peaks: Option<((usize, usize), Peaks)>,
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
        })
    }

    fn stamp(&self, path: &str) -> Option<std::time::SystemTime> {
        std::fs::metadata(self.project.join(path))
            .and_then(|m| m.modified())
            .ok()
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
        let kept = self.open.take().filter(|o| o.path == path);
        let read = self
            .audio
            .holder(path)
            .and_then(|h| Ok((h, self.audio.items(path)?)));
        match read {
            Ok((holder, items)) => {
                self.load_error = None;
                let facts = (holder == Holder::Stream)
                    .then(|| std::fs::read(self.project.join(path)).ok())
                    .flatten()
                    .and_then(|b| citrustool_audio::inspect::stream_facts(&b));
                let mut open = OpenAudio {
                    path: path.to_string(),
                    holder,
                    stamp,
                    changed: self.audio.changed(path),
                    items,
                    selected: 0,
                    filter: String::new(),
                    pcm: None,
                    original: None,
                    peaks: None,
                    form: None,
                    listen_tracks: Vec::new(),
                    import_target: Target::Whole,
                    pending_file: None,
                    cursor: None,
                    view: None,
                    source_wave: None,
                    facts,
                };
                if let Some(old) = kept {
                    open.selected = old.selected.min(open.items.len().saturating_sub(1));
                    open.filter = old.filter;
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
            open.original = None;
            open.peaks = None;
            open.form = None;
            open.cursor = None;
            open.view = None;
            open.source_wave = None;
            open.listen_tracks.clear();
            open.import_target = Target::Whole;
            open.pending_file = None;
        }
    }

    /// Whether the selected item loops: a stream as its header says, a wave as its info says.
    pub fn loops(&self) -> bool {
        let Some(item) = self.item() else {
            return false;
        };
        self.open
            .as_ref()
            .and_then(|o| o.facts.as_ref())
            .map_or(item.looping.is_some(), |f| f.loop_range.is_some())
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
        citrustool_audio::edit::mix(pcm, tracks, &item.track_volumes, &chosen)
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
        match self.audio.pcm(&item) {
            Ok(pcm) => {
                let pcm = Arc::new(pcm);
                open.pcm = Some((open.selected, pcm.clone()));
                Some(pcm)
            }
            Err(err) => {
                self.status = Some(Status::Error(format!("Cannot decode {}: {err}", item.name)));
                None
            }
        }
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
            self.open.as_mut()?.form = Some(form);
        }
        self.open.as_mut()?.form.as_mut()
    }

    /// The expert waveform: the length of the selected item's source and the peaks of its part
    /// `view` (all of it when `None`), mixed as listened to.
    pub fn source_peaks(
        &mut self,
        view: Option<(usize, usize)>,
    ) -> Option<(usize, Vec<(f32, f32)>)> {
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
            self.open.as_mut()?.source_wave = Some(SourceWave {
                selected,
                tracks,
                pcm,
                peaks: None,
            });
        }
        let wave = self.open.as_mut()?.source_wave.as_mut()?;
        let len = wave.pcm.first().map_or(0, Vec::len);
        let view = view.unwrap_or((0, len));
        if wave.peaks.as_ref().is_none_or(|(v, _)| *v != view) {
            wave.peaks = Some((view, peaks_of(&wave.pcm, view, PEAKS)));
        }
        Some((len, wave.peaks.as_ref()?.1.clone()))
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
        let (Some(item), Some(pcm)) = (self.item().cloned(), self.pcm()) else {
            return;
        };
        let looping = item.looping.map(|(a, b)| (a as usize, b as usize));
        let bytes = citrustool_audio::wav::write(item.rate, &pcm, looping);
        let file = out
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        self.status = Some(match std::fs::write(out, bytes) {
            Ok(()) => Status::Info(format!("Saved {} as {file}", item.name)),
            Err(err) => Status::Error(format!("Not saved: {err}")),
        });
    }

    /// Puts the open file back as unpacked.
    pub fn restore(&mut self) {
        let Some(path) = self.open.as_ref().map(|o| o.path.clone()) else {
            return;
        };
        let also = citrustool::front::other_original(&self.project, &path, "CitrusTool-Audio");
        self.wrote = true;
        self.status = Some(match self.audio.restore(&path) {
            Ok(done) => Status::Info(
                citrustool::front::restore_line(&path, done, also)
                    .trim()
                    .to_string(),
            ),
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
            while self.audio_panes.len() >= PANES {
                self.audio_panes.remove(0);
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
        };
        let mut f = EditForm::of(&item, 1000);
        assert_eq!(f.loop_range, (200, 1000));
        f.trim = (100, 900);
        assert_eq!(f.edit().looping, LoopChoice::At(100, 800));
        f.looping = false;
        assert_eq!(f.edit().looping, LoopChoice::Off);
    }
}
