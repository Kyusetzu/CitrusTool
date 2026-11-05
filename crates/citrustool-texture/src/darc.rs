//! DARC (`.arc`): an archive of named files. After a 0x1C-byte header comes a table of 12-byte
//! entries (name offset with bit 24 for folders; for files the data offset and size, for folders
//! the parent and the index after their last entry), then the UTF-16 names, then the data.
//! Replacing a file with one of the same size keeps every offset, so order and alignment stay.

use crate::TextureError;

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

/// The files of a DARC, in table order.
pub fn files(b: &[u8]) -> Result<Vec<DarcFile>, TextureError> {
    let bad = |why: &str| TextureError::format(WHAT, why);
    if b.get(..4) != Some(b"darc".as_slice()) {
        return Err(bad("no darc header"));
    }
    let table = u32_at(b, 0x10).ok_or_else(|| bad("the header ends early"))? as usize;
    let count = u32_at(b, table + 8).ok_or_else(|| bad("the table ends early"))? as usize;
    if count == 0 || count > b.len() / 12 {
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
        if a.checked_add(z).is_none_or(|end| end > b.len()) {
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
pub fn replace(b: &[u8], file: &DarcFile, data: &[u8]) -> Result<Vec<u8>, TextureError> {
    if data.len() != file.size || file.offset + file.size > b.len() {
        return Err(TextureError::format(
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
pub fn resized(b: &[u8], file: &DarcFile, data: &[u8]) -> Result<Vec<u8>, TextureError> {
    let bad = |why: &str| TextureError::format(WHAT, why);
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
    let entry = |i: usize| -> Result<(u32, usize, usize), TextureError> {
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
    fn files_have_their_folders_in_the_path() {
        let b = darc_bytes(&[
            ("blyt/menu.bclyt", vec![1; 10]),
            ("timg/a.bclim", vec![2; 40]),
            ("timg/b.bclim", vec![3; 40]),
            ("top.bin", vec![4; 3]),
        ]);
        let list = files(&b).unwrap();
        let paths: Vec<&str> = list.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            ["blyt/menu.bclyt", "timg/a.bclim", "timg/b.bclim", "top.bin"]
        );
        assert_eq!(list[1].offset % 0x80, 0);
        assert_eq!(&b[list[2].offset..list[2].offset + 40], &[3u8; 40]);
    }

    #[test]
    fn replacing_keeps_everything_else() {
        let b = darc_bytes(&[("a.bclim", vec![1; 16]), ("b.bin", vec![2; 8])]);
        let list = files(&b).unwrap();
        let out = replace(&b, &list[0], &[9; 16]).unwrap();
        assert_eq!(files(&out).unwrap(), list);
        assert_eq!(&out[list[1].offset..list[1].offset + 8], &[2u8; 8]);
        assert!(replace(&b, &list[0], &[9; 15]).is_err());
    }

    #[test]
    fn broken_archives_are_errors() {
        let b = darc_bytes(&[("a.bin", vec![1; 16])]);
        assert!(files(b"darc").is_err());
        for cut in [8, 0x20, 0x30, b.len() - 4] {
            let _ = files(&b[..cut]);
        }
        let mut bad = b.clone();
        bad[0x1C + 8..0x1C + 12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(files(&bad).is_err());
    }

    #[test]
    fn a_file_can_grow_and_shrink_and_the_others_stay_whole() {
        let b = darc_bytes(&[
            ("msg/a.msbt", vec![1; 10]),
            ("msg/b.msbt", vec![2; 300]),
            ("timg/c.bclim", vec![3; 40]),
        ]);
        let list = files(&b).unwrap();
        let grown = resized(&b, &list[0], &[9; 500]).unwrap();
        let new = files(&grown).unwrap();
        assert_eq!(new[0].size, 500);
        assert_eq!(&grown[new[0].offset..new[0].offset + 500], &[9u8; 500][..]);
        assert_eq!(&grown[new[1].offset..new[1].offset + 300], &[2u8; 300][..]);
        assert_eq!(&grown[new[2].offset..new[2].offset + 40], &[3u8; 40][..]);
        assert_eq!(
            new[2].offset % 0x80,
            list[2].offset % 0x80,
            "alignment stays"
        );
        assert_eq!(
            u32_at(&grown, 0xC).unwrap() as usize,
            grown.len(),
            "its size"
        );
        let less = resized(&b, &list[1], &[8; 5]).unwrap();
        let new = files(&less).unwrap();
        assert_eq!(new[1].size, 5);
        assert_eq!(new[2].offset, list[2].offset);
        assert_eq!(less.len(), b.len());
    }

    #[test]
    fn growing_an_empty_file_leaves_its_empty_neighbour_empty() {
        let b = darc_bytes(&[
            ("e1.bin", vec![]),
            ("e2.bin", vec![]),
            ("z.bin", vec![7; 16]),
        ]);
        let list = files(&b).unwrap();
        let out = resized(&b, &list[0], &[9; 20]).unwrap();
        let now = files(&out).unwrap();
        assert_eq!(now[0].size, 20);
        assert_eq!(now[1].size, 0);
        assert_eq!(&out[now[2].offset..now[2].offset + 16], &[7u8; 16]);
    }

    #[test]
    fn going_up_and_down_uses_the_room_it_left() {
        let b = darc_bytes(&[("a.bin", vec![1; 300]), ("z.bin", vec![7; 16])]);
        let list = files(&b).unwrap();
        let mut now = resized(&b, &list[0], &[2; 600]).unwrap();
        let grown = now.len();
        for size in [300, 600, 300, 600] {
            let list = files(&now).unwrap();
            now = resized(&now, &list[0], &vec![2; size]).unwrap();
        }
        assert_eq!(now.len(), grown);
        let list = files(&now).unwrap();
        assert_eq!(list[0].size, 600);
        assert_eq!(&now[list[1].offset..list[1].offset + 16], &[7u8; 16]);
    }
}
