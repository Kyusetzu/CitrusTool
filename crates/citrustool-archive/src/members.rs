//! Files inside a project's GARC archives, read and written by their address
//! (`0000/romfs/a/0/8/0::0012`, `…::0012.1`, `…::0012::3`).
//!
//! A member reads as plain bytes: an entry stored LZ10- or LZ11-packed is unpacked (judged with the
//! strict [`wrap::detect`] over its whole stored bytes), a pack member is its range of the pack, trailing
//! padding included. A write packs again what was packed, rebuilds the pack and streams the GARC
//! into a file beside it, which then takes its place. The first change of any member keeps the
//! whole archive once under the caller's originals folder; a restore takes the member from there
//! and drops the kept archive once every sub-file equals it again.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::ArchiveError;
use crate::address::{self, Address};
use crate::garc::{self, Garc};
use crate::pack::{pack, rebuild_pack, rebuilt_len};
use crate::wrap::{self, Wrap};

const WHAT: &str = "archive member";
/// Where the first change of a GARC through its members keeps the archive, project-relative:
/// one place for every tool, so an archive is kept once, as unpacked, whoever changes it.
pub const ORIGINALS: &str = ".citrus/archive/original";
/// Where the kind cache of archives lives, project-relative (kept by the front end).
pub const KINDS: &str = ".citrus/archive-kinds";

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
fn file_key(path: &Path) -> Option<(u64, u64, u32)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    Some((meta.len(), modified.as_secs(), modified.subsec_nanos()))
}

/// Before a write of the archive `file`: a kind cache made for another state of it (another
/// program changed it since) is dropped, so the next read of its kinds reads every entry.
fn drop_stale_kinds(root: &Path, file: &str) {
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

/// The address of `path` when it names a member of a GARC under `root`: it parses as one and the
/// file before the first `::` starts with `CRAG`. Anything else (a DARC's `::` members among it)
/// is not one.
pub fn address_of(root: &Path, path: &str) -> Option<Address> {
    let a = address::parse(path)?;
    let full = checked(root, &a.file).ok()?;
    let mut magic = [0u8; 4];
    File::open(full).ok()?.read_exact(&mut magic).ok()?;
    (&magic == b"CRAG").then_some(a)
}

/// Whether `path` names a member of a GARC under `root` (see [`address_of`]).
pub fn is_member(root: &Path, path: &str) -> bool {
    address_of(root, path).is_some()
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
fn safe_under(root: &Path, base: &str, file: &str) -> Result<PathBuf, ArchiveError> {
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

/// The folders (project-relative) where the tools keep their originals of whole files:
/// `.citrus/<tool>/original`, the shared one of [`ORIGINALS`] aside.
pub fn tool_originals(root: &Path) -> Vec<String> {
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

/// [`original_of`] over every tool's folder.
fn first_original(root: &Path, file: &str) -> Result<Option<PathBuf>, ArchiveError> {
    let tools = tool_originals(root);
    let tools: Vec<&str> = tools.iter().map(String::as_str).collect();
    original_of(root, file, &tools)
}

fn parse(address: &str) -> Result<Address, ArchiveError> {
    address::parse(address).ok_or_else(|| refuse(format!("{address} is no member address")))
}

fn open(full: &Path) -> Result<(BufReader<File>, Garc), ArchiveError> {
    let mut r = BufReader::new(File::open(full)?);
    let g = garc::read_tables(&mut r)?;
    Ok((r, g))
}

/// The stored bytes of the addressed sub-file, bounded by [`MAX_MEMBER`].
fn stored(r: &mut BufReader<File>, g: &Garc, a: &Address) -> Result<Vec<u8>, ArchiveError> {
    let s = g
        .sub(a.entry, a.sub)
        .ok_or_else(|| refuse(format!("no entry {}.{}", a.entry, a.sub)))?;
    if s.length > MAX_MEMBER {
        return Err(refuse("the entry is larger than 64 MiB"));
    }
    garc::read_sub(r, g, a.entry, a.sub)
}

/// Stored bytes as plain ones, and how they were packed.
fn unpack(stored: Vec<u8>) -> Result<(Vec<u8>, Option<Wrap>), ArchiveError> {
    match wrap::detect(&stored) {
        None => Ok((stored, None)),
        Some(_) => wrap::unwrap(&stored).map(|(w, plain)| (plain, w)),
    }
}

/// Plain bytes stored the way `wrap` says: packed again if they were packed. A plain entry must
/// read back as written, not as unpacked data.
fn repack(wrap: Option<Wrap>, plain: Vec<u8>, at: &str) -> Result<Vec<u8>, ArchiveError> {
    match wrap {
        Some(w) => Ok(wrap::pack(w, plain)),
        None => match wrap::detect(&plain) {
            Some(w) => Err(refuse(format!(
                "{at}these bytes would read as {}-packed; a plain entry cannot hold them",
                w.name()
            ))),
            None => Ok(plain),
        },
    }
}

/// The pack member `m` of `plain`.
fn member<'a>(plain: &'a [u8], m: usize, a: &Address) -> Result<&'a [u8], ArchiveError> {
    let p = pack(plain).ok_or_else(|| refuse(format!("entry {} holds no pack", a.entry)))?;
    let range = p
        .members
        .get(m)
        .ok_or_else(|| refuse(format!("the pack has no member {m}")))?;
    Ok(&plain[range.clone()])
}

/// `plain` (a pack) with member `m` replaced by `bytes`.
fn with_member(plain: &[u8], m: usize, bytes: &[u8], a: &Address) -> Result<Vec<u8>, ArchiveError> {
    let p = pack(plain).ok_or_else(|| refuse(format!("entry {} holds no pack", a.entry)))?;
    if m >= p.members.len() {
        return Err(refuse(format!("the pack has no member {m}")));
    }
    if rebuilt_len(&p, &BTreeMap::from([(m, bytes.len() as u64)])) > MAX_MEMBER {
        return Err(refuse("the entry would be larger than 64 MiB"));
    }
    Ok(rebuild_pack(
        plain,
        &p,
        &BTreeMap::from([(m, bytes.to_vec())]),
    ))
}

/// `plain` (a pack) with the members in `replace` swapped in, the pack built once.
fn with_members(
    plain: &[u8],
    replace: &BTreeMap<usize, Vec<u8>>,
    a: &Address,
) -> Result<Vec<u8>, ArchiveError> {
    let p = pack(plain).ok_or_else(|| refuse(format!("entry {} holds no pack", a.entry)))?;
    if let Some(m) = replace.keys().find(|&&m| m >= p.members.len()) {
        return Err(refuse(format!("the pack has no member {m}")));
    }
    let lens = replace.iter().map(|(m, b)| (*m, b.len() as u64)).collect();
    if rebuilt_len(&p, &lens) > MAX_MEMBER {
        return Err(refuse(format!(
            "entry {} would be larger than 64 MiB",
            address::format(a)
        )));
    }
    Ok(rebuild_pack(plain, &p, replace))
}

/// The plain bytes of the member at `address` in the project at `root`. Reading below the
/// originals folder (`root.join(originals)`) gives the member as unpacked.
pub fn read(root: &Path, address: &str) -> Result<Vec<u8>, ArchiveError> {
    let a = parse(address)?;
    let (mut r, g) = open(&checked(root, &a.file)?)?;
    let (plain, _) = unpack(stored(&mut r, &g, &a)?)?;
    match a.member {
        None => Ok(plain),
        Some(m) => Ok(member(&plain, m, &a)?.to_vec()),
    }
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

/// The archive at `full` rewritten from `r` (read as `g`) with `stored` in place: the new file
/// is written first, then the original is kept (`keep`, on the first change only), then the new
/// file takes the archive's place. A rewrite that fails keeps nothing; an original made here is
/// removed again when the new file cannot take its place.
fn rewrite_kept(
    root: &Path,
    file: &str,
    full: &Path,
    mut r: BufReader<File>,
    g: &Garc,
    stored: &BTreeMap<(usize, usize), Vec<u8>>,
    keep: Keep,
) -> Result<(), ArchiveError> {
    let temp = stage(full, |w| garc::rewrite(&mut r, g, stored, w));
    drop(r);
    let temp = temp?;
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
    })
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

/// Streams the GARC at `full` (read as `g` from `r`) again with `stored` in place of sub-file
/// `(entry, sub)`.
fn rewrite_one(
    full: &Path,
    mut r: BufReader<File>,
    g: &Garc,
    a: &Address,
    stored: Vec<u8>,
) -> Result<(), ArchiveError> {
    let replace = BTreeMap::from([((a.entry, a.sub), stored)]);
    let written = replace_file(full, |w| garc::rewrite(&mut r, g, &replace, w));
    drop(r);
    written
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

/// Whether the archive at `full` is, byte for byte, the kept one at `backup` with only the
/// sub-files of `replace` stored as given (as member writes leave it): the kept archive
/// rewritten that way, streamed against the archive, nothing written.
fn only_these_differ(
    full: &Path,
    backup: &Path,
    replace: &BTreeMap<(usize, usize), Vec<u8>>,
) -> Result<bool, ArchiveError> {
    let (mut rb, gb) = open(backup)?;
    let mut cmp = SameAs {
        other: BufReader::new(File::open(full)?),
        same: true,
        piece: Vec::new(),
    };
    // a kept archive this writer cannot rewrite (overlapping slots) is not taken whole
    if garc::rewrite(&mut rb, &gb, replace, &mut cmp).is_err() || !cmp.same {
        return Ok(false);
    }
    let mut rest = [0u8; 1];
    Ok(cmp.other.read(&mut rest)? == 0)
}

/// Writes `bytes` (plain) as the member at `address`: packed again if the entry is LZ11, into its
/// pack if it is a pack member. The first change of the archive keeps it as it was under
/// [`ORIGINALS`]. False when the member holds these bytes already.
pub fn write(root: &Path, address: &str, bytes: &[u8]) -> Result<bool, ArchiveError> {
    write_keeping(root, address, bytes, Keep::Original)
}

/// [`write`], keeping the archive's original as `keep` says.
pub fn write_keeping(
    root: &Path,
    address: &str,
    bytes: &[u8],
    keep: Keep,
) -> Result<bool, ArchiveError> {
    let a = parse(address)?;
    let full = checked(root, &a.file)?;
    drop_stale_kinds(root, &a.file);
    kept(root, &a.file)?;
    if bytes.len() as u64 > MAX_MEMBER {
        return Err(refuse("the member would be larger than 64 MiB"));
    }
    let (mut r, g) = open(&full)?;
    let (plain, lz) = unpack(stored(&mut r, &g, &a)?)?;
    let new = match a.member {
        None => bytes.to_vec(),
        Some(m) => with_member(&plain, m, bytes, &a)?,
    };
    // packing again may give other bytes for the same content: the content decides
    if new == plain {
        return Ok(false);
    }
    let new = repack(lz, new, "")?;
    let replace = BTreeMap::from([((a.entry, a.sub), new)]);
    rewrite_kept(root, &a.file, &full, r, &g, &replace, keep)?;
    Ok(true)
}

/// Puts the member at `address` back from the archive's one original ([`original_of`]: kept
/// under [`ORIGINALS`] or as a tool's whole-file backup); once every sub-file of
/// the archive equals the kept one, the kept archive itself goes back in place (byte for byte,
/// padding included) and is no longer kept. False when nothing was kept or nothing changes.
pub fn restore(root: &Path, address: &str) -> Result<bool, ArchiveError> {
    let a = parse(address)?;
    let full = checked(root, &a.file)?;
    drop_stale_kinds(root, &a.file);
    let Some(backup) = first_original(root, &a.file)? else {
        return Ok(false);
    };
    let (mut br, bg) = open(&backup)?;
    let then_stored = stored(&mut br, &bg, &a)?;
    drop(br);
    let then_whole = then_stored.clone();
    let (mut r, g) = open(&full)?;
    let now_stored = stored(&mut r, &g, &a)?;
    let new = match a.member {
        None => then_stored,
        Some(m) => {
            let (then_plain, lz) = unpack(then_stored.clone())?;
            let (now_plain, _) = unpack(now_stored.clone())?;
            let rebuilt = with_member(&now_plain, m, member(&then_plain, m, &a)?, &a)?;
            if rebuilt == then_plain {
                then_stored
            } else if rebuilt == now_plain {
                now_stored.clone()
            } else if let Some(w) = lz {
                wrap::pack(w, rebuilt)
            } else {
                rebuilt
            }
        }
    };
    // the last change taken back: the kept archive goes back as it is, no rewrite needed. Only
    // when the archive differs from it in this sub-file alone, as a member write makes it (a
    // whole-file edit elsewhere, in padding or the header, stays)
    let only = if now_stored == then_whole {
        BTreeMap::new()
    } else {
        BTreeMap::from([((a.entry, a.sub), now_stored.clone())])
    };
    if new == then_whole && only_these_differ(&full, &backup, &only)? {
        drop(r);
        std::fs::rename(&backup, &full)?;
        prune(root, &backup, &a.file);
        return Ok(true);
    }
    let changed = new != now_stored;
    if changed {
        rewrite_one(&full, r, &g, &a, new)?;
    }
    Ok(changed)
}

/// Puts the GARC `file` back whole as kept under [`ORIGINALS`] (moved, not read, so its
/// size does not matter): the way back for a whole archive changed through its members. False when
/// no GARC is kept for `file` (then the caller's own restore applies).
pub fn restore_archive(root: &Path, file: &str) -> Result<bool, ArchiveError> {
    let full = checked(root, file)?;
    drop_stale_kinds(root, file);
    let backup = kept(root, file)?;
    if !starts_as_garc(&backup) {
        return Ok(false);
    }
    std::fs::rename(&backup, &full)?;
    prune(root, &backup, file);
    Ok(true)
}

/// Whether the member at `address` differs from the archive kept under [`ORIGINALS`]: its stored
/// bytes, or for a pack member its range of the unpacked pack. False when nothing is kept.
pub fn changed(root: &Path, address: &str) -> Result<bool, ArchiveError> {
    let a = parse(address)?;
    let full = checked(root, &a.file)?;
    let Some(backup) = first_original(root, &a.file)? else {
        return Ok(false);
    };
    let sub = |path: &Path| -> Result<Option<Vec<u8>>, ArchiveError> {
        let (mut r, g) = open(path)?;
        if g.sub(a.entry, a.sub).is_none() {
            return Ok(None);
        }
        stored(&mut r, &g, &a).map(Some)
    };
    let (now, then) = (sub(&full)?, sub(&backup)?);
    let (Some(now), Some(then)) = (now, then) else {
        return Ok(true);
    };
    match a.member {
        // packed anew, the same content can be other bytes
        None if now == then => Ok(false),
        None => Ok(unpack(now)?.0 != unpack(then)?.0),
        Some(m) => {
            let (now, _) = unpack(now)?;
            let (then, _) = unpack(then)?;
            Ok(member(&now, m, &a).ok() != member(&then, m, &a).ok())
        }
    }
}

/// Whether the GARC `file` differs from the one kept under [`ORIGINALS`], compared in pieces
/// (an archive can be over 1 GB). False when no GARC is kept for it.
pub fn archive_changed(root: &Path, file: &str) -> Result<bool, ArchiveError> {
    let full = checked(root, file)?;
    let backup = kept(root, file)?;
    if !starts_as_garc(&backup) {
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

/// Writes the plain bytes of several sub-files of the GARC `file` at once (keyed by entry and
/// sub-file): each packed again if it was LZ11, the archive rewritten once and kept once under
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
    let full = checked(root, file)?;
    drop_stale_kinds(root, file);
    kept(root, file)?;
    let (mut r, g) = open(&full)?;
    let mut stored_new = BTreeMap::new();
    let keys: std::collections::BTreeSet<(usize, usize)> =
        replace.keys().chain(members.keys()).copied().collect();
    for (entry, sub) in keys {
        let a = Address {
            file: file.to_string(),
            entry,
            sub,
            member: None,
        };
        let (plain, lz) = unpack(stored(&mut r, &g, &a)?)?;
        let mut bytes = replace
            .get(&(entry, sub))
            .cloned()
            .unwrap_or_else(|| plain.clone());
        if let Some(ms) = members.get(&(entry, sub)) {
            bytes = with_members(&bytes, ms, &a)?;
        }
        if bytes.len() as u64 > MAX_MEMBER {
            return Err(refuse(format!(
                "entry {} would be larger than 64 MiB",
                address::format(&a)
            )));
        }
        if bytes == plain {
            continue;
        }
        let new = repack(lz, bytes, &format!("{}: ", address::format(&a)))?;
        stored_new.insert((entry, sub), new);
    }
    if stored_new.is_empty() {
        return Ok(0);
    }
    rewrite_kept(root, file, &full, r, &g, &stored_new, keep)?;
    Ok(stored_new.len())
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
    use crate::testing::{garc_bytes, pack_bytes};
    use crate::{lz10, lz11};

    const GARC: &str = "0000/romfs/a/0/0/0";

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
        assert!(!is_member(root, "0000/romfs/x.arc::0000"));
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
}
