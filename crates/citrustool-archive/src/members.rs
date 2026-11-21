//! Files inside a project's GARC archives, read and written by their address
//! (`0000/romfs/a/0/8/0::0012`, `…::0012.1`, `…::0012::3`).
//!
//! A member reads as plain bytes: an entry stored LZ11-packed is unpacked (judged with the strict
//! [`lz11::is_lz11`] over its whole stored bytes), a pack member is its range of the pack, trailing
//! padding included. A write packs again what was packed, rebuilds the pack and streams the GARC
//! into a file beside it, which then takes its place. The first change of any member keeps the
//! whole archive once under the caller's originals folder; a restore takes the member from there
//! and drops the kept archive once every sub-file equals it again.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::address::{self, Address};
use crate::garc::{self, Garc};
use crate::pack::{pack, rebuild_pack};
use crate::{ArchiveError, lz11};

const WHAT: &str = "archive member";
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
fn checked(root: &Path, file: &str) -> Result<PathBuf, ArchiveError> {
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

/// Stored bytes as plain ones, and whether they were LZ11.
fn unpack(stored: Vec<u8>) -> Result<(Vec<u8>, bool), ArchiveError> {
    if lz11::is_lz11(&stored) {
        let plain = lz11::decompress(&stored).map_err(|e| refuse(e.to_string()))?;
        Ok((plain, true))
    } else {
        Ok((stored, false))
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
    let new = rebuild_pack(plain, &p, &BTreeMap::from([(m, bytes.to_vec())]));
    if new.len() as u64 > MAX_MEMBER {
        return Err(refuse("the entry would be larger than 64 MiB"));
    }
    Ok(new)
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

/// Writes `fill` into a file beside `target` that then takes its place; on any error the new
/// file is removed.
fn replace_file(
    target: &Path,
    fill: impl FnOnce(&mut BufWriter<File>) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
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
        std::fs::rename(&temp, target)?;
        Ok(())
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    done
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

/// Writes `bytes` (plain) as the member at `address`: packed again if the entry is LZ11, into its
/// pack if it is a pack member. The first change of the archive keeps it as it was under
/// `root.join(originals)`. False when the member holds these bytes already.
pub fn write(
    root: &Path,
    address: &str,
    bytes: &[u8],
    originals: &Path,
) -> Result<bool, ArchiveError> {
    let a = parse(address)?;
    let full = checked(root, &a.file)?;
    let backup = checked(&root.join(originals), &a.file)?;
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
    let new = if lz { lz11::compress(&new) } else { new };
    keep_original(&full, &backup)?;
    rewrite_one(&full, r, &g, &a, new)?;
    Ok(true)
}

/// Puts the member at `address` back as kept under `root.join(originals)`; once every sub-file of
/// the archive equals the kept one, the kept archive itself goes back in place (byte for byte,
/// padding included) and is no longer kept. False when nothing was kept or nothing changes.
pub fn restore(root: &Path, address: &str, originals: &Path) -> Result<bool, ArchiveError> {
    let a = parse(address)?;
    let full = checked(root, &a.file)?;
    let backup = checked(&root.join(originals), &a.file)?;
    if !backup.is_file() {
        return Ok(false);
    }
    let (mut br, bg) = open(&backup)?;
    let then_stored = stored(&mut br, &bg, &a)?;
    drop(br);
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
            } else if lz {
                lz11::compress(&rebuilt)
            } else {
                rebuilt
            }
        }
    };
    let changed = new != now_stored;
    if changed {
        rewrite_one(&full, r, &g, &a, new)?;
    } else {
        drop(r);
    }
    if same_subs(&full, &backup)? {
        std::fs::rename(&backup, &full)?;
        return Ok(true);
    }
    Ok(changed)
}

/// Puts the GARC `file` back whole as kept under `root.join(originals)` (moved, not read, so its
/// size does not matter): the way back for a whole archive changed through its members. False when
/// no GARC is kept for `file` (then the caller's own restore applies).
pub fn restore_archive(root: &Path, file: &str, originals: &Path) -> Result<bool, ArchiveError> {
    let full = checked(root, file)?;
    let backup = checked(&root.join(originals), file)?;
    let mut magic = [0u8; 4];
    let kept = File::open(&backup).and_then(|mut f| f.read_exact(&mut magic));
    if kept.is_err() || &magic != b"CRAG" {
        return Ok(false);
    }
    std::fs::rename(&backup, &full)?;
    Ok(true)
}

/// Whether the GARCs at `a` and `b` hold the same sub-files, entry by entry (their stored bytes,
/// compared in pieces).
fn same_subs(a: &Path, b: &Path) -> Result<bool, ArchiveError> {
    let (mut ra, ga) = open(a)?;
    let (mut rb, gb) = open(b)?;
    if ga.entries.len() != gb.entries.len() {
        return Ok(false);
    }
    for (ea, eb) in ga.entries.iter().zip(&gb.entries) {
        if ea.subs.len() != eb.subs.len() {
            return Ok(false);
        }
        for (sa, sb) in ea.subs.iter().zip(&eb.subs) {
            if sa.bit != sb.bit || sa.length != sb.length {
                return Ok(false);
            }
            let at_a = ga.data_offset() + sa.start;
            let at_b = gb.data_offset() + sb.start;
            if !same_range(&mut ra, at_a, &mut rb, at_b, sa.length)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn same_range(
    a: &mut BufReader<File>,
    at_a: u64,
    b: &mut BufReader<File>,
    at_b: u64,
    n: u64,
) -> Result<bool, ArchiveError> {
    const PIECE: u64 = 64 << 10;
    a.seek(SeekFrom::Start(at_a))?;
    b.seek(SeekFrom::Start(at_b))?;
    let (mut x, mut y) = (vec![0u8; PIECE as usize], vec![0u8; PIECE as usize]);
    let mut left = n;
    while left > 0 {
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

    const GARC: &str = "0000/romfs/a/0/0/0";
    const ORIGINALS: &str = ".citrus/tool/original";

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
    fn a_member_written_rebuilds_pack_and_archive() {
        let dir = project();
        let root = dir.path();
        let before = std::fs::read(root.join(GARC)).unwrap();
        let orig = Path::new(ORIGINALS);
        assert!(!write(root, &at("0001::1"), b"second!\0", orig).unwrap());
        assert!(!root.join(ORIGINALS).join(GARC).exists(), "nothing changed");
        assert!(write(root, &at("0001::1"), b"a much longer member", orig).unwrap());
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
        let orig = Path::new(ORIGINALS);
        assert!(write(root, &at("0000"), b"changed", orig).unwrap());
        assert!(write(root, &at("0001::0"), b"other", orig).unwrap());
        assert_eq!(
            std::fs::read(root.join(ORIGINALS).join(GARC)).unwrap(),
            before,
            "the archive as it was before the first change"
        );
        assert_eq!(
            read(&root.join(ORIGINALS), &at("0000")).unwrap(),
            b"plain entry"
        );
        assert!(restore(root, &at("0000"), orig).unwrap());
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
        let orig = Path::new(ORIGINALS);
        assert!(!restore(root, &at("0000"), orig).unwrap(), "nothing kept");
        assert!(write(root, &at("0000"), b"changed and longer", orig).unwrap());
        assert!(write(root, &at("0001::2"), b"x", orig).unwrap());
        assert!(restore(root, &at("0001::2"), orig).unwrap());
        assert!(restore(root, &at("0000"), orig).unwrap());
        // the odd padding and the literal-only LZ11 come back byte for byte
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before);
        assert!(!root.join(ORIGINALS).join(GARC).exists());
        assert!(!restore(root, &at("0000"), orig).unwrap());
    }

    #[test]
    fn a_whole_archive_goes_back_and_no_link_is_written_through() {
        let dir = project();
        let root = dir.path();
        let before = std::fs::read(root.join(GARC)).unwrap();
        let orig = Path::new(ORIGINALS);
        assert!(!restore_archive(root, GARC, orig).unwrap(), "nothing kept");
        // a link where the new archive is written first
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        std::os::unix::fs::symlink(&victim, temp_beside(&root.join(GARC), "new")).unwrap();
        assert!(write(root, &at("0000"), b"changed", orig).unwrap());
        assert!(write(root, &at("0001::0"), b"other", orig).unwrap());
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        assert!(restore_archive(root, GARC, orig).unwrap());
        assert_eq!(std::fs::read(root.join(GARC)).unwrap(), before);
        assert!(!root.join(ORIGINALS).join(GARC).exists());
    }
}
