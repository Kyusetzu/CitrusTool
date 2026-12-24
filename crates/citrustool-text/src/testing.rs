//! Synthetic text files for tests in this crate and in the front ends. They hold made-up text
//! only, never game text.

/// One piece of a synthetic message.
#[derive(Debug, Clone, Copy)]
pub enum Piece<'a> {
    T(&'a str),
    Tag(u16, u16, &'a [u8]),
    End(u16, u16),
}

/// The TXT2 bytes of one message, with its terminating NUL.
pub fn message(pieces: &[Piece]) -> Vec<u8> {
    let mut out = Vec::new();
    for piece in pieces {
        match piece {
            Piece::T(text) => text
                .encode_utf16()
                .for_each(|u| out.extend_from_slice(&u.to_le_bytes())),
            Piece::Tag(group, kind, params) => {
                for v in [0x0E, *group, *kind, params.len() as u16] {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                out.extend_from_slice(params);
            }
            Piece::End(group, kind) => {
                for v in [0x0F, *group, *kind] {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
    }
    out.extend_from_slice(&[0, 0]);
    out
}

/// The message of plain `text`.
pub fn text(text: &str) -> Vec<u8> {
    message(&[Piece::T(text)])
}

/// The LMS label hash, as the games compute it.
pub use crate::lms::label_hash;

fn section(out: &mut Vec<u8>, magic: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(magic);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(data);
    while out.len() % 16 != 0 {
        out.push(0xAB);
    }
}

/// An MSBT (LE, UTF-16, version 3) with `messages` (raw TXT2 bytes each), an `LBL1` when
/// `labels` is given (one per message), an `ATR1` of 4 zero bytes per message, and `extra`
/// sections after TXT2.
pub fn msbt_raw(
    labels: Option<&[&str]>,
    messages: &[Vec<u8>],
    extra: &[([u8; 4], Vec<u8>)],
) -> Vec<u8> {
    let mut sections: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    if let Some(labels) = labels {
        let slots = 7u32;
        let mut buckets: Vec<Vec<(usize, &str)>> = vec![Vec::new(); slots as usize];
        for (i, name) in labels.iter().enumerate() {
            buckets[label_hash(name, slots) as usize].push((i, name));
        }
        let mut data = slots.to_le_bytes().to_vec();
        let mut entries = Vec::new();
        let base = 4 + 8 * slots as usize;
        for bucket in &buckets {
            data.extend_from_slice(&(bucket.len() as u32).to_le_bytes());
            data.extend_from_slice(&((base + entries.len()) as u32).to_le_bytes());
            for (i, name) in bucket {
                entries.push(name.len() as u8);
                entries.extend_from_slice(name.as_bytes());
                entries.extend_from_slice(&(*i as u32).to_le_bytes());
            }
        }
        data.extend_from_slice(&entries);
        sections.push((*b"LBL1", data));
    }
    let mut atr = (messages.len() as u32).to_le_bytes().to_vec();
    atr.extend_from_slice(&4u32.to_le_bytes());
    atr.extend(std::iter::repeat_n(0u8, 4 * messages.len()));
    sections.push((*b"ATR1", atr));
    let mut txt = (messages.len() as u32).to_le_bytes().to_vec();
    let mut offset = 4 + 4 * messages.len();
    for m in messages {
        txt.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += m.len();
    }
    for m in messages {
        txt.extend_from_slice(m);
    }
    sections.push((*b"TXT2", txt));
    sections.extend(extra.iter().cloned());
    let mut out = Vec::new();
    out.extend_from_slice(b"MsgStdBn");
    out.extend_from_slice(&[0xFF, 0xFE, 0, 0, 1, 3]);
    out.extend_from_slice(&(sections.len() as u16).to_le_bytes());
    out.extend_from_slice(&[0; 0x20 - 0x10]);
    for (magic, data) in &sections {
        section(&mut out, magic, data);
    }
    let size = out.len() as u32;
    out[0x12..0x16].copy_from_slice(&size.to_le_bytes());
    out
}

/// The hash-table label block (LBL1, CLB1, ALB1, SLB1) naming items `0..names.len()`.
pub fn label_block(names: &[&str]) -> Vec<u8> {
    let lbl = msbt_raw(Some(names), &[], &[]);
    // the LBL1 of an MSBT with these labels is the block's layout
    let size = u32::from_le_bytes(lbl[0x24..0x28].try_into().unwrap()) as usize;
    lbl[0x30..0x30 + size].to_vec()
}

fn msbp_file(version: u8, sections: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"MsgPrjBn");
    out.extend_from_slice(&[0xFF, 0xFE, 0, 0, 0, version]);
    out.extend_from_slice(&(sections.len() as u16).to_le_bytes());
    out.extend_from_slice(&[0; 0x20 - 0x10]);
    for (magic, data) in sections {
        section(&mut out, magic, data);
    }
    let size = out.len() as u32;
    out[0x12..0x16].copy_from_slice(&size.to_le_bytes());
    out
}

/// An MSBP with a colour table (CLR1) and, with `named`, the colours' names (CLB1).
pub fn msbp_bytes(colors: &[(&str, [u8; 4])], named: bool) -> Vec<u8> {
    let mut clr = (colors.len() as u32).to_le_bytes().to_vec();
    for (_, rgba) in colors {
        clr.extend_from_slice(rgba);
    }
    let mut sections = vec![(*b"CLR1", clr)];
    if named {
        let names: Vec<&str> = colors.iter().map(|(n, _)| *n).collect();
        sections.push((*b"CLB1", label_block(&names)));
    }
    msbp_file(3, &sections)
}

/// A tag parameter of a synthetic MSBP: name, type id, and the items of a list (type 9).
pub type TestParam<'a> = (&'a str, u8, Option<&'a [&'a str]>);
/// A tag of a synthetic MSBP: name and parameters.
pub type TestTag<'a> = (&'a str, &'a [TestParam<'a>]);
/// An attribute of a synthetic MSBP: name, type id, offset, and the items of a list (type 9).
pub type TestAttribute<'a> = (&'a str, u8, u32, Option<&'a [&'a str]>);

/// What a synthetic MSBP holds. Without groups it has no tag sections (TGG2, TAG2, TGP2, TGL2),
/// without attributes no ATI2, ALB1, ALI2.
#[derive(Debug, Clone, Default)]
pub struct MsbpSpec<'a> {
    pub colors: &'a [(&'a str, [u8; 4])],
    /// The MSBP version: 0 writes 3, as the 3DS games do. From version 4 on, each TGG2 entry
    /// starts with its group index.
    pub version: u8,
    /// The index of the first group (version 4 and later); the others follow.
    pub first_group: u16,
    /// Tag groups (name, tags); without an index (version 3) a group's index is its position.
    pub groups: &'a [(&'a str, &'a [TestTag<'a>])],
    pub attributes: &'a [TestAttribute<'a>],
    /// Styles: name and region width, line count, font, colour.
    pub styles: &'a [(&'a str, [u32; 4])],
    /// Sections written after the others, as given.
    pub extra: &'a [([u8; 4], Vec<u8>)],
}

/// A table of `count`-prefixed `u32` offsets (relative to the table's start) to `entries`;
/// `wide` writes the count as `u32`, otherwise as `u16` plus 2 bytes of padding.
pub fn offset_table(entries: &[Vec<u8>], wide: bool) -> Vec<u8> {
    let mut out = if wide {
        (entries.len() as u32).to_le_bytes().to_vec()
    } else {
        let mut head = (entries.len() as u16).to_le_bytes().to_vec();
        head.extend_from_slice(&[0, 0]);
        head
    };
    let mut at = out.len() + 4 * entries.len();
    for entry in entries {
        out.extend_from_slice(&(at as u32).to_le_bytes());
        at += entry.len();
    }
    for entry in entries {
        out.extend_from_slice(entry);
    }
    out
}

fn cstr(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(s.as_bytes());
    out.push(0);
}

/// An MSBP with the colours, attributes (ATI2, ALB1, ALI2), tag groups (TGG2, TAG2, TGP2, TGL2)
/// and styles (SYL3, SLB1) of `spec`, then its `extra` sections.
pub fn msbp_catalogue_bytes(spec: &MsbpSpec) -> Vec<u8> {
    let version = if spec.version == 0 { 3 } else { spec.version };
    let mut sections: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    let mut clr = (spec.colors.len() as u32).to_le_bytes().to_vec();
    for (_, rgba) in spec.colors {
        clr.extend_from_slice(rgba);
    }
    sections.push((*b"CLR1", clr));
    let names: Vec<&str> = spec.colors.iter().map(|(n, _)| *n).collect();
    sections.push((*b"CLB1", label_block(&names)));

    if !spec.attributes.is_empty() {
        let mut ati = (spec.attributes.len() as u32).to_le_bytes().to_vec();
        let mut lists = Vec::new();
        for (_, kind, offset, list) in spec.attributes {
            ati.extend_from_slice(&[*kind, 0]);
            let index = match list {
                Some(items) => {
                    let entries: Vec<Vec<u8>> = items
                        .iter()
                        .map(|item| {
                            let mut e = Vec::new();
                            cstr(&mut e, item);
                            e
                        })
                        .collect();
                    lists.push(offset_table(&entries, true));
                    lists.len() as u16 - 1
                }
                None => 0,
            };
            ati.extend_from_slice(&index.to_le_bytes());
            ati.extend_from_slice(&offset.to_le_bytes());
        }
        sections.push((*b"ATI2", ati));
        let names: Vec<&str> = spec.attributes.iter().map(|a| a.0).collect();
        sections.push((*b"ALB1", label_block(&names)));
        sections.push((*b"ALI2", offset_table(&lists, true)));
    }
    let (mut groups, mut tags, mut params, mut items) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (gi, (gname, gtags)) in spec.groups.iter().enumerate() {
        let mut group = if version >= 4 {
            (spec.first_group + gi as u16).to_le_bytes().to_vec()
        } else {
            Vec::new()
        };
        group.extend_from_slice(&(gtags.len() as u16).to_le_bytes());
        for (tname, tparams) in gtags.iter() {
            group.extend_from_slice(&(tags.len() as u16).to_le_bytes());
            let mut tag = (tparams.len() as u16).to_le_bytes().to_vec();
            for (pname, kind, list) in tparams.iter() {
                tag.extend_from_slice(&(params.len() as u16).to_le_bytes());
                let mut param = vec![*kind];
                if let Some(list) = list {
                    param.push(0);
                    param.extend_from_slice(&(list.len() as u16).to_le_bytes());
                    for item in list.iter() {
                        param.extend_from_slice(&(items.len() as u16).to_le_bytes());
                        let mut e = Vec::new();
                        cstr(&mut e, item);
                        items.push(e);
                    }
                }
                cstr(&mut param, pname);
                params.push(param);
            }
            cstr(&mut tag, tname);
            tags.push(tag);
        }
        cstr(&mut group, gname);
        groups.push(group);
    }
    if !spec.groups.is_empty() {
        sections.push((*b"TGG2", offset_table(&groups, false)));
        sections.push((*b"TAG2", offset_table(&tags, false)));
        sections.push((*b"TGP2", offset_table(&params, false)));
        sections.push((*b"TGL2", offset_table(&items, false)));
    }

    let mut syl = (spec.styles.len() as u32).to_le_bytes().to_vec();
    for (_, values) in spec.styles {
        for v in values {
            syl.extend_from_slice(&v.to_le_bytes());
        }
    }
    sections.push((*b"SYL3", syl));
    let names: Vec<&str> = spec.styles.iter().map(|s| s.0).collect();
    sections.push((*b"SLB1", label_block(&names)));
    sections.extend(spec.extra.iter().cloned());
    msbp_file(version, &sections)
}

/// An MSBT with a label and a plain text per message.
pub fn msbt_bytes(messages: &[(&str, &str)]) -> Vec<u8> {
    let labels: Vec<&str> = messages.iter().map(|(label, _)| *label).collect();
    let texts: Vec<Vec<u8>> = messages.iter().map(|(_, t)| text(t)).collect();
    msbt_raw(Some(&labels), &texts, &[])
}

/// A UMSBT holding `parts` (whole MSBTs), laid out like the games' files.
pub fn umsbt_bytes(parts: &[Vec<u8>]) -> Vec<u8> {
    let table = ((parts.len() + 1) * 8).div_ceil(16) * 16;
    let mut out = vec![0u8; table];
    let mut offset = table;
    for (i, part) in parts.iter().enumerate() {
        out[8 * i..8 * i + 4].copy_from_slice(&(offset as u32).to_le_bytes());
        out[8 * i + 4..8 * i + 8].copy_from_slice(&(part.len() as u32).to_le_bytes());
        offset += part.len().div_ceil(16) * 16;
    }
    for part in parts {
        out.extend_from_slice(part);
        while out.len() % 16 != 0 {
            out.push(0);
        }
    }
    out
}

/// A BCFNT with only what width reading needs: FINF, one CWDH and a scan CMAP. Glyph `i` is
/// `widths[i]`'s character with that advance; the fallback glyph is 0.
pub fn bcfnt_bytes(widths: &[(char, u8)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"CFNT");
    out.extend_from_slice(&[0xFF, 0xFE, 0x14, 0x00]);
    out.extend_from_slice(&[0, 0, 0, 3]);
    out.extend_from_slice(&[0; 8]); // file size, block count
    let finf = out.len();
    let cwdh = finf + 0x20;
    let cwdh_len = 16 + 3 * widths.len();
    let cmap = (cwdh + cwdh_len).div_ceil(4) * 4;
    out.extend_from_slice(b"FINF");
    out.extend_from_slice(&0x20u32.to_le_bytes());
    out.extend_from_slice(&[1, 24, 0, 0]); // type, line feed, fallback glyph 0
    out.extend_from_slice(&[0, 10, 10, 1]); // default width, encoding
    out.extend_from_slice(&0u32.to_le_bytes()); // TGLP
    out.extend_from_slice(&((cwdh + 8) as u32).to_le_bytes());
    out.extend_from_slice(&((cmap + 8) as u32).to_le_bytes());
    out.extend_from_slice(&[24, 20, 18, 0]);
    out.extend_from_slice(b"CWDH");
    out.extend_from_slice(&(cwdh_len as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(widths.len().saturating_sub(1) as u16).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for (_, w) in widths {
        out.extend_from_slice(&[0, *w, *w]);
    }
    while out.len() < cmap {
        out.push(0);
    }
    out.extend_from_slice(b"CMAP");
    out.extend_from_slice(&((20 + 4 * widths.len()) as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // scan
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(widths.len() as u16).to_le_bytes());
    for (i, (c, _)) in widths.iter().enumerate() {
        out.extend_from_slice(&(u32::from(*c) as u16).to_le_bytes());
        out.extend_from_slice(&(i as u16).to_le_bytes());
    }
    out
}

/// A project folder with a manifest naming content `0000` and `files` (project-relative paths).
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

/// One node for `flow_bytes`: kind and second byte, the two parameters, next, then `a`, `b`, `c`.
pub type TestNode = ([u8; 2], [u16; 2], u16, [u16; 3]);

/// An MSBF of these nodes and branch targets, with entry nodes by name, all in one bucket.
pub fn flow_bytes(nodes: &[TestNode], cases: &[u16], entries: &[(&str, u32)]) -> Vec<u8> {
    let mut flow = Vec::new();
    flow.extend_from_slice(&(nodes.len() as u16).to_le_bytes());
    flow.extend_from_slice(&(cases.len() as u16).to_le_bytes());
    flow.extend_from_slice(&[0; 12]);
    for (head, params, next, [a, b, c]) in nodes {
        flow.extend_from_slice(head);
        flow.extend_from_slice(&[0, 0]);
        for v in [params[0], params[1], *next, *a, *b, *c] {
            flow.extend_from_slice(&v.to_le_bytes());
        }
    }
    for t in cases {
        flow.extend_from_slice(&t.to_le_bytes());
    }
    let mut names = Vec::new();
    names.extend_from_slice(&1u32.to_le_bytes());
    names.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    names.extend_from_slice(&12u32.to_le_bytes());
    for (name, node) in entries {
        names.push(name.len() as u8);
        names.extend_from_slice(name.as_bytes());
        names.extend_from_slice(&node.to_le_bytes());
    }
    let mut out = b"MsgFlwBn\xff\xfe\0\0\0\x03\x02\0".to_vec();
    out.resize(0x20, 0);
    for (magic, body) in [(b"FLW3", &flow), (b"FEN1", &names)] {
        out.extend_from_slice(magic);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(body);
        out.resize(out.len().next_multiple_of(16), 0xAB);
    }
    let total = out.len() as u32;
    out[0x12..0x16].copy_from_slice(&total.to_le_bytes());
    out
}

/// Game Freak text with one line per `lines` entry: each a plain text with its terminator, zero
/// pad, extra field 0, encrypted with the key.
pub fn gf_text(lines: &[&str]) -> Vec<u8> {
    let start = 4 + 8 * lines.len();
    let mut table = Vec::new();
    let mut data = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let offset = start + data.len();
        let mut words: Vec<u16> = line.encode_utf16().chain([0]).collect();
        crate::gftext::crypt(&mut words, i);
        table.extend_from_slice(&(offset as u32).to_le_bytes());
        table.extend_from_slice(&(words.len() as u16).to_le_bytes());
        table.extend_from_slice(&0u16.to_le_bytes());
        data.extend(words.iter().flat_map(|w| w.to_le_bytes()));
        data.resize(data.len().next_multiple_of(4), 0);
    }
    let length = (start + data.len()) as u32;
    let mut out = Vec::new();
    for v in [1u16, lines.len() as u16] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in [length, 0, 0x10, length] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend(table);
    out.extend(data);
    out
}

/// A parameter table of `rows` and `columns` (names) whose cells of kind `kind` are `cells`, row by
/// row; the smallest and largest values are 0 and 9.
pub fn table_bytes(kind: u32, rows: &[&str], columns: &[&str], cells: &[Vec<u8>]) -> Vec<u8> {
    assert_eq!(cells.len(), rows.len() * columns.len());
    let mut b = Vec::new();
    for v in [kind, rows.len() as u32, columns.len() as u32] {
        b.extend(v.to_le_bytes());
    }
    for name in rows.iter().chain(columns) {
        let at = b.len();
        b.extend(name.as_bytes());
        b.resize(at + 32, 0);
    }
    for _ in columns {
        b.extend(0f32.to_le_bytes());
        b.extend(9f32.to_le_bytes());
    }
    b.extend(cells.concat());
    b
}

/// A BYML of the parameters `yaml` says.
pub fn byml_bytes(yaml: &str) -> Vec<u8> {
    let mut empty = b"YB\x01\x00".to_vec();
    empty.resize(16, 0);
    crate::byml::from_yaml(&empty, yaml).expect("the parameters of a test")
}

/// The object list of Mario Kart 7 with these objects: id, name, particles.
pub fn objects_bytes(objects: &[(u16, &str, &str)]) -> Vec<u8> {
    let mut b = b"FBOC\x08\x00".to_vec();
    b.extend((objects.len() as u16).to_le_bytes());
    for (id, name, particles) in objects {
        let at = b.len();
        for v in [*id, 1024, 1024, 1500] {
            b.extend(v.to_le_bytes());
        }
        for v in [6000u32, 2000, 4000] {
            b.extend(v.to_le_bytes());
        }
        b.extend([0, 2, 20, 0, 40, 0]);
        b.resize(at + 0x20, 0);
        b.extend(name.as_bytes());
        b.resize(at + 0x60, 0);
        b.extend(particles.as_bytes());
        b.resize(at + 0xA0, 0);
    }
    b
}

/// A hit table with a row for each of `ids`, whose cells count up.
pub fn hits_bytes(ids: &[u16], columns: u16) -> Vec<u8> {
    let mut words = vec![ids.len() as u16, columns];
    for id in ids {
        words.push(*id);
        words.extend(0..columns);
    }
    let objects = ids.iter().max().map_or(0, |id| id + 1);
    for object in 0..objects {
        let row = ids.iter().position(|id| *id == object);
        words.push(row.map_or(0xFFFF, |r| r as u16));
    }
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// A small course layout (KMP) of `version`: two driver points, three checkpoints in two groups, two
/// objects, a route of two points and one of everything else.
pub fn course_bytes(version: u32) -> Vec<u8> {
    let place = |more: &[f32]| -> Vec<u8> {
        let all = [&[1.0, 2.0, 3.0], more].concat();
        all.iter().flat_map(|v| v.to_le_bytes()).collect()
    };
    let shorts = |v: &[u16]| -> Vec<u8> { v.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let turned = place(&[0.0, 1.5, 0.0]);
    let point = place(&[250.0]);
    let run = |first: u16, count: u16, to: u16, lists: usize| {
        let mut v = vec![first, count];
        for _ in 0..2 {
            v.push(to);
            v.resize(v.len() + lists - 1, 0xFFFF);
        }
        shorts(&v)
    };
    let bytes = |first: u8, count: u8, to: u8| {
        let mut v = vec![first, count];
        for _ in 0..2 {
            v.extend([to, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        }
        v
    };
    let checkpoint = |key: u8, around: [u8; 2]| {
        let line: Vec<u8> = [0.0f32, 1.0, 5.0, 1.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        [&line[..], &[0, key, around[0], around[1], 0xFF, 0xFF, 0, 0]].concat()
    };
    let object = |id: u16, route: u16| {
        let mut b = shorts(&[id, 4]);
        b.extend(place(&[0.0, 0.5, 0.0, 1.0, 1.0, 1.0]));
        b.extend(shorts(&[route, 1, 2, 3, 4, 5, 6, 7, 8, 7]));
        if version >= 3100 {
            b.extend(shorts(&[0xFFFF, 0]));
        }
        b
    };
    let route_point = |setting: u16| [place(&[]), shorts(&[setting, 0])].concat();
    let sections: [(&[u8; 4], u16, u16, Vec<u8>); 18] = [
        (b"TPTK", 1, 0, [&turned[..], &[0xFF; 4]].concat()),
        (
            b"TPNE",
            2,
            0,
            [&point[..], &[0, 0, 2, 4, 0xFE, 0xFF, 0, 0]]
                .concat()
                .repeat(2),
        ),
        (b"HPNE", 1, 0, [run(0, 2, 0, 16), shorts(&[0, 0])].concat()),
        (b"TPTI", 1, 0, [&point[..], &[1, 0, 2, 0]].concat()),
        (b"HPTI", 1, 0, run(0, 1, 0, 6)),
        (
            b"TPKC",
            3,
            0,
            [
                checkpoint(0, [0xFF, 1]),
                checkpoint(0xFF, [0, 0xFF]),
                checkpoint(1, [0xFF, 0xFF]),
            ]
            .concat(),
        ),
        (
            b"HPKC",
            2,
            0,
            [bytes(0, 2, 1), vec![0; 2], bytes(2, 1, 0), vec![0; 2]].concat(),
        ),
        (
            b"JBOG",
            2,
            0,
            [object(101, 0), object(102, 0xFFFF)].concat(),
        ),
        (
            b"ITOP",
            1,
            2,
            [shorts(&[2, 0x100]), route_point(7), route_point(8)].concat(),
        ),
        (
            b"AERA",
            1,
            0,
            [
                vec![0, 1, 0, 3],
                place(&[0.0, 0.0, 0.0, 9.0, 9.0, 9.0]),
                shorts(&[1, 2]),
                vec![0xFF, 0xFF, 0, 0],
            ]
            .concat(),
        ),
        (
            b"EMAC",
            1,
            0xFFFF,
            [
                vec![1, 0, 0, 0],
                shorts(&[10, 20, 30, 0]),
                place(&[0.0, 0.0, 0.0, 45.0, 50.0]),
                place(&[4.0, 5.0, 6.0, 60.0]),
            ]
            .concat(),
        ),
        (b"TPGJ", 1, 0, [&turned[..], &[0, 0, 0xFF, 0xFF]].concat()),
        (b"TPNC", 0, 0, Vec::new()),
        (b"TPSM", 0, 0, Vec::new()),
        (b"IGTS", 1, 0, vec![3, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 75]),
        (b"SROC", 0, 0, Vec::new()),
        (b"TPLG", 1, 0, [&point[..], &[0; 8]].concat()),
        (
            b"HPLG",
            1,
            0,
            [bytes(0, 1, 0), 1u32.to_le_bytes().to_vec(), vec![0; 4]].concat(),
        ),
    ];
    let mut body = Vec::new();
    let mut places = Vec::new();
    for (tag, count, extra, entries) in &sections {
        places.extend((body.len() as u32).to_le_bytes());
        body.extend(*tag);
        body.extend(shorts(&[*count, *extra]));
        body.extend(entries);
    }
    let size = (0x10 + places.len() + body.len()) as u32;
    let mut b = b"DMDC".to_vec();
    b.extend(size.to_le_bytes());
    b.extend(shorts(&[18, 0x58]));
    b.extend(version.to_le_bytes());
    b.extend(places);
    b.extend(body);
    b
}
