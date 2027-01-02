//! A container of a project (any of them: a GARC, a pack, a SARC, a NARC, a DARC, as a top
//! file or as a member at any depth) to a folder and back: each member is written as its plain
//! bytes (LZ10, LZ11 and Yaz0 unpacked) under its segment (`0012`, `0012.1`, `3`,
//! `message/b.msbt`), and a folder made that way goes back with a dry run first. Only what
//! differs is written, packed again where the container packs it, in one rewrite of the top file
//! that keeps its original once.
//!
//! With nested containers, a member that holds a container also gets a folder
//! `<name>.members/` with its members, at every level. Such a member file is derived: the
//! members are what a change goes through, and the file must still hold the container as it was
//! (or as the members rebuild it) or it is refused.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use citrus_core::output::Cancel;
use citrustool_archive::container::{self, Kind, MAX_DEPTH, Member};
use citrustool_archive::members::{self, Keep, MAX_MEMBER};
use citrustool_archive::nested::{self, Bounds, Budget, Edit};
use citrustool_archive::wrap::{self, Wrap};
use citrustool_archive::{address, pack, rebuilt_len};

/// The folder of a container member's members is named after it with this suffix.
pub const MEMBERS: &str = ".members";

/// What the levels of one export or import may hold in memory together.
const HELD: u64 = 2 * MAX_MEMBER;
/// How many bytes members that overlap others of their level may write together: a hostile
/// container naming the same data again and again stops there (as the kind pass's read limit).
const OVERLAP: u64 = 256 << 20;

/// What [`to_folder`] wrote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Exported {
    pub files: usize,
    /// Members of nested containers written (to `<name>.members/`), beside their containers.
    pub members: usize,
    /// How many of those are pack members.
    pub in_packs: usize,
    /// Members left out because no address can name them (a name holding `::`).
    pub hidden: usize,
}

/// What a folder would change in its container, or changed once applied.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderImport {
    /// The members (by address below the container) whose content differs, in name order; a
    /// nested member is `<member>::<member>`.
    pub changes: Vec<String>,
    /// How many of the nested ones are pack members.
    pub in_packs: usize,
    /// Files that cannot go in, with why.
    pub refused: Vec<(String, String)>,
    /// Member files of the container itself that hold what it holds already.
    pub unchanged: usize,
    /// Member files of nested containers that hold what they hold already.
    pub members_unchanged: usize,
    /// Member files of the folder written again after the container changed (a container
    /// changed through its members), so the folder keeps matching it.
    pub refreshed: usize,
    /// Member files that could not be refreshed, with why.
    pub refresh_failed: Vec<(String, String)>,
    /// How many of the container's own members were written (0 for a dry run).
    pub written: usize,
    /// The written members (as in `changes`) a level of which BLZ stored packed and now stores
    /// plain, as BLZ cannot shrink the new data.
    pub stored_unpacked: Vec<String>,
}

fn cancelled() -> anyhow::Error {
    citrus_core::extract::ExtractError::Cancelled.into()
}

/// What a member of a `kind` container is called in messages.
fn noun(kind: Kind) -> &'static str {
    if kind == Kind::Garc {
        "entry"
    } else {
        "member"
    }
}

/// Why a file named after no member of a `kind` container is refused.
fn named_nothing(kind: Kind) -> String {
    match kind {
        Kind::Garc => "no entry of the archive has this name".into(),
        _ => format!("no member of the {} has this name", kind.name()),
    }
}

/// Why a member file beside its changed members folder is refused.
fn differs(name: &str, inner: &str) -> String {
    format!(
        "differs from the {inner} although {name}{MEMBERS} is present: change the members, or remove the folder to replace the whole {inner}"
    )
}

/// How a member's stored bytes are read.
type ReadMember<'a> = Box<dyn FnMut(&Member) -> Result<Vec<u8>> + 'a>;

/// A container being read: its kind, length, members, padding and how a member's stored bytes
/// are read.
struct Level<'a> {
    kind: Kind,
    len: u64,
    /// Written back streamed, with no 64 MiB limit ([`members::Opened::streamed`]).
    streamed: bool,
    members: Vec<Member>,
    padding: usize,
    read: ReadMember<'a>,
}

impl Level<'_> {
    /// The container at `address` under `root` ([`members::open_container`]).
    fn open(root: &Path, address: &str) -> Result<Level<'static>> {
        // the archive crate's errors name the address already
        let mut c = members::open_container(root, address)?;
        let (kind, len, padding, streamed) = (c.kind, c.len, c.padding, c.streamed);
        let members = std::mem::take(&mut c.members);
        Ok(Level {
            kind,
            len,
            streamed,
            members,
            padding,
            read: Box::new(move |m| Ok(c.stored(m)?)),
        })
    }

    /// The `kind` container held in `plain`.
    fn of(kind: Kind, plain: &[u8]) -> Result<Level<'_>> {
        let len = plain.len() as u64;
        let members = container::list(kind, &mut Cursor::new(plain), len)?;
        let padding = container::padding(kind, &members);
        Ok(Level {
            kind,
            len,
            streamed: false,
            members,
            padding,
            read: Box::new(move |m: &Member| {
                Ok(plain[m.range.start as usize..m.range.end as usize].to_vec())
            }),
        })
    }

    /// The plain bytes of `m` and how it is packed, unpacking to no more than `max`
    /// ([`container::plain_member`]).
    /// `name` names the member in errors; one that would unpack past `max` is refused before
    /// it is unpacked.
    fn plain(&mut self, m: &Member, max: u64, name: &str) -> Result<(Option<Wrap>, Vec<u8>)> {
        if m.len() > MAX_MEMBER {
            bail!("{name}: larger than 64 MiB");
        }
        let stored = (self.read)(m)?;
        // one walk: the codec told and the member unpacked together, its claim checked first
        match container::unpack_member(self.padding, m.stated, &stored, max)
            .with_context(|| name.to_string())?
        {
            container::Unpacked::Packed(w, plain) => Ok((Some(w), plain)),
            container::Unpacked::Plain => Ok((None, stored)),
            container::Unpacked::TooLarge(_, n) => bail!(
                "{name}: it unpacks to {} bytes, which exceeds the memory limit of {} bytes \
                 left for the levels read at once",
                n,
                max
            ),
        }
    }

    /// The members an address can name, and how many others there are (a name with `::`
    /// cannot be told from two levels).
    fn shown(&self) -> (Vec<Member>, usize) {
        let shown: Vec<Member> = self
            .members
            .iter()
            .filter(|m| m.is_addressable())
            .cloned()
            .collect();
        let hidden = self.members.len() - shown.len();
        (shown, hidden)
    }
}

/// What may still be unpacked below levels holding `held` bytes, within `cap`.
fn room(cap: u64, held: u64) -> u64 {
    cap.saturating_sub(held).min(MAX_MEMBER)
}

/// Whether `name` ends like a members folder, in any letters.
fn ends_as_members(name: &str) -> bool {
    let at = name.len().wrapping_sub(MEMBERS.len());
    name.get(at..)
        .is_some_and(|end| end.eq_ignore_ascii_case(MEMBERS))
}

/// Refuses member names that cannot be files of a folder made here and read back the same: a
/// path that leaves the folder or is not plain (`..`, `.`, an empty part, a backslash, a part
/// starting with `.`, which a build skips), one that ends like a members folder, one named
/// twice, or a file that another member's path needs as a folder. `at` names the container;
/// `members` are addressable ones ([`Level::shown`]).
fn check_names(members: &[Member], at: &str) -> Result<()> {
    let mut files = BTreeSet::new();
    for m in members {
        let name = &m.segment;
        let bad = name.contains('\\')
            || name.starts_with('/')
            || name
                .split('/')
                .any(|c| c.is_empty() || c.starts_with('.') || ends_as_members(c));
        if bad {
            bail!("{at}: the member {name:?} cannot be written to a folder");
        }
        if !files.insert(name.as_str()) {
            bail!("{at}: the member {name:?} is named twice");
        }
    }
    for name in &files {
        let mut up = *name;
        while let Some((parent, _)) = up.rsplit_once('/') {
            if files.contains(parent) {
                bail!("{at}: the member {parent:?} is also a folder of {name:?}");
            }
            up = parent;
        }
    }
    Ok(())
}

/// The names of a level's members in a folder: a member's own, unless Windows cannot hold it.
struct Names {
    /// The name in the folder, by segment.
    of: BTreeMap<String, String>,
    /// The segment, by the name in the folder.
    segments: HashMap<String, String>,
    /// The segment by either name in small letters, none where two have it.
    alike: HashMap<String, Option<String>>,
}

impl Names {
    fn new(members: &[Member]) -> Names {
        let mut names = Names {
            of: BTreeMap::new(),
            segments: HashMap::new(),
            alike: HashMap::new(),
        };
        // a folder that other members need takes its name from a file as well
        let mut folders = HashSet::new();
        for m in members {
            let name = on_disk(&m.segment).to_lowercase();
            folders.extend(
                name.match_indices('/')
                    .map(|(at, _)| name[..at].to_string()),
            );
        }
        let mut taken = HashSet::new();
        for m in members {
            let segment = &m.segment;
            let mut name = on_disk(segment);
            // Windows and macOS take two names that differ in case alone for one file: a later
            // one has as many letters spelled out as tells it apart
            let at = name.rfind('/').map_or(0, |i| i + 1);
            let (folder, own) = (name[..at].to_string(), name[at..].to_string());
            let mut spelled = 0;
            let free = |name: &str, taken: &mut HashSet<String>| {
                let name = name.to_lowercase();
                !folders.contains(&name) && taken.insert(name)
            };
            while !free(&name, &mut taken) && spelled < own.chars().count() {
                spelled += 1;
                let start: String = own.chars().take(spelled).map(escaped).collect();
                let rest: String = own.chars().skip(spelled).collect();
                name = format!("{folder}{start}{rest}");
            }
            for lower in BTreeSet::from([name.to_lowercase(), segment.to_lowercase()]) {
                let one = names.alike.entry(lower);
                one.and_modify(|s| *s = None)
                    .or_insert_with(|| Some(segment.clone()));
            }
            names.segments.insert(name.clone(), segment.clone());
            names.of.insert(segment.clone(), name);
        }
        names
    }

    fn of<'a>(&'a self, segment: &'a str) -> &'a str {
        self.of.get(segment).map_or(segment, String::as_str)
    }

    /// Which member a file called `name` is, if it is one: by the name given here, by the
    /// member's own (a folder of an earlier version), else by either in other letters (where two
    /// folders differ in case alone, Windows keeps one).
    fn segment(&self, name: &str) -> Option<&str> {
        let own = || self.of.get_key_value(name).map(|(segment, _)| segment);
        let alike = || self.alike.get(&name.to_lowercase())?.as_ref();
        let found = self.segments.get(name).or_else(own).or_else(alike);
        found.map(String::as_str)
    }
}

/// `c` as `%` and its bytes in hex.
fn escaped(c: char) -> String {
    let mut bytes = [0; 4];
    let bytes = c.encode_utf8(&mut bytes).bytes();
    bytes.map(|b| format!("%{b:02X}")).collect()
}

/// The member path `segment` as Windows can hold it, the same on every system so that a folder
/// can move between them: a character it forbids, a closing dot or space and the first letter of a
/// device's name are written `%2E`, and a `%` that would read as one of these too.
fn on_disk(segment: &str) -> String {
    const DEVICES: [&str; 4] = ["con", "prn", "aux", "nul"];
    let part = |part: &str| -> String {
        let stem = part.split('.').next().unwrap_or("").trim_end();
        let stem = stem.to_ascii_lowercase();
        let port = stem.strip_prefix("com").or(stem.strip_prefix("lpt"));
        let device = DEVICES.contains(&stem.as_str())
            || port.is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']));
        let last = part.chars().count().saturating_sub(1);
        let hex = |at: usize| {
            let two = part.as_bytes().get(at + 1..at + 3);
            two.is_some_and(|b| b.iter().all(u8::is_ascii_hexdigit))
        };
        let mut out = String::new();
        for (i, (at, c)) in part.char_indices().enumerate() {
            let bad = matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\0'..='\x1f')
                || (i == last && matches!(c, '.' | ' '))
                || (i == 0 && device)
                || (c == '%' && hex(at));
            match bad {
                true => out.push_str(&escaped(c)),
                false => out.push(c),
            }
        }
        out
    };
    segment.split('/').map(part).collect::<Vec<_>>().join("/")
}

/// Writes every member of the container `address` (a top file or a member, project-relative)
/// into `out` (new or empty, outside the project) as its plain bytes; with `nested`, a member
/// holding a container also gets its members in `<name>.members/`, at every level. On a failure
/// what this call wrote is removed again.
pub fn to_folder(
    root: &Path,
    address: &str,
    out: &Path,
    nested: bool,
    cancel: &Cancel,
) -> Result<Exported> {
    write_folder(
        root,
        address,
        out,
        nested,
        cancel,
        Some(root),
        HELD,
        OVERLAP,
    )
}

/// [`to_folder`] for the container `address` of a loose file under `root` (not a project).
pub fn loose_to_folder(
    root: &Path,
    address: &str,
    out: &Path,
    nested: bool,
    cancel: &Cancel,
) -> Result<Exported> {
    write_folder(root, address, out, nested, cancel, None, HELD, OVERLAP)
}

/// Writes the members of the container `address` into `out`, refused inside the project at
/// `project` when there is one; the levels hold at most `cap` bytes together, and members that
/// overlap others write at most `overlap` bytes together.
#[allow(clippy::too_many_arguments)]
fn write_folder(
    root: &Path,
    address: &str,
    out: &Path,
    nested: bool,
    cancel: &Cancel,
    project: Option<&Path>,
    cap: u64,
    overlap: u64,
) -> Result<Exported> {
    let mut level = Level::open(root, address)?;
    let (shown, hidden) = level.shown();
    // refused before anything is written
    if let Some(m) = shown.iter().find(|m| m.len() > MAX_MEMBER) {
        bail!("{} {} is larger than 64 MiB", noun(level.kind), m.segment);
    }
    check_names(&shown, address)?;
    // checked before anything is made: a folder that does not exist yet is judged by the
    // folders above it
    if let Some(root) = project
        && citrus_core::output::lies_inside(root, out)?
    {
        bail!(
            "{} lies inside the project: choose a folder elsewhere",
            out.display()
        );
    }
    let made = !out.exists();
    if made {
        std::fs::create_dir_all(out).with_context(|| out.display().to_string())?;
    } else if std::fs::read_dir(out)?.next().is_some() {
        bail!(
            "{} is not empty: choose a new or empty folder",
            out.display()
        );
    }
    let mut done = Exported {
        hidden,
        ..Exported::default()
    };
    let depth = address::split(address).map_or(0, |p| p.segments.len());
    let mut w = Writer {
        nested,
        cancel,
        cap,
        overlap,
        done: &mut done,
    };
    let written = w.level(&mut level, &shown, out, address, depth, true, 0);
    if let Err(e) = written {
        // no half folder: what this call wrote goes again (the folder was new or empty)
        if made {
            let _ = std::fs::remove_dir_all(out);
        } else if let Ok(entries) = std::fs::read_dir(out) {
            for e in entries.flatten() {
                let path = e.path();
                let _ = if e.file_type().is_ok_and(|t| t.is_dir()) {
                    std::fs::remove_dir_all(&path)
                } else {
                    std::fs::remove_file(&path)
                };
            }
        }
        return Err(e);
    }
    Ok(done)
}

/// An export under way.
struct Writer<'a> {
    nested: bool,
    cancel: &'a Cancel,
    cap: u64,
    /// What members overlapping others may still write.
    overlap: u64,
    done: &'a mut Exported,
}

impl Writer<'_> {
    /// Writes `shown` (members of `level`, the container `at`, `depth` levels deep, below levels
    /// holding `held` bytes) into `dir`.
    #[allow(clippy::too_many_arguments)]
    fn level(
        &mut self,
        level: &mut Level,
        shown: &[Member],
        dir: &Path,
        at: &str,
        depth: usize,
        top: bool,
        held: u64,
    ) -> Result<()> {
        let overlapping = overlapping(shown);
        let names = Names::new(shown);
        for (i, m) in shown.iter().enumerate() {
            if self.cancel.is_cancelled() {
                return Err(cancelled());
            }
            let here = format!("{at}{}{}", address::JOIN, m.segment);
            if overlapping[i] {
                self.overlap = self.overlap.checked_sub(m.len()).with_context(|| {
                    format!("{here}: members overlap past what an export may write")
                })?;
            }
            let (_, bytes) = level.plain(m, room(self.cap, held), &here)?;
            let name = names.of(&m.segment);
            let file = dir.join(name);
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent).with_context(|| m.segment.clone())?;
            }
            std::fs::write(&file, &bytes).with_context(|| m.segment.clone())?;
            if top {
                self.done.files += 1;
            } else {
                self.done.members += 1;
                self.done.in_packs += usize::from(level.kind == Kind::Pack);
            }
            let inner =
                container::detect_whole(&bytes, Some(&m.segment), Some(level.kind)).map(|(k, _)| k);
            let Some(kind) = inner.filter(|_| self.nested && depth + 1 < MAX_DEPTH) else {
                continue;
            };
            // a member that does not list after all is a plain file, as the kind pass says
            let Ok(mut below) = Level::of(kind, &bytes) else {
                continue;
            };
            let (inner_shown, hidden) = below.shown();
            check_names(&inner_shown, &here)?;
            self.done.hidden += hidden;
            let sub = dir.join(format!("{name}{MEMBERS}"));
            std::fs::create_dir(&sub).with_context(|| m.segment.clone())?;
            let more = held + bytes.len() as u64;
            self.level(
                &mut below,
                &inner_shown,
                &sub,
                &here,
                depth + 1,
                false,
                more,
            )?;
        }
        Ok(())
    }
}

/// Which of `members` share stored bytes with one before them (by start).
fn overlapping(members: &[Member]) -> Vec<bool> {
    let mut order: Vec<usize> = (0..members.len()).collect();
    order.sort_by_key(|&i| (members[i].range.start, members[i].range.end));
    let mut out = vec![false; members.len()];
    let mut end = 0u64;
    for i in order {
        let r = &members[i].range;
        if r.start < r.end {
            out[i] = r.start < end;
            end = end.max(r.end);
        }
    }
    out
}

/// What the folder `dir` (made by [`to_folder`]) changes in the container `address`; with
/// `apply` the changes are written. A file named after no member, larger than 64 MiB, or holding
/// bytes that would read as packed in a member stored plain is refused; nothing is written then.
/// A dry run judges exactly as the write does.
pub fn from_folder(
    root: &Path,
    address: &str,
    dir: &Path,
    apply: bool,
    cancel: &Cancel,
) -> Result<FolderImport> {
    from_folder_keeping(root, address, dir, apply, cancel, Keep::Original)
}

/// [`from_folder`], the write's packing (Yaz0 above all) reporting the bytes done to `progress`;
/// false from it, or a Cancel, stops the write with the file left as it was.
pub fn from_folder_with(
    root: &Path,
    address: &str,
    dir: &Path,
    apply: bool,
    cancel: &Cancel,
    progress: wrap::Progress,
) -> Result<FolderImport> {
    let how = Writing {
        keep: Keep::Original,
        progress,
    };
    import_within(root, address, dir, apply, cancel, how, HELD)
}

/// The files and members folders of a folder level, by member segment: plain files (not
/// starting with `.`, no links), and for a named container its subfolders' files too.
struct Found {
    files: Vec<(String, PathBuf)>,
    folders: BTreeMap<String, PathBuf>,
}

impl Found {
    /// Calls every file and folder by the member it stands for. What stands for none keeps its
    /// name, and a second one for the same member says so: by those names they are refused, and
    /// with one refusal nothing of the folder goes in.
    fn by_segment(&mut self, names: &Names) {
        fn called<T>(list: Vec<(String, T)>, names: &Names) -> Vec<(String, T)> {
            let mut list = list;
            // the names given here first, so that one only alike does not take their place
            list.sort_by_key(|(name, _)| !names.segments.contains_key(name));
            let mut taken = HashSet::new();
            for (name, _) in &mut list {
                let Some(segment) = names.segment(name) else {
                    continue;
                };
                *name = match taken.insert(segment.to_string()) {
                    true => segment.to_string(),
                    false => format!("{name} (a second one of {segment})"),
                };
            }
            list.sort_by(|a, b| a.0.cmp(&b.0));
            list
        }
        self.files = called(std::mem::take(&mut self.files), names);
        let folders = std::mem::take(&mut self.folders).into_iter().collect();
        self.folders = called(folders, names).into_iter().collect();
    }

    /// The file standing for the member `segment`, after [`Self::by_segment`].
    fn file(&self, segment: &str) -> Option<&PathBuf> {
        let at = self.files.binary_search_by(|f| f.0.as_str().cmp(segment));
        at.ok().map(|at| &self.files[at].1)
    }
}

fn found(dir: &Path, named: bool) -> Result<Found> {
    fn walk(dir: &Path, prefix: &str, named: bool, out: &mut Found) -> Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .with_context(|| dir.display().to_string())?
            .flatten()
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let rel = format!("{prefix}{name}");
            // links are not followed: a refresh never writes through one
            let Ok(t) = e.file_type() else {
                continue;
            };
            if t.is_file() {
                out.files.push((rel, e.path()));
            } else if t.is_dir() {
                if let Some(member) = rel.strip_suffix(MEMBERS) {
                    out.folders.insert(member.to_string(), e.path());
                } else if named {
                    walk(&e.path(), &format!("{rel}/"), named, out)?;
                }
            }
        }
        Ok(())
    }
    let mut out = Found {
        files: Vec::new(),
        folders: BTreeMap::new(),
    };
    walk(dir, "", named, &mut out)?;
    out.files.sort();
    Ok(out)
}

/// What [`import`] gathers over every level.
struct Gather<'a> {
    report: FolderImport,
    /// The member files that differ, by full address: recorded by a dry run as by a write, and
    /// read only when they are written (or a container is rebuilt to be compared).
    writes: BTreeMap<String, PathBuf>,
    /// How much a container changed through its members grows (unpacked), by full address.
    grown: BTreeMap<String, i64>,
    /// The member files of containers changed through their members, by full address.
    refresh: Vec<(String, PathBuf, String)>,
    cancel: &'a Cancel,
    cap: u64,
}

/// [`from_folder`], keeping the top file's original as `keep` says.
pub fn from_folder_keeping(
    root: &Path,
    address: &str,
    dir: &Path,
    apply: bool,
    cancel: &Cancel,
    keep: Keep,
) -> Result<FolderImport> {
    let how = Writing {
        keep,
        progress: &wrap::no_progress,
    };
    import_within(root, address, dir, apply, cancel, how, HELD)
}

/// How a folder import writes: the original kept as `keep` says, the packing reported to
/// `progress`.
struct Writing<'a> {
    keep: Keep,
    progress: wrap::Progress<'a>,
}

/// [`from_folder_keeping`] with the levels holding at most `cap` bytes together.
fn import_within(
    root: &Path,
    address: &str,
    dir: &Path,
    apply: bool,
    cancel: &Cancel,
    how: Writing,
    cap: u64,
) -> Result<FolderImport> {
    let mut level = Level::open(root, address)?;
    let mut g = Gather {
        report: FolderImport::default(),
        writes: BTreeMap::new(),
        grown: BTreeMap::new(),
        refresh: Vec::new(),
        cancel,
        cap,
    };
    let depth = address::split(address).map_or(0, |p| p.segments.len());
    let grown = import(&mut level, address, "", "", dir, depth, &mut g, 0)?;
    // an unpacked GARC or BG4 top streams and may grow; any other container is rebuilt in memory
    if let Some(grown) = grown
        && !level.streamed
        && level.len as i64 + grown > MAX_MEMBER as i64
    {
        g.report.refused.push((
            address.to_string(),
            format!(
                "the {} these files make would be larger than 64 MiB",
                level.kind.name()
            ),
        ));
    }
    drop(level);
    let Gather {
        mut report,
        writes,
        refresh,
        ..
    } = g;
    report.changes.sort();
    if apply && report.refused.is_empty() && !writes.is_empty() {
        let mut bytes = BTreeMap::new();
        for (at, file) in &writes {
            bytes.insert(
                at.clone(),
                std::fs::read(file).with_context(|| file.display().to_string())?,
            );
        }
        // a Cancel while it packs (Yaz0 can take a while) leaves the file as it was
        let go_on = |done: u64, total: u64| (how.progress)(done, total) && !cancel.is_cancelled();
        // BLZ has no form for data it cannot shrink: such a level is stored plain after, as
        // the write itself says (nothing opened again)
        let done = members::write_all_noting(root, &bytes, how.keep, &go_on)?;
        report.written = done.changed;
        let prefix = format!("{address}{}", citrustool_archive::address::JOIN);
        for at in bytes.keys().filter(|at| done.stored_raw_at(at)) {
            let shown = at.strip_prefix(&prefix).unwrap_or(at);
            report.stored_unpacked.push(shown.to_string());
        }
        // the container is written: the member files whose containers changed through their
        // members follow it, so the folder still matches (never through a link)
        for (name, file, at) in refresh {
            let done = (|| -> Result<()> {
                if !std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file()) {
                    bail!("it is not a plain file in the folder");
                }
                std::fs::write(&file, members::read(root, &at)?)?;
                Ok(())
            })();
            match done {
                Ok(()) => report.refreshed += 1,
                Err(err) => report.refresh_failed.push((name, format!("{err:#}"))),
            }
        }
    }
    Ok(report)
}

/// The writes below the container `at`, keyed by the rest of their address.
fn below<'a, T>(map: &'a BTreeMap<String, T>, at: &str) -> Vec<(&'a str, &'a T)> {
    let prefix = format!("{at}{}", address::JOIN);
    map.range(prefix.clone()..)
        .take_while(|(n, _)| n.starts_with(&prefix))
        .map(|(n, v)| (&n[prefix.len()..], v))
        .collect()
}

/// Drops everything recorded below the container `at`.
fn forget(g: &mut Gather, at: &str) {
    let prefix = format!("{at}{}", address::JOIN);
    g.writes.retain(|a, _| !a.starts_with(&prefix));
    g.grown.retain(|a, _| !a.starts_with(&prefix));
}

/// The `kind` container held in `now` (at `at`, level `depth`) rebuilt in memory with the
/// writes recorded below it; none when it does not rebuild within 64 MiB.
/// The levels above hold `held` bytes, `now` among them: the rebuild takes what the cap leaves.
fn rebuilt(
    kind: Kind,
    now: &[u8],
    at: &str,
    depth: usize,
    g: &Gather,
    held: u64,
) -> Result<Option<Vec<u8>>> {
    let mut edit = Edit::default();
    for (rest, file) in below(&g.writes, at) {
        let segments: Vec<String> = rest.split(address::JOIN).map(str::to_string).collect();
        edit.set(&segments, std::fs::read(file)?);
    }
    let budget = Budget::new(g.cap.saturating_sub(held));
    let b = Bounds {
        max: MAX_MEMBER,
        budget: &budget,
        progress: &wrap::no_progress,
    };
    let len = now.len() as u64;
    let Ok(replace) = nested::apply_members(
        kind,
        &mut Cursor::new(now),
        len,
        &edit.members,
        depth,
        &b,
        at,
    ) else {
        return Ok(None);
    };
    let mut out = Vec::new();
    // how each new member is stored goes along (a BG4 member BLZ could not shrink: bit 31 off)
    let made = replace.rebuild(kind, &mut Cursor::new(now), &mut out, MAX_MEMBER);
    Ok(made.ok().map(|_| out))
}

/// Compares the folder `dir` (shown as `shown`, `""` at the top) with the members of `level`,
/// the container `at` (`depth` levels deep, named `rel` below the container worked on, below
/// levels holding `held` bytes), into `g`. How much the container grows (unpacked) when
/// something below changes.
#[allow(clippy::too_many_arguments)]
fn import(
    level: &mut Level,
    at: &str,
    rel: &str,
    shown: &str,
    dir: &Path,
    depth: usize,
    g: &mut Gather,
    held: u64,
) -> Result<Option<i64>> {
    let top = rel.is_empty();
    let named = matches!(
        level.kind,
        Kind::Sarc
            | Kind::Narc
            | Kind::Darc
            | Kind::Bg4
            | Kind::Rzpk
            | Kind::Lcpk
            | Kind::GfModel
            | Kind::Bundle2d
            | Kind::Farc
    );
    let mut here = found(dir, named)?;
    let shown_members = level.shown().0;
    let names = Names::new(&shown_members);
    let members: BTreeMap<String, Member> = shown_members
        .into_iter()
        .map(|m| (m.segment.clone(), m))
        .collect();
    here.by_segment(&names);
    let mut changed_below: BTreeSet<String> = BTreeSet::new();
    let mut grown: Option<i64> = None;
    for (name, folder) in &here.folders {
        if g.cancel.is_cancelled() {
            return Err(cancelled());
        }
        let label = format!("{shown}{name}{MEMBERS}");
        let Some(m) = members.get(name) else {
            g.report.refused.push((label, named_nothing(level.kind)));
            continue;
        };
        if m.len() > MAX_MEMBER {
            g.report.refused.push((label, "larger than 64 MiB".into()));
            continue;
        }
        let (_, now) = level.plain(m, room(g.cap, held), &format!("{shown}{name}"))?;
        let what = noun(level.kind);
        if depth + 1 >= MAX_DEPTH {
            g.report.refused.push((
                label,
                format!("this {what} is nested deeper than {MAX_DEPTH} levels"),
            ));
            continue;
        }
        let inner = container::detect_whole(&now, Some(name), Some(level.kind)).map(|(k, _)| k);
        let Some((kind, mut below_level)) =
            inner.and_then(|k| Level::of(k, &now).ok().map(|l| (k, l)))
        else {
            g.report
                .refused
                .push((label, format!("this {what} holds no container")));
            continue;
        };
        let member_at = format!("{at}{}{name}", address::JOIN);
        let member_rel = format!("{rel}{name}{}", address::JOIN);
        let changed = import(
            &mut below_level,
            &member_at,
            &member_rel,
            &format!("{label}/"),
            folder,
            depth + 1,
            g,
            held + now.len() as u64,
        )?;
        drop(below_level);
        let Some(delta) = changed else {
            continue;
        };
        // sized before anything is built: each member is bounded, their sum is not
        let too_large = match pack(&now).filter(|_| kind == Kind::Pack) {
            Some(p) => {
                let mut lens = BTreeMap::new();
                for (rest, file) in below(&g.writes, &member_at) {
                    if let Some(n) = address::number(rest) {
                        lens.insert(n, std::fs::metadata(file)?.len());
                    }
                }
                // a member changed through its own folder grows by what its members add
                for (rest, d) in below(&g.grown, &member_at) {
                    if let Some(n) = address::number(rest)
                        && let Some(r) = p.members.get(n)
                    {
                        lens.insert(n, (r.len() as i64 + d).max(0) as u64);
                    }
                }
                rebuilt_len(&p, &lens) > MAX_MEMBER
            }
            None => now.len() as i64 + delta > MAX_MEMBER as i64,
        };
        if too_large {
            g.report.refused.push((
                label,
                format!(
                    "the {} these members make would be larger than 64 MiB",
                    kind.name()
                ),
            ));
            forget(g, &member_at);
            continue;
        }
        // the member file beside the folder must still be the container, or what the members
        // make of it
        let file = here.file(name).cloned();
        let file = file.unwrap_or_else(|| dir.join(names.of(name)));
        let file_name = format!("{shown}{name}");
        // one larger than any container this can be is never read, and differs
        let fits = std::fs::metadata(&file).is_ok_and(|m| m.len() <= MAX_MEMBER);
        let beside = if fits {
            std::fs::read(&file).ok()
        } else {
            None
        };
        let exists = std::fs::symlink_metadata(&file).is_ok();
        let differs_now = match &beside {
            Some(bytes) => {
                *bytes != now
                    && rebuilt(
                        kind,
                        &now,
                        &member_at,
                        depth + 2,
                        g,
                        held + now.len() as u64,
                    )?
                    .as_deref()
                        != Some(&bytes[..])
            }
            None => exists && !fits,
        };
        if differs_now {
            g.report
                .refused
                .push((file_name, differs(name, kind.name())));
            continue;
        }
        changed_below.insert(name.clone());
        g.refresh.push((file_name, file, member_at.clone()));
        g.grown.insert(member_at, delta);
        *grown.get_or_insert(0) += delta;
    }
    for (name, file) in &here.files {
        if g.cancel.is_cancelled() {
            return Err(cancelled());
        }
        let file_name = format!("{shown}{name}");
        let Some(m) = members.get(name) else {
            g.report
                .refused
                .push((file_name, named_nothing(level.kind)));
            continue;
        };
        if std::fs::metadata(file)?.len() > MAX_MEMBER || m.len() > MAX_MEMBER {
            g.report
                .refused
                .push((file_name, "larger than 64 MiB".into()));
            continue;
        }
        let new = std::fs::read(file).with_context(|| file_name.clone())?;
        let (packed, now) = level.plain(m, room(g.cap, held), &file_name)?;
        let count_unchanged = |r: &mut FolderImport| {
            if top {
                r.unchanged += 1;
            } else {
                r.members_unchanged += 1;
            }
        };
        if here.folders.contains_key(name) {
            // derived from its members: judged above when they changed
            if new == now {
                // a member whose members change is not unchanged
                if !changed_below.contains(name) {
                    count_unchanged(&mut g.report);
                }
            } else if !changed_below.contains(name)
                && !g.report.refused.iter().any(|(n, _)| *n == file_name)
            {
                let inner = container::detect_whole(&now, Some(name), Some(level.kind))
                    .map_or("container", |(k, _)| k.name());
                g.report.refused.push((file_name, differs(name, inner)));
            }
        } else if new == now {
            count_unchanged(&mut g.report);
        } else if let Some(w) =
            container::member_wrap(level.padding, m.stated, &new).filter(|_| packed.is_none())
        {
            g.report.refused.push((
                file_name,
                format!(
                    "it would read as {}-packed; this {} is stored plain",
                    w.name(),
                    noun(level.kind)
                ),
            ));
        } else {
            g.report.changes.push(format!("{rel}{name}"));
            g.report.in_packs += usize::from(!top && level.kind == Kind::Pack);
            // a dry run records what a write would: the path, never the bytes
            g.writes
                .insert(format!("{at}{}{name}", address::JOIN), file.clone());
            *grown.get_or_insert(0) += new.len() as i64 - now.len() as i64;
        }
    }
    Ok(grown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool_archive::testing::{SubSpec, garc_bytes};

    const GARC: &str = "0000/romfs/a/0/0/1";

    #[test]
    fn a_packed_blz_member_is_read_in_one_walk() {
        use citrustool_archive::testing::{bg4_bytes, blz_bytes};
        let plain = b"folder member text, folder member text ".repeat(60);
        let bg4 = bg4_bytes(&[("a.bin", true, &blz_bytes(&plain))], 0, &[]);
        let mut level = Level::of(Kind::Bg4, &bg4).unwrap();
        let m = level.members[0].clone();
        let (walks, _) = citrustool_archive::wrap::decoded_so_far();
        let got = level.plain(&m, 1 << 20, "a.bin").unwrap();
        assert_eq!(got, (Some(Wrap::Blz), plain.clone()));
        assert_eq!(
            citrustool_archive::wrap::decoded_so_far().0 - walks,
            1,
            "one walk"
        );
        let err = level.plain(&m, 16, "a.bin").unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            format!(
                "a.bin: it unpacks to {} bytes, which exceeds the memory limit of 16 bytes left \
                 for the levels read at once",
                plain.len()
            )
        );
    }

    #[test]
    fn names_windows_cannot_hold_go_out_and_come_back() {
        use citrustool_archive::testing::sarc_bytes;
        for (name, disk) in [
            ("sound.", "sound%2E"),
            ("dir/a ", "dir/a%20"),
            ("dir./b", "dir%2E/b"),
            ("a:b?.bin", "a%3Ab%3F.bin"),
            ("con.bin", "%63on.bin"),
            ("COM1", "%43OM1"),
            ("com10.bin", "com10.bin"),
            ("100%25", "100%2525"),
            ("100% new.bin", "100% new.bin"),
            ("message/b.msbt", "message/b.msbt"),
        ] {
            assert_eq!(on_disk(name), disk);
        }
        let inner = sarc_bytes(false, 4, &[("x.", b"inner"), ("y", b"why")]);
        let members: Vec<(&str, &[u8])> = vec![
            ("sound.", b"one"),
            ("Same.bin", b"two"),
            ("same.bin", b"three"),
            ("sAme.bin", b"four"),
            ("Dir/a", b"five"),
            ("dir/a", b"six"),
            ("pack.", &inner),
            ("nul", b"seven"),
        ];
        let sarc = sarc_bytes(false, 4, &members);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("s.sarc"), &sarc).unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        let cancel = Cancel::default();
        let done = to_folder(root, "s.sarc", &folder, true, &cancel).unwrap();
        assert_eq!((done.files, done.members), (8, 2));
        // no two files are one on a system that does not tell capitals apart
        let found = found(&folder, true).unwrap();
        let lower: BTreeSet<String> = found.files.iter().map(|f| f.0.to_lowercase()).collect();
        assert_eq!(lower.len(), 8);
        assert!(folder.join("sound%2E").is_file());
        assert!(folder.join("pack%2E.members/x%2E").is_file());
        let all = |apply| from_folder(root, "s.sarc", &folder, apply, &cancel).unwrap();
        let same = all(false);
        assert_eq!(same.changes, Vec::<String>::new(), "{same:?}");
        assert_eq!(same.refused, [], "{same:?}");
        assert_eq!((same.unchanged, same.members_unchanged), (8, 2));
        // changes land on the members they are of
        std::fs::write(folder.join("sound%2E"), b"ONE!").unwrap();
        std::fs::write(folder.join("pack%2E.members/x%2E"), b"INNER").unwrap();
        let third = found
            .files
            .iter()
            .find(|f| f.0.ends_with("ame.bin") && f.0.contains('%'));
        std::fs::write(&third.unwrap().1, b"CASE").unwrap();
        let done = all(true);
        assert_eq!(done.refused, [], "{done:?}");
        assert_eq!(done.changes.len(), 3, "{done:?}");
        assert!(done.changes.contains(&"sound.".to_string()));
        assert!(done.changes.contains(&"pack.::x.".to_string()));
        assert_eq!(members::read(root, "s.sarc::sound.").unwrap(), b"ONE!");
        assert_eq!(members::read(root, "s.sarc::pack.::x.").unwrap(), b"INNER");
        assert_eq!(members::read(root, "s.sarc::Same.bin").unwrap(), b"two");
        assert_eq!(all(false).changes, Vec::<String>::new());
    }

    #[test]
    fn a_file_and_a_folder_of_one_name_in_other_letters_stay_apart() {
        use citrustool_archive::testing::sarc_bytes;
        let sarc = sarc_bytes(
            false,
            4,
            &[("A", b"one"), ("a/b", b"two"), ("a/C/d", b"three")],
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("s.sarc"), &sarc).unwrap();
        let names = Names::new(&Level::open(dir.path(), "s.sarc").unwrap().shown().0);
        assert_eq!(names.of("A"), "%41");
        assert_eq!((names.of("a/b"), names.of("a/C/d")), ("a/b", "a/C/d"));
        assert_eq!(names.segment("%41"), Some("A"));
        // as 0.0.1 wrote it on Linux
        assert_eq!(names.segment("A"), Some("A"));
        assert!(ends_as_members("p.Members") && !ends_as_members("members"));
    }

    #[test]
    fn a_folder_with_a_members_own_name_still_goes_back() {
        use citrustool_archive::testing::sarc_bytes;
        let sarc = sarc_bytes(false, 4, &[("a*b", b"one"), ("Dir/c", b"two")]);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("s.sarc"), &sarc).unwrap();
        let members = Level::open(root, "s.sarc").unwrap().shown().0;
        let names = Names::new(&members);
        // as an earlier version wrote it, and as Windows merges two folders
        assert_eq!(names.segment("a*b"), Some("a*b"));
        assert_eq!(names.segment("a%2Ab"), Some("a*b"));
        assert_eq!(names.segment("dir/C"), Some("Dir/c"));
        assert_eq!(names.segment("other"), None);
        // two files for one member: neither is taken silently
        let file = |n: &str| (n.to_string(), PathBuf::from(n));
        let mut two = Found {
            files: vec![file("a%2Ab"), file("a*b"), file("other")],
            folders: BTreeMap::new(),
        };
        two.by_segment(&names);
        let called: Vec<&str> = two.files.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(called, ["a*b", "a*b (a second one of a*b)", "other"]);
        assert_eq!(two.file("a*b"), Some(&PathBuf::from("a%2Ab")));
    }

    fn one(bytes: Vec<u8>) -> Vec<SubSpec> {
        vec![(0, bytes, 0)]
    }

    fn project() -> (tempfile::TempDir, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                one(b"first".to_vec()),
                one(citrustool_archive::lz11::compress(&[7u8; 300])),
                vec![(0, b"zero".to_vec(), 0), (2, b"two".to_vec(), 0)],
            ],
        );
        let full = dir.path().join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, &garc).unwrap();
        (dir, garc)
    }

    #[test]
    fn a_write_through_yaz0_reports_and_cancels() {
        use citrustool_archive::testing::sarc_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let szs = citrustool_archive::yaz0::compress(&sarc_bytes(false, 4, &[("a", b"aaaa")]));
        std::fs::write(root.join("s.szs"), &szs).unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        let cancel = Cancel::default();
        to_folder(root, "s.szs", &folder, false, &cancel).unwrap();
        std::fs::write(folder.join("a"), b"AAAA").unwrap();
        let heard = std::cell::Cell::new(0);
        let stop = |_: u64, _: u64| {
            heard.set(heard.get() + 1);
            false
        };
        let err = from_folder_with(root, "s.szs", &folder, true, &cancel, &stop).unwrap_err();
        assert!(crate::is_cancelled(&err), "{err:#}");
        assert!(heard.get() > 0, "the packing is reported");
        assert_eq!(std::fs::read(root.join("s.szs")).unwrap(), szs);
        // a Cancel while it packs stops it the same way
        cancel.cancel();
        let go = |_: u64, _: u64| true;
        assert!(from_folder_with(root, "s.szs", &folder, true, &cancel, &go).is_err());
        assert_eq!(std::fs::read(root.join("s.szs")).unwrap(), szs);
        let done = from_folder_with(root, "s.szs", &folder, true, &Cancel::default(), &go).unwrap();
        assert_eq!(done.written, 1);
    }

    /// Bytes BLZ cannot shrink.
    fn noise(n: usize) -> Vec<u8> {
        let mut x = 0x2545_f491u32;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect()
    }

    #[test]
    fn a_bg4_goes_out_and_back_and_says_what_is_stored_unpacked() {
        use citrustool_archive::testing::{bg4_bytes, blz_bytes, obt_bytes};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let text = b"some text, some more text ".repeat(20);
        let weak = obt_bytes(&[(0, b"in an obt")]);
        let bg4 = bg4_bytes(
            &[
                ("d/a.msbt", false, b"plain"),
                ("b.msbt", true, &blz_bytes(&text)),
                ("w.obt", false, &weak),
            ],
            1,
            &[],
        );
        std::fs::write(root.join("t.dat"), &bg4).unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        let cancel = Cancel::default();
        let done = to_folder(root, "t.dat", &folder, true, &cancel).unwrap();
        assert_eq!((done.files, done.members), (3, 1));
        assert_eq!(std::fs::read(folder.join("d/a.msbt")).unwrap(), b"plain");
        assert_eq!(std::fs::read(folder.join("b.msbt")).unwrap(), text);
        // the one-member raw OBT counts by its name
        let inner = folder.join(format!("w.obt{MEMBERS}/0"));
        assert_eq!(std::fs::read(inner).unwrap(), b"in an obt");
        let same = from_folder(root, "t.dat", &folder, false, &cancel).unwrap();
        assert!(
            same.changes.is_empty() && same.refused.is_empty(),
            "{same:?}"
        );
        // data BLZ cannot shrink goes in stored plain, and the report says so
        std::fs::write(folder.join("b.msbt"), noise(400)).unwrap();
        std::fs::write(folder.join("d/a.msbt"), b"PLAIN").unwrap();
        let done = from_folder(root, "t.dat", &folder, true, &cancel).unwrap();
        assert_eq!(done.changes, ["b.msbt", "d/a.msbt"]);
        assert_eq!(done.stored_unpacked, ["b.msbt"]);
        let read = |m: &str| members::read(root, &format!("t.dat::{m}")).unwrap();
        assert_eq!(read("b.msbt"), noise(400));
        assert_eq!(read("d/a.msbt"), b"PLAIN");
    }

    #[test]
    fn the_stored_unpacked_note_opens_a_packed_top_no_more_per_member() {
        use citrustool_archive::testing::{bg4_bytes, blz_bytes};
        use citrustool_archive::wrap;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let names: Vec<String> = (0..20).map(|i| format!("m{i}.msbt")).collect();
        let body = b"text text text text ".repeat(50);
        let specs: Vec<(&str, bool, &[u8])> = names
            .iter()
            .map(|n| (n.as_str(), false, &body[..]))
            .collect();
        // a whole-file BLZ BG4: every open of the top unpacks it whole
        std::fs::write(root.join("t.dat"), blz_bytes(&bg4_bytes(&specs, 0, &[]))).unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        let cancel = Cancel::default();
        to_folder(root, "t.dat", &folder, true, &cancel).unwrap();
        for n in &names {
            std::fs::write(folder.join(n), b"new new new new new new new new").unwrap();
        }
        let (before, _) = wrap::unpacked_so_far();
        let done = from_folder(root, "t.dat", &folder, true, &cancel).unwrap();
        let (after, _) = wrap::unpacked_so_far();
        assert_eq!(done.written, 20);
        // the import's own open and the write's: none per member for the note
        assert!(after - before <= 4, "{} unpacks", after - before);
    }

    #[test]
    fn a_folder_goes_out_and_back_with_a_dry_run() {
        let (dir, garc) = project();
        let root = dir.path();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("entries");
        let cancel = Cancel::default();
        assert_eq!(
            to_folder(root, GARC, &folder, false, &cancel)
                .unwrap()
                .files,
            4
        );
        assert_eq!(std::fs::read(folder.join("0001")).unwrap(), [7u8; 300]);
        assert_eq!(std::fs::read(folder.join("0002.1")).unwrap(), b"two");
        // unchanged: nothing would change
        let dry = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert_eq!((dry.changes.len(), dry.unchanged), (0, 4));
        std::fs::write(folder.join("0000"), b"FIRST, longer").unwrap();
        std::fs::write(folder.join("0001"), [8u8; 300]).unwrap();
        std::fs::write(folder.join("0002.1"), b"TWO").unwrap();
        std::fs::write(folder.join("9999"), b"stray").unwrap();
        let dry = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert_eq!(dry.changes, ["0000", "0001", "0002.1"]);
        assert_eq!(dry.refused.len(), 1);
        assert_eq!(
            std::fs::read(root.join(GARC)).unwrap(),
            garc,
            "a dry run writes nothing"
        );
        // a refused file stops the write
        let held = from_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert_eq!(held.written, 0);
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), garc);
        std::fs::remove_file(folder.join("9999")).unwrap();
        let done = from_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert_eq!(done.written, 3);
        let addr = |n: &str| format!("{GARC}::{n}");
        let read = |n: &str| citrustool_archive::members::read(root, &addr(n)).unwrap();
        assert_eq!(read("0000"), b"FIRST, longer");
        assert_eq!(read("0001"), [8u8; 300]);
        assert_eq!(read("0002.1"), b"TWO");
        assert_eq!(read("0002"), b"zero");
        let again = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert!(again.changes.is_empty());
    }

    #[test]
    fn pack_members_go_out_and_back_through_their_folder() {
        use citrustool_archive::testing::pack_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pack = pack_bytes(b"PC", 4, &[b"aaaa", b"bbbb"]);
        let full = root.join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, garc_bytes(0x0400, 4, &[one(pack)])).unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        let cancel = Cancel::default();
        let done = to_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert_eq!((done.files, done.members), (1, 2));
        std::fs::write(folder.join("0000.members/1"), b"BBBB").unwrap();
        let dry = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert_eq!(dry.changes, ["0000::1"]);
        let done = from_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert_eq!(done.written, 1);
        // the folder follows the archive, so a second import changes nothing
        let again = from_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert!(again.changes.is_empty() && again.refused.is_empty());
        let read = |n: &str| citrustool_archive::members::read(root, &format!("{GARC}::{n}"));
        assert_eq!(read("0000::1").unwrap(), b"BBBB");
        assert_eq!(read("0000::0").unwrap(), b"aaaa");
        // a differing entry file beside a changed members folder is refused
        std::fs::write(folder.join("0000.members/0"), b"AAAA").unwrap();
        std::fs::write(folder.join("0000"), b"other").unwrap();
        let held = from_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert_eq!((held.refused.len(), held.written), (1, 0));
    }

    #[cfg(unix)]
    #[test]
    fn the_entry_file_is_refreshed_only_after_a_write_and_never_through_a_link() {
        use citrustool_archive::testing::pack_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let full = root.join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(
            &full,
            garc_bytes(0x0400, 4, &[one(pack_bytes(b"PC", 4, &[b"aaaa", b"bbbb"]))]),
        )
        .unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        let cancel = Cancel::default();
        to_folder(root, GARC, &folder, true, &cancel).unwrap();
        // a dry run refreshes nothing
        std::fs::write(folder.join("0000.members/1"), b"BBBB").unwrap();
        let dry = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert_eq!(
            (dry.refreshed, dry.members_unchanged, dry.unchanged),
            (0, 1, 0)
        );
        // the entry file is a link: it is left alone and the failure is said
        let kept = out.path().join("kept");
        std::fs::rename(folder.join("0000"), &kept).unwrap();
        std::os::unix::fs::symlink(&kept, folder.join("0000")).unwrap();
        let before = std::fs::read(&kept).unwrap();
        let done = from_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert_eq!(
            (done.written, done.refreshed, done.refresh_failed.len()),
            (1, 0, 1)
        );
        assert_eq!(std::fs::read(&kept).unwrap(), before);
    }

    #[test]
    fn a_dry_run_holds_no_member_bytes_and_an_apply_reads_the_folder_then() {
        use citrustool_archive::testing::pack_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let full = root.join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(
            &full,
            garc_bytes(0x0400, 4, &[one(pack_bytes(b"PC", 4, &[b"aaaa", b"bbbb"]))]),
        )
        .unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        let cancel = Cancel::default();
        to_folder(root, GARC, &folder, true, &cancel).unwrap();
        std::fs::write(folder.join("0000.members/1"), b"BBBB").unwrap();
        let dry = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert_eq!(
            (dry.changes.as_slice(), dry.written),
            (&["0000::1".to_string()][..], 0)
        );
        // what the dry run saw is not what is written: the folder is read again at the apply
        std::fs::write(folder.join("0000.members/1"), b"CCCC").unwrap();
        from_folder(root, GARC, &folder, true, &cancel).unwrap();
        let read = citrustool_archive::members::read(root, &format!("{GARC}::0000::1"));
        assert_eq!(read.unwrap(), b"CCCC");
    }

    #[cfg(unix)]
    #[test]
    fn a_garc_behind_a_linked_folder_out_of_the_project_is_refused() {
        let (dir, garc) = project();
        let root = dir.path();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("entries");
        to_folder(root, GARC, &folder, false, &Cancel::default()).unwrap();
        std::fs::write(folder.join("0000"), b"changed").unwrap();
        // the archive's folder moved out of the project, a link left in its place
        let elsewhere = tempfile::tempdir().unwrap();
        let moved = elsewhere.path().join("0");
        std::fs::rename(root.join("0000/romfs/a/0/0"), &moved).unwrap();
        std::os::unix::fs::symlink(&moved, root.join("0000/romfs/a/0/0")).unwrap();
        let err = from_folder(root, GARC, &folder, true, &Cancel::default()).unwrap_err();
        assert!(
            format!("{err:#}").contains("outside the project"),
            "{err:#}"
        );
        assert!(
            to_folder(
                root,
                GARC,
                &out.path().join("again"),
                false,
                &Cancel::default()
            )
            .is_err()
        );
        assert_eq!(std::fs::read(moved.join("1")).unwrap(), garc);
    }

    #[test]
    fn a_members_folder_beside_a_large_entry_is_refused_unread() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let big = vec![0u8; (MAX_MEMBER + 1) as usize];
        let full = root.join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, garc_bytes(0x0400, 4, &[one(big)])).unwrap();
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("0000.members")).unwrap();
        std::fs::write(folder.path().join("0000.members/0"), b"x").unwrap();
        let dry = from_folder(root, GARC, folder.path(), false, &Cancel::default()).unwrap();
        assert_eq!(
            dry.refused,
            [("0000.members".to_string(), "larger than 64 MiB".to_string())]
        );
    }

    #[test]
    fn members_that_would_make_the_pack_too_large_are_refused() {
        use citrustool_archive::testing::pack_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let full = root.join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(
            &full,
            garc_bytes(0x0400, 4, &[one(pack_bytes(b"PC", 4, &[b"aaaa", b"bbbb"]))]),
        )
        .unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        to_folder(root, GARC, &folder, true, &Cancel::default()).unwrap();
        let big = vec![1u8; 40 << 20];
        std::fs::write(folder.join("0000.members/0"), &big).unwrap();
        std::fs::write(folder.join("0000.members/1"), &big).unwrap();
        let before = std::fs::read(&full).unwrap();
        let done = from_folder(root, GARC, &folder, true, &Cancel::default()).unwrap();
        assert_eq!(done.written, 0);
        assert!(
            done.refused
                .iter()
                .any(|(n, why)| n == "0000.members" && why.contains("64 MiB")),
            "{:?}",
            done.refused
        );
        assert_eq!(std::fs::read(&full).unwrap(), before);
    }

    #[test]
    fn to_folder_wants_an_empty_folder_outside_the_project() {
        let (dir, _) = project();
        let root = dir.path();
        let cancel = Cancel::default();
        assert!(to_folder(root, GARC, &root.join("out"), false, &cancel).is_err());
        assert!(!root.join("out").exists());
        // nothing is made on the way to a refused place
        assert!(to_folder(root, GARC, &root.join("a/b/out"), false, &cancel).is_err());
        assert!(!root.join("a").exists());
        let out = tempfile::tempdir().unwrap();
        std::fs::write(out.path().join("x"), b"x").unwrap();
        assert!(to_folder(root, GARC, out.path(), false, &cancel).is_err());
        assert!(to_folder(root, "0000/romfs/../x", out.path(), false, &cancel).is_err());
        let stopped = Cancel::default();
        stopped.cancel();
        let err = to_folder(root, GARC, &out.path().join("new"), false, &stopped).unwrap_err();
        assert!(crate::is_cancelled(&err));
    }

    #[test]
    fn member_names_that_leave_the_folder_are_refused_before_anything_is_written() {
        use citrustool_archive::testing::sarc_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let out = tempfile::tempdir().unwrap();
        let cancel = Cancel::default();
        for (i, names) in [
            &["../evil", "ok"][..],
            &["a/./b"],
            &["a", "a/b"],
            &["x.members"],
            &[".hidden"],
        ]
        .iter()
        .enumerate()
        {
            let files: Vec<(&str, &[u8])> = names.iter().map(|n| (*n, &b"data"[..])).collect();
            let file = format!("s{i}.sarc");
            std::fs::write(root.join(&file), sarc_bytes(false, 4, &files)).unwrap();
            let to = out.path().join(format!("o{i}"));
            let err = to_folder(root, &file, &to, true, &cancel).unwrap_err();
            assert!(format!("{err:#}").contains("member"), "{names:?}: {err:#}");
            assert!(!to.exists(), "{names:?}: nothing made");
        }
        assert!(!out.path().join("evil").exists());
        // a nested container's names are checked as well, before its folder is written
        let inner = sarc_bytes(false, 4, &[("../up", b"x")]);
        let outer = sarc_bytes(false, 4, &[("in.sarc", &inner)]);
        std::fs::write(root.join("n.sarc"), outer).unwrap();
        let to = out.path().join("n");
        assert!(to_folder(root, "n.sarc", &to, true, &cancel).is_err());
        assert!(!out.path().join("up").exists());
        assert!(!to.exists(), "what the refused call wrote is gone again");
    }

    #[test]
    fn a_plain_bg4_top_grows_past_64_mib_from_a_folder() {
        use citrustool_archive::testing::bg4_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let big = vec![1u8; 40 << 20];
        let top = bg4_bytes(
            &[
                ("a.msbt", false, b"text"),
                ("b.bin", false, &big),
                ("c.bin", false, &big),
            ],
            0,
            &[],
        );
        drop(big);
        std::fs::write(root.join("big.dat"), &top).unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        let cancel = Cancel::default();
        to_folder(root, "big.dat", &folder, true, &cancel).unwrap();
        std::fs::write(folder.join("a.msbt"), b"longer text").unwrap();
        let done = from_folder(root, "big.dat", &folder, true, &cancel).unwrap();
        assert!(done.refused.is_empty(), "{:?}", done.refused);
        assert_eq!(done.written, 1);
        assert_eq!(
            members::read(root, "big.dat::a.msbt").unwrap(),
            b"longer text"
        );
        // packed whole, the top is rebuilt in memory and keeps the limit
        let small = bg4_bytes(&[("a.msbt", false, &[b'x'; 4000])], 0, &[]);
        let packed = citrustool_archive::testing::blz_bytes(&small);
        std::fs::write(root.join("p.dat"), packed).unwrap();
        let level = Level::open(root, "p.dat").unwrap();
        assert!(!level.streamed, "a packed top is rebuilt in memory");
        let level = Level::open(root, "big.dat").unwrap();
        assert!(level.streamed);
    }

    #[test]
    fn a_farc_top_grows_past_64_mib_from_a_folder() {
        use citrustool_archive::testing::farc_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let big = vec![1u8; 40 << 20];
        let top = farc_bytes(
            4,
            false,
            &[("a.msbt", b"text"), ("b.bin", &big), ("c.bin", &big)],
        );
        drop(big);
        std::fs::write(root.join("big.bin"), &top).unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        let cancel = Cancel::default();
        to_folder(root, "big.bin", &folder, true, &cancel).unwrap();
        std::fs::write(folder.join("a.msbt"), b"longer text").unwrap();
        let done = from_folder(root, "big.bin", &folder, true, &cancel).unwrap();
        assert!(done.refused.is_empty(), "{:?}", done.refused);
        assert_eq!(done.written, 1);
        assert_eq!(
            members::read(root, "big.bin::a.msbt").unwrap(),
            b"longer text"
        );
        let now = std::fs::read(root.join("big.bin")).unwrap();
        let (_, before) = container_members(&top);
        let (_, after) = container_members(&now);
        for k in [1, 2] {
            let (o, n) = (&before[k], &after[k]);
            assert_eq!(
                now[n.start as usize..n.end as usize],
                top[o.start as usize..o.end as usize],
                "member {k} kept"
            );
        }
        assert!(Level::open(root, "big.bin").unwrap().streamed);
    }

    /// The kind and member ranges of the container `b`.
    fn container_members(b: &[u8]) -> (Kind, Vec<std::ops::Range<u64>>) {
        let len = b.len() as u64;
        let kind = citrustool_archive::container::detect(b, len).unwrap();
        let m =
            citrustool_archive::container::list(kind, &mut std::io::Cursor::new(b), len).unwrap();
        (kind, m.into_iter().map(|m| m.range).collect())
    }

    /// The GARC of `entries` at [`GARC`] in a new project.
    fn garc_project(entries: &[Vec<SubSpec>]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let full = dir.path().join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, garc_bytes(0x0400, 4, entries)).unwrap();
        dir
    }

    #[test]
    fn a_dry_run_judges_as_the_write_does() {
        use citrustool_archive::testing::pack_bytes;
        let cancel = Cancel::default();
        // a pack growing past 64 MiB through its members is refused in the dry run too
        let dir = garc_project(&[one(pack_bytes(b"PC", 4, &[b"aaaa", b"bbbb"]))]);
        let root = dir.path();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        to_folder(root, GARC, &folder, true, &cancel).unwrap();
        let big = vec![1u8; 40 << 20];
        std::fs::write(folder.join("0000.members/0"), &big).unwrap();
        std::fs::write(folder.join("0000.members/1"), &big).unwrap();
        let dry = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert!(
            dry.refused
                .iter()
                .any(|(n, why)| n == "0000.members" && why.contains("64 MiB")),
            "{:?}",
            dry.refused
        );
        // a member file beside its folder that holds what the members make is taken by both,
        // also when the change is a level further down
        use citrustool_archive::testing::sarc_bytes;
        let sarc = sarc_bytes(false, 4, &[("x.bin", b"xxxx")]);
        let pack = pack_bytes(b"PC", 4, &[&sarc, b"bbbb"]);
        let dir = garc_project(&[one(pack)]);
        let root = dir.path();
        let folder = out.path().join("g");
        to_folder(root, GARC, &folder, true, &cancel).unwrap();
        std::fs::write(folder.join("0000.members/0.members/x.bin"), b"XXXX").unwrap();
        // what a write would leave in the folder, here without writing
        let rebuilt_sarc = sarc_bytes(false, 4, &[("x.bin", b"XXXX")]);
        let rebuilt = pack_bytes(b"PC", 4, &[&rebuilt_sarc, b"bbbb"]);
        std::fs::write(folder.join("0000.members/0"), &rebuilt_sarc).unwrap();
        std::fs::write(folder.join("0000"), &rebuilt).unwrap();
        let dry = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert!(dry.refused.is_empty(), "{:?}", dry.refused);
        assert_eq!(dry.changes, ["0000::0::x.bin"]);
        let done = from_folder(root, GARC, &folder, true, &cancel).unwrap();
        assert!(done.refused.is_empty() && done.written == 1, "{done:?}");
    }

    #[test]
    fn refusals_name_their_container() {
        use citrustool_archive::testing::sarc_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("s.sarc"), sarc_bytes(false, 4, &[("a", b"aaaa")])).unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("f");
        let cancel = Cancel::default();
        to_folder(root, "s.sarc", &folder, true, &cancel).unwrap();
        std::fs::write(folder.join("stray"), b"x").unwrap();
        std::fs::create_dir(folder.join("a.members")).unwrap();
        let dry = from_folder(root, "s.sarc", &folder, false, &cancel).unwrap();
        assert_eq!(
            dry.refused,
            [
                (
                    "a.members".to_string(),
                    "this member holds no container".to_string()
                ),
                (
                    "stray".to_string(),
                    "no member of the SARC has this name".to_string()
                ),
            ]
        );
    }

    #[test]
    fn members_that_overlap_write_no_more_than_the_limit() {
        use citrustool_archive::testing::sarc_bytes;
        let cancel = Cancel::default();
        let mut inner = sarc_bytes(false, 4, &[("a", &[1u8; 1000]), ("b", &[2u8; 1000])]);
        // the second node names the first one's data
        let node = 0x20;
        let first: [u8; 8] = inner[node + 8..node + 16].try_into().unwrap();
        inner[node + 16 + 8..node + 16 + 16].copy_from_slice(&first);
        let outer = sarc_bytes(false, 4, &[("in.sarc", &inner)]);
        let dir = tempfile::tempdir().unwrap();
        let file = "0000/romfs/o.sarc".to_string();
        std::fs::create_dir_all(dir.path().join("0000/romfs")).unwrap();
        std::fs::write(dir.path().join(&file), &outer).unwrap();
        let root = dir.path();
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("x");
        let err = write_folder(root, &file, &to, true, &cancel, Some(root), HELD, 500).unwrap_err();
        assert!(format!("{err:#}").contains("overlap"), "{err:#}");
        assert!(!to.exists());
        let to = out.path().join("y");
        write_folder(root, &file, &to, true, &cancel, Some(root), HELD, 1000).unwrap();
    }

    #[test]
    fn nested_bombs_stop_at_what_the_levels_may_hold() {
        use citrustool_archive::lz11;
        use citrustool_archive::testing::sarc_bytes;
        let cancel = Cancel::default();
        let inner = sarc_bytes(false, 4, &[("b", &[7u8; 4000])]);
        let mid = sarc_bytes(false, 4, &[("a", &lz11::compress(&inner))]);
        let dir = garc_project(&[one(lz11::compress(&mid))]);
        let root = dir.path();
        let out = tempfile::tempdir().unwrap();
        // the levels fit the cap with the top entry, not with the one below it
        let cap = mid.len() as u64 + 100;
        let to = out.path().join("x");
        let err =
            write_folder(root, GARC, &to, true, &cancel, Some(root), cap, OVERLAP).unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains(&format!("{GARC}::0000::a")), "{text}");
        assert!(text.contains("exceeds the memory limit"), "{text}");
        assert!(!to.exists(), "nothing left of it");
        // a folder made with room to spare is refused the same way on the way back
        let folder = out.path().join("f");
        to_folder(root, GARC, &folder, true, &cancel).unwrap();
        std::fs::write(folder.join("0000.members/a.members/b"), [8u8; 4000]).unwrap();
        let err = import_within(
            root,
            GARC,
            &folder,
            false,
            &cancel,
            Writing {
                keep: Keep::Original,
                progress: &wrap::no_progress,
            },
            cap,
        )
        .unwrap_err();
        let text = format!("{err:#}");
        assert!(text.starts_with("0000.members/a:"), "{text}");
        assert!(text.contains("exceeds the memory limit"), "{text}");
        // a member file beside its folder larger than may be read is refused unread
        let dir = garc_project(&[one(lz11::compress(&mid))]);
        let root = dir.path();
        let folder = out.path().join("g");
        to_folder(root, GARC, &folder, true, &cancel).unwrap();
        std::fs::write(folder.join("0000.members/a.members/b"), [8u8; 4000]).unwrap();
        let file = std::fs::File::create(folder.join("0000")).unwrap();
        file.set_len(MAX_MEMBER + 1).unwrap();
        let dry = from_folder(root, GARC, &folder, false, &cancel).unwrap();
        assert!(
            dry.refused
                .iter()
                .any(|(n, why)| n == "0000" && why.contains("differs")),
            "{:?}",
            dry.refused
        );
    }

    #[test]
    fn members_no_address_names_are_counted_and_a_member_that_does_not_list_is_a_file() {
        use citrustool_archive::testing::sarc_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // a SARC whose tables point past its end: it looks like one, it does not list
        let mut broken = sarc_bytes(false, 4, &[("z", b"zzzz")]);
        broken[0x0C..0x10].copy_from_slice(&0x7FFF_FFF0u32.to_le_bytes());
        assert!(container::detect(&broken, broken.len() as u64).is_some());
        let sarc = sarc_bytes(
            false,
            4,
            &[("a::b", b"aaaa"), ("c", b"cccc"), ("d", &broken)],
        );
        std::fs::write(root.join("s.sarc"), sarc).unwrap();
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("x");
        let done = to_folder(root, "s.sarc", &to, true, &Cancel::default()).unwrap();
        assert_eq!((done.files, done.hidden), (2, 1));
        assert_eq!(std::fs::read(to.join("d")).unwrap(), broken);
        assert!(!to.join("d.members").exists());
    }
}
