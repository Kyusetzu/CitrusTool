//! The hex editor: any file of a project's RomFS, byte by byte, for what no sub-tool understands.
//! It keeps the length; the first change keeps the file as unpacked, as the sub-tools do.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use citrus_core::output::{WriteOptions, write_file_atomic};
use citrustool_archive::members;

/// Where the hex editor keeps the files it first changed.
pub const ORIGINALS: &str = ".citrus/hex/original";
/// The largest file it opens.
const MAX: u64 = 64 << 20;

/// Whether `path` names a member of a GARC of the project's RomFS (the archive checked as a
/// file is; its size does not count, the member's does).
fn member(root: &Path, path: &str) -> Result<bool> {
    let Some((file, _)) = path.split_once("::") else {
        return Ok(false);
    };
    if !members::is_member(root, path) {
        return Ok(false);
    }
    located(root, file)?;
    // where the archive's original goes must stay inside the project: no link on the way
    let backup = root.join(members::ORIGINALS).join(file);
    let refuse = || anyhow!("{path}: the archive's original would be kept outside the project");
    if std::fs::symlink_metadata(&backup).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(refuse());
    }
    let existing = backup.ancestors().find(|a| a.exists()).ok_or_else(refuse)?;
    let real = std::fs::canonicalize(existing).map_err(|_| refuse())?;
    let base = std::fs::canonicalize(root).map_err(|_| refuse())?;
    if !real.starts_with(base) {
        return Err(refuse());
    }
    Ok(true)
}

/// The file at `path` (project-relative), if it is one of the RomFS and stays in the project.
fn checked(root: &Path, path: &str) -> Result<PathBuf> {
    let (full, len) = located(root, path)?;
    if len > MAX {
        bail!("{path} is larger than 64 MiB");
    }
    Ok(full)
}

/// [`checked`] without the size limit: the file and its length.
fn located(root: &Path, path: &str) -> Result<(PathBuf, u64)> {
    let refuse = || anyhow!("{path} is no file of the project's RomFS");
    if path.contains('\\')
        || path.starts_with('/')
        || path
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
        || path.split('/').nth(1) != Some("romfs")
    {
        return Err(refuse());
    }
    // the first part must be one of the project's contents
    let content = path.split('/').next().unwrap_or_default();
    let manifest = citrus_core::output::read_manifest(root).unwrap_or_default();
    if !manifest.contains(&format!("folder = \"{content}\"")) {
        return Err(refuse());
    }
    let full = root.join(path);
    let meta = std::fs::symlink_metadata(&full).map_err(|_| refuse())?;
    if !meta.is_file() {
        return Err(refuse());
    }
    let real = std::fs::canonicalize(&full).map_err(|_| refuse())?;
    let base = std::fs::canonicalize(root).map_err(|_| refuse())?;
    if !real.starts_with(base) {
        return Err(refuse());
    }
    Ok((full, meta.len()))
}

/// The bytes of the file at `path`.
pub fn read(root: &Path, path: &str) -> Result<Vec<u8>> {
    if member(root, path)? {
        return Ok(members::read(root, path)?);
    }
    Ok(std::fs::read(checked(root, path)?)?)
}

/// Lines of 16 bytes from `offset`, at most `length`: offset, hex, characters.
pub fn dump(bytes: &[u8], offset: usize, length: usize) -> String {
    let end = offset.saturating_add(length).min(bytes.len());
    let mut out = String::new();
    let mut at = offset.min(end);
    while at < end {
        let row = &bytes[at..(at + 16).min(end)];
        let hex: Vec<String> = row.iter().map(|b| format!("{b:02x}")).collect();
        let text: String = row
            .iter()
            .map(|&b| {
                if (0x20..0x7F).contains(&b) {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        out.push_str(&format!("{at:08x}  {:<47}  {text}\n", hex.join(" ")));
        at += 16;
    }
    out
}

/// Bytes as typed: hex pairs, with or without spaces.
pub fn parse_bytes(text: &str) -> Result<Vec<u8>> {
    let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if !digits.is_ascii() || digits.is_empty() || digits.len() % 2 != 0 {
        bail!("write bytes as pairs of hex digits, such as 0a ff");
    }
    (0..digits.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&digits[i..i + 2], 16)
                .map_err(|_| anyhow!("{} is no byte", &digits[i..i + 2]))
        })
        .collect()
}

/// The file's bytes with `new` written at `offset`; the length stays.
pub fn patched(bytes: &[u8], offset: usize, new: &[u8]) -> Result<Vec<u8>> {
    let end = offset
        .checked_add(new.len())
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| {
            anyhow!(
                "the bytes reach past the end of the file ({} bytes)",
                bytes.len()
            )
        })?;
    let mut out = bytes.to_vec();
    out[offset..end].copy_from_slice(new);
    Ok(out)
}

fn write(target: &Path, bytes: &[u8], force: bool) -> Result<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    write_file_atomic(
        target,
        &[],
        WriteOptions {
            force,
            private: false,
        },
        |w| w.write_all(bytes),
    )?;
    Ok(())
}

/// Writes `new` at `offset` of the file at `path`, keeping its first original. False when the file
/// holds these bytes already.
pub fn save(root: &Path, path: &str, offset: usize, new: &[u8]) -> Result<bool> {
    save_with(
        root,
        path,
        offset,
        new,
        &citrustool_archive::wrap::no_progress,
    )
}

/// [`save`], a member's packing (Yaz0 above all) reporting to `progress`; false from it cancels
/// with the file left as it was and no original kept.
pub fn save_with(
    root: &Path,
    path: &str,
    offset: usize,
    new: &[u8],
    progress: citrustool_archive::wrap::Progress,
) -> Result<bool> {
    Ok(save_noting(root, path, offset, new, progress)?.changed)
}

/// What a hex save did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Saved {
    /// The file or member held other bytes.
    pub changed: bool,
    /// A level on the way that BLZ stored packed is stored plain now: BLZ cannot shrink the new
    /// bytes ([`STORED_UNPACKED`]).
    pub stored_unpacked: bool,
}

/// What a front end says when a save stores a BLZ-packed level plain.
pub const STORED_UNPACKED: &str = "BLZ cannot shrink the new bytes, so they are stored unpacked";

/// [`save_with`], saying also whether a BLZ-packed level is stored plain after it.
pub fn save_noting(
    root: &Path,
    path: &str,
    offset: usize,
    new: &[u8],
    progress: citrustool_archive::wrap::Progress,
) -> Result<Saved> {
    if member(root, path)? {
        let bytes = members::read(root, path)?;
        let out = patched(&bytes, offset, new)?;
        let done = members::write_noting(root, path, &out, members::Keep::Original, progress)?;
        return Ok(Saved {
            changed: done.changed > 0,
            stored_unpacked: done.stored_raw_at(path),
        });
    }
    let full = checked(root, path)?;
    let bytes = std::fs::read(&full)?;
    let out = patched(&bytes, offset, new)?;
    if out == bytes {
        return Ok(Saved::default());
    }
    let backup = root.join(ORIGINALS).join(path);
    if members::first_original(root, path)?.is_none() {
        write(&backup, &bytes, false)?;
    }
    write(&full, &out, true)?;
    Ok(Saved {
        changed: true,
        stored_unpacked: false,
    })
}

/// Puts the file back as it was before the hex editor's first change; false when it has none.
pub fn restore(root: &Path, path: &str) -> Result<bool> {
    if member(root, path)? {
        let beside = citrustool_model::project::goes_back_with(root, path);
        return Ok(members::restore_with(root, path, &beside)?);
    }
    // the hex editor's own original is the later one (made from the file as it was then), the
    // archive's original from member changes the earlier one: both go, the earlier last
    let (full, _) = located(root, path)?;
    let backup = root.join(ORIGINALS).join(path);
    let own = backup.is_file();
    if own {
        write(&full, &std::fs::read(&backup)?, true)?;
        std::fs::remove_file(&backup)?;
        // the folders the backup leaves empty go too, up to the originals folder
        let base = root.join(ORIGINALS);
        let mut dir = backup.parent();
        while let Some(d) = dir.filter(|d| *d != base && d.starts_with(&base)) {
            if std::fs::remove_dir(d).is_err() {
                break;
            }
            dir = d.parent();
        }
    } else if let Some(other) = members::tool_original(root, path)? {
        // another tool kept the one original: putting it back undoes its changes too
        members::put_back(root, path, &other)?;
        return Ok(true);
    }
    Ok(members::restore_archive(root, path)? || own)
}

/// [`restore`], said as every tool says a restore: the other tool keeping an original is
/// asked after the restore, which may have put that original back too.
pub fn restore_said(root: &Path, path: &str) -> Result<String> {
    super::restore_said_by(root, path, "the hex editor", || restore(root, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use citrustool_archive::wrap::no_progress;

    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("citrus.toml"),
            "[[content]]\nfolder = \"0000\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("other/romfs")).unwrap();
        std::fs::write(dir.path().join("other/romfs/x.bin"), [1u8]).unwrap();
        std::fs::create_dir_all(dir.path().join("0000/romfs/Param")).unwrap();
        std::fs::write(dir.path().join("0000/romfs/Param/a.bin"), [0u8, 1, 2, 3, 4]).unwrap();
        std::fs::create_dir_all(dir.path().join("0000/exefs")).unwrap();
        std::fs::write(dir.path().join("0000/exefs/code.bin"), [0u8; 4]).unwrap();
        dir
    }

    const FILE: &str = "0000/romfs/Param/a.bin";

    #[test]
    fn a_file_another_program_changed_is_not_called_as_unpacked() {
        let f = crate::front::testing::fixture();
        let root = f.dir.path().join("project");
        let file = "0000/romfs/Dir/b.bin";
        let said = || restore_said(&root, file).unwrap();
        assert!(said().contains("is as unpacked already"), "{}", said());
        let undo = || crate::front::undo::undo_change(&root, file).unwrap_err();
        assert!(undo().contains("it is as unpacked"), "{}", undo());
        let mut bytes = std::fs::read(root.join(file)).unwrap();
        bytes[0] ^= 0xFF;
        std::fs::write(root.join(file), &bytes).unwrap();
        for line in [said(), undo()] {
            assert!(line.contains("changed by another program"), "{line}");
            assert!(line.contains("unpack the title again"), "{line}");
        }
        // what it goes back to after a change here is that program's file
        save(&root, file, 1, &[9, 9]).unwrap();
        let line = said();
        assert!(line.contains("as it was before CitrusTool first"), "{line}");
        assert_eq!(std::fs::read(root.join(file)).unwrap(), bytes);
        // and a file only CitrusTool changed is as unpacked again
        let other = "0000/romfs/a.txt";
        save(&root, other, 0, b"X").unwrap();
        let line = restore_said(&root, other).unwrap();
        assert_eq!(line, format!("restored {other} as unpacked\n"));
    }

    #[test]
    fn bytes_are_written_in_place_and_restored() {
        let dir = project();
        assert!(save(dir.path(), FILE, 1, &[9, 9]).unwrap());
        assert_eq!(read(dir.path(), FILE).unwrap(), [0, 9, 9, 3, 4]);
        assert!(
            !save(dir.path(), FILE, 1, &[9, 9]).unwrap(),
            "the same again"
        );
        assert!(save(dir.path(), FILE, 0, &[7]).unwrap());
        assert!(restore(dir.path(), FILE).unwrap());
        assert_eq!(
            read(dir.path(), FILE).unwrap(),
            [0, 1, 2, 3, 4],
            "the first original"
        );
        assert!(!restore(dir.path(), FILE).unwrap());
        let kept = dir.path().join(ORIGINALS);
        assert_eq!(
            std::fs::read_dir(&kept).unwrap().count(),
            0,
            "no empty folders"
        );
    }

    #[test]
    fn what_reaches_past_the_end_or_out_of_the_romfs_is_refused() {
        let dir = project();
        assert!(save(dir.path(), FILE, 4, &[1, 2]).is_err());
        assert!(save(dir.path(), FILE, usize::MAX, &[1]).is_err());
        assert!(read(dir.path(), "0000/exefs/code.bin").is_err());
        assert!(read(dir.path(), "0000/romfs/../exefs/code.bin").is_err());
        assert!(read(dir.path(), "0000/romfs/Param").is_err(), "a folder");
        assert!(
            read(dir.path(), "other/romfs/x.bin").is_err(),
            "no content of the project"
        );
        assert_eq!(read(dir.path(), FILE).unwrap(), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn a_save_through_yaz0_reports_and_cancels() {
        use citrustool_archive::testing::sarc_bytes;
        let dir = project();
        let file = "0000/romfs/s.szs";
        let sarc = sarc_bytes(false, 0x80, &[("m.bin", b"ABCDEFGH")]);
        let szs = citrustool_archive::yaz0::compress(&sarc);
        std::fs::write(dir.path().join(file), &szs).unwrap();
        let at = format!("{file}::m.bin");
        let heard = std::cell::Cell::new(0);
        let stop = |_: u64, _: u64| {
            heard.set(heard.get() + 1);
            false
        };
        let err = save_with(dir.path(), &at, 2, b"zz", &stop).unwrap_err();
        assert!(crate::is_cancelled(&err), "{err:#}");
        assert!(heard.get() > 0);
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), szs);
        assert!(!dir.path().join(members::ORIGINALS).join(file).exists());
        let go = |_: u64, _: u64| true;
        assert!(save_with(dir.path(), &at, 2, b"zz", &go).unwrap());
        assert_eq!(members::read(dir.path(), &at).unwrap(), b"ABzzEFGH");
    }

    #[test]
    fn a_whole_restore_names_no_original_it_put_back() {
        use citrustool_archive::testing::garc_bytes;
        let dir = project();
        let garc = "0000/romfs/a.garc";
        let bytes = garc_bytes(0x0400, 4, &[vec![(0, b"plain".to_vec(), 0)]]);
        std::fs::write(dir.path().join(garc), &bytes).unwrap();
        assert!(members::write(dir.path(), &format!("{garc}::0000"), b"changed").unwrap());
        assert!(save(dir.path(), garc, 0x5A, &[0x42]).unwrap());
        let line = restore_said(dir.path(), garc).unwrap();
        assert_eq!(line, format!("restored {garc} as unpacked\n"));
        assert_eq!(std::fs::read(dir.path().join(garc)).unwrap(), bytes);
    }

    #[test]
    fn hex_edit_three_levels_deep() {
        use citrustool_archive::testing::{narc_bytes, sarc_bytes};
        let dir = project();
        let file = "0000/romfs/n.narc";
        let image = [b"image data ".as_slice(), &[0u8; 0x30], b"FLIM"].concat();
        let inner = sarc_bytes(
            false,
            0x80,
            &[("timg/a.bflim", &image), ("b.bin", b"other")],
        );
        let outer = sarc_bytes(false, 0x80, &[("pack.sarc", &inner), ("c.bin", b"next")]);
        let packed = citrustool_archive::yaz0::compress(&outer);
        let narc = narc_bytes(
            false,
            false,
            4,
            &[("0", b"first".as_slice()), ("1", &packed)],
        );
        std::fs::write(dir.path().join(file), &narc).unwrap();
        let path = format!("{file}::1::pack.sarc::timg/a.bflim");
        assert_eq!(read(dir.path(), &path).unwrap(), image);
        assert!(save(dir.path(), &path, 0, b"IMAGE").unwrap());
        let now = read(dir.path(), &path).unwrap();
        assert_eq!(&now[..5], b"IMAGE");
        assert_eq!(now.len(), image.len(), "the length stays");
        let at = |a: &str| members::read(dir.path(), &format!("{file}{a}")).unwrap();
        assert_eq!(at("::0"), b"first");
        assert_eq!(at("::1::c.bin"), b"next");
        assert_eq!(at("::1::pack.sarc::b.bin"), b"other");
        // every parent's size field says its length
        let top = std::fs::read(dir.path().join(file)).unwrap();
        assert_eq!(
            u32::from_le_bytes(top[8..12].try_into().unwrap()) as usize,
            top.len()
        );
        for sarc in [at("::1"), at("::1::pack.sarc")] {
            assert_eq!(
                u32::from_le_bytes(sarc[8..12].try_into().unwrap()) as usize,
                sarc.len()
            );
        }
        let (_, list) = members::list(dir.path(), file).unwrap();
        let r = list[1].range.clone();
        let stored = &top[r.start as usize..r.end as usize];
        assert!(citrustool_archive::yaz0::is_yaz0(stored), "packed again");
        let kept = dir.path().join(members::ORIGINALS).join(file);
        assert_eq!(
            std::fs::read(&kept).unwrap(),
            narc,
            "one original, kept whole"
        );
        assert!(!dir.path().join(ORIGINALS).join(file).exists());
        assert!(restore(dir.path(), &path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), narc);
        assert!(!kept.exists());
    }

    #[test]
    fn hex_edit_three_levels_deep_in_bg4() {
        use citrustool_archive::testing::{bg4_bytes, blz_bytes};
        let dir = project();
        let file = "0000/romfs/t.dat";
        let text = b"some text, some more text ".repeat(20);
        // what BLZ shrinks at every level
        let fill = [0x20u8; 2000];
        let deep = bg4_bytes(
            &[
                ("leaf.msbt", true, &blz_bytes(&text)),
                ("b.bin", false, b"other"),
                ("fill", false, &fill),
            ],
            0,
            &[],
        );
        let middle = bg4_bytes(
            &[
                ("deep.dat", true, &blz_bytes(&deep)),
                ("c.bin", false, b"next"),
                ("fill", false, &fill),
            ],
            1,
            &[],
        );
        let top = bg4_bytes(
            &[
                ("first", false, b"first"),
                ("in.dat", true, &blz_bytes(&middle)),
            ],
            0,
            &[1, 0],
        );
        std::fs::write(dir.path().join(file), &top).unwrap();
        let path = format!("{file}::in.dat::deep.dat::leaf.msbt");
        assert_eq!(read(dir.path(), &path).unwrap(), text);
        let saved = save_noting(dir.path(), &path, 0, b"TEXT", &no_progress).unwrap();
        assert_eq!(
            saved,
            Saved {
                changed: true,
                stored_unpacked: false
            }
        );
        let now = read(dir.path(), &path).unwrap();
        assert_eq!((&now[..4], now.len()), (&b"TEXT"[..], text.len()));
        let at = |a: &str| members::read(dir.path(), &format!("{file}{a}")).unwrap();
        assert_eq!(at("::first"), b"first");
        assert_eq!(at("::in.dat::c.bin"), b"next");
        assert_eq!(at("::in.dat::deep.dat::b.bin"), b"other");
        // every level packed again
        let wraps = members::wraps(dir.path(), &path).unwrap();
        let blz = Some(citrustool_archive::wrap::Wrap::Blz);
        assert_eq!(wraps, [None, blz, blz, blz]);
        // bytes BLZ cannot shrink go in plain, bit 31 cleared, and the save says so
        let mut x = 0x2545_f491u32;
        let noise: Vec<u8> = (0..text.len())
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let saved = save_noting(dir.path(), &path, 0, &noise, &no_progress).unwrap();
        assert!(saved.changed && saved.stored_unpacked, "{saved:?}");
        assert_eq!(read(dir.path(), &path).unwrap(), noise);
        let wraps = members::wraps(dir.path(), &path).unwrap();
        assert_eq!(wraps, [None, blz, blz, None]);
        assert!(restore(dir.path(), &path).unwrap());
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), top);
    }

    #[test]
    fn hex_keeps_no_second_original_of_a_darc_text_changed() {
        use citrustool_text::testing::msbt_bytes;
        let dir = project();
        let file = "0000/romfs/a.arc";
        let darc = citrustool_texture::testing::darc_bytes(&[
            ("m.msbt", msbt_bytes(&[("001", "Hello")])),
            ("x.bin", vec![7; 8]),
        ]);
        std::fs::write(dir.path().join(file), &darc).unwrap();
        let text = citrustool_text::project::TextProject::open(dir.path(), None).unwrap();
        let path = format!("{file}::m.msbt");
        let mut msg = text.load(&path).unwrap();
        msg.parts[0].messages[0].set_tokens(vec![citrustool_text::lms::Token::Text("Hi".into())]);
        text.save(&path, &msg).unwrap();
        assert!(save(dir.path(), &format!("{file}::x.bin"), 0, &[9]).unwrap());
        assert_eq!(read(dir.path(), &format!("{file}::x.bin")).unwrap()[0], 9);
        let kept: Vec<&str> = [
            citrustool_text::project::ORIGINALS,
            ORIGINALS,
            members::ORIGINALS,
        ]
        .into_iter()
        .filter(|base| dir.path().join(base).join(file).exists())
        .collect();
        assert_eq!(kept, [citrustool_text::project::ORIGINALS], "one original");
        // the whole file, byte by byte, keeps none of its own either
        assert!(save(dir.path(), file, 0x40, &[0xEE]).unwrap());
        assert!(
            !dir.path().join(ORIGINALS).join(file).exists(),
            "one original"
        );
    }

    #[test]
    fn a_restore_puts_back_the_original_another_tool_kept_and_says_so() {
        let dir = project();
        let other = dir
            .path()
            .join(citrustool_texture::project::ORIGINALS)
            .join(FILE);
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, [0u8, 1, 2, 3, 4]).unwrap();
        assert!(save(dir.path(), FILE, 0, &[9]).unwrap());
        assert!(
            !dir.path().join(ORIGINALS).join(FILE).exists(),
            "one original"
        );
        let line = restore_said(dir.path(), FILE).unwrap();
        assert!(line.contains("CitrusTool-Texture"), "{line}");
        assert!(line.contains("undone"), "{line}");
        assert_eq!(
            std::fs::read(dir.path().join(FILE)).unwrap(),
            [0u8, 1, 2, 3, 4]
        );
        assert!(!other.exists());
    }

    #[test]
    fn bytes_parse_and_dump() {
        assert_eq!(parse_bytes("0a ff 10").unwrap(), [0x0A, 0xFF, 0x10]);
        assert!(parse_bytes("0").is_err());
        assert!(parse_bytes("zz").is_err());
        let d = dump(b"ABC\x00", 0, 100);
        assert!(d.starts_with("00000000  41 42 43 00"), "{d}");
        assert!(d.trim_end().ends_with("ABC."), "{d}");
        assert_eq!(dump(b"AB", 10, 4), "");
    }

    #[test]
    fn bytes_that_are_not_ascii_are_refused_not_a_panic() {
        assert!(parse_bytes("a\u{e9}0").is_err());
    }

    #[test]
    fn hex_edit_of_a_member_keeps_length() {
        use citrustool_archive::testing::{garc_bytes, pack_bytes};
        let dir = project();
        let pack = pack_bytes(b"PK", 4, &[b"abcd", b"efgh"]);
        let garc = garc_bytes(
            0x0400,
            4,
            &[
                vec![(0, b"plain".to_vec(), 0)],
                vec![(0, citrustool_archive::lz11::compress(&pack), 0)],
            ],
        );
        let file = "0000/romfs/a/0/0/0";
        std::fs::create_dir_all(dir.path().join("0000/romfs/a/0/0")).unwrap();
        std::fs::write(dir.path().join(file), &garc).unwrap();
        let (entry, inner) = (format!("{file}::0000"), format!("{file}::0001::1"));
        assert_eq!(read(dir.path(), &inner).unwrap(), b"efgh");
        assert!(save(dir.path(), &inner, 1, b"XY").unwrap());
        assert!(save(dir.path(), &entry, 0, b"P").unwrap());
        assert_eq!(read(dir.path(), &inner).unwrap(), b"eXYh");
        assert_eq!(read(dir.path(), &entry).unwrap(), b"Plain");
        assert_eq!(
            read(dir.path(), &format!("{file}::0001::0")).unwrap(),
            b"abcd"
        );
        assert!(save(dir.path(), &entry, 4, b"ab").is_err(), "past the end");
        assert_eq!(
            std::fs::read(
                dir.path()
                    .join(citrustool_archive::members::ORIGINALS)
                    .join(file)
            )
            .unwrap(),
            garc
        );
        assert!(restore(dir.path(), &inner).unwrap());
        assert!(restore(dir.path(), &entry).unwrap());
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), garc);
        assert!(
            !dir.path()
                .join(citrustool_archive::members::ORIGINALS)
                .join(file)
                .exists()
        );
    }

    #[test]
    fn a_member_of_an_archive_over_64_mib_is_edited_and_the_archive_goes_back_whole() {
        use citrustool_archive::testing::garc_bytes;
        let dir = project();
        let filler = vec![0x5Au8; (65 << 20) + 3];
        let garc = garc_bytes(
            0x0400,
            4,
            &[vec![(0, filler, 0)], vec![(0, b"small".to_vec(), 0)]],
        );
        let file = "0000/romfs/a/0/0/1";
        std::fs::create_dir_all(dir.path().join("0000/romfs/a/0/0")).unwrap();
        std::fs::write(dir.path().join(file), &garc).unwrap();
        let small = format!("{file}::0001");
        assert!(
            read(dir.path(), file).is_err(),
            "the archive itself is too large"
        );
        assert!(
            read(dir.path(), &format!("{file}::0000")).is_err(),
            "so is its first entry"
        );
        assert!(save(dir.path(), &small, 0, b"S").unwrap());
        assert_eq!(read(dir.path(), &small).unwrap(), b"Small");
        let kept = dir
            .path()
            .join(citrustool_archive::members::ORIGINALS)
            .join(file);
        assert_eq!(std::fs::metadata(&kept).unwrap().len(), garc.len() as u64);
        // the undo of the whole file, as the file list offers it
        assert!(restore(dir.path(), file).unwrap());
        assert!(std::fs::read(dir.path().join(file)).unwrap() == garc);
        assert!(!kept.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_member_original_is_never_kept_through_a_link_out_of_the_project() {
        use citrustool_archive::testing::garc_bytes;
        let dir = project();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join(".citrus")).unwrap();
        let file = "0000/romfs/a/0/0/0";
        std::fs::create_dir_all(dir.path().join("0000/romfs/a/0/0")).unwrap();
        let garc = garc_bytes(0x0400, 4, &[vec![(0, b"plain".to_vec(), 0)]]);
        std::fs::write(dir.path().join(file), &garc).unwrap();
        assert!(save(dir.path(), &format!("{file}::0000"), 0, b"P").is_err());
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
        assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), garc);
    }

    #[test]
    fn a_whole_file_edit_after_a_member_change_restores_to_the_true_original() {
        use citrustool_archive::testing::garc_bytes;
        for through_undo in [false, true] {
            let dir = project();
            let file = "0000/romfs/a/0/0/0";
            std::fs::create_dir_all(dir.path().join("0000/romfs/a/0/0")).unwrap();
            let garc = garc_bytes(0x0400, 4, &[vec![(0, b"plain".to_vec(), 0)]]);
            std::fs::write(dir.path().join(file), &garc).unwrap();
            assert!(save(dir.path(), &format!("{file}::0000"), 0, b"P").unwrap());
            std::thread::sleep(std::time::Duration::from_millis(20));
            let last = garc.len() - 1;
            assert!(save(dir.path(), file, last, &[0x42]).unwrap());
            if through_undo {
                crate::front::undo::undo_change(dir.path(), file).unwrap();
            } else {
                assert!(restore(dir.path(), file).unwrap());
            }
            assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), garc);
            assert!(!dir.path().join(ORIGINALS).join(file).exists());
            assert!(!dir.path().join(members::ORIGINALS).join(file).exists());
        }
    }

    /// Edits a GARC through a member and as a whole file, in either order: one original is kept
    /// (the first one made), and restore or undo, by the whole file or by the member, gives the
    /// archive as unpacked with nothing left.
    #[test]
    fn one_original_per_archive_in_either_order() {
        use citrustool_archive::testing::garc_bytes;
        for member_first in [true, false] {
            for how in ["restore", "undo", "member"] {
                let dir = project();
                let file = "0000/romfs/a/0/0/0";
                let member = format!("{file}::0000");
                std::fs::create_dir_all(dir.path().join("0000/romfs/a/0/0")).unwrap();
                let garc = garc_bytes(0x0400, 4, &[vec![(0, b"plain".to_vec(), 0)]]);
                std::fs::write(dir.path().join(file), &garc).unwrap();
                let last = garc.len() - 1;
                if member_first {
                    assert!(save(dir.path(), &member, 0, b"P").unwrap());
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    assert!(save(dir.path(), file, last, &[0x42]).unwrap());
                } else {
                    assert!(save(dir.path(), file, last, &[0x42]).unwrap());
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    assert!(save(dir.path(), &member, 0, b"P").unwrap());
                }
                let kept = [
                    dir.path().join(ORIGINALS).join(file),
                    dir.path().join(members::ORIGINALS).join(file),
                ];
                let held: Vec<_> = kept.iter().filter(|k| k.is_file()).collect();
                assert_eq!(held.len(), 1, "member first {member_first}");
                assert_eq!(std::fs::read(held[0]).unwrap(), garc, "the true original");
                match how {
                    "restore" => assert!(restore(dir.path(), file).unwrap()),
                    "undo" => {
                        crate::front::undo::undo_change(dir.path(), file).unwrap();
                    }
                    _ => {
                        // the member back first, then what the whole-file edit left
                        restore(dir.path(), &member).unwrap();
                        restore(dir.path(), file).unwrap();
                    }
                }
                let case = format!("member first {member_first}, {how}");
                assert_eq!(
                    std::fs::read(dir.path().join(file)).unwrap(),
                    garc,
                    "{case}"
                );
                assert!(kept.iter().all(|k| !k.exists()), "{case}");
            }
        }
    }
}
