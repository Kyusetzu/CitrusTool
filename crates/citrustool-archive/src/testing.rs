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

/// A SARC (hash multiplier 0x65) of `files` (name, bytes), little- or big-endian: nodes sorted by
/// hash, names in the SFNT on 4-byte steps, the data and each file on `align`. A name starting
/// with `#` is stored nameless, hashed as the rest of it.
pub fn sarc_bytes(big: bool, step: usize, files: &[(&str, &[u8])]) -> Vec<u8> {
    let put16 = |b: &mut Vec<u8>, v: u16| {
        b.extend(if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        })
    };
    let put32 = |b: &mut Vec<u8>, v: u32| {
        b.extend(if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        })
    };
    let hash = |name: &[u8]| {
        name.iter().fold(0u32, |h, &c| {
            h.wrapping_mul(0x65).wrapping_add(c as i8 as u32)
        })
    };
    let mut nodes: Vec<(u32, Option<&str>, &[u8])> = files
        .iter()
        .map(|&(name, data)| match name.strip_prefix('#') {
            Some(rest) => (hash(rest.as_bytes()), None, data),
            None => (hash(name.as_bytes()), Some(name), data),
        })
        .collect();
    nodes.sort_by_key(|n| n.0);
    let mut names = Vec::new();
    let mut attrs = Vec::new();
    for (_, name, _) in &nodes {
        attrs.push(match name {
            Some(name) => {
                let at = names.len() as u32 / 4;
                names.extend(name.as_bytes());
                names.push(0);
                names.resize(align(names.len(), 4), 0);
                0x0100_0000 | at
            }
            None => 0,
        });
    }
    let prefix = 0x14 + 0xC + 16 * nodes.len() + 8 + names.len();
    let data_off = align(prefix, step);
    let mut data = Vec::new();
    let mut ranges = Vec::new();
    for (_, _, bytes) in &nodes {
        data.resize(align(data_off + data.len(), step) - data_off, 0);
        ranges.push((data.len() as u32, (data.len() + bytes.len()) as u32));
        data.extend(*bytes);
    }
    let mut b = b"SARC".to_vec();
    put16(&mut b, 0x14);
    b.extend(if big { [0xFE, 0xFF] } else { [0xFF, 0xFE] });
    put32(&mut b, (data_off + data.len()) as u32);
    put32(&mut b, data_off as u32);
    put16(&mut b, 0x0100);
    put16(&mut b, 0);
    b.extend(b"SFAT");
    put16(&mut b, 0xC);
    put16(&mut b, nodes.len() as u16);
    put32(&mut b, 0x65);
    for (k, (h, _, _)) in nodes.iter().enumerate() {
        put32(&mut b, *h);
        put32(&mut b, attrs[k]);
        put32(&mut b, ranges[k].0);
        put32(&mut b, ranges[k].1);
    }
    b.extend(b"SFNT");
    put16(&mut b, 8);
    put16(&mut b, 0);
    b.extend(names);
    b.resize(data_off, 0);
    b.extend(data);
    b
}

/// A NARC of `files` (path with `/` for folders, bytes), little- or big-endian (`big` stores the
/// byte-order mark as `FF FE`): BTAF, BTNF (the names and folders when `named`, else only the
/// root) and GMIF. Files are numbered folder by folder (the root's first) and stored in that
/// order, each on a multiple of `step` with 0xFF before it.
pub fn narc_bytes(big: bool, named: bool, step: usize, files: &[(&str, &[u8])]) -> Vec<u8> {
    let put16 = |b: &mut Vec<u8>, v: u16| {
        b.extend(if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        })
    };
    let put32 = |b: &mut Vec<u8>, v: u32| {
        b.extend(if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        })
    };
    // folders: name, parent, files (name, bytes), sub-folders
    struct Dir<'a> {
        name: String,
        parent: usize,
        files: Vec<(String, &'a [u8])>,
        subs: Vec<usize>,
    }
    let mut dirs = vec![Dir {
        name: String::new(),
        parent: 0,
        files: Vec::new(),
        subs: Vec::new(),
    }];
    for &(path, data) in files {
        let mut parts: Vec<&str> = path.split('/').collect();
        let file = parts.pop().unwrap_or_default();
        let mut at = 0;
        for part in parts {
            at = match dirs[at].subs.iter().find(|&&s| dirs[s].name == part) {
                Some(&s) => s,
                None => {
                    dirs.push(Dir {
                        name: part.to_string(),
                        parent: at,
                        files: Vec::new(),
                        subs: Vec::new(),
                    });
                    let s = dirs.len() - 1;
                    dirs[at].subs.push(s);
                    s
                }
            };
        }
        dirs[at].files.push((file.to_string(), data));
    }
    let ordered: Vec<&[u8]> = dirs
        .iter()
        .flat_map(|d| d.files.iter().map(|f| f.1))
        .collect();

    let mut fnt = Vec::new();
    if named {
        let mut subtables = Vec::new();
        let mut offsets = Vec::new();
        for d in &dirs {
            offsets.push(8 * dirs.len() + subtables.len());
            for (name, _) in &d.files {
                subtables.push(name.len() as u8);
                subtables.extend(name.as_bytes());
            }
            for &s in &d.subs {
                subtables.push(0x80 | dirs[s].name.len() as u8);
                subtables.extend(dirs[s].name.as_bytes());
                put16(&mut subtables, 0xF000 | s as u16);
            }
            subtables.push(0);
        }
        let mut first = 0u16;
        for (i, d) in dirs.iter().enumerate() {
            put32(&mut fnt, offsets[i] as u32);
            put16(&mut fnt, first);
            put16(
                &mut fnt,
                if i == 0 {
                    dirs.len() as u16
                } else {
                    0xF000 | d.parent as u16
                },
            );
            first += d.files.len() as u16;
        }
        fnt.extend(subtables);
    } else {
        // the root only, its sub-table at 4 (the first file id's zero ends it)
        put32(&mut fnt, 4);
        put16(&mut fnt, 0);
        put16(&mut fnt, 1);
    }
    fnt.resize(align(fnt.len(), 4), 0xFF);

    let mut data = Vec::new();
    let mut pairs = Vec::new();
    for bytes in &ordered {
        data.resize(align(data.len(), step), 0xFF);
        pairs.push((data.len() as u32, (data.len() + bytes.len()) as u32));
        data.extend(*bytes);
    }
    data.resize(align(data.len(), 4), 0xFF);
    let btaf_size = 12 + 8 * pairs.len();
    let btnf_size = 8 + fnt.len();
    let gmif_size = 8 + data.len();
    let mut b = b"NARC".to_vec();
    b.extend(if big { [0xFF, 0xFE] } else { [0xFE, 0xFF] });
    put16(&mut b, 0x0100);
    put32(&mut b, (0x10 + btaf_size + btnf_size + gmif_size) as u32);
    put16(&mut b, 0x10);
    put16(&mut b, 3);
    b.extend(b"BTAF");
    put32(&mut b, btaf_size as u32);
    put16(&mut b, pairs.len() as u16);
    put16(&mut b, 0);
    for (s, e) in pairs {
        put32(&mut b, s);
        put32(&mut b, e);
    }
    b.extend(b"BTNF");
    put32(&mut b, btnf_size as u32);
    b.extend(fnt);
    b.extend(b"GMIF");
    put32(&mut b, gmif_size as u32);
    b.extend(data);
    b
}

/// `bits` (`0` and `1`, anything else ignored) packed most significant first, the last byte
/// filled with zeros: the bit order of CX LH, written here without the codec's own code.
pub fn msb_bits(bits: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for (k, c) in bits.chars().filter(|c| matches!(c, '0' | '1')).enumerate() {
        if k % 8 == 0 {
            out.push(0);
        }
        if let (true, Some(last)) = (c == '1', out.last_mut()) {
            *last |= 0x80 >> (k % 8);
        }
    }
    out
}

/// `plain` (1 byte to 16 MiB) as CX LH built by hand from the format alone, not by the
/// encoder: a length tree that is the complete tree over the 256 literals in heap order (node
/// `i` has its children at `2i` and `2i + 1`, so every literal's code is its own 8 bits), an
/// offset tree of two leaves no reference uses, then `plain` itself as the stream, padded with
/// zeros to 4 bytes.
pub fn lh_literals(plain: &[u8]) -> Vec<u8> {
    lh_long_literals(plain, 0)
}

/// [`lh_literals`] with every literal's code `extra` bits longer: the length tree's root and the
/// next `extra - 1` nodes each have a copy length no code uses on the left and the next node on
/// the right, the last of them the complete literal tree. A literal is `extra` ones, then its 8
/// bits, so the stream is longer than `plain` (`extra` below 256).
pub fn lh_long_literals(plain: &[u8], extra: usize) -> Vec<u8> {
    assert!(!plain.is_empty() && plain.len() < 1 << 24 && extra < 256);
    let mut out = vec![0x40];
    out.extend(&(plain.len() as u32).to_le_bytes()[..3]);
    // the length tree: 2 × extra + 511 nodes of 9 bits from index 1
    let mut nodes = Vec::new();
    for d in 0..extra {
        // a left leaf, the children right after: index 2d + 2 and the next node at 2d + 3
        nodes.push(0x100);
        nodes.push(0x100 + d);
    }
    // the literal tree in heap order from index 2 × extra + 1 (local index 1)
    for i in 1..512usize {
        nodes.push(if i < 256 {
            let leaves = if i >= 128 { 0x180 } else { 0 };
            leaves | (i.div_ceil(2) - 1)
        } else {
            i - 256
        });
    }
    let bits: String = nodes.iter().map(|n| format!("{n:09b}")).collect();
    let mut block = msb_bits(&bits);
    block.resize(align(2 + block.len(), 4) - 2, 0);
    out.extend((((2 + block.len()) / 4 - 1) as u16).to_le_bytes());
    out.extend(block);
    // the offset tree: a root with the leaves 0 and 1
    out.push(0);
    out.extend(msb_bits("11000 00000 00001"));
    out.push(0);
    let ones = "1".repeat(extra);
    let stream: String = plain.iter().map(|b| format!("{ones}{b:08b}")).collect();
    out.extend(msb_bits(&stream));
    out.resize(align(out.len(), 4), 0);
    out
}

/// An OBT of `members` (flag, stored bytes): one entry of offset, size and flag per member (all
/// u32, little-endian), then the members back to back right after the table, as real OBTs are.
pub fn obt_bytes(members: &[(u32, &[u8])]) -> Vec<u8> {
    let mut b = Vec::new();
    let mut at = 12 * members.len();
    for (flag, bytes) in members {
        for v in [at, bytes.len(), *flag as usize] {
            b.extend((v as u32).to_le_bytes());
        }
        at += bytes.len();
    }
    for (_, bytes) in members {
        b.extend(*bytes);
    }
    b
}

/// `plain` LZ11-packed and zero-padded to 4 bytes, as an OBT stores a flag-1 member.
pub fn obt_lz11(plain: &[u8]) -> Vec<u8> {
    let mut b = crate::lz11::compress(plain);
    b.resize(align(b.len(), 4), 0);
    b
}

/// A GF model pack of the five lists of items (name, bytes) as [`crate::gfmodel::build`] makes it.
pub fn gf_model_bytes(lists: [&[(&str, &[u8])]; 5]) -> Vec<u8> {
    crate::gfmodel::build(lists).expect("names that fit")
}

/// An LCPK of `members` (name, plain bytes) as [`crate::lcpk::build`] makes it.
pub fn lcpk_bytes(members: &[(&str, &[u8])]) -> Vec<u8> {
    crate::lcpk::build(members).expect("names that fit")
}

/// An RZPK of `members` (name, plain bytes) as [`crate::rzpk::build`] makes it: the `inline`
/// layout or a name pool, `fields` at 0x10 and 0x18.
pub fn rzpk_bytes(inline: bool, fields: (u32, u32), members: &[(&str, &[u8])]) -> Vec<u8> {
    crate::rzpk::build(inline, fields, members).expect("names that fit")
}

/// `plain` packed as BLZ by the crate's encoder, for tests that need BLZ members or files
/// (`plain` must be compressible: BLZ has no form for data it cannot shrink).
pub fn blz_bytes(plain: &[u8]) -> Vec<u8> {
    crate::blz::compress(plain).expect("BLZ needs data it can shrink")
}

/// One BG4 member for [`bg4_bytes`]: its name, whether bit 31 marks it packed, its stored bytes.
pub type Bg4Spec<'a> = (&'a str, bool, &'a [u8]);

/// A BG4 (version 0x0104) of `members` with `slots` empty slots after them, laid out as real ones
/// are: the 16-byte header (A = the slot count, C = 0), one 14-byte entry per slot (offset with
/// bit 31 for a packed member, size, the name's reversed ×31 hash, name offset), the names
/// (the placeholder `-` first, NUL-terminated, 0xFF to 4 bytes), then the members in `order`
/// (indices into `members`; table order when empty), each on 4 bytes with 0xFF fill, also after
/// the last.
pub fn bg4_bytes(members: &[Bg4Spec], slots: usize, order: &[usize]) -> Vec<u8> {
    let n = members.len() + slots;
    let table = 0x10 + 14 * n;
    let mut names = b"-\0".to_vec();
    let mut name_at = Vec::new();
    for (name, _, _) in members {
        name_at.push(names.len() as u16);
        names.extend(name.as_bytes());
        names.push(0);
    }
    let h = align(table + names.len(), 4);
    let order: Vec<usize> = if order.is_empty() {
        (0..members.len()).collect()
    } else {
        order.to_vec()
    };
    let mut data = Vec::new();
    let mut at = vec![0usize; members.len()];
    for &i in &order {
        at[i] = h + data.len();
        data.extend(members[i].2);
        data.resize(align(data.len(), 4), 0xFF);
    }
    let mut b = b"BG4\0".to_vec();
    b.extend(0x0104u16.to_le_bytes());
    b.extend((n as u16).to_le_bytes());
    b.extend((h as u32).to_le_bytes());
    b.extend((n as u16).to_le_bytes());
    b.extend(0u16.to_le_bytes());
    for (i, (name, packed, bytes)) in members.iter().enumerate() {
        let offset = at[i] as u32 | if *packed { 1 << 31 } else { 0 };
        b.extend(offset.to_le_bytes());
        b.extend((bytes.len() as u32).to_le_bytes());
        b.extend(crate::bg4::name_hash(name.as_bytes()).to_le_bytes());
        b.extend(name_at[i].to_le_bytes());
    }
    for _ in 0..slots {
        b.extend(0u32.to_le_bytes());
        b.extend(0x8000_0000u32.to_le_bytes());
        b.extend(u32::MAX.to_le_bytes());
        b.extend(0u16.to_le_bytes());
    }
    b.extend(names);
    b.resize(h, 0xFF);
    b.extend(data);
    b
}

/// A hostile BG4 (version 0x0104) of `n` members of size 0 that all share one name of `name_len`
/// bytes at name offset 0: the header is the whole file. Its names, listed one by one, would take
/// `n × name_len` bytes.
pub fn bg4_shared_name(n: usize, name_len: usize) -> Vec<u8> {
    let table = 0x10 + 14 * n;
    let h = align(table + name_len + 1, 4);
    let name = vec![b'a'; name_len];
    let mut b = b"BG4\0".to_vec();
    b.extend(0x0104u16.to_le_bytes());
    b.extend((n as u16).to_le_bytes());
    b.extend((h as u32).to_le_bytes());
    b.extend([0; 4]);
    let hash = crate::bg4::name_hash(&name);
    for _ in 0..n {
        b.extend((h as u32).to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend(hash.to_le_bytes());
        b.extend(0u16.to_le_bytes());
    }
    b.extend(&name);
    b.push(0);
    b.resize(h, 0xFF);
    b
}

/// The unknown header fields (0x04, 0x08, 0x0C, 0x10, 0x14, 0x1C) [`farc_bytes`] gives a FARC.
pub const FARC_FIELDS: [u32; 6] = [
    0x1111_2222,
    0x3333_4444,
    0x5555_6666,
    0x7777_8888,
    9,
    0xAAAA_BBBB,
];

/// A FARC of `members` (name, stored bytes) as [`crate::farc::build`] makes it: `version` 1, 4 or
/// 5, `hashed` (version 5) with its table sorted by the names' hashes, [`FARC_FIELDS`] in its
/// header.
pub fn farc_bytes(version: u32, hashed: bool, members: &[(&str, &[u8])]) -> Vec<u8> {
    crate::farc::build(version, hashed, FARC_FIELDS, members).expect("a FARC that fits")
}

/// One token of a hand-built CRILAYLA stream ([`crilayla_bytes`]), in the order the decoder
/// reads it: from the end of the plain bytes backwards.
#[derive(Debug, Clone, Copy)]
pub enum CriToken {
    /// One plain byte.
    Lit(u8),
    /// `len` bytes (at least 3) copied from `dist` bytes (3 to 8194) further on.
    Match { dist: usize, len: usize },
}

/// A CRILAYLA file of `plain` (its first 0x100 bytes the stored prefix) whose stream is the
/// bits of `tokens`, written by hand in [`crate::crilayla`]'s layout, after `fill` zero bytes:
/// no encoder, the tokens must make the rest of `plain` themselves.
pub fn crilayla_bytes(plain: &[u8], tokens: &[CriToken], fill: usize) -> Vec<u8> {
    let prefix = crate::crilayla::PREFIX;
    let mut bits: Vec<bool> = Vec::new();
    let mut push = |v: usize, n: usize| {
        for i in (0..n).rev() {
            bits.push(v >> i & 1 == 1);
        }
    };
    for t in tokens {
        match *t {
            CriToken::Lit(c) => {
                push(0, 1);
                push(usize::from(c), 8);
            }
            CriToken::Match { dist, len } => {
                push(1, 1);
                push(dist - 3, 13);
                let mut rest = len - 3;
                let mut done = false;
                for level in [2, 3, 5] {
                    let all = (1 << level) - 1;
                    if rest < all {
                        push(rest, level);
                        done = true;
                        break;
                    }
                    push(all, level);
                    rest -= all;
                }
                if !done {
                    while rest >= 0xFF {
                        push(0xFF, 8);
                        rest -= 0xFF;
                    }
                    push(rest, 8);
                }
            }
        }
    }
    // the first bit read is the top bit of the last stream byte
    let n = bits.len().div_ceil(8);
    let mut stream = vec![0u8; fill + n];
    let last = stream.len() - 1;
    for (i, &bit) in bits.iter().enumerate() {
        if bit {
            stream[last - i / 8] |= 0x80 >> (i % 8);
        }
    }
    let mut out = crate::crilayla::MAGIC.to_vec();
    out.extend(((plain.len() - prefix) as u32).to_le_bytes());
    out.extend((stream.len() as u32).to_le_bytes());
    out.extend(stream);
    out.extend(&plain[..prefix]);
    out
}

/// A CRILAYLA file of `plain` (at least 0x100 bytes) whose stream holds only literals.
pub fn crilayla_literals(plain: &[u8]) -> Vec<u8> {
    let prefix = crate::crilayla::PREFIX;
    let tokens: Vec<CriToken> = plain[prefix..]
        .iter()
        .rev()
        .map(|&c| CriToken::Lit(c))
        .collect();
    crilayla_bytes(plain, &tokens, 0)
}

/// A CPK in ID mode of `members` (stored bytes, ExtractSize), each aligned to `align`: a
/// member whose sizes fit 16 bits in `DataL`, else in `DataH` ([`crate::cpk::build`]).
pub fn cpk_bytes(align: u16, members: &[(&[u8], u64)]) -> Vec<u8> {
    let specs: Vec<crate::cpk::Spec> = members
        .iter()
        .map(|&(stored, extract)| crate::cpk::Spec {
            stored,
            extract,
            wide: stored.len() > 0xFFFF || extract > 0xFFFF,
        })
        .collect();
    crate::cpk::build(align, 0, &specs)
}

/// One token of a hand-built Camelot 0x60 stream ([`camelot_bytes`]), in stream order.
#[derive(Debug, Clone, Copy)]
pub enum CamToken {
    /// One plain byte.
    Lit(u8),
    /// `len` bytes (2 to 65807) copied from `dist` bytes back, in the shortest form that holds
    /// `len` (2–15 in the code byte, 16–271 with one more byte, 272 on with a u16). A `dist` of 0
    /// or past the output is written as asked, for tests of broken streams.
    Match { dist: usize, len: usize },
    /// The end: a match code of form `n` (0 or 1) with distance 0.
    End(u8),
}

/// A Camelot 0x60 stream stating `size` whose items are `tokens`, written by hand in
/// [`crate::camelot`]'s layout (flag bytes negated, most significant bit first): no encoder, the
/// tokens must make the plain bytes themselves, and the end token is only there when asked.
pub fn camelot_bytes(size: u32, tokens: &[CamToken]) -> Vec<u8> {
    let mut out = vec![0x60];
    out.extend(&size.to_le_bytes()[..3]);
    let mut flag_at = 0;
    let mut flags = 0u8;
    for (i, t) in tokens.iter().enumerate() {
        if i % 8 == 0 {
            if i > 0 {
                out[flag_at] = flags.wrapping_neg();
            }
            flag_at = out.len();
            out.push(0);
            flags = 0;
        }
        let bit = 0x80 >> (i % 8);
        match *t {
            CamToken::Lit(c) => out.push(c),
            CamToken::Match { dist, len } => {
                flags |= bit;
                let low = ((dist & 0xF) << 4) as u8;
                let high = (dist >> 4) as u8;
                if len <= 15 {
                    out.extend([low | len as u8, high]);
                } else if len <= 271 {
                    out.extend([low, high, (len - 16) as u8]);
                } else {
                    out.extend([low | 1, high]);
                    out.extend(((len - 272) as u16).to_le_bytes());
                }
            }
            CamToken::End(n) => {
                flags |= bit;
                out.extend([n, 0]);
            }
        }
    }
    if !tokens.is_empty() {
        out[flag_at] = flags.wrapping_neg();
    }
    out
}

/// A 2D bundle of `figures`: name, animations, images.
pub fn bundle2d_bytes(figures: &[(&str, &[u8], &[u8])]) -> Vec<u8> {
    let start = crate::bundle2d::HEADER + 60 * figures.len();
    let mut out = Vec::new();
    out.extend((start as u32).to_le_bytes());
    out.extend((figures.len() as u16).to_le_bytes());
    out.extend([16, 0, 0, 0, 1, 0]);
    let mut at = start;
    for (name, moves, images) in figures {
        let mut field = [0; 36];
        field[..name.len()].copy_from_slice(name.as_bytes());
        out.extend(field);
        for v in [at, moves.len(), images.len(), 0, 0, 0] {
            out.extend((v as u32).to_le_bytes());
        }
        at += moves.len() + images.len();
    }
    out.extend(figures.iter().flat_map(|f| [f.1, f.2].concat()));
    out
}
