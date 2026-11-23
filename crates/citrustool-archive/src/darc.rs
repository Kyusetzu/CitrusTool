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

fn name_at(b: &[u8], at: usize) -> Option<String> {
    let mut units = Vec::new();
    let mut i = at;
    loop {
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
/// first 0x1C bytes of it; `None` when they are no DARC header.
pub fn head_len(head: &[u8]) -> Option<usize> {
    if head.get(..4) != Some(b"darc".as_slice()) {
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
    let mut out = Vec::new();
    // the folders open around the current entry: (name, index after their last entry)
    let mut open: Vec<(String, usize)> = Vec::new();
    for i in 0..count {
        while open.last().is_some_and(|&(_, end)| i >= end) {
            open.pop();
        }
        let at = table + 12 * i;
        let attr = u32_at(b, at).ok_or_else(|| bad("the table ends early"))?;
        let (a, z) = (
            u32_at(b, at + 4).ok_or_else(|| bad("the table ends early"))? as usize,
            u32_at(b, at + 8).ok_or_else(|| bad("the table ends early"))? as usize,
        );
        let name = name_at(b, names + (attr & 0x00FF_FFFF) as usize)
            .ok_or_else(|| bad("a name is outside the file"))?;
        if attr & 0x0100_0000 != 0 {
            open.push((name, z.max(i + 1)));
            continue;
        }
        if a.checked_add(z).is_none_or(|end| end > len) {
            return Err(bad("a file runs past the end"));
        }
        let mut path: Vec<&str> = open
            .iter()
            .map(|(n, _)| n.as_str())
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
/// up to it is too small, and keeps its alignment; a smaller file leaves zeros behind it.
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
    let mut out = Vec::with_capacity(b.len() + shift);
    out.extend_from_slice(&b[..file.offset]);
    out.extend_from_slice(data);
    out.resize(room_end + shift, 0);
    out.extend_from_slice(&b[room_end..]);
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
    fn files_from_the_head_alone() {
        let b = darc_bytes(&[("msg/a.msbt", vec![1; 10]), ("b.bin", vec![2; 300])]);
        let n = head_len(&b).unwrap();
        assert!(n < b.len());
        assert_eq!(files_head(&b[..n], b.len()).unwrap(), files(&b).unwrap());
        assert!(files_head(&b[..n], 0x40).is_err(), "a file past the end");
        assert_eq!(head_len(b"CRAG"), None);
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
}
