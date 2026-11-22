//! Synthetic archives for tests (here and in other crates). They follow the layout measured on
//! real files: sub-files back to back from 0, each slot padded with 0xFF to the archive's
//! alignment, plus `extra` bytes of further padding where a test asks for an odd slot.

/// One sub-file: its bit in the FATB vector, its bytes and extra padding after its slot.
pub type SubSpec = (u8, Vec<u8>, usize);

fn align(v: usize, a: usize) -> usize {
    v.div_ceil(a) * a
}

/// A GARC of `version` (0x0400 or 0x0600) whose slots end on multiples of `pad` (v6 stores it;
/// v4 always uses 4 on real files, but a test may lay out with another value).
pub fn garc_bytes(version: u16, pad: u32, entries: &[Vec<SubSpec>]) -> Vec<u8> {
    let header_size: usize = if version == 0x0600 { 0x24 } else { 0x1C };
    let mut fatb = Vec::new();
    let mut data = Vec::new();
    let mut offsets = Vec::new();
    let mut total = 0u32;
    let mut largest = 0usize;
    for subs in entries {
        offsets.push(fatb.len() as u32);
        let vector = subs.iter().fold(0u32, |v, s| v | 1 << s.0);
        fatb.extend(vector.to_le_bytes());
        let mut sorted: Vec<&SubSpec> = subs.iter().collect();
        sorted.sort_by_key(|s| s.0);
        for (_, bytes, extra) in sorted {
            let start = data.len();
            data.extend(bytes);
            let end = align(data.len(), pad as usize) + extra;
            data.resize(end, 0xFF);
            for v in [start, end, bytes.len()] {
                fatb.extend((v as u32).to_le_bytes());
            }
            total += 1;
            largest = largest.max(bytes.len());
        }
    }
    let fato_size = 12 + 4 * offsets.len();
    let fatb_size = 12 + fatb.len();
    let data_offset = header_size + fato_size + fatb_size + 12;
    let mut out = Vec::new();
    out.extend(b"CRAG");
    out.extend((header_size as u32).to_le_bytes());
    out.extend(0xFEFFu16.to_le_bytes());
    out.extend(version.to_le_bytes());
    out.extend(4u32.to_le_bytes());
    out.extend((data_offset as u32).to_le_bytes());
    out.extend(((data_offset + data.len()) as u32).to_le_bytes());
    if version == 0x0600 {
        out.extend((align(largest, pad as usize) as u32).to_le_bytes());
        out.extend((largest as u32).to_le_bytes());
        out.extend(pad.to_le_bytes());
    } else {
        out.extend((largest as u32).to_le_bytes());
    }
    out.extend(b"OTAF");
    out.extend((fato_size as u32).to_le_bytes());
    out.extend((offsets.len() as u16).to_le_bytes());
    out.extend(0xFFFFu16.to_le_bytes());
    for o in offsets {
        out.extend(o.to_le_bytes());
    }
    out.extend(b"BTAF");
    out.extend((fatb_size as u32).to_le_bytes());
    out.extend(total.to_le_bytes());
    out.extend(fatb);
    out.extend(b"BMIF");
    out.extend(12u32.to_le_bytes());
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

/// A two-letter pack: the table, zeros up to the first member on a multiple of `align`, and each
/// member padded with zeros to a multiple of `align`.
pub fn pack_bytes(magic: &[u8; 2], align: usize, members: &[&[u8]]) -> Vec<u8> {
    let table_end = 4 + 4 * (members.len() + 1);
    let mut out = Vec::new();
    out.extend(magic);
    out.extend((members.len() as u16).to_le_bytes());
    let mut at = self::align(table_end, align);
    let mut offsets = vec![at];
    let mut body = Vec::new();
    for m in members {
        body.extend(*m);
        body.resize(self::align(body.len(), align), 0);
        at = self::align(table_end, align) + body.len();
        offsets.push(at);
    }
    for o in offsets {
        out.extend((o as u32).to_le_bytes());
    }
    out.resize(self::align(table_end, align), 0);
    out.extend(body);
    out
}

fn put_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// A DARC with `files` (path with `/` for folders, bytes); BCLIM files on 0x80 boundaries, the
/// rest on 0x20.
pub fn darc_bytes(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    // entries: the root, then for each file its folders (once) and the file, in order
    struct Entry {
        name: String,
        folder: bool,
        parent: usize,
        file: Option<usize>,
        end: usize,
    }
    let mut table = vec![Entry {
        name: String::new(),
        folder: true,
        parent: 0,
        file: None,
        end: 0,
    }];
    let mut open: Vec<(String, usize)> = Vec::new();
    for (k, (path, _)) in files.iter().enumerate() {
        let parts: Vec<&str> = path.split('/').collect();
        let (folders, name) = parts.split_at(parts.len() - 1);
        let mut prefix = String::new();
        let mut parent = 0;
        for folder in folders {
            prefix.push_str(folder);
            prefix.push('/');
            if let Some(&(_, at)) = open.iter().find(|(p, _)| *p == prefix) {
                parent = at;
            } else {
                table.push(Entry {
                    name: folder.to_string(),
                    folder: true,
                    parent,
                    file: None,
                    end: 0,
                });
                parent = table.len() - 1;
                open.push((prefix.clone(), parent));
            }
        }
        table.push(Entry {
            name: name[0].to_string(),
            folder: false,
            parent,
            file: Some(k),
            end: 0,
        });
    }
    let n = table.len();
    for i in (0..n).rev() {
        if table[i].folder {
            // a folder ends after its last descendant
            let mut end = i + 1;
            while end < n && {
                let mut p = table[end].parent;
                let mut inside = false;
                loop {
                    if p == i {
                        inside = true;
                        break;
                    }
                    if p == 0 {
                        break;
                    }
                    p = table[p].parent;
                }
                inside || i == 0
            } {
                end += 1;
            }
            table[i].end = end;
        }
    }
    let mut names = Vec::new();
    let mut name_offsets = Vec::new();
    for e in &table {
        name_offsets.push(names.len());
        for u in e.name.encode_utf16().chain([0]) {
            names.extend(u.to_le_bytes());
        }
    }
    let table_at = 0x1C;
    let table_len = 12 * n + names.len();
    let mut data_at = (table_at + table_len).div_ceil(0x20) * 0x20;
    let mut offsets = Vec::new();
    for (path, bytes) in files {
        let align = if path.ends_with(".bclim") { 0x80 } else { 0x20 };
        data_at = data_at.div_ceil(align) * align;
        offsets.push(data_at);
        data_at += bytes.len();
    }
    let mut b = vec![0u8; data_at];
    b[..8].copy_from_slice(b"darc\xff\xfe\x1c\x00");
    put_u32(&mut b, 8, 0x0100_0000);
    put_u32(&mut b, 12, data_at as u32);
    put_u32(&mut b, 16, table_at as u32);
    put_u32(&mut b, 20, table_len as u32);
    put_u32(
        &mut b,
        24,
        offsets.first().copied().unwrap_or(data_at) as u32,
    );
    for (i, e) in table.iter().enumerate() {
        let at = table_at + 12 * i;
        let flag = if e.folder { 0x0100_0000 } else { 0 };
        put_u32(&mut b, at, name_offsets[i] as u32 | flag);
        match e.file {
            Some(k) => {
                put_u32(&mut b, at + 4, offsets[k] as u32);
                put_u32(&mut b, at + 8, files[k].1.len() as u32);
            }
            None => {
                put_u32(&mut b, at + 4, e.parent as u32);
                put_u32(&mut b, at + 8, e.end as u32);
            }
        }
    }
    let names_at = table_at + 12 * n;
    b[names_at..names_at + names.len()].copy_from_slice(&names);
    for (k, (_, bytes)) in files.iter().enumerate() {
        b[offsets[k]..offsets[k] + bytes.len()].copy_from_slice(bytes);
    }
    b
}
