//! A folder of WAV files for editing audio elsewhere: one WAV per item, at `<stream path>.wav` or
//! `<archive path>/<wave name>.wav`, and `audio.toml` naming each WAV's item and the hash of the
//! file as exported. An import takes the WAVs whose bytes changed, and FLAC, OGG or MP3 files of
//! the same name put next to them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use citrus_core::output::Cancel;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::AudioError;
use crate::edit::Edit;
use crate::project::{AudioItem, AudioProject, Holder};
use crate::wav;

/// The manifest's file name in an export folder.
pub const MANIFEST: &str = "audio.toml";

/// Which items an export takes.
#[derive(Debug, Clone)]
pub struct Filter {
    /// Only files whose project-relative path starts with this.
    pub prefix: Option<String>,
    /// Only files changed since unpacking.
    pub only_changed: bool,
    pub streams: bool,
    pub effects: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Filter {
            prefix: None,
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
}

fn hash(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A path part safe on every system: letters, digits, `.`, `-` and `_`; the rest becomes `_`.
fn safe(part: &str) -> String {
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
    let root = std::fs::canonicalize(&project.root).map_err(|source| AudioError::Io {
        path: project.root.clone(),
        source,
    })?;
    let existing = out.ancestors().find(|a| a.exists()).unwrap_or(out);
    let real = std::fs::canonicalize(existing).unwrap_or_else(|_| existing.to_path_buf());
    if real.starts_with(&root) {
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
    std::fs::write(path, bytes).map_err(io)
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
            Holder::Stream => filter.streams,
            Holder::Archive => filter.effects,
        };
        if !kind_wanted
            || filter
                .prefix
                .as_ref()
                .is_some_and(|p| !below(&file.path, p))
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
            let mut path = wav_path(&item);
            let stem = path.trim_end_matches(".wav").to_string();
            let mut n = 2;
            while !used.insert(path.to_ascii_lowercase()) {
                path = format!("{stem}~{n}.wav");
                n += 1;
            }
            let looping = item.looping.map(|(s, e)| (s as usize, e as usize));
            let bytes = wav::write(item.rate, &pcm, looping);
            write_file(&out.join(&path), &bytes)?;
            manifest.items.push(Record {
                wav: path,
                file: item.file.clone(),
                wave: item.wave.map(|_| item.name.clone()),
                hash: hash(&bytes),
            });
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
pub fn import(
    project: &AudioProject,
    folder: &Path,
    apply: bool,
    cancel: &Cancel,
) -> Result<ImportReport, AudioError> {
    let text = std::fs::read_to_string(manifest_path(folder)).map_err(|source| AudioError::Io {
        path: manifest_path(folder),
        source,
    })?;
    let mut manifest: Manifest =
        toml::from_str(&text).map_err(|e| AudioError::Audio(format!("{MANIFEST}: {e}")))?;
    let mut report = ImportReport::default();
    let mut changes: BTreeMap<String, Vec<(usize, AudioItem, crate::wav::Audio, String)>> =
        BTreeMap::new();
    let mut items: BTreeMap<String, Result<Vec<AudioItem>, String>> = BTreeMap::new();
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
        let list = items
            .entry(record.file.clone())
            .or_insert_with(|| project.items(&record.file).map_err(|e| e.to_string()));
        let item = match list {
            Ok(list) => list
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
        // the channels must fit before anything is written
        if let Err(err) = crate::edit::fits(audio.channels.len(), &item.layout()) {
            report.refused.push((shown, err.to_string()));
            continue;
        }
        report
            .changes
            .push((shown, format!("{}: {}", record.file, item.name)));
        changes
            .entry(record.file.clone())
            .or_default()
            .push((k, item, audio, file_hash));
    }
    if apply {
        for (file, list) in changes {
            if cancel.is_cancelled() {
                return Err(AudioError::Cancelled);
            }
            let batch: Vec<_> = list
                .iter()
                .map(|(_, i, a, _)| (i.clone(), a.clone(), Edit::default()))
                .collect();
            if let Err(err) = project.replace_all(&batch) {
                save_manifest(folder, &manifest)?;
                return Err(err);
            }
            for (k, _, _, h) in &list {
                manifest.items[*k].hash = h.clone();
            }
            report.written.push(file);
        }
        save_manifest(folder, &manifest)?;
    }
    Ok(report)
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
        let r = import(&project, out.path(), false, &Cancel::default()).unwrap();
        assert_eq!((r.changes.len(), r.unchanged), (0, 7));
        // a new wave for an effect, and a FLAC-named file is not there: the WAV is taken
        let wave = out.path().join("0000/romfs/Sound/game/SE_WAVE/000.wav");
        std::fs::write(
            &wave,
            wav::write(44_100, &[tone(4410, 44_100, 880.0, 8000.0)], None),
        )
        .unwrap();
        let dry = import(&project, out.path(), false, &Cancel::default()).unwrap();
        assert_eq!(
            dry.changes,
            [(
                "0000/romfs/Sound/game/SE_WAVE/000.wav".to_string(),
                format!("{ARCHIVE}: SE_WAVE/000")
            )]
        );
        assert!(!project.changed(ARCHIVE));
        let done = import(&project, out.path(), true, &Cancel::default()).unwrap();
        assert_eq!(done.written, [ARCHIVE]);
        assert!(project.changed(ARCHIVE));
        assert!(!project.changed(STREAM));
        let again = import(&project, out.path(), false, &Cancel::default()).unwrap();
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
        let r = import(&project, out.path(), true, &Cancel::default()).unwrap();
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
        let r = import(&project, out.path(), false, &Cancel::default()).unwrap();
        assert_eq!(r.changes.len(), 1, "{r:?}");
        assert_eq!(r.changes[0].0, "0000/romfs/Sound/stream/town.flac");
    }
}
