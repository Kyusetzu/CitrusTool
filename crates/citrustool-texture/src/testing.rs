//! Synthetic files for tests: the smallest CGFX, BCLIM, BFLIM and DARC that the readers accept. Not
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

/// A GF texture `name` whose pixels count up.
pub fn gftex_bytes(
    name: &str,
    width: usize,
    height: usize,
    format: Format,
    levels: u32,
) -> Vec<u8> {
    const CODES: [(u16, Format); 14] = [
        (0x02, Format::Rgb565),
        (0x03, Format::Rgb8),
        (0x04, Format::Rgba8),
        (0x16, Format::Rgba4),
        (0x17, Format::Rgba5551),
        (0x23, Format::La8),
        (0x24, Format::Hilo8),
        (0x25, Format::L8),
        (0x26, Format::A8),
        (0x27, Format::La4),
        (0x28, Format::L4),
        (0x29, Format::A4),
        (0x2A, Format::Etc1),
        (0x2B, Format::Etc1A4),
    ];
    let code = CODES.iter().find(|c| c.1 == format).unwrap().0;
    let size = crate::pica::data_size(format, width, height, levels);
    let mut b = Vec::new();
    for v in [0x1504_1213, 1] {
        b.extend(u32::to_le_bytes(v));
    }
    b.extend(b"texture\0");
    for v in [size as u32 + 0x68, u32::MAX, size as u32, 0, 0, 0] {
        b.extend(v.to_le_bytes());
    }
    b.extend(name.as_bytes());
    b.resize(0x68, 0);
    for v in [width as u16, height as u16, code, levels as u16] {
        b.extend(v.to_le_bytes());
    }
    b.resize(0x80, 0xFF);
    b.extend((0..size).map(|k| k as u8));
    b
}

/// A CTPK of textures (source path, width, height, format, levels) whose pixels count up, laid out
/// by the packing tool's rules.
pub fn ctpk_bytes(textures: &[(&str, usize, usize, Format, u32)]) -> Vec<u8> {
    let crc = |name: &str| {
        !name.bytes().fold(!0u32, |c, b| {
            (0..8).fold(c ^ u32::from(b), |c, _| {
                (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())
            })
        })
    };
    let n = textures.len();
    let levels: usize = textures.iter().map(|t| t.4 as usize).sum();
    let names_at = 0x20 * (n + 1) + 4 * levels;
    let mut names = Vec::new();
    let mut hashes = Vec::new();
    let (mut entries, mut sizes, mut options, mut data) = (vec![], vec![], vec![], vec![]);
    for (i, (name, width, height, format, count)) in textures.iter().enumerate() {
        while data.len() % 0x80 != 0 {
            data.push(0);
        }
        let size = crate::pica::data_size(*format, *width, *height, *count);
        let code = (0..14)
            .find(|&c| Format::from_pica(c) == Some(*format))
            .unwrap();
        for v in [names_at + names.len(), size, data.len(), code as usize] {
            entries.extend((v as u32).to_le_bytes());
        }
        entries.extend((*width as u16).to_le_bytes());
        entries.extend((*height as u16).to_le_bytes());
        entries.extend([*count as u8, 2, 0, 0]);
        let at = (0x20 * (n + 1) + sizes.len()) / 4;
        entries.extend((at as u32).to_le_bytes());
        entries.extend(0u32.to_le_bytes());
        for level in 0..*count {
            let (w, h) = crate::pica::level_size(*width, *height, level);
            sizes.extend(((w * h * format.bits() / 8) as u32).to_le_bytes());
        }
        names.extend(name.bytes().chain([0]));
        hashes.push((crc(name), i as u32));
        options.extend([code as u8, *count as u8, 1, 8]);
        data.extend((0..size).map(|k| k as u8));
    }
    while names.len() % 4 != 0 {
        names.push(0);
    }
    hashes.sort_unstable();
    let hash_at = names_at + names.len();
    let start = (hash_at + 12 * n).next_multiple_of(0x80);
    let mut b = b"CTPK\x01\x00".to_vec();
    b.extend((n as u16).to_le_bytes());
    for v in [start, data.len(), hash_at, hash_at + 8 * n, 0, 0] {
        b.extend((v as u32).to_le_bytes());
    }
    b.extend(entries);
    b.extend(sizes);
    b.extend(names);
    for (crc, i) in hashes {
        b.extend(crc.to_le_bytes());
        b.extend(i.to_le_bytes());
    }
    b.extend(options);
    b.resize(start, 0);
    b.extend(data);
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

/// A 3DS BFLIM of `width`×`height` in `format` with the swizzle value `swizzle`, its stored image
/// `data` (stored at the padded size, width and height swapped for swizzle 4 and 8).
pub fn flim_with(width: u16, height: u16, format: Format, swizzle: u8, data: &[u8]) -> Vec<u8> {
    let mut b = data.to_vec();
    b.extend(b"FLIM\xff\xfe\x14\x00");
    b.extend(0x0702_0100u32.to_le_bytes());
    b.extend(((data.len() + 0x28) as u32).to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(0u16.to_le_bytes());
    b.extend(b"imag");
    b.extend(0x10u32.to_le_bytes());
    b.extend(width.to_le_bytes());
    b.extend(height.to_le_bytes());
    b.extend(0x80u16.to_le_bytes());
    b.push(format.to_clim());
    b.push(swizzle);
    b.extend((data.len() as u32).to_le_bytes());
    b
}

/// A 3DS BFLIM (see [`flim_with`]) whose stored bytes count up.
pub fn flim_bytes(width: u16, height: u16, format: Format, swizzle: u8) -> Vec<u8> {
    let pad = |v: u16| (v.max(8) as usize).next_power_of_two();
    let size = pad(width) * pad(height) * format.bits() / 8;
    let data: Vec<u8> = (0..size).map(|k| k as u8).collect();
    flim_with(width, height, format, swizzle, &data)
}

pub use citrustool_archive::testing::darc_bytes;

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

/// A material for `layout_bytes`.
#[derive(Debug, Clone)]
pub struct TestMaterial {
    pub name: &'static str,
    pub black: [u8; 4],
    pub colors: [[u8; 4]; 6],
    /// Image index, the two wrap bytes.
    pub maps: Vec<(u16, u8, u8)>,
    pub transforms: Vec<[f32; 5]>,
    /// UV set per coordinate.
    pub coordinates: Vec<u8>,
    pub stages: Vec<[u8; 12]>,
    pub alpha_test: Option<(u8, f32)>,
    pub blend: Option<[u8; 4]>,
    pub texture_only: bool,
}

impl TestMaterial {
    /// Black to white, without images.
    pub fn plain(name: &'static str) -> TestMaterial {
        TestMaterial {
            name,
            black: [0; 4],
            colors: [[255; 4]; 6],
            maps: Vec::new(),
            transforms: Vec::new(),
            coordinates: Vec::new(),
            stages: Vec::new(),
            alpha_test: None,
            blend: None,
            texture_only: false,
        }
    }

    /// One image, clamped, nearest.
    pub fn with_image(name: &'static str, image: u16) -> TestMaterial {
        let mut m = TestMaterial::plain(name);
        m.maps.push((image, 0, 0));
        m.coordinates.push(0);
        m
    }
}

/// What a test pane is.
#[derive(Debug, Clone)]
pub enum TestKind {
    Null,
    Bounding,
    Picture {
        material: u16,
        colors: [[u8; 4]; 4],
    },
    Text {
        material: u16,
        font: u16,
        string: Vec<u16>,
        size: [f32; 2],
    },
    /// Frames as (material, flip).
    Window {
        material: u16,
        frames: Vec<(u16, u8)>,
    },
}

/// A pane for `layout_bytes`, with its children.
#[derive(Debug, Clone)]
pub struct TestPane {
    pub name: &'static str,
    pub kind: TestKind,
    /// The flags byte: bit 0 visible, bit 1 alpha from its parent.
    pub flags: u8,
    pub origin: u8,
    pub alpha: u8,
    pub translate: [f32; 3],
    pub rotate: [f32; 3],
    pub scale: [f32; 2],
    pub size: [f32; 2],
    pub children: Vec<TestPane>,
}

impl TestPane {
    pub fn new(name: &'static str, kind: TestKind, size: [f32; 2]) -> TestPane {
        TestPane {
            name,
            kind,
            flags: 1,
            origin: 4,
            alpha: 255,
            translate: [0.0; 3],
            rotate: [0.0; 3],
            scale: [1.0; 2],
            size,
            children: Vec::new(),
        }
    }

    /// A white picture of material 0.
    pub fn picture(name: &'static str, size: [f32; 2]) -> TestPane {
        TestPane::new(
            name,
            TestKind::Picture {
                material: 0,
                colors: [[255; 4]; 4],
            },
            size,
        )
    }
}

fn section(out: &mut Vec<u8>, count: &mut u32, magic: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(magic);
    out.extend(((body.len() + 8) as u32).to_le_bytes());
    out.extend_from_slice(body);
    *count += 1;
}

fn name_table(names: &[&str]) -> Vec<u8> {
    let mut body = (names.len() as u32).to_le_bytes().to_vec();
    let mut text = Vec::new();
    for name in names {
        body.extend(((4 * names.len() + text.len()) as u32).to_le_bytes());
        text.extend(name.as_bytes());
        text.push(0);
    }
    body.extend(text);
    while body.len() % 4 != 0 {
        body.push(0);
    }
    body
}

fn material_bytes(m: &TestMaterial) -> Vec<u8> {
    let mut b = vec![0u8; 0x14];
    b[..m.name.len()].copy_from_slice(m.name.as_bytes());
    b.extend(m.black);
    for c in m.colors {
        b.extend(c);
    }
    let flags = m.maps.len() as u32
        | (m.transforms.len() as u32) << 2
        | (m.coordinates.len() as u32) << 4
        | (m.stages.len() as u32) << 6
        | u32::from(m.alpha_test.is_some()) << 9
        | u32::from(m.blend.is_some()) << 10
        | u32::from(m.texture_only) << 11;
    b.extend(flags.to_le_bytes());
    for &(image, s, t) in &m.maps {
        b.extend(image.to_le_bytes());
        b.extend([s, t]);
    }
    for t in &m.transforms {
        for v in t {
            b.extend(v.to_le_bytes());
        }
    }
    for &c in &m.coordinates {
        b.extend([0, c, 0, 0]);
    }
    for s in &m.stages {
        b.extend(s);
    }
    if let Some((test, reference)) = m.alpha_test {
        b.extend([test, 0, 0, 0]);
        b.extend(reference.to_le_bytes());
    }
    if let Some(blend) = m.blend {
        b.extend(blend);
    }
    b
}

fn surface_bytes(colors: &[[u8; 4]; 4], material: u16) -> Vec<u8> {
    let mut b = Vec::new();
    for c in colors {
        b.extend(c);
    }
    b.extend(material.to_le_bytes());
    b.extend([1, 0]);
    for v in [0.0f32, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0] {
        b.extend(v.to_le_bytes());
    }
    b
}

fn pane_sections(out: &mut Vec<u8>, count: &mut u32, p: &TestPane) {
    let mut body = vec![p.flags, p.origin, p.alpha, 0];
    let mut name = [0u8; 0x18];
    name[..p.name.len()].copy_from_slice(p.name.as_bytes());
    body.extend(name);
    for v in p
        .translate
        .iter()
        .chain(&p.rotate)
        .chain(&p.scale)
        .chain(&p.size)
    {
        body.extend(v.to_le_bytes());
    }
    let magic: &[u8; 4] = match &p.kind {
        TestKind::Null => b"pan1",
        TestKind::Bounding => b"bnd1",
        TestKind::Picture { material, colors } => {
            body.extend(surface_bytes(colors, *material));
            b"pic1"
        }
        TestKind::Text {
            material,
            font,
            string,
            size,
        } => {
            let bytes = (string.len() + 1) * 2;
            body.extend((bytes as u16).to_le_bytes());
            body.extend((bytes as u16).to_le_bytes());
            body.extend(material.to_le_bytes());
            body.extend(font.to_le_bytes());
            body.extend([4, 0, 0, 0]);
            body.extend(116u32.to_le_bytes());
            body.extend([255, 255, 255, 255, 255, 255, 255, 255]);
            for v in [size[0], size[1], 0.0, 0.0] {
                body.extend(v.to_le_bytes());
            }
            for u in string {
                body.extend(u.to_le_bytes());
            }
            body.extend([0, 0]);
            while body.len() % 4 != 0 {
                body.push(0);
            }
            b"txt1"
        }
        TestKind::Window { material, frames } => {
            for _ in 0..4 {
                body.extend(0f32.to_le_bytes());
            }
            body.extend([frames.len() as u8, 0, 0, 0]);
            let content = surface_bytes(&[[255; 4]; 4], *material);
            // from the section's start: 8 + 0x60 to the end of this head
            body.extend(0x68u32.to_le_bytes());
            body.extend(((0x68 + content.len()) as u32).to_le_bytes());
            let table_at = 0x68 + content.len();
            body.extend(&content);
            for i in 0..frames.len() {
                body.extend(((table_at + 4 * frames.len() + 4 * i) as u32).to_le_bytes());
            }
            for (m, flip) in frames {
                body.extend(m.to_le_bytes());
                body.extend([*flip, 0]);
            }
            b"wnd1"
        }
    };
    section(out, count, magic, &body);
    if !p.children.is_empty() {
        section(out, count, b"pas1", &[]);
        for c in &p.children {
            pane_sections(out, count, c);
        }
        section(out, count, b"pae1", &[]);
    }
}

/// A BCLYT of `root` and its children on a canvas of `size`.
pub fn layout_bytes(
    size: [f32; 2],
    images: &[&str],
    fonts: &[&str],
    materials: &[TestMaterial],
    root: &TestPane,
) -> Vec<u8> {
    let mut sections = Vec::new();
    let mut count = 0;
    let mut lyt = 1u32.to_le_bytes().to_vec();
    lyt.extend(size[0].to_le_bytes());
    lyt.extend(size[1].to_le_bytes());
    section(&mut sections, &mut count, b"lyt1", &lyt);
    if !images.is_empty() {
        section(&mut sections, &mut count, b"txl1", &name_table(images));
    }
    if !fonts.is_empty() {
        section(&mut sections, &mut count, b"fnl1", &name_table(fonts));
    }
    if !materials.is_empty() {
        let mut body = (materials.len() as u32).to_le_bytes().to_vec();
        let parts: Vec<Vec<u8>> = materials.iter().map(material_bytes).collect();
        let mut at = 12 + 4 * materials.len();
        for p in &parts {
            body.extend((at as u32).to_le_bytes());
            at += p.len();
        }
        for p in &parts {
            body.extend(p);
        }
        section(&mut sections, &mut count, b"mat1", &body);
    }
    pane_sections(&mut sections, &mut count, root);
    // something this reader does not know
    section(&mut sections, &mut count, b"usd1", &[1, 2, 3, 4]);
    let total = 0x14 + sections.len();
    let mut b = b"CLYT\xff\xfe\x14\x00".to_vec();
    b.extend(0x0202_0000u32.to_le_bytes());
    b.extend((total as u32).to_le_bytes());
    b.extend(count.to_le_bytes());
    b.extend(sections);
    b
}

/// One curve for `anim_bytes`: map index, target, curve type (1 or 2), keys (frame, value, slope).
pub type TestCurve = (u8, u8, u8, Vec<(f32, f32, f32)>);

/// What `anim_bytes` animates: name, whether a material, tags of curves.
pub type TestContent<'a> = (&'a str, bool, Vec<(&'a [u8; 4], Vec<TestCurve>)>);

/// A BCLAN.
pub fn anim_bytes(frames: u16, looped: bool, images: &[&str], contents: &[TestContent]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend(frames.to_le_bytes());
    body.extend([u8::from(looped), 0]);
    body.extend((images.len() as u16).to_le_bytes());
    body.extend((contents.len() as u16).to_le_bytes());
    let mut names = Vec::new();
    let mut text = Vec::new();
    for name in images {
        names.extend(((4 * images.len() + text.len()) as u32).to_le_bytes());
        text.extend(name.as_bytes());
        text.push(0);
    }
    while text.len() % 4 != 0 {
        text.push(0);
    }
    // from the section's start
    let table = 8 + 12 + names.len() + text.len();
    body.extend((table as u32).to_le_bytes());
    body.extend(&names);
    body.extend(&text);
    let mut parts = Vec::new();
    for (name, material, tags) in contents {
        let mut c = vec![0u8; 0x14];
        c[..name.len()].copy_from_slice(name.as_bytes());
        c.extend([tags.len() as u8, u8::from(*material), 0, 0]);
        let mut tag_parts: Vec<Vec<u8>> = Vec::new();
        for (magic, curves) in tags {
            let mut t = magic.to_vec();
            t.extend([curves.len() as u8, 0, 0, 0]);
            let mut curve_parts: Vec<Vec<u8>> = Vec::new();
            for (index, target, kind, keys) in curves {
                let mut k = vec![*index, *target, *kind, 0];
                k.extend((keys.len() as u16).to_le_bytes());
                k.extend([0, 0]);
                k.extend(12u32.to_le_bytes());
                for (frame, value, slope) in keys {
                    k.extend(frame.to_le_bytes());
                    if *kind == 1 {
                        k.extend((*value as u16).to_le_bytes());
                        k.extend([0, 0]);
                    } else {
                        k.extend(value.to_le_bytes());
                        k.extend(slope.to_le_bytes());
                    }
                }
                curve_parts.push(k);
            }
            let mut at = 8 + 4 * curve_parts.len();
            for k in &curve_parts {
                t.extend((at as u32).to_le_bytes());
                at += k.len();
            }
            for k in &curve_parts {
                t.extend(k);
            }
            tag_parts.push(t);
        }
        let mut at = 0x18 + 4 * tag_parts.len();
        for t in &tag_parts {
            c.extend((at as u32).to_le_bytes());
            at += t.len();
        }
        for t in &tag_parts {
            c.extend(t);
        }
        parts.push(c);
    }
    let mut at = table + 4 * parts.len();
    for p in &parts {
        body.extend((at as u32).to_le_bytes());
        at += p.len();
    }
    for p in &parts {
        body.extend(p);
    }
    let mut sections = Vec::new();
    let mut count = 0;
    section(&mut sections, &mut count, b"pat1", &[0; 8]);
    section(&mut sections, &mut count, b"pai1", &body);
    let total = 0x14 + sections.len();
    let mut b = b"CLAN\xff\xfe\x14\x00".to_vec();
    b.extend(0x0202_0000u32.to_le_bytes());
    b.extend((total as u32).to_le_bytes());
    b.extend(count.to_le_bytes());
    b.extend(sections);
    b
}

/// A BCFNT of A8 cells of 7×7 in one sheet of 16×16, 2 columns × 2 rows. Characters from `first` go
/// to glyphs 0 to 3. Each cell is full; the advance is 8.
pub fn font_bytes(first: u16) -> Vec<u8> {
    font_bytes_of(first, 4)
}

/// `font_bytes` with `count` of its four glyphs in use.
pub fn font_bytes_of(first: u16, count: u16) -> Vec<u8> {
    let mut b = b"CFNT\xff\xfe\x14\x00".to_vec();
    b.extend(0x0300_0000u32.to_le_bytes());
    b.extend(0u32.to_le_bytes());
    b.extend(4u32.to_le_bytes());
    let finf = b.len();
    let tglp = finf + 0x20;
    let sheet_at = tglp + 0x20;
    let sheet = pica::data_size(Format::A8, 16, 16, 1);
    let cwdh = sheet_at + sheet;
    let cmap = cwdh + 0x10 + (3 * usize::from(count)).next_multiple_of(4);
    b.extend(b"FINF");
    b.extend(0x20u32.to_le_bytes());
    b.extend([1, 10]);
    b.extend(0u16.to_le_bytes());
    b.extend([0, 7, 8, 1]);
    b.extend(((tglp + 8) as u32).to_le_bytes());
    b.extend(((cwdh + 8) as u32).to_le_bytes());
    b.extend(((cmap + 8) as u32).to_le_bytes());
    b.extend([7, 7, 6, 0]);
    b.extend(b"TGLP");
    b.extend(0u32.to_le_bytes());
    b.extend([7, 7, 6, 7]);
    b.extend((sheet as u32).to_le_bytes());
    b.extend(1u16.to_le_bytes());
    let a8 = (0..14)
        .find(|&v| Format::from_pica(v) == Some(Format::A8))
        .unwrap_or(0) as u16;
    b.extend(a8.to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend((sheet_at as u32).to_le_bytes());
    b.extend(vec![255u8; sheet]);
    b.extend(b"CWDH");
    b.extend(0u32.to_le_bytes());
    b.extend(0u16.to_le_bytes());
    b.extend((count - 1).to_le_bytes());
    b.extend(0u32.to_le_bytes());
    for _ in 0..count {
        b.extend([0, 7, 8]);
    }
    b.resize(cmap, 0);
    b.extend(b"CMAP");
    b.extend(0u32.to_le_bytes());
    b.extend(first.to_le_bytes());
    b.extend((first + count - 1).to_le_bytes());
    b.extend(0u16.to_le_bytes());
    b.extend(0u16.to_le_bytes());
    b.extend(0u32.to_le_bytes());
    b.extend(0u16.to_le_bytes());
    // the header's file size, as real fonts state it
    let n = b.len() as u32;
    b[12..16].copy_from_slice(&n.to_le_bytes());
    b
}

/// `font` (of [`font_bytes`]) as a BCFNA: its sheets packed one by one, behind a block of parts.
pub fn archive_font_bytes(font: &[u8]) -> Vec<u8> {
    let word = |at: usize| u32::from_le_bytes(font[at..at + 4].try_into().unwrap()) as usize;
    let (size, count) = (word(0x40), usize::from(font[0x44]));
    let (sheets, rest) = (word(0x50), word(0x50) + size * count);
    const GLGR: usize = 0x18;
    let mut b = b"CFNA".to_vec();
    b.extend_from_slice(&font[4..0x10]);
    b.extend((word(0x10) as u32 + 1).to_le_bytes());
    b.extend(b"GLGR");
    b.extend((GLGR as u32).to_le_bytes());
    b.resize(0x14 + GLGR, 0);
    b.extend_from_slice(&font[0x14..0x54]);
    for sheet in font[sheets..rest].chunks_exact(size) {
        let packed = huffman_bytes(sheet);
        b.extend((packed.len() as u32).to_le_bytes());
        b.extend(packed);
    }
    let end = b.len();
    b.extend_from_slice(&font[rest..]);
    let mut put = |at: usize, v: usize| b[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
    let (finf, tglp) = (0x14 + GLGR, 0x34 + GLGR);
    put(finf + 0x10, tglp + 8);
    for (mut from, mut to, next_at) in [(0x28, finf + 0x14, 4), (0x2C, finf + 0x18, 8)] {
        while word(from) != 0 {
            let (block, new) = (word(from), word(from) - rest + end);
            put(to, new);
            (from, to) = (block + next_at, new + next_at);
        }
    }
    put(tglp + 4, end - tglp);
    put(tglp + 0x1C, tglp + 0x20);
    b[tglp + 0x13] |= 0x80;
    let n = b.len() as u32;
    b[12..16].copy_from_slice(&n.to_le_bytes());
    b
}

/// `data` in the Huffman form of a BCFNA's sheets, with a tree that has a leaf at each step.
pub fn huffman_bytes(data: &[u8]) -> Vec<u8> {
    let mut symbols: Vec<u8> = data.to_vec();
    symbols.sort_unstable();
    symbols.dedup();
    while symbols.len() < 2 {
        symbols.push(symbols.first().map_or(0, |s| !s));
    }
    let last = symbols.len() - 1;
    let mut out = (0x28 | (data.len() as u32) << 8).to_le_bytes().to_vec();
    let mut tree = vec![0, if last == 1 { 0xC0 } else { 0x80 }];
    for (i, s) in symbols[..last].iter().enumerate() {
        let next = match i + 1 {
            i if i == last => symbols[last],
            i if i + 1 == last => 0xC0,
            _ => 0x80,
        };
        tree.extend([*s, next]);
    }
    tree.resize(tree.len().next_multiple_of(4), 0);
    tree[0] = (tree.len() / 2 - 1) as u8;
    out.extend(tree);
    let mut bits = Vec::new();
    for b in data {
        let i = symbols.iter().position(|s| s == b).unwrap_or(last);
        bits.extend(std::iter::repeat_n(true, i));
        if i < last {
            bits.push(false);
        }
    }
    for chunk in bits.chunks(32) {
        let word = chunk
            .iter()
            .enumerate()
            .fold(0u32, |w, (i, b)| w | u32::from(*b) << (31 - i));
        out.extend(word.to_le_bytes());
    }
    out
}

/// An SMDH with empty names and black icons.
pub fn smdh_bytes() -> Vec<u8> {
    let mut b = vec![0u8; crate::smdh::LEN];
    b[..4].copy_from_slice(b"SMDH");
    b
}

/// A CBMD of `parts` (index, bytes) and `sound`, the parts tightly packed.
pub fn cbmd_bytes(parts: &[(usize, Vec<u8>)], sound: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8; 0x88];
    b[..4].copy_from_slice(b"CBMD");
    for (index, bytes) in parts {
        let at = b.len() as u32;
        b[8 + 4 * index..12 + 4 * index].copy_from_slice(&at.to_le_bytes());
        b.extend_from_slice(bytes);
    }
    b.resize(b.len().next_multiple_of(0x20), 0);
    let at = b.len() as u32;
    b[0x84..0x88].copy_from_slice(&at.to_le_bytes());
    b.extend_from_slice(sound);
    b
}

/// A PTCL: one set "smoke" of two emitters sharing an 8×8 LA8 image, one set "fire" with an 8×8 LA4.
pub fn ptcl_bytes() -> Vec<u8> {
    let la8 = pica::data_size(Format::La8, 8, 8, 1);
    let la4 = pica::data_size(Format::La4, 8, 8, 1);
    let number = |f: Format| {
        (0..14)
            .find(|&v| Format::from_pica(v) == Some(f))
            .unwrap_or(0)
    };
    let emitters: [(&str, u32, usize, usize); 3] = [
        ("a", number(Format::La8), la8, 0),
        ("b", number(Format::La8), la8, 0),
        ("c", number(Format::La4), la4, la8),
    ];
    let sets = 2;
    let list = 0x1C + 0x1C * sets;
    let first = list + 8 * 3;
    let size = 4 * 125;
    let images = first + size * 3;
    let names_at = images + la8 + la4;
    let name_table = b"smoke\0fire\0a\0b\0c\0";
    let mut b = vec![0u8; names_at];
    b[..4].copy_from_slice(b"SPBD");
    put_u32(&mut b, 4, 11);
    put_u32(&mut b, 8, sets as u32);
    put_u32(&mut b, 0x10, names_at as u32);
    put_u32(&mut b, 0x14, images as u32);
    put_u32(&mut b, 0x18, (la8 + la4) as u32);
    for (s, (name, count, from)) in [(0u32, 2u32, 0usize), (6, 1, 2)].iter().enumerate() {
        let at = 0x1C + 0x1C * s;
        put_u32(&mut b, at, 0x10000);
        put_u32(&mut b, at + 8, *name);
        put_u32(&mut b, at + 0x10, *count);
        put_u32(&mut b, at + 0x14, (list + 8 * from) as u32);
    }
    for (i, (name, format, bytes, from)) in emitters.iter().enumerate() {
        put_u32(&mut b, list + 8 * i, (first + size * i) as u32);
        let e = first + size * i;
        put_u32(&mut b, e + 0xC, 11 + 2 * name.len() as u32 * i as u32);
        put_u32(&mut b, e + 0x14, 0x0008_0008);
        put_u32(&mut b, e + 0x18, *format);
        put_u32(&mut b, e + 0x20, *bytes as u32);
        put_u32(&mut b, e + 0x24, *from as u32);
    }
    for (i, v) in b[images..names_at].iter_mut().enumerate() {
        *v = i as u8;
    }
    b.extend_from_slice(name_table);
    b
}
