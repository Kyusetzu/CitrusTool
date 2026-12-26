//! A project's game text: which files hold text, reading them, and saving edits back into the
//! project (with the original kept under `.citrus/text/original/`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use citrustool_archive::{address, container, members, wrap};
use citrustool_texture::lz11;
use serde::Deserialize;

use crate::TextError;
use crate::bcfnt::FontWidths;
use crate::gftext;
use crate::lms::TextFile;
use crate::plain::Encoding;
use crate::profile::{FileClass, Profile};
use crate::table;

/// The extensions of the files the text view lists.
pub const EXTENSIONS: [&str; 7] = ["msbt", "umsbt", "msbf", "msbp", "mstl", "bcfnt", "rst"];
/// The largest text file read.
pub const MAX_TEXT_FILE: u64 = 32 << 20;
/// Where the originals of saved files are kept, project-relative.
pub const ORIGINALS: &str = ".citrus/text/original";

/// Between an archive's path and a file inside it: `0000/romfs/a_LZ.bin.en::message/b.msbt`.
pub const IN_ARCHIVE: &str = "::";
/// The largest archive read.
const MAX_ARCHIVE: u64 = 64 << 20;

/// The file and the name inside it of a path.
fn split_member(path: &str) -> (&str, Option<&str>) {
    match path.split_once(IN_ARCHIVE) {
        Some((file, member)) => (file, Some(member)),
        None => (path, None),
    }
}

/// The extension a file's magic gives it, for a text file under another name (an MSBT as `.dat`).
/// The extension a Game Freak text file is named with (it has none of its own): its class's
/// glob in the generic profile.
const GF_EXT: &str = "gftext";

/// Whether the file at `path` is a GARC, by its magic.
fn is_garc(path: &Path) -> bool {
    use std::io::Read;
    let mut magic = [0u8; 4];
    std::fs::File::open(path).is_ok_and(|mut f| f.read_exact(&mut magic).is_ok())
        && &magic == b"CRAG"
}

/// Whether `bytes`, read at `path`, are Game Freak text: a file named no MSBT that passes the
/// strict check.
fn is_gf(path: &str, bytes: &[u8]) -> bool {
    umsbt_or_msbt(path).is_none() && gftext::is_gf_text(bytes)
}

/// The text file of `bytes` read at `path`: Game Freak text, an MSBT or a UMSBT.
fn parse_text(path: &str, bytes: &[u8]) -> Result<TextFile, TextError> {
    if is_gf(path, bytes) {
        return TextFile::parse_gf(bytes);
    }
    TextFile::parse(bytes, umsbt_or_msbt(path) == Some(true))
}

fn content_ext(head: &[u8]) -> Option<&'static str> {
    match head.get(..8)? {
        b"MsgStdBn" => Some("msbt"),
        b"MsgFlwBn" => Some("msbf"),
        b"MsgPrjBn" => Some("msbp"),
        h if h.starts_with(b"CFNT") => Some("bcfnt"),
        _ => None,
    }
}

/// Whether a name's extension is one of [`EXTENSIONS`].
fn listed_ext(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    ext.is_some_and(|e| EXTENSIONS.contains(&e.as_str()))
}

/// The extension the content of the file at `path` gives it, plain or packed (LZ10, LZ11, CX LH):
/// from its first 0x40 bytes, more for CX LH trees (a bounded prefix decode for a packed one), with
/// one open of the file.
fn sniff_ext(path: &Path) -> Option<&'static str> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().map_or(0, |m| m.len());
    let size = usize::try_from(len).unwrap_or(usize::MAX);
    let head = wrap::read_head(&mut f, 0x40, size, path.to_str()).ok()?;
    // BLZ (read whole) leaves the start raw: its magic shows, but what counts is inside
    if let Some((wrap::Wrap::Blz, inner)) = wrap::head(&head, size, 8) {
        return content_ext(&inner);
    }
    content_ext(&head).or_else(|| {
        let (_, inner) = wrap::head(&head, size, 8)?;
        content_ext(&inner)
    })
}

/// Whether `bytes` (a whole loose file) are a packed text file (LZ10, LZ11, CX LH, Yaz0 or BLZ,
/// which leaves the start raw so the magic shows).
fn packed_text(bytes: &[u8]) -> bool {
    match wrap::head(bytes, bytes.len(), 8) {
        Some((wrap::Wrap::Blz, inner)) => content_ext(&inner).is_some(),
        Some((_, inner)) => content_ext(bytes).is_none() && content_ext(&inner).is_some(),
        None => false,
    }
}

/// `rel` named by its content: `ext` added when the content gave one.
fn with_ext(rel: &str, ext: Option<&str>) -> String {
    match ext {
        Some(ext) => format!("{rel}.{ext}"),
        None => rel.to_string(),
    }
}

/// Whether the last segment of a member's address is a number (a GARC sub-file, a pack or
/// nameless NARC member, a DARC file named so): such a member is a text file by its content alone.
fn numbered(path: &str) -> bool {
    path.rsplit(IN_ARCHIVE).next().is_some_and(|segment| {
        address::garc_entry(segment).is_some() || address::number(segment).is_some()
    })
}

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

/// A text file inside an archive: content, archive, path inside, size, and the path inside as
/// named by its content (see [`TextProject::named`]).
type Member = (String, String, String, u64, String);

/// An unpacked project seen as game text.
#[derive(Debug, Clone)]
pub struct TextProject {
    pub root: PathBuf,
    pub profile: &'static Profile,
    /// The content folders, in manifest order.
    folders: Vec<String>,
    /// The text files inside archives, found once: (content, archive, inside, size).
    in_archives: Arc<OnceLock<Vec<Member>>>,
    /// The archives last unpacked: going through all files of one is what export, search and import
    /// do, and unpacking it for each would take minutes. Two, for a file and its original. Valid
    /// while their size and time stay.
    last_archives: Arc<Mutex<Vec<LastArchive>>>,
    /// Whether the index goes into SARC and NARC files too, or into DARCs only (a front end
    /// whose file tree lists the other containers' members by their kinds).
    all_containers: bool,
    /// The fonts the GARC walk of [`TextProject::archive_members`] met (their addresses), and the
    /// one with the most glyphs, read once: what Game Freak text is measured with.
    gf_fonts: Arc<Mutex<Vec<String>>>,
    gf_font: Arc<OnceLock<Option<FontWidths>>>,
    /// How often an archive was unpacked.
    #[cfg(test)]
    unpacks: Arc<std::sync::atomic::AtomicUsize>,
}

/// See [`TextProject::last_archives`].
#[derive(Debug)]
struct LastArchive {
    path: PathBuf,
    size: u64,
    modified: Option<std::time::SystemTime>,
    bytes: Arc<Vec<u8>>,
}

/// [`Encoding::of_data`] of a whole file.
fn data_of(b: &[u8]) -> Option<Encoding> {
    Encoding::of_data(b, b.len() as u64)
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
            in_archives: Arc::default(),
            all_containers: true,
            last_archives: Arc::default(),
            gf_fonts: Arc::default(),
            gf_font: Arc::default(),
            #[cfg(test)]
            unpacks: Arc::default(),
        })
    }

    /// The project with its index going into DARCs only: the text files inside SARC and NARC
    /// files come from a file tree that knows its members' kinds (the GUI's).
    pub fn leave_nested_to_tree(mut self) -> TextProject {
        self.all_containers = false;
        self
    }

    #[cfg(test)]
    fn unpack_count(&self) -> usize {
        self.unpacks.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The project-relative path of `name`: a project-relative or RomFS-relative path, or a file
    /// name only one text file has.
    pub fn find(&self, name: &str) -> Result<String, TextError> {
        Self::find_in(&self.files(), name)
    }

    /// [`Self::find`] in a list already at hand: it takes a walk through the project to make.
    pub fn find_in(files: &[TextEntry], name: &str) -> Result<String, TextError> {
        let name = name.trim_start_matches("./");
        if let Some(entry) = files.iter().find(|f| f.path == name || f.romfs == name) {
            return Ok(entry.path.clone());
        }
        let mut by_name = files.iter().filter(|f| {
            let last = f.romfs.rsplit('/').next();
            last.and_then(|l| l.rsplit(IN_ARCHIVE).next()) == Some(name)
        });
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
        self.archive_members();
        self.files_so_far()
    }

    /// [`Self::files`] without waiting: those inside archives only once they have been found.
    pub fn files_so_far(&self) -> Vec<TextEntry> {
        let mut out = Vec::new();
        for folder in &self.folders {
            let romfs = format!("{folder}/romfs");
            let mut found = Vec::new();
            walk(&self.root.join(&romfs), "", &mut found);
            for (rel, size, ext) in found {
                let path = format!("{romfs}/{rel}");
                let changed = self.differs_from_original(&path);
                out.push(TextEntry {
                    class: self.profile.class_of(&with_ext(&rel, ext)).cloned(),
                    path,
                    romfs: rel,
                    changed,
                    size,
                });
            }
        }
        let listed = self.in_archives.get().map_or(&[][..], Vec::as_slice);
        let mut inside: HashMap<String, Vec<&str>> = HashMap::new();
        for (folder, archive, member, ..) in listed {
            let container = format!("{folder}/romfs/{archive}");
            inside.entry(container).or_default().push(member);
        }
        let changed_in: HashMap<&String, HashSet<String>> = inside
            .iter()
            .map(|(container, names)| (container, self.changed_inside(container, names)))
            .collect();
        for (folder, archive, member, size, named) in listed {
            let rel = format!("{archive}{IN_ARCHIVE}{member}");
            let path = format!("{folder}/romfs/{rel}");
            let container = format!("{folder}/romfs/{archive}");
            let changed = changed_in
                .get(&container)
                .is_some_and(|c| c.contains(member));
            let named = format!("{archive}{IN_ARCHIVE}{named}");
            out.push(TextEntry {
                class: self.profile.class_of(&named).cloned(),
                changed,
                path,
                romfs: rel,
                size: *size,
            });
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    /// Starts finding the text files inside archives, which reads every archive of the project.
    pub fn index_in_background(&self) {
        let own = self.clone();
        std::thread::spawn(move || {
            own.archive_members();
            // the font Game Freak text is measured with, chosen here, not on a caller's thread
            own.gf_font();
        });
    }

    /// Whether those have been found.
    pub fn index_ready(&self) -> bool {
        self.in_archives.get().is_some()
    }

    /// The text files inside the project's archives (DARC, SARC and NARC files, packed or not,
    /// and the archives inside them at any depth; a GARC's members come from the file tree).
    fn archive_members(&self) -> &[Member] {
        self.in_archives.get_or_init(|| {
            let mut out = Vec::new();
            for folder in &self.folders {
                let romfs = self.root.join(folder).join("romfs");
                let mut found = Vec::new();
                walk_all(&romfs, "", &mut found);
                for rel in found {
                    // a look at the start first: most files are no archives, and models are large;
                    // a GARC only for its Game Freak text (its other members come from the tree)
                    let file = format!("{folder}/romfs/{rel}");
                    let any_garc = is_garc(&romfs.join(&rel));
                    if any_garc && !self.all_containers {
                        // the tree lists the GARC's text; only its fonts are looked for here
                        let _ = members::walk(&self.root, &file, &mut |m| {
                            if m.head.starts_with(b"CFNT") {
                                self.gf_fonts.lock().unwrap().push(m.address.to_string());
                            }
                            members::Step::Skip
                        });
                        continue;
                    }
                    let garc = self.all_containers && any_garc;
                    if !garc && !members::may_walk(&romfs.join(&rel)) {
                        continue;
                    }
                    if !self.all_containers
                        && !members::list(&self.root, &file)
                            .is_ok_and(|(kind, _)| kind == container::Kind::Darc)
                    {
                        continue;
                    }
                    // tables and heads: a text file's magic is in its first bytes
                    let _ = members::walk(&self.root, &file, &mut |m| {
                        let member = &m.address[file.len() + IN_ARCHIVE.len()..];
                        let name = member.rsplit(IN_ARCHIVE).next().unwrap_or(member);
                        if garc {
                            // a font beside it: what the text is measured with
                            if m.head.starts_with(b"CFNT") {
                                self.gf_fonts.lock().unwrap().push(m.address.to_string());
                                return members::Step::Skip;
                            }
                            // Game Freak text sits right in its GARC, by the strict check
                            if gftext::head_says_gf(m.head, m.len)
                                && self
                                    .bytes_at(&self.root, m.address)
                                    .is_ok_and(|b| gftext::is_gf_text(&b))
                            {
                                let named = with_ext(member, Some(GF_EXT));
                                out.push((
                                    folder.clone(),
                                    rel.clone(),
                                    member.to_string(),
                                    m.len,
                                    named,
                                ));
                            }
                            return members::Step::Skip;
                        }
                        let ext = if listed_ext(name) {
                            None
                        } else {
                            // Game Freak text by the strict check, as in a GARC
                            let gf = || {
                                gftext::head_says_gf(m.head, m.len)
                                    && self
                                        .bytes_at(&self.root, m.address)
                                        .is_ok_and(|b| gftext::is_gf_text(&b))
                            };
                            match content_ext(m.head).or_else(|| gf().then_some(GF_EXT)) {
                                Some(ext) => Some(ext),
                                None => return members::Step::Enter,
                            }
                        };
                        let named = with_ext(member, ext);
                        out.push((
                            folder.clone(),
                            rel.clone(),
                            member.to_string(),
                            m.len,
                            named,
                        ));
                        members::Step::Enter
                    });
                }
            }
            out
        })
    }

    /// Which of `names` (members of the archive `container`, at any depth) differ from its one
    /// original. It takes unpacking the archive twice, so a listing asks once per archive.
    fn changed_inside(&self, container: &str, names: &[&str]) -> HashSet<String> {
        let Ok(Some(backup)) = members::first_original(&self.root, container) else {
            return HashSet::new();
        };
        let unpacked = |file: &Path| self.unpacked(file, container).ok();
        let (then, now) = (unpacked(&backup), unpacked(&self.root.join(container)));
        let read = |top: &Option<Arc<Vec<u8>>>, at: &str| {
            top.as_ref().and_then(|t| members::read_in(at, t).ok())
        };
        names
            .iter()
            .filter(|name| {
                let at = format!("{container}{IN_ARCHIVE}{name}");
                read(&then, &at) != read(&now, &at)
            })
            .map(|name| name.to_string())
            .collect()
    }

    /// Whether the member at `path` is a text file by its content alone: a numbered member.
    fn by_content(&self, path: &str) -> bool {
        numbered(path) && members::is_member(&self.root, path)
    }

    fn differs_from_original(&self, path: &str) -> bool {
        if members::is_member(&self.root, path) {
            let container = split_member(path).0;
            return self
                .inside(&self.root.join(members::ORIGINALS).join(container), path)
                .is_ok()
                && members::changed(&self.root, path).unwrap_or(false);
        }
        // an archive changed through its members, compared in pieces
        if members::archive_changed(&self.root, path).unwrap_or(false) {
            return true;
        }
        let Some(backup) = self.loose_original(path) else {
            return false;
        };
        let file = self.root.join(path);
        match (std::fs::metadata(&backup), std::fs::metadata(&file)) {
            (Ok(a), Ok(b)) if a.len() != b.len() => true,
            _ => std::fs::read(&backup).ok() != std::fs::read(&file).ok(),
        }
    }

    /// The original of the loose file `path`: Text's own backup, else one another tool kept.
    fn loose_original(&self, path: &str) -> Option<PathBuf> {
        let own = self.root.join(ORIGINALS).join(path);
        if own.is_file() {
            return Some(own);
        }
        members::tool_original(&self.root, path).ok().flatten()
    }

    /// The RomFS-relative part of a project-relative `path`, whatever the file is.
    fn in_romfs<'a>(&self, path: &'a str) -> Result<&'a str, TextError> {
        let refuse = || TextError::NotText(path.to_string());
        if path.contains('\\')
            || path.starts_with('/')
            || path
                .split('/')
                .any(|c| c.is_empty() || c == "." || c == "..")
        {
            return Err(refuse());
        }
        self.folders
            .iter()
            .find_map(|folder| path.strip_prefix(folder.as_str())?.strip_prefix("/romfs/"))
            .ok_or_else(refuse)
    }

    /// The RomFS-relative part of a project-relative `path` of an editable text file.
    fn romfs_of<'a>(&self, path: &'a str) -> Result<&'a str, TextError> {
        let refuse = || TextError::NotText(path.to_string());
        let rel = self.in_romfs(path)?;
        // a numbered member has no name: its content says what it is (see `read`)
        if self.by_content(path) {
            return Ok(rel);
        }
        // what the content says it is, for a file under another name
        let named = self.named(path);
        let named = &named[path.len() - rel.len()..];
        let flow = named.to_ascii_lowercase().ends_with(".msbf") || is_plain_name(rel);
        if !flow
            && (!self.profile.class_of(named).is_some_and(|c| c.editable)
                || umsbt_or_msbt(named).is_none())
            && !self.is_data(path)
        {
            return Err(refuse());
        }
        Ok(rel)
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, TextError> {
        self.romfs_of(path)?;
        let bytes = self.bytes_at(&self.root, path)?;
        // a numbered member is messages, a flow or parameters only by its content
        if self.by_content(path)
            && !(bytes.starts_with(b"MsgStdBn")
                || bytes.starts_with(b"MsgFlwBn")
                || gftext::is_gf_text(&bytes)
                || data_of(&bytes).is_some())
        {
            return Err(TextError::NotText(path.to_string()));
        }
        Ok(bytes)
    }

    /// An archive's unpacked bytes, the same ones again while the file has not changed.
    fn unpacked(&self, full: &Path, path: &str) -> Result<Arc<Vec<u8>>, TextError> {
        let stat = std::fs::metadata(full).map_err(|source| TextError::Io {
            path: full.to_path_buf(),
            source,
        })?;
        let (size, modified) = (stat.len(), stat.modified().ok());
        if let Ok(last) = self.last_archives.lock()
            && let Some(last) = last
                .iter()
                .find(|l| l.path == full && l.size == size && l.modified == modified)
        {
            return Ok(last.bytes.clone());
        }
        let top = split_member(path).0;
        let bytes = members::top_plain(top, read_bounded(full, MAX_ARCHIVE)?)
            .map_err(|_| TextError::NotText(path.to_string()))?;
        #[cfg(test)]
        self.unpacks
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let bytes = Arc::new(bytes);
        if let Ok(mut last) = self.last_archives.lock() {
            last.retain(|l| l.path != full);
            if last.len() == 2 {
                last.remove(0);
            }
            last.push(LastArchive {
                path: full.to_path_buf(),
                size,
                modified,
                bytes: bytes.clone(),
            });
        }
        Ok(bytes)
    }

    /// The bytes of `path` below `base`: the project, or where its originals are kept. A member
    /// is read from its archive kept unpacked ([`Self::unpacked`]); one of a file larger than
    /// that keeps is read in place.
    fn bytes_at(&self, base: &Path, path: &str) -> Result<Vec<u8>, TextError> {
        let (container, member) = split_member(path);
        let full = self.inside(&base.join(container), path)?;
        if member.is_some() && std::fs::metadata(&full).is_ok_and(|m| m.len() > MAX_ARCHIVE) {
            return Ok(members::read(base, path)?);
        }
        match member {
            // a loose packed text file reads unpacked
            None => {
                let bytes = read_bounded(&full, MAX_TEXT_FILE)?;
                if !packed_text(&bytes) {
                    return Ok(bytes);
                }
                // one whole stream: a chain would be saved as its first stream alone
                if wrap::detect(&bytes).is_none() {
                    return Err(TextError::format(
                        "packed file",
                        "not one whole stream (a chain opens in hex only)",
                    ));
                }
                lz11::decompress(&bytes)
                    .map_err(|e| TextError::format("packed file", e.to_string()))
            }
            Some(_) => {
                let archive = self.unpacked(&full, path)?;
                members::read_in(path, &archive).map_err(|e| match e {
                    citrustool_archive::ArchiveError::Missing(_) => {
                        TextError::NotText(path.to_string())
                    }
                    e => e.into(),
                })
            }
        }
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
        // a flow and a plain file have their own ways in
        if self.named(path).to_ascii_lowercase().ends_with(".msbf") || is_plain_name(path) {
            return Err(TextError::NotText(path.to_string()));
        }
        let bytes = self.read(path)?;
        parse_text(path, &bytes)
    }

    fn original_bytes(&self, path: &str) -> Result<Option<Vec<u8>>, TextError> {
        self.restorable(path)?;
        self.kept_bytes(path)
    }

    /// Whether `path` was a text file, a parameter table or tree when this tool changed it, whatever it
    /// has become since.
    pub fn was_text(&self, path: &str) -> bool {
        let own = || self.inside(&self.root.join(ORIGINALS).join(path), path);
        self.in_romfs(path).is_ok()
            && (own().is_ok_and(|b| b.is_file())
                || matches!(self.kept_bytes(path), Ok(Some(b)) if data_of(&b).is_some()))
    }

    /// Refuses what is no text file and was none.
    fn restorable(&self, path: &str) -> Result<(), TextError> {
        match self.romfs_of(path) {
            Err(_) if self.was_text(path) => Ok(()),
            known => known.map(drop),
        }
    }

    fn kept_bytes(&self, path: &str) -> Result<Option<Vec<u8>>, TextError> {
        let (container, member) = split_member(path);
        // a member's is its archive's one original, wherever a tool kept it
        let backup = match member {
            Some(_) => members::first_original(&self.root, container)?,
            None => {
                let own = self.inside(&self.root.join(ORIGINALS).join(path), path)?;
                Some(own).filter(|b| b.is_file()).or_else(|| {
                    // another tool's original of the file is the one original
                    members::tool_original(&self.root, path).ok().flatten()
                })
            }
        };
        let Some(backup) = backup.filter(|b| b.is_file()) else {
            return Ok(None);
        };
        let levels = container.split('/').count();
        let base = backup.ancestors().nth(levels).unwrap_or(&self.root);
        self.bytes_at(base, path).map(Some)
    }

    /// The colours of the project's first MSBP (empty without one, or when it cannot be read): a
    /// loose one first, one inside an archive only once those have been found.
    pub fn colors(&self) -> Vec<crate::msbp::NamedColor> {
        self.first_msbp(|bytes| crate::msbp::colors(bytes).ok())
            .unwrap_or_default()
    }

    /// The catalogue of the project's first MSBP, found as [`TextProject::colors`] finds it
    /// (`None` without one, or when it cannot be read).
    pub fn catalogue(&self) -> Option<crate::msbp::Catalogue> {
        self.first_msbp(|bytes| crate::msbp::catalogue(bytes).ok())
    }

    /// Why the project's MSBP cannot be read (the first one's reason): `None` when one is read
    /// or the project has none.
    pub fn msbp_problem(&self) -> Option<String> {
        if self.catalogue().is_some() {
            return None;
        }
        let mut files = self.files_so_far();
        files.sort_by_key(|entry| entry.path.contains(IN_ARCHIVE));
        files
            .into_iter()
            .filter(|entry| {
                self.named(&entry.path)
                    .to_ascii_lowercase()
                    .ends_with(".msbp")
            })
            .find_map(|entry| match self.bytes_at(&self.root, &entry.path) {
                Ok(bytes) => crate::msbp::catalogue(&bytes).err().map(|e| e.to_string()),
                Err(e) => Some(e.to_string()),
            })
    }

    /// `read` of the first MSBP it reads: loose ones first, then those inside archives found so
    /// far.
    fn first_msbp<T>(&self, read: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
        let mut files = self.files_so_far();
        files.sort_by_key(|entry| entry.path.contains(IN_ARCHIVE));
        files
            .into_iter()
            .filter(|entry| {
                self.named(&entry.path)
                    .to_ascii_lowercase()
                    .ends_with(".msbp")
            })
            .find_map(|entry| {
                let bytes = self.bytes_at(&self.root, &entry.path).ok()?;
                read(&bytes)
            })
    }

    /// The file as unpacked, if CitrusTool-Text saved it since.
    pub fn original(&self, path: &str) -> Result<Option<TextFile>, TextError> {
        match self.original_bytes(path)? {
            Some(bytes) => parse_text(path, &bytes).map(Some),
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
        if let Some(why) = file.problem() {
            return Err(TextError::Project(format!("{path}: {why}")));
        }
        if file.is_gf() {
            // a code may be typed new only when known, with its arity; one the line holds now or
            // held in the original stays
            let now = self.load(path)?;
            let original = self.original(path)?;
            let line = |f: &TextFile, i: usize| {
                f.parts[0]
                    .messages
                    .get(i)
                    .map_or(Vec::new(), |m| m.tokens().to_vec())
            };
            for (index, message) in file.parts[0].messages.iter().enumerate() {
                if message.is_edited() {
                    let mut old = line(&now, index);
                    if let Some(original) = &original {
                        old.extend(line(original, index));
                    }
                    crate::gfcodes::check_new(&old, message.tokens()).map_err(|why| {
                        TextError::Project(format!("{path}, line {index}: {why}"))
                    })?;
                }
            }
        }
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
        let bytes = file.to_bytes();
        // what is written must read again
        if file.is_gf() {
            gftext::GfFile::parse(&bytes)
                .map_err(|e| TextError::Project(format!("{path}: would not read again: {e}")))?;
        }
        self.write_file(path, &bytes)?;
        self.report(path, file)
    }

    /// Writes the bytes of the file at `path`, in its archive if it is in one. The first change
    /// keeps the original.
    fn write_file(&self, path: &str, bytes: &[u8]) -> Result<(), TextError> {
        self.read(path)?;
        // what could not be read again must not be written
        if bytes.len() as u64 > MAX_TEXT_FILE {
            return Err(TextError::Project(format!(
                "{path} would be larger than 32 MiB"
            )));
        }
        let (container, member) = split_member(path);
        let target = self.inside(&self.root.join(container), path)?;
        if member.is_some() {
            self.inside(&self.root.join(members::ORIGINALS).join(container), path)?;
            let own = self.keep_darc(container, &target, path)?;
            let done = members::write(&self.root, path, bytes);
            // a backup made for a write that changed nothing is no original
            if let Some(own) = own.filter(|_| !matches!(done, Ok(true))) {
                let _ = std::fs::remove_file(own);
            }
            done?;
            return Ok(());
        }
        let current = read_bounded(&target, MAX_ARCHIVE)?;
        let backup = self.inside(&self.root.join(ORIGINALS).join(container), path)?;
        if members::first_original(&self.root, container)?.is_none() {
            write(&backup, &current, false)?;
        }
        let new = if packed_text(&current) {
            // packed again with its codec; unchanged, its very bytes
            lz11::repack(&current, bytes.to_vec())?
        } else {
            bytes.to_vec()
        };
        write(&target, &new, true)
    }

    /// Before the first change of a member of the DARC `container` (at `target`): the file kept
    /// whole under this tool's [`ORIGINALS`], where Text has always kept a DARC (other
    /// containers are kept by [`members::write`] under [`members::ORIGINALS`]). The backup made
    /// here, if any; none when the file is kept somewhere already.
    fn keep_darc(
        &self,
        container: &str,
        target: &Path,
        path: &str,
    ) -> Result<Option<PathBuf>, TextError> {
        let darc = members::list(&self.root, container)
            .is_ok_and(|(kind, _)| kind == container::Kind::Darc);
        if !darc || members::first_original(&self.root, container)?.is_some() {
            return Ok(None);
        }
        let backup = self.inside(&self.root.join(ORIGINALS).join(container), path)?;
        write(&backup, &read_bounded(target, MAX_ARCHIVE)?, false)?;
        Ok(Some(backup))
    }

    /// Whether the file or member at `path` is a table, a parameter tree or a course layout, by its
    /// content.
    fn is_data(&self, path: &str) -> bool {
        if members::is_member(&self.root, path) {
            return self
                .bytes_at(&self.root, path)
                .is_ok_and(|b| data_of(&b).is_some());
        }
        std::fs::File::open(self.root.join(path)).is_ok_and(|mut f| {
            use std::io::Read;
            let mut head = Vec::new();
            let len = f.metadata().map_or(0, |m| m.len());
            if (&mut f).take(0x40).read_to_end(&mut head).is_err() {
                return false;
            }
            // at most 64 KiB then
            if table::needs_all(&head, len) && f.take(len).read_to_end(&mut head).is_err() {
                return false;
            }
            Encoding::of_data(&head, len).is_some()
        })
    }

    /// The tables, parameter trees and course layouts inside the archives of the project. GARCs are left out: no title is known
    /// to keep one there, and walking them takes a minute (the file tree tells one all the same).
    fn tables_inside(&self) -> Vec<String> {
        let mut out = Vec::new();
        for folder in &self.folders {
            let romfs = format!("{folder}/romfs");
            let mut paths = Vec::new();
            walk_all(&self.root.join(&romfs), &romfs, &mut paths);
            for path in paths {
                let full = self.root.join(&path);
                if !is_garc(&full) && members::may_walk(&full) {
                    // a table of 0x40 bytes shows its kind, its size and its first name
                    let _ = members::walk(&self.root, &path, &mut |m| {
                        if Encoding::of_data(m.head, m.len).is_some() {
                            out.push(m.address.to_string());
                            return members::Step::Skip;
                        }
                        if table::needs_all(m.head, m.len) {
                            return members::Step::Whole;
                        }
                        members::Step::Enter
                    });
                }
            }
        }
        out
    }

    /// The plain text files: loose `.txt`, packed XML, tables, parameter trees and course
    /// layouts. This looks into the head of each file. Tables inside archives only when [`Self::leave_nested_to_tree`] was not
    /// asked for: the file tree tells them then.
    pub fn plain_files(&self) -> Vec<String> {
        let mut out = Vec::new();
        for folder in &self.folders {
            let mut paths = Vec::new();
            walk_all(
                &self.root.join(folder).join("romfs"),
                &format!("{folder}/romfs"),
                &mut paths,
            );
            for path in paths {
                let lower = path.to_ascii_lowercase();
                if lower.ends_with(".txt")
                    || (lower.ends_with("_lz.bin") && self.packed_xml(&path))
                    || self.is_data(&path)
                {
                    out.push(path);
                }
            }
        }
        // the rule sets of a speech engine, inside archives
        out.extend(
            self.files()
                .into_iter()
                .map(|e| e.path)
                .filter(|p| p.contains(IN_ARCHIVE) && p.to_ascii_lowercase().ends_with(".rst")),
        );
        if self.all_containers {
            out.extend(self.tables_inside());
        }
        out.sort();
        out
    }

    /// Whether [`Self::plain_files`] lists `path`, without a look at any other file.
    pub fn is_plain(&self, path: &str) -> bool {
        if self.romfs_of(path).is_err() {
            return false;
        }
        let lower = path.to_ascii_lowercase();
        if path.contains(IN_ARCHIVE) {
            return (lower.ends_with(".rst") && self.bytes_at(&self.root, path).is_ok())
                || self.is_data(path);
        }
        self.root.join(path).is_file()
            && (lower.ends_with(".txt")
                || (lower.ends_with("_lz.bin") && self.packed_xml(path))
                || self.is_data(path))
    }

    fn packed_xml(&self, path: &str) -> bool {
        std::fs::File::open(self.root.join(path))
            .and_then(|mut f| {
                let len = f.metadata()?.len();
                wrap::read_head(
                    &mut f,
                    64,
                    usize::try_from(len).unwrap_or(usize::MAX),
                    Some(path),
                )
            })
            .is_ok_and(|head| {
                wrap::codec_of(&head).is_some()
                    && citrustool_texture::lz11::decompress_prefix(&head, 5)
                        .is_ok_and(|b| b == b"<?xml")
            })
    }

    /// The text of a plain file, its encoding, and whether it is packed.
    pub fn plain(&self, path: &str) -> Result<(String, Encoding, bool), TextError> {
        let (text, encoding, packed, _) = self.plain_raw(path)?;
        Ok((text, encoding, packed))
    }

    /// The course layout (KMP) at `path`, to change entry by entry.
    pub fn course(&self, path: &str) -> Result<crate::course::edit::Edit, TextError> {
        let (_, encoding, _, bytes) = self.plain_raw(path)?;
        if encoding != Encoding::Course {
            return Err(TextError::format("course layout", "this file is none"));
        }
        crate::course::edit::Edit::read(&bytes)
    }

    /// The course layout at `path` with the tables of `text` ([`crate::course::from_text`]).
    pub fn course_with(
        &self,
        path: &str,
        text: &str,
    ) -> Result<crate::course::edit::Edit, TextError> {
        let (_, _, _, bytes) = self.plain_raw(path)?;
        crate::course::edit::Edit::read(&crate::course::from_text(&bytes, text)?)
    }

    /// `plain` and the unpacked bytes. Only a `.txt`, a `.rst`, a packed file of XML, a table or a
    /// tree of parameters is plain text.
    fn plain_raw(&self, path: &str) -> Result<(String, Encoding, bool, Vec<u8>), TextError> {
        let lower = path.to_ascii_lowercase();
        let named = lower.ends_with(".txt") || lower.ends_with(".rst") || self.packed_xml(path);
        if !named {
            let bytes = Some(path)
                .filter(|p| self.is_data(p))
                .and_then(|p| self.read(p).ok());
            if let Some((bytes, kind)) = bytes.and_then(|b| data_of(&b).map(|kind| (b, kind))) {
                if let Some(text) = kind.text_of(&bytes) {
                    return Ok((text?, kind, false, bytes));
                }
            }
            return Err(TextError::NotText(path.to_string()));
        }
        let raw = self.read(path)?;
        // a member of an archive comes unpacked already
        let packed = wrap::codec_of(&raw).is_some()
            && !path.contains(IN_ARCHIVE)
            && path.to_ascii_lowercase().ends_with("_lz.bin");
        let bytes = if packed {
            citrustool_texture::lz11::decompress(&raw)
                .map_err(|e| TextError::format("packed file", e.to_string()))?
        } else {
            raw
        };
        let (text, mut encoding) = crate::plain::decode(&bytes)?;
        // ASCII reads as UTF-8 whatever it was meant as: the folder's other text files say
        if bytes.is_ascii() && lower.ends_with(".txt") && self.folder_is_shift_jis(path) {
            encoding = Encoding::ShiftJis;
        }
        Ok((text, encoding, packed, bytes))
    }

    /// Whether another `.txt` beside the file is Shift_JIS.
    fn folder_is_shift_jis(&self, path: &str) -> bool {
        let Some((folder, _)) = path.rsplit_once('/') else {
            return false;
        };
        let Ok(entries) = std::fs::read_dir(self.root.join(folder)) else {
            return false;
        };
        entries.flatten().any(|e| {
            e.file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(".txt")
                && std::fs::read(e.path())
                    .is_ok_and(|b| matches!(crate::plain::decode(&b), Ok((_, Encoding::ShiftJis))))
        })
    }

    /// Whether a plain file can hold `text`: an error when not, false when it already does.
    pub fn check_plain(&self, path: &str, text: &str) -> Result<bool, TextError> {
        let (now, encoding, _, old) = self.plain_raw(path)?;
        Ok(now != text && crate::plain::encode_keeping(text, encoding, &now, &old)? != old)
    }

    /// What to know about writing `text`, which the file can hold: numbers that were whole and
    /// become decimals.
    pub fn plain_note(&self, path: &str, text: &str) -> Result<Option<String>, TextError> {
        let (_, encoding, _, old) = self.plain_raw(path)?;
        if encoding != Encoding::Tree {
            return Ok(None);
        }
        let names: Vec<String> = (crate::byml::turned_decimal(&old, text)?.into_iter())
            .map(|n| match n.is_empty() {
                true => "the outermost list".to_string(),
                false => n,
            })
            .collect();
        Ok((!names.is_empty()).then(|| {
            format!(
                "Decimals now, where the file had whole numbers: {}",
                names.join(", ")
            )
        }))
    }

    /// Writes a plain file's text, in its encoding, packed again if it was. False when nothing changes.
    pub fn save_plain(&self, path: &str, text: &str) -> Result<bool, TextError> {
        let (now, encoding, packed, old) = self.plain_raw(path)?;
        if now == text {
            return Ok(false);
        }
        let bytes = crate::plain::encode_keeping(text, encoding, &now, &old)?;
        // CSV with other separators may say the same
        if bytes == old {
            return Ok(false);
        }
        let bytes = if packed {
            citrustool_texture::lz11::repack(&self.read(path)?, bytes)?
        } else {
            bytes
        };
        self.write_file(path, &bytes)?;
        Ok(true)
    }

    /// The bytes of the flow at `path`, and what they say.
    pub fn flow(&self, path: &str) -> Result<(Vec<u8>, crate::flow::Flow), TextError> {
        let bytes = self.read(path)?;
        let flow = crate::flow::read(&bytes)?;
        Ok((bytes, flow))
    }

    /// Writes a changed flow; false when nothing changes. What does not read as a flow is refused.
    pub fn save_flow(&self, path: &str, bytes: &[u8]) -> Result<bool, TextError> {
        crate::flow::read(bytes)?;
        if self.read(path)? == bytes {
            return Ok(false);
        }
        self.write_file(path, bytes)?;
        Ok(true)
    }

    /// Puts the original of `path` back; false when there is none.
    pub fn restore_file(&self, path: &str) -> Result<bool, TextError> {
        // an archive changed through its members goes back whole, whatever its size
        if !path.contains(IN_ARCHIVE)
            && self.folders.iter().any(|f| {
                path.strip_prefix(f.as_str())
                    .is_some_and(|r| r.starts_with("/romfs/"))
            })
        {
            self.inside(&self.root.join(path), path)?;
            self.inside(&self.root.join(members::ORIGINALS).join(path), path)?;
            if members::restore_archive(&self.root, path)? {
                return Ok(true);
            }
            // a DARC changed through its members is kept whole here: it goes back whole
            let own = self.inside(&self.root.join(ORIGINALS).join(path), path)?;
            if own.is_file() && members::list(&self.root, path).is_ok() {
                members::put_back(&self.root, path, &own)?;
                return Ok(true);
            }
        }
        let (container, member) = split_member(path);
        if member.is_some() {
            self.restorable(path)?;
            self.inside(&self.root.join(container), path)?;
            self.inside(&self.root.join(members::ORIGINALS).join(container), path)?;
            if members::is_member(&self.root, path) {
                return Ok(members::restore(&self.root, path)?);
            }
            // an archive that no longer reads as one goes back whole, whatever else was
            // changed in it
            let Some(backup) = members::first_original(&self.root, container)? else {
                return Ok(false);
            };
            members::put_back(&self.root, container, &backup)?;
            return Ok(true);
        }
        let backup = self.inside(&self.root.join(ORIGINALS).join(container), path)?;
        if !backup.is_file() {
            self.restorable(path)?;
            self.inside(&self.root.join(container), path)?;
            // the original another tool kept is the file's one original: it goes back whole
            let Some(other) = members::tool_original(&self.root, container)? else {
                return Ok(false);
            };
            members::put_back(&self.root, container, &other)?;
            return Ok(true);
        }
        self.restorable(path)?;
        self.inside(&self.root.join(container), path)?;
        // as it was kept: a packed file goes back packed
        members::put_back(&self.root, container, &backup)?;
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

    /// The class of a project-relative path (by its content for a text file under another name).
    pub fn class_of(&self, path: &str) -> Option<&'static FileClass> {
        let named = self.named(path);
        let rel = self
            .folders
            .iter()
            .find_map(|folder| named.strip_prefix(folder.as_str())?.strip_prefix("/romfs/"))?;
        self.profile.class_of(rel)
    }

    /// `path` as the tools name it: with the extension its magic gives it added when its own
    /// extension is no text file's (`Message/a.dat` holding an MSBT is `Message/a.dat.msbt`). A
    /// GARC member says what it is by its content elsewhere.
    fn named(&self, path: &str) -> String {
        if listed_ext(path) || self.by_content(path) {
            return path.to_string();
        }
        let (container, member) = split_member(path);
        let head = match self.inside(&self.root.join(container), path) {
            Err(_) => Vec::new(),
            Ok(full) if member.is_none() => return with_ext(path, sniff_ext(&full)),
            Ok(_) => self.bytes_at(&self.root, path).unwrap_or_default(),
        };
        with_ext(
            path,
            content_ext(&head).or_else(|| gftext::is_gf_text(&head).then_some(GF_EXT)),
        )
    }

    /// The font a class's text box is measured with, from the first content that has it.
    /// The font Game Freak text is measured with: of the fonts in the project's GARCs, the one with
    /// the most glyphs; `None` when the project has none (Gen 7 titles use the console's).
    pub fn gf_font(&self) -> Option<&FontWidths> {
        self.gf_font
            .get_or_init(|| {
                self.archive_members();
                let fonts = self.gf_fonts.lock().unwrap().clone();
                fonts
                    .iter()
                    .filter_map(|a| FontWidths::parse(&self.bytes_at(&self.root, a).ok()?).ok())
                    .max_by_key(FontWidths::glyph_count)
            })
            .as_ref()
    }

    /// [`TextProject::gf_font`] once it is chosen, `None` before: never waits for the index.
    pub fn gf_font_ready(&self) -> Option<&FontWidths> {
        self.gf_font.get().and_then(Option::as_ref)
    }

    /// The yardstick of the Game Freak text at `path`, from its original, and the font it is in.
    pub fn gf_box(&self, path: &str) -> Result<crate::checks::GfBox, TextError> {
        let original = match self.original(path)? {
            Some(original) => original,
            None => self.load(path)?,
        };
        Ok(crate::checks::gf_box(&original, self.gf_font()))
    }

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
/// Whether a path names a plain text file: `.txt`, or a packed file that holds XML.
fn is_plain_name(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".txt")
        || lower.ends_with(".rst")
        || (lower.ends_with("_lz.bin") && !lower.contains("::"))
}

/// Every file below `dir`, by its path from there.
fn walk_all(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains(IN_ARCHIVE) {
            continue;
        }
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if kind.is_dir() {
            walk_all(&entry.path(), &rel, out);
        } else if kind.is_file() {
            out.push(rel);
        }
    }
}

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

/// Collects the text files below `dir` as (relative path, size, the extension their content gives
/// them), without following links: by their extension (no extension added, the file not read), or
/// by their magic under another name, plain or packed.
fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, u64, Option<&'static str>)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        // its path could not be told from a file inside an archive
        if name.contains(IN_ARCHIVE) {
            continue;
        }
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if kind.is_dir() {
            walk(&entry.path(), &rel, out);
        } else if kind.is_file() {
            let ext = if listed_ext(&name) {
                None
            } else {
                match sniff_ext(&entry.path()) {
                    Some(ext) => Some(ext),
                    None => continue,
                }
            };
            let size = entry.metadata().map_or(0, |m| m.len());
            out.push((rel, size, ext));
        }
    }
}

#[cfg(test)]
#[path = "project_tests.rs"]
mod tests;
