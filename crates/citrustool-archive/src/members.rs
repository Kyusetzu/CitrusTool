//! Files inside a project's containers, read and written by their address: the top file's path
//! and one `::` segment per container level (`0000/romfs/a/0/8/0::0012`, `…::0012.1`,
//! `…::0012::3`, `…::0012::3::message/b.msbt`), up to [`container::MAX_DEPTH`] levels.
//!
//! A member reads as plain bytes: at every level the member is unpacked if it is LZ10- or
//! LZ11-packed (judged with the strict [`wrap::detect`] over its whole stored bytes), and the
//! container found in it is asked for the next segment. A pack member is its range of the pack,
//! trailing padding included. A write rebuilds bottom-up: each container takes its new member, is
//! packed again if it was, and becomes the new member of the container above; the top file is
//! written into a file beside it (a GARC streamed, never loaded whole), which then takes its
//! place. The first change of any member at any depth keeps the whole top file once under the
//! caller's originals folder; a restore takes the member from there and drops the kept file once
//! the file equals it again.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::ArchiveError;
use crate::address::{self, Address};
use crate::container::{self, Kind, Member, Stated};
use crate::garc::{self, Garc};
use crate::nested::{self, Bounds, Budget, Edit, Level, Written};
use crate::pack::pack;
use crate::wrap::{self, Wrap};
use crate::{bg4, bundle2d, camelot, cpk, farc, gfmodel, lh, lz10, lz11, lzchain, obt};

const WHAT: &str = "archive member";
/// Where the first change of a GARC through its members keeps the archive, project-relative:
/// one place for every tool, so an archive is kept once, as unpacked, whoever changes it.
pub const ORIGINALS: &str = ".citrus/archive/original";
/// Where the kind cache of archives lives, project-relative (kept by the front end).
pub const KINDS: &str = ".citrus/archive-kinds";
pub use crate::walk_cache::WALKS;
use crate::walk_cache::{SHORT_TAIL, Unpacked, WalkCache, short_len};

/// The archive state a kind cache text was made for: its `size`, `modified` (seconds) and
/// `nanos` lines, as the front end writes them.
pub fn cache_key(text: &str) -> Option<(u64, u64, u32)> {
    let field = |name: &str| {
        text.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == name).then(|| value.trim().to_string())
        })
    };
    Some((
        field("size")?.parse().ok()?,
        field("modified")?.parse().ok()?,
        field("nanos")?.parse().ok()?,
    ))
}

/// The size and modified time of `path`, as a kind cache keys an archive.
pub(crate) fn file_key(path: &Path) -> Option<(u64, u64, u32)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    Some((meta.len(), modified.as_secs(), modified.subsec_nanos()))
}

/// Before a write of the archive `file`: a kind cache made for another state of it (another
/// program changed it since) is dropped, so the next read of its kinds reads every entry. Its
/// walk cache goes whatever its state: a write of the same size within one tick of the clock
/// would leave its key as it was, and a walk would show the members as they were.
fn drop_stale_kinds(root: &Path, file: &str) {
    if let Ok(walks) = safe_under(root, WALKS, &format!("{file}.walk")) {
        let _ = std::fs::remove_file(walks);
    }
    let Ok(cache) = safe_under(root, KINDS, &format!("{file}.toml")) else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(&cache) else {
        return;
    };
    if cache_key(&text) != file_key(&root.join(file)) {
        let _ = std::fs::remove_file(&cache);
    }
}

/// The largest member read or written (stored or unpacked), as the tools read files.
pub const MAX_MEMBER: u64 = 64 << 20;

fn refuse(why: impl Into<String>) -> ArchiveError {
    ArchiveError::format(WHAT, why)
}

/// The address of `path` in the older two-level form ([`address::parse`]) when it names a member
/// of a GARC under `root` (see [`is_member`]).
pub fn address_of(root: &Path, path: &str) -> Option<Address> {
    let a = address::parse(path)?;
    is_member(root, path).then_some(a)
}

/// Whether `path` names a member, at any depth, of a container under `root`: it has at least
/// one segment and its top file starts as a container, plain or packed (a GARC, a pack, a SARC,
/// a NARC or a DARC, as [`container::detect`] tells them; a packed one unpacked only as far as
/// its head). Whether the member itself is there is for the read to tell.
pub fn is_member(root: &Path, path: &str) -> bool {
    let Some(p) = address::split(path).filter(|p| !p.segments.is_empty()) else {
        return false;
    };
    checked(root, &p.file).is_ok_and(|full| starts_as_container(&full))
}

/// `root/file`, refused when `file` is not a plain relative path or the file is a link.
fn plain_path(root: &Path, file: &str) -> Result<PathBuf, ArchiveError> {
    if file.contains('\\')
        || file.starts_with('/')
        || file
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return Err(refuse(format!("{file} is no path inside the project")));
    }
    let full = root.join(file);
    if std::fs::symlink_metadata(&full).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(refuse(format!("{file} is a link")));
    }
    Ok(full)
}

/// Whether the nearest part of `path` that exists lies, once every link is followed, inside
/// `root`: a file not made yet is judged by the folders above it.
fn lies_inside(root: &Path, path: &Path) -> bool {
    let Some(existing) = path.ancestors().find(|a| a.exists()) else {
        return false;
    };
    match (std::fs::canonicalize(existing), std::fs::canonicalize(root)) {
        (Ok(real), Ok(base)) => real.starts_with(base),
        _ => false,
    }
}

/// `root/file` for a GARC of the project at `root`, refused unless `file` is a plain relative
/// path, the file is no link and no folder on the way leads out of the project (a linked
/// folder somewhere else). Every read and write of an archive through its members goes
/// through this check, as the hex editor's does.
pub fn inside(root: &Path, file: &str) -> Result<PathBuf, ArchiveError> {
    let full = plain_path(root, file)?;
    if !lies_inside(root, &full) {
        return Err(refuse(format!("{file} lies outside the project")));
    }
    Ok(full)
}

fn checked(root: &Path, file: &str) -> Result<PathBuf, ArchiveError> {
    inside(root, file)
}

/// Where the archive `file` is kept under [`ORIGINALS`] (see [`safe_under`]).
fn kept(root: &Path, file: &str) -> Result<PathBuf, ArchiveError> {
    safe_under(root, ORIGINALS, file)
}

/// `root/base/file`, refused unless it stays inside the project: no link on the way that leads
/// out of it or nowhere (a dangling one), the nearest part that exists deciding where it leads.
pub(crate) fn safe_under(root: &Path, base: &str, file: &str) -> Result<PathBuf, ArchiveError> {
    let path = plain_path(&root.join(base), file)?;
    let outside = || {
        refuse(format!(
            "the original of {file} would be kept outside the project"
        ))
    };
    for part in path.ancestors().take_while(|a| *a != root) {
        let link = std::fs::symlink_metadata(part).is_ok_and(|m| m.file_type().is_symlink());
        if link && std::fs::metadata(part).is_err() {
            return Err(outside());
        }
    }
    if !lies_inside(root, &path) {
        return Err(outside());
    }
    Ok(path)
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static ORIGINAL_LOOKUPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How often this thread has looked through `.citrus` for the tools' original folders
/// ([`tool_originals`]): the tests' counting hook.
#[cfg(any(test, feature = "test-support"))]
pub fn original_lookups_so_far() -> u64 {
    ORIGINAL_LOOKUPS.with(std::cell::Cell::get)
}

/// The most kept originals [`kept_files`] lists; past that it lists none.
const MAX_KEPT: usize = 1 << 20;

/// The most folders [`kept_files`] reads; past that it lists none.
const MAX_KEPT_DIRS: usize = 1 << 16;

/// Every project path some original is kept for: the files below [`ORIGINALS`] and each
/// tool's folder ([`tool_originals`]), links followed as [`safe_under`] follows them, by their
/// paths there. A listing asks which of its files changed with this, once, and looks at the
/// originals of only the files named here. None when a folder cannot be read, goes deeper than
/// 32 levels, is reached twice (by links), or when there are more than [`MAX_KEPT_DIRS`]
/// folders or [`MAX_KEPT`] files: then each file is asked on its own.
pub fn kept_files(root: &Path) -> Option<std::collections::HashSet<String>> {
    let mut out = std::collections::HashSet::new();
    let mut seen = std::collections::HashSet::new();
    let mut bases = tool_originals(root);
    bases.push(ORIGINALS.to_string());
    for base in bases {
        let top = root.join(&base);
        if !top.exists() {
            continue;
        }
        let mut stack = vec![(top, String::new(), 0usize)];
        while let Some((dir, prefix, depth)) = stack.pop() {
            // a folder reached again is a link graph no unpack makes (and may be exponential)
            if depth > 32 || seen.len() >= MAX_KEPT_DIRS || !seen.insert(folder_id(&dir)?) {
                return None;
            }
            for entry in std::fs::read_dir(&dir).ok()? {
                let entry = entry.ok()?;
                let name = entry.file_name().to_str()?.to_string();
                let rel = if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                };
                let Ok(meta) = std::fs::metadata(entry.path()) else {
                    continue;
                };
                if meta.is_dir() {
                    stack.push((entry.path(), rel, depth + 1));
                } else if meta.is_file() {
                    out.insert(rel);
                    if out.len() > MAX_KEPT {
                        return None;
                    }
                }
            }
        }
    }
    Some(out)
}

/// What tells the folder at `path` from every other: its device and inode (its full path
/// without links elsewhere).
fn folder_id(path: &Path) -> Option<(u64, u64, PathBuf)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.dev(), meta.ino(), PathBuf::new()))
    }
    #[cfg(not(unix))]
    Some((0, 0, std::fs::canonicalize(path).ok()?))
}

/// The folders (project-relative) where the tools keep their originals of whole files:
/// `.citrus/<tool>/original`, the shared one of [`ORIGINALS`] aside.
pub fn tool_originals(root: &Path) -> Vec<String> {
    #[cfg(any(test, feature = "test-support"))]
    ORIGINAL_LOOKUPS.with(|n| n.set(n.get() + 1));
    let Ok(entries) = std::fs::read_dir(root.join(".citrus")) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| format!(".citrus/{}/original", e.file_name().to_string_lossy()))
        .filter(|base| base != ORIGINALS && root.join(base).is_dir())
        .collect();
    out.sort();
    out
}

/// The one original kept of the file `file`: the archive's from member changes ([`ORIGINALS`]),
/// else a tool's whole-file backup in one of `tool_backups` (project-relative folders). A GARC has
/// at most one, the first made: a member write keeps none while a tool's backup exists, and a
/// tool's whole-file save should keep none while this finds one.
pub fn original_of(
    root: &Path,
    file: &str,
    tool_backups: &[&str],
) -> Result<Option<PathBuf>, ArchiveError> {
    for base in std::iter::once(ORIGINALS).chain(tool_backups.iter().copied()) {
        let path = safe_under(root, base, file)?;
        if path.is_file() {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// The one original kept of the top file `file`, wherever it is kept: [`original_of`] over
/// [`ORIGINALS`] and every tool's folder ([`tool_originals`]). A tool that keeps a whole-file
/// backup of its own asks this first, so a file changed by several tools is kept once.
pub fn first_original(root: &Path, file: &str) -> Result<Option<PathBuf>, ArchiveError> {
    let tools = tool_originals(root);
    let tools: Vec<&str> = tools.iter().map(String::as_str).collect();
    original_of(root, file, &tools)
}

/// The original of the file `file` a tool keeps as a whole-file backup (in one of
/// [`tool_originals`], not under [`ORIGINALS`]): the one a second tool falls back to when it
/// keeps none of its own.
pub fn tool_original(root: &Path, file: &str) -> Result<Option<PathBuf>, ArchiveError> {
    for base in tool_originals(root) {
        let path = safe_under(root, &base, file)?;
        if path.is_file() {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// Puts the kept file `backup` (an original of the top file `file`, at `<base>/<file>` under
/// `root`) back in the file's place, moved, not read, as [`restore_archive`] does: a kind cache
/// made for another state of the file is dropped first, and the folders it leaves empty go.
pub fn put_back(root: &Path, file: &str, backup: &Path) -> Result<(), ArchiveError> {
    let full = checked(root, file)?;
    drop_stale_kinds(root, file);
    std::fs::rename(backup, &full)?;
    prune(root, backup, file);
    Ok(())
}

/// The top file and segments of a member address, refused beyond [`container::MAX_DEPTH`]
/// levels before anything is read.
fn member_path(address: &str) -> Result<address::Path, ArchiveError> {
    let p = address::split(address)
        .filter(|p| !p.segments.is_empty())
        .ok_or_else(|| refuse(format!("{address} is no member address")))?;
    if p.segments.len() > container::MAX_DEPTH {
        return Err(refuse(format!(
            "{address} is nested deeper than {} levels",
            container::MAX_DEPTH
        )));
    }
    Ok(p)
}

fn open(full: &Path) -> Result<(BufReader<File>, Garc), ArchiveError> {
    let mut r = BufReader::new(File::open(full)?);
    let g = garc::read_tables(&mut r)?;
    Ok((r, g))
}

/// Stored bytes as plain ones, and how they were packed.
/// One walk for BLZ, nothing copied for plain bytes; at most [`MAX_MEMBER`], as every codec
/// unpacks.
fn unpack(stored: Vec<u8>) -> Result<(Vec<u8>, Option<Wrap>), ArchiveError> {
    container::plain_member(0, Stated::Unsaid, stored, MAX_MEMBER).map(|(w, plain)| (plain, w))
}

/// What a top file is read from: the file itself, or its unpacked bytes.
enum Source {
    File(BufReader<File>),
    Bytes(Cursor<Shared>),
}

/// Plain bytes that several readers share, each with a cursor of its own.
#[derive(Clone)]
struct Shared(std::sync::Arc<Vec<u8>>);

impl AsRef<[u8]> for Shared {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl Source {
    fn bytes(plain: Vec<u8>) -> Source {
        Source::Bytes(Cursor::new(Shared(std::sync::Arc::new(plain))))
    }
}

impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Source::File(f) => f.read(buf),
            Source::Bytes(b) => b.read(buf),
        }
    }
}

impl Seek for Source {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        match self {
            Source::File(f) => f.seek(to),
            Source::Bytes(b) => b.seek(to),
        }
    }
}

/// The top file of an address opened as a container.
struct Top {
    kind: Kind,
    src: Source,
    /// The container's length (unpacked).
    len: u64,
    /// When the file is packed: how, and its bytes as stored.
    packed: Option<(Wrap, Vec<u8>)>,
    /// The members found while opening it (an LZ chain's streams), so they are not found again.
    listed: Option<Vec<Member>>,
    /// The LZ chain it is, when a full check found it while opening it: what the reads and
    /// writes on it take ([`lzchain::known`]) instead of checking the same bytes again.
    chain: Option<lzchain::Chain>,
}

/// The file at `full` (named `file`) as a container: read in place when its first bytes show one
/// (a GARC is never loaded whole), else unpacked in memory when it is a packed container of at
/// most [`MAX_MEMBER`] bytes.
fn open_top(full: &Path, file: &str) -> Result<Top, ArchiveError> {
    open_top_with(full, file, None)
}

/// [`open_top`], an LZ chain's streams taken from `streams` (as the walk cache keeps them) when
/// the file's layout agrees with them ([`lzchain::from_streams`]), else found by its full check.
fn open_top_with(
    full: &Path,
    file: &str,
    streams: Option<&[(u64, u64)]>,
) -> Result<Top, ArchiveError> {
    let mut f = BufReader::new(File::open(full)?);
    let len = f.seek(SeekFrom::End(0))?;
    f.seek(SeekFrom::Start(0))?;
    let head = top_head(&mut f, len)?;
    let tail = last_bytes(&mut f, len)?;
    if let Some(kind) = container::detect_file(&head, len, Some(file), None, &tail) {
        return Ok(Top {
            kind,
            src: Source::File(f),
            len,
            packed: None,
            listed: None,
            chain: None,
        });
    }
    if len > MAX_MEMBER || !may_be_packed(&mut f, &head, len)? {
        return Err(container::none_found_in(file, &head));
    }
    let mut bytes = head;
    f.seek(SeekFrom::Start(bytes.len() as u64))?;
    f.read_to_end(&mut bytes)?;
    let (kind, w, plain, chain) = match packed_top(file, &bytes) {
        Ok(found) => found,
        Err(e) => {
            let cached = streams
                .map(|s| s.iter().map(|&(a, b)| a..b).collect::<Vec<_>>())
                .and_then(|s| lzchain::from_streams(&bytes, &s));
            let (listed, chain) = match cached {
                Some(c) => (lzchain::members(&c), None),
                None => {
                    let c = chain_of(&bytes).ok_or(e)?;
                    (lzchain::members(&c), Some(c))
                }
            };
            return Ok(Top {
                kind: Kind::LzChain,
                len,
                src: Source::bytes(bytes),
                packed: None,
                listed: Some(listed),
                chain,
            });
        }
    };
    Ok(Top {
        kind,
        len: plain.len() as u64,
        src: Source::bytes(plain),
        packed: Some((w, bytes)),
        listed: chain.as_ref().map(lzchain::members),
        chain,
    })
}

/// The LZ chain the whole top file `b` is ([`lzchain::scan`]), when it is no one packed stream:
/// tried after every other reading of a top file.
fn chain_of(b: &[u8]) -> Option<lzchain::Chain> {
    lzchain::whole(b)
}

/// The kind of the top file whose whole plain bytes are `top` (named `file`): its container
/// ([`container::detect_at`]), else an LZ chain by its full check.
fn top_kind(file: &str, top: &[u8]) -> Option<(Kind, Option<lzchain::Chain>)> {
    container::detect_whole(top, Some(file), None)
}

/// The first bytes of the top file `f` (`len` bytes) that tell whether it is a container: the first
/// [`container::HEAD`], or a FARC's, RZPK's or BG4's whole table or a CPK's tables when they run
/// past them (a FAT reaches 398 KiB).
fn top_head(f: &mut (impl Read + Seek), len: u64) -> Result<Vec<u8>, ArchiveError> {
    f.seek(SeekFrom::Start(0))?;
    let mut head = Vec::new();
    (&mut *f)
        .take(container::HEAD as u64)
        .read_to_end(&mut head)?;
    read_table(f, &mut head, len)?;
    Ok(head)
}

/// Reads on from the first bytes `head` of `f` (`len` bytes, standing behind them) as far as the
/// container's table goes that they begin with ([`container::table_len`]).
fn read_table(f: &mut impl Read, head: &mut Vec<u8>, len: u64) -> std::io::Result<()> {
    // a CPK's header tells where its ITOC ends: two rounds at most
    for _ in 0..2 {
        let Some(n) = container::table_len(head).filter(|&n| n > head.len() && n as u64 <= len)
        else {
            break;
        };
        (&mut *f).take((n - head.len()) as u64).read_to_end(head)?;
    }
    Ok(())
}

/// Whether the file `f` of `len` bytes, starting as `head`, may be packed: its type byte, or a BLZ
/// footer in its last bytes (BLZ has no start of its own). `f` is left anywhere.
fn may_be_packed(f: &mut (impl Read + Seek), head: &[u8], len: u64) -> std::io::Result<bool> {
    Ok(wrap::by_type(head).is_some() || ends_as_blz(f, len)?)
}

/// Whether the last bytes of the file `f` of `len` bytes are a BLZ footer ([`wrap::by_footer`]).
/// `f` is left anywhere.
fn ends_as_blz(f: &mut (impl Read + Seek), len: u64) -> std::io::Result<bool> {
    Ok(wrap::by_footer(&last_bytes(f, len)?, len).is_some())
}

/// The last [`crate::blz::TAIL`] bytes of the file `f` of `len` bytes (where a BLZ footer sits),
/// `f` then back at the end of what [`open_top`] and [`list`] read first.
fn last_bytes(f: &mut (impl Read + Seek), len: u64) -> std::io::Result<Vec<u8>> {
    let back = f.stream_position()?;
    let mut tail = Vec::new();
    f.seek(SeekFrom::Start(len.saturating_sub(crate::blz::TAIL as u64)))?;
    f.take(crate::blz::TAIL as u64).read_to_end(&mut tail)?;
    f.seek(SeekFrom::Start(back))?;
    Ok(tail)
}

/// A packed top file's container (its whole stored bytes `bytes`, named `file`): how it is
/// packed and its plain bytes, refused when it unpacks to no container.
fn packed_top(file: &str, bytes: &[u8]) -> Result<PackedTop, ArchiveError> {
    let none = || container::none_found(file);
    let (Some(w), plain) = wrap::unwrap(bytes)? else {
        return Err(none());
    };
    let (kind, chain) = top_kind(file, &plain).ok_or_else(none)?;
    Ok((kind, w, plain, chain))
}

/// A packed top file's container, how it is packed, its plain bytes and, for an LZ chain, the
/// chain ([`packed_top`]).
type PackedTop = (Kind, Wrap, Vec<u8>, Option<lzchain::Chain>);

/// The top file `file` (its whole stored bytes, at most [`MAX_MEMBER`]) as a container's plain
/// bytes, as every read of its members sees it: as it is when it starts as a container, else
/// unpacked when it is a packed one. For a caller that keeps a top file in memory and reads
/// several members from it with [`read_in`]; a larger file is read with [`read`], in place.
pub fn top_plain(file: &str, bytes: Vec<u8>) -> Result<Vec<u8>, ArchiveError> {
    if bytes.len() as u64 > MAX_MEMBER {
        return Err(refuse(format!("{file} is larger than 64 MiB")));
    }
    let need = container::table_len(&bytes).map_or(0, |n| n.min(bytes.len()));
    let head = &bytes[..bytes.len().min(container::HEAD.max(need))];
    let tail = &bytes[bytes.len().saturating_sub(crate::blz::TAIL)..];
    if container::detect_file(head, bytes.len() as u64, Some(file), None, tail).is_some() {
        return Ok(bytes);
    }
    if !may_be_packed(&mut Cursor::new(&bytes), head, bytes.len() as u64)? {
        return Err(container::none_found(file));
    }
    match packed_top(file, &bytes) {
        Ok((_, _, plain, _)) => Ok(plain),
        // an LZ chain is its own container
        Err(_) if chain_of(&bytes).is_some() => Ok(bytes),
        Err(e) => Err(e),
    }
}

/// The plain bytes of the member at `address`, read from its top file's plain bytes `top` (as
/// [`top_plain`] gives them) with the walk and bounds of [`read`].
pub fn read_in(address: &str, top: &[u8]) -> Result<Vec<u8>, ArchiveError> {
    let p = member_path(address)?;
    let len = top.len() as u64;
    let (kind, chain) = top_kind(&p.file, top).ok_or_else(|| container::none_found(&p.file))?;
    let _known = lzchain::known(chain.as_ref());
    let budget = Budget::new(HELD);
    let b = bounds(&budget, &wrap::no_progress);
    let level = nested::open_last(kind, &mut Cursor::new(top), len, &p.segments, &b, &p.file)?
        .ok_or_else(|| refuse(format!("{address} names no member")))?;
    Ok(level.into_plain())
}

/// Whether the file at `path` may be a container whose members the tools list (a DARC, SARC,
/// NARC, BG4, RZPK, LCPK, GF model pack, 2D bundle, FARC or CPK; a GARC's come from the file tree), plain or packed: a look at
/// its magic in its first bytes only, cheap enough for every file of a project; an OBT, which has
/// no magic, by its table (at most [`obt::MAX_MEMBERS`] entries of 12 bytes, read only when its
/// first bytes say how long it is); an LZ chain by the head probe a listing uses
/// ([`chain_probe`]: read only for a file that starts as an LZ10 or LZ11 stream, only as far as
/// its first stream runs). Whether it is one is for [`top_plain`] to tell. A walk unpacks a packed
/// member (a BG4's BLZ ones: BLZ gives a member's first bytes last) once, then shows it from the
/// walk cache ([`WALKS`]) until the file changes.
pub fn may_walk(path: &Path) -> bool {
    let magic = |b: &[u8]| {
        [
            &b"darc"[..],
            b"SARC",
            b"NARC",
            bg4::MAGIC,
            b"RZPK",
            b"LCPK",
            farc::MAGIC,
            cpk::MAGIC,
        ]
        .iter()
        .any(|m| b.starts_with(m))
    };
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let len = f.metadata().map_or(0, |m| m.len());
    let size = usize::try_from(len).unwrap_or(usize::MAX);
    let Ok(mut head) = wrap::read_head(&mut f, 0x40, size, path.to_str()) else {
        return false;
    };
    let known =
        |b: &[u8]| magic(b) || gfmodel::head_len(b).is_some() || bundle2d::head_len(b).is_some();
    if known(&head) || wrap::head(&head, size, gfmodel::HEADER + 4).is_some_and(|(_, b)| known(&b))
    {
        return true;
    }
    // an OBT's table length may start like LZ10 (0x210 = 44 entries): no chain, the OBT test next
    if wrap::by_type(&head).is_some_and(wrap::may_chain)
        && len <= container::MAX_CHAIN
        && chain_probe(&mut f, &head, len).is_ok_and(|p| p.is_some())
    {
        return true;
    }
    let Some(t) = obt::head_len(&head).filter(|&t| t as u64 <= len) else {
        return false;
    };
    if t > head.len() {
        let more = (t - head.len()) as u64;
        if f.seek(SeekFrom::Start(head.len() as u64)).is_err()
            || (&mut f).take(more).read_to_end(&mut head).is_err()
        {
            return false;
        }
    }
    container::detect_at(&head, len, path.to_str(), None) == Some(Kind::Obt)
}

/// How many first bytes of a member a walk shows before it is asked for the whole member.
pub const PEEK: usize = 0x1000;
/// How many last bytes of a member a walk shows with its head (a footer and the padding after it).
pub const TAIL: usize = 0x100;

/// A member a walk comes to: its address, its plain length, and its plain bytes as far as the
/// walk has read them.
#[derive(Debug)]
pub struct Seen<'a> {
    pub address: &'a str,
    pub len: u64,
    /// Its first bytes (at most [`PEEK`]), or all of them when [`Seen::whole`].
    pub head: &'a [u8],
    /// Its last bytes (at most [`TAIL`]).
    pub tail: &'a [u8],
    /// Whether `head` is the whole member.
    pub whole: bool,
    /// Whether it is shown from the walk cache ([`WALKS`]), nothing read or unpacked for it:
    /// `head` and `tail` are its plain bytes' first ones ([`short_len`]) and last ones (0xA8, a
    /// layout image's footer and a pack's zeros after it). A visitor
    /// that needs more than a magic and the header fields next to it asks for [`Step::More`].
    pub short: bool,
    /// How the member was stored, on a view of it unpacked now: `None` for a plain one, and on
    /// any view that is no whole one read now (a head and tail, a short view from the walk cache,
    /// which keeps no codec). A visitor that needs it asks for [`Step::More`] first.
    pub codec: Option<Wrap>,
    /// On a view shown [`Seen::short`]: whether the member's plain bytes, as the walk that
    /// cached them saw them, start as a packed stream by [`crate::wrap::head`] (a probe of the
    /// short head alone may not tell). False on any other view.
    pub probes: bool,
}

/// What a walk does next with the member it showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// On to the next member.
    Skip,
    /// Into the member when it holds a container (read whole for that; a packed member shown
    /// from the walk cache only when it holds one).
    Enter,
    /// Show the member again, whole (once; asked again, it is skipped).
    Whole,
    /// For a member shown [`Seen::short`]: show it again as a walk without the cache would show
    /// it (a packed member whole, with its [`Seen::codec`], a small one whole even when the short
    /// view held all of it, a large plain one by its head and tail), so a visitor judges it as it
    /// would without the cache. Any other member is shown whole, as for [`Step::Whole`].
    /// A visitor asks for it before it takes anything from the short view: inside packed levels
    /// the same member may be shown short more than once before its full view.
    More,
}

impl Step {
    /// The step for a member not shown [`Seen::short`]: [`Step::More`] is [`Step::Whole`].
    fn full(self) -> Step {
        match self {
            Step::More => Step::Whole,
            step => step,
        }
    }
}

/// Every addressable member with bytes, at any depth, of the top file `file` under `root`, in
/// order, as `visit` asks (see [`Step`]). A plain top file is read in place: its tables, and of
/// each plain member its first [`PEEK`] and last [`TAIL`] bytes until `visit` asks for more. A
/// packed member is unpacked whole and shown whole the first time; what that gave (its plain
/// length, its first and last bytes, whether it holds a container, and, once a walk went into
/// it, the members inside, at any depth) is kept in the walk cache ([`WALKS`]). Later walks of
/// the same state of the file show those members from there ([`Seen::packed`]) and unpack only
/// for [`Step::Whole`], or for [`Step::Enter`] into a container whose members are not kept yet.
/// A packed top file is unpacked whole (at most [`MAX_MEMBER`]), and kept the same way.
/// Containers are told as [`container::detect`] tells them, packs among them, as the file tree
/// does. A member that cannot be read or unpacked within [`MAX_MEMBER`] is left out, the levels
/// on the way hold at most [`HELD`] bytes together and the walk stops at
/// [`container::MAX_DEPTH`].
pub fn walk(
    root: &Path,
    file: &str,
    visit: &mut dyn FnMut(&Seen) -> Step,
) -> Result<(), ArchiveError> {
    let hooks = &mut Hooks {
        admit: &mut |_, _| true,
        listed: &mut |_, _, _, _| {},
        whole: false,
    };
    walk_admitted(root, file, true, hooks, visit)
}

/// What [`Hooks::listed`] is told: a container's address, kind and members, and whether the
/// walk goes in.
pub type Listed<'a> = dyn FnMut(&str, Kind, &[Member], bool) + 'a;

/// What a walk asks and tells besides showing members ([`walk_admitted`]).
pub struct Hooks<'a> {
    /// Asked of each member (its address and stored length) before anything of it is read or
    /// unpacked, and before each time it is shown; also of a member whose unpack failed before,
    /// which the walk cache knows and the walk does not show. A member it refuses is not shown,
    /// nor kept in the walk cache (a later walk reads it anew).
    pub admit: &'a mut dyn FnMut(&str, u64) -> bool,
    /// Told of each container the walk lists, before any of its members: its address, kind and
    /// members, and whether the walk goes in (false: the levels above hold too much, and none of
    /// its members will be shown). A container whose members a later walk replays from the walk
    /// cache is not listed again.
    pub listed: &'a mut Listed<'a>,
    /// Every member is shown whole straight away, read once: no head-and-tail view first.
    pub whole: bool,
}

/// [`walk`], with `hooks`. The members come in their tables' order, depth first; a member's
/// address is its container's, [`address::JOIN`], and its segment (members of one container
/// may share a segment). Members that are empty slots, have no address or are stored larger
/// than [`MAX_MEMBER`] are neither asked of nor shown. Without `cached`, the walk cache is
/// neither read nor written.
pub fn walk_admitted(
    root: &Path,
    file: &str,
    cached: bool,
    hooks: &mut Hooks,
    visit: &mut dyn FnMut(&Seen) -> Step,
) -> Result<(), ArchiveError> {
    walk_shared(root, file, cached, None, hooks, visit)
}

/// [`walk_admitted`], a packed top file read from `top` ([`Opened::shared_top`]) instead of
/// unpacked again when it is the same file in the same state; else opened as there.
pub fn walk_shared(
    root: &Path,
    file: &str,
    cached: bool,
    top: Option<SharedTop>,
    hooks: &mut Hooks,
    visit: &mut dyn FnMut(&Seen) -> Step,
) -> Result<(), ArchiveError> {
    let full = checked(root, file)?;
    let key = file_key(&full);
    let mut cache = if cached {
        WalkCache::open(root, file, key)
    } else {
        WalkCache::none()
    };
    // the levels hold what a walk without the cache would: the cache's own bytes (at most
    // its file cap) do not count, so both walks go into the same members
    let held = 0;
    let stored = key.map_or(0, |k| k.0);
    // a packed top file's members, as a walk before found them: nothing opened
    let mut done = Done::new();
    let need = match cache.get(file, stored).and_then(|u| u.children.clone()) {
        Some(kids) => match replay(&kids, 1, held, &cache, hooks.admit, visit, &mut done) {
            Ok(()) => return Ok(()),
            Err(need) => Some(need),
        },
        None => None,
    };
    let mut top = match top.filter(|t| t.file == file && key.is_some() && t.key == key) {
        Some(t) => Top {
            kind: t.kind,
            src: Source::Bytes(Cursor::new(t.plain)),
            len: t.len,
            // a walk needs only how it was packed, never its stored bytes
            packed: Some((t.wrap, Vec::new())),
            listed: None,
            chain: None,
        },
        None => {
            let streams = cache.get(file, stored).and_then(|u| u.streams.clone());
            open_top_with(&full, file, streams.as_deref())?
        }
    };
    // a chain's streams are kept with its members: a later walk finds them without decoding.
    // Only for a chain stored as it is: a packed one's streams lie in its plain bytes, past what
    // the record's stored length allows, and `open_top_with` reads them for no packed top
    let streams: Option<Vec<(u64, u64)>> = top
        .listed
        .as_ref()
        .filter(|_| top.kind == Kind::LzChain && top.packed.is_none())
        .map(|m| m.iter().map(|m| (m.range.start, m.range.end)).collect());
    let packed = top.packed.is_some() || streams.is_some();
    let listed = top.listed.take();
    let kids = match need {
        Some(need) => {
            let mut admits = admit_resumed(&done, &mut *hooks.admit);
            let mut resumed = resume(&done, need, visit);
            let hooks = &mut Hooks {
                admit: &mut admits,
                listed: &mut *hooks.listed,
                whole: hooks.whole,
            };
            walk_level(
                top.kind,
                listed,
                &mut top.src,
                top.len,
                file,
                1,
                held,
                packed,
                &mut cache,
                hooks,
                &mut resumed,
            )
        }
        None => walk_level(
            top.kind,
            listed,
            &mut top.src,
            top.len,
            file,
            1,
            held,
            packed,
            &mut cache,
            hooks,
            visit,
        ),
    };
    if packed {
        let r = record(stored, &[], top.len, true);
        cache.put(file, Unpacked { streams, ..r });
        cache.set_children(file, kids);
    }
    // a file changed while it was walked keeps no records
    if file_key(&full) == key {
        cache.save();
    }
    Ok(())
}

/// [`walk`] over a top file `file` whose plain bytes `top` are at hand ([`top_plain`]), with no
/// walk cache.
pub fn walk_in(file: &str, top: &[u8], visit: &mut dyn FnMut(&Seen) -> Step) {
    let len = top.len() as u64;
    if let Some((kind, chain)) = top_kind(file, top) {
        let cache = &mut WalkCache::none();
        walk_level(
            kind,
            chain.as_ref().map(lzchain::members),
            &mut Cursor::new(top),
            len,
            file,
            1,
            len,
            false,
            cache,
            &mut Hooks {
                admit: &mut |_, _| true,
                listed: &mut |_, _, _, _| {},
                whole: false,
            },
            visit,
        );
    }
}

/// The members a replay ([`replay`]) came to, by address, with how many times (members of one
/// container may share an address).
type Done = std::collections::HashMap<String, usize>;

/// A member a replay ([`replay`]) needs the bytes of: its address, and what the visitor asked
/// of it (`None`: it was not shown yet).
type Need = (String, Option<Step>);

/// Shows the members `kids` (by address, in walk order, inside a container at level `depth`
/// whose levels above hold `held` bytes) from the walk cache, as [`walk_level`] would show them,
/// and goes on into those that hold containers whose members are kept too. Every member shown is
/// added to `done`, and so is a member that failed to unpack before, which is not shown but
/// asked of (`admit`) as a walk without the cache asks of it. Stops with the member whose bytes
/// are needed: one the cache does not know, or one the visitor asked for whole, for more than
/// the short view, or into whose members are not kept.
fn replay(
    kids: &[String],
    depth: usize,
    held: u64,
    cache: &WalkCache,
    admit: &mut dyn FnMut(&str, u64) -> bool,
    visit: &mut dyn FnMut(&Seen) -> Step,
    done: &mut Done,
) -> Result<(), Need> {
    for c in kids {
        let Some(u) = cache.get_any(c) else {
            return Err((c.clone(), None));
        };
        if u.failed {
            admit(c, u.stored);
            *done.entry(c.clone()).or_default() += 1;
            continue;
        }
        let seen = Seen {
            address: c,
            len: u.len,
            head: &u.head,
            tail: &u.tail,
            whole: u.whole(),
            short: true,
            codec: None,
            probes: u.probes,
        };
        let step = visit(&seen);
        *done.entry(c.clone()).or_default() += 1;
        let goes_in = depth < container::MAX_DEPTH && held.saturating_add(u.len) <= HELD;
        match step {
            Step::Skip => {}
            Step::Enter if !u.holds || !goes_in => {}
            Step::Whole if seen.whole => {}
            Step::Enter => match &u.children {
                Some(inner) => replay(
                    inner,
                    depth + 1,
                    held.saturating_add(u.len),
                    cache,
                    admit,
                    visit,
                    done,
                )?,
                None => return Err((c.clone(), Some(step))),
            },
            // a large plain member is shown again as a walk shows it: by its head and tail
            Step::More if u.peeked => return Err((c.clone(), None)),
            Step::Whole | Step::More => return Err((c.clone(), Some(Step::Whole))),
        }
    }
    Ok(())
}

/// `visit` for a walk that takes up where a replay stopped (`need`): the members it showed
/// (`done`) are skipped but for the containers on the way to the needed one, which are gone
/// into; the needed member is given the visitor's answer (or shown, when it was not), and every
/// member after it is shown as usual.
fn resume<'a>(
    done: &Done,
    need: Need,
    visit: &'a mut dyn FnMut(&Seen) -> Step,
) -> impl FnMut(&Seen) -> Step + 'a {
    let (at, mut answer) = need;
    // each address skipped as often as the replay showed it
    let mut left = done.clone();
    move |s: &Seen| {
        if s.address == at {
            return match answer {
                // shown whole now, as it asked
                Some(Step::Whole) if s.whole => {
                    answer = None;
                    visit(s)
                }
                Some(step) => {
                    answer = None;
                    step
                }
                None => visit(s),
            };
        }
        let on_the_way = at
            .strip_prefix(s.address)
            .is_some_and(|rest| rest.starts_with(address::JOIN));
        if on_the_way {
            Step::Enter
        } else if let Some(n) = left.get_mut(s.address)
            && *n > 0
        {
            *n -= 1;
            Step::Skip
        } else {
            visit(s)
        }
    }
}

/// `admit` for a walk that takes up where a replay stopped: the members the replay showed or
/// asked of (`done`, the containers on the way among them) were asked of then, so they are let
/// through without asking again, each address as often as the replay came to it (members may
/// share one); any other member is asked of.
fn admit_resumed<'a>(
    done: &Done,
    admit: &'a mut dyn FnMut(&str, u64) -> bool,
) -> impl FnMut(&str, u64) -> bool + 'a {
    let mut left = done.clone();
    move |here: &str, stored: u64| match left.get_mut(here) {
        Some(n) if *n > 0 => {
            *n -= 1;
            true
        }
        _ => admit(here, stored),
    }
}

/// Whether the plain member `m` of a `kind` container in `src`, whose first bytes are `head`,
/// holds a container: its head tells, or, for an OBT whose table, a BG4 whose header or an RZPK
/// or FARC whose table runs past `head` (more than [`PEEK`] / 12 OBT members), its table or header read
/// in full.
fn holds_container(src: &mut (impl Read + Seek), m: &Member, head: &[u8], kind: Kind) -> bool {
    if container::detect_at(head, m.len(), None, Some(kind)).is_some() {
        return true;
    }
    // some tables tell where the next one ends: a CPK's its ITOC, a GF model pack's its names
    let past = |head: &[u8]| {
        let past = |t: &usize| *t > head.len() && *t as u64 <= m.len();
        (obt::head_len(head).filter(past)).or_else(|| container::table_len(head).filter(past))
    };
    let mut table = Vec::new();
    let mut want = past(head);
    while let Some(t) = want {
        let Ok(more) = read_range(src, m.range.start..m.range.start + t as u64) else {
            return false;
        };
        table = more;
        want = past(&table);
    }
    !table.is_empty() && container::detect_at(&table, m.len(), None, Some(kind)).is_some()
}

/// The members of the container `kind` read from `src` (`len` bytes, at `at`), `depth` levels
/// down, the levels above holding `held` bytes; packed members shown from `cache` where it has
/// them (and the members inside replayed from it), and kept in it where they are unpacked. With
/// `keep` (the container's bytes were unpacked, here or above), every member is kept, so a later
/// walk need not unpack the container to show them. Gives the members' addresses, in order.
#[allow(clippy::too_many_arguments)]
fn walk_level(
    kind: Kind,
    listed: Option<Vec<Member>>,
    src: &mut (impl Read + Seek),
    len: u64,
    at: &str,
    depth: usize,
    held: u64,
    keep: bool,
    cache: &mut WalkCache,
    hooks: &mut Hooks,
    visit: &mut dyn FnMut(&Seen) -> Step,
) -> Vec<String> {
    let mut kids = Vec::new();
    let Ok(list) = listed.map_or_else(|| container::list(kind, src, len), Ok) else {
        return kids;
    };
    (hooks.listed)(at, kind, &list, true);
    let padding = container::padding(kind, &list);
    for m in list
        .iter()
        .filter(|m| m.is_addressable() && !m.is_empty() && m.len() <= MAX_MEMBER)
    {
        let here = format!("{at}{}{}", address::JOIN, m.segment);
        if keep {
            kids.push(here.clone());
        }
        if !(hooks.admit)(&here, m.len()) {
            continue;
        }
        let peek = m.len() as usize > PEEK + TAIL;
        // shown whole straight away, a member that would be peeked is read once, its head and
        // tail taken from there
        let mut once = (hooks.whole && peek && !matches!(m.stated, Stated::Packed(_)))
            .then(|| read_range(src, m.range.clone()).ok())
            .flatten();
        let head = match (&once, peek) {
            (Some(b), _) => Some(b[..PEEK].to_vec()),
            (None, true) => read_range(src, m.range.start..m.range.start + PEEK as u64).ok(),
            (None, false) => None,
        };
        // a member that may be packed is unpacked whole: its head alone cannot tell, nor its
        // tail for BLZ. Where the table says (BG4), it decides: a plain member is peeked
        // whatever it looks like, a packed one unpacked whole. A 0x60 start whose length and
        // last two bytes cannot make a Camelot stream is peeked too: nothing else starts so.
        // a stored member starting as LZ10 or LZ11 is told by the full check, as an address
        // opens it ([`container::detect_whole`]), once: the walk cache keeps the verdict, a chain
        // as a whole record (shown and gone into from there), anything else as a peeked one
        let mut told = None;
        let mut probed = false;
        let head = match m.stated {
            Stated::Plain => match head {
                Some(h) if wrap::by_type(&h).is_some_and(wrap::may_chain) => {
                    match cache.get(&here, m.len()) {
                        Some(u) if u.peeked || u.failed => Some(h),
                        Some(_) => None,
                        None => {
                            let read = match once.take() {
                                Some(b) => Ok(b),
                                None => read_range(src, m.range.clone()),
                            };
                            probed = true;
                            match read {
                                Ok(b) => {
                                    let found = container::detect_whole(&b, None, Some(kind));
                                    once = Some(b);
                                    match found {
                                        Some((Kind::LzChain, c)) => {
                                            told = Some(Some((Kind::LzChain, c)));
                                            None
                                        }
                                        _ => Some(h),
                                    }
                                }
                                // not read whole: shown by its head, as any stored member
                                Err(_) => Some(h),
                            }
                        }
                    }
                }
                h => h,
            },
            Stated::Packed(_) => None,
            Stated::Unsaid => head.filter(|h| match wrap::by_type(h) {
                None => true,
                Some(Wrap::Camelot) => {
                    let end = match &once {
                        Some(b) => Some(b[b.len() - 2..].to_vec()),
                        None => read_range(src, m.range.end - 2..m.range.end).ok(),
                    };
                    end.is_some_and(|t| !camelot::may_be_whole_at(h, &t, m.len()))
                }
                Some(_) => false,
            }),
        };
        let tail = match head {
            Some(_) => match once.as_ref().map_or_else(
                || read_range(src, m.range.end - TAIL as u64..m.range.end),
                |b| Ok(b[b.len() - TAIL..].to_vec()),
            ) {
                Ok(tail) => Some(tail)
                    .filter(|t| m.stated == Stated::Plain || wrap::by_footer(t, m.len()).is_none()),
                Err(_) => {
                    if keep {
                        cache.put(&here, failed(m.len()));
                    }
                    continue;
                }
            },
            None => None,
        };
        // the member's plain bytes, and how they were packed; `None` when it cannot be read,
        // `Some(Err(()))` when it is packed and cannot be unpacked
        type Plain = Option<Result<(Option<Wrap>, Vec<u8>), ()>>;
        let mut whole = |src: &mut (dyn ReadSeek + '_)| -> Plain {
            let stored = match once.take() {
                Some(stored) => stored,
                None => read_range(src, m.range.clone()).ok()?,
            };
            Some(container::plain_member(padding, m.stated, stored, MAX_MEMBER).map_err(drop))
        };
        // how the member's own bytes were packed: the members inside are kept when they were
        let mut codec = None;
        // the container its plain bytes are, when told already ([`container::detect_whole`])
        let mut detected = None;
        let (plain, step) = match head.zip(tail) {
            Some((head, tail)) => {
                let kept = (keep || probed).then(|| holds_container(src, m, &head, kind));
                if let Some(holds) = kept {
                    let r = record(m.len(), &head, m.len(), holds).with_tail(&tail);
                    cache.put(&here, Unpacked { peeked: true, ..r });
                }
                let step = if hooks.whole {
                    Step::Whole
                } else {
                    let seen = Seen {
                        address: &here,
                        len: m.len(),
                        head: &head,
                        tail: &tail,
                        whole: false,
                        short: false,
                        codec: None,
                        probes: false,
                    };
                    match visit(&seen).full() {
                        Step::Skip => continue,
                        // only a container is gone into: its head tells
                        Step::Enter
                            if !kept.unwrap_or_else(|| holds_container(src, m, &head, kind)) =>
                        {
                            continue;
                        }
                        step => step,
                    }
                };
                match whole(src).and_then(Result::ok) {
                    Some((w, p)) => {
                        codec = w;
                        (Some(p), step)
                    }
                    None => (None, step),
                }
            }
            None => match cache.get(&here, m.len()).cloned() {
                Some(u) if u.failed => continue,
                // what a walk before found: shown from the cache, unpacked only on demand
                Some(u) => {
                    let seen = Seen {
                        address: &here,
                        len: u.len,
                        head: &u.head,
                        tail: &u.tail,
                        whole: u.whole(),
                        short: true,
                        codec: None,
                        probes: u.probes,
                    };
                    // a packed member (or a small one) shown as a walk without the cache would: whole
                    let asked = visit(&seen);
                    let step = asked.full();
                    let goes_in =
                        depth < container::MAX_DEPTH && held.saturating_add(u.len) <= HELD;
                    let mut done = Done::new();
                    let need = match (step, &u.children) {
                        (Step::Skip, _) => continue,
                        (Step::Enter, _) if !u.holds || !goes_in => continue,
                        // shown whole already; for more, read now (with its codec)
                        (Step::Whole, _) if seen.whole && asked == Step::Whole => continue,
                        (Step::Enter, Some(inner)) => {
                            match replay(
                                inner,
                                depth + 1,
                                held.saturating_add(u.len),
                                cache,
                                hooks.admit,
                                visit,
                                &mut done,
                            ) {
                                Ok(()) => continue,
                                Err(need) => Some(need),
                            }
                        }
                        _ => None,
                    };
                    let got = whole(src).and_then(Result::ok);
                    codec = got.as_ref().and_then(|(w, _)| *w);
                    let unpacked = codec.is_some();
                    let plain = got.map(|(_, p)| p);
                    if let (Some(need), Some(plain)) = (need, &plain) {
                        // the replay stopped inside: the members inside walked from here on
                        let size = plain.len() as u64;
                        if let Some((inner, chain)) =
                            container::detect_whole(plain, None, Some(kind))
                        {
                            // a chain is kept as a packed member is: its full check is no
                            // cheaper than an unpack
                            let kept = keep || unpacked || chain.is_some();
                            let mut admits = admit_resumed(&done, &mut *hooks.admit);
                            let mut resumed = resume(&done, need, visit);
                            let hooks = &mut Hooks {
                                admit: &mut admits,
                                listed: &mut *hooks.listed,
                                whole: hooks.whole,
                            };
                            let inside = walk_level(
                                inner,
                                chain.as_ref().map(lzchain::members),
                                &mut Cursor::new(plain),
                                size,
                                &here,
                                depth + 1,
                                held + size,
                                kept,
                                cache,
                                hooks,
                                &mut resumed,
                            );
                            if kept {
                                cache.set_children(&here, inside);
                            }
                        }
                        continue;
                    }
                    (plain, step)
                }
                None => match whole(src) {
                    None => {
                        if keep {
                            cache.put(&here, failed(m.len()));
                        }
                        continue;
                    }
                    Some(Err(())) => {
                        cache.put(&here, failed(m.len()));
                        continue;
                    }
                    Some(Ok((w, plain))) => {
                        codec = w;
                        let found = match told.take() {
                            Some(found) => found,
                            None => container::detect_whole(&plain, None, Some(kind)),
                        };
                        let chain = found.as_ref().is_some_and(|(_, c)| c.is_some());
                        if keep || codec.is_some() || chain {
                            let size = plain.len() as u64;
                            let tail = &plain[plain.len().saturating_sub(SHORT_TAIL)..];
                            let r = record(m.len(), &plain, size, found.is_some());
                            cache.put(&here, r.with_tail(tail));
                        }
                        detected = Some(found);
                        (Some(plain), Step::Whole)
                    }
                },
            },
        };
        let Some(plain) = plain else {
            continue;
        };
        let tail = &plain[plain.len().saturating_sub(TAIL)..];
        let seen = Seen {
            address: &here,
            len: plain.len() as u64,
            head: &plain,
            tail,
            whole: true,
            short: false,
            codec,
            probes: false,
        };
        let step = if step == Step::Whole {
            visit(&seen).full()
        } else {
            step
        };
        let size = plain.len() as u64;
        let unpacked = codec.is_some();
        if step == Step::Enter && depth < container::MAX_DEPTH {
            let nested = match detected {
                Some(found) => found,
                None => container::detect_whole(&plain, None, Some(kind)),
            };
            let Some((inner, chain)) = nested else {
                continue;
            };
            let listed = chain.as_ref().map(lzchain::members);
            if held + size > HELD {
                // not gone into: told, so a visitor that counts on its members knows
                let list = listed.map_or_else(
                    || container::list(inner, &mut Cursor::new(&plain), size),
                    Ok,
                );
                if let Ok(list) = list {
                    (hooks.listed)(&here, inner, &list, false);
                }
                continue;
            }
            // a chain is kept as a packed member is: its full check is no cheaper than an unpack
            let kept = keep || unpacked || chain.is_some();
            let inside = walk_level(
                inner,
                listed,
                &mut Cursor::new(&plain),
                size,
                &here,
                depth + 1,
                held + size,
                kept,
                cache,
                hooks,
                visit,
            );
            if kept {
                cache.set_children(&here, inside);
            }
        }
    }
    kids
}

/// What the walk cache keeps of a member stored as `stored` bytes whose plain bytes (`len` of
/// them) start as `head` and that holds a container or not: its first [`short_len`] bytes (all of
/// them when it is no longer), its last bytes added by [`Unpacked::with_tail`].
fn record(stored: u64, head: &[u8], len: u64, holds: bool) -> Unpacked {
    let keep = short_len(head);
    let short = if len as usize <= keep {
        len as usize
    } else {
        keep
    };
    Unpacked {
        stored,
        len,
        holds,
        failed: false,
        peeked: false,
        probes: crate::wrap::by_type(head).is_some()
            && crate::wrap::head(head, usize::try_from(len).unwrap_or(usize::MAX), 16).is_some(),
        head: head[..short.min(head.len())].to_vec(),
        tail: Vec::new(),
        children: None,
        streams: None,
    }
}

/// What the walk cache keeps of a packed member stored as `stored` bytes that cannot be
/// unpacked.
fn failed(stored: u64) -> Unpacked {
    Unpacked {
        stored,
        len: 0,
        holds: false,
        failed: true,
        peeked: false,
        probes: false,
        head: Vec::new(),
        tail: Vec::new(),
        children: None,
        streams: None,
    }
}

trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

/// The bytes of `range` of `src`.
fn read_range(
    src: &mut (impl Read + Seek + ?Sized),
    range: std::ops::Range<u64>,
) -> std::io::Result<Vec<u8>> {
    src.seek(SeekFrom::Start(range.start))?;
    let mut out = Vec::new();
    src.take(range.end - range.start).read_to_end(&mut out)?;
    if (out.len() as u64) < range.end - range.start {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    Ok(out)
}

/// The top file `top` written to `w` with the members in `replace` (stored bytes, by segment)
/// swapped in, packed again if it was packed (reporting to `progress`). Only a plain GARC or BG4,
/// rewritten by streaming, may grow past [`MAX_MEMBER`].
fn write_top(
    top: Top,
    replace: &Written,
    w: &mut impl Write,
    progress: wrap::Progress,
) -> Result<bool, ArchiveError> {
    let _known = lzchain::known(top.chain.as_ref());
    let Top {
        kind,
        mut src,
        packed,
        ..
    } = top;
    match packed {
        None => {
            let max = if streams(kind) { u64::MAX } else { MAX_MEMBER };
            replace.rebuild(kind, &mut src, w, max)?;
            Ok(false)
        }
        Some((wrap, bytes)) => {
            let mut plain = Vec::new();
            replace.rebuild(kind, &mut src, &mut plain, MAX_MEMBER)?;
            let stored = wrap::rewrap_with(Some(wrap), &bytes, plain, progress)?;
            w.write_all(&stored)?;
            Ok(wrap::stored_unpacked(Some(wrap), &stored))
        }
    }
}

/// Whether an unpacked top file of `kind` is written back streamed, with no size limit (GARC, BG4,
/// FARC and CPK, whose rebuilds copy untouched data from the source).
pub(crate) fn streams(kind: Kind) -> bool {
    matches!(kind, Kind::Garc | Kind::Bg4 | Kind::Farc | Kind::Cpk)
}

/// What the levels of one walk may hold together in memory.
const HELD: u64 = 2 * MAX_MEMBER;

/// The bounds of a walk over `budget`.
fn bounds<'a>(budget: &'a Budget, progress: wrap::Progress<'a>) -> Bounds<'a> {
    Bounds {
        max: MAX_MEMBER,
        budget,
        progress,
    }
}

/// The top file at `full` and the members `p` names in it, level by level, counted against
/// `budget`.
fn open_levels(
    full: &Path,
    p: &address::Path,
    budget: &Budget,
) -> Result<(Top, Vec<Level>), ArchiveError> {
    let mut top = open_top(full, &p.file)?;
    let _known = lzchain::known(top.chain.as_ref());
    let b = bounds(budget, &wrap::no_progress);
    let levels = nested::open(top.kind, &mut top.src, top.len, &p.segments, &b, &p.file)?;
    drop(_known);
    Ok((top, levels))
}

/// The last member `p` names in the top file at `full`, each level dropped once the next is open.
fn open_member(full: &Path, p: &address::Path) -> Result<Level, ArchiveError> {
    let mut top = open_top(full, &p.file)?;
    let _known = lzchain::known(top.chain.as_ref());
    let budget = Budget::new(HELD);
    let b = bounds(&budget, &wrap::no_progress);
    nested::open_last(top.kind, &mut top.src, top.len, &p.segments, &b, &p.file)?
        .ok_or_else(|| refuse(format!("{} names no member", address::join(p))))
}

/// How each level on the way to the member at `address` is stored: the top file first, then
/// each member down to the one named (None where it is stored plain). A write of the member packs
/// every packed level again. Reads the levels above the member as [`read`] does.
pub fn wraps(root: &Path, address: &str) -> Result<Vec<Option<Wrap>>, ArchiveError> {
    let p = member_path(address)?;
    let mut top = open_top(&checked(root, &p.file)?, &p.file)?;
    let _known = lzchain::known(top.chain.as_ref());
    let budget = Budget::new(HELD);
    let b = bounds(&budget, &wrap::no_progress);
    let levels = nested::open(top.kind, &mut top.src, top.len, &p.segments, &b, &p.file)?;
    let mut out = vec![top.packed.as_ref().map(|(w, _)| *w)];
    out.extend(levels.iter().map(|l| l.wrap));
    Ok(out)
}

/// The plain bytes of the member at `address` in the project at `root`. Reading below the
/// originals folder (`root.join(originals)`) gives the member as unpacked.
pub fn read(root: &Path, address: &str) -> Result<Vec<u8>, ArchiveError> {
    let p = member_path(address)?;
    Ok(open_member(&checked(root, &p.file)?, &p)?.into_plain())
}

/// A file name beside `full` for writing it anew.
fn temp_beside(full: &Path, what: &str) -> PathBuf {
    let name = full
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    full.with_file_name(format!(".{name}.citrus-{what}"))
}

/// Writes `fill` into a file beside `target` (a stale one from a cut-off run is removed first)
/// and returns its name; on any error the new file is removed. [`commit`] puts it in place.
fn stage(
    target: &Path,
    fill: impl FnOnce(&mut BufWriter<File>) -> Result<(), ArchiveError>,
) -> Result<PathBuf, ArchiveError> {
    let temp = temp_beside(target, "new");
    let _writing = crate::writing::Hold::start();
    // a file left there (or a link put there) is never written through
    match std::fs::remove_file(&temp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let done = (|| {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        let mut w = BufWriter::new(file);
        fill(&mut w)?;
        w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        Ok(())
    })();
    match done {
        Ok(()) => Ok(temp),
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            Err(e)
        }
    }
}

/// Puts the staged `temp` in place of `target`; on failure it is removed.
fn commit(temp: &Path, target: &Path) -> Result<(), ArchiveError> {
    std::fs::rename(temp, target).map_err(|e| {
        let _ = std::fs::remove_file(temp);
        e.into()
    })
}

/// Writes `fill` into a file beside `target` that then takes its place; on any error the new
/// file is removed.
fn replace_file(
    target: &Path,
    fill: impl FnOnce(&mut BufWriter<File>) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
    let _writing = crate::writing::Hold::start();
    commit(&stage(target, fill)?, target)
}

/// Whether the archive at `root/file` is kept on a member change (see [`Keep`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    /// The first change keeps the archive once under [`ORIGINALS`] (a project's file).
    Original,
    /// Nothing is kept: the caller has the archive elsewhere (a loose file worked on in a
    /// stand-in project, whose original is the user's file).
    Nothing,
}

/// The top file at `full` rewritten from `top` with `replace` in place: the new file is written
/// first, then the original is kept (`keep`, on the first change only), then the new file takes
/// the file's place. A rewrite that fails keeps nothing; an original made here is removed again
/// when the new file cannot take its place.
fn rewrite_kept(
    root: &Path,
    file: &str,
    full: &Path,
    top: Top,
    replace: &Written,
    keep: Keep,
    progress: wrap::Progress,
) -> Result<bool, ArchiveError> {
    let _writing = crate::writing::Hold::start();
    let raw = std::cell::Cell::new(false);
    let temp = stage(full, |w| {
        raw.set(write_top(top, replace, w, progress)?);
        Ok(())
    })?;
    let made = (|| -> Result<Option<PathBuf>, ArchiveError> {
        // one original per archive: a tool's whole-file backup made earlier is the true one
        if keep == Keep::Nothing || first_original(root, file)?.is_some() {
            return Ok(None);
        }
        let backup = kept(root, file)?;
        keep_original(full, &backup)?;
        Ok(Some(backup))
    })();
    let made = match made {
        Ok(made) => made,
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            return Err(e);
        }
    };
    commit(&temp, full).inspect_err(|_| {
        if let Some(backup) = &made {
            let _ = std::fs::remove_file(backup);
            prune(root, backup, file);
        }
    })?;
    Ok(raw.get())
}

/// Removes the folders `backup` (kept at `<base>/<file>` under `root`) leaves empty, up to its
/// base folder.
fn prune(root: &Path, backup: &Path, file: &str) {
    let mut dir = backup.parent();
    for _ in 1..file.split('/').count() {
        let Some(d) = dir.filter(|d| d.starts_with(root)) else {
            return;
        };
        if std::fs::remove_dir(d).is_err() {
            return;
        }
        dir = d.parent();
    }
}

/// Keeps `target` once as `backup` (copied beside it first, so a cut-off copy never counts as
/// the original).
fn keep_original(target: &Path, backup: &Path) -> Result<(), ArchiveError> {
    if backup.is_file() {
        return Ok(());
    }
    if let Some(parent) = backup.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut src = File::open(target)?;
    replace_file(backup, |w| {
        std::io::copy(&mut src, w)?;
        Ok(())
    })
}

/// A writer that compares what it is given with the bytes of `other`, in order.
struct SameAs<R: Read> {
    other: R,
    same: bool,
    piece: Vec<u8>,
}

impl<R: Read> std::io::Write for SameAs<R> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.same {
            self.piece.resize(buf.len(), 0);
            match self.other.read_exact(&mut self.piece) {
                Ok(()) => self.same = self.piece == buf,
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => self.same = false,
                Err(e) => return Err(e),
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Whether the top file at `full` is, byte for byte, the kept one (`backup`, opened) with only
/// the members of `replace` stored as given (as member writes leave it): the kept file rewritten
/// that way, streamed against the file, nothing written.
fn only_these_differ(full: &Path, backup: Top, replace: &Written) -> Result<bool, ArchiveError> {
    let mut cmp = SameAs {
        other: BufReader::new(File::open(full)?),
        same: true,
        piece: Vec::new(),
    };
    // a kept file this writer cannot rewrite (overlapping slots) is not taken whole
    if write_top(backup, replace, &mut cmp, &wrap::no_progress).is_err() || !cmp.same {
        return Ok(false);
    }
    let mut rest = [0u8; 1];
    Ok(cmp.other.read(&mut rest)? == 0)
}

/// Writes `bytes` (plain) as the member at `address`, at any depth: packed again where it was
/// packed, rebuilt into every container above it. The first change of the top file keeps it as
/// it was under [`ORIGINALS`]. False when the member holds these bytes already.
pub fn write(root: &Path, address: &str, bytes: &[u8]) -> Result<bool, ArchiveError> {
    write_keeping(root, address, bytes, Keep::Original)
}

/// [`write`], keeping the top file's original as `keep` says.
pub fn write_keeping(
    root: &Path,
    address: &str,
    bytes: &[u8],
    keep: Keep,
) -> Result<bool, ArchiveError> {
    write_with(root, address, bytes, keep, &wrap::no_progress)
}

/// [`write_keeping`], reporting the packing and the members done to `progress` (false cancels
/// with [`ArchiveError::Cancelled`], the file left as it was).
pub fn write_with(
    root: &Path,
    address: &str,
    bytes: &[u8],
    keep: Keep,
    progress: wrap::Progress,
) -> Result<bool, ArchiveError> {
    Ok(write_noting(root, address, bytes, keep, progress)?.changed > 0)
}

/// [`write_with`], saying also which levels BLZ could not shrink ([`WriteReport`]): found while
/// writing, nothing opened again.
pub fn write_noting(
    root: &Path,
    address: &str,
    bytes: &[u8],
    keep: Keep,
    progress: wrap::Progress,
) -> Result<WriteReport, ArchiveError> {
    let p = member_path(address)?;
    if bytes.len() as u64 > MAX_MEMBER {
        return Err(refuse("the member would be larger than 64 MiB"));
    }
    let mut edit = Edit::default();
    edit.set(&p.segments, bytes.to_vec());
    write_edit(root, &p.file, &edit.members, keep, progress)
}

/// What a member write did: how many of the top file's own members changed, and the levels
/// (by full address, the top file by its name) that were BLZ-packed and are now stored as they
/// are because BLZ could not shrink their new bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WriteReport {
    pub changed: usize,
    pub stored_raw: BTreeSet<String>,
}

impl WriteReport {
    /// Whether `address` (a member written) or a level above it is stored raw now.
    pub fn stored_raw_at(&self, address: &str) -> bool {
        self.stored_raw.iter().any(|l| {
            address == l
                || address
                    .strip_prefix(l.as_str())
                    .is_some_and(|rest| rest.starts_with(address::JOIN))
        })
    }
}

/// Makes `edits` (by segment of the top file `file`) in one rewrite of the file, keeping its
/// original as `keep` says, reporting to `progress`.
fn write_edit(
    root: &Path,
    file: &str,
    edits: &BTreeMap<String, Edit>,
    keep: Keep,
    progress: wrap::Progress,
) -> Result<WriteReport, ArchiveError> {
    let full = checked(root, file)?;
    drop_stale_kinds(root, file);
    kept(root, file)?;
    if edits.is_empty() {
        return Ok(WriteReport::default());
    }
    let mut top = open_top(&full, file)?;
    let _known = lzchain::known(top.chain.as_ref());
    let budget = Budget::new(HELD);
    let b = bounds(&budget, progress);
    let mut replace = nested::apply_members(top.kind, &mut top.src, top.len, edits, 1, &b, file)?;
    if replace.is_empty() {
        return Ok(WriteReport::default());
    }
    let mut stored_raw = std::mem::take(&mut replace.raw);
    if rewrite_kept(root, file, &full, top, &replace, keep, progress)? {
        stored_raw.insert(file.to_string());
    }
    Ok(WriteReport {
        changed: replace.bytes.len(),
        stored_raw,
    })
}

/// Puts the member at `address` back from the top file's one original ([`original_of`]: kept
/// under [`ORIGINALS`] or as a tool's whole-file backup), rebuilding every container above it
/// and taking the original's bytes wherever a level comes out as it was. Once the file equals
/// the kept one, the kept file itself goes back in place (byte for byte, padding included) and is
/// no longer kept. False when nothing was kept or nothing changes.
pub fn restore(root: &Path, address: &str) -> Result<bool, ArchiveError> {
    restore_with(root, address, &[])
}

/// [`restore`] for the member at `address` and, in the same step, the members at `beside`: ones
/// of the same container that changed along with it. One after another they could leave the
/// container laid out anew; together they give the kept file back.
pub fn restore_with(root: &Path, address: &str, beside: &[String]) -> Result<bool, ArchiveError> {
    let p = member_path(address)?;
    let full = checked(root, &p.file)?;
    drop_stale_kinds(root, &p.file);
    let Some(backup) = first_original(root, &p.file)? else {
        return Ok(false);
    };
    // both walks share one budget: what they hold together is bounded
    let budget = Budget::new(2 * HELD);
    let (_, then) = open_levels(&backup, &p, &budget)?;
    let (top, now) = open_levels(&full, &p, &budget)?;
    let n = now.len();
    // the members beside it, as kept and as they are
    let (mut then_beside, mut now_beside) = (Vec::new(), Vec::new());
    for other in beside {
        let q = member_path(other)?;
        let above = |p: &address::Path| p.segments[..p.segments.len() - 1].to_vec();
        if q.file != p.file || above(&q) != above(&p) {
            return Err(refuse(format!("{other} is not beside {address}")));
        }
        for (from, list) in [(&backup, &mut then_beside), (&full, &mut now_beside)] {
            let (_, mut levels) = open_levels(from, &q, &budget)?;
            let leaf = levels.pop().expect("a member has a level");
            list.push((q.segments[n - 1].clone(), leaf.stored, leaf.member.stated));
        }
    }
    // the member's new stored bytes and how they are stored (a BG4's bit 31), level by level;
    // at its own level (`i`) those beside it too
    let one = |i: usize, bytes: Vec<u8>, how: Stated, beside: &[(String, Vec<u8>, Stated)]| {
        let segment = &p.segments[i];
        let mut w = Written {
            bytes: BTreeMap::from([(segment.clone(), bytes)]),
            stated: BTreeMap::from([(segment.clone(), how)]),
            raw: Default::default(),
        };
        for (segment, bytes, how) in beside.iter().filter(|_| i == n - 1) {
            w.bytes.insert(segment.clone(), bytes.clone());
            w.stated.insert(segment.clone(), *how);
        }
        w
    };
    let beside_changed = then_beside != now_beside;
    let mut new = then[n - 1].stored.clone();
    let mut how = then[n - 1].member.stated;
    for i in (1..n).rev() {
        let (holder_now, holder_then) = (&now[i - 1], &then[i - 1]);
        let back = new == then[i].stored;
        let same = !(i == n - 1 && beside_changed);
        let plain = if same && new == now[i].stored && how == now[i].member.stated {
            holder_now.plain().to_vec()
        } else {
            let replace = one(i, new, how, &then_beside);
            let mut out = Vec::new();
            let inner = &mut Cursor::new(holder_now.plain());
            replace.rebuild(now[i].kind, inner, &mut out, MAX_MEMBER)?;
            out
        };
        // the member back as it was, in a level that differs from its original only by the
        // member as written (a grown member lays the level out anew): the level goes back as
        // it was stored. Any other change of the level (its header, its padding) stays.
        let as_written = || {
            let (stored, stated) = (now[i].stored.clone(), now[i].member.stated);
            let replace = one(i, stored, stated, &now_beside);
            let mut out = Vec::new();
            let then = &mut Cursor::new(holder_then.plain());
            replace
                .rebuild(now[i].kind, then, &mut out, MAX_MEMBER)
                .is_ok()
                && out == holder_now.plain()
        };
        (new, how) = if plain == holder_then.plain() || (back && as_written()) {
            (holder_then.stored.clone(), holder_then.member.stated)
        } else if plain == holder_now.plain() {
            (holder_now.stored.clone(), holder_now.member.stated)
        } else {
            // a rebuilt container never reads as packed: no refusal needed
            match holder_now.wrap {
                Some(w) => {
                    let n = plain.len();
                    let packed = wrap::keep_header(w, &holder_now.stored, wrap::pack(w, plain)?);
                    let how = container::stored_as(w, n, &packed);
                    (packed, how)
                }
                None => (plain, holder_now.member.stated),
            }
        };
    }
    let (now_stored, then_stored) = (&now[0].stored, &then[0].stored);
    // the last change taken back: the kept file goes back as it is, no rewrite needed. Only when
    // the file differs from it in this member alone, as a member write makes it (a whole-file
    // edit elsewhere, in padding or the header, stays)
    let same = !(n == 1 && beside_changed);
    if new == *then_stored && how == then[0].member.stated {
        let only = if same && now_stored == then_stored && now[0].member.stated == how {
            Written::default()
        } else {
            one(0, now_stored.clone(), now[0].member.stated, &now_beside)
        };
        if only_these_differ(&full, open_top(&backup, &p.file)?, &only)? {
            drop(top);
            std::fs::rename(&backup, &full)?;
            prune(root, &backup, &p.file);
            return Ok(true);
        }
    }
    let changed = !same || new != *now_stored || how != now[0].member.stated;
    if changed {
        let replace = one(0, new, how, &then_beside);
        replace_file(&full, |w| {
            write_top(top, &replace, w, &wrap::no_progress).map(drop)
        })?;
    }
    Ok(changed)
}

/// Puts the top file `file` back whole as kept under [`ORIGINALS`] (moved, not read, so its
/// size does not matter): the way back for a whole container changed through its members. False
/// when nothing is kept there for `file` (then the caller's own restore applies).
pub fn restore_archive(root: &Path, file: &str) -> Result<bool, ArchiveError> {
    let full = checked(root, file)?;
    drop_stale_kinds(root, file);
    let backup = kept(root, file)?;
    if !starts_as_container(&backup) {
        return Ok(false);
    }
    std::fs::rename(&backup, &full)?;
    prune(root, &backup, file);
    Ok(true)
}

/// Whether the member at `address` differs from the top file's one original ([`original_of`]):
/// its content, unpacked (packed anew, the same content can be other bytes). A member found on
/// one side only has changed. False when nothing is kept.
pub fn changed(root: &Path, address: &str) -> Result<bool, ArchiveError> {
    let p = member_path(address)?;
    let full = checked(root, &p.file)?;
    let Some(backup) = first_original(root, &p.file)? else {
        return Ok(false);
    };
    // a member missing on a side (or a member there that holds no container to go into) is
    // absent there; any other fault is an error
    let last = |path: &Path| match open_member(path, &p) {
        Ok(level) => Ok(Some(level)),
        Err(ArchiveError::Missing(_)) => Ok(None),
        Err(e) => Err(e),
    };
    Ok(match (last(&full)?, last(&backup)?) {
        (Some(now), Some(then)) => now.stored != then.stored && now.plain() != then.plain(),
        (None, None) => false,
        _ => true,
    })
}

/// Whether the top file `file` differs from the one kept under [`ORIGINALS`], compared in
/// pieces (a GARC can be over 1 GB). False when nothing is kept there for it.
pub fn archive_changed(root: &Path, file: &str) -> Result<bool, ArchiveError> {
    let full = checked(root, file)?;
    let backup = kept(root, file)?;
    if !starts_as_container(&backup) {
        return Ok(false);
    }
    let (a, b) = (std::fs::metadata(&full)?, std::fs::metadata(&backup)?);
    if a.len() != b.len() {
        return Ok(true);
    }
    let mut x = BufReader::new(File::open(&full)?);
    let mut y = BufReader::new(File::open(&backup)?);
    Ok(!same_range(&mut x, 0, &mut y, 0, a.len())?)
}

/// The changed sub-files of an archive, by entry and sub-file, with their changed pack members.
pub type Changes = BTreeMap<(usize, usize), Vec<usize>>;

/// What differs from the archive's one original ([`original_of`]): every sub-file whose content
/// changed, keyed by entry and sub-file, with the pack members that changed (empty when it is no
/// pack in both, or too large to unpack). `None` when nothing is kept. See [`changes_until`].
pub fn changes(root: &Path, file: &str) -> Result<Option<Changes>, ArchiveError> {
    changes_until(root, file, &|| false)
}

/// [`changes`], stopping with [`ArchiveError::Cancelled`] once `stop` says so. The tables are
/// compared first: a sub-file whose size differs (or that one side lacks) is changed without a
/// byte compare and only unpacked (bounded by [`MAX_MEMBER`]) to tell a repacking from a change
/// and to name its pack members. Only sub-files of the same size are compared byte by byte, in
/// pieces, `stop` asked before each one: a same-size edit leaves the tables as they were.
pub fn changes_until(
    root: &Path,
    file: &str,
    stop: &dyn Fn() -> bool,
) -> Result<Option<Changes>, ArchiveError> {
    let full = checked(root, file)?;
    let Some(backup) = first_original(root, file)? else {
        return Ok(None);
    };
    if !starts_as_garc(&backup) {
        return Ok(None);
    }
    let (mut rn, gn) = open(&full)?;
    let (mut rb, gb) = open(&backup)?;
    let mut out = BTreeMap::new();
    // the tables first: which sub-files differ in size (or exist on one side only)
    let mut sized = Vec::new();
    let mut same_size = Vec::new();
    for (e, entry) in gn.entries.iter().enumerate() {
        for (k, sn) in entry.subs.iter().enumerate() {
            match gb.sub(e, k) {
                None => {
                    out.insert((e, k), Vec::new());
                }
                Some(sb) if sb.length == sn.length => same_size.push(((e, k), *sn, *sb)),
                Some(sb) => sized.push(((e, k), *sn, *sb)),
            }
        }
    }
    let mut differ = Vec::new();
    for (at, sn, sb) in same_size {
        if stop() {
            return Err(ArchiveError::Cancelled);
        }
        let same = same_range_until(
            &mut rn,
            gn.data_offset() + sn.start,
            &mut rb,
            gb.data_offset() + sb.start,
            sn.length,
            stop,
        )?;
        if !same {
            differ.push((at, sn, sb));
        }
    }
    sized.extend(differ);
    sized.sort_by_key(|(at, ..)| *at);
    for ((e, k), sn, sb) in sized {
        if stop() {
            return Err(ArchiveError::Cancelled);
        }
        if sn.length > MAX_MEMBER || sb.length > MAX_MEMBER {
            out.insert((e, k), Vec::new());
            continue;
        }
        let now = unpack(garc::read_sub(&mut rn, &gn, e, k)?);
        let then = unpack(garc::read_sub(&mut rb, &gb, e, k)?);
        let (Ok((now, _)), Ok((then, _))) = (now, then) else {
            out.insert((e, k), Vec::new());
            continue;
        };
        if now == then {
            continue;
        }
        let members = match (pack(&now), pack(&then)) {
            (Some(pn), Some(pb)) => (0..pn.members.len().max(pb.members.len()))
                .filter(|&m| {
                    let a = pn.members.get(m).map(|r| &now[r.clone()]);
                    let b = pb.members.get(m).map(|r| &then[r.clone()]);
                    a != b
                })
                .collect(),
            _ => Vec::new(),
        };
        out.insert((e, k), members);
    }
    Ok(Some(out))
}

/// The container at `address` (a top file, or a member at any depth): its kind, its members as
/// [`container::list`] gives them and their [`container::padding`]. A top file is read in place
/// (a packed one unpacked whole, at most [`MAX_MEMBER`]); a member is read and unpacked whole.
/// One that holds no container is [`container::none_found`].
pub fn open_container(root: &Path, address: &str) -> Result<Opened, ArchiveError> {
    let p = address::split(address).ok_or_else(|| refuse(format!("{address} is no address")))?;
    let full = checked(root, &p.file)?;
    let mut shared = None;
    let listed;
    let (kind, len, mut src, streamed) = if p.segments.is_empty() {
        // the state of the file before it is read: a walk handed the unpacked top checks it
        let key = file_key(&full);
        let mut top = open_top(&full, &p.file)?;
        listed = top.listed.take();
        let streamed = top.packed.is_none() && streams(top.kind);
        if let (Some((wrap, _)), Source::Bytes(c)) = (&top.packed, &top.src) {
            shared = Some(SharedTop {
                file: p.file.clone(),
                key,
                kind: top.kind,
                len: top.len,
                wrap: *wrap,
                plain: c.get_ref().clone(),
            });
        }
        (top.kind, top.len, top.src, streamed)
    } else {
        let p = member_path(address)?;
        let level = open_member(&full, &p)?;
        let parent = level.kind;
        let plain = level.into_plain();
        let len = plain.len() as u64;
        let (kind, chain) = container::detect_whole(&plain, None, Some(parent))
            .ok_or_else(|| container::none_found(address))?;
        listed = chain.as_ref().map(lzchain::members);
        (kind, len, Source::bytes(plain), false)
    };
    let members = match listed {
        Some(members) => members,
        None => container::list(kind, &mut src, len)?,
    };
    let padding = container::padding(kind, &members);
    Ok(Opened {
        kind,
        len,
        streamed,
        members,
        padding,
        src,
        shared,
    })
}

/// A container opened by [`open_container`], its members read one by one.
pub struct Opened {
    pub kind: Kind,
    /// Its length (unpacked).
    pub len: u64,
    /// Whether a write streams it back with no 64 MiB limit: an unpacked GARC or BG4 top file.
    /// Any other container is rebuilt in memory, at most [`MAX_MEMBER`].
    pub streamed: bool,
    pub members: Vec<Member>,
    /// The padding its members may carry ([`container::padding`]).
    pub padding: usize,
    src: Source,
    /// A packed top file's plain bytes, for a walk of it ([`Opened::shared_top`]).
    shared: Option<SharedTop>,
}

/// The plain bytes of a packed top file that [`open_container`] unpacked, handed to a walk of
/// the same file ([`walk_shared`]) so it is not unpacked again.
#[derive(Clone)]
pub struct SharedTop {
    file: String,
    /// The file's state before it was read: a walk of another state opens it anew.
    key: Option<(u64, u64, u32)>,
    kind: Kind,
    len: u64,
    wrap: Wrap,
    plain: Shared,
}

impl Opened {
    /// The plain bytes of the packed top file this is, shared (nothing copied); None for a
    /// plain top file, which a walk reads in place, and for a member.
    pub fn shared_top(&self) -> Option<SharedTop> {
        self.shared.clone()
    }

    /// The stored bytes of `m` (one of [`Opened::members`]), refused past [`MAX_MEMBER`].
    pub fn stored(&mut self, m: &Member) -> Result<Vec<u8>, ArchiveError> {
        if m.len() > MAX_MEMBER {
            return Err(refuse(format!("{} is larger than 64 MiB", m.segment)));
        }
        container::read(self.kind, &mut self.src, m)
    }

    /// The stored bytes of `m` from `from` on, at most `n` of them (fewer where `m` ends): a
    /// member's head or tail without the rest.
    pub fn stored_part(
        &mut self,
        m: &Member,
        from: u64,
        n: usize,
    ) -> Result<Vec<u8>, ArchiveError> {
        let start = m.range.start.saturating_add(from).min(m.range.end);
        let end = start.saturating_add(n as u64).min(m.range.end);
        Ok(read_range(&mut self.src, start..end)?)
    }

    /// The plain bytes of `m` and how they were packed: unpacked by
    /// [`container::unwrap_member`]'s rule, its claimed size checked first.
    pub fn plain(&mut self, m: &Member) -> Result<(Option<Wrap>, Vec<u8>), ArchiveError> {
        let stored = self.stored(m)?;
        plain_of(self.padding, m.stated, stored)
    }
}

/// `stored` (a member of a container whose members carry `padding` bytes, its table saying
/// `stated` of it) unpacked when it is packed, its claimed size checked against [`MAX_MEMBER`]
/// before anything is unpacked.
fn plain_of(
    padding: usize,
    stated: Stated,
    stored: Vec<u8>,
) -> Result<(Option<Wrap>, Vec<u8>), ArchiveError> {
    container::plain_member(padding, stated, stored, MAX_MEMBER)
}

/// The container at `address` and its members, as [`open_container`] gives them, but a top
/// file is read from its header and tables only: a packed one is unpacked only as far as its
/// tables run.
pub fn list(root: &Path, address: &str) -> Result<(Kind, Vec<Member>), ArchiveError> {
    let p = address::split(address).ok_or_else(|| refuse(format!("{address} is no address")))?;
    if !p.segments.is_empty() {
        let opened = open_container(root, address)?;
        return Ok((opened.kind, opened.members));
    }
    let full = checked(root, &p.file)?;
    let mut f = BufReader::new(File::open(&full)?);
    let len = f.seek(SeekFrom::End(0))?;
    f.seek(SeekFrom::Start(0))?;
    let mut stored = top_head(&mut f, len)?;
    let tail = last_bytes(&mut f, len)?;
    if let Some(kind) = container::detect_file(&stored, len, Some(&p.file), None, &tail) {
        f.seek(SeekFrom::Start(0))?;
        return Ok((kind, container::list(kind, &mut f, len)?));
    }
    if let Some(why) = cpk::refused(&stored) {
        return Err(ArchiveError::format("CPK", format!("{}: {why}", p.file)));
    }
    let none = || container::none_found(&p.file);
    // BLZ is read from the end (its raw start may show any type byte): the whole file, unpacked
    // as an open does
    if len <= MAX_MEMBER && ends_as_blz(&mut f, len)? {
        let head = stored.len();
        f.seek(SeekFrom::Start(head as u64))?;
        f.read_to_end(&mut stored)?;
        match packed_top(&p.file, &stored) {
            Ok((kind, _, plain, chain)) => {
                if let Some(c) = chain {
                    return Ok((kind, lzchain::members(&c)));
                }
                let n = plain.len() as u64;
                return Ok((kind, container::list(kind, &mut Cursor::new(&plain), n)?));
            }
            // a start with a type byte may still list from its first bytes
            Err(e) if wrap::by_type(&stored).is_none() => return Err(e),
            Err(_) => stored.truncate(head),
        }
    }
    let cached = || {
        WalkCache::open(root, &p.file, file_key(&full))
            .get(&p.file, len)
            .and_then(|u| u.streams.clone())
    };
    if wrap::by_type(&stored).is_some_and(wrap::may_chain)
        && let Some(c) = chain_at(&mut f, len, cached().as_deref())?
    {
        return Ok((Kind::LzChain, lzchain::members(&c)));
    }
    // a 0x60 start that cannot be a whole Camelot stream by its length and last bytes is none:
    // its prefix may decode far without telling
    if wrap::by_type(&stored) == Some(Wrap::Camelot)
        && !camelot::may_be_whole_at(&stored, &tail, len)
    {
        return Err(none());
    }
    let n = wrap::plain_len(&stored).filter(|&n| n > 0 && n <= MAX_MEMBER);
    let (Some(n), true, Ok(whole)) = (n, wrap::by_type(&stored).is_some(), usize::try_from(len))
    else {
        return Err(none());
    };
    let mut limit = 64usize << 10;
    loop {
        let Some(plain) = packed_prefix(&mut f, &mut stored, whole, limit)? else {
            return Err(none());
        };
        let all = plain.len() as u64 >= n;
        if let Some(kind) = container::detect_at(&plain, n, Some(&p.file), None) {
            match container::list(kind, &mut Cursor::new(&plain), n) {
                Ok(members) => return Ok((kind, members)),
                Err(e) if all => return Err(e),
                Err(_) => {}
            }
        } else if all {
            // a packed LZ chain: its streams are found in its whole plain bytes
            return chain_of(&plain)
                .map(|c| (Kind::LzChain, lzchain::members(&c)))
                .ok_or_else(none);
        }
        if limit as u64 >= n {
            return Err(none());
        }
        limit = limit.saturating_mul(4);
    }
}

/// The LZ chain the top file `f` (`len` bytes, at most [`MAX_MEMBER`]) is: by the streams a walk
/// kept (`cached`, [`lzchain::from_streams_at`]: only their first bytes and gaps are read), else,
/// a chain having no table, only a file whose head shows one ([`chain_probe`]) is read whole and
/// checked in full ([`chain_of`]).
fn chain_at(
    f: &mut (impl Read + Seek),
    len: u64,
    cached: Option<&[(u64, u64)]>,
) -> std::io::Result<Option<lzchain::Chain>> {
    if len > MAX_MEMBER {
        return Ok(None);
    }
    if let Some(s) = cached {
        let ranges: Vec<_> = s.iter().map(|&(a, b)| a..b).collect();
        if let Some(c) = lzchain::from_streams_at(f, len, &ranges) {
            return Ok(Some(c));
        }
    }
    let Some(mut b) = chain_probe(f, &[], len)? else {
        return Ok(None);
    };
    f.seek(SeekFrom::Start(b.len() as u64))?;
    f.read_to_end(&mut b)?;
    Ok(chain_of(&b))
}

/// The first `limit` unpacked bytes of the packed file `f` (`whole` bytes, its first ones in
/// `stored`), reading on into `stored` as far as they take; None when they do not unpack. A CX LH
/// stream with sound trees but longer codes than its encoder writes (more stored bytes than
/// [`wrap::stored_for`] allows) is read on in doubling steps; any other stream fails at once.
fn packed_prefix(
    f: &mut (impl Read + Seek),
    stored: &mut Vec<u8>,
    whole: usize,
    limit: usize,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut want = wrap::stored_for(stored, whole, limit).min(whole);
    loop {
        if stored.len() < want {
            f.seek(SeekFrom::Start(stored.len() as u64))?;
            f.by_ref()
                .take((want - stored.len()) as u64)
                .read_to_end(stored)?;
        }
        if let Some((_, plain)) = wrap::head(stored, whole, limit) {
            return Ok(Some(plain));
        }
        // only a sound CX LH start can have run short; anything else is broken
        let short_lh = wrap::by_type(stored) == Some(Wrap::Lh) && lh::looks_lh(stored, whole);
        if short_lh && want < whole && (want as u64) < 4 * MAX_MEMBER {
            want = want.saturating_mul(2).min(whole);
        } else {
            return Ok(None);
        }
    }
}

/// Every member, at any depth, whose content differs from the top file `file`'s one original
/// ([`original_of`]), by its full address: a changed member's containers are in it too, up to
/// the top file's own members. `None` when nothing is kept. A GARC's own sub-files are found as
/// [`changes_until`] finds them (tables first, a large archive never loaded); below that,
/// containers of the same kind on both sides are compared member by member, each at most
/// [`MAX_MEMBER`], down to [`container::MAX_DEPTH`] levels. Stops with
/// [`ArchiveError::Cancelled`] once `stop` says so.
pub fn changed_addresses_until(
    root: &Path,
    file: &str,
    stop: &dyn Fn() -> bool,
) -> Result<Option<BTreeSet<String>>, ArchiveError> {
    changed_within(root, file, stop, 2 * HELD)
}

/// [`changed_addresses_until`] with the levels of both sides holding at most `cap` bytes
/// together: a member that would unpack past it counts as changed when its stored bytes differ,
/// and is not gone into.
fn changed_within(
    root: &Path,
    file: &str,
    stop: &dyn Fn() -> bool,
    cap: u64,
) -> Result<Option<BTreeSet<String>>, ArchiveError> {
    let full = checked(root, file)?;
    let Some(backup) = first_original(root, file)? else {
        return Ok(None);
    };
    let mut out = BTreeSet::new();
    if starts_as_garc(&full) && starts_as_garc(&backup) {
        let Some(subs) = changes_until(root, file, stop)? else {
            return Ok(None);
        };
        let (mut rn, gn) = open(&full)?;
        let (mut rb, gb) = open(&backup)?;
        for &(e, k) in subs.keys() {
            let here = format!("{file}{}{}", address::JOIN, address::garc_segment(e, k));
            out.insert(here.clone());
            let (Some(sn), Some(sb)) = (gn.sub(e, k), gb.sub(e, k)) else {
                continue;
            };
            if sn.length > MAX_MEMBER || sb.length > MAX_MEMBER {
                continue;
            }
            let now = container::plain_member(
                0,
                Stated::Unsaid,
                garc::read_sub(&mut rn, &gn, e, k)?,
                cap,
            );
            let Ok((_, now)) = now else {
                continue;
            };
            let room = cap.saturating_sub(now.len() as u64);
            let then = container::plain_member(
                0,
                Stated::Unsaid,
                garc::read_sub(&mut rb, &gb, e, k)?,
                room,
            );
            if let Ok((_, then)) = then {
                let held = (now.len() + then.len()) as u64;
                let mut d = Diff {
                    out: &mut out,
                    stop,
                    cap,
                };
                d.plain(Kind::Garc, &now, &then, &here, 2, held)?;
            }
        }
        return Ok(Some(out));
    }
    let (Ok(mut now), Ok(mut then)) = (open_top(&full, file), open_top(&backup, file)) else {
        return Ok(Some(out));
    };
    if now.kind == then.kind {
        let (kind, an, bn) = (now.kind, now.len, then.len);
        // a packed top file is held in memory on both sides
        let held = [&now, &then]
            .iter()
            .filter(|t| t.packed.is_some() || t.kind == Kind::LzChain)
            .map(|t| t.len)
            .sum();
        let mut d = Diff {
            out: &mut out,
            stop,
            cap,
        };
        // a chain's streams as each side's own full check found them
        let side = |t: &mut Top| {
            t.listed
                .take()
                .or_else(|| t.chain.as_ref().map(lzchain::members))
        };
        let (ln, lb) = (side(&mut now), side(&mut then));
        d.members(
            kind,
            (&mut now.src, an, ln),
            (&mut then.src, bn, lb),
            file,
            1,
            held,
        )?;
    }
    Ok(Some(out))
}

/// One side of a compare ([`Diff::members`]): its container's reader and length, and its
/// members when they are known already (an LZ chain's streams, found by that side's full check).
type Side<'a, R> = (&'a mut R, u64, Option<Vec<Member>>);

/// A compare of two sides member by member: the changed addresses, the stop asked between
/// members, and what the levels of both sides may hold together.
struct Diff<'a> {
    out: &'a mut BTreeSet<String>,
    stop: &'a dyn Fn() -> bool,
    cap: u64,
}

impl Diff<'_> {
    /// [`Diff::members`] of two members' plain bytes, when both hold a container of the same
    /// kind (told as members of a `parent` container); `held` counts what the levels above and
    /// these two hold.
    fn plain(
        &mut self,
        parent: Kind,
        now: &[u8],
        then: &[u8],
        at: &str,
        depth: usize,
        held: u64,
    ) -> Result<(), ArchiveError> {
        let (an, bn) = (now.len() as u64, then.len() as u64);
        let detect = |b: &[u8]| container::detect_whole(b, None, Some(parent));
        match (detect(now), detect(then)) {
            // each side's chain lists that side: its own full check, never the other's
            (Some((a, cn)), Some((b, cb))) if a == b => self.members(
                a,
                (&mut Cursor::new(now), an, cn.as_ref().map(lzchain::members)),
                (
                    &mut Cursor::new(then),
                    bn,
                    cb.as_ref().map(lzchain::members),
                ),
                at,
                depth,
                held,
            ),
            _ => Ok(()),
        }
    }

    /// Adds the address of every member of the `kind` container `at` (level `depth`) that
    /// differs between `now` and `then` (each a reader and its length), going into the members
    /// that are containers on both sides while the levels hold no more than the cap (`held` so
    /// far). A member on one side only has changed; a member that does not read (too large, or
    /// not unpacking within the cap) counts as changed when its stored bytes differ.
    fn members(
        &mut self,
        kind: Kind,
        now: Side<'_, impl Read + Seek>,
        then: Side<'_, impl Read + Seek>,
        at: &str,
        depth: usize,
        held: u64,
    ) -> Result<(), ArchiveError> {
        if depth > container::MAX_DEPTH {
            return Ok(());
        }
        let (rn, ln, listed_n) = now;
        let (rb, lb, listed_b) = then;
        let mn = listed_n.map_or_else(|| container::list(kind, rn, ln), Ok);
        let mb = listed_b.map_or_else(|| container::list(kind, rb, lb), Ok);
        let (Ok(mn), Ok(mb)) = (mn, mb) else {
            return Ok(());
        };
        let (pn, pb) = (container::padding(kind, &mn), container::padding(kind, &mb));
        let before: BTreeMap<&str, &Member> = mb.iter().map(|m| (m.segment.as_str(), m)).collect();
        let here = |segment: &str| format!("{at}{}{segment}", address::JOIN);
        for m in mn.iter().filter(|m| m.is_addressable()) {
            if (self.stop)() {
                return Err(ArchiveError::Cancelled);
            }
            let Some(b) = before.get(m.segment.as_str()) else {
                self.out.insert(here(&m.segment));
                continue;
            };
            if m.len() != b.len() && (m.len() > MAX_MEMBER || b.len() > MAX_MEMBER) {
                self.out.insert(here(&m.segment));
                continue;
            }
            if m.len() > MAX_MEMBER {
                continue;
            }
            let sn = container::read(kind, rn, m)?;
            let sb = container::read(kind, rb, b)?;
            if sn == sb {
                continue;
            }
            let room = self.cap.saturating_sub(held).min(MAX_MEMBER);
            let x = container::plain_member(pn, m.stated, sn, room);
            let left = room.saturating_sub(x.as_ref().map_or(0, |(_, x)| x.len() as u64));
            let y = container::plain_member(pb, b.stated, sb, left);
            let (Ok((_, x)), Ok((_, y))) = (x, y) else {
                self.out.insert(here(&m.segment));
                continue;
            };
            if x == y {
                continue;
            }
            self.out.insert(here(&m.segment));
            let more = held + (x.len() + y.len()) as u64;
            self.plain(kind, &x, &y, &here(&m.segment), depth + 1, more)?;
        }
        let segments: BTreeSet<&str> = mn.iter().map(|m| m.segment.as_str()).collect();
        for b in mb.iter().filter(|b| b.is_addressable()) {
            if !segments.contains(b.segment.as_str()) {
                self.out.insert(here(&b.segment));
            }
        }
        Ok(())
    }
}

/// Writes the plain bytes of several sub-files of the GARC `file` at once (keyed by entry and
/// sub-file): each packed again if it was packed, the archive rewritten once and kept once under
/// [`ORIGINALS`] on its first change (as [`write`] does for one member). Sub-files that hold
/// these bytes already are left as they are. Returns how many changed.
pub fn write_many(
    root: &Path,
    file: &str,
    replace: &BTreeMap<(usize, usize), Vec<u8>>,
) -> Result<usize, ArchiveError> {
    write_many_members(root, file, replace, &BTreeMap::new())
}

/// [`write_many`] with pack members too: `members` holds, per sub-file, the new plain bytes of
/// some of the members of the pack inside it. Each pack is rebuilt once (on top of the bytes
/// `replace` gives for it, if any) and the archive is rewritten once, so a failure leaves the
/// archive as it was.
pub fn write_many_members(
    root: &Path,
    file: &str,
    replace: &BTreeMap<(usize, usize), Vec<u8>>,
    members: &BTreeMap<(usize, usize), BTreeMap<usize, Vec<u8>>>,
) -> Result<usize, ArchiveError> {
    write_many_keeping(root, file, replace, members, Keep::Original)
}

/// [`write_many_members`], keeping the archive's original as `keep` says.
pub fn write_many_keeping(
    root: &Path,
    file: &str,
    replace: &BTreeMap<(usize, usize), Vec<u8>>,
    members: &BTreeMap<(usize, usize), BTreeMap<usize, Vec<u8>>>,
    keep: Keep,
) -> Result<usize, ArchiveError> {
    let mut edits: BTreeMap<String, Edit> = BTreeMap::new();
    for (&(entry, sub), bytes) in replace {
        edits
            .entry(address::garc_segment(entry, sub))
            .or_default()
            .bytes = Some(bytes.clone());
    }
    for (&(entry, sub), ms) in members {
        let edit = edits.entry(address::garc_segment(entry, sub)).or_default();
        for (m, bytes) in ms {
            edit.set(&[m.to_string()], bytes.clone());
        }
    }
    Ok(write_edit(root, file, &edits, keep, &wrap::no_progress)?.changed)
}

/// Writes the plain bytes of several members of one top file at once, each keyed by its full
/// address (at any depth): every container on the way rebuilt once, the top file rewritten once
/// and kept once under [`ORIGINALS`] on its first change, as `keep` says. Returns how many of the
/// top file's own members changed; the addresses must share one top file, and two spellings of
/// one member are refused. `progress` hears of the packing and the members done (false cancels).
pub fn write_all(
    root: &Path,
    writes: &BTreeMap<String, Vec<u8>>,
    keep: Keep,
    progress: wrap::Progress,
) -> Result<usize, ArchiveError> {
    Ok(write_all_noting(root, writes, keep, progress)?.changed)
}

/// [`write_all`], saying also which levels BLZ could not shrink ([`WriteReport`]): found while
/// writing, nothing opened again.
pub fn write_all_noting(
    root: &Path,
    writes: &BTreeMap<String, Vec<u8>>,
    keep: Keep,
    progress: wrap::Progress,
) -> Result<WriteReport, ArchiveError> {
    let mut file: Option<String> = None;
    let mut edit = Edit::default();
    for (at, bytes) in writes {
        let p = member_path(at)?;
        if file.as_ref().is_some_and(|f| *f != p.file) {
            return Err(refuse(format!(
                "{at} is not in {}",
                file.unwrap_or_default()
            )));
        }
        if bytes.len() as u64 > MAX_MEMBER {
            return Err(refuse(format!("{at} would be larger than 64 MiB")));
        }
        edit.set(&p.segments, bytes.clone());
        file = Some(p.file);
    }
    match file {
        Some(file) => write_edit(root, &file, &edit.members, keep, progress),
        None => Ok(WriteReport::default()),
    }
}

/// Whether the file at `path` starts as a container, plain or packed (from its first bytes; a
/// packed one unpacked only that far).
fn starts_as_container(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let Ok(len) = f.metadata().map(|m| m.len()) else {
        return false;
    };
    let size = usize::try_from(len).unwrap_or(usize::MAX);
    let Ok(mut head) = wrap::read_head(&mut f, 0x40, size, path.to_str()) else {
        return false;
    };
    // a 0x40 start that cannot be CX LH ("@" text) is read no further
    let lh_start = wrap::by_type(&head) == Some(Wrap::Lh);
    let want = if lh_start && lh::head_need(&head, size).is_none() {
        head.len()
    } else {
        wrap::stored_for(&head, size, container::HEAD)
    };
    if (&mut f)
        .take(want.saturating_sub(head.len()) as u64)
        .read_to_end(&mut head)
        .is_err()
    {
        return false;
    }
    if read_table(&mut f, &mut head, len).is_err() {
        return false;
    }
    let name = path.to_str();
    if container::detect_at(&head, len, name, None).is_some() {
        return true;
    }
    // an LZ chain shows by the head probe of a listing, over the first MiB at most
    if wrap::by_type(&head).is_some_and(wrap::may_chain)
        && (wrap::chain_by_head(&head, len).is_some()
            || (head.len() as u64) < wrap::CHAIN_PROBE.min(len)
                && chain_probe(&mut f, &head, len).is_ok_and(|p| p.is_some()))
    {
        return true;
    }
    let Ok(whole) = usize::try_from(len) else {
        return false;
    };
    let Some((w, plain)) = wrap::head(&head, whole, container::HEAD) else {
        return false;
    };
    wrap::unpacked_len(w, &head)
        .is_some_and(|n| container::detect_at(&plain, n, name, None).is_some())
}

/// The first bytes of `f` (`len` bytes, its first ones in `head`) when they show an LZ chain
/// ([`wrap::chain_by_head`]): read in growing steps from 64 KiB, only as far as the first stream
/// runs, and never past [`wrap::CHAIN_PROBE`].
fn chain_probe(
    f: &mut (impl Read + Seek),
    head: &[u8],
    len: u64,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut probe = head.to_vec();
    let mut want = 64u64 << 10;
    loop {
        let want_now = want.min(wrap::CHAIN_PROBE).min(len);
        if (probe.len() as u64) < want_now {
            f.seek(SeekFrom::Start(probe.len() as u64))?;
            f.by_ref()
                .take(want_now - probe.len() as u64)
                .read_to_end(&mut probe)?;
        }
        if wrap::chain_by_head(&probe, len).is_some() {
            return Ok(Some(probe));
        }
        // the first stream ended inside the probe and no chain follows, or no more is read
        let ended = match probe.first() {
            Some(0x10) => lz10::validate(&probe).is_ok(),
            Some(0x11) => lz11::validate(&probe).is_ok(),
            _ => true,
        };
        if ended || want_now >= wrap::CHAIN_PROBE.min(len) || (probe.len() as u64) < want_now {
            return Ok(None);
        }
        want = want.saturating_mul(4);
    }
}

fn starts_as_garc(path: &Path) -> bool {
    let mut magic = [0u8; 4];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && &magic == b"CRAG"
}

fn same_range(
    a: &mut BufReader<File>,
    at_a: u64,
    b: &mut BufReader<File>,
    at_b: u64,
    n: u64,
) -> Result<bool, ArchiveError> {
    same_range_until(a, at_a, b, at_b, n, &|| false)
}

/// [`same_range`], stopping with [`ArchiveError::Cancelled`] between pieces once `stop` says so.
fn same_range_until(
    a: &mut BufReader<File>,
    at_a: u64,
    b: &mut BufReader<File>,
    at_b: u64,
    n: u64,
    stop: &dyn Fn() -> bool,
) -> Result<bool, ArchiveError> {
    const PIECE: u64 = 64 << 10;
    a.seek(SeekFrom::Start(at_a))?;
    b.seek(SeekFrom::Start(at_b))?;
    let size = n.min(PIECE) as usize;
    let (mut x, mut y) = (vec![0u8; size], vec![0u8; size]);
    let mut left = n;
    while left > 0 {
        if stop() {
            return Err(ArchiveError::Cancelled);
        }
        let k = left.min(PIECE) as usize;
        a.read_exact(&mut x[..k])?;
        b.read_exact(&mut y[..k])?;
        if x[..k] != y[..k] {
            return Ok(false);
        }
        left -= k as u64;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{darc_bytes, garc_bytes, pack_bytes};
    use crate::walk_cache::SHORT;
    use crate::{lz10, lz11};

    const GARC: &str = "0000/romfs/a/0/0/0";

    #[test]
    fn a_blz_sub_file_is_compared_after_one_walk() {
        let plain = b"sub-file text, sub-file text, sub-file text ".repeat(40);
        let stored = crate::testing::blz_bytes(&plain);
        let (walks, _) = wrap::decoded_so_far();
        assert_eq!(unpack(stored).unwrap(), (plain, Some(Wrap::Blz)));
        assert_eq!(wrap::decoded_so_far().0 - walks, 1, "one walk");
        assert_eq!(
            unpack(b"plain".to_vec()).unwrap(),
            (b"plain".to_vec(), None)
        );
    }

    #[test]
    fn a_shared_top_is_walked_unless_the_file_changed() {
        use crate::testing::sarc_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let szs = |files: &[(&str, &[u8])]| crate::yaz0::compress(&sarc_bytes(false, 4, files));
        std::fs::write(root.join("t.szs"), szs(&[("a.bin", b"aaaa")])).unwrap();
        let seen = |top: Option<SharedTop>| {
            let mut out = Vec::new();
            let hooks = &mut Hooks {
                admit: &mut |_, _| true,
                listed: &mut |_, _, _, _| {},
                whole: true,
            };
            let (before, _) = wrap::unpacked_so_far();
            walk_shared(root, "t.szs", false, top, hooks, &mut |m| {
                out.push(m.address.to_string());
                Step::Skip
            })
            .unwrap();
            (out, wrap::unpacked_so_far().0 - before)
        };
        let shared = open_container(root, "t.szs").unwrap().shared_top();
        assert!(shared.is_some());
        assert_eq!(seen(shared.clone()), (vec!["t.szs::a.bin".to_string()], 0));
        assert_eq!(seen(None), (vec!["t.szs::a.bin".to_string()], 1));
        // another state of the file: the walk opens it anew
        std::fs::write(root.join("t.szs"), szs(&[("b.bin", b"b"), ("c.bin", b"c")])).unwrap();
        let (now, unpacks) = seen(shared);
        assert_eq!(now, ["t.szs::b.bin", "t.szs::c.bin"]);
        assert_eq!(unpacks, 1);
        // a plain top file shares nothing: it is read in place
        std::fs::write(
            root.join("p.sarc"),
            sarc_bytes(false, 4, &[("a.bin", b"a")]),
        )
        .unwrap();
        assert!(
            open_container(root, "p.sarc")
                .unwrap()
                .shared_top()
                .is_none()
        );
    }

    /// An LZ11 stream of `plain` made of literals only (`compress` would make another one).
    fn literal_lz11(plain: &[u8]) -> Vec<u8> {
        let mut out = vec![0x11];
        out.extend(&(plain.len() as u32).to_le_bytes()[..3]);
        for chunk in plain.chunks(8) {
            out.push(0);
            out.extend(chunk);
        }
        out
    }

    fn pack_plain() -> Vec<u8> {
        pack_bytes(b"PK", 4, &[b"first", b"second!", b"third"])
    }

    /// Entry 0 plain with odd extra padding, entry 1 a pack stored as literal-only LZ11, entry 2
    /// with two sub-files.
    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                vec![(0, b"plain entry".to_vec(), 8)],
                vec![(0, literal_lz11(&pack_plain()), 0)],
                vec![(0, b"sub zero".to_vec(), 0), (3, b"sub one".to_vec(), 0)],
            ],
        );
        let full = dir.path().join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, garc).unwrap();
        dir
    }

    fn at(rest: &str) -> String {
        format!("{GARC}::{rest}")
    }

    #[test]
    fn members_read_plain() {
        let dir = project();
        let root = dir.path();
        assert!(is_member(root, &at("0001::2")));
        assert!(!is_member(root, "0000/romfs/a/0/0/0"));
        assert_eq!(read(root, &at("0000")).unwrap(), b"plain entry");
        assert_eq!(read(root, &at("0001")).unwrap(), pack_plain());
        assert_eq!(read(root, &at("0001::1")).unwrap(), b"second!\0");
        assert_eq!(read(root, &at("0002.1")).unwrap(), b"sub one");
        for bad in ["0003", "0001::3", "0000::0", "0002.2"] {
            assert!(read(root, &at(bad)).is_err(), "{bad}");
        }
        assert!(read(root, "../x::0000").is_err());
    }

    #[test]
    fn a_packed_member_written_back_keeps_its_codec() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                vec![(0, lz10::compress(&pack_plain()), 0)],
                vec![(0, lz10::compress(b"loose loose loose"), 0)],
            ],
        );
        let full = root.join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, &garc).unwrap();
        assert_eq!(read(root, &at("0000::1")).unwrap(), b"second!\0");
        assert_eq!(read(root, &at("0001")).unwrap(), b"loose loose loose");
        // the same content is no change, a new one is LZ10 again
        assert!(!write(root, &at("0001"), b"loose loose loose").unwrap());
        assert_eq!(std::fs::read(&full).unwrap(), garc);
        assert!(write(root, &at("0000::1"), b"a much longer member").unwrap());
        assert!(write(root, &at("0001"), b"changed changed").unwrap());
        let mut r = BufReader::new(File::open(&full).unwrap());
        let g = garc::read_tables(&mut r).unwrap();
        for entry in [0, 1] {
            let stored = garc::read_sub(&mut r, &g, entry, 0).unwrap();
            assert_eq!(wrap::detect(&stored), Some(Wrap::Lz10), "entry {entry}");
        }
        assert_eq!(read(root, &at("0000::1")).unwrap(), b"a much longer member");
        assert_eq!(read(root, &at("0001")).unwrap(), b"changed changed");
        // a plain entry never takes bytes that would read as LZ10
        let dir = project();
        let sneaky = lz10::compress(b"sneaky sneaky");
        assert!(write(dir.path(), &at("0000"), &sneaky).is_err());
    }

    #[test]
    fn an_empty_write_to_a_packed_entry_is_stored_empty() {
        for packed in [
            lz10::compress(b"loose loose"),
            lz11::compress(b"loose loose"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let full = root.join(GARC);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(&full, garc_bytes(0x0400, 4, &[vec![(0, packed, 0)]])).unwrap();
            assert!(write(root, &at("0000"), b"").unwrap());
            let mut r = BufReader::new(File::open(&full).unwrap());
            let g = garc::read_tables(&mut r).unwrap();
            assert!(garc::read_sub(&mut r, &g, 0, 0).unwrap().is_empty());
            assert_eq!(read(root, &at("0000")).unwrap(), b"");
        }
    }

    #[test]
    fn a_member_written_rebuilds_pack_and_archive() {
        let dir = project();
        let root = dir.path();
        let before = std::fs::read(root.join(GARC)).unwrap();
        assert!(!write(root, &at("0001::1"), b"second!\0").unwrap());
        assert!(!root.join(ORIGINALS).join(GARC).exists(), "nothing changed");
        assert!(write(root, &at("0001::1"), b"a much longer member").unwrap());
        assert_eq!(
            std::fs::read(root.join(ORIGINALS).join(GARC)).unwrap(),
            before
        );
        assert_eq!(read(root, &at("0001::1")).unwrap(), b"a much longer member");
        assert_eq!(read(root, &at("0001::2")).unwrap(), b"third\0\0\0");
        assert_eq!(read(root, &at("0000")).unwrap(), b"plain entry");
        assert_eq!(read(root, &at("0002.1")).unwrap(), b"sub one");
        // packed again
        let mut r = BufReader::new(File::open(root.join(GARC)).unwrap());
        let g = garc::read_tables(&mut r).unwrap();
        assert!(lz11::is_lz11(&garc::read_sub(&mut r, &g, 1, 0).unwrap()));
        let names = std::fs::read_dir(root.join("0000/romfs/a/0/0"))
            .unwrap()
            .count();
        assert_eq!(names, 1, "no file left beside the archive");
    }

    #[test]
    fn two_members_changed_one_original() {
        let dir = project();
        let root = dir.path();
        let before = std::fs::read(root.join(GARC)).unwrap();
        assert!(write(root, &at("0000"), b"changed").unwrap());
        assert!(write(root, &at("0001::0"), b"other").unwrap());
        assert_eq!(
            std::fs::read(root.join(ORIGINALS).join(GARC)).unwrap(),
            before,
            "the archive as it was before the first change"
        );
        assert_eq!(
            read(&root.join(ORIGINALS), &at("0000")).unwrap(),
            b"plain entry"
        );
        assert!(restore(root, &at("0000")).unwrap());
        assert!(
            root.join(ORIGINALS).join(GARC).is_file(),
            "one member still changed"
        );
        assert_eq!(read(root, &at("0000")).unwrap(), b"plain entry");
        assert_eq!(read(root, &at("0001::0")).unwrap(), b"other\0\0\0");
    }

    #[test]
    fn restore_last_member_drops_the_original() {
        let dir = project();
        let root = dir.path();
        let before = std::fs::read(root.join(GARC)).unwrap();
        assert!(!restore(root, &at("0000")).unwrap(), "nothing kept");
        assert!(write(root, &at("0000"), b"changed and longer").unwrap());
        assert!(write(root, &at("0001::2"), b"x").unwrap());
        assert!(restore(root, &at("0001::2")).unwrap());
        assert!(restore(root, &at("0000")).unwrap());
        // the odd padding and the literal-only LZ11 come back byte for byte
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before);
        assert!(!root.join(ORIGINALS).join(GARC).exists());
        assert!(!restore(root, &at("0000")).unwrap());
    }

    #[test]
    #[cfg(unix)]
    fn a_whole_archive_goes_back_and_no_link_is_written_through() {
        let dir = project();
        let root = dir.path();
        let before = std::fs::read(root.join(GARC)).unwrap();
        assert!(!restore_archive(root, GARC).unwrap(), "nothing kept");
        // a link where the new archive is written first
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        std::os::unix::fs::symlink(&victim, temp_beside(&root.join(GARC), "new")).unwrap();
        assert!(write(root, &at("0000"), b"changed").unwrap());
        assert!(write(root, &at("0001::0"), b"other").unwrap());
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        assert!(restore_archive(root, GARC).unwrap());
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before);
        assert!(!root.join(ORIGINALS).join(GARC).exists());
    }

    #[test]
    fn a_plain_entry_is_stored_as_written_and_never_as_lz11() {
        let dir = project();
        let root = dir.path();
        assert!(write(root, &at("0000"), b"written plain").unwrap());
        let mut r = BufReader::new(File::open(root.join(GARC)).unwrap());
        let g = garc::read_tables(&mut r).unwrap();
        let stored = garc::read_sub(&mut r, &g, 0, 0).unwrap();
        assert_eq!(stored, b"written plain");
        assert!(!lz11::is_lz11(&stored));
        // bytes that would read back as LZ11 cannot go into a plain entry
        let before = std::fs::read(root.join(GARC)).unwrap();
        assert!(write(root, &at("0000"), &literal_lz11(b"sneaky")).is_err());
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before);
    }

    #[test]
    fn a_darc_member_with_a_numeric_name_is_no_garc_member() {
        let dir = project();
        let root = dir.path();
        std::fs::write(root.join("0000/romfs/x.arc"), b"darc\xff\xfe\x1c\x00").unwrap();
        // Task 8 ruling: a DARC member goes through `members` too (it was no member before)
        assert!(is_member(root, "0000/romfs/x.arc::0000"));
        assert!(read(root, "0000/romfs/x.arc::0000").is_err());
    }

    #[test]
    fn members_and_archives_tell_whether_they_changed() {
        let dir = project();
        let root = dir.path();
        assert!(!changed(root, &at("0001::1")).unwrap(), "nothing kept");
        assert!(!archive_changed(root, GARC).unwrap());
        assert!(write(root, &at("0001::1"), b"new").unwrap());
        assert!(changed(root, &at("0001::1")).unwrap());
        assert!(changed(root, &at("0001")).unwrap(), "the pack holding it");
        assert!(!changed(root, &at("0001::0")).unwrap());
        assert!(!changed(root, &at("0000")).unwrap());
        assert!(archive_changed(root, GARC).unwrap());
        assert!(restore(root, &at("0001::1")).unwrap());
        assert!(!changed(root, &at("0001::1")).unwrap());
        assert!(!archive_changed(root, GARC).unwrap());
        // a kept file that is no GARC is not this module's
        std::fs::create_dir_all(root.join(ORIGINALS).join("0000/romfs")).unwrap();
        std::fs::write(root.join(ORIGINALS).join("0000/romfs/y.bin"), b"y").unwrap();
        std::fs::write(root.join("0000/romfs/y.bin"), b"z").unwrap();
        assert!(!archive_changed(root, "0000/romfs/y.bin").unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_kept_archive_behind_a_link_out_of_the_project_is_refused() {
        let dir = project();
        let root = dir.path();
        let before = std::fs::read(root.join(GARC)).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let planted = outside.path().join("archive/original").join(GARC);
        std::fs::create_dir_all(planted.parent().unwrap()).unwrap();
        std::fs::write(&planted, b"CRAG planted").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join(".citrus")).unwrap();
        assert!(restore_archive(root, GARC).is_err());
        assert!(write(root, &at("0000"), b"changed").is_err());
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before);
        assert!(planted.is_file());
    }

    #[cfg(unix)]
    #[test]
    fn kept_files_gives_up_on_layered_links_in_the_originals() {
        // 17 folders, each with two links to the next: 2^17 paths without a file or a cycle
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join(ORIGINALS);
        for i in 0..17 {
            std::fs::create_dir_all(top.join(format!("d{i}"))).unwrap();
        }
        std::fs::create_dir_all(top.join("d17")).unwrap();
        for i in 0..17 {
            for link in ["a", "b"] {
                std::os::unix::fs::symlink(
                    format!("../d{}", i + 1),
                    top.join(format!("d{i}/{link}")),
                )
                .unwrap();
            }
        }
        std::fs::write(top.join("d17/x.bin"), b"x").unwrap();
        assert_eq!(kept_files(dir.path()), None);
    }

    #[test]
    fn kept_files_gives_up_past_its_folder_cap() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join(ORIGINALS);
        for i in 0..=MAX_KEPT_DIRS {
            std::fs::create_dir_all(top.join(format!("{i}"))).unwrap();
        }
        assert_eq!(kept_files(dir.path()), None);
    }

    #[cfg(unix)]
    #[test]
    fn kept_files_follows_a_link_to_a_folder_once() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join(ORIGINALS);
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(outside.join("in")).unwrap();
        std::fs::write(outside.join("in/x.bin"), b"x").unwrap();
        std::fs::create_dir_all(top.join("0000/romfs")).unwrap();
        std::os::unix::fs::symlink(&outside, top.join("0000/romfs/linked")).unwrap();
        let kept = kept_files(dir.path()).unwrap();
        assert!(kept.contains("0000/romfs/linked/in/x.bin"), "{kept:?}");
    }

    #[test]
    fn an_lz11_entry_with_the_same_content_is_unchanged() {
        let dir = project();
        let root = dir.path();
        assert!(write(root, &at("0001::0"), b"other").unwrap());
        assert!(write(root, &at("0001::0"), b"first\0\0\0").unwrap());
        // stored bytes differ (packed anew, the original is literal-only), the content does not
        assert!(!changed(root, &at("0001")).unwrap());
        assert!(!changed(root, &at("0001::0")).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_on_the_way_to_the_kept_archive_is_refused() {
        let dir = project();
        let root = dir.path();
        let outside = tempfile::tempdir().unwrap();
        let gone = outside.path().join("not-yet");
        std::os::unix::fs::symlink(&gone, root.join(".citrus")).unwrap();
        assert!(write(root, &at("0000"), b"changed").is_err());
        assert!(!gone.exists(), "nothing made through the link");
        assert_eq!(read(root, &at("0000")).unwrap(), b"plain entry");
    }

    #[test]
    fn changes_name_the_sub_files_and_members_that_differ() {
        let dir = project();
        let root = dir.path();
        assert_eq!(changes(root, GARC).unwrap(), None, "nothing kept");
        assert!(write(root, &at("0001::1"), b"new").unwrap());
        assert!(write(root, &at("0002.1"), b"sub one, longer").unwrap());
        let found = changes(root, GARC).unwrap().unwrap();
        assert_eq!(
            found,
            BTreeMap::from([((1, 0), vec![1]), ((2, 1), Vec::new())])
        );
        // packed anew to the same content: not a change
        assert!(restore(root, &at("0001::1")).unwrap());
        let found = changes(root, GARC).unwrap().unwrap();
        assert_eq!(found, BTreeMap::from([((2, 1), Vec::new())]));
    }

    #[test]
    fn write_many_members_rebuilds_each_pack_once() {
        let dir = project();
        let root = dir.path();
        let members = BTreeMap::from([(
            (1, 0),
            BTreeMap::from([(0, b"one".to_vec()), (1, b"two".to_vec())]),
        )]);
        assert_eq!(
            write_many_members(root, GARC, &BTreeMap::new(), &members).unwrap(),
            1
        );
        assert!(read(root, &at("0001::0")).unwrap().starts_with(b"one"));
        assert!(read(root, &at("0001::1")).unwrap().starts_with(b"two"));
        let missing = BTreeMap::from([((1, 0), BTreeMap::from([(9, b"x".to_vec())]))]);
        assert!(write_many_members(root, GARC, &BTreeMap::new(), &missing).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_garc_behind_a_linked_folder_out_of_the_project_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let outside = tempfile::tempdir().unwrap();
        let garc = garc_bytes(0x0400, 4, &[vec![(0, b"plain entry".to_vec(), 0)]]);
        std::fs::write(outside.path().join("0"), &garc).unwrap();
        std::fs::create_dir_all(root.join("0000/romfs/a/0")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("0000/romfs/a/0/0")).unwrap();
        assert!(write(root, &at("0000"), b"changed").is_err());
        let one = BTreeMap::from([((0, 0), b"changed".to_vec())]);
        assert!(write_many(root, GARC, &one).is_err());
        assert!(write_many_members(root, GARC, &one, &BTreeMap::new()).is_err());
        // a kept original planted for it is never put back out there
        let kept = root.join(ORIGINALS).join(GARC);
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(&kept, &garc).unwrap();
        assert!(restore(root, &at("0000")).is_err());
        assert!(restore_archive(root, GARC).is_err());
        assert_eq!(std::fs::read(outside.path().join("0")).unwrap(), garc);
        assert!(inside(root, GARC).is_err());
        assert!(inside(root, "0000/romfs/a/0/x").is_ok(), "not there yet");
    }

    #[test]
    fn a_member_restore_keeps_a_whole_file_edit_outside_the_sub_files() {
        let dir = project();
        let root = dir.path();
        let before = std::fs::read(root.join(GARC)).unwrap();
        // the hex editor's whole-file backup, then its edit in entry 0's odd padding
        let hex = root.join(".citrus/hex/original").join(GARC);
        std::fs::create_dir_all(hex.parent().unwrap()).unwrap();
        std::fs::write(&hex, &before).unwrap();
        let (_, g) = open(&root.join(GARC)).unwrap();
        let mut edited = before.clone();
        edited[(g.data_offset() + 15) as usize] = 0x42;
        std::fs::write(root.join(GARC), &edited).unwrap();
        assert!(write(root, &at("0001::0"), b"other").unwrap());
        assert!(!root.join(ORIGINALS).join(GARC).exists(), "one original");
        assert!(restore(root, &at("0001::0")).unwrap());
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), edited);
        assert!(hex.is_file(), "the hex edit still has its original");
    }

    #[test]
    fn a_refused_rewrite_keeps_no_original() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut garc = garc_bytes(
            0x0400,
            4,
            &[
                vec![(0, b"aaaa".to_vec(), 0)],
                vec![(0, b"bbbb".to_vec(), 0)],
            ],
        );
        // entry 1 overlaps entry 0: header 0x1C, FATO 0x14, FATB head 12, entry 0 (16), vector
        let at1 = 0x1C + 0x14 + 12 + 16 + 4;
        garc[at1..at1 + 12].copy_from_slice(&[0, 0, 0, 0, 4, 0, 0, 0, 4, 0, 0, 0]);
        let full = root.join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, &garc).unwrap();
        let err = write(root, &at("0001"), b"cccc").unwrap_err();
        assert!(matches!(err, ArchiveError::Unsupported(_)), "{err}");
        let one = BTreeMap::from([((1, 0), b"cccc".to_vec())]);
        assert!(write_many(root, GARC, &one).is_err());
        assert!(!root.join(ORIGINALS).join(GARC).exists());
        assert_eq!(first_original(root, GARC).unwrap(), None);
        assert_eq!(std::fs::read(&full).unwrap(), garc);
        let names = std::fs::read_dir(full.parent().unwrap()).unwrap().count();
        assert_eq!(names, 1, "no temp file left");
    }

    #[test]
    fn the_last_restore_leaves_no_empty_folders() {
        let dir = project();
        let root = dir.path();
        assert!(write(root, &at("0000"), b"changed").unwrap());
        assert!(restore(root, &at("0000")).unwrap());
        assert!(root.join(ORIGINALS).is_dir());
        assert_eq!(std::fs::read_dir(root.join(ORIGINALS)).unwrap().count(), 0);
        assert!(write(root, &at("0000"), b"changed").unwrap());
        assert!(restore_archive(root, GARC).unwrap());
        assert_eq!(std::fs::read_dir(root.join(ORIGINALS)).unwrap().count(), 0);
    }

    #[test]
    fn a_pack_too_large_is_refused_before_it_is_built() {
        let dir = project();
        let root = dir.path();
        let big = vec![1u8; 40 << 20];
        let members = BTreeMap::from([((1, 0), BTreeMap::from([(0, big.clone()), (1, big)]))]);
        let err = write_many_members(root, GARC, &BTreeMap::new(), &members).unwrap_err();
        assert!(err.to_string().contains("64 MiB"), "{err}");
    }

    #[test]
    fn a_stale_temp_file_goes_with_the_next_write() {
        let dir = project();
        let root = dir.path();
        let stale = temp_beside(&root.join(GARC), "new");
        std::fs::write(&stale, b"cut off").unwrap();
        assert!(write(root, &at("0000"), b"changed").unwrap());
        assert!(!stale.exists());
        assert_eq!(read(root, &at("0000")).unwrap(), b"changed");
    }

    #[test]
    fn a_loose_write_keeps_nothing() {
        let dir = project();
        let root = dir.path();
        assert!(write_keeping(root, &at("0000"), b"changed", Keep::Nothing).unwrap());
        let one = BTreeMap::from([((2, 1), b"x".to_vec())]);
        assert_eq!(
            write_many_keeping(root, GARC, &one, &BTreeMap::new(), Keep::Nothing).unwrap(),
            1
        );
        assert!(!root.join(".citrus").exists());
    }

    #[test]
    fn changes_stop_when_asked() {
        let dir = project();
        let root = dir.path();
        assert!(write(root, &at("0000"), b"changed").unwrap());
        assert!(changes_until(root, GARC, &|| true).is_err());
        assert!(changes_until(root, GARC, &|| false).unwrap().is_some());
    }

    #[test]
    fn write_many_rewrites_once_and_keeps_one_original() {
        let dir = project();
        let root = dir.path();
        let before = std::fs::read(root.join(GARC)).unwrap();
        let replace = BTreeMap::from([
            ((0, 0), b"plain entry".to_vec()),
            (
                (1, 0),
                pack_bytes(b"PK", 4, &[b"first", b"SECOND!", b"third"]),
            ),
            ((2, 1), b"sub one!".to_vec()),
        ]);
        // entry 0 holds these bytes already
        assert_eq!(write_many(root, GARC, &replace).unwrap(), 2);
        assert_eq!(
            std::fs::read(root.join(ORIGINALS).join(GARC)).unwrap(),
            before
        );
        assert_eq!(read(root, &at("0001::1")).unwrap(), b"SECOND!\0");
        assert_eq!(read(root, &at("0002.1")).unwrap(), b"sub one!");
        assert_eq!(read(root, &at("0000")).unwrap(), b"plain entry");
        let (mut r, g) = open(&root.join(GARC)).unwrap();
        assert!(
            lz11::is_lz11(&garc::read_sub(&mut r, &g, 1, 0).unwrap()),
            "packed again"
        );
        // a plain entry never takes bytes that read as LZ11
        let lz = BTreeMap::from([((0, 0), lz11::compress(b"x"))]);
        assert!(write_many(root, GARC, &lz).is_err());
        assert!(write_many(root, GARC, &BTreeMap::from([((9, 0), b"x".to_vec())])).is_err());
        assert_eq!(write_many(root, GARC, &BTreeMap::new()).unwrap(), 0);
    }

    /// Every file below `dir`, at any depth.
    fn files_below(dir: &Path) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for e in entries.flatten() {
            if e.file_type().unwrap().is_dir() {
                out.extend(files_below(&e.path()));
            } else {
                out.push(e.path());
            }
        }
        out
    }

    /// A project holding `bytes` as the GARC [`GARC`].
    fn project_with(entries: &[Vec<crate::testing::SubSpec>]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let full = dir.path().join(GARC);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, garc_bytes(0x0400, 4, entries)).unwrap();
        dir
    }

    /// A project holding `bytes` as the loose file `name` under its romfs.
    fn loose(name: &str, bytes: &[u8]) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let file = format!("0000/romfs/{name}");
        let full = dir.path().join(&file);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, bytes).unwrap();
        (dir, file)
    }

    fn stored_sub(root: &Path, entry: usize) -> Vec<u8> {
        let (mut r, g) = open(&root.join(GARC)).unwrap();
        garc::read_sub(&mut r, &g, entry, 0).unwrap()
    }

    #[test]
    fn nested_pack_reads_and_writes() {
        let inner = pack_bytes(b"IN", 4, &[b"x", b"yy"]);
        let outer = pack_bytes(b"PK", 4, &[b"a", &inner]);
        let dir = project_with(&[vec![(0, outer.clone(), 0)]]);
        let root = dir.path();
        let before = std::fs::read(root.join(GARC)).unwrap();
        assert!(is_member(root, &at("0000::1::1")));
        assert_eq!(read(root, &at("0000::1")).unwrap(), inner);
        assert_eq!(read(root, &at("0000::1::1")).unwrap(), b"yy\0\0");
        assert!(
            !write(root, &at("0000::1::1"), b"yy\0\0").unwrap(),
            "no change"
        );
        assert!(write(root, &at("0000::1::1"), b"a longer member").unwrap());
        assert_eq!(read(root, &at("0000::1::1")).unwrap(), b"a longer member\0");
        assert_eq!(read(root, &at("0000::1::0")).unwrap(), b"x\0\0\0");
        assert_eq!(read(root, &at("0000::0")).unwrap(), b"a\0\0\0");
        let now = read(root, &at("0000")).unwrap();
        let p = pack(&now).expect("the outer pack is whole");
        assert!(pack(&now[p.members[1].clone()]).is_some(), "the inner too");
        assert!(read(root, &at("0000::1::2")).is_err());
        assert!(read(root, &at("0000::0::0")).is_err(), "no container there");
        assert!(restore(root, &at("0000::1::1")).unwrap());
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before);
        assert!(!root.join(ORIGINALS).join(GARC).exists());
    }

    #[test]
    fn lz11_pack_member_opens() {
        // a 0x80 pack: the packed member carries up to 0x7F bytes of zeros after its stream
        let inner = pack_bytes(b"IN", 4, &[b"p", b"q"]);
        let outer = pack_bytes(b"PK", 0x80, &[b"first", &lz11::compress(&inner)]);
        let dir = project_with(&[vec![(0, outer, 0)]]);
        let root = dir.path();
        assert_eq!(read(root, &at("0000::1")).unwrap(), inner);
        assert_eq!(read(root, &at("0000::1::0")).unwrap(), b"p\0\0\0");
        assert!(write(root, &at("0000::1::0"), b"changed").unwrap());
        assert_eq!(read(root, &at("0000::1::0")).unwrap(), b"changed\0");
        assert_eq!(read(root, &at("0000::1::1")).unwrap(), b"q\0\0\0");
        let now = read(root, &at("0000")).unwrap();
        let p = pack(&now).unwrap();
        let member = &now[p.members[1].clone()];
        assert_eq!(wrap::detect_padded(member, 0x80), Some(Wrap::Lz11));
        assert_eq!(p.members[1].start % 0x80, 0, "alignment kept");
        // a plain member never takes bytes that would read as packed
        assert!(write(root, &at("0000::0"), &lz11::compress(b"sneaky sneaky")).is_err());
    }

    #[test]
    fn three_levels_write_fixes_every_parent() {
        let inner = pack_bytes(b"IN", 4, &[b"i0", b"i1"]);
        let outer = pack_bytes(b"PK", 4, &[b"first", &literal_lz11(&inner), b"third"]);
        let dir = project_with(&[
            vec![(0, b"untouched".to_vec(), 0)],
            vec![(0, literal_lz11(&outer), 0)],
            vec![(0, b"tail".to_vec(), 0)],
        ]);
        let root = dir.path();
        let before = std::fs::read(root.join(GARC)).unwrap();
        let (e0, e2) = (stored_sub(root, 0), stored_sub(root, 2));
        assert!(write(root, &at("0001::1::0"), b"a new inner member, longer").unwrap());
        assert_eq!(files_below(&root.join(".citrus")).len(), 1, "one original");
        assert_eq!(
            read(root, &at("0001::1::0")).unwrap(),
            b"a new inner member, longer\0\0"
        );
        assert_eq!(read(root, &at("0001::1::1")).unwrap(), b"i1\0\0");
        assert_eq!(read(root, &at("0001::0")).unwrap(), b"first\0\0\0");
        assert_eq!(read(root, &at("0001::2")).unwrap(), b"third\0\0\0");
        // every parent's sizes and offsets read back; the others are the very bytes
        assert_eq!(
            (stored_sub(root, 0), stored_sub(root, 2)),
            (e0.clone(), e2.clone())
        );
        let entry = stored_sub(root, 1);
        assert!(lz11::is_lz11(&entry), "the entry packed again");
        let outer_now = read(root, &at("0001")).unwrap();
        let p = pack(&outer_now).expect("the pack's offsets end at its length");
        assert_eq!(p.members.last().unwrap().end, outer_now.len());
        assert_eq!(&outer_now[p.members[0].clone()], b"first\0\0\0");
        assert!(
            lz11::is_lz11(&outer_now[p.members[1].clone()]),
            "the inner pack too"
        );
        // a second change under the same entry; restoring one rebuilds, the last puts all back
        assert!(write(root, &at("0001::1::1"), b"second change").unwrap());
        assert!(restore(root, &at("0001::1::0")).unwrap());
        assert_eq!(read(root, &at("0001::1::0")).unwrap(), b"i0\0\0");
        assert_eq!(
            read(root, &at("0001::1::1")).unwrap(),
            b"second change\0\0\0"
        );
        assert!(changed(root, &at("0001::1::1")).unwrap());
        assert!(!changed(root, &at("0001::1::0")).unwrap());
        assert_eq!(files_below(&root.join(".citrus")).len(), 1, "still kept");
        assert!(restore(root, &at("0001::1::1")).unwrap());
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before);
        assert!(files_below(&root.join(".citrus")).is_empty());
        assert!(!restore(root, &at("0001::1::1")).unwrap());
    }

    #[test]
    fn depth_limit_and_self_containing_stop() {
        // a DARC whose one file is the whole DARC: every level opens the same container
        let mut darc = darc_bytes(&[("a", vec![7; 8])]);
        let file = 0x1C + 12;
        let len = darc.len() as u32;
        darc[file + 4..file + 8].copy_from_slice(&0u32.to_le_bytes());
        darc[file + 8..file + 12].copy_from_slice(&len.to_le_bytes());
        let (dir, name) = loose("self.arc", &darc);
        let root = dir.path();
        let deep = |n: usize| format!("{name}{}", "::a".repeat(n));
        assert_eq!(read(root, &deep(8)).unwrap(), darc);
        for err in [
            read(root, &deep(9)).unwrap_err(),
            write(root, &deep(9), b"x").unwrap_err(),
            restore(root, &deep(9)).unwrap_err(),
            changed(root, &deep(9)).unwrap_err(),
        ] {
            assert!(err.to_string().contains("deeper than 8 levels"), "{err}");
        }
        let nine = BTreeMap::from([(deep(9), b"x".to_vec())]);
        assert!(write_all(root, &nine, Keep::Original, &wrap::no_progress).is_err());
        assert_eq!(std::fs::read(root.join(&name)).unwrap(), darc);
    }

    #[test]
    fn old_garc_addresses_still_work() {
        let dir = project();
        let root = dir.path();
        for a in ["0001", "1", "0001::2", "0002.1", "0002.0", "0001::2::0"] {
            assert!(is_member(root, &at(a)), "{a}");
        }
        assert_eq!(
            read(root, &at("1")).unwrap(),
            read(root, &at("0001")).unwrap()
        );
        assert_eq!(read(root, &at("0002.0")).unwrap(), b"sub zero");
        assert_eq!(read(root, &at("01::02")).unwrap(), b"third\0\0\0");
        assert!(write(root, &at("2.1"), b"changed").unwrap());
        assert_eq!(read(root, &at("0002.1")).unwrap(), b"changed");
        assert!(changed(root, &at("0002.1")).unwrap());
        assert!(restore(root, &at("0002.1")).unwrap());
        assert!(!root.join(ORIGINALS).join(GARC).exists());
    }

    #[test]
    fn read_in_and_walk_in_see_nested_members_in_memory() {
        use crate::testing::{narc_bytes, sarc_bytes};
        use crate::yaz0;
        let sarc = sarc_bytes(false, 0x10, &[("a/i.bclim", b"CLIM deep"), ("b.txt", b"x")]);
        let narc = narc_bytes(
            false,
            false,
            4,
            &[("0", b"first".as_slice()), ("1", &yaz0::compress(&sarc))],
        );
        let file = "0000/romfs/n.narc";
        let packed = lz11::compress(&narc);
        let top = top_plain(file, packed).unwrap();
        assert_eq!(top, narc, "unpacked as a read sees it");
        assert_eq!(
            read_in(&format!("{file}::1::a/i.bclim"), &top).unwrap(),
            b"CLIM deep"
        );
        assert!(read_in(&format!("{file}::1::none"), &top).is_err());
        let mut seen = Vec::new();
        walk_in(file, &top, &mut |m| {
            seen.push((m.address.to_string(), m.len));
            Step::Enter
        });
        let at: Vec<&str> = seen.iter().map(|(a, _)| a.as_str()).collect();
        assert_eq!(
            at,
            [
                format!("{file}::0"),
                format!("{file}::1"),
                format!("{file}::1::a/i.bclim"),
                format!("{file}::1::b.txt"),
            ]
        );
        assert_eq!(seen[1].1, sarc.len() as u64, "a member comes unpacked");
        let mut shallow = 0;
        walk_in(file, &top, &mut |_| {
            shallow += 1;
            Step::Skip
        });
        assert_eq!(shallow, 2, "not gone into when the visitor says so");
        assert!(top_plain(file, b"no container".to_vec()).is_err());
    }

    #[test]
    fn walk_reads_heads_until_asked_and_goes_into_packs() {
        use crate::testing::{narc_bytes, sarc_bytes};
        let big = vec![7u8; 3 * PEEK];
        let sarc = sarc_bytes(false, 0x10, &[("a.bin", b"deep")]);
        let pack = pack_bytes(b"PK", 4, &[b"one!", b"two!"]);
        let narc = narc_bytes(
            false,
            false,
            4,
            &[
                ("0", big.as_slice()),
                ("1", &crate::yaz0::compress(&sarc)),
                ("2", &pack),
            ],
        );
        let (dir, file) = loose("n.narc", &narc);
        let mut seen = Vec::new();
        walk(dir.path(), &file, &mut |m| {
            seen.push((
                m.address[file.len()..].to_string(),
                m.len,
                m.head.len(),
                m.whole,
            ));
            Step::Enter
        })
        .unwrap();
        assert_eq!(
            seen[0],
            ("::0".to_string(), big.len() as u64, PEEK, false),
            "its head only"
        );
        let at: Vec<&str> = seen.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(at, ["::0", "::1", "::1::a.bin", "::2", "::2::0", "::2::1"]);
        // asked for the whole member, the visitor sees it again whole
        let mut whole = Vec::new();
        walk(dir.path(), &file, &mut |m| {
            if m.address.ends_with("::0") && !m.whole {
                return Step::Whole;
            }
            whole.push((m.address[file.len()..].to_string(), m.head.len(), m.whole));
            Step::Skip
        })
        .unwrap();
        assert_eq!(whole[0], ("::0".to_string(), big.len(), true));
        assert_eq!(whole.len(), 3);
    }

    #[test]
    fn a_grown_member_two_levels_deep_restores_to_the_original_bytes() {
        use crate::testing::{narc_bytes, sarc_bytes};
        let sarc = sarc_bytes(false, 0x10, &[("a.bin", &[1u8; 0x40]), ("b.bin", b"other")]);
        let narc = narc_bytes(
            false,
            false,
            4,
            &[
                ("0", b"first".as_slice()),
                ("1", &crate::yaz0::compress(&sarc)),
            ],
        );
        let (dir, file) = loose("n.narc", &narc);
        let root = dir.path();
        let at = format!("{file}::1::a.bin");
        // grown past its slot: the SARC is laid out anew
        assert!(write(root, &at, &[2u8; 0x400]).unwrap());
        assert!(restore(root, &at).unwrap());
        assert_eq!(std::fs::read(root.join(&file)).unwrap(), narc);
        assert!(
            first_original(root, &file).unwrap().is_none(),
            "nothing kept"
        );
    }

    /// Two members of a SARC that grew in one write come back in one step, at the top and inside
    /// another archive; one after another the SARC could stay laid out anew.
    #[test]
    fn members_that_changed_together_go_back_together() {
        let sarc = crate::testing::sarc_bytes(
            false,
            0x100,
            &[("a.bin", &[1; 40]), ("b.bin", &[2; 700]), ("c.bin", b"c")],
        );
        let nested = crate::testing::narc_bytes(
            false,
            true,
            4,
            &[("s.szs", &crate::yaz0::compress(&sarc)[..])],
        );
        for (file, bytes, below) in [
            ("a.szs", crate::yaz0::compress(&sarc), ""),
            ("n.narc", nested, "::s.szs"),
        ] {
            let (dir, file) = loose(file, &bytes);
            let root = dir.path();
            let up = format!("{file}{below}");
            let at = |m: &str| format!("{up}::{m}");
            let grown = BTreeMap::from([(at("a.bin"), vec![3; 900]), (at("b.bin"), vec![4; 701])]);
            write_all(root, &grown, Keep::Original, &wrap::no_progress).unwrap();
            assert!(restore_with(root, &at("a.bin"), &[at("b.bin")]).unwrap());
            assert!(std::fs::read(root.join(&file)).unwrap() == bytes, "{up}");
            assert!(first_original(root, &file).unwrap().is_none());
            assert!(!restore_with(root, &at("a.bin"), &[at("b.bin")]).unwrap());
            // a third change stays, with its original
            write_all(root, &grown, Keep::Original, &wrap::no_progress).unwrap();
            write(root, &at("c.bin"), b"other").unwrap();
            assert!(restore_with(root, &at("a.bin"), &[at("b.bin")]).unwrap());
            for (m, want) in [
                ("a.bin", &[1; 40][..]),
                ("b.bin", &[2; 700]),
                ("c.bin", b"other"),
            ] {
                assert_eq!(read(root, &at(m)).unwrap(), want, "{up} {m}");
            }
            assert!(first_original(root, &file).unwrap().is_some());
            // only members of one container
            assert!(restore_with(root, &at("a.bin"), &["x.szs::b.bin".into()]).is_err());
        }
    }

    #[test]
    fn a_restore_keeps_a_header_edit_of_the_level_above() {
        use crate::testing::{narc_bytes, sarc_bytes};
        let sarc = sarc_bytes(false, 0x10, &[("a.bin", &[1u8; 0x40]), ("b.bin", b"other")]);
        let narc = narc_bytes(false, false, 4, &[("0", b"first".as_slice()), ("1", &sarc)]);
        let (dir, file) = loose("n.narc", &narc);
        let root = dir.path();
        // the SARC's version field edited, then a member in it grown past its slot
        let mut edited = sarc.clone();
        edited[0x10] ^= 0xFF;
        assert!(write(root, &format!("{file}::1"), &edited).unwrap());
        let at = format!("{file}::1::a.bin");
        assert!(write(root, &at, &[2u8; 0x400]).unwrap());
        assert!(restore(root, &at).unwrap());
        assert_eq!(read(root, &at).unwrap(), [1u8; 0x40]);
        let now = read(root, &format!("{file}::1")).unwrap();
        assert_eq!(now[0x10], edited[0x10], "the header edit stays");
    }

    #[test]
    fn darc_addresses_unchanged() {
        let darc = darc_bytes(&[
            ("message/b.msbt", b"MsgStdBn text".to_vec()),
            ("c.bin", vec![3; 9]),
        ]);
        let packed = lz11::compress(&darc);
        let (dir, file) = loose("a_LZ.bin.en", &packed);
        let root = dir.path();
        let at = format!("{file}::message/b.msbt");
        let p = address::split(&at).unwrap();
        assert_eq!(
            (p.file.as_str(), p.segments.as_slice()),
            (file.as_str(), &["message/b.msbt".to_string()][..])
        );
        assert_eq!(address::join(&p), at);
        assert_eq!(address::top(&at), file);
        // Task 8 ruling: the tools reach DARC members through `members` (it was no member before)
        assert!(is_member(root, &at));
        assert_eq!(read(root, &at).unwrap(), b"MsgStdBn text");
        assert!(write(root, &at, b"MsgStdBn a longer text").unwrap());
        assert!(
            lz11::is_lz11(&std::fs::read(root.join(&file)).unwrap()),
            "packed again"
        );
        assert_eq!(read(root, &at).unwrap(), b"MsgStdBn a longer text");
        assert_eq!(read(root, &format!("{file}::c.bin")).unwrap(), vec![3; 9]);
        assert_eq!(
            std::fs::read(root.join(ORIGINALS).join(&file)).unwrap(),
            packed
        );
        assert!(restore(root, &at).unwrap());
        assert_eq!(std::fs::read(root.join(&file)).unwrap(), packed);
        assert!(files_below(&root.join(".citrus")).is_empty());
    }

    #[test]
    fn one_original_per_top_file() {
        let dir = project();
        let root = dir.path();
        let before = std::fs::read(root.join(GARC)).unwrap();
        assert!(write(root, &at("0001::1"), b"one").unwrap());
        assert!(write(root, &at("0000"), b"two").unwrap());
        let all = BTreeMap::from([
            (at("0001::2"), b"three".to_vec()),
            (at("0002.1"), b"four".to_vec()),
            (at("0002"), b"sub zero".to_vec()),
        ]);
        assert_eq!(
            write_all(root, &all, Keep::Original, &wrap::no_progress).unwrap(),
            2
        );
        assert_eq!(read(root, &at("0001::2")).unwrap(), b"three\0\0\0");
        assert_eq!(read(root, &at("0002.1")).unwrap(), b"four");
        let kept = files_below(&root.join(".citrus"));
        assert_eq!(kept, [root.join(ORIGINALS).join(GARC)]);
        assert_eq!(std::fs::read(&kept[0]).unwrap(), before);
        let other = BTreeMap::from([
            (at("0000"), b"x".to_vec()),
            ("other::0000".into(), b"y".to_vec()),
        ]);
        assert!(
            write_all(root, &other, Keep::Original, &wrap::no_progress).is_err(),
            "one top file"
        );
    }

    #[test]
    fn segment_named_like_a_number_stays_a_name() {
        let darc = darc_bytes(&[
            ("12", b"twelve".to_vec()),
            ("0012", b"zero twelve".to_vec()),
        ]);
        let dir = project_with(&[vec![(0, darc, 0)]]);
        let root = dir.path();
        assert_eq!(read(root, &at("0000::0012")).unwrap(), b"zero twelve");
        assert_eq!(read(root, &at("0000::12")).unwrap(), b"twelve");
        assert!(read(root, &at("0000::012")).is_err());
        assert!(write(root, &at("0000::0012"), b"changed, and longer").unwrap());
        assert_eq!(
            read(root, &at("0000::0012")).unwrap(),
            b"changed, and longer"
        );
        assert_eq!(read(root, &at("0000::12")).unwrap(), b"twelve");
    }

    #[test]
    fn name_with_double_colon_not_addressable() {
        let darc = darc_bytes(&[
            ("a::b.bin", b"hidden".to_vec()),
            ("c.bin", b"seen".to_vec()),
        ]);
        let (dir, file) = loose("x.arc", &darc);
        let root = dir.path();
        let listed =
            container::list(Kind::Darc, &mut Cursor::new(&darc), darc.len() as u64).unwrap();
        assert_eq!(listed[0].segment, "a::b.bin");
        assert!(!listed[0].is_addressable());
        assert!(listed[1].is_addressable());
        assert!(read(root, &format!("{file}::a::b.bin")).is_err());
        assert_eq!(read(root, &format!("{file}::c.bin")).unwrap(), b"seen");
    }

    #[test]
    fn two_spellings_of_one_member_are_refused() {
        let dir = project();
        let root = dir.path();
        let before = std::fs::read(root.join(GARC)).unwrap();
        let both = BTreeMap::from([
            (at("0001::2"), b"one".to_vec()),
            (at("1::2"), b"two".to_vec()),
        ]);
        let err = write_all(root, &both, Keep::Original, &wrap::no_progress).unwrap_err();
        assert!(err.to_string().contains("same member"), "{err}");
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before);
        let deep = BTreeMap::from([
            (at("0001::02"), b"one".to_vec()),
            (at("0001::2"), b"two".to_vec()),
        ]);
        assert!(write_all(root, &deep, Keep::Original, &wrap::no_progress).is_err());
    }

    #[test]
    fn changed_reports_faults_and_not_only_absence() {
        let dir = project();
        let root = dir.path();
        assert!(write(root, &at("0000"), b"changed").unwrap());
        // a member missing on both sides is unchanged, on one side changed
        assert!(!changed(root, &at("0009")).unwrap());
        assert!(
            !changed(root, &at("0000::0")).unwrap(),
            "no container on both"
        );
        // a kept original this crate cannot read is a fault, not an absent member
        let kept = root.join(ORIGINALS).join(GARC);
        let mut b = std::fs::read(&kept).unwrap();
        b[10..12].copy_from_slice(&0x0500u16.to_le_bytes());
        std::fs::write(&kept, b).unwrap();
        assert!(matches!(
            changed(root, &at("0000")),
            Err(ArchiveError::Unsupported(_))
        ));
    }

    #[test]
    fn wraps_name_how_each_level_is_packed() {
        let inner = crate::testing::sarc_bytes(false, 0x80, &[("b.bin", b"bravo")]);
        let szs = wrap::pack(Wrap::Yaz0, inner.clone()).unwrap();
        let lz = crate::lz11::compress(b"packed member");
        let top = darc_bytes(&[("in.szs", szs), ("in.sarc", inner), ("p.bin", lz)]);
        let (dir, name) = loose("ui.arc", &top);
        let root = dir.path();
        let at = |seg: &str| format!("{name}::{seg}");
        assert_eq!(
            wraps(root, &at("in.szs::b.bin")).unwrap(),
            [None, Some(Wrap::Yaz0), None]
        );
        assert_eq!(
            wraps(root, &at("in.sarc::b.bin")).unwrap(),
            [None, None, None]
        );
        assert_eq!(wraps(root, &at("p.bin")).unwrap(), [None, Some(Wrap::Lz11)]);
        // a packed top file
        let (dir, name) = loose("t.szs", &wrap::pack(Wrap::Yaz0, top).unwrap());
        assert_eq!(
            wraps(dir.path(), &format!("{name}::in.sarc::b.bin")).unwrap(),
            [Some(Wrap::Yaz0), None, None]
        );
        assert!(wraps(dir.path(), &name).is_err(), "no member");
    }

    #[test]
    fn a_restore_through_yaz0_keeps_its_header() {
        let sarc =
            crate::testing::sarc_bytes(false, 0x80, &[("a.bin", b"alpha"), ("b.bin", b"bravo")]);
        let mut szs = wrap::pack(Wrap::Yaz0, sarc).unwrap();
        let header = [0, 0, 0, 0x80, 0, 0, 0, 0];
        szs[8..16].copy_from_slice(&header);
        let (dir, name) = loose("ui.arc", &darc_bytes(&[("ui.szs", szs)]));
        let root = dir.path();
        let at = |seg: &str| format!("{name}::ui.szs::{seg}");
        assert!(write(root, &at("a.bin"), b"ALPHA, longer").unwrap());
        assert!(write(root, &at("b.bin"), b"BRAVO, longer").unwrap());
        assert!(restore(root, &at("a.bin")).unwrap());
        assert_eq!(read(root, &at("a.bin")).unwrap(), b"alpha");
        assert_eq!(read(root, &at("b.bin")).unwrap(), b"BRAVO, longer");
        let darc = std::fs::read(root.join(&name)).unwrap();
        let f = &crate::darc::files(&darc).unwrap()[0];
        let stored = &darc[f.offset..f.offset + f.size];
        assert_eq!(wrap::detect(stored), Some(Wrap::Yaz0));
        assert_eq!(&stored[8..16], &header, "the Yaz0 header kept");
    }

    #[test]
    fn an_lh_top_with_codes_longer_than_21_bits_is_listed() {
        use crate::testing::{lh_long_literals, sarc_bytes};
        // tables past the first 64 KiB, so the walk asks for 256 KiB unpacked; literals of 22
        // bits take more stored bytes for them than `stored_for` allows
        let names: Vec<String> = (0..3000)
            .map(|i| format!("folder/a_rather_long_name_{i:05}.bin"))
            .collect();
        let noise: Vec<u8> = (0..200_000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
            .collect();
        let mut files: Vec<(&str, &[u8])> = names
            .iter()
            .map(|n| (n.as_str(), b"x".as_slice()))
            .collect();
        files.push(("zz.bin", &noise));
        let sarc = sarc_bytes(false, 4, &files);
        let packed = lh_long_literals(&sarc, 14);
        let limit = 256usize << 10;
        assert!(packed.len() > wrap::stored_for(&packed, packed.len(), limit));
        assert!(
            wrap::stored_for(&packed, packed.len(), limit)
                < crate::lh::trees_end(&packed).unwrap() + limit * 22 / 8
        );
        let (dir, file) = loose("a.cx", &packed);
        let (kind, members) = list(dir.path(), &file).unwrap();
        assert_eq!(kind, Kind::Sarc);
        assert_eq!(members.len(), 3001);
    }

    /// A reader that counts the bytes read from it.
    struct Counted<'a>(Cursor<&'a [u8]>, u64);

    impl Read for Counted<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1 += n as u64;
            Ok(n)
        }
    }

    impl Seek for Counted<'_> {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(to)
        }
    }

    #[test]
    fn a_broken_or_unpacked_top_fails_without_reading_on() {
        // a broken LZ11 stream: its first copy reaches before the start
        let mut lz = vec![0x11, 0x00, 0x00, 0x10, 0x80, 0x0F, 0xFF];
        lz.resize(8 << 20, 0);
        // text that starts as CX LH's type byte
        let text: Vec<u8> = b"@echo off\r\n"
            .iter()
            .copied()
            .cycle()
            .take(8 << 20)
            .collect();
        for b in [&lz, &text] {
            let mut f = Counted(Cursor::new(b.as_slice()), 0);
            let mut stored = b[..container::HEAD].to_vec();
            f.seek(SeekFrom::Start(stored.len() as u64)).unwrap();
            // large enough that CX LH's 21 bits a byte would read far more than LZ's 9 per 8
            let limit = 1 << 20;
            assert_eq!(
                packed_prefix(&mut f, &mut stored, b.len(), limit).unwrap(),
                None
            );
            assert!(
                f.1 <= (limit + limit / 8 + 16) as u64,
                "{} bytes read on",
                f.1
            );
        }
    }

    #[test]
    fn obt_and_bg4_tops_may_be_walked() {
        use crate::testing::{bg4_bytes, blz_bytes, obt_bytes, obt_lz11};
        let text = b"some text, some more text ".repeat(20);
        let bg4 = bg4_bytes(&[("a.msbt", true, &blz_bytes(&text))], 0, &[]);
        let strong = obt_bytes(&[(0, b"abcd"), (1, &obt_lz11(&text))]);
        let weak = obt_bytes(&[(0, b"abcdefgh")]);
        for (name, bytes, walks) in [
            ("a.dat", bg4.clone(), true),
            ("b.bin", strong, true),
            ("c.obt", weak.clone(), true),
            // the one-member raw form only by its name
            ("d.bin", weak, false),
            ("e.dat", blz_bytes(&bg4), true),
        ] {
            let (dir, file) = loose(name, &bytes);
            let path = dir.path().join(&file);
            assert_eq!(may_walk(&path), walks, "{name}");
        }
        // a walk shows the packed member unpacked
        let (dir, file) = loose("a.dat", &bg4);
        let mut seen = Vec::new();
        walk(dir.path(), &file, &mut |m| {
            seen.push((m.address.to_string(), m.head.starts_with(b"some text")));
            Step::Enter
        })
        .unwrap();
        assert_eq!(seen, [(format!("{file}::a.msbt"), true)]);
    }

    /// A walk of `file` under `root` whose admit refuses the members named `refuse` and notes
    /// every address it is asked of in `asked`; it shows nothing more.
    fn walk_noting(root: &Path, file: &str, refuse: &str, asked: &mut Vec<String>) {
        let hooks = &mut Hooks {
            admit: &mut |at: &str, _| {
                asked.push(at.to_string());
                !at.ends_with(refuse)
            },
            listed: &mut |_, _, _, _| {},
            whole: false,
        };
        walk_admitted(root, file, true, hooks, &mut |_| Step::Skip).unwrap();
    }

    #[test]
    fn a_member_that_failed_before_is_asked_of_on_a_replay() {
        use crate::testing::sarc_bytes;
        let mut text = b"MsgStdBn".to_vec();
        text.extend(b"some text ".repeat(100));
        let x = lz11::compress(&text);
        let y = lz11::compress(&[text.clone(), b"y".to_vec()].concat());
        let top = crate::yaz0::compress(&sarc_bytes(false, 4, &[("x.bin", &x), ("y.bin", &y)]));
        let (dir, file) = loose("p.szs", &top);
        let root = dir.path();
        let at = format!("{file}::x.bin");
        walk_noting(root, &file, "::x.bin", &mut Vec::new());
        // the cache says x failed to unpack: a replay shows it not, but asks of it
        let full = checked(root, &file).unwrap();
        let mut cache = WalkCache::open(root, &file, file_key(&full));
        cache.put(&at, failed(x.len() as u64));
        cache.save();
        let mut asked = Vec::new();
        walk_noting(root, &file, "-", &mut asked);
        assert_eq!(asked, [at]);
    }

    #[test]
    fn a_member_the_walk_is_not_admitted_to_is_neither_read_nor_kept() {
        use crate::testing::{bg4_bytes, blz_bytes};
        let mut text = b"MsgStdBn".to_vec();
        text.extend(b"some text, some more text ".repeat(400));
        let bg4 = bg4_bytes(
            &[
                ("a.msbt", true, &blz_bytes(&text)),
                ("b.msbt", true, &blz_bytes(&text)),
            ],
            0,
            &[],
        );
        let (dir, file) = loose("t.dat", &bg4);
        let root = dir.path();
        let (before, _) = wrap::unpacked_so_far();
        let mut shown = Vec::new();
        let hooks = &mut Hooks {
            admit: &mut |at: &str, stored: u64| {
                assert!(stored > 0);
                !at.ends_with("::a.msbt")
            },
            listed: &mut |_, _, _, _| {},
            whole: false,
        };
        walk_admitted(root, &file, true, hooks, &mut |m| {
            shown.push((m.address.to_string(), m.codec));
            Step::Skip
        })
        .unwrap();
        assert_eq!(wrap::unpacked_so_far().0 - before, 1);
        assert_eq!(shown, [(format!("{file}::b.msbt"), Some(Wrap::Blz))]);
        // the one refused is unpacked by the next walk; the other comes from the cache
        let (before, _) = wrap::unpacked_so_far();
        walk(root, &file, &mut |_| Step::Skip).unwrap();
        assert_eq!(wrap::unpacked_so_far().0 - before, 1);
    }

    #[test]
    fn a_packed_bch_is_kept_with_its_content_header() {
        use crate::testing::{narc_bytes, rzpk_bytes};
        // a BCH's item counts lie up to 0xF8 bytes in: its record keeps them, so a tool tells
        // its models and textures from the walk cache without unpacking it again
        let mut bch = b"BCH\0\x22".to_vec();
        bch.extend((0..0x400u32).map(|i| (i * 7 % 251) as u8));
        let mut other = b"MsgStdBn".to_vec();
        other.extend((0..0x400u32).map(|i| (i * 7 % 251) as u8));
        let cam = camelot::compress(&bch).unwrap();
        for (name, bytes) in [
            (
                "a.rzpk",
                rzpk_bytes(true, (1, 2), &[("m.bch", &bch), ("t.msbt", &other)]),
            ),
            ("b.narc", narc_bytes(false, true, 4, &[("m.bch", &cam)])),
        ] {
            let (dir, file) = loose(name, &bytes);
            let root = dir.path();
            walk(root, &file, &mut |_| Step::Enter).unwrap();
            let (before, _) = wrap::decoded_so_far();
            let mut heads = Vec::new();
            walk(root, &file, &mut |m| {
                assert!(m.short && !m.whole, "{name}: shown from the walk cache");
                heads.push((
                    m.address.rsplit("::").next().unwrap().to_string(),
                    m.head.len(),
                ));
                Step::Skip
            })
            .unwrap();
            assert_eq!(wrap::decoded_so_far().0 - before, 0, "{name}");
            let want: &[(&str, usize)] = if name == "a.rzpk" {
                &[("m.bch", 0x100), ("t.msbt", SHORT)]
            } else {
                &[("m.bch", 0x100)]
            };
            let want: Vec<(String, usize)> =
                want.iter().map(|(n, l)| (n.to_string(), *l)).collect();
            assert_eq!(heads, want, "{name}");
        }
    }

    #[test]
    fn a_second_walk_shows_packed_members_from_the_walk_cache() {
        use crate::testing::{bg4_bytes, blz_bytes, sarc_bytes};
        let mut text = b"MsgStdBn".to_vec();
        text.extend(b"some text, some more text ".repeat(400));
        let sarc = sarc_bytes(false, 4, &[("in.msbt", &text)]);
        let bg4 = bg4_bytes(
            &[
                ("a.msbt", true, &blz_bytes(&text)),
                ("s.sarc", true, &blz_bytes(&sarc)),
                ("p.bin", false, b"plain"),
            ],
            0,
            &[],
        );
        let (dir, file) = loose("t.dat", &bg4);
        let root = dir.path();
        // what a visitor that goes into everything sees, and how many unpacks it took
        let seen_with = |step: Step| {
            let mut seen = Vec::new();
            let (before, _) = wrap::unpacked_so_far();
            walk(root, &file, &mut |m| {
                seen.push((
                    m.address.to_string(),
                    m.len,
                    m.head[..m.head.len().min(8)].to_vec(),
                ));
                step
            })
            .unwrap();
            (seen, wrap::unpacked_so_far().0 - before)
        };
        let (first, unpacks) = seen_with(Step::Enter);
        assert_eq!(unpacks, 2, "both packed members, once");
        assert_eq!(first.len(), 4, "{first:?}");
        let (again, unpacks) = seen_with(Step::Enter);
        assert_eq!(again, first, "the same members, lengths and heads");
        assert_eq!(unpacks, 0, "the SARC's members replayed from the cache too");
        let (_, unpacks) = seen_with(Step::Skip);
        assert_eq!(unpacks, 0);
        // asked for whole, a cached member is unpacked and shown whole
        let mut whole = None;
        walk(root, &file, &mut |m| {
            if m.address.ends_with("::a.msbt") {
                if m.whole {
                    whole = Some(m.head.to_vec());
                    return Step::Skip;
                }
                assert!(m.short && m.head.len() == SHORT && m.len == text.len() as u64);
                return Step::Whole;
            }
            Step::Skip
        })
        .unwrap();
        assert_eq!(whole.as_deref(), Some(&text[..]));
        // a member deep inside asked for whole: the walk takes up from the cache's members
        let mut shown = Vec::new();
        let (before, _) = wrap::unpacked_so_far();
        walk(root, &file, &mut |m| {
            let name = m.address.rsplit("::").next().unwrap().to_string();
            shown.push((name.clone(), m.whole));
            if m.whole && name == "in.msbt" {
                assert_eq!(m.head, &text[..]);
            }
            match name.as_str() {
                "in.msbt" if !m.whole => Step::Whole,
                _ => Step::Enter,
            }
        })
        .unwrap();
        let shown: Vec<(&str, bool)> = shown.iter().map(|(n, w)| (n.as_str(), *w)).collect();
        assert_eq!(
            shown,
            [
                ("a.msbt", false),
                ("s.sarc", false),
                ("in.msbt", false),
                ("in.msbt", true),
                ("p.bin", true)
            ]
        );
        assert_eq!(
            wrap::unpacked_so_far().0 - before,
            1,
            "the SARC, for its member"
        );
        // a changed file is walked anew
        assert!(write(root, &format!("{file}::p.bin"), b"PLAIN").unwrap());
        let (_, unpacks) = seen_with(Step::Enter);
        assert_eq!(unpacks, 2);
    }

    /// A whole-file BLZ BG4 of `n` packed members at `t.dat`, walked once (its walk cache made).
    fn walked_packed_top(n: usize) -> (tempfile::TempDir, String) {
        use crate::testing::{bg4_bytes, blz_bytes};
        let text = b"MsgStdBn and some text, some more text ".repeat(100);
        let names: Vec<String> = (0..n).map(|i| format!("m{i}.msbt")).collect();
        let packed = blz_bytes(&text);
        let specs: Vec<(&str, bool, &[u8])> = names
            .iter()
            .map(|m| (m.as_str(), true, &packed[..]))
            .collect();
        let (dir, file) = loose("t.dat", &blz_bytes(&bg4_bytes(&specs, 0, &[])));
        walk(dir.path(), &file, &mut |_| Step::Enter).unwrap();
        (dir, file)
    }

    /// The walk cache of `file` under `root` rewritten by `change`, for the same file state.
    fn tamper(
        root: &Path,
        file: &str,
        change: impl FnOnce(&mut std::collections::HashMap<String, Unpacked>),
    ) {
        let path = root.join(WALKS).join(format!("{file}.walk"));
        let key = file_key(&root.join(file)).unwrap();
        let mut known = crate::walk_cache::decode(&std::fs::read(&path).unwrap(), key).unwrap();
        change(&mut known);
        std::fs::write(&path, crate::walk_cache::encode(key, &known)).unwrap();
    }

    #[test]
    fn a_hostile_walk_cache_is_no_cache() {
        let (dir, file) = walked_packed_top(2);
        let root = dir.path();
        // a member that is no member of its container: a visitor slicing its address must not
        // be handed it
        tamper(root, &file, |known| {
            let top = known.get_mut(&file).unwrap();
            top.children.as_mut().unwrap().push("x".to_string());
            let copy = known[&format!("{file}::m0.msbt")].clone();
            known.insert("x".to_string(), copy);
        });
        let mut seen = Vec::new();
        walk(root, &file, &mut |m| {
            seen.push(m.address[file.len() + 2..].to_string());
            Step::Enter
        })
        .unwrap();
        assert_eq!(seen, ["m0.msbt", "m1.msbt"]);
        // members listed over and over, levels deep: a replay would show millions
        let (dir, file) = walked_packed_top(1);
        let root = dir.path();
        tamper(root, &file, |known| {
            let leaf = known[&format!("{file}::m0.msbt")].clone();
            let mut at = file.clone();
            for depth in 0..4 {
                let child = format!("{at}::m0.msbt");
                let u = known.entry(at.clone()).or_insert_with(|| leaf.clone());
                u.holds = true;
                u.children = Some(vec![child.clone(); 100]);
                if depth < 3 {
                    known.insert(child.clone(), leaf.clone());
                }
                at = child;
            }
            known.insert(at, leaf);
        });
        let mut visits = 0;
        walk(root, &file, &mut |_| {
            visits += 1;
            Step::Enter
        })
        .unwrap();
        assert_eq!(visits, 1, "the real walk: one member");
    }

    #[test]
    fn a_write_drops_the_files_walk_cache() {
        let (dir, file) = walked_packed_top(2);
        let root = dir.path();
        let cache = root.join(WALKS).join(format!("{file}.walk"));
        assert!(cache.exists());
        assert!(write(root, &format!("{file}::m0.msbt"), b"MsgStdBn new").unwrap());
        assert!(!cache.exists(), "written");
        walk(root, &file, &mut |_| Step::Enter).unwrap();
        assert!(cache.exists());
        assert!(restore(root, &format!("{file}::m0.msbt")).unwrap());
        assert!(!cache.exists(), "restored");
    }

    #[test]
    fn an_emptied_packed_member_is_not_said_stored_unpacked() {
        let (dir, file) = walked_packed_top(2);
        let at = format!("{file}::m0.msbt");
        let done = write_noting(dir.path(), &at, b"", Keep::Original, &wrap::no_progress).unwrap();
        assert_eq!(done.changed, 1);
        assert!(done.stored_raw.is_empty(), "{:?}", done.stored_raw);
    }

    #[cfg(unix)]
    #[test]
    fn a_walk_cache_is_never_written_out_of_the_project() {
        use crate::testing::{bg4_bytes, blz_bytes};
        let text = b"MsgStdBn and some text, some more text ".repeat(100);
        let bg4 = bg4_bytes(&[("b.msbt", true, &blz_bytes(&text))], 0, &[]);
        let (dir, file) = loose("t.dat", &bg4);
        let out = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".citrus")).unwrap();
        std::os::unix::fs::symlink(out.path(), dir.path().join(WALKS)).unwrap();
        let mut n = 0;
        walk(dir.path(), &file, &mut |_| {
            n += 1;
            Step::Enter
        })
        .unwrap();
        assert_eq!(n, 1);
        assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_packed_top_is_walked_again_from_the_walk_cache() {
        use crate::testing::{bg4_bytes, blz_bytes};
        let text = b"MsgStdBn and some text, some more text ".repeat(100);
        let bg4 = bg4_bytes(
            &[
                ("a.msbt", false, &text),
                ("b.msbt", true, &blz_bytes(&text)),
            ],
            0,
            &[],
        );
        let (dir, file) = loose("t.dat", &blz_bytes(&bg4));
        let walked = || {
            let mut seen = Vec::new();
            let (before, _) = wrap::unpacked_so_far();
            walk(dir.path(), &file, &mut |m| {
                seen.push((m.address.to_string(), m.len, m.head[..8].to_vec()));
                Step::Enter
            })
            .unwrap();
            (seen, wrap::unpacked_so_far().0 - before)
        };
        let (first, unpacks) = walked();
        assert_eq!((first.len(), unpacks), (2, 2), "{first:?}");
        let (again, unpacks) = walked();
        assert_eq!((again, unpacks), (first, 0));
    }

    #[test]
    fn an_lh_top_is_walked_and_listed_whatever_its_start() {
        use crate::testing::{lh_long_literals, sarc_bytes};
        // literals of 11 bits: 64 KiB unpacked take 88 KiB stored, more than LZ's 9 per 8
        let mut x = 5u32;
        let noise: Vec<u8> = (0..100_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let sarc = sarc_bytes(false, 4, &[("n.bin", &noise), ("s.bin", b"small")]);
        let (dir, file) = loose("a.cx", &lh_long_literals(&sarc, 3));
        let root = dir.path();
        assert!(may_walk(&root.join(&file)));
        let (kind, members) = list(root, &file).unwrap();
        assert_eq!(kind, Kind::Sarc);
        let names: Vec<&str> = members.iter().map(|m| m.segment.as_str()).collect();
        assert_eq!(names, ["n.bin", "s.bin"]);
        assert!(starts_as_container(&root.join(&file)));
        assert_eq!(read(root, &format!("{file}::s.bin")).unwrap(), b"small");
        let mut seen = Vec::new();
        walk(root, &file, &mut |m| {
            seen.push(m.address.to_string());
            Step::Skip
        })
        .unwrap();
        assert_eq!(seen, [format!("{file}::n.bin"), format!("{file}::s.bin")]);
        // packed by the encoder, the same
        let (dir, file) = loose("b.cx", &crate::lh::compress(&sarc));
        assert!(may_walk(&dir.path().join(&file)));
        assert_eq!(list(dir.path(), &file).unwrap().1.len(), 2);
    }

    #[test]
    fn reading_each_member_of_a_chain_scans_it_once() {
        let mut chain = Vec::new();
        for i in 0..12u8 {
            chain.extend(crate::lz11::compress(&vec![i; 400]));
            chain.resize(chain.len().div_ceil(4) * 4, 0);
        }
        let before = lzchain::scans_so_far();
        for i in 0..12u8 {
            assert_eq!(
                read_in(&format!("g.bin::{i}"), &chain).unwrap(),
                vec![i; 400]
            );
        }
        assert_eq!(
            lzchain::scans_so_far() - before,
            1,
            "one full check for the same bytes"
        );
        // other bytes of the same length and headers are checked anew
        let mut other = chain.clone();
        let n = other.len();
        other[n - 8] ^= 0x01;
        let _ = read_in("g.bin::11", &other);
        assert_eq!(lzchain::scans_so_far() - before, 2);
    }

    #[test]
    fn an_rzpk_whose_table_runs_past_the_head_opens() {
        // 7,000 inline entries of 44 bytes: a table of about 300 KiB
        let names: Vec<String> = (0..7000).map(|i| format!("m{i:04}.bin")).collect();
        let members: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"ab"[..])).collect();
        let b = crate::testing::rzpk_bytes(true, (0, 0), &members);
        assert!(crate::rzpk::head_len(&b).unwrap() > container::HEAD);
        let (dir, file) = loose("a.rzpk", &b);
        let (kind, listed) = list(dir.path(), &file).unwrap();
        assert_eq!((kind, listed.len()), (Kind::Rzpk, 7000));
        assert_eq!(
            read(dir.path(), &format!("{file}::m6999.bin")).unwrap(),
            b"ab"
        );
        assert_eq!(
            read_in(&format!("{file}::m0001.bin"), &top_plain(&file, b).unwrap()).unwrap(),
            b"ab"
        );
    }

    #[test]
    fn a_packed_chain_top_is_walked_warm_from_the_cache() {
        // the same stream 40 times: the chain packs far below its plain length, so its streams'
        // ends lie past the stored bytes
        let text: Vec<u8> = (0..4000u32).map(|i| (i * 7 % 251) as u8).collect();
        let one = crate::lz11::compress(&text);
        let mut chain = Vec::new();
        for _ in 0..40 {
            chain.extend(&one);
            chain.resize(chain.len().div_ceil(4) * 4, 0);
        }
        let packed = crate::yaz0::compress(&chain);
        assert!(packed.len() * 4 < chain.len());
        let (dir, file) = loose("c.szs", &packed);
        let root = dir.path();
        let walked = || {
            let (before, _) = wrap::unpacked_so_far();
            let mut seen = Vec::new();
            walk(root, &file, &mut |m| {
                seen.push(m.address.to_string());
                Step::Skip
            })
            .unwrap();
            (seen, wrap::unpacked_so_far().0 - before)
        };
        let (cold, unpacked) = walked();
        assert_eq!(cold.len(), 40);
        assert!(unpacked > 0);
        assert_eq!(walked(), (cold, 0), "the second walk from the cache");
    }

    #[test]
    fn dot_names_are_numbered_and_extract() {
        let named = [
            (".", &b"one"[..]),
            ("..", &b"two"[..]),
            ("a.bin", &b"three"[..]),
        ];
        for (name, b) in [
            ("a.rzpk", crate::testing::rzpk_bytes(true, (0, 0), &named)),
            ("b.farc", crate::testing::farc_bytes(1, false, &named)),
        ] {
            let (dir, file) = loose(name, &b);
            let (_, listed) = list(dir.path(), &file).unwrap();
            let segments: Vec<&str> = listed.iter().map(|m| m.segment.as_str()).collect();
            assert_eq!(segments, ["0", "1", "a.bin"], "{name}");
            assert_eq!(
                listed[1].name.as_deref(),
                Some(".."),
                "{name}: the name is shown"
            );
            assert_eq!(read(dir.path(), &format!("{file}::1")).unwrap(), b"two");
        }
    }

    #[test]
    fn an_obt_whose_table_starts_like_lz10_is_walked() {
        // 44 entries: a table of 0x210 bytes, so the file starts 10 02 00 00
        let members: Vec<(u32, Vec<u8>)> = (0..44u8).map(|i| (0, vec![i; 8])).collect();
        let refs: Vec<(u32, &[u8])> = members.iter().map(|(f, b)| (*f, b.as_slice())).collect();
        let obt = crate::testing::obt_bytes(&refs);
        assert_eq!(obt[..4], [0x10, 0x02, 0, 0]);
        let (dir, file) = loose("a.obt", &obt);
        assert!(may_walk(&dir.path().join(&file)));
        assert_eq!(list(dir.path(), &file).unwrap().1.len(), 44);
    }

    #[test]
    fn list_reads_a_packed_top_file_only_as_far_as_its_tables() {
        use crate::testing::sarc_bytes;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let big = vec![0x5Au8; 3 << 20];
        let sarc = sarc_bytes(false, 4, &[("big.bin", &big), ("s.bin", b"small")]);
        let szs = crate::yaz0::compress(&sarc);
        // cut after its tables: the data is not there, the listing needs none of it
        std::fs::write(root.join("a.szs"), &szs[..szs.len() / 2]).unwrap();
        let (kind, members) = list(root, "a.szs").unwrap();
        assert_eq!(kind, Kind::Sarc);
        let names: Vec<&str> = members.iter().map(|m| m.segment.as_str()).collect();
        assert_eq!(names, ["big.bin", "s.bin"]);
        assert!(open_container(root, "a.szs").is_err());
        std::fs::write(root.join("t.bin"), b"plain text, no container").unwrap();
        let err = list(root, "t.bin").unwrap_err().to_string();
        assert_eq!(
            err,
            "t.bin: no container found (GARC, pack, SARC, NARC, DARC, OBT, BG4, RZPK, LCPK, GF model pack, 2D bundle, FARC, LZ chain or CPK)"
        );
    }

    #[test]
    fn changed_addresses_go_every_level_deep() {
        use crate::testing::sarc_bytes;
        let pack = pack_bytes(b"PC", 4, &[b"aaaa", b"bbbb"]);
        let sarc = sarc_bytes(false, 4, &[("p.bin", &pack), ("x.bin", b"xxxx")]);
        let dir = project_with(&[
            vec![(0, lz11::compress(&sarc), 0)],
            vec![(0, b"plain".to_vec(), 0)],
        ]);
        let root = dir.path();
        let none = changed_addresses_until(root, GARC, &|| false).unwrap();
        assert_eq!(none, None, "nothing kept");
        assert!(write(root, &at("0000::p.bin::1"), b"BBBB").unwrap());
        let got = changed_addresses_until(root, GARC, &|| false)
            .unwrap()
            .unwrap();
        let want: BTreeSet<String> = ["0000", "0000::p.bin", "0000::p.bin::1"]
            .iter()
            .map(|r| at(r))
            .collect();
        assert_eq!(got, want);
        // a top SARC the same way
        std::fs::write(root.join("0000/romfs/s.sarc"), &sarc).unwrap();
        assert!(write(root, "0000/romfs/s.sarc::p.bin::0", b"AAAA").unwrap());
        let got = changed_addresses_until(root, "0000/romfs/s.sarc", &|| false)
            .unwrap()
            .unwrap();
        let want: BTreeSet<String> = ["s.sarc::p.bin", "s.sarc::p.bin::0"]
            .iter()
            .map(|r| format!("0000/romfs/{r}"))
            .collect();
        assert_eq!(got, want);
        let stop = changed_addresses_until(root, GARC, &|| true);
        assert!(matches!(stop, Err(ArchiveError::Cancelled)));
    }

    #[test]
    fn change_marks_hold_no_more_than_the_cap_across_levels() {
        use crate::testing::sarc_bytes;
        // each level packed: a bomb of levels each unpacking anew
        let inner = sarc_bytes(false, 4, &[("b", &[7u8; 4000])]);
        let mid = sarc_bytes(false, 4, &[("a", &lz11::compress(&inner))]);
        let dir = project_with(&[vec![(0, lz11::compress(&mid), 0)]]);
        let root = dir.path();
        assert!(write(root, &at("0000::a::b"), &[8u8; 4000]).unwrap());
        let all = changed_within(root, GARC, &|| false, 2 * HELD)
            .unwrap()
            .unwrap();
        assert_eq!(all.len(), 3, "{all:?}");
        // the top entry fits, the level below would pass the cap: marked, not gone into
        let cap = 2 * mid.len() as u64 + 100;
        let some = changed_within(root, GARC, &|| false, cap).unwrap().unwrap();
        let want: BTreeSet<String> = ["0000", "0000::a"].iter().map(|r| at(r)).collect();
        assert_eq!(some, want);
    }

    #[test]
    fn a_badly_packed_large_top_file_is_seen_as_a_container() {
        // 400 KiB of noise: every codec stores more than it unpacks in the first 256 KiB
        let mut x = 0x2545_f491u32;
        let noise: Vec<u8> = (0..400 << 10)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let plain = pack_bytes(b"PK", 4, &[&noise, b"tail"]);
        for stored in [
            literal_lz11(&plain),
            lz10::compress(&plain),
            crate::yaz0::compress(&plain),
        ] {
            assert!(stored.len() > container::HEAD);
            let (dir, file) = loose("f", &stored);
            let root = dir.path();
            let member = format!("{file}::0");
            assert_eq!(read(root, &member).unwrap().len(), noise.len());
            assert!(is_member(root, &member));
            assert!(write(root, &format!("{file}::1"), b"TAIL").unwrap());
            assert!(archive_changed(root, &file).unwrap());
            assert!(restore_archive(root, &file).unwrap());
            assert_eq!(std::fs::read(root.join(&file)).unwrap(), stored);
        }
    }

    /// A project with `t.bin`: an OBT whose member 0 is a one-member raw OBT (only its OBT parent
    /// makes it one) and whose member 1 is a raw OBT of 400 members (a table past [`PEEK`]); and
    /// `w.obt`, a one-member raw OBT (only its name makes it one).
    fn obt_project() -> tempfile::TempDir {
        use crate::testing::{obt_bytes, obt_lz11};
        let dir = tempfile::tempdir().unwrap();
        let weak = obt_bytes(&[(0, b"only member")]);
        let many: Vec<Vec<u8>> = (0..400u32).map(|i| i.to_le_bytes().to_vec()).collect();
        let many = obt_bytes(&many.iter().map(|m| (0, &m[..])).collect::<Vec<_>>());
        let top = obt_bytes(&[(0, &weak), (0, &many), (1, &obt_lz11(b"packed"))]);
        std::fs::write(dir.path().join("t.bin"), top).unwrap();
        std::fs::write(dir.path().join("w.obt"), &weak).unwrap();
        dir
    }

    #[test]
    fn a_weak_obt_opens_lists_and_diffs_by_its_parent_or_name() {
        let dir = obt_project();
        let root = dir.path();
        let (kind, members) = list(root, "t.bin::0").unwrap();
        assert_eq!((kind, members.len()), (Kind::Obt, 1));
        assert_eq!(open_container(root, "t.bin::0").unwrap().kind, Kind::Obt);
        assert_eq!(read(root, "t.bin::0::0").unwrap(), b"only member");
        // by its name at the top
        let (kind, members) = list(root, "w.obt").unwrap();
        assert_eq!((kind, members.len()), (Kind::Obt, 1));
        assert_eq!(open_container(root, "w.obt").unwrap().kind, Kind::Obt);
        assert_eq!(read(root, "w.obt::0").unwrap(), b"only member");
        let top = std::fs::read(root.join("w.obt")).unwrap();
        let plain = top_plain("w.obt", top).unwrap();
        assert_eq!(read_in("w.obt::0", &plain).unwrap(), b"only member");
        let mut seen = Vec::new();
        walk_in("w.obt", &plain, &mut |s| {
            seen.push(s.address.to_string());
            Step::Enter
        });
        assert_eq!(seen, ["w.obt::0"]);
        // a change below the weak OBT is found member by member
        assert!(write(root, "t.bin::0::0", b"changed").unwrap());
        let found = changed_addresses_until(root, "t.bin", &|| false)
            .unwrap()
            .unwrap();
        assert!(found.contains("t.bin::0::0"), "{found:?}");
        assert!(!found.contains("t.bin::1"), "{found:?}");
    }

    #[test]
    fn a_raw_obt_with_a_table_past_the_peek_is_walked() {
        let dir = obt_project();
        let mut seen = Vec::new();
        walk(dir.path(), "t.bin", &mut |s| {
            seen.push(s.address.to_string());
            Step::Enter
        })
        .unwrap();
        assert!(seen.iter().any(|a| a == "t.bin::0::0"), "the weak OBT");
        assert!(
            seen.iter().any(|a| a == "t.bin::1::399"),
            "{} seen",
            seen.len()
        );
    }

    /// A 0x60 start of `n` bytes that is no Camelot stream: literals only (each group's flag
    /// byte 0), so any prefix decodes, but its last bytes are no end token.
    fn camelot_non_stream(n: usize) -> Vec<u8> {
        let mut b = vec![crate::camelot::TYPE];
        b.extend(&(n as u32).to_le_bytes()[..3]);
        let mut i = 0u32;
        while b.len() < n {
            if (b.len() - 4) % 9 == 0 {
                b.push(0);
            } else {
                i = i.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                b.push((i >> 16) as u8 | 1);
            }
        }
        *b.last_mut().unwrap() = 0xFF;
        assert!(!crate::camelot::is_camelot(&b));
        b
    }

    #[test]
    fn a_large_0x60_non_stream_member_is_peeked_not_read_whole() {
        let big = camelot_non_stream(4 << 20);
        let mut x = 0x9E37_79B9u32;
        let plain: Vec<u8> = (0..20_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let stream = crate::camelot::compress(&plain).unwrap();
        assert!(stream.len() > PEEK + TAIL);
        let top = crate::testing::narc_bytes(false, false, 4, &[("a", &big), ("b", &stream)]);
        let len = top.len() as u64;
        let mut src = Counted(Cursor::new(top.as_slice()), 0);
        let mut seen = Vec::new();
        walk_level(
            Kind::Narc,
            None,
            &mut src,
            len,
            "f",
            1,
            len,
            false,
            &mut WalkCache::none(),
            &mut Hooks {
                admit: &mut |_, _| true,
                listed: &mut |_, _, _, _| {},
                whole: false,
            },
            &mut |m| {
                seen.push((m.whole, m.head.len(), m.codec));
                Step::Skip
            },
        );
        assert_eq!(seen.len(), 2);
        // the non-stream is peeked: its head and tail only
        assert_eq!(seen[0], (false, PEEK, None));
        // the stream is unpacked whole, as any packed member
        assert_eq!(seen[1].2, Some(Wrap::Camelot));
        assert!(
            src.1 < (stream.len() + (64 << 10)) as u64,
            "{} bytes read of {}",
            src.1,
            top.len()
        );
    }

    #[test]
    fn a_0x60_top_that_cannot_be_a_stream_lists_without_decoding() {
        let big = camelot_non_stream(4 << 20);
        let (dir, file) = loose("a.bin", &big);
        let before = wrap::decoded_so_far();
        assert!(list(dir.path(), &file).is_err());
        assert_eq!(wrap::decoded_so_far().0, before.0, "no prefix decode");
    }

    /// Task 7: the new kinds and wrappers nest at any level.
    mod nesting {
        use super::*;
        use crate::testing::{cpk_bytes, crilayla_literals, farc_bytes, rzpk_bytes};
        use crate::{camelot, ndcf};

        /// Compressible bytes that differ with `seed`.
        fn text(n: usize, seed: u8) -> Vec<u8> {
            (0..n)
                .map(|i| b"abcdefgh nested text "[(i / 3 + seed as usize) % 21] ^ (i % 5) as u8)
                .collect()
        }

        fn bch(n: usize, seed: u8) -> Vec<u8> {
            [b"BCH\0\x22\x22\x90\x9b".to_vec(), text(n, seed)].concat()
        }

        /// Three LZ11 streams of small DARCs, one after another with 0xFF fill: an LZ chain.
        fn chain() -> (Vec<u8>, Vec<Vec<u8>>) {
            let plains: Vec<Vec<u8>> = (0..3u8)
                .map(|i| {
                    let mut p = darc_bytes(&[("m.bin", text(40 + i as usize, i))]);
                    p.extend((0..(17 * i as usize + 9)).map(|k| (k * 7) as u8));
                    p
                })
                .collect();
            let mut b = Vec::new();
            for p in &plains {
                b.extend(lz11::compress(p));
                b.resize(b.len().div_ceil(4) * 4, 0xFF);
            }
            assert!(crate::lzchain::scan(&b).is_some(), "the fixture is a chain");
            (b, plains)
        }

        fn stored_members(b: &[u8]) -> Vec<Vec<u8>> {
            let len = b.len() as u64;
            let kind = container::detect(b, len).unwrap();
            container::list(kind, &mut Cursor::new(b), len)
                .unwrap()
                .iter()
                .map(|m| b[m.range.start as usize..m.range.end as usize].to_vec())
                .collect()
        }

        #[test]
        fn rzpk_member_bch_two_levels_deep_marks_parents() {
            let model = bch(3000, 1);
            let darc = darc_bytes(&[("model.bch", model.clone()), ("other.bin", text(500, 2))]);
            let rzpk = rzpk_bytes(false, (7, 0), &[("a.arc", &darc), ("b.bin", &text(800, 3))]);
            let (dir, file) = loose("m.rzpk", &rzpk);
            let root = dir.path();
            let at = |s: &str| format!("{file}::{s}");
            assert_eq!(read(root, &at("a.arc::model.bch")).unwrap(), model);
            assert_eq!(
                wraps(root, &at("a.arc::model.bch")).unwrap(),
                [None, Some(Wrap::Zlib), None]
            );
            let new = bch(4200, 5);
            assert!(write(root, &at("a.arc::model.bch"), &new).unwrap());
            assert_eq!(read(root, &at("a.arc::model.bch")).unwrap(), new);
            assert!(changed(root, &at("a.arc::model.bch")).unwrap());
            assert!(changed(root, &at("a.arc")).unwrap(), "the parent is marked");
            assert!(!changed(root, &at("a.arc::other.bin")).unwrap());
            assert_eq!(read(root, &at("a.arc::other.bin")).unwrap(), text(500, 2));
            // inside the rewritten DARC, the sibling's bytes are the very ones
            let darc_now = read(root, &at("a.arc")).unwrap();
            let (d_then, d_now) = (stored_members(&darc), stored_members(&darc_now));
            assert_eq!(d_now[1], d_then[1]);
            assert_eq!(d_now[1], text(500, 2));
            assert!(!changed(root, &at("b.bin")).unwrap());
            // the sibling member keeps its stored bytes; the changed one is zlib again
            let now = std::fs::read(root.join(&file)).unwrap();
            let (then_m, now_m) = (stored_members(&rzpk), stored_members(&now));
            assert_eq!(now_m[1], then_m[1]);
            assert_eq!(&now_m[0][..2], &[0x78, 0x9C]);
            assert!(restore(root, &at("a.arc::model.bch")).unwrap());
            assert_eq!(std::fs::read(root.join(&file)).unwrap(), rzpk);
        }

        #[test]
        fn cpk_cpk_crilayla_write_three_levels() {
            let plain = text(0x900, 4);
            let cri = crilayla_literals(&plain);
            let kept = text(300, 6);
            let inner = cpk_bytes(
                32,
                &[(&cri, plain.len() as u64), (&kept, kept.len() as u64)],
            );
            let (first, last) = (text(200, 7), text(260, 8));
            let outer = cpk_bytes(
                128,
                &[
                    (&first, first.len() as u64),
                    (&inner, inner.len() as u64),
                    (&last, last.len() as u64),
                ],
            );
            let (dir, file) = loose("x.cpk", &outer);
            let root = dir.path();
            let at = |s: &str| format!("{file}::{s}");
            assert_eq!(read(root, &at("1::0")).unwrap(), plain);
            assert_eq!(
                wraps(root, &at("1::0")).unwrap(),
                [None, None, Some(Wrap::Crilayla)]
            );
            let new = text(0xA00, 9);
            assert!(write(root, &at("1::0"), &new).unwrap());
            assert_eq!(read(root, &at("1::0")).unwrap(), new);
            assert_eq!(read(root, &at("1::1")).unwrap(), kept);
            let now = std::fs::read(root.join(&file)).unwrap();
            let (o_then, o_now) = (stored_members(&outer), stored_members(&now));
            assert_eq!(
                (&o_now[0], &o_now[2]),
                (&o_then[0], &o_then[2]),
                "outer kept"
            );
            let i_now = stored_members(&o_now[1]);
            assert_eq!(
                crate::crilayla::decompress(&i_now[0]).unwrap(),
                new,
                "packed again"
            );
            assert_eq!(i_now[1], kept);
            let c = crate::cpk::read_head(&o_now[1], o_now[1].len() as u64).unwrap();
            assert!(c.entries[0].file_size < c.entries[0].extract_size);
            assert!(changed(root, &at("1")).unwrap());
            assert!(!changed(root, &at("0")).unwrap());
            assert!(restore(root, &at("1::0")).unwrap());
            assert_eq!(std::fs::read(root.join(&file)).unwrap(), outer);
        }

        #[test]
        fn farc_in_ndcf_in_rzpk_restore_exact() {
            // RZPK members are always zlib: the NDCF sits in a DARC member (as the samples'
            // RZPK DARCs and NDCF DARCs do), the FARC in the NDCF
            let x = text(700, 1);
            let farc = farc_bytes(4, false, &[("x.bin", &x), ("y.bin", &text(90, 2))]);
            let nd = ndcf::compress(&farc).unwrap();
            let darc = darc_bytes(&[("f.ndcf", nd), ("z.bin", text(50, 3))]);
            let rzpk = rzpk_bytes(true, (1, 2), &[("a.arc", &darc), ("k.bin", &text(64, 4))]);
            let (dir, file) = loose("r.rzpk", &rzpk);
            let root = dir.path();
            let at = |s: &str| format!("{file}::{s}");
            assert_eq!(read(root, &at("a.arc::f.ndcf::x.bin")).unwrap(), x);
            assert_eq!(
                wraps(root, &at("a.arc::f.ndcf::x.bin")).unwrap(),
                [None, Some(Wrap::Zlib), Some(Wrap::Ndcf), None]
            );
            let new = text(1900, 5);
            assert!(write(root, &at("a.arc::f.ndcf::x.bin"), &new).unwrap());
            assert_eq!(read(root, &at("a.arc::f.ndcf::x.bin")).unwrap(), new);
            assert_eq!(
                read(root, &at("a.arc::f.ndcf::y.bin")).unwrap(),
                text(90, 2)
            );
            assert_eq!(read(root, &at("a.arc::z.bin")).unwrap(), text(50, 3));
            assert!(changed(root, &at("a.arc::f.ndcf")).unwrap());
            assert!(!changed(root, &at("k.bin")).unwrap());
            assert!(restore(root, &at("a.arc::f.ndcf::x.bin")).unwrap());
            assert_eq!(std::fs::read(root.join(&file)).unwrap(), rzpk);
        }

        #[test]
        fn camelot_around_darc_nested() {
            let a = text(900, 1);
            let inner = darc_bytes(&[("a.bin", a.clone()), ("b.bin", text(80, 2))]);
            let cam = camelot::compress(&inner).unwrap();
            let sib = text(400, 3);
            let top = darc_bytes(&[("c.bin", cam.clone()), ("s.bin", sib.clone())]);
            let (dir, file) = loose("t.arc", &top);
            let root = dir.path();
            let at = |s: &str| format!("{file}::{s}");
            let mut seen = Vec::new();
            walk(root, &file, &mut |m| {
                seen.push((m.address.to_string(), m.codec));
                Step::Enter
            })
            .unwrap();
            assert!(
                seen.contains(&(at("c.bin"), Some(Wrap::Camelot))),
                "{seen:?}"
            );
            assert!(
                seen.iter().any(|(a, _)| *a == at("c.bin::a.bin")),
                "{seen:?}"
            );
            assert_eq!(read(root, &at("c.bin::a.bin")).unwrap(), a);
            let new = text(2500, 4);
            assert!(write(root, &at("c.bin::a.bin"), &new).unwrap());
            assert_eq!(read(root, &at("c.bin::a.bin")).unwrap(), new);
            let now = std::fs::read(root.join(&file)).unwrap();
            let m = stored_members(&now);
            assert_eq!(m[1], sib);
            assert_eq!(m[0][0], camelot::TYPE, "packed again");
            assert!(camelot::validate(&m[0]).is_ok());
            assert!(changed(root, &at("c.bin")).unwrap());
            assert!(restore(root, &at("c.bin::a.bin")).unwrap());
            assert_eq!(std::fs::read(root.join(&file)).unwrap(), top);
        }

        #[test]
        fn a_chain_member_opens_as_a_chain() {
            let (c, plains) = chain();
            // one LZ11 stream plus junk is no chain
            let mut junk = lz11::compress(&text(300, 1));
            junk.resize(junk.len().div_ceil(4) * 4, 0);
            junk.extend([0x11, 1, 2, 3, 4, 5, 6, 7]);
            let top = darc_bytes(&[("c.bin", c.clone()), ("j.bin", junk)]);
            let (dir, file) = loose("t.arc", &top);
            let root = dir.path();
            let at = |s: &str| format!("{file}::{s}");
            crate::lzchain::forget_recent();
            let before = crate::lzchain::scans_so_far();
            assert_eq!(read(root, &at("c.bin::1")).unwrap(), plains[1]);
            assert_eq!(
                crate::lzchain::scans_so_far() - before,
                1,
                "one scan per read"
            );
            assert_eq!(
                wraps(root, &at("c.bin::1")).unwrap(),
                [None, None, Some(Wrap::Lz11)]
            );
            assert!(read(root, &at("j.bin::0")).is_err());
            let (kind, listed) = list(root, &at("c.bin")).unwrap();
            assert_eq!((kind, listed.len()), (Kind::LzChain, 3));
            let opened = open_container(root, &at("c.bin")).unwrap();
            assert_eq!((opened.kind, opened.members.len()), (Kind::LzChain, 3));
            assert!(list(root, &at("j.bin")).is_err());
            let mut seen = Vec::new();
            walk(root, &file, &mut |m| {
                seen.push(m.address.to_string());
                Step::Enter
            })
            .unwrap();
            for i in 0..3 {
                assert!(seen.contains(&at(&format!("c.bin::{i}"))), "{seen:?}");
            }
            assert!(
                !seen.iter().any(|a| a.starts_with(&at("j.bin::"))),
                "{seen:?}"
            );
            let mut grown = plains[1].clone();
            grown.extend(text(500, 7));
            assert!(write(root, &at("c.bin::1"), &grown).unwrap());
            assert_eq!(read(root, &at("c.bin::1")).unwrap(), grown);
            let marks = changed_addresses_until(root, &file, &|| false)
                .unwrap()
                .unwrap();
            assert!(marks.contains(&at("c.bin::1")), "{marks:?}");
            assert!(!marks.contains(&at("c.bin::0")), "{marks:?}");
            assert_eq!(read(root, &at("c.bin::2")).unwrap(), plains[2]);
            assert!(changed(root, &at("c.bin")).unwrap());
            assert!(!changed(root, &at("c.bin::0")).unwrap());
            assert!(restore(root, &at("c.bin::1")).unwrap());
            assert_eq!(std::fs::read(root.join(&file)).unwrap(), top);
        }

        #[test]
        fn a_chain_inside_a_wrapper_opens_as_a_chain() {
            let (c, plains) = chain();
            let top = darc_bytes(&[
                ("y.bin", ndcf::compress(&c).unwrap()),
                ("s.bin", text(30, 1)),
            ]);
            let (dir, file) = loose("t.arc", &top);
            let root = dir.path();
            let at = |s: &str| format!("{file}::{s}");
            assert_eq!(read(root, &at("y.bin::2")).unwrap(), plains[2]);
            let (kind, listed) = list(root, &at("y.bin")).unwrap();
            assert_eq!((kind, listed.len()), (Kind::LzChain, 3));
            assert_eq!(
                wraps(root, &at("y.bin::2")).unwrap(),
                [None, Some(Wrap::Ndcf), Some(Wrap::Lz11)]
            );
            let new = [plains[0].clone(), text(200, 2)].concat();
            assert!(write(root, &at("y.bin::0"), &new).unwrap());
            assert_eq!(read(root, &at("y.bin::0")).unwrap(), new);
            assert_eq!(read(root, &at("y.bin::1")).unwrap(), plains[1]);
            assert!(restore(root, &at("y.bin::0")).unwrap());
            assert_eq!(std::fs::read(root.join(&file)).unwrap(), top);
        }

        /// Bytes that do not pack.
        fn noise(n: usize, seed: u32) -> Vec<u8> {
            let mut x = seed;
            (0..n)
                .map(|_| {
                    x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    (x >> 16) as u8
                })
                .collect()
        }

        /// The LZ11 streams of `plains` joined with zero fill.
        fn joined(plains: &[Vec<u8>]) -> Vec<u8> {
            let mut c = Vec::new();
            for p in plains {
                c.extend(lz11::compress(p));
                c.resize(c.len().div_ceil(4) * 4, 0);
            }
            assert!(crate::lzchain::scan(&c).is_some(), "the fixture is a chain");
            c
        }

        #[test]
        fn a_stored_chain_member_is_told_by_its_full_check_once() {
            // stored CPK members larger than a peek: a chain whose first stream ends inside the
            // head, one whose first stream runs past it, and one stream plus junk
            let plains = [text(100, 1), noise(9000, 2), text(300, 3)];
            let early = joined(&plains);
            let late_plains = [noise(6000, 4), text(200, 5)];
            let late = joined(&late_plains);
            assert!(
                lz11::compress(&late_plains[0]).len() > PEEK,
                "runs past the head"
            );
            assert!(early.len() > PEEK + TAIL && late.len() > PEEK + TAIL);
            let mut junk = lz11::compress(&text(100, 4));
            junk.resize(junk.len().div_ceil(4) * 4, 0);
            junk.extend(noise(PEEK + TAIL, 5));
            let other = text(5000, 6);
            let top = cpk_bytes(
                32,
                &[
                    (&early, early.len() as u64),
                    (&junk, junk.len() as u64),
                    (&other, other.len() as u64),
                    (&late, late.len() as u64),
                ],
            );
            let (dir, file) = loose("s.cpk", &top);
            let root = dir.path();
            let at = |s: &str| format!("{file}::{s}");
            let walked = || {
                let mut seen = Vec::new();
                let before = (wrap::decoded_so_far().0, crate::lzchain::scans_so_far());
                walk(root, &file, &mut |m| {
                    seen.push((m.address.to_string(), m.whole));
                    Step::Enter
                })
                .unwrap();
                let cost = (
                    wrap::decoded_so_far().0 - before.0,
                    crate::lzchain::scans_so_far() - before.1,
                );
                (seen, cost)
            };
            let (seen, _) = walked();
            let has = |a: &str| seen.iter().any(|(s, _)| *s == at(a));
            for i in 0..3 {
                assert!(has(&format!("0::{i}")), "{seen:?}");
            }
            assert!(has("3::0") && has("3::1"), "{seen:?}");
            assert!(has("1") && !seen.iter().any(|(a, _)| a.starts_with(&at("1::"))));
            // the junk member is shown by its head, as any stored member
            assert!(seen.contains(&(at("1"), false)), "{seen:?}");
            // an address opens what the walk goes into, and nothing else
            for (member, chain) in [("0", true), ("1", false), ("2", false), ("3", true)] {
                let listed = list(root, &at(member)).map(|(k, _)| k).ok();
                assert_eq!(listed == Some(Kind::LzChain), chain, "{member}");
            }
            assert_eq!(read(root, &at("0::1")).unwrap(), plains[1]);
            assert_eq!(read(root, &at("3::0")).unwrap(), late_plains[0]);
            // the verdicts are kept: a second walk neither decodes nor scans
            let (again, cost) = walked();
            let addresses =
                |v: &[(String, bool)]| v.iter().map(|(a, _)| a.clone()).collect::<Vec<_>>();
            assert_eq!(addresses(&again), addresses(&seen));
            assert_eq!(cost, (0, 0));
        }

        /// A reader whose reads touching `bad` fail.
        struct Failing<'a> {
            inner: Cursor<&'a [u8]>,
            bad: std::ops::Range<u64>,
        }

        impl Read for Failing<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let at = self.inner.position();
                let end = at + buf.len() as u64;
                if at < self.bad.end && end > self.bad.start {
                    return Err(std::io::ErrorKind::Other.into());
                }
                self.inner.read(buf)
            }
        }

        impl Seek for Failing<'_> {
            fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
                self.inner.seek(to)
            }
        }

        #[test]
        fn a_stored_member_that_cannot_be_read_whole_is_shown_by_its_head() {
            let c = joined(&[text(100, 1), noise(9000, 2), text(300, 3)]);
            let other = text(400, 6);
            let top = cpk_bytes(32, &[(&c, c.len() as u64), (&other, other.len() as u64)]);
            let len = top.len() as u64;
            let m = &container::list(Kind::Cpk, &mut Cursor::new(&top[..]), len).unwrap()[0];
            // the middle of the chain fails to read; its head and tail read
            let mid = m.range.start + PEEK as u64 + 16;
            let mut src = Failing {
                inner: Cursor::new(&top[..]),
                bad: mid..mid + 1,
            };
            let mut seen = Vec::new();
            walk_level(
                Kind::Cpk,
                None,
                &mut src,
                len,
                "f",
                1,
                0,
                false,
                &mut WalkCache::none(),
                &mut Hooks {
                    admit: &mut |_, _| true,
                    listed: &mut |_, _, _, _| {},
                    whole: false,
                },
                &mut |s| {
                    seen.push((s.address.to_string(), s.whole));
                    Step::Enter
                },
            );
            assert_eq!(
                seen,
                [("f::0".to_string(), false), ("f::1".to_string(), true)]
            );
        }

        #[test]
        fn changed_chain_streams_are_told_by_each_sides_own_streams() {
            // then: three literal streams; now: one longer literal stream over the first two
            // and the third, the same rounded length, the longer one holding then's second
            // header at then's second offset, so then's streams fit now's headers
            let lit = |plain: &[u8]| literal_lz11(plain);
            let mut found = None;
            for n in 40usize..200 {
                let s = lit(&vec![b'a'; n]).len();
                // no fill between streams: then's gaps would be now's bytes
                if s % 4 != 0 {
                    continue;
                }
                let step = s;
                // a literal stream of 2 * step bytes, its plain byte at offset `step` free
                let Some(l) = (1..4 * step).find(|&l| lit(&vec![0; l]).len() == 2 * step) else {
                    continue;
                };
                let lane = |o: usize| {
                    (o >= 4 && (o - 4) % 9 != 0).then(|| (o - 4) / 9 * 8 + (o - 4) % 9 - 1)
                };
                if (step..step + 4).all(|o| lane(o).is_some()) {
                    found = Some((n, step, l, lane));
                    break;
                }
            }
            let (n, step, l, lane) = found.expect("a layout");
            let streams: Vec<Vec<u8>> = (0..3u8).map(|i| lit(&vec![b'p' + i; n])).collect();
            let chain = |parts: &[&[u8]]| {
                let mut b = Vec::new();
                for p in parts {
                    b.extend(*p);
                    b.resize(b.len().div_ceil(4) * 4, 0);
                }
                b
            };
            let then = chain(&[&streams[0], &streams[1], &streams[2]]);
            let mut plain = text(l, 9);
            for (k, o) in (step..step + 4).enumerate() {
                plain[lane(o).unwrap()] = streams[1][k];
            }
            let long = lit(&plain);
            let now = chain(&[&long, &streams[2]]);
            assert_eq!((now.len(), then.len()), (3 * step, 3 * step));
            assert_eq!(crate::lzchain::scan(&now).unwrap().streams.len(), 2);
            let hazard = crate::lzchain::scan(&then).unwrap().streams;
            assert!(
                crate::lzchain::from_streams(&now, &hazard).is_some(),
                "the trap is set"
            );
            let top = darc_bytes(&[("c.bin", then.clone()), ("s.bin", text(30, 1))]);
            let (dir, file) = loose("t.arc", &top);
            let root = dir.path();
            let at = |s: &str| format!("{file}::{s}");
            assert!(write(root, &at("c.bin"), &now).unwrap());
            let marks = changed_addresses_until(root, &file, &|| false)
                .unwrap()
                .unwrap();
            // listed by then's streams, now's third range would be then's third stream and look
            // unchanged; by its own, now has two members and then's third is gone
            assert!(marks.contains(&at("c.bin::0")), "{marks:?}");
            assert!(marks.contains(&at("c.bin::1")), "{marks:?}");
            assert!(marks.contains(&at("c.bin::2")), "{marks:?}");
        }

        #[test]
        fn a_walk_cache_of_the_old_format_or_with_streams_that_do_not_fit_is_not_used() {
            let (c, plains) = chain();
            let (dir, file) = loose("c.bin", &c);
            let root = dir.path();
            let cache = root
                .join(crate::walk_cache::WALKS)
                .join(format!("{file}.walk"));
            let walked = || {
                let mut seen = Vec::new();
                crate::lzchain::forget_recent();
                let scans = crate::lzchain::scans_so_far();
                walk(root, &file, &mut |m| {
                    seen.push((m.address.to_string(), m.len));
                    Step::Skip
                })
                .unwrap();
                (seen, crate::lzchain::scans_so_far() - scans)
            };
            let want: Vec<(String, u64)> = (0..3)
                .map(|i| (format!("{file}::{i}"), plains[i].len() as u64))
                .collect();
            assert_eq!(walked(), (want.clone(), 1));
            assert_eq!(walked(), (want.clone(), 0), "from the cache");
            // a v9 file (2D bundles no containers) is no cache: scanned again, written anew as v10
            let mut b = std::fs::read(&cache).unwrap();
            assert_eq!(&b[..8], b"CTWALK\x00\x0A");
            b[7] = 9;
            std::fs::write(&cache, &b).unwrap();
            assert_eq!(walked(), (want.clone(), 1));
            assert_eq!(&std::fs::read(&cache).unwrap()[..8], b"CTWALK\x00\x0A");
            // a record whose streams are sound but do not fit the file: the chain is checked in
            // full, its members as they are
            let key = file_key(&root.join(&file)).unwrap();
            let mut known =
                crate::walk_cache::decode(&std::fs::read(&cache).unwrap(), key).unwrap();
            let top = known.get_mut(&file).unwrap();
            top.children = None;
            let s = top.streams.as_mut().unwrap();
            let last = s.last_mut().unwrap();
            last.1 = c.len() as u64 + 40;
            std::fs::write(&cache, crate::walk_cache::encode(key, &known)).unwrap();
            assert_eq!(walked(), (want, 1));
        }

        #[test]
        fn a_stated_zlib_member_is_decoded_once() {
            let parts: Vec<Vec<u8>> = (0..3u8).map(|i| text(2000 + 100 * i as usize, i)).collect();
            let named: Vec<(String, &[u8])> = parts
                .iter()
                .enumerate()
                .map(|(i, p)| (format!("m{i}.bin"), &p[..]))
                .collect();
            let refs: Vec<(&str, &[u8])> = named.iter().map(|(n, p)| (n.as_str(), *p)).collect();
            let rzpk = rzpk_bytes(false, (0, 0), &refs);
            let (dir, file) = loose("z.rzpk", &rzpk);
            let root = dir.path();
            let count = |f: &mut dyn FnMut()| {
                let (d, u) = (wrap::decoded_so_far().0, wrap::unpacked_so_far().0);
                f();
                (wrap::decoded_so_far().0 - d, wrap::unpacked_so_far().0 - u)
            };
            let walked = count(&mut || {
                let hooks = &mut Hooks {
                    admit: &mut |_, _| true,
                    listed: &mut |_, _, _, _| {},
                    whole: false,
                };
                walk_admitted(root, &file, false, hooks, &mut |_| Step::Enter).unwrap();
            });
            assert_eq!(walked, (3, 3), "a walk: one decode per member");
            let at = format!("{file}::m1.bin");
            assert_eq!(count(&mut || drop(read(root, &at).unwrap())), (1, 1));
            assert_eq!(count(&mut || drop(wraps(root, &at).unwrap())), (1, 1));
            let top = top_plain(&file, rzpk.clone()).unwrap();
            assert_eq!(count(&mut || drop(read_in(&at, &top).unwrap())), (1, 1));
            let mut kinds = 0;
            let pass = count(&mut || {
                let len = rzpk.len() as u64;
                let list = container::list(Kind::Rzpk, &mut Cursor::new(&rzpk), len).unwrap();
                for m in &list {
                    let s = rzpk[m.range.start as usize..m.range.end as usize].to_vec();
                    let (w, _) = container::plain_member(0, m.stated, s, MAX_MEMBER).unwrap();
                    kinds += usize::from(w == Some(Wrap::Zlib));
                }
            });
            assert_eq!(
                (pass, kinds),
                ((3, 3), 3),
                "the kind pass: one decode per member"
            );
        }

        #[test]
        fn walk_cache_keeps_new_codecs_second_walk_decodes_nothing() {
            let small = |seed: u8| darc_bytes(&[("in.bin", text(600, seed))]);
            let (c, _) = chain();
            let cri_plain = small(5);
            let cri = crilayla_literals(&cri_plain);
            let files: Vec<(&str, Vec<u8>)> = vec![
                (
                    "r.rzpk",
                    rzpk_bytes(
                        false,
                        (0, 0),
                        &[("a.arc", &small(1)), ("b.bin", &text(700, 2))],
                    ),
                ),
                (
                    "f.farc",
                    farc_bytes(
                        4,
                        false,
                        &[
                            ("n.ndcf", &ndcf::compress(&small(3)).unwrap()),
                            ("c.cam", &camelot::compress(&small(4)).unwrap()),
                            ("l.bin", &c),
                            ("p.bin", &text(5000, 6)),
                        ],
                    ),
                ),
                (
                    "x.cpk",
                    cpk_bytes(
                        32,
                        &[
                            (&cri, cri_plain.len() as u64),
                            (&small(7), small(7).len() as u64),
                        ],
                    ),
                ),
                ("c.bin", c.clone()),
                ("t.ndcf", ndcf::compress(&small(8)).unwrap()),
                ("t.cam", camelot::compress(&small(9)).unwrap()),
            ];
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            for (name, b) in &files {
                let full = root.join("0000/romfs").join(name);
                std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                std::fs::write(full, b).unwrap();
            }
            let walk_all = || {
                let mut seen = Vec::new();
                crate::lzchain::forget_recent();
                let counts = (
                    wrap::decoded_so_far().0,
                    wrap::unpacked_so_far().0,
                    crate::lzchain::scans_so_far(),
                );
                for (name, _) in &files {
                    walk(root, &format!("0000/romfs/{name}"), &mut |m| {
                        seen.push((m.address.to_string(), m.len));
                        Step::Enter
                    })
                    .unwrap();
                }
                let now = (
                    wrap::decoded_so_far().0 - counts.0,
                    wrap::unpacked_so_far().0 - counts.1,
                    crate::lzchain::scans_so_far() - counts.2,
                );
                (seen, now)
            };
            let (first, cost) = walk_all();
            assert!(cost.0 > 0 && cost.1 > 0 && cost.2 > 0, "{cost:?}");
            // every new kind and wrapper was gone into
            for inner in [
                "r.rzpk::a.arc::in.bin",
                "f.farc::n.ndcf::in.bin",
                "f.farc::c.cam::in.bin",
                "f.farc::l.bin::2::m.bin",
                "x.cpk::0::in.bin",
                "c.bin::1::m.bin",
                "t.ndcf::in.bin",
                "t.cam::in.bin",
            ] {
                let want = format!("0000/romfs/{inner}");
                assert!(first.iter().any(|(a, _)| *a == want), "{want}: {first:?}");
            }
            let (second, cost) = walk_all();
            assert_eq!(second, first);
            assert_eq!(
                cost,
                (0, 0, 0),
                "decodes, unpacks, scans on the second walk"
            );
        }
    }
}
