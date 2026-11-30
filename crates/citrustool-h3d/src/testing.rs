//! Synthetic BCH files for tests (here and in other crates), laid out as the survey measured:
//! the header of the compat value's length, then main (a 15-entry content header, the name
//! trees, the texture slot's pointer table and its 32-byte items), strings, the GPU command
//! lists, the data and the relocation table, each section starting where the one before ends.

/// The bytes of `levels` levels of a texture (as [`crate::texture::data_size`] counts them).
pub fn size_of(width: u16, height: u16, format: u8, levels: u8) -> u32 {
    crate::texture::data_size(width, height, format, levels).expect("a known format")
}

fn put(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// A BCH of `compat` (0x07, 0x21 or 0x22) holding `textures`: (name, width, height, PICA format,
/// levels). Every texture's pixels are a pattern of its index, so no two are alike.
pub fn bch(compat: u8, textures: &[(&str, u16, u16, u8, u8)]) -> Vec<u8> {
    bch_with(compat, 15, textures)
}

/// [`bch`] with a content header of `slots` entries (15, or 14 as one family of 0x04 files has;
/// a test may ask for others).
pub fn bch_with(compat: u8, slots: usize, textures: &[(&str, u16, u16, u8, u8)]) -> Vec<u8> {
    assert!(slots > 3, "the texture slot is the fourth");
    let len = crate::header_len(compat).expect("a known compat") as usize;
    assert!(matches!(compat, 0x07 | 0x21 | 0x22), "compat {compat:#x}");
    let modern = compat >= 0x21;
    let n = textures.len();
    // relocations: (source, kind, byte position)
    let mut relocs: Vec<(u32, u32, u32)> = Vec::new();

    // strings: the names, each NUL-terminated
    let mut strings = Vec::new();
    let mut names = Vec::new();
    for (name, ..) in textures {
        names.push(strings.len() as u32);
        strings.extend(name.as_bytes());
        strings.push(0);
    }

    // main: the content header, a name tree per slot (slot 0's right after it), the texture
    // slot's pointer table and its items
    let mut main = vec![0u8; slots * 12];
    let mut trees = vec![0u32; slots];
    for (k, tree) in trees.iter_mut().enumerate() {
        *tree = main.len() as u32;
        let count = if k == 3 { n } else { 0 };
        let start = main.len();
        main.resize(start + (count + 1) * 12, 0);
        // the root: no name of its own
        put(&mut main, start, u32::MAX);
        for (i, &name) in names.iter().enumerate().take(count) {
            let node = start + (i + 1) * 12;
            put(&mut main, node, i as u32);
            put(&mut main, node + 8, name);
            relocs.push((0, 1, (node + 8) as u32));
        }
    }
    let table = main.len();
    main.resize(table + n * 4, 0);
    let items = main.len();
    main.resize(items + n * 32, 0);
    for (k, &tree) in trees.iter().enumerate() {
        let at = k * 12;
        let count = if k == 3 { n } else { 0 };
        if count > 0 {
            put(&mut main, at, table as u32);
            put(&mut main, at + 4, count as u32);
        }
        // 0x04, 0x07 and 0x08 relocate every pointer table, the later ones used ones only
        if count > 0 || !modern {
            relocs.push((0, 0, at as u32));
        }
        put(&mut main, at + 8, tree);
        relocs.push((0, 0, (at + 8) as u32));
    }

    // the data, each texture 0x80-aligned, and the command lists that name it
    let mut data = Vec::new();
    let mut commands: Vec<u32> = Vec::new();
    let address_kind = if modern { 5 } else { 4 };
    let mut addresses = 0u16;
    for (i, &(_, width, height, format, levels)) in textures.iter().enumerate() {
        data.resize(data.len().next_multiple_of(0x80), 0);
        let address = data.len() as u32;
        let size = size_of(width, height, format, levels) as usize;
        data.extend((0..size).map(|j| (j * 31 + i * 7 + j / 64) as u8));
        let item = items + i * 32;
        put(&mut main, table + i * 4, item as u32);
        relocs.push((0, 0, (table + i * 4) as u32));
        for (unit, regs) in [
            [0x082, 0x084, 0x085, 0x08E],
            [0x092, 0x094, 0x095, 0x096],
            [0x09A, 0x09C, 0x09D, 0x09E],
        ]
        .iter()
        .enumerate()
        {
            let start = commands.len() as u32 * 4;
            let write = |value: u32, register: u32, commands: &mut Vec<u32>| {
                commands.push(value);
                commands.push(register | 0xF << 16);
            };
            write(
                u32::from(width) << 16 | u32::from(height),
                regs[0],
                &mut commands,
            );
            if modern {
                write(u32::from(levels - 1) << 16, regs[1], &mut commands);
            }
            relocs.push((2, address_kind, commands.len() as u32 * 4));
            addresses += 1;
            write(address, regs[2], &mut commands);
            write(u32::from(format), regs[3], &mut commands);
            let words = commands.len() as u32 - start / 4;
            put(&mut main, item + unit * 8, start);
            put(&mut main, item + unit * 8 + 4, words);
            relocs.push((0, 2, (item + unit * 8) as u32));
        }
        main[item + 24] = format;
        main[item + 25] = levels;
        put(&mut main, item + 28, names[i]);
        relocs.push((0, 1, (item + 28) as u32));
    }
    let commands: Vec<u8> = commands.iter().flat_map(|w| w.to_le_bytes()).collect();
    let reloc: Vec<u8> = relocs
        .iter()
        .map(|&(source, kind, at)| source << 29 | kind << 25 | if kind == 1 { at } else { at / 4 })
        .flat_map(|e| e.to_le_bytes())
        .collect();

    // the sections back to back, the data on a 0x80 boundary
    let mut out = vec![0u8; len];
    let place = |out: &mut Vec<u8>, bytes: &[u8], align: usize| {
        out.resize(out.len().next_multiple_of(align), 0);
        let at = out.len() as u32;
        out.extend(bytes);
        (at, bytes.len() as u32)
    };
    let main_at = place(&mut out, &main, 1);
    let strings_at = place(&mut out, &strings, 4);
    let commands_at = place(&mut out, &commands, 4);
    let data_at = place(&mut out, &data, 0x80);
    let ext_at = (out.len() as u32, 0);
    let reloc_at = place(&mut out, &reloc, 4);
    out[..8].copy_from_slice(&[b'B', b'C', b'H', 0, compat, compat, 0x34, 0x12]);
    let mut spans = vec![main_at, strings_at, commands_at, data_at];
    if modern {
        spans.push(ext_at);
    }
    spans.push(reloc_at);
    let k = spans.len();
    for (i, (at, size)) in spans.into_iter().enumerate() {
        put(&mut out, 8 + i * 4, at);
        put(&mut out, 8 + (k + i) * 4, size);
    }
    if modern {
        // flags 1, and the address count
        out[0x40..0x42].copy_from_slice(&1u16.to_le_bytes());
        out[0x42..0x44].copy_from_slice(&addresses.to_le_bytes());
    }
    out
}
