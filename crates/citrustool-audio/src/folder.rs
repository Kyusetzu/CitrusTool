//! A folder of WAV files for editing audio elsewhere: one WAV per item, at `<stream path>.wav` or
//! `<archive path>/<wave name>.wav`, and `audio.toml` naming each WAV's item and the hash of the
//! file as exported. An import takes the WAVs whose bytes changed, and FLAC, OGG or MP3 files of
//! the same name put next to them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use citrus_core::output::{Cancel, lies_inside};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::AudioError;
use crate::edit::Edit;
use crate::project::{AudioItem, AudioProject, Holder, Others, Placement, Target};
use crate::wav;

/// The manifest's file name in an export folder.
pub const MANIFEST: &str = "audio.toml";

/// Which items an export takes.
#[derive(Debug, Clone)]
pub struct Filter {
    /// Only files whose project-relative path starts with this.
    pub prefix: Option<String>,
    /// Only files in this RomFS folder of any content (RomFS-relative, e.g. "Sound/stream").
    pub romfs: Option<String>,
    /// Only files changed since unpacking.
    pub only_changed: bool,
    pub streams: bool,
    pub effects: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Filter {
            prefix: None,
            romfs: None,
            only_changed: false,
            streams: true,
            effects: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Record {
    wav: String,
    file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wave: Option<String>,
    /// One track of a stream with several (from 0); without it, the whole stream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    track: Option<usize>,
    hash: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Manifest {
    #[serde(default, rename = "item")]
    items: Vec<Record>,
}

/// What an export did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExportReport {
    pub files: usize,
    pub items: usize,
    /// Files that could not be read, and why.
    pub skipped: Vec<(String, String)>,
}

/// What an import found, or did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImportReport {
    /// The audio file and the item it replaces ("file: name").
    pub changes: Vec<(String, String)>,
    /// The audio file and why it is not taken.
    pub refused: Vec<(String, String)>,
    pub unchanged: usize,
    /// Files written (with `apply`).
    pub written: Vec<String>,
    /// Whole pieces for streams with several tracks, which need to know what happens to the
    /// other tracks ("file: name"); an apply without that choice refuses them.
    pub ask_others: Vec<String>,
}

fn hash(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A path part safe on every system: letters, digits, `.`, `-` and `_`; the rest becomes `_`.
pub(crate) fn safe(part: &str) -> String {
    let out: String = part
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.chars().all(|c| c == '.') {
        "_".into()
    } else {
        out
    }
}

/// The WAV's path in the folder for one track of `item` ("<stream>.track2.wav").
fn track_path(item: &AudioItem, track: usize) -> String {
    let whole = wav_path(item);
    format!("{}.track{}.wav", whole.trim_end_matches(".wav"), track + 1)
}

/// The WAV's path in the folder for `item`.
fn wav_path(item: &AudioItem) -> String {
    let file = item
        .file
        .rsplit_once('.')
        .map_or(item.file.as_str(), |(s, _)| s);
    let mut parts: Vec<String> = file.split('/').map(safe).collect();
    if item.wave.is_some() {
        parts.extend(item.name.split('/').map(safe));
    }
    format!("{}.wav", parts.join("/"))
}

fn manifest_path(folder: &Path) -> PathBuf {
    folder.join(MANIFEST)
}

/// Whether `path` is `prefix` or below it, whole path parts only.
fn below(path: &str, prefix: &str) -> bool {
    let prefix = prefix.trim_end_matches('/');
    path == prefix || path.starts_with(&format!("{prefix}/"))
}

/// Refuses an export folder inside the project (its WAVs would end up in a build).
fn outside_project(project: &AudioProject, out: &Path) -> Result<(), AudioError> {
    let inside = lies_inside(&project.root, out).map_err(|source| AudioError::Io {
        path: project.root.clone(),
        source,
    })?;
    if inside {
        return Err(AudioError::Audio(format!(
            "{} is inside the project; export to a folder outside it",
            out.display()
        )));
    }
    Ok(())
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), AudioError> {
    let io = |source| AudioError::Io {
        path: path.to_path_buf(),
        source,
    };
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(AudioError::Audio(format!(
            "{} is a link; not written",
            path.display()
        )));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    citrus_core::output::write_file_atomic(
        path,
        &[],
        citrus_core::output::WriteOptions {
            force: true,
            private: false,
        },
        |w| w.write_all(bytes),
    )
    .map_err(|e| AudioError::Audio(format!("{}: {e}", path.display())))
}

/// Exports the project's audio (as `filter` chooses) to `out` as WAV files and a manifest.
pub fn export(
    project: &AudioProject,
    filter: &Filter,
    out: &Path,
    cancel: &Cancel,
) -> Result<ExportReport, AudioError> {
    outside_project(project, out)?;
    let mut report = ExportReport::default();
    let mut manifest = Manifest::default();
    let mut used = std::collections::HashSet::new();
    for file in project.files() {
        if cancel.is_cancelled() {
            return Err(AudioError::Cancelled);
        }
        let kind_wanted = match file.holder {
            Holder::Stream | Holder::CriBank | Holder::Video => filter.streams,
            Holder::Archive
            | Holder::Banner
            | Holder::Wave
            | Holder::WaveArchive
            | Holder::CriCue => filter.effects,
        };
        if !kind_wanted
            || filter
                .prefix
                .as_ref()
                .is_some_and(|p| !below(&file.path, p))
            || filter
                .romfs
                .as_ref()
                .is_some_and(|r| !below(file.path.split_once("/romfs/").map_or("", |(_, f)| f), r))
            || (filter.only_changed && !file.changed)
        {
            continue;
        }
        let items = match project.items(&file.path) {
            Ok(items) => items,
            Err(err) => {
                report.skipped.push((file.path.clone(), err.to_string()));
                continue;
            }
        };
        report.files += 1;
        for item in items {
            if cancel.is_cancelled() {
                return Err(AudioError::Cancelled);
            }
            let pcm = match project.pcm(&item) {
                Ok(pcm) => pcm,
                Err(err) => {
                    report.skipped.push((item.key(), err.to_string()));
                    continue;
                }
            };
            let looping = item.looping.map(|(s, e)| (s as usize, e as usize));
            // a stream of several tracks: the game's mix as the whole, then each track
            let several = item.tracks.len() > 1;
            let mut files: Vec<(String, Option<usize>, Vec<Vec<i16>>)> = Vec::new();
            if several {
                let all = vec![true; item.tracks.len()];
                files.push((
                    wav_path(&item),
                    None,
                    crate::edit::mix(&pcm, &item.tracks, &item.track_volumes, &all),
                ));
                for (t, chans) in item.tracks.iter().enumerate() {
                    let track = chans.iter().map(|&c| pcm[usize::from(c)].clone()).collect();
                    files.push((track_path(&item, t), Some(t), track));
                }
            } else {
                files.push((wav_path(&item), None, pcm.clone()));
            }
            for (wanted, track, pcm) in files {
                let mut path = wanted;
                let stem = path.trim_end_matches(".wav").to_string();
                let mut n = 2;
                while !used.insert(path.to_ascii_lowercase()) {
                    path = format!("{stem}~{n}.wav");
                    n += 1;
                }
                let bytes = wav::write(item.rate, &pcm, looping);
                write_file(&out.join(&path), &bytes)?;
                manifest.items.push(Record {
                    wav: path,
                    file: item.file.clone(),
                    wave: item.wave.map(|_| item.name.clone()),
                    track,
                    hash: hash(&bytes),
                });
            }
            report.items += 1;
        }
    }
    save_manifest(out, &manifest)?;
    Ok(report)
}

/// A file that may hold a record's audio: path, bytes, changed since export, modified time.
type Candidate = (
    PathBuf,
    Result<Vec<u8>, String>,
    bool,
    Option<std::time::SystemTime>,
);

/// The audio file for a record and its bytes: of the WAV and any FLAC, OGG or MP3 of the same
/// name, one whose bytes differ from the export (the newest of those), else the WAV.
fn audio_file(
    folder: &Path,
    wav: &str,
    exported: &str,
) -> Option<(PathBuf, Result<Vec<u8>, String>)> {
    let stem = wav.trim_end_matches(".wav");
    let mut found: Vec<Candidate> = crate::decode::EXTENSIONS
        .iter()
        .map(|e| folder.join(format!("{stem}.{e}")))
        .filter(|p| {
            p.is_file() && !std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
        })
        .map(|p| {
            let bytes = crate::project::read_bounded(&p).map_err(|e| e.to_string());
            let changed = bytes.as_ref().map_or(true, |b| hash(b) != exported);
            let time = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
            (p, bytes, changed, time)
        })
        .collect();
    found.sort_by_key(|f| (f.2, f.3));
    found.pop().map(|(p, bytes, _, _)| (p, bytes))
}

/// Finds the audio files of `folder` that changed since the export; with `apply`, writes them
/// into the project's files and records them in the manifest, so the same folder imports nothing
/// the next time.
/// `others` says what happens to the other tracks when a whole piece replaces a stream with
/// several (see [`ImportReport::ask_others`]).
pub fn import(
    project: &AudioProject,
    folder: &Path,
    apply: bool,
    others: Option<Others>,
    cancel: &Cancel,
) -> Result<ImportReport, AudioError> {
    let text = std::fs::read_to_string(manifest_path(folder)).map_err(|source| AudioError::Io {
        path: manifest_path(folder),
        source,
    })?;
    let mut manifest: Manifest =
        toml::from_str(&text).map_err(|e| AudioError::Audio(format!("{MANIFEST}: {e}")))?;
    let mut report = ImportReport::default();
    // the record, its item, the new audio, the file's hash, where it goes and the file as shown
    type Change = (
        usize,
        AudioItem,
        crate::wav::Audio,
        String,
        Placement,
        String,
    );
    let mut changes: BTreeMap<String, Vec<Change>> = BTreeMap::new();
    // each file's items, and why no new stream like it can be written, if it is one
    type Read = (Vec<AudioItem>, Option<String>);
    let mut items: BTreeMap<String, Result<Read, String>> = BTreeMap::new();
    for (k, record) in manifest.items.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(AudioError::Cancelled);
        }
        if record
            .wav
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
            || record.wav.starts_with('/')
        {
            report
                .refused
                .push((record.wav.clone(), "not a path inside the folder".into()));
            continue;
        }
        let Some((path, bytes)) = audio_file(folder, &record.wav, &record.hash) else {
            report.unchanged += 1;
            continue;
        };
        let shown = path
            .strip_prefix(folder)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let bytes = match bytes {
            Ok(b) => b,
            Err(err) => {
                report.refused.push((shown, err));
                continue;
            }
        };
        let file_hash = hash(&bytes);
        if file_hash == record.hash {
            report.unchanged += 1;
            continue;
        }
        let list = items.entry(record.file.clone()).or_insert_with(|| {
            let (holder, bytes, list) = project
                .read_items(&record.file)
                .map_err(|e| e.to_string())?;
            Ok((list, holder.read_only(&bytes)))
        });
        let item = match list {
            Ok((_, Some(why))) => {
                report.refused.push((shown, why.clone()));
                continue;
            }
            Ok((list, None)) => list
                .iter()
                .find(|i| match &record.wave {
                    Some(name) => i.wave.is_some() && &i.name == name,
                    None => i.wave.is_none(),
                })
                .cloned(),
            Err(err) => {
                report.refused.push((shown, err.clone()));
                continue;
            }
        };
        let Some(item) = item else {
            report.refused.push((
                shown,
                format!(
                    "{} has no item {}",
                    record.file,
                    record.wave.clone().unwrap_or_default()
                ),
            ));
            continue;
        };
        let extension = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase());
        let audio = match crate::decode::read(&bytes, extension.as_deref()) {
            Ok(a) => a,
            Err(err) => {
                report.refused.push((shown, err.to_string()));
                continue;
            }
        };
        if audio.is_empty() {
            report.refused.push((shown, "the audio is empty".into()));
            continue;
        }
        let several = item.tracks.len() > 1;
        let target = match record.track {
            Some(t) if t < item.tracks.len() => Target::Track(t),
            Some(t) => {
                report
                    .refused
                    .push((shown, format!("{} has no track {}", item.name, t + 1)));
                continue;
            }
            None => Target::Whole,
        };
        // the channels must fit before anything is written
        let layout = match target {
            Target::Track(t) => crate::edit::Layout {
                channels: item.tracks[t].len(),
                tracks: Vec::new(),
            },
            Target::Whole if several => crate::edit::Layout {
                channels: item.tracks[0].len(),
                tracks: Vec::new(),
            },
            Target::Whole => item.layout(),
        };
        if let Err(err) = crate::edit::fits(audio.channels.len(), &layout) {
            report.refused.push((shown, err.to_string()));
            continue;
        }
        let what = match target {
            Target::Track(t) => format!("{}: {} track {}", record.file, item.name, t + 1),
            Target::Whole => format!("{}: {}", record.file, item.name),
        };
        if target == Target::Whole && several && others.is_none() {
            report.ask_others.push(what.clone());
            if apply {
                report.refused.push((
                    shown,
                    format!(
                        "{} has {} tracks: choose whether its other tracks are muted or kept",
                        item.name,
                        item.tracks.len()
                    ),
                ));
                continue;
            }
        }
        report.changes.push((shown.clone(), what));
        changes.entry(record.file.clone()).or_default().push((
            k,
            item,
            audio,
            file_hash,
            Placement { target, others },
            shown,
        ));
    }
    let refuse = |report: &mut ImportReport, shown: &str, why: String| {
        report.changes.retain(|change| change.0 != shown);
        report.refused.push((shown.to_string(), why));
    };
    // a whole piece replaces its stream's tracks: a changed track of it is left out
    for list in changes.values_mut() {
        let whole: Vec<String> = list
            .iter()
            .filter(|c| c.4.target == Target::Whole)
            .map(|c| c.1.key())
            .collect();
        list.retain(|c| {
            let goes = c.4.target == Target::Whole || !whole.contains(&c.1.key());
            if !goes {
                let why = "its whole stream is imported too; import the track on its own";
                refuse(&mut report, &c.5, why.into());
            }
            goes
        });
    }
    // what a CRI file cannot hold or its cue sheet cannot say shows before anything is written
    for (file, list) in &mut changes {
        let new: Vec<(&AudioItem, &wav::Audio)> = list.iter().map(|c| (&c.1, &c.2)).collect();
        let refusals = project.cri_refusals(file, &new)?;
        let mut refusals = refusals.into_iter();
        list.retain(|change| {
            let Some(why) = refusals.next().flatten() else {
                return true;
            };
            refuse(&mut report, &change.5, why);
            false
        });
    }
    changes.retain(|_, list| !list.is_empty());
    if apply {
        let stopped = |written: usize, err: AudioError, manifest: &Manifest| {
            // what was written stays recorded, so the next import does not count it again
            let kept = save_manifest(folder, manifest);
            partly(written, kept.err().unwrap_or(err))
        };
        for (file, list) in changes {
            if cancel.is_cancelled() {
                return Err(stopped(
                    report.written.len(),
                    AudioError::Cancelled,
                    &manifest,
                ));
            }
            // the sounds over what was written before; streams one at a time, as each track goes
            // over the last
            let write = |part: &[Change]| -> Result<(), AudioError> {
                let now = project.items(&file)?;
                let batch: Vec<_> = (part.iter())
                    .map(|(_, i, a, _, p, _)| {
                        let item = now.iter().find(|n| n.key() == i.key()).unwrap_or(i);
                        (item.clone(), a.clone(), Edit::default(), *p)
                    })
                    .collect();
                project.replace_all_placed(&batch)
            };
            let streams = list.iter().all(|c| c.1.wave.is_none());
            let mut todo: Vec<&[Change]> = match streams {
                true => list.chunks(1).rev().collect(),
                false => vec![&list[..]],
            };
            let mut done: Vec<&Change> = Vec::new();
            while let Some(part) = todo.pop() {
                let result = match cancel.is_cancelled() {
                    true => Err(AudioError::Cancelled),
                    false => write(part),
                };
                match (result, part) {
                    (Ok(()), _) => done.extend(part),
                    (Err(err), _) if !err.of_the_sound() => {
                        let written = report.written.len() + usize::from(!done.is_empty());
                        for c in done {
                            manifest.items[c.0].hash = c.3.clone();
                        }
                        return Err(stopped(written, err, &manifest));
                    }
                    (Err(err), [one]) => refuse(&mut report, &one.5, err.to_string()),
                    // one that cannot go in does not hold up the others: each half on its own
                    (Err(_), _) => {
                        let (first, second) = part.split_at(part.len() / 2);
                        todo.extend([second, first]);
                    }
                }
            }
            if done.is_empty() {
                continue;
            }
            for c in done {
                manifest.items[c.0].hash = c.3.clone();
            }
            report.written.push(file);
        }
        save_manifest(folder, &manifest).map_err(|err| partly(report.written.len(), err))?;
    }
    Ok(report)
}

/// `err`, with how many files an import had changed by then.
fn partly(written: usize, err: AudioError) -> AudioError {
    match written {
        0 => err,
        _ => AudioError::Partly {
            written,
            source: Box::new(err),
        },
    }
}

fn save_manifest(folder: &Path, manifest: &Manifest) -> Result<(), AudioError> {
    let text = toml::to_string(manifest).map_err(|e| AudioError::Audio(e.to_string()))?;
    write_file(&manifest_path(folder), text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::{ARCHIVE, STREAM, sample};
    use crate::testing::tone;

    #[test]
    fn a_romfs_folder_is_looked_for_in_every_content() {
        let dir = sample();
        let manifest = dir.path().join("citrus.toml");
        let mut text = std::fs::read_to_string(&manifest).unwrap();
        text.push_str("\n[[content]]\nfolder = \"0001\"\n");
        std::fs::write(&manifest, text).unwrap();
        let music = dir.path().join("0001/romfs/Music");
        std::fs::create_dir_all(&music).unwrap();
        std::fs::copy(dir.path().join(STREAM), music.join("x.bcstm")).unwrap();
        let project = AudioProject::open(dir.path()).unwrap();
        let out = tempfile::tempdir().unwrap();
        let filter = Filter {
            romfs: Some("Music".into()),
            ..Filter::default()
        };
        let report = export(&project, &filter, out.path(), &Cancel::default()).unwrap();
        assert_eq!(report.files, 1);
    }

    fn exported() -> (tempfile::TempDir, tempfile::TempDir, AudioProject) {
        let dir = sample();
        let project = AudioProject::open(dir.path()).unwrap();
        let out = tempfile::tempdir().unwrap();
        let report = export(&project, &Filter::default(), out.path(), &Cancel::default()).unwrap();
        assert_eq!((report.files, report.items), (2, 7));
        (dir, out, project)
    }

    #[test]
    fn export_writes_wavs_and_a_manifest() {
        let (_dir, out, _) = exported();
        let stream = out.path().join("0000/romfs/Sound/stream/town.wav");
        let a = wav::read(&std::fs::read(&stream).unwrap()).unwrap();
        assert_eq!(
            (a.rate, a.channels.len(), a.looping),
            (32_728, 2, Some((14_336, 30_000)))
        );
        assert!(
            out.path()
                .join("0000/romfs/Sound/game/BANK_A/000.wav")
                .is_file()
        );
        assert!(out.path().join(MANIFEST).is_file());
    }

    #[test]
    fn an_unchanged_folder_imports_nothing_and_a_changed_one_once() {
        let (_dir, out, project) = exported();
        let r = import(&project, out.path(), false, None, &Cancel::default()).unwrap();
        assert_eq!((r.changes.len(), r.unchanged), (0, 7));
        // a new wave for an effect, and a FLAC-named file is not there: the WAV is taken
        let wave = out.path().join("0000/romfs/Sound/game/SE_WAVE/000.wav");
        std::fs::write(
            &wave,
            wav::write(44_100, &[tone(4410, 44_100, 880.0, 8000.0)], None),
        )
        .unwrap();
        let dry = import(&project, out.path(), false, None, &Cancel::default()).unwrap();
        assert_eq!(
            dry.changes,
            [(
                "0000/romfs/Sound/game/SE_WAVE/000.wav".to_string(),
                format!("{ARCHIVE}: SE_WAVE/000")
            )]
        );
        assert!(!project.changed(ARCHIVE));
        let done = import(&project, out.path(), true, None, &Cancel::default()).unwrap();
        assert_eq!(done.written, [ARCHIVE]);
        assert!(project.changed(ARCHIVE));
        assert!(!project.changed(STREAM));
        let again = import(&project, out.path(), false, None, &Cancel::default()).unwrap();
        assert!(again.changes.is_empty());
    }

    #[test]
    fn wrong_channels_are_refused_and_exports_stay_outside_the_project() {
        let (dir, out, project) = exported();
        let stream = out.path().join("0000/romfs/Sound/stream/town.wav");
        let c = tone(100, 32_728, 200.0, 5000.0);
        std::fs::write(
            &stream,
            wav::write(32_728, &[c.clone(), c.clone(), c], None),
        )
        .unwrap();
        let r = import(&project, out.path(), true, None, &Cancel::default()).unwrap();
        assert_eq!(r.refused.len(), 1);
        assert!(!project.changed(STREAM));
        assert!(
            export(
                &project,
                &Filter::default(),
                &dir.path().join("x"),
                &Cancel::default()
            )
            .is_err()
        );
    }

    /// A stream that is only read is refused by name, in the dry run too, and the rest goes in.
    #[test]
    fn a_stream_that_is_only_read_does_not_stop_an_import() {
        let (dir, out, project) = exported();
        let file = dir.path().join(STREAM);
        let mut b = std::fs::read(&file).unwrap();
        // it marks regions
        b[0x10] = 4;
        b[0x38..0x3A].copy_from_slice(&0x4003u16.to_le_bytes());
        std::fs::write(&file, &b).unwrap();
        let c = tone(4410, 44_100, 880.0, 8000.0);
        for wav in ["stream/town.wav", "game/SE_WAVE/000.wav"] {
            let to = out.path().join("0000/romfs/Sound").join(wav);
            std::fs::write(&to, wav::write(44_100, std::slice::from_ref(&c), None)).unwrap();
        }
        for apply in [false, true] {
            let r = import(&project, out.path(), apply, None, &Cancel::default()).unwrap();
            assert_eq!((r.changes.len(), r.refused.len()), (1, 1), "{r:?}");
            assert!(r.refused[0].0.ends_with("town.wav") && r.refused[0].1.contains("regions"));
        }
        assert!(project.changed(ARCHIVE));
        assert_eq!(std::fs::read(&file).unwrap(), b);
    }

    #[test]
    fn an_older_flac_beside_an_unchanged_wav_is_taken() {
        let (_dir, out, project) = exported();
        let wav = out.path().join("0000/romfs/Sound/stream/town.wav");
        // a "FLAC" copied with its old time (WAV bytes: the reader takes them by their header)
        let flac = out.path().join("0000/romfs/Sound/stream/town.flac");
        let c = tone(5000, 32_728, 700.0, 8000.0);
        std::fs::write(&flac, wav::write(32_728, &[c.clone(), c], None)).unwrap();
        let old = std::fs::metadata(&wav).unwrap().modified().unwrap()
            - std::time::Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(&flac)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let r = import(&project, out.path(), false, None, &Cancel::default()).unwrap();
        assert_eq!(r.changes.len(), 1, "{r:?}");
        assert_eq!(r.changes[0].0, "0000/romfs/Sound/stream/town.flac");
    }

    fn with_shop(dir: &Path) {
        let (a, b) = (
            tone(40_000, 32_728, 300.0, 9000.0),
            tone(40_000, 32_728, 800.0, 3000.0),
        );
        let bytes = crate::testing::cstm_bytes(
            &[a.clone(), a, b.clone(), b],
            32_728,
            Some(&[&[0, 1], &[2, 3]]),
            Some(14_336),
        );
        std::fs::write(dir.join("0000/romfs/Sound/stream/shop.bcstm"), bytes).unwrap();
    }

    #[test]
    fn several_tracks_export_their_mix_and_each_track() {
        let dir = sample();
        with_shop(dir.path());
        let project = AudioProject::open(dir.path()).unwrap();
        let out = tempfile::tempdir().unwrap();
        let filter = Filter {
            effects: false,
            ..Filter::default()
        };
        let r = export(&project, &filter, out.path(), &Cancel::default()).unwrap();
        assert_eq!(r.items, 2);
        let base = out.path().join("0000/romfs/Sound/stream");
        for (name, channels) in [
            ("shop.wav", 2),
            ("shop.track1.wav", 2),
            ("shop.track2.wav", 2),
        ] {
            let a = wav::read(&std::fs::read(base.join(name)).unwrap()).unwrap();
            assert_eq!(a.channels.len(), channels, "{name}");
        }
        // one track changed: it alone goes in
        let c = tone(3000, 22_050, 600.0, 9000.0);
        std::fs::write(
            base.join("shop.track2.wav"),
            wav::write(22_050, std::slice::from_ref(&c), None),
        )
        .unwrap();
        let r = import(&project, out.path(), true, None, &Cancel::default()).unwrap();
        assert_eq!(r.changes.len(), 1, "{r:?}");
        assert!(r.changes[0].1.ends_with("shop track 2"));
        assert!(r.ask_others.is_empty());
        // the whole mix changed: it asks, and only applies with a choice
        std::fs::write(
            base.join("shop.wav"),
            wav::write(22_050, &[c.clone(), c], None),
        )
        .unwrap();
        let dry = import(&project, out.path(), false, None, &Cancel::default()).unwrap();
        assert_eq!(dry.ask_others.len(), 1);
        let refused = import(&project, out.path(), true, None, &Cancel::default()).unwrap();
        assert!(
            refused.written.is_empty() && refused.refused.len() == 1,
            "{refused:?}"
        );
        let done = import(
            &project,
            out.path(),
            true,
            Some(Others::Mute),
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!(done.written.len(), 1);
        let item = project
            .items("0000/romfs/Sound/stream/shop.bcstm")
            .unwrap()
            .remove(0);
        assert!(project.pcm(&item).unwrap()[2].iter().all(|&v| v == 0));
    }

    #[test]
    fn a_wave_of_an_archive_with_loose_groups_is_refused_and_the_rest_written() {
        let dir = sample();
        let at = dir.path().join(ARCHIVE);
        let mut b = std::fs::read(&at).unwrap();
        let cut = b.windows(4).rposition(|w| w == b"CSEQ").unwrap();
        b.truncate(cut);
        std::fs::write(&at, &b).unwrap();
        let project = AudioProject::open(dir.path()).unwrap();
        let out = tempfile::tempdir().unwrap();
        let none = &Cancel::default();
        export(&project, &Filter::default(), out.path(), none).unwrap();
        let new = |rel: &str, channels: usize| {
            let t = vec![tone(4000, 32_728, 880.0, 8000.0); channels];
            std::fs::write(out.path().join(rel), wav::write(32_728, &t, None)).unwrap();
        };
        new("0000/romfs/Sound/game/SE_WAVE/000.wav", 1);
        new("0000/romfs/Sound/stream/town.wav", 2);
        let dry = import(&project, out.path(), false, None, none).unwrap();
        assert_eq!((dry.changes.len(), dry.refused.len()), (1, 1));
        assert!(format!("{:?}", dry.refused).contains("loose group files"));
        let done = import(&project, out.path(), true, None, none).unwrap();
        assert_eq!(done.written, [STREAM]);
        assert_eq!(std::fs::read(&at).unwrap(), b);
    }
}
