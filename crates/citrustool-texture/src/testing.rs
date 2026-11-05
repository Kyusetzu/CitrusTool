//! Synthetic files for tests: the smallest CGFX, BCLIM and DARC that the readers accept. Not
//! for production use.

use crate::pica::{self, Format};

fn put_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// A self-relative pointer at `at` to `target`.
fn put_rel(b: &mut [u8], at: usize, target: usize) {
    put_u32(b, at, (target as i64 - at as i64) as i32 as u32);
}

/// A CGFX with image textures (name, width, height, format, levels; pixels count up) and
/// reference textures naming `refs`.
pub fn cgfx_bytes(textures: &[(&str, usize, usize, Format, u32)], refs: &[&str]) -> Vec<u8> {
    let data = 0x14;
    let dict = data + 8 + 16 * 8;
    let entries = dict + 0x1C;
    let txob = entries + 16 * textures.len();
    let txob_size = 0x50;
    let refs_at = txob + txob_size * textures.len();
    let ref_size = 0x20;
    let names_at = refs_at + ref_size * refs.len();
    let mut names = Vec::new();
    let mut name_at = Vec::new();
    for name in textures.iter().map(|t| t.0).chain(refs.iter().copied()) {
        name_at.push(names_at + names.len());
        names.extend(name.as_bytes());
        names.push(0);
    }
    let pixels_at = (names_at + names.len()).div_ceil(0x80) * 0x80;
    let sizes: Vec<usize> = textures
        .iter()
        .map(|&(_, w, h, f, l)| pica::data_size(f, w, h, l))
        .collect();
    let total = pixels_at + sizes.iter().sum::<usize>();
    let mut b = vec![0u8; total];
    b[..8].copy_from_slice(b"CGFX\xff\xfe\x14\x00");
    put_u32(&mut b, 8, 0x0500_0000);
    put_u32(&mut b, 12, total as u32);
    put_u32(&mut b, 16, 2);
    b[data..data + 4].copy_from_slice(b"DATA");
    put_u32(&mut b, data + 16, textures.len() as u32);
    put_rel(&mut b, data + 20, dict);
    b[dict..dict + 4].copy_from_slice(b"DICT");
    put_u32(&mut b, dict + 8, textures.len() as u32);
    let mut pixels = pixels_at;
    for (i, &(_, w, h, f, levels)) in textures.iter().enumerate() {
        let node = entries + 16 * i;
        let t = txob + txob_size * i;
        put_rel(&mut b, node + 8, name_at[i]);
        put_rel(&mut b, node + 12, t);
        put_u32(&mut b, t, 0x2000_0011);
        b[t + 4..t + 8].copy_from_slice(b"TXOB");
        put_u32(&mut b, t + 0x18, h as u32);
        put_u32(&mut b, t + 0x1C, w as u32);
        put_u32(&mut b, t + 0x28, levels);
        let pica = [
            Format::Rgba8,
            Format::Rgb8,
            Format::Rgba5551,
            Format::Rgb565,
            Format::Rgba4,
            Format::La8,
            Format::Hilo8,
            Format::L8,
            Format::A8,
            Format::La4,
            Format::L4,
            Format::A4,
            Format::Etc1,
            Format::Etc1A4,
        ]
        .iter()
        .position(|&x| x == f)
        .unwrap_or(0);
        put_u32(&mut b, t + 0x34, pica as u32);
        let image = t + 0x40;
        put_rel(&mut b, t + 0x38, image);
        put_u32(&mut b, image + 8, sizes[i] as u32);
        put_rel(&mut b, image + 12, pixels);
        for (k, byte) in b[pixels..pixels + sizes[i]].iter_mut().enumerate() {
            *byte = k as u8;
        }
        pixels += sizes[i];
    }
    for (i, _) in refs.iter().enumerate() {
        let r = refs_at + ref_size * i;
        put_u32(&mut b, r, 0x2000_0004);
        b[r + 4..r + 8].copy_from_slice(b"TXOB");
        put_rel(&mut b, r + 0x18, name_at[textures.len() + i]);
    }
    b[names_at..names_at + names.len()].copy_from_slice(&names);
    b
}

/// A BCLIM of `width`×`height` (stored padded to powers of two) whose pixels count up.
pub fn clim_bytes(width: u16, height: u16, format: Format) -> Vec<u8> {
    let pad = |v: u16| (v.max(8) as usize).next_power_of_two();
    let size = pad(width) * pad(height) * format.bits() / 8;
    let mut b: Vec<u8> = (0..size).map(|k| k as u8).collect();
    b.extend(b"CLIM\xff\xfe\x14\x00");
    b.extend(0x0202_0000u32.to_le_bytes());
    b.extend(((size + 0x28) as u32).to_le_bytes());
    b.extend(1u32.to_le_bytes());
    b.extend(b"imag");
    b.extend(0x10u32.to_le_bytes());
    b.extend(width.to_le_bytes());
    b.extend(height.to_le_bytes());
    b.extend(u32::from(format.to_clim()).to_le_bytes());
    b.extend((size as u32).to_le_bytes());
    b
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

/// A project of these files, with the manifest of one content.
pub fn project_with(files: &[(&str, Vec<u8>)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a temporary folder");
    std::fs::write(
        dir.path().join("citrus.toml"),
        "schema = 2\n\n[[content]]\nindex = 0\nfolder = \"0000\"\n",
    )
    .expect("the manifest is written");
    for (path, bytes) in files {
        let target = dir.path().join(path);
        std::fs::create_dir_all(target.parent().expect("a parent")).expect("folders");
        std::fs::write(target, bytes).expect("the file is written");
    }
    dir
}
