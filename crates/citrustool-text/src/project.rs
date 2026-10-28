//! A project's game text: which files hold text, reading them, and saving edits back into the
//! project (with the original kept under `.citrus/text/original/`).

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::TextError;
use crate::bcfnt::FontWidths;
use crate::lms::TextFile;
use crate::profile::{FileClass, Profile};

/// The extensions of the files the text view lists.
pub const EXTENSIONS: [&str; 6] = ["msbt", "umsbt", "msbf", "msbp", "mstl", "bcfnt"];
/// The largest text file read.
pub const MAX_TEXT_FILE: u64 = 32 << 20;
/// Where the originals of saved files are kept, project-relative.
pub const ORIGINALS: &str = ".citrus/text/original";

/// One file the text view lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEntry {
    /// Project-relative, '/'-joined.
    pub path: String,
    /// RomFS-relative.
    pub romfs: String,
    pub class: Option<FileClass>,
    /// Saved by CitrusTool-Text and different from the original.
    pub changed: bool,
    pub size: u64,
}

impl TextEntry {
    /// Whether CitrusTool-Text reads and edits its messages.
    pub fn editable(&self) -> bool {
        self.class.as_ref().is_some_and(|c| c.editable)
    }
}

/// What a save did, or would do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SaveReport {
    /// Messages that differ from the original.
    pub changed: usize,
    pub size: u64,
    pub original_size: u64,
    /// (now, original) bytes per part.
    pub part_sizes: Vec<(u64, u64)>,
    pub warnings: Vec<String>,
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

/// An unpacked project seen as game text.
#[derive(Debug, Clone)]
pub struct TextProject {
    pub root: PathBuf,
    pub profile: &'static Profile,
    /// The content folders, in manifest order.
    folders: Vec<String>,
}

impl TextProject {
    /// The project at `root`; `title_id` chooses the game profile.
    pub fn open(root: &Path, title_id: Option<u64>) -> Result<TextProject, TextError> {
        let not_project = || {
            TextError::Project(format!(
                "{} is not an unpacked project (no readable citrus.toml)",
                root.display()
            ))
        };
        let text = read_bounded(&root.join("citrus.toml"), 1 << 20).map_err(|_| not_project())?;
        let text = String::from_utf8(text).map_err(|_| not_project())?;
        let manifest: Manifest = toml::from_str(&text).map_err(|_| not_project())?;
        let folders: Vec<String> = manifest.content.into_iter().map(|c| c.folder).collect();
        let mut profile = Profile::for_title(title_id);
        if std::ptr::eq(profile, Profile::generic()) {
            let has_file = |rel: &str| {
                folders
                    .iter()
                    .any(|f| root.join(f).join("romfs").join(rel).is_file())
            };
            profile = Profile::by_marker(&has_file).unwrap_or(profile);
        }
        Ok(TextProject {
            root: root.to_path_buf(),
            profile,
            folders,
        })
    }

    /// The project-relative path of `name`: a project-relative or RomFS-relative path, or a file
    /// name only one text file has.
    pub fn find(&self, name: &str) -> Result<String, TextError> {
        let name = name.trim_start_matches("./");
        let files = self.files();
        if let Some(entry) = files.iter().find(|f| f.path == name || f.romfs == name) {
            return Ok(entry.path.clone());
        }
        let mut by_name = files
            .iter()
            .filter(|f| f.romfs.rsplit('/').next() == Some(name));
        match (by_name.next(), by_name.next()) {
            (Some(entry), None) => Ok(entry.path.clone()),
            (Some(_), Some(_)) => Err(TextError::Project(format!(
                "several text files are named {name}; give its path"
            ))),
            _ => Err(TextError::NotText(name.to_string())),
        }
    }

    /// The text files of every content's RomFS, sorted by path.
    pub fn files(&self) -> Vec<TextEntry> {
        let mut out = Vec::new();
        for folder in &self.folders {
            let romfs = format!("{folder}/romfs");
            let mut found = Vec::new();
            walk(&self.root.join(&romfs), "", &mut found);
            for (rel, size) in found {
                let path = format!("{romfs}/{rel}");
                let changed = self.differs_from_original(&path);
                out.push(TextEntry {
                    class: self.profile.class_of(&rel).cloned(),
                    path,
                    romfs: rel,
                    changed,
                    size,
                });
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    fn differs_from_original(&self, path: &str) -> bool {
        let backup = self.root.join(ORIGINALS).join(path);
        if !backup.is_file() {
            return false;
        }
        let file = self.root.join(path);
        match (std::fs::metadata(&backup), std::fs::metadata(&file)) {
            (Ok(a), Ok(b)) if a.len() != b.len() => true,
            _ => std::fs::read(&backup).ok() != std::fs::read(&file).ok(),
        }
    }

    /// The RomFS-relative part of a project-relative `path` of an editable text file.
    fn romfs_of<'a>(&self, path: &'a str) -> Result<&'a str, TextError> {
        let refuse = || TextError::NotText(path.to_string());
        if path.contains('\\')
            || path.starts_with('/')
            || path
                .split('/')
                .any(|c| c.is_empty() || c == "." || c == "..")
        {
            return Err(refuse());
        }
        let rel = self
            .folders
            .iter()
            .find_map(|folder| path.strip_prefix(folder.as_str())?.strip_prefix("/romfs/"))
            .ok_or_else(refuse)?;
        if !self.profile.class_of(rel).is_some_and(|c| c.editable) || umsbt_or_msbt(rel).is_none() {
            return Err(refuse());
        }
        Ok(rel)
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, TextError> {
        self.romfs_of(path)?;
        let full = self.inside(&self.root.join(path), path)?;
        read_bounded(&full, MAX_TEXT_FILE)
    }

    /// `full`, refused unless it stays inside the project: no link on the way out of it.
    fn inside(&self, full: &Path, path: &str) -> Result<PathBuf, TextError> {
        let refuse = || TextError::NotText(path.to_string());
        if std::fs::symlink_metadata(full).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(refuse());
        }
        let root = std::fs::canonicalize(&self.root).map_err(|_| refuse())?;
        // the nearest part of the path that exists decides where it leads
        let existing = full.ancestors().find(|a| a.exists()).ok_or_else(refuse)?;
        let real = std::fs::canonicalize(existing).map_err(|_| refuse())?;
        if real.starts_with(&root) {
            Ok(full.to_path_buf())
        } else {
            Err(refuse())
        }
    }

    /// The messages of the text file at `path` (project-relative).
    pub fn load(&self, path: &str) -> Result<TextFile, TextError> {
        let bytes = self.read(path)?;
        TextFile::parse(&bytes, umsbt_or_msbt(path) == Some(true))
    }

    fn original_bytes(&self, path: &str) -> Result<Option<Vec<u8>>, TextError> {
        self.romfs_of(path)?;
        let backup = self.inside(&self.root.join(ORIGINALS).join(path), path)?;
        if !backup.is_file() {
            return Ok(None);
        }
        read_bounded(&backup, MAX_TEXT_FILE).map(Some)
    }

    /// The colours of the project's first MSBP (empty without one, or when it cannot be read).
    pub fn colors(&self) -> Vec<crate::msbp::NamedColor> {
        self.files()
            .into_iter()
            .filter(|entry| entry.path.to_ascii_lowercase().ends_with(".msbp"))
            .find_map(|entry| {
                let bytes = std::fs::read(self.root.join(&entry.path)).ok()?;
                crate::msbp::colors(&bytes).ok()
            })
            .unwrap_or_default()
    }

    /// The file as unpacked, if CitrusTool-Text saved it since.
    pub fn original(&self, path: &str) -> Result<Option<TextFile>, TextError> {
        match self.original_bytes(path)? {
            Some(bytes) => TextFile::parse(&bytes, umsbt_or_msbt(path) == Some(true)).map(Some),
            None => Ok(None),
        }
    }

    /// What saving `file` at `path` gives, against the original (or the file on disk).
    pub fn report(&self, path: &str, file: &TextFile) -> Result<SaveReport, TextError> {
        let original = match self.original(path)? {
            Some(original) => original,
            None => self.load(path)?,
        };
        let bytes = file.to_bytes();
        let original_bytes = original.to_bytes();
        let mut report = SaveReport {
            size: bytes.len() as u64,
            original_size: original_bytes.len() as u64,
            ..SaveReport::default()
        };
        for (p, part) in file.parts.iter().enumerate() {
            let before = original.parts.get(p);
            report.changed += part
                .messages
                .iter()
                .enumerate()
                .filter(|(i, m)| {
                    before
                        .and_then(|b| b.messages.get(*i))
                        .is_none_or(|o| o.tokens() != m.tokens())
                })
                .count();
            let now = part.to_bytes().len() as u64;
            let then = before.map_or(0, |b| b.to_bytes().len() as u64);
            report.part_sizes.push((now, then));
            if then > 0 && now * 10 > then * 11 {
                report.warnings.push(format!(
                    "{} is {} % larger than the original",
                    self.profile.part_name(p),
                    ((now - then) * 100).div_ceil(then)
                ));
            }
        }
        let limit = self.class_of(path).and_then(|c| c.heap_limit);
        if let Some(limit) = limit.filter(|&l| report.size > l) {
            report.warnings.push(format!(
                "the file is larger than the game's text memory ({limit} bytes)"
            ));
        }
        Ok(report)
    }

    /// Writes `file` to `path`, keeping the file as it was before the first save.
    pub fn save(&self, path: &str, file: &TextFile) -> Result<SaveReport, TextError> {
        for (p, part) in file.parts.iter().enumerate() {
            for (index, message) in part.messages.iter().enumerate() {
                if message.is_edited() && !part.encoding.can_encode(&message.plain_text()) {
                    return Err(TextError::Encoding {
                        part: self.profile.part_name(p),
                        index,
                    });
                }
            }
        }
        let current = self.read(path)?;
        let backup = self.inside(&self.root.join(ORIGINALS).join(path), path)?;
        if !backup.is_file() {
            write(&backup, &current, false)?;
        }
        write(
            &self.inside(&self.root.join(path), path)?,
            &file.to_bytes(),
            true,
        )?;
        self.report(path, file)
    }

    /// Puts the original of `path` back; false when there is none.
    pub fn restore_file(&self, path: &str) -> Result<bool, TextError> {
        let Some(original) = self.original_bytes(path)? else {
            return Ok(false);
        };
        write(&self.inside(&self.root.join(path), path)?, &original, true)?;
        let backup = self.root.join(ORIGINALS).join(path);
        std::fs::remove_file(&backup).map_err(|source| TextError::Io {
            path: backup,
            source,
        })?;
        Ok(true)
    }

    /// Puts one message of the original back and saves the file.
    pub fn restore_message(
        &self,
        path: &str,
        part: usize,
        index: usize,
    ) -> Result<SaveReport, TextError> {
        let original = self
            .original(path)?
            .ok_or_else(|| TextError::NoOriginal(path.to_string()))?;
        let mut file = self.load(path)?;
        let missing = || TextError::format("message", format!("{path} has no message {index}"));
        let tokens = original
            .parts
            .get(part)
            .and_then(|p| p.messages.get(index))
            .ok_or_else(missing)?
            .tokens()
            .to_vec();
        file.parts
            .get_mut(part)
            .and_then(|p| p.messages.get_mut(index))
            .ok_or_else(missing)?
            .set_tokens(tokens);
        self.save(path, &file)
    }

    /// The class of a project-relative path.
    pub fn class_of(&self, path: &str) -> Option<&'static FileClass> {
        let rel = self
            .folders
            .iter()
            .find_map(|folder| path.strip_prefix(folder.as_str())?.strip_prefix("/romfs/"))?;
        self.profile.class_of(rel)
    }

    /// The font a class's text box is measured with, from the first content that has it.
    pub fn font(&self, class: &FileClass) -> Option<FontWidths> {
        let font = &class.text_box.as_ref()?.font;
        self.folders.iter().find_map(|folder| {
            let bytes = read_bounded(
                &self.root.join(folder).join("romfs").join(font),
                MAX_TEXT_FILE,
            )
            .ok()?;
            FontWidths::parse(&bytes).ok()
        })
    }
}

/// Some(true) for a UMSBT, Some(false) for an MSBT, None otherwise.
fn umsbt_or_msbt(path: &str) -> Option<bool> {
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "umsbt" => Some(true),
        "msbt" => Some(false),
        _ => None,
    }
}

fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>, TextError> {
    use std::io::Read;
    let io = |source| TextError::Io {
        path: path.to_path_buf(),
        source,
    };
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(max + 1).read_to_end(&mut bytes))
        .map_err(io)?;
    if bytes.len() as u64 > max {
        return Err(TextError::format(
            "text file",
            format!("{} is larger than {max} bytes", path.display()),
        ));
    }
    Ok(bytes)
}

fn write(target: &Path, bytes: &[u8], force: bool) -> Result<(), TextError> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|source| TextError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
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

/// Collects the text files below `dir` as (relative path, size), without following links.
fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, u64)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if kind.is_dir() {
            walk(&entry.path(), &rel, out);
        } else if kind.is_file() {
            let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
            if ext.is_some_and(|e| EXTENSIONS.contains(&e.as_str())) {
                let size = entry.metadata().map_or(0, |m| m.len());
                out.push((rel, size));
            }
        }
    }
}

#[cfg(test)]
#[path = "project_tests.rs"]
mod tests;
