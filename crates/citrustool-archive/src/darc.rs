//! DARC (`.arc`): an archive of named files. After a 0x1C-byte header comes a table of 12-byte
//! entries (name offset with bit 24 for folders; for files the data offset and size, for folders
//! the parent and the index after their last entry), then the UTF-16 names, then the data.
//! Replacing a file with one of the same size keeps every offset, so order and alignment stay.
//! Texture and Text read it through `citrustool_texture::darc`, which re-exports this module.

use crate::ArchiveError;

const WHAT: &str = "DARC";

/// One file of the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DarcFile {
    /// Its path in the archive, folders joined by `/` (the root's `.` left out).
    pub path: String,
    pub offset: usize,
    pub size: usize,
    /// Its place in the archive's table.
    pub entry: usize,
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The name at `at`, its bytes taken from `left`; `None` when it is outside `b` or `left` runs
/// out first.
fn name_at(b: &[u8], at: usize, left: &mut usize) -> Option<String> {
    let mut units = Vec::new();
    let mut i = at;
    loop {
        *left = left.checked_sub(2)?;
        let u = u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?);
        if u == 0 {
            break;
        }
        units.push(u);
        i += 2;
    }
    Some(String::from_utf16_lossy(&units))
}

/// Whether `head` starts like a 3DS DARC: its magic, the byte-order mark FFFE and the header size
/// 0x1C. A BLZ-packed DARC (`.arz`) keeps its first bytes plain but not its header size, so it is
/// none.
pub fn is_darc(head: &[u8]) -> bool {
    head.starts_with(b"darc") && head.get(4..8) == Some(&[0xFF, 0xFE, 0x1C, 0x00][..])
}

/// The files of a DARC, in table order.
pub fn files(b: &[u8]) -> Result<Vec<DarcFile>, ArchiveError> {
    files_head(b, b.len())
}

/// How many first bytes of a DARC [`files_head`] needs (its header, table and names), from the
/// first 0x1C bytes of it, for a DARC of `len` bytes; `None` when they are no DARC header or the
/// file size it states (at 0x0C) is past `len` (as a BLZ-packed DARC with its header raw states
/// its plain size). Less is allowed: a member's range can carry padding after it.
pub fn head_len(head: &[u8], len: u64) -> Option<usize> {
    if head.get(..4) != Some(b"darc".as_slice()) || u64::from(u32_at(head, 0x0C)?) > len {
        return None;
    }
    let table = u32_at(head, 0x10)? as usize;
    let len = u32_at(head, 0x14)? as usize;
    table.checked_add(len)
}

/// [`files`] of a DARC whose first bytes are `head` and whose whole length is `len`: `head` must
/// hold the table and the names ([`head_len`]); nothing after them is read.
pub fn files_head(head: &[u8], len: usize) -> Result<Vec<DarcFile>, ArchiveError> {
    let b = head;
    let bad = |why: &str| ArchiveError::format(WHAT, why);
    if b.get(..4) != Some(b"darc".as_slice()) {
        return Err(bad("no darc header"));
    }
    let table = u32_at(b, 0x10).ok_or_else(|| bad("the header ends early"))? as usize;
    let count = u32_at(b, table + 8).ok_or_else(|| bad("the table ends early"))? as usize;
    if count == 0 || count > len / 12 {
        return Err(bad("a table count that does not fit"));
    }
    let names = table + 12 * count;
    // the name bytes all entries may scan: a few times what the names hold, so entries sharing one
    // long name cannot make the reader scan or copy it again and again (as SARC and NARC do); the
    // path bytes all files may make together: that, or the archive's length when it is more (short
    // names under long folders), linear in the input either way
    let held = u32_at(b, 0x14)
        .map_or(0, |n| (table + n as usize).min(b.len()))
        .saturating_sub(names);
    let mut left = 4 * held + 0x1000;
    let limit = (4 * held).max(len) + 0x1000;
    let mut total = 0usize;
    let mut out = Vec::new();
    // the folders open around the current entry: (name, index after their last entry, path bytes
    // up to and with it)
    let mut open: Vec<(String, usize, usize)> = Vec::new();
    for i in 0..count {
        while open.last().is_some_and(|&(_, end, _)| i >= end) {
            open.pop();
        }
        let at = table + 12 * i;
        let attr = u32_at(b, at).ok_or_else(|| bad("the table ends early"))?;
        let (a, z) = (
            u32_at(b, at + 4).ok_or_else(|| bad("the table ends early"))? as usize,
            u32_at(b, at + 8).ok_or_else(|| bad("the table ends early"))? as usize,
        );
        let name = name_at(b, names + (attr & 0x00FF_FFFF) as usize, &mut left)
            .ok_or_else(|| bad("a name is outside the file, or names read more than once"))?;
        let before = open.last().map_or(0, |&(_, _, n)| n);
        if attr & 0x0100_0000 != 0 {
            let own = if name.is_empty() || name == "." {
                0
            } else {
                name.len() + 1
            };
            open.push((name, z.max(i + 1), before + own));
            continue;
        }
        if a.checked_add(z).is_none_or(|end| end > len) {
            return Err(bad("a file runs past the end"));
        }
        total += before + name.len();
        if total > limit {
            return Err(bad("paths longer than the name table allows"));
        }
        let mut path: Vec<&str> = open
            .iter()
            .map(|(n, _, _)| n.as_str())
            .filter(|n| !n.is_empty() && *n != ".")
            .collect();
        path.push(&name);
        out.push(DarcFile {
            path: path.join("/"),
            offset: a,
            size: z,
            entry: i,
        });
    }
    Ok(out)
}

/// The archive with `file` replaced by `data` of the same size.
pub fn replace(b: &[u8], file: &DarcFile, data: &[u8]) -> Result<Vec<u8>, ArchiveError> {
    if data.len() != file.size || file.offset + file.size > b.len() {
        return Err(ArchiveError::format(
            WHAT,
            format!(
                "{} bytes for {} where {} fit",
                data.len(),
                file.path,
                file.size
            ),
        ));
    }
    let mut out = b.to_vec();
    out[file.offset..file.offset + file.size].copy_from_slice(data);
    Ok(out)
}

/// New data starts where the old did, and what follows moves by whole units of this: the largest
/// alignment a file in an archive has.
const SHIFT: usize = 0x80;

/// The archive with `file` holding `data` of any size. What follows moves along only when the room
/// up to it is too small, and keeps its alignment; a smaller file leaves zeros where it ended, and
/// bytes after its end stay unless it grows over them.
pub fn resized(b: &[u8], file: &DarcFile, data: &[u8]) -> Result<Vec<u8>, ArchiveError> {
    let bad = |why: &str| ArchiveError::format(WHAT, why);
    let table = u32_at(b, 0x10).ok_or_else(|| bad("the header ends early"))? as usize;
    let count = u32_at(b, table + 8).ok_or_else(|| bad("the table ends early"))? as usize;
    if count == 0 || count > b.len() / 12 {
        return Err(bad("a table count that does not fit"));
    }
    let end = file
        .offset
        .checked_add(file.size)
        .filter(|e| *e <= b.len())
        .ok_or_else(|| bad("a file runs past the end"))?;
    let entry = |i: usize| -> Result<(u32, usize, usize), ArchiveError> {
        let at = table + 12 * i;
        let short = || bad("the table ends early");
        Ok((
            u32_at(b, at).ok_or_else(short)?,
            u32_at(b, at + 4).ok_or_else(short)? as usize,
            u32_at(b, at + 8).ok_or_else(short)? as usize,
        ))
    };
    // the padding behind it is its own: what shrank before grows back into that
    let mut room_end = b.len();
    for i in (0..count).filter(|i| *i != file.entry) {
        let (attr, a, _) = entry(i)?;
        if attr & 0x0100_0000 == 0 && a >= end {
            room_end = room_end.min(a);
        }
    }
    let room = room_end - file.offset;
    let shift = data.len().saturating_sub(room).div_ceil(SHIFT) * SHIFT;
    let mut out;
    if shift == 0 {
        // it fits: only its own bytes change, a shrunk tail to zeros; gaps and filler after it
        // stay as they are
        out = b.to_vec();
        out[file.offset..file.offset + data.len()].copy_from_slice(data);
        if data.len() < file.size {
            out[file.offset + data.len()..end].fill(0);
        }
    } else {
        out = Vec::with_capacity(b.len() + shift);
        out.extend_from_slice(&b[..file.offset]);
        out.extend_from_slice(data);
        out.resize(room_end + shift, 0);
        out.extend_from_slice(&b[room_end..]);
    }
    let mut found = false;
    for i in 0..count {
        let at = table + 12 * i;
        let (attr, a, _) = entry(i)?;
        if attr & 0x0100_0000 != 0 {
            continue;
        }
        if i == file.entry {
            let size = u32::try_from(data.len()).map_err(|_| bad("a file too large"))?;
            out[at + 8..at + 12].copy_from_slice(&size.to_le_bytes());
            found = true;
        } else if shift > 0 && a >= end {
            let moved = u32::try_from(a + shift).map_err(|_| bad("a file too large"))?;
            out[at + 4..at + 8].copy_from_slice(&moved.to_le_bytes());
        }
    }
    if !found {
        return Err(bad("the file is not in the table"));
    }
    let total = u32::try_from(out.len()).map_err(|_| bad("an archive too large"))?;
    out[0xC..0x10].copy_from_slice(&total.to_le_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::darc_bytes;

    #[test]
    fn head_len_asks_for_a_file_size_within_the_length() {
        let b = darc_bytes(&[("a.bin", vec![1; 10])]);
        let n = b.len() as u64;
        assert!(head_len(&b, n).is_some());
        assert!(
            head_len(&b, n + 0x80).is_some(),
            "a member's padding after it"
        );
        assert_eq!(head_len(&b, n - 1), None, "a size past the length");
    }

    #[test]
    fn files_from_the_head_alone() {
        let b = darc_bytes(&[("msg/a.msbt", vec![1; 10]), ("b.bin", vec![2; 300])]);
        let n = head_len(&b, b.len() as u64).unwrap();
        assert!(n < b.len());
        assert_eq!(files_head(&b[..n], b.len()).unwrap(), files(&b).unwrap());
        assert!(files_head(&b[..n], 0x40).is_err(), "a file past the end");
        assert_eq!(head_len(b"CRAG", 4), None);
        for cut in 0..n {
            let _ = files_head(&b[..cut], b.len());
        }
    }

    #[test]
    fn darc_errors_name_the_format() {
        let err = files(b"darc").unwrap_err();
        assert!(
            matches!(err, ArchiveError::Format { what: "DARC", .. }),
            "{err}"
        );
    }

    /// A DARC whose `entries` (attribute, a, z) all name one `units`-long name at offset 0.
    fn shared_name(entries: &[(u32, u32, u32)], units: usize) -> Vec<u8> {
        let table = 0x1C;
        let names = table + 12 * entries.len();
        let len = names + 2 * units + 2;
        let mut b = vec![0u8; len];
        b[..8].copy_from_slice(b"darc\xff\xfe\x1c\x00");
        b[0xC..0x10].copy_from_slice(&(len as u32).to_le_bytes());
        b[0x10..0x14].copy_from_slice(&(table as u32).to_le_bytes());
        b[0x14..0x18].copy_from_slice(&((len - table) as u32).to_le_bytes());
        b[0x18..0x1C].copy_from_slice(&(len as u32).to_le_bytes());
        for (i, (attr, a, z)) in entries.iter().enumerate() {
            let at = table + 12 * i;
            b[at..at + 4].copy_from_slice(&attr.to_le_bytes());
            b[at + 4..at + 8].copy_from_slice(&a.to_le_bytes());
            b[at + 8..at + 12].copy_from_slice(&z.to_le_bytes());
        }
        for u in 0..units {
            b[names + 2 * u] = b'a';
        }
        b
    }

    #[test]
    fn darc_names_read_again_and_again_are_refused() {
        // flat: the root and 4,000 files on one 20,000-unit name
        let n = 4000u32;
        let mut flat = vec![(0x0100_0000, 0, n + 1)];
        flat.extend((0..n).map(|_| (0, 0, 0)));
        let flat = shared_name(&flat, 20_000);
        assert!(files(&flat).is_err(), "{} bytes", flat.len());
        // nested: 200 folders inside each other and 200 files, all on one 2,000-unit name
        let mut nested: Vec<(u32, u32, u32)> = (0..200).map(|i| (0x0100_0000, i, 400)).collect();
        nested.extend((0..200).map(|_| (0, 0, 0)));
        let nested = shared_name(&nested, 2000);
        assert!(files(&nested).is_err(), "{} bytes", nested.len());
    }

    #[test]
    fn short_names_under_long_folders_list() {
        // 400 short names under a 65-character folder path: the paths hold far more bytes than
        // the names, as real archives do
        let folder = "folder_one/folder_two/folder_three/folder_four/folder_five/timg";
        let names: Vec<String> = (0..400).map(|i| format!("{folder}/f{i}")).collect();
        let files: Vec<(&str, Vec<u8>)> = names.iter().map(|n| (n.as_str(), vec![7; 64])).collect();
        let b = darc_bytes(&files);
        let listed = super::files(&b).unwrap();
        assert_eq!(listed.len(), 400);
        assert_eq!(listed[399].path, names[399]);
    }

    #[test]
    fn a_same_size_replace_keeps_the_bytes_after_the_file() {
        let mut b = darc_bytes(&[("a.bin", vec![1; 10]), ("z.bin", vec![7; 16])]);
        let list = files(&b).unwrap();
        // filler between the two files and after the last
        let gap = list[0].offset + 10..list[1].offset;
        assert!(!gap.is_empty());
        b[gap.clone()].fill(0xAA);
        b.extend([0xBB; 8]);
        for (i, data) in [(0, vec![2u8; 10]), (0, vec![2; 4]), (1, vec![8; 16])] {
            let f = &list[i];
            let out = resized(&b, f, &data).unwrap();
            assert_eq!(&out[f.offset..f.offset + data.len()], &data[..]);
            // a shrunk tail goes to zeros, everything else is the input's
            assert!(
                out[f.offset + data.len()..f.offset + f.size]
                    .iter()
                    .all(|&c| c == 0)
            );
            assert_eq!(out[f.offset + f.size..], b[f.offset + f.size..]);
            assert_eq!(out[list[0].offset..f.offset], b[list[0].offset..f.offset]);
        }
    }
}
