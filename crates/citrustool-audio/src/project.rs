//! An unpacked project seen as audio: its streams (`.bcstm`) and sound archives (`.bcsar`), the
//! items in them (a stream, or one wave of the archive), and replacing them. The first change of
//! a file keeps it as unpacked under [`ORIGINALS`]; the last imported audio of an item is kept
//! under [`SOURCES`] as a 16-bit WAV, so later edits start from it and not from re-decoded ADPCM.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::edit::{self, Edit, Layout, Prepared};
use crate::loose::{self, Loose};
use crate::wav::{self, Audio};
use crate::{AudioError, acb, adx, awb, cri, csar, cstm, cwar, cwav, golf, moflex};
use citrustool_archive::members;
use citrustool_texture::cbmd;

/// Where the files as unpacked are kept, relative to the project.
pub const ORIGINALS: &str = ".citrus/audio/original";
/// Where each replaced item's last imported audio is kept, relative to the project.
pub const SOURCES: &str = ".citrus/audio/source";

/// The largest audio file read (ACNL's archive is 32 MiB).
const MAX_FILE: u64 = 128 << 20;

/// What an audio file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Holder {
    /// A music stream (BCSTM).
    Stream,
    /// The sound archive (BCSAR): sound effects in wave archives.
    Archive,
    /// The title's banner in the ExeFS: one sound, played on the HOME Menu.
    Banner,
    /// One sound in a file of its own (BCWAV).
    Wave,
    /// A wave archive in a file of its own (BCWAR).
    WaveArchive,
    /// A CRI wave bank (AWB) in a container: the waves a cue sheet beside it streams.
    CriBank,
    /// A CRI cue sheet (ACB) in a container that keeps waves of its own.
    CriCue,
    /// A video (MOFLEX): its sound, which is only read.
    Video,
}

impl Holder {
    /// What the file is, by its magic whatever its name (the banner by both); None for a file
    /// without audio.
    pub fn of(name: &str, head: &[u8]) -> Option<Holder> {
        match head.get(..4)? {
            b"CBMD" if name.eq_ignore_ascii_case("banner.bin") => Some(Holder::Banner),
            b"CWAV" => Some(Holder::Wave),
            b"CWAR" => Some(Holder::WaveArchive),
            b"CSTM" => Some(Holder::Stream),
            b"CSAR" => Some(Holder::Archive),
            _ if golf::is(head) => Some(Holder::Stream),
            _ if moflex::is(head) => Some(Holder::Video),
            _ => None,
        }
    }

    /// Why the file `bytes` can only be played and saved, not changed; None when it can.
    pub fn read_only(self, bytes: &[u8]) -> Option<String> {
        match self {
            Holder::Stream => cstm::writable(bytes).err().map(|e| e.to_string()),
            Holder::Video => Some(VIDEO_ONLY_READ.into()),
            Holder::Archive => csar::read(bytes)
                .ok()
                .filter(csar::Archive::cut)
                .map(|_| LOOSE_ONLY_READ.into()),
            _ => None,
        }
    }
}

/// Said where a wave of an archive whose loose groups are not there would be replaced.
pub const LOOSE_ONLY_READ: &str =
    "a sound archive without the loose group files it goes on in is only read, not changed";

/// Said where a video's sound would be replaced.
pub const VIDEO_ONLY_READ: &str = "the sound of a video cannot be replaced yet";
/// Why no wave of a bank without its cue sheet is written.
const NO_SHEET: &str = "the cue sheet of this wave bank is not found, or more than one bank \
                        matches it; its streamed waves cannot be written";

/// What an import replaces in a stream with several tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Target {
    /// The whole piece: it goes into the first track.
    #[default]
    Whole,
    /// One track (from 0): fitted to the stream's length; the other tracks stay bit for bit.
    Track(usize),
}

/// What happens to the other tracks when a whole piece replaces a stream with several.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Others {
    /// Silent: the game then plays just the new piece, however it mixes the tracks.
    Mute,
    /// As the file holds them, cut or filled with silence to the new length.
    Keep,
}

/// Where an import goes. A whole piece for a stream with several tracks needs `others`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Placement {
    pub target: Target,
    pub others: Option<Others>,
}

/// One audio file of the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioFile {
    pub path: String,
    pub holder: Holder,
    /// Changed since unpacking (its original is kept).
    pub changed: bool,
}

/// One item: a stream, or one wave of a sound archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioItem {
    /// The file, project-relative.
    pub file: String,
    /// For a wave: (wave archive, index in it).
    pub wave: Option<(usize, usize)>,
    /// A stream's file name without extension, or the wave's name ("BANK/003").
    pub name: String,
    pub rate: u32,
    pub channels: usize,
    pub samples: u32,
    /// (start, end) in samples.
    pub looping: Option<(u32, u32)>,
    /// A stream's tracks: the channels of each (without a track table, the channels in pairs).
    pub tracks: Vec<Vec<u8>>,
    /// Each track's volume (of 127), as the game mixes them.
    pub track_volumes: Vec<u8>,
    /// What plays a wave (sounds and banks).
    pub used_by: Vec<String>,
    /// A CRI wave's codec ("HCA", "ADX", "CWAV"); None for the 3DS's own files.
    pub codec: Option<&'static str>,
}

/// The name a file's imported audio is kept under: a GARC member's `::` becomes `@-` and a `@`
/// of the name `@@`, since not every file system takes a colon in a name. Each name stands for
/// one file only.
pub fn source_name(file: &str) -> String {
    file.split(MEMBER_JOIN)
        .map(|part| part.replace('@', "@@"))
        .collect::<Vec<_>>()
        .join("@-")
}

/// The file a name of [`source_name`] stands for.
pub fn source_file(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut chars = name.chars();
    while let Some(c) = chars.next() {
        if c != '@' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('@') => out.push('@'),
            Some('-') => out.push_str(MEMBER_JOIN),
            // not made by `source_name`: kept as it is
            Some(other) => {
                out.push('@');
                out.push(other);
            }
            None => out.push('@'),
        }
    }
    out
}

const MEMBER_JOIN: &str = "::";

/// "1:42" for `samples` at `rate`.
pub fn clock(samples: u32, rate: u32) -> String {
    let seconds = f64::from(samples) / f64::from(rate.max(1));
    if seconds < 10.0 {
        return format!("{seconds:.1} s");
    }
    let s = seconds.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn thousands(v: u32) -> String {
    let s = v.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl AudioItem {
    /// "2 channels · 1 track · 32,728 Hz · 1:42 · loops 0:12–1:42".
    pub fn facts(&self) -> String {
        self.fact_parts(true).join(" · ")
    }

    /// [`AudioItem::facts`] as a list with commas, for the GUI: the rate without a thousands
    /// separator, which would read as one more item ("2 channels, 1 track, 32728 Hz").
    pub fn facts_list(&self) -> String {
        self.fact_parts(false).join(", ")
    }

    /// The facts, the rate with or without thousands separators.
    fn fact_parts(&self, grouped: bool) -> Vec<String> {
        let mut parts: Vec<String> = self.codec.map(str::to_string).into_iter().collect();
        parts.push(if self.channels == 1 {
            "1 channel".to_string()
        } else {
            format!("{} channels", self.channels)
        });
        match self.tracks.len() {
            0 => {}
            1 => parts.push("1 track".into()),
            n => parts.push(format!("{n} tracks")),
        }
        parts.push(if grouped {
            format!("{} Hz", thousands(self.rate))
        } else {
            format!("{} Hz", self.rate)
        });
        parts.push(clock(self.samples, self.rate));
        if let Some((s, e)) = self.looping {
            parts.push(format!(
                "loops {}–{}",
                clock(s, self.rate),
                clock(e, self.rate)
            ));
        }
        parts
    }

    /// Whether its samples can be decoded: not a video's sound in a codec no game seen has.
    pub fn plays(&self) -> bool {
        self.codec
            .is_none_or(|c| c != moflex::Codec::Other(0).name())
    }

    /// The channel layout an import is converted to.
    pub fn layout(&self) -> Layout {
        Layout {
            channels: self.channels,
            tracks: self.tracks.clone(),
        }
    }

    /// A key unique in the project: the file, and for a wave its name.
    pub fn key(&self) -> String {
        match self.wave {
            Some(_) => format!("{}#{}", self.file, self.name),
            None => self.file.clone(),
        }
    }

    /// Where the item's last imported audio is kept, relative to the project.
    fn source_path(&self) -> String {
        match self.wave {
            Some((a, i)) => format!("{SOURCES}/{}/{a}_{i}.wav", source_name(&self.file)),
            None => format!("{SOURCES}/{}.wav", source_name(&self.file)),
        }
    }
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    content: Vec<Content>,
}

#[derive(Deserialize)]
struct Content {
    folder: String,
}

/// An unpacked project seen as audio.
#[derive(Debug, Clone)]
pub struct AudioProject {
    pub root: PathBuf,
    folders: Vec<String>,
}

fn io(path: &Path) -> impl Fn(std::io::Error) -> AudioError + '_ {
    move |source| AudioError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static FILE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whole files this thread read so far, for the tests.
#[cfg(any(test, feature = "test-support"))]
pub fn file_reads() -> usize {
    FILE_READS.with(std::cell::Cell::get)
}

pub(crate) fn read_bounded(path: &Path) -> Result<Vec<u8>, AudioError> {
    #[cfg(any(test, feature = "test-support"))]
    FILE_READS.with(|c| c.set(c.get() + 1));
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut bytes))
        .map_err(io(path))?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(AudioError::format(
            "audio file",
            format!("{} is larger than 128 MiB", path.display()),
        ));
    }
    Ok(bytes)
}

fn write(target: &Path, bytes: &[u8], force: bool) -> Result<(), AudioError> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(AudioError::Audio(format!(
            "{} would be larger than 128 MiB",
            target.display()
        )));
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(io(parent))?;
    }
    citrus_core::output::write_file_atomic(
        target,
        &[],
        citrus_core::output::WriteOptions {
            force,
            private: false,
        },
        |w| w.write_all(bytes),
    )?;
    Ok(())
}

/// The files below `dir` (project-relative paths), without following links.
fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("{prefix}/{name}");
        if kind.is_dir() {
            walk(&entry.path(), &rel, out);
        } else if kind.is_file() {
            out.push(rel);
        }
    }
}

fn head(path: &Path) -> Vec<u8> {
    use std::io::Read;
    let mut buf = [0u8; 16];
    std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut buf))
        .map_or_else(|_| Vec::new(), |n| buf[..n].to_vec())
}

/// What a member (its plain bytes) is: a member has no name to go by, so its magic tells. A cue
/// sheet counts when it keeps waves of its own.
fn member_holder(bytes: &[u8]) -> Option<Holder> {
    if awb::is_awb(bytes) {
        return Some(Holder::CriBank);
    }
    if acb::is_acb(bytes) {
        return acb::read(bytes)
            .is_ok_and(|a| a.memory.is_some())
            .then_some(Holder::CriCue);
    }
    let name = match bytes.get(..4) {
        Some(b"CWAV") => "member.bcwav",
        Some(b"CWAR") => "member.bcwar",
        Some(b"CSTM") => "member.bcstm",
        Some(b"CSAR") => "member.bcsar",
        _ if golf::is(bytes) || moflex::is(bytes) => "member",
        _ => "",
    };
    Holder::of(name, bytes)
}

/// 16-bit samples as audio from -1 to 1.
fn to_audio(rate: u32, pcm: &[Vec<i16>], looping: Option<(u32, u32)>) -> Audio {
    Audio {
        rate,
        channels: pcm
            .iter()
            .map(|c| c.iter().map(|&v| f32::from(v) / 32768.0).collect())
            .collect(),
        looping: looping.map(|(s, e)| (s as usize, e as usize)),
    }
}

impl AudioProject {
    pub fn open(root: &Path) -> Result<AudioProject, AudioError> {
        let not_project = || {
            AudioError::Project(format!(
                "{} is not an unpacked project (no readable citrus.toml)",
                root.display()
            ))
        };
        let text = citrus_core::output::read_manifest(root).ok_or_else(not_project)?;
        let manifest: Manifest = toml::from_str(&text).map_err(|_| not_project())?;
        Ok(AudioProject {
            root: root.to_path_buf(),
            folders: manifest.content.into_iter().map(|c| c.folder).collect(),
        })
    }

    /// The project's audio files, by path, and those inside DARC, SARC and NARC files at any
    /// depth, by address.
    pub fn files(&self) -> Vec<AudioFile> {
        self.listed(true)
    }

    /// The project's own audio files, without those inside containers: what a front end lists
    /// when its file tree tells it the members (by their kinds) already.
    pub fn loose_files(&self) -> Vec<AudioFile> {
        self.listed(false)
    }

    fn listed(&self, inside: bool) -> Vec<AudioFile> {
        let mut out = Vec::new();
        for folder in &self.folders {
            let mut paths = Vec::new();
            walk(
                &self.root.join(folder).join("romfs"),
                &format!("{folder}/romfs"),
                &mut paths,
            );
            paths.push(format!("{folder}/exefs/banner.bin"));
            for path in paths {
                let name = path.rsplit('/').next().unwrap_or(&path);
                let full = self.root.join(&path);
                if let Some(holder) = Holder::of(name, &head(&full)) {
                    out.push(AudioFile {
                        changed: self.changed(&path),
                        path: path.clone(),
                        holder,
                    });
                }
                if inside && members::may_walk(&full) {
                    self.files_inside(&path, &mut out);
                }
            }
        }
        out
    }

    /// The audio files inside the container `path`, at any depth, by address: its tables and
    /// each member's head read (a magic tells a sound file). Whether a member changed is asked
    /// once for the container.
    fn files_inside(&self, path: &str, out: &mut Vec<AudioFile>) {
        let mut found = Vec::new();
        let walked = members::walk(&self.root, path, &mut |m| {
            // a cue sheet tells whether it keeps waves only whole
            if acb::is_acb(m.head) && !m.whole {
                return if m.short {
                    members::Step::More
                } else {
                    members::Step::Whole
                };
            }
            if let Some(holder) = member_holder(m.head) {
                found.push((m.address.to_string(), holder));
            }
            members::Step::Enter
        });
        if walked.is_err() || found.is_empty() {
            return;
        }
        let changed = members::changed_addresses_until(&self.root, path, &|| false)
            .ok()
            .flatten()
            .unwrap_or_default();
        out.extend(found.into_iter().map(|(at, holder)| AudioFile {
            changed: changed.contains(&at),
            path: at,
            holder,
        }));
    }

    /// The bytes of the RomFS file `path` in the project or, with `original`, as unpacked.
    fn state(&self, path: &str, original: bool) -> Result<Vec<u8>, AudioError> {
        let kept = if original { self.kept(path)? } else { None };
        let full = match &kept {
            Some(backup) => self.inside(backup, path)?,
            None => self.checked_path(path)?,
        };
        read_bounded(&full)
    }

    /// Where the original of the file `path` is kept: this tool's own, else the one another tool
    /// keeps.
    fn kept(&self, path: &str) -> Result<Option<PathBuf>, AudioError> {
        let own = self.root.join(ORIGINALS).join(path);
        if own.is_file() {
            return Ok(Some(own));
        }
        Ok(members::tool_original(&self.root, path)?)
    }

    /// The loose groups of the cut archive `bytes` at `path`, each with its file: the one named for
    /// the group in the archive's folder or in a folder right below it.
    fn loose_groups(
        &self,
        path: &str,
        bytes: &[u8],
    ) -> Result<Vec<(Loose, Option<String>)>, AudioError> {
        let folder = path.rsplit_once('/').map_or("", |(f, _)| f);
        let mut files: HashMap<String, String> = HashMap::new();
        let mut look = |folder: &str, below: &mut Vec<String>| {
            let Ok(entries) = std::fs::read_dir(self.root.join(folder)) else {
                return;
            };
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let at = format!("{folder}/{name}");
                match e.file_type() {
                    Ok(t) if t.is_dir() => below.push(at),
                    Ok(t) if t.is_file() => {
                        if let Some(group) = name.strip_suffix(&format!(".{}", loose::EXTENSION)) {
                            files.entry(group.to_string()).or_insert(at);
                        }
                    }
                    _ => {}
                }
            }
        };
        let mut below = Vec::new();
        look(folder, &mut below);
        below.sort();
        for folder in below {
            look(&folder, &mut Vec::new());
        }
        let groups = loose::groups(&csar::read(bytes)?);
        Ok(groups
            .into_iter()
            .map(|g| {
                let file = files.get(&g.name).cloned();
                (g, file)
            })
            .collect())
    }

    /// `bytes` of the file at `path`; a cut sound archive joined with those of its loose groups
    /// that are there, as they are now or, with `original`, as unpacked.
    fn joined(&self, path: &str, bytes: Vec<u8>, original: bool) -> Result<Vec<u8>, AudioError> {
        if !loose::is_cut(&bytes, bytes.len() as u64) {
            return Ok(bytes);
        }
        let groups = self.loose_groups(path, &bytes)?;
        let mut found = Vec::new();
        for (group, file) in &groups {
            let Some(file) = file else {
                continue;
            };
            let part = self.state(file, original)?;
            // one of another size is not the group this archive knows
            if part.len() == group.size {
                found.push((group.file, part));
            }
        }
        if found.is_empty() {
            return Ok(bytes);
        }
        let groups: Vec<Loose> = groups.into_iter().map(|g| g.0).collect();
        loose::join(&bytes, &groups, &found)
    }

    /// What writing the joined archive `new` to `path` changes: its loose groups and the short
    /// file, each with its bytes now and then. The short file always comes along, so whoever
    /// shows it sees that something changed.
    fn pieces(&self, path: &str, new: &[u8]) -> Result<Vec<Piece>, AudioError> {
        let short = self.state(path, false)?;
        let groups = self.loose_groups(path, &short)?;
        let ids: Vec<u32> = groups.iter().map(|g| g.0.file).collect();
        let (archive, parts) = loose::split(new, &csar::read(new)?, &ids)?;
        let mut out = Vec::new();
        for ((group, file), part) in groups.into_iter().zip(parts) {
            let Some(file) = file else {
                continue;
            };
            let old = self.state(&file, false)?;
            if old.len() != group.size {
                return Err(AudioError::Audio(format!(
                    "{file} is not the group {path} knows: it has {} bytes, not {}",
                    old.len(),
                    group.size
                )));
            }
            out.push((file, old, part));
        }
        out.retain(|(_, old, new)| old != new);
        out.push((path.to_string(), short, archive));
        Ok(out)
    }

    /// The sound archive a loose group file belongs to: the cut one in its folder or in the one
    /// above that names the group.
    fn archive_of_group(&self, path: &str) -> Option<String> {
        path.strip_suffix(&format!(".{}", loose::EXTENSION))?;
        let folder = path.rsplit_once('/')?.0;
        let above = folder.rsplit_once('/').map(|(f, _)| f);
        for folder in [Some(folder), above].into_iter().flatten() {
            let mut names: Vec<String> = std::fs::read_dir(self.root.join(folder))
                .ok()?
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| format!("{folder}/{}", e.file_name().to_string_lossy()))
                .collect();
            names.sort();
            for name in names {
                if self.parts_of(&name).iter().any(|p| p == path) {
                    return Some(name);
                }
            }
        }
        None
    }

    /// The files of the loose groups of the archive at `path` (none for any other file).
    fn parts_of(&self, path: &str) -> Vec<String> {
        let cut = |full: &Path| {
            let len = std::fs::metadata(full).map_or(0, |m| m.len());
            loose::is_cut(&head(full), len)
        };
        // its original tells them too when the file itself is broken
        let bytes = if cut(&self.root.join(path)) {
            self.state(path, false)
        } else if cut(&self.root.join(ORIGINALS).join(path)) {
            self.state(path, true)
        } else {
            return Vec::new();
        };
        bytes
            .and_then(|b| self.loose_groups(path, &b))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|g| g.1)
            .collect()
    }

    /// The other files that go back with the one at `path`: for a cut sound archive its changed
    /// loose groups, for one of these the archive and the others.
    pub fn goes_with(&self, path: &str) -> Vec<String> {
        if members::is_member(&self.root, path) {
            return Vec::new();
        }
        let archive = self.archive_of_group(path);
        let mut all = self.parts_of(archive.as_deref().unwrap_or(path));
        all.extend(archive);
        all.retain(|f| f != path && matches!(self.kept(f), Ok(Some(_))));
        all
    }

    /// Whether the file at `path` was changed since unpacking (its original is kept); a sound
    /// archive also when only a loose group of it was.
    pub fn changed(&self, path: &str) -> bool {
        self.file_changed(path) || self.parts_of(path).iter().any(|p| self.file_changed(p))
    }

    fn file_changed(&self, path: &str) -> bool {
        if members::is_member(&self.root, path) {
            return self.garc_paths(path).is_ok()
                && members::changed(&self.root, path).unwrap_or(false);
        }
        // an archive changed through its members, compared in pieces
        if members::archive_changed(&self.root, path).unwrap_or(false) {
            return true;
        }
        // this tool's own original, else the one another tool keeps
        let own = self.root.join(ORIGINALS).join(path);
        let backup = if own.is_file() {
            Some(own)
        } else {
            members::tool_original(&self.root, path).ok().flatten()
        };
        backup.is_some_and(|b| std::fs::read(&b).ok() != std::fs::read(self.root.join(path)).ok())
    }

    /// What the file at `path` is, if it is one of the project's audio files.
    pub fn holder(&self, path: &str) -> Result<Holder, AudioError> {
        let refuse = || AudioError::NotAudio(path.to_string());
        if members::is_member(&self.root, path) {
            return Ok(self.garc_member(&self.root, path)?.0);
        }
        let full = self.checked_path(path)?;
        let name = path.rsplit('/').next().unwrap_or(path);
        Holder::of(name, &head(&full)).ok_or_else(refuse)
    }

    /// The file at `path`, if the path is one of the RomFS and stays in the project.
    fn checked_path(&self, path: &str) -> Result<PathBuf, AudioError> {
        let refuse = || AudioError::NotAudio(path.to_string());
        if path.contains('\\')
            || path.starts_with('/')
            || path
                .split('/')
                .any(|c| c.is_empty() || c == "." || c == "..")
            || !self.folders.iter().any(|f| {
                path.strip_prefix(f.as_str())
                    .is_some_and(|r| r.starts_with("/romfs/") || r == "/exefs/banner.bin")
            })
        {
            return Err(refuse());
        }
        self.inside(&self.root.join(path), path)
    }

    /// `full`, refused unless it stays inside the project: no link on the way out of it.
    fn inside(&self, full: &Path, path: &str) -> Result<PathBuf, AudioError> {
        let refuse = || AudioError::NotAudio(path.to_string());
        if std::fs::symlink_metadata(full).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(refuse());
        }
        let root = std::fs::canonicalize(&self.root).map_err(|_| refuse())?;
        let existing = full.ancestors().find(|a| a.exists()).ok_or_else(refuse)?;
        let real = std::fs::canonicalize(existing).map_err(|_| refuse())?;
        if real.starts_with(&root) {
            Ok(full.to_path_buf())
        } else {
            Err(refuse())
        }
    }

    /// Checks the GARC of the member at `path` and where its original is kept as plain paths.
    fn garc_paths(&self, path: &str) -> Result<(), AudioError> {
        let file = path.split_once("::").map_or(path, |(f, _)| f);
        self.checked_path(file)?;
        self.inside(&self.root.join(members::ORIGINALS).join(file), path)?;
        Ok(())
    }

    /// A member's holder and plain bytes, at any depth of any container, read below `base`
    /// (the project or where its originals are kept). Its content tells what it is.
    fn garc_member(&self, base: &Path, path: &str) -> Result<(Holder, Vec<u8>), AudioError> {
        self.garc_paths(path)?;
        let bytes = members::read(base, path)?;
        let holder = member_holder(&bytes).ok_or_else(|| match acb::is_acb(&bytes) {
            true => AudioError::Audio(format!(
                "{path} is a cue sheet without sounds of its own: it names those of a wave bank \
                 beside it"
            )),
            false => AudioError::NotAudio(path.to_string()),
        })?;
        Ok((holder, bytes))
    }

    fn read(&self, path: &str) -> Result<(Holder, Vec<u8>), AudioError> {
        if members::is_member(&self.root, path) {
            return self.garc_member(&self.root, path);
        }
        let holder = self.holder(path)?;
        let bytes = read_bounded(&self.inside(&self.root.join(path), path)?)?;
        Ok((holder, self.joined(path, bytes, false)?))
    }

    /// The bytes of the file at `path` as unpacked (the kept original, else the file).
    fn read_original(&self, path: &str) -> Result<Vec<u8>, AudioError> {
        self.holder(path)?;
        if members::is_member(&self.root, path) {
            let file = path.split_once("::").map_or(path, |(f, _)| f);
            // the top file's one original, wherever a tool kept it
            if let Some(backup) = members::first_original(&self.root, file)? {
                let base = backup.ancestors().nth(file.split('/').count());
                return Ok(self.garc_member(base.unwrap_or(&self.root), path)?.1);
            }
            return Ok(self.read(path)?.1);
        }
        self.joined(path, self.state(path, true)?, true)
    }

    /// The bytes of any file of the RomFS, or of a member of a container: what a listing
    /// ([`crate::score`]) is read from.
    pub fn bytes(&self, path: &str) -> Result<Vec<u8>, AudioError> {
        if members::is_member(&self.root, path) {
            self.garc_paths(path)?;
            return Ok(members::read(&self.root, path)?);
        }
        let bytes = read_bounded(&self.checked_path(path)?)?;
        // a loose file behind a codec, as a member comes unpacked
        let plain = citrustool_archive::wrap::unwrap(&bytes).map_or(bytes, |(_, plain)| plain);
        self.joined(path, plain, false)
    }

    /// The items of the file at `path`.
    pub fn items(&self, path: &str) -> Result<Vec<AudioItem>, AudioError> {
        let (holder, bytes) = self.read(path)?;
        self.named_items(path, holder, &bytes)
    }

    /// The file at `path` read once: what holds it, its bytes and its items.
    pub fn read_items(&self, path: &str) -> Result<(Holder, Vec<u8>, Vec<AudioItem>), AudioError> {
        let (holder, bytes) = self.read(path)?;
        let items = self.named_items(path, holder, &bytes)?;
        Ok((holder, bytes, items))
    }

    /// [`items_of`], a wave bank's waves named by the cues of the sheet beside it.
    fn named_items(
        &self,
        path: &str,
        holder: Holder,
        bytes: &[u8],
    ) -> Result<Vec<AudioItem>, AudioError> {
        let mut items = items_of(path, holder, bytes)?;
        if holder == Holder::CriBank {
            if let Ok(BankSheet::One(_, sheet)) = self.bank_sheet(path, bytes) {
                let ids = awb::read(bytes)?.ids;
                let sheet = acb::read(&sheet)?;
                let named = items
                    .iter()
                    .map(|i| {
                        let k = i.wave.map_or(0, |w| w.1);
                        (
                            k,
                            ids.get(k)
                                .and_then(|&id| sheet.name_of(id, true))
                                .map(str::to_string),
                        )
                    })
                    .collect::<Vec<_>>();
                name_waves(&mut items, &named);
            }
        }
        Ok(items)
    }

    /// The cue sheet that streams the wave bank `bank` (the member at `path`): the one sheet of
    /// its container that pairs with it.
    fn bank_sheet(&self, path: &str, bank: &[u8]) -> Result<BankSheet, AudioError> {
        let Some(p) = citrustool_archive::address::split(path) else {
            return Ok(BankSheet::None);
        };
        let Some((own, up)) = p.segments.split_last() else {
            return Ok(BankSheet::None);
        };
        let parent = std::iter::once(p.file.as_str())
            .chain(up.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(MEMBER_JOIN);
        let mut opened = members::open_container(&self.root, &parent)?;
        // a packed member's head is the plain prefix kept at its end
        let head = |opened: &mut members::Opened, m: &citrustool_archive::Member| {
            let head = opened.stored_part(m, 0, 8)?;
            if !head.starts_with(b"CRILAYLA") {
                return Ok::<_, AudioError>(head);
            }
            let len = m.range.end - m.range.start;
            let tail = opened.stored_part(m, len.saturating_sub(0x100), 0x100)?;
            Ok(citrustool_archive::crilayla::prefix_of(&tail)
                .map(|p| p[..p.len().min(8)].to_vec())
                .unwrap_or_default())
        };
        let mut sheets = Vec::new();
        let mut banks = Vec::new();
        for m in opened.members.clone() {
            if &m.segment == own {
                continue;
            }
            let h = head(&mut opened, &m)?;
            if awb::is_awb(&h) {
                banks.push(m);
            } else if acb::is_acb(&h) {
                let plain = opened.plain(&m)?.1;
                if acb::read(&plain).is_ok_and(|a| a.pairs(&plain, bank)) {
                    sheets.push((format!("{parent}{MEMBER_JOIN}{}", m.segment), plain));
                }
            }
        }
        // the one sheet must pair with no other bank (a twin, or one with the same table)
        let mut twin = false;
        if let [(_, sheet)] = sheets.as_slice() {
            let a = acb::read(sheet)?;
            for m in &banks {
                twin |= a.pairs(sheet, &opened.plain(m)?.1);
                if twin {
                    break;
                }
            }
        }
        Ok(match (sheets.len(), twin) {
            (0, _) => BankSheet::None,
            (1, false) => {
                let (at, b) = sheets.pop().expect("one");
                BankSheet::One(at, b)
            }
            _ => BankSheet::Ambiguous,
        })
    }

    /// Why the CRI file `path` cannot take the new sounds `new`, one answer for each: none where it
    /// can, and for other files. What [`Self::replace_all`] would say, without writing.
    pub(crate) fn cri_refusals(
        &self,
        path: &str,
        new: &[(&AudioItem, &Audio)],
    ) -> Result<Vec<Option<String>>, AudioError> {
        let (holder, bytes) = self.read(path)?;
        let (memory, sheet, streaming) = match holder {
            Holder::CriCue => (cue_memory(&bytes)?, bytes.clone(), false),
            Holder::CriBank => match self.bank_sheet(path, &bytes)? {
                BankSheet::One(_, sheet) => (&bytes[..], sheet, true),
                _ => return Ok(vec![Some(NO_SHEET.into()); new.len()]),
            },
            _ => return Ok(vec![None; new.len()]),
        };
        let waves = cri::waves(memory)?;
        let originals = items_of(path, holder, &self.read_original(path)?)?;
        let check = |item: &AudioItem, audio: &Audio| -> Result<(), AudioError> {
            let none = || AudioError::NotAudio(item.key());
            let (_, i) = item.wave.ok_or_else(none)?;
            let (id, like) = waves.get(i).ok_or_else(none)?;
            let original = originals.iter().find(|o| o.wave == item.wave);
            let looped = original.map_or(item.looping, |o| o.looping).is_some();
            let (samples, looping) = comes_as(item, audio, looped);
            if looping.is_some() && cri::Codec::of(like) == Some(cri::Codec::Adx) {
                adx::takes_loop(like)?;
            }
            if !awb::is_awb(memory) {
                // a CPK keeps sizes in cells of few bits, or one for all: only the encoded sound
                // shows whether it fits
                let p = edit::apply(
                    &edit::convert(audio, item.rate, &item.layout())?,
                    &Edit::default(),
                )?;
                let pcm: Vec<Vec<i16>> = (p.pcm.into_iter())
                    .map(|c| c.into_iter().take(samples as usize).collect())
                    .collect();
                let wave = cri::encode(like, item.rate, &pcm, looping)?;
                cri::replace(memory, &BTreeMap::from([(i, wave)])).map_err(|err| {
                    AudioError::Audio(format!("the file it lies in has no room for it: {err}"))
                })?;
            }
            acb::with_wave_facts(&sheet, *id, streaming, samples, looping).map(|_| ())
        };
        let refusal = |(item, audio): &(&AudioItem, &Audio)| {
            let refused = check(item, audio).err()?;
            Some(refused.to_string())
        };
        Ok(new.iter().map(refusal).collect())
    }

    /// What the item holds now, unpacked.
    pub fn pcm(&self, item: &AudioItem) -> Result<Vec<Vec<i16>>, AudioError> {
        let (holder, bytes) = self.read(&item.file)?;
        pcm_of(item, holder, &bytes)
    }

    /// The item's samples as unpacked.
    pub fn original_pcm(&self, item: &AudioItem) -> Result<Vec<Vec<i16>>, AudioError> {
        let holder = self.holder(&item.file)?;
        pcm_of(item, holder, &self.read_original(&item.file)?)
    }

    /// The item as unpacked (its loop and length before any change).
    pub fn unpacked(&self, item: &AudioItem) -> Result<AudioItem, AudioError> {
        let holder = self.holder(&item.file)?;
        self.named_items(&item.file, holder, &self.read_original(&item.file)?)?
            .into_iter()
            .find(|o| o.wave == item.wave)
            .ok_or_else(|| AudioError::NotAudio(item.key()))
    }

    /// The item's last imported audio (in the item's rate and channels), if it was replaced.
    pub fn source(&self, item: &AudioItem) -> Option<Audio> {
        let path = self.root.join(item.source_path());
        let bytes = read_bounded(&path).ok()?;
        wav::read(&bytes).ok()
    }

    /// Replaces `item` with `audio` (any rate; mono, stereo or the item's channel count) and
    /// `edit` on top. Without a loop of its own, the audio loops whole when the item looped.
    pub fn replace(&self, item: &AudioItem, audio: &Audio, edit: &Edit) -> Result<(), AudioError> {
        self.replace_placed(item, audio, edit, Placement::default())
    }

    /// [`AudioProject::replace`] into `placement` (a whole piece, or one track).
    pub fn replace_placed(
        &self,
        item: &AudioItem,
        audio: &Audio,
        edit: &Edit,
        placement: Placement,
    ) -> Result<(), AudioError> {
        self.replace_all_placed(&[(item.clone(), audio.clone(), *edit, placement)])
    }

    /// [`AudioProject::replace`] for several items; each file is written once.
    pub fn replace_all(&self, changes: &[(AudioItem, Audio, Edit)]) -> Result<(), AudioError> {
        let placed: Vec<_> = changes
            .iter()
            .map(|(i, a, e)| (i.clone(), a.clone(), *e, Placement::default()))
            .collect();
        self.replace_all_placed(&placed)
    }

    /// The item's audio before edits as the file holds it now: its last import, else decoded.
    fn base(&self, item: &AudioItem) -> Result<Audio, AudioError> {
        match self.source(item) {
            Some(a) if a.channels.len() == item.channels => Ok(a),
            _ => Ok(to_audio(item.rate, &self.pcm(item)?, item.looping)),
        }
    }

    /// [`AudioProject::replace_all`] with each import's placement.
    pub fn replace_all_placed(
        &self,
        changes: &[(AudioItem, Audio, Edit, Placement)],
    ) -> Result<(), AudioError> {
        let mut prepared = Vec::new();
        let mut sources = Vec::new();
        // whether each item looped as unpacked (not as last imported)
        let mut originals: HashMap<&str, Vec<AudioItem>> = HashMap::new();
        for (item, ..) in changes {
            if !originals.contains_key(item.file.as_str()) {
                let holder = self.holder(&item.file)?;
                let items = items_of(&item.file, holder, &self.read_original(&item.file)?)?;
                originals.insert(item.file.as_str(), items);
            }
        }
        for (item, audio, edit, placement) in changes {
            let looped = originals[item.file.as_str()]
                .iter()
                .find(|o| o.wave == item.wave)
                .map_or(item.looping.is_some(), |o| o.looping.is_some());
            let several = item.tracks.len() > 1;
            let track_layout = |t: &[u8]| Layout {
                channels: t.len(),
                tracks: Vec::new(),
            };
            match placement.target {
                Target::Track(n) => {
                    let track = item.tracks.get(n).ok_or_else(|| {
                        AudioError::Audio(format!("{} has no track {}", item.name, n + 1))
                    })?;
                    let base = self.base(item)?;
                    let new = edit::convert(audio, item.rate, &track_layout(track))?;
                    // the edit's level only: the stream keeps its length and loop
                    let level = Edit {
                        gain_db: edit.gain_db,
                        normalise: edit.normalise,
                        looping: edit::LoopChoice::Off,
                        trim: None,
                    };
                    let new = edit::apply(&new, &level)?;
                    let mut full = base.clone();
                    for (k, &c) in track.iter().enumerate() {
                        let samples: Vec<f32> =
                            new.pcm[k].iter().map(|&v| f32::from(v) / 32768.0).collect();
                        full.channels[usize::from(c)] = edit::fit(&samples, base.len());
                    }
                    let keep = (0..item.channels)
                        .map(|c| !track.contains(&(c as u8)))
                        .collect();
                    let p = edit::apply(
                        &full,
                        &Edit {
                            looping: edit::LoopChoice::Keep,
                            ..Edit::default()
                        },
                    )?;
                    prepared.push((item.clone(), p, keep));
                    sources.push((item.source_path(), full));
                }
                Target::Whole if several => {
                    let others = placement.others.ok_or_else(|| {
                        AudioError::Audio(format!(
                            "{} has {} tracks: choose whether its other tracks are muted or kept",
                            item.name,
                            item.tracks.len()
                        ))
                    })?;
                    let mut first =
                        edit::convert(audio, item.rate, &track_layout(&item.tracks[0]))?;
                    if first.looping.is_none() && looped {
                        first.looping = Some((0, first.len()));
                    }
                    let len = first.len();
                    let base = match others {
                        Others::Keep => Some(self.base(item)?),
                        Others::Mute => None,
                    };
                    let channels = (0..item.channels)
                        .map(
                            |c| match item.tracks[0].iter().position(|&t| usize::from(t) == c) {
                                Some(k) => first.channels[k].clone(),
                                None => base.as_ref().map_or_else(
                                    || vec![0.0; len],
                                    |b| edit::fit(&b.channels[c], len),
                                ),
                            },
                        )
                        .collect();
                    let full = Audio {
                        rate: item.rate,
                        channels,
                        looping: first.looping,
                    };
                    prepared.push((item.clone(), edit::apply(&full, edit)?, Vec::new()));
                    sources.push((item.source_path(), full));
                }
                Target::Whole => {
                    let mut converted = edit::convert(audio, item.rate, &item.layout())?;
                    if converted.looping.is_none() && looped {
                        converted.looping = Some((0, converted.len()));
                    }
                    prepared.push((item.clone(), edit::apply(&converted, edit)?, Vec::new()));
                    sources.push((item.source_path(), converted));
                }
            }
        }
        let _writing = citrus_core::writing::Hold::start();
        // the sources first, so an edit never starts from older audio than the file holds;
        // if the files cannot be written, the sources go back to what they were
        let mut before = Vec::new();
        for (path, converted) in &sources {
            let target = self.inside(&self.root.join(path), path)?;
            before.push((target.clone(), std::fs::read(&target).ok()));
            let pcm: Vec<Vec<i16>> = converted
                .channels
                .iter()
                .map(|c| {
                    c.iter()
                        .map(|&v| (v * 32768.0).round().clamp(-32768.0, 32767.0) as i16)
                        .collect()
                })
                .collect();
            let written = write(
                &target,
                &wav::write(converted.rate, &pcm, converted.looping),
                true,
            );
            if let Err(err) = written {
                undo(&before);
                return Err(err);
            }
        }
        if let Err(err) = self.write_items(&prepared) {
            undo(&before);
            return Err(err);
        }
        Ok(())
    }

    /// Applies `edit` to the item: to its last imported audio, else to what the file holds.
    pub fn edit(&self, item: &AudioItem, edit: &Edit) -> Result<(), AudioError> {
        let audio = match self.source(item) {
            Some(a) => a,
            None => to_audio(
                item.rate,
                &self.original_pcm(item)?,
                self.unpacked(item)?.looping,
            ),
        };
        self.write_items(&[(item.clone(), edit::apply(&audio, edit)?, Vec::new())])
    }

    /// Writes prepared audio into the items' files, keeping each file's original first.
    /// Each entry's channels marked in its mask stay as the file encodes them.
    fn write_items(&self, items: &[Write]) -> Result<(), AudioError> {
        // a cut sound archive and its groups belong together
        let _writing = citrus_core::writing::Hold::start();
        let mut by_file: BTreeMap<&str, Vec<&Write>> = BTreeMap::new();
        for entry in items {
            by_file
                .entry(entry.0.file.as_str())
                .or_default()
                .push(entry);
        }
        for (path, list) in by_file {
            let (holder, bytes) = self.read(path)?;
            let out = match holder {
                Holder::Stream => {
                    let (item, p, keep) = list
                        .last()
                        .map(|e| (&e.0, &e.1, &e.2))
                        .expect("one entry at least");
                    if item.wave.is_some() {
                        return Err(AudioError::NotAudio(item.key()));
                    }
                    let mut pcm = p.pcm.clone();
                    if let Some((_, end)) = p.looping {
                        pcm.iter_mut().for_each(|c| c.truncate(end));
                    }
                    cstm::write_keeping(&bytes, &pcm, p.looping.map(|(s, _)| s as u32), keep)?
                }
                Holder::Banner | Holder::Wave => {
                    let (item, p) = list
                        .last()
                        .map(|e| (&e.0, &e.1))
                        .expect("one entry at least");
                    if holder == Holder::Wave {
                        let version = cwav::read(&bytes)?.version;
                        cwav::write(version, item.rate, &p.pcm, p.looping)?
                    } else {
                        let mut banner = cbmd::read(&bytes).map_err(not_banner)?;
                        let version = cwav::read(&banner.sound)?.version;
                        banner.sound = cwav::write(version, item.rate, &p.pcm, p.looping)?;
                        banner.write().map_err(not_banner)?
                    }
                }
                Holder::WaveArchive => {
                    let mut waves = Vec::new();
                    let places = cwar::waves(&bytes)?;
                    for (item, p) in list.iter().map(|e| (&e.0, &e.1)) {
                        let (_, i) = item.wave.ok_or_else(|| AudioError::NotAudio(item.key()))?;
                        let &(at, size) = places
                            .get(i)
                            .ok_or_else(|| AudioError::NotAudio(item.key()))?;
                        let version = cwav::read(&bytes[at..at + size])?.version;
                        waves.push((i, cwav::write(version, item.rate, &p.pcm, p.looping)?));
                    }
                    cwar::replace(&bytes, &waves)?
                }
                Holder::Archive => {
                    let archive = csar::read(&bytes)?;
                    let mut per_warc: BTreeMap<usize, Vec<(usize, Vec<u8>)>> = BTreeMap::new();
                    for (item, p) in list.iter().map(|e| (&e.0, &e.1)) {
                        let (a, i) = item.wave.ok_or_else(|| AudioError::NotAudio(item.key()))?;
                        let warc = archive
                            .wave_archives
                            .get(a)
                            .and_then(|w| archive.file(&bytes, w.file))
                            .ok_or_else(|| AudioError::NotAudio(item.key()))?;
                        let (at, size) = *cwar::waves(warc)?
                            .get(i)
                            .ok_or_else(|| AudioError::NotAudio(item.key()))?;
                        let version = cwav::read(&warc[at..at + size])?.version;
                        let wave = cwav::write(version, item.rate, &p.pcm, p.looping)?;
                        per_warc.entry(a).or_default().push((i, wave));
                    }
                    let mut changes = HashMap::new();
                    for (a, waves) in per_warc {
                        let id = archive.wave_archives[a].file;
                        let warc = archive.file(&bytes, id).expect("checked above");
                        changes.insert(id, cwar::replace(warc, &waves)?);
                    }
                    csar::replace(&bytes, &archive, &changes)?
                }
                Holder::Video => return Err(AudioError::Audio(VIDEO_ONLY_READ.into())),
                Holder::CriBank | Holder::CriCue => {
                    let memory = match holder {
                        Holder::CriCue => cue_memory(&bytes)?,
                        _ => &bytes[..],
                    };
                    let old = cri::waves(memory)?;
                    let mut new = BTreeMap::new();
                    for (item, p) in list.iter().map(|e| (&e.0, &e.1)) {
                        let (_, i) = item.wave.ok_or_else(|| AudioError::NotAudio(item.key()))?;
                        let (_, like) =
                            old.get(i).ok_or_else(|| AudioError::NotAudio(item.key()))?;
                        let looping = p.looping.map(|(s, e)| (s as u32, e as u32));
                        let mut pcm = p.pcm.clone();
                        if let Some((_, end)) = p.looping {
                            pcm.iter_mut().for_each(|c| c.truncate(end));
                        }
                        let wave = cri::encode(like, item.rate, &pcm, looping)?;
                        let facts = cri::facts(&wave)?;
                        new.insert(i, (wave, facts));
                    }
                    if holder == Holder::CriCue {
                        cri::replace_in_sheet(&bytes, &new)?
                    } else {
                        // the sheet that streams the bank follows it, in the same write
                        let BankSheet::One(at, mut sheet) = self.bank_sheet(path, &bytes)? else {
                            return Err(AudioError::Audio(NO_SHEET.into()));
                        };
                        for (&i, (_, f)) in &new {
                            sheet =
                                acb::with_wave_facts(&sheet, old[i].0, true, f.samples, f.looping)?;
                        }
                        let waves = new.into_iter().map(|(i, (w, _))| (i, w)).collect();
                        let bank = cri::replace(&bytes, &waves)?;
                        let sheet = acb::with_stream(&sheet, &bytes, &bank)?;
                        self.garc_paths(path)?;
                        let writes = BTreeMap::from([(path.to_string(), bank), (at, sheet)]);
                        members::write_all(
                            &self.root,
                            &writes,
                            members::Keep::Original,
                            &citrustool_archive::wrap::no_progress,
                        )?;
                        continue;
                    }
                }
            };
            if members::is_member(&self.root, path) {
                self.garc_paths(path)?;
                members::write(&self.root, path, &out)?;
                continue;
            }
            let full = self.root.join(path);
            let len = std::fs::metadata(&full).map_err(io(&full))?.len();
            let pieces = if holder == Holder::Archive && loose::is_cut(&head(&full), len) {
                self.pieces(path, &out)?
            } else {
                vec![(path.to_string(), bytes, out)]
            };
            self.write_pieces(&pieces)?;
        }
        Ok(())
    }

    /// Writes files that belong together, keeping each one's original first; if one cannot be
    /// written, those before it go back to what they were.
    fn write_pieces(&self, pieces: &[Piece]) -> Result<(), AudioError> {
        for (path, old, _) in pieces {
            let backup = self.inside(&self.root.join(ORIGINALS).join(path), path)?;
            if members::first_original(&self.root, path)?.is_none() {
                write(&backup, old, false)?;
            }
        }
        let mut before = Vec::new();
        for (path, old, new) in pieces {
            let target = self.inside(&self.root.join(path), path)?;
            before.push((target.clone(), Some(old.clone())));
            if let Err(err) = write(&target, new, true) {
                before.pop();
                undo(&before);
                return Err(err);
            }
        }
        Ok(())
    }

    /// The imported audio kept for members of the archive at `path`.
    fn member_sources(&self, path: &str) -> Vec<PathBuf> {
        let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
        let prefix = source_name(&format!("{file}{MEMBER_JOIN}"));
        let Ok(entries) = std::fs::read_dir(self.root.join(SOURCES).join(folder)) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
            .map(|e| e.path())
            .collect()
    }

    /// Puts the file at `path` back as unpacked and forgets its items' imported audio; false
    /// when it was not changed. A cut sound archive and its loose groups go back together,
    /// whichever of them is asked for ([`Self::goes_with`]).
    pub fn restore(&self, path: &str) -> Result<bool, AudioError> {
        self.checked_path(path)?;
        let _writing = citrus_core::writing::Hold::start();
        let with = self.goes_with(path);
        let mut restored = self.restore_file(path)?;
        for file in with {
            restored |= self.restore_file(&file)?;
        }
        Ok(restored)
    }

    fn restore_file(&self, path: &str) -> Result<bool, AudioError> {
        // whatever has become of the file: only the way there counts
        self.checked_path(path)?;
        let backup = self.inside(&self.root.join(ORIGINALS).join(path), path)?;
        let name = source_name(path);
        let mut sources = vec![
            self.root.join(SOURCES).join(format!("{name}.wav")),
            self.root.join(SOURCES).join(&name),
        ];
        // a whole archive takes its members' imported audio with it
        if !members::is_member(&self.root, path) {
            sources.extend(self.member_sources(path));
        }
        // checked before anything changes: never delete through a link out of the project
        for s in &sources {
            if s.exists() || std::fs::symlink_metadata(s).is_ok() {
                self.inside(s, path)?;
            }
        }
        let restored = if members::is_member(&self.root, path) {
            self.garc_paths(path)?;
            // a bank's sheet was written with it, so it goes back with it
            let sheet = match self.holder(path) {
                Ok(Holder::CriBank) => match self.bank_sheet(path, &self.read(path)?.1)? {
                    BankSheet::One(at, _) => Some(at),
                    _ => None,
                },
                _ => None,
            };
            let bank = members::restore(&self.root, path)?;
            let sheet = match sheet {
                Some(at) => members::restore(&self.root, &at)?,
                None => false,
            };
            bank || sheet
        } else {
            // this tool's own original is the later one (made from the file as it was then),
            // the archive's original from member changes the earlier one: both go, earlier last
            let own = backup.is_file();
            if own {
                let original = read_bounded(&backup)?;
                write(&self.inside(&self.root.join(path), path)?, &original, true)?;
                std::fs::remove_file(&backup).map_err(io(&backup))?;
                members::restore_archive(&self.root, path)? || own
            } else if let Some(other) = members::tool_original(&self.root, path)? {
                // another tool kept the one original: putting it back undoes its changes too
                members::put_back(&self.root, path, &other)?;
                true
            } else {
                members::restore_archive(&self.root, path)?
            }
        };
        // the imported audio goes only once the file is back
        for s in &sources {
            if s.is_file() {
                std::fs::remove_file(s).map_err(io(s))?;
            } else if s.is_dir() {
                std::fs::remove_dir_all(s).map_err(io(s))?;
            }
        }
        Ok(restored)
    }
}

/// An item's prepared audio for writing, and the channels to keep as the file encodes them.
type Write = (AudioItem, Prepared, Vec<bool>);

/// A file to write: its path, its bytes now and then.
type Piece = (String, Vec<u8>, Vec<u8>);

/// Puts source files back as they were before a failed replace.
fn undo(before: &[(PathBuf, Option<Vec<u8>>)]) {
    for (path, bytes) in before {
        let _ = match bytes {
            Some(b) => write(path, b, true).map_err(|e| std::io::Error::other(e.to_string())),
            None => std::fs::remove_file(path),
        };
    }
}

/// The items of an audio file's bytes.
/// A wave as one item.
fn wave_item(path: &str, name: String, wave: Option<(usize, usize)>, w: &cwav::Wave) -> AudioItem {
    AudioItem {
        file: path.to_string(),
        wave,
        name,
        rate: w.rate,
        channels: w.channels,
        samples: w.samples,
        looping: w.looping.then_some((w.loop_start, w.samples)),
        tracks: Vec::new(),
        track_volumes: Vec::new(),
        used_by: Vec::new(),
        codec: None,
    }
}

fn not_banner(e: citrustool_texture::TextureError) -> AudioError {
    AudioError::Audio(e.to_string())
}

fn items_of(path: &str, holder: Holder, bytes: &[u8]) -> Result<Vec<AudioItem>, AudioError> {
    let stem = || {
        let file = path.rsplit('/').next().unwrap_or(path);
        file.rsplit_once('.').map_or(file, |(s, _)| s).to_string()
    };
    match holder {
        Holder::CriBank => cri_items(path, bytes, None),
        Holder::CriCue => cri_items(path, cue_memory(bytes)?, Some(&acb::read(bytes)?)),
        Holder::Banner => {
            let banner = cbmd::read(bytes).map_err(not_banner)?;
            let w = cwav::read(&banner.sound)?;
            Ok(vec![wave_item(path, "banner_sound".into(), None, &w)])
        }
        Holder::Wave => Ok(vec![wave_item(path, stem(), None, &cwav::read(bytes)?)]),
        Holder::Video => {
            let movie = moflex::read(bytes)?;
            let several = movie.sounds().count() > 1;
            let mut out = Vec::new();
            for (i, sound) in movie.sounds().enumerate() {
                let moflex::Kind::Sound {
                    codec,
                    rate,
                    channels,
                } = sound.kind
                else {
                    continue;
                };
                out.push(AudioItem {
                    file: path.to_string(),
                    wave: several.then_some((0, i)),
                    name: if several {
                        format!("{}/{i}", stem())
                    } else {
                        stem()
                    },
                    rate,
                    channels,
                    samples: u32::try_from(sound.samples()).unwrap_or(u32::MAX),
                    looping: None,
                    tracks: Vec::new(),
                    track_volumes: Vec::new(),
                    used_by: Vec::new(),
                    codec: Some(codec.name()),
                });
            }
            Ok(out)
        }
        Holder::WaveArchive => cwar::waves(bytes)?
            .iter()
            .enumerate()
            .map(|(i, &(at, size))| {
                let w = cwav::read(&bytes[at..at + size])?;
                Ok(wave_item(
                    path,
                    format!("{}/{i:03}", stem()),
                    Some((0, i)),
                    &w,
                ))
            })
            .collect(),
        Holder::Stream => {
            let s = cstm::read(bytes)?;
            let stem = path.rsplit('/').next().unwrap_or(path);
            let stem = stem.rsplit_once('.').map_or(stem, |(s, _)| s);
            Ok(vec![AudioItem {
                file: path.to_string(),
                wave: None,
                name: stem.to_string(),
                rate: s.rate,
                channels: s.channels,
                samples: s.samples,
                looping: s.looping.then_some((s.loop_start, s.samples)),
                tracks: cstm::tracks(&s)
                    .iter()
                    .map(|t| t.channels.clone())
                    .collect(),
                track_volumes: cstm::tracks(&s).iter().map(|t| t.volume).collect(),
                used_by: Vec::new(),
                codec: None,
            }])
        }
        Holder::Archive => {
            let archive = csar::read(bytes)?;
            let mut warcs: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
            let mut out = Vec::new();
            for w in archive.waves(bytes)? {
                let file = archive
                    .file(bytes, archive.wave_archives[w.archive].file)
                    .unwrap_or_default();
                let list = match warcs.get(&w.archive) {
                    Some(l) => l.clone(),
                    None => {
                        let l = cwar::waves(file)?;
                        warcs.insert(w.archive, l.clone());
                        l
                    }
                };
                let Some(&(at, size)) = list.get(w.index) else {
                    continue;
                };
                let Ok(info) = cwav::read(&file[at..at + size]) else {
                    continue;
                };
                out.push(AudioItem {
                    file: path.to_string(),
                    wave: Some((w.archive, w.index)),
                    name: w.name,
                    rate: info.rate,
                    channels: info.channels,
                    samples: info.samples,
                    looping: info.looping.then_some((info.loop_start, info.samples)),
                    tracks: Vec::new(),
                    track_volumes: Vec::new(),
                    used_by: w.used_by,
                    codec: None,
                });
            }
            Ok(out)
        }
    }
}

/// An item's samples from its file's bytes.
fn pcm_of(item: &AudioItem, holder: Holder, bytes: &[u8]) -> Result<Vec<Vec<i16>>, AudioError> {
    match (holder, item.wave) {
        (Holder::Stream, None) => Ok(cstm::decode(bytes)?.1),
        (Holder::Wave, None) => Ok(cwav::decode(bytes)?.1),
        (Holder::Banner, None) => {
            let banner = cbmd::read(bytes).map_err(not_banner)?;
            Ok(cwav::decode(&banner.sound)?.1)
        }
        (Holder::WaveArchive, Some((_, i))) => {
            let (at, size) = *cwar::waves(bytes)?
                .get(i)
                .ok_or_else(|| AudioError::NotAudio(item.key()))?;
            Ok(cwav::decode(&bytes[at..at + size])?.1)
        }
        (Holder::Archive, Some((a, i))) => {
            let archive = csar::read(bytes)?;
            let warc = archive
                .wave_archives
                .get(a)
                .and_then(|w| archive.file(bytes, w.file))
                .ok_or_else(|| AudioError::NotAudio(item.key()))?;
            let (at, size) = *cwar::waves(warc)?
                .get(i)
                .ok_or_else(|| AudioError::NotAudio(item.key()))?;
            Ok(cwav::decode(&warc[at..at + size])?.1)
        }
        (Holder::CriBank, Some((_, i))) => cri::decode(&cri::wave_at(bytes, i)?),
        (Holder::Video, wave) => {
            let movie = moflex::read(bytes)?;
            let sound = movie
                .sounds()
                .nth(wave.map_or(0, |(_, i)| i))
                .ok_or_else(|| AudioError::NotAudio(item.key()))?;
            movie.decode(bytes, sound)
        }
        (Holder::CriCue, Some((_, i))) => cri::decode(&cri::wave_at(cue_memory(bytes)?, i)?),
        _ => Err(AudioError::NotAudio(item.key())),
    }
}

/// Which cue sheet streams a wave bank.
enum BankSheet {
    /// None found beside it.
    None,
    /// This one (its address and bytes).
    One(String, Vec<u8>),
    /// More than one, or another bank the sheet pairs with as well.
    Ambiguous,
}

/// The waves a cue sheet keeps: its memory bank or CPK of waves.
fn cue_memory(b: &[u8]) -> Result<&[u8], AudioError> {
    match acb::read(b)?.memory {
        Some(acb::Memory::Awb(r) | acb::Memory::Cpk(r)) => Ok(&b[r]),
        None => Err(AudioError::Audio(
            "this cue sheet keeps no waves of its own".into(),
        )),
    }
}

/// How many samples `audio` has once it is at `item`'s rate, and its loop: as a replace makes them,
/// the whole of it when the item `looped` and the audio says nothing. What comes after a loop is
/// not kept.
fn comes_as(item: &AudioItem, audio: &Audio, looped: bool) -> (u32, Option<(u32, u32)>) {
    let scale = f64::from(item.rate) / f64::from(audio.rate.max(1));
    let at = |v: usize| (v as f64 * scale).round() as u32;
    let len = audio.len();
    let looping = audio.looping.or(looped.then_some((0, len)));
    let looping = looping.map(|(s, e)| (s, e.min(len)));
    let looping = looping.filter(|(s, e)| s < e);
    let looping = looping.map(|(s, e)| (at(s), at(e)));
    (looping.map_or(at(len), |(_, end)| end), looping)
}

/// The waves of a bank (or a sheet's memory) `memory` as items: `wave: (0, index)`, named by
/// `sheet`'s cues where it names them, else "wave N".
fn cri_items(
    path: &str,
    memory: &[u8],
    sheet: Option<&acb::Acb>,
) -> Result<Vec<AudioItem>, AudioError> {
    let mut items = Vec::new();
    let mut named = Vec::new();
    for (i, (id, w)) in cri::waves(memory)?.into_iter().enumerate() {
        let Ok(f) = cri::facts(&w) else { continue };
        named.push((
            i,
            sheet.and_then(|s| s.name_of(id, false)).map(str::to_string),
        ));
        items.push(AudioItem {
            file: path.to_string(),
            wave: Some((0, i)),
            name: String::new(),
            rate: f.rate,
            channels: f.channels,
            samples: f.samples,
            looping: f.looping,
            tracks: Vec::new(),
            track_volumes: Vec::new(),
            used_by: Vec::new(),
            codec: Some(f.codec.name()),
        });
    }
    name_waves(&mut items, &named);
    Ok(items)
}

/// Names CRI waves: (index, cue name) per item, "wave N" where there is none, a name met before
/// followed by its wave.
fn name_waves(items: &mut [AudioItem], named: &[(usize, Option<String>)]) {
    let mut seen = std::collections::HashSet::new();
    for (item, (i, name)) in items.iter_mut().zip(named) {
        item.name = match name {
            Some(n) if seen.insert(n.clone()) => n.clone(),
            Some(n) => format!("{n} (wave {i})"),
            None => format!("wave {i}"),
        };
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::edit::LoopChoice;
    use crate::testing::tone;

    pub(crate) use crate::testing::{ARCHIVE, STREAM, sample_project as sample};

    fn stereo(len: usize, rate: u32) -> Audio {
        let c: Vec<f32> = tone(len, rate, 220.0, 16_000.0)
            .iter()
            .map(|&v| f32::from(v) / 32768.0)
            .collect();
        Audio {
            rate,
            channels: vec![c.clone(), c],
            looping: None,
        }
    }

    #[test]
    fn sound_by_magic_any_name() {
        let dir = sample();
        let (stream, archive) = (
            std::fs::read(dir.path().join(STREAM)).unwrap(),
            std::fs::read(dir.path().join(ARCHIVE)).unwrap(),
        );
        let w = crate::cwav::write(
            0x0201_0000,
            16_000,
            &[tone(800, 16_000, 300.0, 9000.0)],
            None,
        )
        .unwrap();
        for (rel, bytes, holder) in [
            ("0000/romfs/x/a.stm", stream, Holder::Stream),
            ("0000/romfs/x/b.sar", archive, Holder::Archive),
            ("0000/romfs/x/c.wav", w.clone(), Holder::Wave),
            (
                "0000/romfs/x/d.bin",
                crate::testing::cwar_bytes(&[w]),
                Holder::WaveArchive,
            ),
        ] {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            let p = AudioProject::open(dir.path()).unwrap();
            assert!(
                p.files()
                    .iter()
                    .any(|f| f.path == rel && f.holder == holder),
                "{rel}"
            );
            assert_eq!(p.holder(rel).unwrap(), holder);
            assert!(!p.items(rel).unwrap().is_empty(), "{rel}");
        }
    }

    #[test]
    fn a_video_gives_its_sound_and_is_not_written() {
        use crate::folder;
        use crate::testing::{SILENT_VIDEO, VIDEO, add_videos, moflex_with};
        let dir = sample();
        add_videos(dir.path());
        let p = AudioProject::open(dir.path()).unwrap();
        let holders: Vec<_> = p.files().into_iter().map(|f| (f.path, f.holder)).collect();
        for path in [VIDEO, SILENT_VIDEO] {
            assert!(holders.contains(&(path.to_string(), Holder::Video)));
        }
        assert_eq!(p.items(SILENT_VIDEO).unwrap(), []);
        let item = p.items(VIDEO).unwrap().remove(0);
        assert_eq!(item.facts_list(), "IMA-ADPCM, 2 channels, 32728 Hz, 0.3 s");
        assert!(item.plays());
        let pcm = p.pcm(&item).unwrap();
        assert_eq!((pcm.len(), pcm[0].len()), (2, 10_240));
        // it goes out with the music, and a changed WAV of it is refused with the reason
        let music = folder::Filter {
            prefix: Some("0000/romfs/Movie".into()),
            streams: true,
            ..folder::Filter::default()
        };
        let none = &citrus_core::output::Cancel::default();
        let project_out = tempfile::tempdir().unwrap();
        let out = project_out.path().join("wavs");
        let report = folder::export(&p, &music, &out, none).unwrap();
        assert_eq!((report.files, report.items), (2, 1), "{:?}", report.skipped);
        let wav = walkdir(&out)
            .into_iter()
            .find(|f| f.extension().is_some_and(|e| e == "wav"));
        std::fs::write(wav.unwrap(), wav::write(32_728, &pcm[..1], None)).unwrap();
        let back = folder::import(&p, &out, true, None, none).unwrap();
        assert_eq!(back.changes.len(), 0);
        assert!(
            back.refused[0].1.contains("cannot be replaced"),
            "{:?}",
            back.refused
        );
        let audio = to_audio(32_728, &pcm, None);
        let before = std::fs::read(dir.path().join(VIDEO)).unwrap();
        let err = p.replace(&item, &audio, &Edit::default()).unwrap_err();
        assert_eq!(err.to_string(), VIDEO_ONLY_READ);
        assert_eq!(std::fs::read(dir.path().join(VIDEO)).unwrap(), before);
        assert!(p.source(&item).is_none(), "nothing is kept of it");
        // the other codec, and one that no game has
        std::fs::write(dir.path().join(VIDEO), moflex_with(Some(0))).unwrap();
        let item = p.items(VIDEO).unwrap().remove(0);
        assert_eq!(item.facts_list(), "FastAudio, 2 channels, 32728 Hz, 0.3 s");
        assert!(item.plays());
        let pcm = p.pcm(&item).unwrap();
        assert_eq!((pcm.len(), pcm[0].len()), (2, 10_240));
        assert_eq!(pcm[0], pcm[1]);
        assert!(pcm[0][5000..].iter().any(|s| s.abs() > 40));
        std::fs::write(dir.path().join(VIDEO), moflex_with(Some(7))).unwrap();
        let item = p.items(VIDEO).unwrap().remove(0);
        assert!(!item.plays());
        let err = p.pcm(&item).unwrap_err().to_string();
        assert!(err.contains("an unknown codec is not supported"), "{err}");
    }

    fn walkdir(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            match e.path().is_dir() {
                true => out.extend(walkdir(&e.path())),
                false => out.push(e.path()),
            }
        }
        out
    }

    #[test]
    fn files_and_items() {
        let dir = sample();
        let p = AudioProject::open(dir.path()).unwrap();
        let files = p.files();
        assert_eq!(
            files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            [ARCHIVE, STREAM]
        );
        let stream = p.items(STREAM).unwrap();
        assert_eq!(stream.len(), 1);
        assert_eq!(stream[0].name, "town");
        assert_eq!(
            stream[0].facts(),
            "2 channels · 1 track · 32,728 Hz · 0.9 s · loops 0.4 s–0.9 s"
        );
        assert_eq!(
            stream[0].facts_list(),
            "2 channels, 1 track, 32728 Hz, 0.9 s, loops 0.4 s–0.9 s"
        );
        let waves = p.items(ARCHIVE).unwrap();
        assert_eq!(waves.len(), 6);
        assert_eq!(waves[0].name, "BANK_A/000");
        assert_eq!(waves[0].used_by, ["BANK_A", "SE_SEQ"]);
        assert!(p.items("0000/romfs/notes.txt").is_err());
        assert!(p.items("../x.bcstm").is_err());
    }

    #[test]
    fn replacing_a_stream_keeps_the_original_and_the_source() {
        let dir = sample();
        let p = AudioProject::open(dir.path()).unwrap();
        let item = p.items(STREAM).unwrap().remove(0);
        p.replace(&item, &stereo(44_100 * 2, 44_100), &Edit::default())
            .unwrap();
        assert!(p.changed(STREAM));
        let now = p.items(STREAM).unwrap().remove(0);
        // resampled to the original's rate; looping whole because the original looped
        assert_eq!(now.rate, 32_728);
        assert_eq!(now.looping.map(|l| l.0), Some(0));
        assert_eq!(now.samples, 65_456);
        assert_eq!(p.original_pcm(&now).unwrap()[0].len(), 30_000);
        assert_eq!(p.source(&now).unwrap().len(), 65_456);
        // an edit starts from the source, not from the encoded stream
        p.edit(
            &now,
            &Edit {
                trim: Some((0, 20_000)),
                looping: LoopChoice::Off,
                ..Edit::default()
            },
        )
        .unwrap();
        let edited = p.items(STREAM).unwrap().remove(0);
        assert_eq!((edited.samples, edited.looping), (20_000, None));
        // a new import without a loop of its own loops whole: the stream looped as unpacked
        p.replace(&edited, &stereo(10_000, 32_728), &Edit::default())
            .unwrap();
        assert_eq!(p.items(STREAM).unwrap()[0].looping, Some((0, 10_000)));
        assert!(p.restore(STREAM).unwrap());
        assert_eq!(p.items(STREAM).unwrap()[0], item);
        assert!(p.source(&item).is_none());
        assert!(!p.restore(STREAM).unwrap());
    }

    #[test]
    fn replacing_waves_of_the_archive() {
        let dir = sample();
        let p = AudioProject::open(dir.path()).unwrap();
        let waves = p.items(ARCHIVE).unwrap();
        let mono = Audio {
            channels: vec![stereo(8000, 22_050).channels[0].clone()],
            ..stereo(8000, 22_050)
        };
        p.replace_all(&[
            (waves[0].clone(), mono.clone(), Edit::default()),
            (
                waves[3].clone(),
                stereo(4000, 16_000),
                Edit {
                    gain_db: -6.0,
                    ..Edit::default()
                },
            ),
        ])
        .unwrap();
        let now = p.items(ARCHIVE).unwrap();
        assert_eq!(now.len(), 6);
        assert_eq!((now[0].rate, now[0].samples), (16_000, 5805));
        assert_eq!(now[3].samples, 4000);
        assert_eq!(now[1], waves[1]);
        assert_eq!(p.pcm(&now[5]).unwrap(), p.original_pcm(&waves[5]).unwrap());
        assert!(p.restore(ARCHIVE).unwrap());
        assert_eq!(p.items(ARCHIVE).unwrap(), waves);
    }
}
#[cfg(test)]
mod review_tests {
    use super::*;
    use crate::edit::LoopChoice;
    use crate::testing::{STREAM, sample_project};

    #[test]
    fn edits_without_an_import_start_from_the_unpacked_loop() {
        let dir = sample_project();
        let p = AudioProject::open(dir.path()).unwrap();
        let item = p.items(STREAM).unwrap().remove(0);
        p.edit(
            &item,
            &Edit {
                trim: Some((0, 20_000)),
                ..Edit::default()
            },
        )
        .unwrap();
        let now = p.items(STREAM).unwrap().remove(0);
        // a second edit of the whole unpacked stream keeps its loop where it was unpacked
        p.edit(
            &now,
            &Edit {
                gain_db: -1.0,
                ..Edit::default()
            },
        )
        .unwrap();
        let again = p.items(STREAM).unwrap().remove(0);
        assert_eq!(
            (again.samples, again.looping),
            (30_000, Some((14_336, 30_000)))
        );
        let _ = LoopChoice::Keep;
    }

    #[cfg(unix)]
    fn stereo(len: usize) -> Audio {
        let c: Vec<f32> = crate::testing::tone(len, 32_728, 220.0, 9000.0)
            .iter()
            .map(|&v| f32::from(v) / 32768.0)
            .collect();
        Audio {
            rate: 32_728,
            channels: vec![c.clone(), c],
            looping: None,
        }
    }

    #[cfg(unix)]
    fn read_only(dir: &Path, on: bool) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            dir,
            std::fs::Permissions::from_mode(if on { 0o555 } else { 0o755 }),
        )
        .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_write_leaves_no_new_source_and_a_failed_restore_keeps_it() {
        let dir = sample_project();
        let p = AudioProject::open(dir.path()).unwrap();
        let item = p.items(STREAM).unwrap().remove(0);
        let streams = dir.path().join("0000/romfs/Sound/stream");
        read_only(&streams, true);
        assert!(p.replace(&item, &stereo(5000), &Edit::default()).is_err());
        read_only(&streams, false);
        assert!(
            p.source(&item).is_none(),
            "a source for audio that was never written"
        );
        p.replace(&item, &stereo(5000), &Edit::default()).unwrap();
        read_only(&streams, true);
        assert!(p.restore(STREAM).is_err());
        read_only(&streams, false);
        assert!(
            p.source(&item).is_some(),
            "the source went before the file came back"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_citrus_folder_is_not_written_through() {
        let dir = sample_project();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join(".citrus")).unwrap();
        let p = AudioProject::open(dir.path()).unwrap();
        let item = p.items(STREAM).unwrap().remove(0);
        assert!(p.replace(&item, &stereo(5000), &Edit::default()).is_err());
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
        // a linked source folder: restore must not delete through it
        std::fs::remove_file(dir.path().join(".citrus")).unwrap();
        p.replace(&item, &stereo(5000), &Edit::default()).unwrap();
        let sources = dir.path().join(SOURCES);
        std::fs::remove_dir_all(&sources).unwrap();
        let keep = outside
            .path()
            .join("0000/romfs/Sound/stream/town.bcstm.wav");
        std::fs::create_dir_all(keep.parent().unwrap()).unwrap();
        std::fs::write(&keep, b"someone else's").unwrap();
        std::os::unix::fs::symlink(outside.path(), &sources).unwrap();
        let _ = p.restore(STREAM);
        assert!(keep.is_file(), "deleted through the link");
    }
}
#[cfg(test)]
mod track_tests {
    use super::*;
    use crate::testing::{cstm_bytes, sample_project, tone};

    const SHOP: &str = "0000/romfs/Sound/stream/shop.bcstm";

    fn shop() -> (tempfile::TempDir, AudioProject, AudioItem) {
        let dir = sample_project();
        let (a, b) = (
            tone(40_000, 32_728, 300.0, 9000.0),
            tone(40_000, 32_728, 800.0, 3000.0),
        );
        let bytes = cstm_bytes(
            &[a.clone(), a, b.clone(), b],
            32_728,
            Some(&[&[0, 1], &[2, 3]]),
            Some(14_336),
        );
        std::fs::write(dir.path().join(SHOP), bytes).unwrap();
        let p = AudioProject::open(dir.path()).unwrap();
        let item = p.items(SHOP).unwrap().remove(0);
        (dir, p, item)
    }

    fn mono(len: usize, freq: f64) -> Audio {
        let c = tone(len, 22_050, freq, 12_000.0)
            .iter()
            .map(|&v| f32::from(v) / 32768.0)
            .collect();
        Audio {
            rate: 22_050,
            channels: vec![c],
            looping: None,
        }
    }

    fn place(target: Target, others: Option<Others>) -> Placement {
        Placement { target, others }
    }

    #[test]
    fn a_stream_lists_its_tracks_and_volumes() {
        let (_d, _p, item) = shop();
        assert_eq!(item.tracks, [vec![0, 1], vec![2, 3]]);
        assert_eq!(item.track_volumes, [100, 100]);
    }

    #[test]
    fn one_track_is_fitted_and_the_others_stay_bit_for_bit() {
        let (_d, p, item) = shop();
        let before = p.pcm(&item).unwrap();
        p.replace_placed(
            &item,
            &mono(5000, 600.0),
            &Edit::default(),
            place(Target::Track(1), None),
        )
        .unwrap();
        let now = p.items(SHOP).unwrap().remove(0);
        assert_eq!((now.samples, now.looping), (item.samples, item.looping));
        let after = p.pcm(&now).unwrap();
        assert_eq!(after[0], before[0]);
        assert_eq!(after[1], before[1]);
        assert_ne!(after[2], before[2]);
        assert_eq!(after[2], after[3]);
        // filled with silence after the new track's end
        assert!(after[2][10_000..].iter().all(|&v| v.abs() < 8));
    }

    #[test]
    fn a_whole_piece_asks_about_the_other_tracks() {
        let (_d, p, item) = shop();
        let err = p
            .replace_placed(
                &item,
                &mono(20_000, 600.0),
                &Edit::default(),
                place(Target::Whole, None),
            )
            .unwrap_err();
        assert!(err.to_string().contains("2 tracks"), "{err}");
        assert!(!p.changed(SHOP));
    }

    #[test]
    fn a_whole_piece_mutes_or_keeps_the_other_tracks() {
        let (_d, p, item) = shop();
        let before = p.pcm(&item).unwrap();
        p.replace_placed(
            &item,
            &mono(20_000, 600.0),
            &Edit::default(),
            place(Target::Whole, Some(Others::Mute)),
        )
        .unwrap();
        let now = p.items(SHOP).unwrap().remove(0);
        let pcm = p.pcm(&now).unwrap();
        assert!(pcm[2].iter().chain(&pcm[3]).all(|&v| v == 0));
        assert!(pcm[0].iter().any(|&v| v.abs() > 5000));
        p.replace_placed(
            &now,
            &mono(20_000, 600.0),
            &Edit::default(),
            place(Target::Whole, Some(Others::Keep)),
        )
        .unwrap();
        let kept = p.pcm(&p.items(SHOP).unwrap()[0]).unwrap();
        // the other tracks as the file held them before this import: muted now
        assert!(kept[2].iter().all(|&v| v == 0));
        p.restore(SHOP).unwrap();
        let item = p.items(SHOP).unwrap().remove(0);
        p.replace_placed(
            &item,
            &mono(20_000, 600.0),
            &Edit::default(),
            place(Target::Whole, Some(Others::Keep)),
        )
        .unwrap();
        let kept = p.pcm(&p.items(SHOP).unwrap()[0]).unwrap();
        let err: f64 = kept[2]
            .iter()
            .zip(&before[2])
            .map(|(&a, &b)| (f64::from(a) - f64::from(b)).abs())
            .sum::<f64>()
            / kept[2].len() as f64;
        assert!(err < 40.0, "{err}");
    }

    #[test]
    fn a_damaged_file_still_goes_back_and_the_same_bytes_are_not_a_change() {
        let dir = crate::testing::sample_project();
        let p = AudioProject::open(dir.path()).unwrap();
        let file = p.files()[0].path.clone();
        let file = file.as_str();
        let target = dir.path().join(file);
        let raw = std::fs::read(&target).unwrap();
        let backup = dir.path().join(ORIGINALS).join(file);
        std::fs::create_dir_all(backup.parent().unwrap()).unwrap();
        std::fs::write(&backup, &raw).unwrap();
        assert!(!p.changed(file), "the same bytes");
        std::fs::write(&target, b"garbage").unwrap();
        assert!(p.restore(file).unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), raw);
    }

    #[test]
    fn a_banners_sound_goes_and_comes_back_and_the_pictures_stay() {
        let pcm = vec![vec![100i16; 4000]];
        let wave = cwav::write(0x0002_0000, 32000, &pcm, None).unwrap();
        let part = vec![0x11, 3, 0, 0, 0, 1, 2, 3];
        let banner = citrustool_texture::testing::cbmd_bytes(&[(0, part.clone())], &wave);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("citrus.toml"),
            "[[content]]\nfolder = \"0000\"\n",
        )
        .unwrap();
        let path = "0000/exefs/banner.bin";
        std::fs::create_dir_all(dir.path().join("0000/exefs")).unwrap();
        std::fs::write(dir.path().join(path), &banner).unwrap();
        let p = AudioProject::open(dir.path()).unwrap();
        assert_eq!(p.files()[0].holder, Holder::Banner);
        let item = p.items(path).unwrap().remove(0);
        assert_eq!((item.rate, item.samples, item.channels), (32000, 4000, 1));
        let new = Audio {
            rate: 32000,
            channels: vec![vec![0.25; 8000]],
            looping: None,
        };
        p.replace(&item, &new, &Edit::default()).unwrap();
        let now = p.items(path).unwrap().remove(0);
        assert_eq!(now.samples, 8000);
        let bytes = std::fs::read(dir.path().join(path)).unwrap();
        assert_eq!(cbmd::read(&bytes).unwrap().parts[0].bytes, part);
        assert!(p.restore(path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), banner);
    }

    #[test]
    fn a_file_of_one_wave_or_of_a_wave_archive_is_read_and_written() {
        let pcm = vec![vec![100i16; 4000]];
        let wave = cwav::write(0x0002_0000, 32000, &pcm, None).unwrap();
        let archive = crate::testing::cwar_bytes(&[wave.clone(), wave.clone()]);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("citrus.toml"),
            "[[content]]\nfolder = \"0000\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("0000/romfs")).unwrap();
        std::fs::write(dir.path().join("0000/romfs/a.bcwav"), &wave).unwrap();
        std::fs::write(dir.path().join("0000/romfs/b.bcwar"), &archive).unwrap();
        let p = AudioProject::open(dir.path()).unwrap();
        assert_eq!(p.files().len(), 2);
        let new = Audio {
            rate: 32000,
            channels: vec![vec![0.25; 8000]],
            looping: None,
        };
        let one = p.items("0000/romfs/a.bcwav").unwrap().remove(0);
        p.replace(&one, &new, &Edit::default()).unwrap();
        assert_eq!(p.items("0000/romfs/a.bcwav").unwrap()[0].samples, 8000);
        let two = p.items("0000/romfs/b.bcwar").unwrap();
        assert_eq!(two.len(), 2);
        p.replace(&two[1], &new, &Edit::default()).unwrap();
        let now = p.items("0000/romfs/b.bcwar").unwrap();
        assert_eq!((now[0].samples, now[1].samples), (4000, 8000));
    }

    const GARC: &str = "0000/romfs/a/0/0/0";

    /// A GARC with a wave in entry 0 and, LZ11-packed, a pack with a wave in entry 1.
    fn garc_project() -> tempfile::TempDir {
        use citrustool_archive::testing::{garc_bytes, pack_bytes};
        let wave = cwav::write(0x0002_0000, 32000, &[vec![100i16; 4000]], None).unwrap();
        let pack = pack_bytes(b"PK", 4, &[b"other", &wave]);
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                vec![(0, wave, 0)],
                vec![(0, citrustool_archive::lz11::compress(&pack), 0)],
            ],
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("citrus.toml"),
            "[[content]]\nfolder = \"0000\"\n",
        )
        .unwrap();
        let full = dir.path().join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, garc).unwrap();
        dir
    }

    fn quiet() -> Audio {
        Audio {
            rate: 32000,
            channels: vec![vec![0.25; 8000]],
            looping: None,
        }
    }

    #[test]
    fn audio_reads_a_member() {
        let dir = garc_project();
        let p = AudioProject::open(dir.path()).unwrap();
        for at in ["::0000", "::0001::1"] {
            let path = format!("{GARC}{at}");
            assert_eq!(p.holder(&path).unwrap(), Holder::Wave, "{at}");
            assert_eq!(p.items(&path).unwrap()[0].samples, 4000, "{at}");
        }
        assert!(p.holder(&format!("{GARC}::0001::0")).is_err(), "no audio");
    }

    const NARC: &str = "0000/romfs/n.narc";

    /// A nameless NARC: an unknown file as member 0, a Yaz0-packed SARC as member 1 with a wave
    /// and a file of no sound in it.
    fn nested_project() -> tempfile::TempDir {
        use citrustool_archive::testing::{narc_bytes, sarc_bytes};
        let wave = cwav::write(0x0002_0000, 32000, &[vec![100i16; 4000]], None).unwrap();
        let sarc = sarc_bytes(false, 0x20, &[("se/w.bcwav", &wave), ("x.bin", b"plain")]);
        let packed = citrustool_archive::yaz0::compress(&sarc);
        let narc = narc_bytes(
            false,
            false,
            4,
            &[("0", b"unknown data".as_slice()), ("1", &packed)],
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("citrus.toml"),
            "[[content]]\nfolder = \"0000\"\n",
        )
        .unwrap();
        let full = dir.path().join(NARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, narc).unwrap();
        dir
    }

    #[test]
    fn audio_lists_sound_files_in_containers() {
        let dir = nested_project();
        let p = AudioProject::open(dir.path()).unwrap();
        let files: Vec<(String, Holder)> =
            p.files().into_iter().map(|f| (f.path, f.holder)).collect();
        assert_eq!(files, [(format!("{NARC}::1::se/w.bcwav"), Holder::Wave)]);
    }

    #[test]
    fn audio_reads_a_nested_member() {
        let dir = nested_project();
        let p = AudioProject::open(dir.path()).unwrap();
        let path = format!("{NARC}::1::se/w.bcwav");
        assert_eq!(p.holder(&path).unwrap(), Holder::Wave);
        assert_eq!(p.items(&path).unwrap()[0].samples, 4000);
        for other in ["::0", "::1::x.bin"] {
            assert!(
                matches!(
                    p.holder(&format!("{NARC}{other}")),
                    Err(AudioError::NotAudio(_))
                ),
                "{other} holds no sound"
            );
        }
    }

    #[test]
    fn audio_saves_two_levels_deep() {
        let dir = nested_project();
        let before = std::fs::read(dir.path().join(NARC)).unwrap();
        let p = AudioProject::open(dir.path()).unwrap();
        let path = format!("{NARC}::1::se/w.bcwav");
        let item = p.items(&path).unwrap().remove(0);
        p.replace(&item, &quiet(), &Edit::default()).unwrap();
        assert_eq!(p.items(&path).unwrap()[0].samples, 8000);
        assert_eq!(p.unpacked(&item).unwrap().samples, 4000, "the original");
        let read = |at: &str| citrustool_archive::members::read(dir.path(), at).unwrap();
        assert_eq!(read(&format!("{NARC}::0")), b"unknown data");
        assert_eq!(read(&format!("{NARC}::1::x.bin")), b"plain");
        let kept = dir
            .path()
            .join(citrustool_archive::members::ORIGINALS)
            .join(NARC);
        assert_eq!(
            std::fs::read(kept).unwrap(),
            before,
            "one original, kept whole"
        );
        assert!(p.changed(&path));
    }

    #[test]
    fn audio_restores_a_nested_member() {
        let dir = nested_project();
        let before = std::fs::read(dir.path().join(NARC)).unwrap();
        let p = AudioProject::open(dir.path()).unwrap();
        let path = format!("{NARC}::1::se/w.bcwav");
        assert!(!p.restore(&path).unwrap(), "nothing kept yet");
        let item = p.items(&path).unwrap().remove(0);
        p.replace(&item, &quiet(), &Edit::default()).unwrap();
        assert!(p.restore(&path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(NARC)).unwrap(), before);
        assert!(!p.changed(&path));
    }

    #[test]
    fn a_second_tool_tells_and_restores_a_file_another_tool_kept() {
        let dir = nested_project();
        let file = "0000/romfs/w.bcwav";
        let wave = cwav::write(0x0002_0000, 32000, &[vec![100i16; 4000]], None).unwrap();
        std::fs::write(dir.path().join(file), &wave).unwrap();
        let other = dir.path().join(".citrus/hex/original").join(file);
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, &wave).unwrap();
        let p = AudioProject::open(dir.path()).unwrap();
        let item = p.items(file).unwrap().remove(0);
        let sound = p.pcm(&item).unwrap();
        p.replace(&item, &quiet(), &Edit::default()).unwrap();
        assert!(p.pcm(&item).unwrap() != sound);
        assert!(
            !dir.path().join(ORIGINALS).join(file).exists(),
            "one original"
        );
        assert!(p.changed(file), "marked changed here too");
        assert!(
            p.original_pcm(&item).unwrap() == sound,
            "the original plays the other tool's original"
        );
        assert!(
            p.restore(file).unwrap(),
            "restored through the other tool's original"
        );
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), wave);
        assert!(
            !dir.path().join(".citrus/hex/original/0000").exists(),
            "no empty folders"
        );
        assert!(!p.changed(file));
    }

    #[test]
    fn loose_files_leave_members_to_the_file_tree() {
        let dir = nested_project();
        let p = AudioProject::open(dir.path()).unwrap();
        assert!(p.loose_files().is_empty());
        assert_eq!(p.files().len(), 1);
    }

    #[test]
    fn audio_saves_a_member_and_the_archive_rebuilds() {
        let dir = garc_project();
        let before = std::fs::read(dir.path().join(GARC)).unwrap();
        let p = AudioProject::open(dir.path()).unwrap();
        let path = format!("{GARC}::0001::1");
        let item = p.items(&path).unwrap().remove(0);
        p.replace(&item, &quiet(), &Edit::default()).unwrap();
        assert_eq!(p.items(&path).unwrap()[0].samples, 8000);
        assert_eq!(p.items(&format!("{GARC}::0000")).unwrap()[0].samples, 4000);
        assert_eq!(p.unpacked(&item).unwrap().samples, 4000, "the original");
        assert_eq!(
            std::fs::read(
                dir.path()
                    .join(citrustool_archive::members::ORIGINALS)
                    .join(GARC)
            )
            .unwrap(),
            before
        );
    }

    #[test]
    fn audio_restores_a_member() {
        let dir = garc_project();
        let before = std::fs::read(dir.path().join(GARC)).unwrap();
        let p = AudioProject::open(dir.path()).unwrap();
        let path = format!("{GARC}::0000");
        assert!(!p.restore(&path).unwrap());
        let item = p.items(&path).unwrap().remove(0);
        p.replace(&item, &quiet(), &Edit::default()).unwrap();
        assert!(p.source(&item).is_some());
        assert!(p.restore(&path).unwrap());
        assert!(p.source(&item).is_none(), "the imported audio goes too");
        assert_eq!(std::fs::read(dir.path().join(GARC)).unwrap(), before);
        assert!(
            !dir.path()
                .join(citrustool_archive::members::ORIGINALS)
                .join(GARC)
                .exists()
        );
    }

    #[test]
    fn a_whole_archive_undo_drops_its_members_sources() {
        let dir = garc_project();
        let p = AudioProject::open(dir.path()).unwrap();
        let path = format!("{GARC}::0001::1");
        let item = p.items(&path).unwrap().remove(0);
        p.replace(&item, &quiet(), &Edit::default()).unwrap();
        assert!(p.changed(&path));
        assert!(p.source(&item).is_some());
        assert!(p.restore(GARC).unwrap());
        assert!(
            p.source(&item).is_none(),
            "an undone import must not come back"
        );
        assert!(!p.changed(&path));
    }

    #[test]
    fn member_sources_have_names_every_system_can_store() {
        let dir = garc_project();
        let p = AudioProject::open(dir.path()).unwrap();
        let item = p.items(&format!("{GARC}::0001::1")).unwrap().remove(0);
        let name = item.source_path();
        assert!(!name.contains(':'), "{name}");
        assert_eq!(source_name("a/b::0001::2"), "a/b@-0001@-2");
        assert_eq!(
            source_file(&source_name("a/b::0001.1::2")),
            "a/b::0001.1::2"
        );
    }

    #[test]
    fn source_names_are_injective_and_the_cleanup_spares_other_files() {
        for (a, b) in [
            ("a/x@0001", "a/x::0001"),
            ("a/x@@y", "a/x@::y"),
            ("a/@:", "a/::"),
        ] {
            assert_ne!(source_name(a), source_name(b), "{a} {b}");
            assert_eq!(source_file(&source_name(a)), a);
            assert_eq!(source_file(&source_name(b)), b);
        }
        let dir = garc_project();
        let p = AudioProject::open(dir.path()).unwrap();
        // the imported audio of a real file named like the archive's member
        let neighbour = dir
            .path()
            .join(SOURCES)
            .join(format!("{}.wav", source_name(&format!("{GARC}@0001"))));
        std::fs::create_dir_all(neighbour.parent().unwrap()).unwrap();
        std::fs::write(&neighbour, b"keep").unwrap();
        let item = p.items(&format!("{GARC}::0001::1")).unwrap().remove(0);
        p.replace(&item, &quiet(), &Edit::default()).unwrap();
        assert!(p.restore(GARC).unwrap());
        assert!(p.source(&item).is_none());
        assert!(neighbour.is_file(), "another file's audio");
    }

    use crate::testing::{CRI_CPK as CPK, cri_project, cri_tone};

    fn sine(n: usize) -> Audio {
        Audio {
            rate: 32000,
            channels: vec![
                cri_tone(n, 500.0)
                    .iter()
                    .map(|&v| f32::from(v) / 32768.0)
                    .collect(),
            ],
            looping: None,
        }
    }

    fn member(p: &AudioProject, holder: Holder, k: usize) -> String {
        p.files()
            .into_iter()
            .filter(|f| f.holder == holder)
            .nth(k)
            .unwrap()
            .path
    }

    #[test]
    fn cri_members_are_audio() {
        let dir = cri_project();
        let p = AudioProject::open(dir.path()).unwrap();
        let mut found: Vec<Holder> = p
            .files()
            .into_iter()
            .filter(|f| f.path.starts_with(CPK))
            .map(|f| f.holder)
            .collect();
        found.sort_by_key(|h| format!("{h:?}"));
        assert_eq!(found, [Holder::CriBank, Holder::CriCue, Holder::CriCue]);
    }

    #[test]
    fn cri_waves_list_with_cue_names() {
        let dir = cri_project();
        let p = AudioProject::open(dir.path()).unwrap();
        let cue = p.items(&member(&p, Holder::CriCue, 0)).unwrap();
        let names: Vec<_> = cue.iter().map(|i| (i.name.as_str(), i.samples)).collect();
        assert_eq!(names, [("jump", 6000), ("voice", 3000)]);
        assert_eq!(cue[0].looping, Some((0, 6000)));
        let bank = p.items(&member(&p, Holder::CriBank, 0)).unwrap();
        assert_eq!((bank[0].name.as_str(), bank[0].samples), ("song", 9000));
        let in_cpk = p.items(&member(&p, Holder::CriCue, 1)).unwrap();
        assert_eq!(
            in_cpk.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(p.pcm(&bank[0]).unwrap()[0].len(), 9000);
    }

    #[test]
    fn replacing_a_streamed_wave_updates_its_cue_sheet() {
        let dir = cri_project();
        let p = AudioProject::open(dir.path()).unwrap();
        let at = member(&p, Holder::CriBank, 0);
        let item = p.items(&at).unwrap().remove(0);
        p.replace(&item, &sine(12_000), &Edit::default()).unwrap();
        let now = p.items(&at).unwrap();
        assert_eq!((now[0].name.as_str(), now[0].samples), ("song", 12_000));
        assert!(p.changed(&at), "the bank");
        assert!(p.changed(&at.replace("::2", "::1")), "its sheet");
        let bank = members::read(&p.root, &at).unwrap();
        let sheet_at = at.replace("::2", "::1");
        let sheet = members::read(&p.root, &sheet_at).unwrap();
        let acb = acb::read(&sheet).unwrap();
        assert!(acb.pairs(&sheet, &bank));
        let t = citrustool_archive::utf::read(&sheet).unwrap();
        let w = t.data(&sheet, 0, "WaveformTable").unwrap();
        let wt = citrustool_archive::utf::read(&sheet[w.clone()]).unwrap();
        assert_eq!(wt.uint(&sheet[w], 0, "NumSamples"), Some(12_000));
    }

    #[test]
    fn replacing_a_memory_wave_in_a_cpk_of_waves() {
        let dir = cri_project();
        let p = AudioProject::open(dir.path()).unwrap();
        let at = member(&p, Holder::CriCue, 1);
        let items = p.items(&at).unwrap();
        p.replace(&items[1], &sine(7000), &Edit::default()).unwrap();
        let now = p.items(&at).unwrap();
        assert_eq!((now[0].samples, now[1].samples), (6000, 7000));
        assert!(p.files().iter().any(|f| f.path == at && f.changed));
        // the ADX of the other sheet too
        let other = member(&p, Holder::CriCue, 0);
        let items = p.items(&other).unwrap();
        p.replace(&items[1], &sine(5000), &Edit::default()).unwrap();
        assert_eq!(p.items(&other).unwrap()[1].samples, 5000);
    }

    #[test]
    fn an_import_says_before_it_writes_what_a_sheet_refuses() {
        use crate::folder::{Filter, export, import};
        use citrus_core::output::Cancel;
        let dir = cri_project();
        let before = std::fs::read(dir.path().join(CPK)).unwrap();
        let p = AudioProject::open(dir.path()).unwrap();
        // this sheet says once for both of its sounds that they do not loop
        let at = member(&p, Holder::CriCue, 1);
        let out = tempfile::tempdir().unwrap();
        let out = out.path().join("wavs");
        export(&p, &Filter::default(), &out, &Cancel::default()).unwrap();
        let list = std::fs::read_to_string(out.join(crate::folder::MANIFEST)).unwrap();
        let list: toml::Table = list.parse().unwrap();
        let wavs: Vec<PathBuf> = list["item"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["file"].as_str() == Some(&at))
            .map(|item| out.join(item["wav"].as_str().unwrap()))
            .collect();
        assert_eq!(wavs.len(), 2, "{at}");
        let pcm = vec![cri_tone(4000, 500.0)];
        std::fs::write(&wavs[0], wav::write(22_050, &pcm, None)).unwrap();
        std::fs::write(&wavs[1], wav::write(22_050, &pcm, Some((100, 4000)))).unwrap();
        for apply in [false, true] {
            let r = import(&p, &out, apply, None, &Cancel::default()).unwrap();
            assert_eq!(r.changes.len(), 1, "{r:?}");
            assert_eq!(r.refused.len(), 1, "{r:?}");
            assert!(r.refused[0].1.contains("give this one no loop"), "{r:?}");
            assert_eq!(
                std::fs::read(dir.path().join(CPK)).unwrap() == before,
                !apply
            );
        }
        let now = p.items(&at).unwrap();
        assert!(now[0].looping.is_none() && now[0].samples != 6000);
        assert_eq!(now[1].samples, 6000);
    }

    #[test]
    fn an_import_goes_past_a_sound_that_cannot_go_in() {
        use crate::folder::{Filter, export, import};
        use citrus_core::output::Cancel;
        let dir = cri_project();
        let p = AudioProject::open(dir.path()).unwrap();
        let out = tempfile::tempdir().unwrap();
        let out = out.path().join("wavs");
        export(&p, &Filter::default(), &out, &Cancel::default()).unwrap();
        let list = std::fs::read_to_string(out.join(crate::folder::MANIFEST)).unwrap();
        let list: toml::Table = list.parse().unwrap();
        let first = member(&p, Holder::CriCue, 0);
        let items = list["item"].as_array().unwrap();
        // the first sheet's waves loop and do not; a WAV without a word on it loops as the wave did
        let pcm = vec![cri_tone(4000, 500.0)];
        for item in items {
            let wav = out.join(item["wav"].as_str().unwrap());
            std::fs::write(&wav, wav::write(22_050, &pcm, None)).unwrap();
        }
        // one with nothing in it does not stop the others, and is named beforehand
        let empty = out.join(items[0]["wav"].as_str().unwrap());
        std::fs::write(&empty, wav::write(22_050, &[Vec::new()], None)).unwrap();
        for apply in [false, true] {
            let r = import(&p, &out, apply, None, &Cancel::default()).unwrap();
            assert_eq!((r.refused.len(), r.changes.len()), (1, items.len() - 1));
            assert!(r.refused[0].1.contains("empty"), "{r:?}");
        }
        std::fs::write(&empty, wav::write(22_050, &pcm, None)).unwrap();
        for item in items {
            let wav = out.join(item["wav"].as_str().unwrap());
            std::fs::write(&wav, wav::write(22_050, &[cri_tone(4100, 500.0)], None)).unwrap();
        }
        let dry = import(&p, &out, false, None, &Cancel::default()).unwrap();
        assert_eq!(dry.refused, [], "{dry:?}");
        assert_eq!(dry.changes.len(), items.len());
        let done = import(&p, &out, true, None, &Cancel::default()).unwrap();
        assert_eq!(done.refused, [], "{done:?}");
        let now = p.items(&first).unwrap();
        assert!(now[0].looping.is_some() && now[1].looping.is_none());
        // and the next time nothing is left to do
        let again = import(&p, &out, false, None, &Cancel::default()).unwrap();
        assert_eq!(again.changes, [], "{again:?}");
    }

    #[test]
    fn a_sheet_that_only_names_a_bank_says_so() {
        let dir = cri_project();
        let p = AudioProject::open(dir.path()).unwrap();
        // the second member streams the bank after it
        let err = p.items(&format!("{CPK}::1")).unwrap_err().to_string();
        assert!(err.contains("names those of a wave bank"), "{err}");
    }

    #[test]
    fn a_packed_twin_bank_keeps_both_read_only() {
        let dir = crate::testing::cri_project_with(true);
        let before = std::fs::read(dir.path().join(CPK)).unwrap();
        let p = AudioProject::open(dir.path()).unwrap();
        let at = member(&p, Holder::CriBank, 0);
        let item = p.items(&at).unwrap().remove(0);
        let err = p.replace(&item, &sine(4000), &Edit::default()).unwrap_err();
        assert!(err.to_string().contains("more than one bank"), "{err}");
        assert!(std::fs::read(dir.path().join(CPK)).unwrap() == before);
    }

    #[test]
    fn restoring_a_bank_restores_its_sheet() {
        let dir = cri_project();
        let before = std::fs::read(dir.path().join(CPK)).unwrap();
        let p = AudioProject::open(dir.path()).unwrap();
        let at = member(&p, Holder::CriBank, 0);
        let item = p.items(&at).unwrap().remove(0);
        p.replace(&item, &sine(4000), &Edit::default()).unwrap();
        assert!(p.restore(&at).unwrap());
        // the sheet follows its bank back, so the whole CPK is as it was
        assert!(std::fs::read(dir.path().join(CPK)).unwrap() == before);
        // and the bank still pairs: it can be written again
        let item = p.items(&at).unwrap().remove(0);
        p.replace(&item, &sine(3000), &Edit::default()).unwrap();
    }

    #[test]
    fn restore_gives_the_cpk_back() {
        let dir = cri_project();
        let before = std::fs::read(dir.path().join(CPK)).unwrap();
        let p = AudioProject::open(dir.path()).unwrap();
        let at = member(&p, Holder::CriBank, 0);
        let item = p.items(&at).unwrap().remove(0);
        p.replace(&item, &sine(4000), &Edit::default()).unwrap();
        assert_ne!(std::fs::read(dir.path().join(CPK)).unwrap(), before);
        assert!(p.restore(CPK).unwrap());
        assert_eq!(std::fs::read(dir.path().join(CPK)).unwrap(), before);
    }
}

#[cfg(test)]
mod loose_tests {
    use super::*;
    use crate::testing::{LOOSE_ARCHIVE, loose_project, tone};

    const GROUP_A: &str = "0000/romfs/Sound/extData/GROUP_A.bcgrp";
    const GROUP_B: &str = "0000/romfs/Sound/extData/GROUP_B.bcgrp";

    /// Every file of the project outside `.citrus`, by path.
    fn all(root: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut paths = Vec::new();
        walk(&root.join("0000"), "0000", &mut paths);
        paths
            .into_iter()
            .map(|p| (p.clone(), std::fs::read(root.join(p)).unwrap()))
            .collect()
    }

    fn sound(len: usize) -> Audio {
        to_audio(16_000, &[tone(len, 16_000, 500.0, 9000.0)], None)
    }

    #[test]
    fn a_cut_archive_plays_and_changes_with_its_loose_groups() {
        let dir = loose_project();
        let root = dir.path();
        let before = all(root);
        let project = AudioProject::open(root).unwrap();
        let (holder, bytes, items) = project.read_items(LOOSE_ARCHIVE).unwrap();
        assert_eq!(holder.read_only(&bytes), None);
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        // the first two archives lie in the loose group
        assert_eq!(
            names,
            [
                "BANK_A/000",
                "BANK_A/001",
                "SE_WAVE/000",
                "SE_WAVE/001",
                "WARC_2/000",
                "WARC_2/001"
            ]
        );
        assert!(!project.changed(LOOSE_ARCHIVE));
        assert!(project.goes_with(LOOSE_ARCHIVE).is_empty());

        // a longer wave in the group, and one of the same length
        for (item, len) in [(2, 5000), (0, items[0].samples as usize)] {
            project
                .replace(&items[item], &sound(len), &Edit::default())
                .unwrap();
            let now = project.items(LOOSE_ARCHIVE).unwrap();
            assert_eq!(now[item].samples as usize, len);
            assert_eq!(now.len(), 6);
            let changed = all(root);
            assert_ne!(changed[GROUP_A], before[GROUP_A]);
            assert_eq!(changed[GROUP_B], before[GROUP_B]);
            assert!(project.changed(LOOSE_ARCHIVE));
            assert_eq!(
                project.original_pcm(&items[item]).unwrap()[0].len(),
                items[item].samples as usize
            );
            // either of the two takes the other back with it
            let ask = if item == 2 { GROUP_A } else { LOOSE_ARCHIVE };
            assert_eq!(project.goes_with(ask).len(), 1);
            assert!(project.restore(ask).unwrap());
            assert_eq!(all(root), before);
            assert!(!project.changed(LOOSE_ARCHIVE));
            assert!(!project.restore(ask).unwrap());
        }

        // a wave of the archive's own moves the groups in its table, not in their files
        project
            .replace(&items[4], &sound(7000), &Edit::default())
            .unwrap();
        let changed = all(root);
        assert_eq!(changed[GROUP_A], before[GROUP_A]);
        assert!(changed[LOOSE_ARCHIVE].len() > before[LOOSE_ARCHIVE].len());
        assert_eq!(project.items(LOOSE_ARCHIVE).unwrap()[4].samples, 7000);
        assert!(project.restore(LOOSE_ARCHIVE).unwrap());
        assert_eq!(all(root), before);
    }

    #[test]
    fn a_group_that_is_missing_or_of_another_size_is_told() {
        let dir = loose_project();
        let root = dir.path();
        let project = AudioProject::open(root).unwrap();
        std::fs::remove_file(root.join(GROUP_A)).unwrap();
        let (holder, bytes, items) = project.read_items(LOOSE_ARCHIVE).unwrap();
        // what the project has can change
        assert_eq!(holder.read_only(&bytes), None);
        let own = items.iter().find(|i| i.name == "WARC_2/000").unwrap();
        project.replace(own, &sound(900), &Edit::default()).unwrap();
        assert!(!root.join(GROUP_A).exists());
        assert!(project.restore(LOOSE_ARCHIVE).unwrap());
        // a group another tool left at another size may hold the wave too
        std::fs::write(root.join(GROUP_A), b"CGRP of another size").unwrap();
        let why = project.replace(own, &sound(900), &Edit::default());
        let why = why.unwrap_err().to_string();
        assert!(why.contains("GROUP_A.bcgrp is not the group"), "{why}");
        assert!(!project.changed(LOOSE_ARCHIVE));
        // without any group the archive is only read
        std::fs::remove_dir_all(root.join("0000/romfs/Sound/extData")).unwrap();
        let (holder, bytes, _) = project.read_items(LOOSE_ARCHIVE).unwrap();
        assert_eq!(holder.read_only(&bytes).as_deref(), Some(LOOSE_ONLY_READ));
        assert!(project.replace(own, &sound(900), &Edit::default()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_group_that_cannot_be_written_leaves_all_as_it_was() {
        use std::os::unix::fs::PermissionsExt;
        let dir = loose_project();
        let root = dir.path();
        let before = all(root);
        let project = AudioProject::open(root).unwrap();
        let item = project.items(LOOSE_ARCHIVE).unwrap().remove(2);
        let folder = root.join("0000/romfs/Sound");
        let mode = |v| std::fs::Permissions::from_mode(v);
        // the group can be written, the archive after it cannot
        std::fs::set_permissions(&folder, mode(0o555)).unwrap();
        let blocked = std::fs::write(folder.join("probe"), b"x").is_err();
        let done = project.replace(&item, &sound(5000), &Edit::default());
        std::fs::set_permissions(&folder, mode(0o755)).unwrap();
        if blocked {
            assert!(done.is_err());
            assert_eq!(all(root), before);
            assert!(!project.changed(LOOSE_ARCHIVE));
        }
    }
}
