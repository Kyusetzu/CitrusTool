//! A CGFX file built in code, so that tests need no game data: a skeleton of two bones, three
//! meshes (rigid with an interleaved buffer, smooth with two sub-meshes and a constant colour, and a
//! plain fan), a material with combiners, a map and a light table, and a texture.

use std::collections::BTreeMap;

/// Bytes with self-relative links.
#[derive(Default)]
struct File {
    b: Vec<u8>,
}

impl File {
    /// The blocks' and the file's sizes, with an empty image block to end on.
    fn finished(mut self) -> Vec<u8> {
        while self.b.len() % 16 != 0 {
            self.b.push(0);
        }
        self.u32(0x14 + 4, (self.b.len() - 0x14) as u32);
        self.b.extend_from_slice(b"IMAG");
        self.b.extend_from_slice(&8u32.to_le_bytes());
        self.u32(0xC, self.b.len() as u32);
        self.b
    }

    fn alloc(&mut self, n: usize) -> usize {
        while self.b.len() % 4 != 0 {
            self.b.push(0);
        }
        let at = self.b.len();
        self.b.resize(at + n, 0);
        at
    }

    fn u32(&mut self, at: usize, v: u32) {
        self.b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    fn f32(&mut self, at: usize, v: f32) {
        self.u32(at, v.to_bits());
    }

    fn floats(&mut self, at: usize, v: &[f32]) {
        for (i, x) in v.iter().enumerate() {
            self.f32(at + 4 * i, *x);
        }
    }

    fn link(&mut self, at: usize, target: usize) {
        self.u32(at, (target as i64 - at as i64) as u32);
    }

    fn bytes(&mut self, data: &[u8]) -> usize {
        let at = self.alloc(data.len());
        self.b[at..at + data.len()].copy_from_slice(data);
        at
    }

    fn text(&mut self, s: &str) -> usize {
        let at = self.bytes(s.as_bytes());
        self.b.push(0);
        at
    }

    /// A list at `at`: a count, then a link to pointers to `items`.
    fn list(&mut self, at: usize, items: &[usize]) {
        let list = self.alloc(4 * items.len());
        for (i, item) in items.iter().enumerate() {
            self.link(list + 4 * i, *item);
        }
        self.u32(at, items.len() as u32);
        if !items.is_empty() {
            self.link(at + 4, list);
        }
    }

    /// A dictionary at `at`.
    fn dict(&mut self, at: usize, entries: &[(&str, usize)]) {
        let names: Vec<usize> = entries.iter().map(|(n, _)| self.text(n)).collect();
        let d = self.alloc(0x1C + 16 * entries.len());
        self.b[d..d + 4].copy_from_slice(b"DICT");
        self.u32(d + 4, (0x1C + 16 * entries.len()) as u32);
        self.u32(d + 8, entries.len() as u32);
        for (i, (_, target)) in entries.iter().enumerate() {
            let node = d + 0x1C + 16 * i;
            self.link(node + 8, names[i]);
            self.link(node + 12, *target);
        }
        self.u32(at, entries.len() as u32);
        if !entries.is_empty() {
            self.link(at + 4, d);
        }
    }

    /// A record with the common header: type, magic, name.
    fn record(&mut self, size: usize, kind: u32, magic: &[u8; 4], name: &str) -> usize {
        let text = self.text(name);
        let at = self.alloc(size);
        self.u32(at, kind);
        self.b[at + 4..at + 8].copy_from_slice(magic);
        self.link(at + 12, text);
        at
    }

    fn bone(&mut self, name: &str, index: i32, parent: i32, translation: [f32; 3]) -> usize {
        let text = self.text(name);
        let at = self.alloc(0xE0);
        self.link(at, text);
        self.u32(at + 8, index as u32);
        self.u32(at + 0xC, parent as u32);
        self.floats(at + 0x20, &[1.0, 1.0, 1.0]);
        self.floats(at + 0x38, &translation);
        // the inverse of a bone that only moves
        self.floats(
            at + 0xA4,
            &[
                1.0,
                0.0,
                0.0,
                -translation[0],
                0.0,
                1.0,
                0.0,
                -translation[1],
                0.0,
                0.0,
                1.0,
                -translation[2],
            ],
        );
        at
    }

    /// An attribute of an interleaved buffer.
    fn attribute(
        &mut self,
        name: u32,
        format: u32,
        elements: u32,
        scale: f32,
        offset: u32,
    ) -> usize {
        let at = self.alloc(0x34);
        self.u32(at, 0x4000_0001);
        self.u32(at + 4, name);
        self.u32(at + 0x24, format);
        self.u32(at + 0x28, elements);
        self.f32(at + 0x2C, scale);
        self.u32(at + 0x30, offset);
        at
    }

    fn interleaved(&mut self, stride: u32, raw: &[u8], attributes: &[usize]) -> usize {
        let data = self.bytes(raw);
        let at = self.alloc(0x30);
        self.u32(at, 0x4000_0002);
        self.u32(at + 4, 21);
        self.u32(at + 8, 2);
        self.u32(at + 0x14, raw.len() as u32);
        self.link(at + 0x18, data);
        self.u32(at + 0x24, stride);
        self.list(at + 0x28, attributes);
        at
    }

    fn fixed(&mut self, name: u32, values: &[f32]) -> usize {
        let list = self.alloc(4 * values.len());
        self.floats(list, values);
        let at = self.alloc(0x20);
        self.u32(at, 0x8000_0000);
        self.u32(at + 4, name);
        self.u32(at + 8, 1);
        self.u32(at + 0xC, 0x1406);
        self.u32(at + 0x10, values.len() as u32);
        self.f32(at + 0x14, 1.0);
        self.u32(at + 0x18, values.len() as u32);
        self.link(at + 0x1C, list);
        at
    }

    /// A sub-mesh with its bones, skinning and one face of `indices` (16 bits when `wide`).
    fn sub_mesh(
        &mut self,
        palette: &[i32],
        skinning: u32,
        mode: u8,
        indices: &[u16],
        wide: bool,
    ) -> usize {
        let raw: Vec<u8> = if wide {
            indices.iter().flat_map(|i| i.to_le_bytes()).collect()
        } else {
            indices.iter().map(|&i| i as u8).collect()
        };
        let data = self.bytes(&raw);
        let d = self.alloc(44);
        self.u32(d, if wide { 0x1403 } else { 0x1401 });
        self.b[d + 4] = mode;
        self.u32(d + 8, raw.len() as u32);
        self.link(d + 12, data);
        let face = self.alloc(24);
        self.list(face, &[d]);
        let bones = self.alloc(4 * palette.len());
        for (i, b) in palette.iter().enumerate() {
            self.u32(bones + 4 * i, *b as u32);
        }
        let at = self.alloc(20);
        self.u32(at, palette.len() as u32);
        if !palette.is_empty() {
            self.link(at + 4, bones);
        }
        self.u32(at + 8, skinning);
        self.list(at + 0xC, &[face]);
        at
    }

    fn shape(&mut self, offset: [f32; 3], subs: &[usize], buffers: &[usize]) -> usize {
        let at = self.record(0x44, 0x1000_0001, b"SOBJ", "");
        self.floats(at + 0x20, &offset);
        self.list(at + 0x2C, subs);
        self.list(at + 0x38, buffers);
        at
    }

    fn mesh(&mut self, name: &str, shape: u32, material: u32, visible: u8, priority: u8) -> usize {
        let text = self.text(name);
        let at = self.record(0x80, 0x0100_0000, b"SOBJ", "");
        self.u32(at + 0x18, shape);
        self.u32(at + 0x1C, material);
        self.b[at + 0x24] = visible;
        self.b[at + 0x25] = priority;
        self.link(at + 0x70, text);
        at
    }

    fn material(&mut self) -> usize {
        // a fragment shader: its light tables, and two stages
        let sampler = self.text("Lut_set");
        let table = self.text("glow");
        let reference = self.alloc(16);
        self.u32(reference, 0x4000_0000);
        self.link(reference + 4, sampler);
        self.link(reference + 8, table);
        let entry = self.alloc(12);
        self.u32(entry, 2);
        self.u32(entry + 4, 1);
        self.link(entry + 8, reference);
        let tables = self.alloc(24);
        self.link(tables + 12, entry);
        let shader = self.alloc(0xF4);
        self.u32(shader + 0x10, 2); // distribution 0 on
        self.u32(shader + 0x1C, 1); // bump on unit 1
        self.u32(shader + 0x20, 1);
        self.link(shader + 0x28, tables);
        for s in 0..6usize {
            let env = shader + 0x2C + 28 * s;
            let first = [0xC0u32, 0xC8, 0xD0, 0xD8, 0xF0, 0xF8][s];
            let (source, combine, scale) = if s == 0 {
                (0xE3u32 | 3 << 16, 1u32, 1u32)
            } else {
                (0x0FFF | 0x0FFF << 16, 0, 0)
            };
            self.u32(env, 0); // constant 0
            self.u32(env + 4, source);
            self.u32(env + 8, 0x804F_0000 | first);
            self.u32(env + 12, 0); // operands
            self.u32(env + 16, combine);
            self.u32(env + 20, 0xFF00_0000);
            self.u32(env + 24, scale);
        }
        // the alpha test: greater than 0x20
        self.u32(shader + 0xD4, 1 | 6 << 4 | 0x20 << 8);
        self.u32(shader + 0xD8, 0x000F_0104);
        // the map: a reference to the texture, mirrored in U and clamped in V
        let name = self.text("skin");
        let texture = self.record(0x20, 0x2000_0004, b"TXOB", "skin");
        self.link(texture + 0x18, name);
        let mapper = self.alloc(0x4C);
        self.u32(mapper, 0x8000_0000);
        self.link(mapper + 8, texture);
        self.u32(mapper + 0x10, 2 | 3 << 12); // linear magnification, mirror U, clamp V
        self.u32(mapper + 0x14, 0x000F_0083);
        let at = self.record(0x2C0, 0x0800_0000, b"MTOB", "");
        self.u32(at + 0x18, 1 | 1 << 2); // fragment and hemisphere lighting
        self.u32(at + 0x20, 1);
        self.floats(at + 0x44, &[0.5, 0.25, 0.75, 1.0]); // diffuse
        self.floats(at + 0x74, &[0.0, 1.0, 0.0, 1.0]); // constant 0
        self.u32(at + 0x108, 3); // never culled
        self.u32(at + 0x118, 3); // depth test and write
        self.u32(at + 0x12C, 1); // blending
        self.u32(at + 0x140, 0xE40100);
        self.u32(at + 0x144, 0x803F_0100);
        self.u32(at + 0x148, 6 << 16 | 7 << 20); // source alpha, one minus source alpha
        // the first coordinate: UV set 0, scaled by two
        self.floats(at + 0x17C, &[2.0, 1.0]);
        self.floats(
            at + 0x194,
            &[2.0, 0.0, 0.0, 0.25, 0.0, 1.0, 0.0, 0.5, 0.0, 0.0, 1.0, 0.0],
        );
        self.link(at + 0x274, mapper);
        self.link(at + 0x288, shader);
        at
    }

    fn lut_set(&mut self) -> usize {
        // a load command: the first value, its header, 255 values, one word of padding
        let mut words = vec![0xFFFu32, 0x0FF0_01C8 | 0x000F_0000];
        words.extend((1..256u32).map(|i| i * 4095 / 255));
        words.push(0);
        let raw: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let data = self.bytes(&raw);
        let t = self.alloc(0x14);
        self.u32(t, 0x8000_0000);
        self.u32(t + 8, 1);
        self.u32(t + 0xC, raw.len() as u32);
        self.link(t + 0x10, data);
        let at = self.record(0x20, 0x0400_0000, b"LUTS", "Lut_set");
        self.dict(at + 0x18, &[("glow", t)]);
        at
    }

    fn texture(&mut self, width: u32, height: u32) -> usize {
        let pixels = vec![0x80u8; (width * height * 4) as usize];
        let data = self.bytes(&pixels);
        let image = self.alloc(0x14);
        self.u32(image + 8, pixels.len() as u32);
        self.link(image + 12, data);
        let at = self.record(0x40, 0x2000_0011, b"TXOB", "skin");
        self.u32(at + 0x18, height);
        self.u32(at + 0x1C, width);
        self.u32(at + 0x28, 1);
        self.u32(at + 0x34, 0);
        self.link(at + 0x38, image);
        at
    }
}

fn floats(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// A CGFX file holding one model "thing" with the meshes the module's comment lists.
pub fn cgfx_model() -> Vec<u8> {
    model_file().finished()
}

fn model_file() -> File {
    let mut f = File::default();
    f.b.extend_from_slice(b"CGFX\xff\xfe\x14\x00");
    f.b.resize(0x14, 0);
    f.b.extend_from_slice(b"DATA");
    f.b.resize(0x14 + 8 + 128, 0);
    let data = 0x14;

    // rigid: positions in the arm bone's space
    let mut raw = Vec::new();
    for (p, uv) in [
        ([0.0, 0.0, 0.0f32], [0.0, 0.0f32]),
        ([1.0, 0.0, 0.0], [1.0, 0.0]),
        ([0.0, 1.0, 0.0], [0.0, 1.0]),
    ] {
        raw.extend(floats(&p));
        raw.extend_from_slice(&[0, 0, 100, 0]); // normal, by 0.01, padded
        raw.extend(floats(&uv));
        raw.extend_from_slice(&[0, 0, 0, 0]); // bone index, padded
    }
    let a = [
        f.attribute(0, 0x1406, 3, 1.0, 0),
        f.attribute(1, 0x1400, 3, 0.01, 12),
        f.attribute(4, 0x1406, 2, 1.0, 16),
        f.attribute(7, 0x1401, 1, 1.0, 24),
    ];
    let buffer = f.interleaved(28, &raw, &a);
    let sub = f.sub_mesh(&[1], 1, 0, &[0, 1, 2], false);
    let rigid = f.shape([0.0, 0.0, 0.0], &[sub], &[buffer]);

    // smooth: short positions by 0.5, two sub-meshes that share vertex 0, a constant colour
    let mut raw = Vec::new();
    for (p, bones, weights) in [
        ([0i16, 0, 0], [0u8, 1], [50u8, 50]),
        ([2, 0, 0], [0, 1], [100, 0]),
        ([2, 2, 0], [0, 1], [100, 0]),
        ([0, 2, 0], [0, 1], [0, 100]),
    ] {
        for v in p {
            raw.extend_from_slice(&v.to_le_bytes());
        }
        raw.extend_from_slice(&bones);
        raw.extend_from_slice(&weights);
    }
    let a = [
        f.attribute(0, 0x1402, 3, 0.5, 0),
        f.attribute(7, 0x1401, 2, 1.0, 6),
        f.attribute(8, 0x1401, 2, 0.01, 8),
    ];
    let buffer = f.interleaved(10, &raw, &a);
    let color = f.fixed(3, &[0.25, 0.5, 0.75, 1.0]);
    // a strip: 0 1 2 3 gives (0 1 2) and (2 1 3)
    let first = f.sub_mesh(&[0, 1], 2, 1, &[0, 1, 2, 3], true);
    let second = f.sub_mesh(&[1, 0], 2, 0, &[0, 3, 2], true);
    let smooth = f.shape([0.0, 0.0, 1.0], &[first, second], &[buffer, color]);

    // a fan, no skin: byte positions
    let raw: Vec<u8> = [[0i8, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0]]
        .iter()
        .flatten()
        .map(|&v| v as u8)
        .collect();
    let a = [f.attribute(0, 0x1400, 3, 1.0, 0)];
    let buffer = f.interleaved(3, &raw, &a);
    let sub = f.sub_mesh(&[], 0, 2, &[0, 1, 2, 3], false);
    let plain = f.shape([0.0, 0.0, 0.0], &[sub], &[buffer]);

    let meshes = [
        f.mesh("arm", 0, 0, 1, 2),
        f.mesh("body", 1, 0, 1, 0),
        f.mesh("extra", 2, 0, 0, 1),
    ];
    let material = f.material();

    let root = f.bone("root", 0, -1, [0.0, 0.0, 0.0]);
    let arm = f.bone("arm", 1, 0, [0.0, 2.0, 0.0]);
    // uniform scale and drawn; it faces the screen
    f.u32(arm + 4, 0x50);
    f.u32(arm + 0xD4, 3);
    let skeleton = f.record(0x2C, 0x0200_0000, b"SOBJ", "");
    f.dict(skeleton + 0x18, &[("root", root), ("arm", arm)]);
    f.link(skeleton + 0x20, root);

    let model = f.record(0xE4, 0x4000_0092, b"CMDL", "thing");
    f.list(model + 0xB4, &meshes);
    f.dict(model + 0xBC, &[("skin_material", material)]);
    f.list(model + 0xC4, &[rigid, smooth, plain]);
    f.link(model + 0xE0, skeleton);

    let particles = f.record(0xE4, 0x4000_0112, b"CMDL", "sparks");

    let set = f.lut_set();
    let texture = f.texture(8, 8);
    f.dict(data + 8, &[("thing", model), ("sparks", particles)]);
    f.dict(data + 8 + 8, &[("skin", texture)]);
    f.dict(data + 8 + 16, &[("Lut_set", set)]);
    f
}

/// The CGFX twin of `citrustool_h3d::testing::bch_triangle`: one plain triangle "tri" with the
/// material "flat" (stage 0 takes texture "tex", the others hand it on; never culled, depth
/// test and write, no blending, no lighting) and the 8×8 RGBA8 texture "tex" of `pixels`.
pub fn cgfx_triangle(pixels: &[u8]) -> Vec<u8> {
    triangle(pixels, false)
}

/// [`cgfx_triangle`] smoothly skinned to two bones, root and arm (moved by (0, 2, 0)): the twin
/// of `citrustool_h3d::testing::bch_skinned_triangle`.
pub fn cgfx_skinned_triangle(pixels: &[u8]) -> Vec<u8> {
    triangle(pixels, true)
}

fn triangle(pixels: &[u8], skinned: bool) -> Vec<u8> {
    let mut f = File::default();
    f.b.extend_from_slice(b"CGFX\xff\xfe\x14\x00");
    f.b.resize(0x14, 0);
    f.b.extend_from_slice(b"DATA");
    f.b.resize(0x14 + 8 + 128, 0);
    let mut raw = Vec::new();
    let skin = [[50u8, 50], [100, 0], [0, 100]];
    for (i, v) in [
        [0.0, 0.0, 0.0, 0.0, 0.0f32],
        [2.0, 0.0, 0.0, 1.0, 0.0],
        [0.0, 2.0, 0.0, 0.0, 1.0],
    ]
    .iter()
    .enumerate()
    {
        raw.extend(floats(v));
        if skinned {
            raw.extend([0, 1]);
            raw.extend(skin[i]);
        }
    }
    let mut a = vec![
        f.attribute(0, 0x1406, 3, 1.0, 0),
        f.attribute(4, 0x1406, 2, 1.0, 12),
    ];
    if skinned {
        a.push(f.attribute(7, 0x1401, 2, 1.0, 20));
        a.push(f.attribute(8, 0x1401, 2, 0.01, 22));
    }
    let buffer = f.interleaved(if skinned { 24 } else { 20 }, &raw, &a);
    let (palette, skinning) = if skinned {
        (&[0, 1][..], 2)
    } else {
        (&[][..], 0)
    };
    let sub = f.sub_mesh(palette, skinning, 0, &[0, 1, 2], false);
    let shape = f.shape([0.0, 0.0, 0.0], &[sub], &[buffer]);
    let mesh = f.mesh("tri", 0, 0, 1, 0);
    // the fragment stages: no light tables, no bump
    let shader = f.alloc(0xF4);
    f.u32(shader + 0x1C, u32::MAX);
    for s in 0..6usize {
        let env = shader + 0x2C + 28 * s;
        let first = [0xC0u32, 0xC8, 0xD0, 0xD8, 0xF0, 0xF8][s];
        let source = if s == 0 {
            0x0003 | 0x0003 << 16
        } else {
            0x0FFF_0FFF
        };
        f.u32(env + 4, source);
        f.u32(env + 8, 0x804F_0000 | first);
    }
    f.u32(shader + 0xD8, 0x000F_0104);
    let name = f.text("tex");
    let texture = f.record(0x20, 0x2000_0004, b"TXOB", "tex");
    f.link(texture + 0x18, name);
    let mapper = f.alloc(0x4C);
    f.u32(mapper, 0x8000_0000);
    f.link(mapper + 8, texture);
    f.u32(mapper + 0x10, 2 | 4);
    f.u32(mapper + 0x14, 0x000F_0083);
    let material = f.record(0x2C0, 0x0800_0000, b"MTOB", "");
    // emission, ambient, diffuse as the BCH twin's bytes
    f.floats(material + 0x24, &[0.0, 0.0, 0.0, 1.0]);
    f.floats(material + 0x34, &[0.2, 0.2, 0.2, 1.0]);
    f.floats(material + 0x44, &[1.0, 1.0, 1.0, 1.0]);
    f.u32(material + 0x108, 3); // never culled
    f.u32(material + 0x118, 3); // depth test and write
    f.u32(material + 0x140, 0x0101_0000);
    f.u32(material + 0x144, 0x000F_0101);
    f.floats(material + 0x17C, &[1.0, 1.0]);
    f.floats(
        material + 0x194,
        &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
    );
    f.link(material + 0x274, mapper);
    f.link(material + 0x288, shader);
    let kind = if skinned { 0x4000_0092 } else { 0x4000_0012 };
    let model = f.record(0xE4, kind, b"CMDL", "tri");
    f.list(model + 0xB4, &[mesh]);
    f.dict(model + 0xBC, &[("flat", material)]);
    f.list(model + 0xC4, &[shape]);
    if skinned {
        let root = f.bone("root", 0, -1, [0.0, 0.0, 0.0]);
        let arm = f.bone("arm", 1, 0, [0.0, 2.0, 0.0]);
        let skeleton = f.record(0x2C, 0x0200_0000, b"SOBJ", "");
        f.dict(skeleton + 0x18, &[("root", root), ("arm", arm)]);
        f.link(skeleton + 0x20, root);
        f.link(model + 0xE0, skeleton);
    }
    let data = f.bytes(pixels);
    let image = f.alloc(0x14);
    f.u32(image + 8, pixels.len() as u32);
    f.link(image + 12, data);
    let tex = f.record(0x40, 0x2000_0011, b"TXOB", "tex");
    f.u32(tex + 0x18, 8);
    f.u32(tex + 0x1C, 8);
    f.u32(tex + 0x28, 1);
    f.u32(tex + 0x34, 0);
    f.link(tex + 0x38, image);
    f.dict(0x14 + 8, &[("tri", model)]);
    f.dict(0x14 + 8 + 8, &[("tex", tex)]);
    f.finished()
}

/// A file whose model lists one shape's big sub-mesh many times over: small on disk, huge unpacked.
pub fn cgfx_aliased(lists: usize, indices: usize) -> Vec<u8> {
    let mut f = File::default();
    f.b.extend_from_slice(b"CGFX\xff\xfe\x14\x00");
    f.b.resize(0x14, 0);
    f.b.extend_from_slice(b"DATA");
    f.b.resize(0x14 + 8 + 128, 0);
    let raw = floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let a = [f.attribute(0, 0x1406, 3, 1.0, 0)];
    let buffer = f.interleaved(12, &raw, &a);
    let list: Vec<u16> = (0..indices).map(|i| (i % 3) as u16).collect();
    let sub = f.sub_mesh(&[], 0, 0, &list, true);
    let subs = vec![sub; lists];
    let shape = f.shape([0.0, 0.0, 0.0], &subs, &[buffer]);
    let mesh = f.mesh("big", 0, 0, 1, 0);
    let material = f.material();
    let model = f.record(0xE4, 0x4000_0012, b"CMDL", "big");
    f.list(model + 0xB4, &[mesh]);
    f.dict(model + 0xBC, &[("m", material)]);
    f.list(model + 0xC4, &[shape]);
    f.dict(0x14 + 8, &[("big", model)]);
    f.b
}

/// A file whose one shape has a sub-mesh without bones and then one with them.
pub fn cgfx_half_skinned() -> Vec<u8> {
    let mut f = File::default();
    f.b.extend_from_slice(b"CGFX\xff\xfe\x14\x00");
    f.b.resize(0x14, 0);
    f.b.extend_from_slice(b"DATA");
    f.b.resize(0x14 + 8 + 128, 0);
    let raw = floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0]);
    let a = [f.attribute(0, 0x1406, 3, 1.0, 0)];
    let buffer = f.interleaved(12, &raw, &a);
    let plain = f.sub_mesh(&[], 0, 0, &[0, 1, 2], false);
    let skinned = f.sub_mesh(&[0], 1, 0, &[1, 2, 3], false);
    let shape = f.shape([0.0, 0.0, 0.0], &[plain, skinned], &[buffer]);
    let mesh = f.mesh("half", 0, 0, 1, 0);
    let material = f.material();
    let root = f.bone("root", 0, -1, [0.0, 0.0, 0.0]);
    let skeleton = f.record(0x2C, 0x0200_0000, b"SOBJ", "");
    f.dict(skeleton + 0x18, &[("root", root)]);
    let model = f.record(0xE4, 0x4000_0092, b"CMDL", "half");
    f.list(model + 0xB4, &[mesh]);
    f.dict(model + 0xBC, &[("m", material)]);
    f.list(model + 0xC4, &[shape]);
    f.link(model + 0xE0, skeleton);
    f.dict(0x14 + 8, &[("half", model)]);
    f.b
}

/// A file with a mesh at an impossible place.
pub fn cgfx_not_finite() -> Vec<u8> {
    let mut f = File::default();
    f.b.extend_from_slice(b"CGFX\xff\xfe\x14\x00");
    f.b.resize(0x14, 0);
    f.b.extend_from_slice(b"DATA");
    f.b.resize(0x14 + 8 + 128, 0);
    let raw = floats(&[f32::INFINITY, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let a = [f.attribute(0, 0x1406, 3, 1.0, 0)];
    let buffer = f.interleaved(12, &raw, &a);
    let sub = f.sub_mesh(&[], 0, 0, &[0, 1, 2], false);
    let shape = f.shape([0.0, 0.0, 0.0], &[sub], &[buffer]);
    let mesh = f.mesh("far", 0, 0, 1, 0);
    let material = f.material();
    let model = f.record(0xE4, 0x4000_0012, b"CMDL", "far");
    f.list(model + 0xB4, &[mesh]);
    f.dict(model + 0xBC, &[("m", material)]);
    f.list(model + 0xC4, &[shape]);
    f.dict(0x14 + 8, &[("far", model)]);
    f.b
}

/// A file with `model`'s texture only, for a project where they live apart.
pub fn cgfx_textures_only() -> Vec<u8> {
    let mut f = File::default();
    f.b.extend_from_slice(b"CGFX\xff\xfe\x14\x00");
    f.b.resize(0x14, 0);
    f.b.extend_from_slice(b"DATA");
    f.b.resize(0x14 + 8 + 128, 0);
    let texture = f.texture(8, 8);
    f.dict(0x14 + 8 + 8, &[("skin", texture)]);
    f.b
}

/// A project folder: `files` by their project-relative paths.
pub fn project(files: &BTreeMap<&str, Vec<u8>>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a temporary folder");
    std::fs::write(
        dir.path().join("citrus.toml"),
        "[[content]]\nfolder = \"0000\"\n",
    )
    .expect("the manifest");
    for (rel, bytes) in files {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        std::fs::write(path, bytes).expect("a file");
    }
    dir
}

/// One key of a curve: frame, value, in slope, out slope.
pub type TestKey = [f32; 4];

impl File {
    /// A curve's record: its range, how it repeats, then its keys in one of the eight key formats.
    /// Formats with a scale store `value = stored * 0.5 + 1`.
    fn curve(&mut self, format: u32, linear: bool, repeat: u8, keys: &[TestKey]) -> usize {
        let scaled = !matches!(format, 0 | 3 | 6);
        let (value, slope8, slope5) = (
            |v: f32| if scaled { (v - 1.0) / 0.5 } else { v },
            |s: f32| ((s * 256.0) as i16).to_le_bytes(),
            |s: f32| ((s * 32.0) as i32) as u32 & 0xFFF,
        );
        let mut raw = Vec::new();
        for &[frame, v, a, b] in keys {
            let v = value(v);
            match format {
                0 => raw.extend(floats(&[frame, v, a, b])),
                1 => {
                    raw.extend((frame as u32 | ((v as u32) << 12)).to_le_bytes());
                    raw.extend(slope8(a));
                    raw.extend(slope8(b));
                }
                2 => {
                    raw.push(frame as u8);
                    raw.extend((v as u16).to_le_bytes());
                    raw.extend(&(slope5(a) | (slope5(b) << 12)).to_le_bytes()[..3]);
                }
                3 => raw.extend(floats(&[frame, v, a])),
                4 => {
                    raw.extend(((frame * 32.0) as u16).to_le_bytes());
                    raw.extend((v as u16).to_le_bytes());
                    raw.extend(slope8(a));
                }
                5 => {
                    raw.push(frame as u8);
                    raw.extend(&((v as u32 & 0xFFF) | (slope5(a) << 12)).to_le_bytes()[..3]);
                }
                6 => raw.extend(floats(&[frame, v])),
                _ => raw.extend((frame as u32 | ((v as u32) << 12)).to_le_bytes()),
            }
        }
        let head = if scaled { 32 } else { 20 };
        let group = self.alloc(24 + head + raw.len());
        let end = keys.last().map_or(0.0, |k| k[0]);
        self.f32(group + 4, end);
        self.b[group + 8] = repeat;
        self.b[group + 9] = repeat;
        self.u32(group + 12, 4);
        self.u32(group + 16, 1);
        self.u32(group + 20, 4);
        let c = group + 24;
        self.f32(c + 4, end);
        self.u32(c + 8, (format << 5) | if linear { 4 } else { 8 });
        self.u32(c + 12, keys.len() as u32);
        if scaled {
            self.floats(c + 20, &[0.5, 1.0, 1.0]);
        }
        self.b[c + head..c + head + raw.len()].copy_from_slice(&raw);
        group
    }

    /// An element's head: flags, name, kind; its content follows, `words` of four bytes.
    fn element(&mut self, flags: u32, name: &str, kind: u32, words: usize) -> usize {
        let text = self.text(name);
        let e = self.alloc(12 + 4 * words);
        self.u32(e, flags);
        self.link(e + 4, text);
        self.u32(e + 8, kind);
        e + 12
    }

    fn animation(
        &mut self,
        name: &str,
        frames: f32,
        looping: bool,
        elements: &[(&str, usize)],
    ) -> usize {
        let text = self.text(name);
        let group = self.text("Group");
        let a = self.alloc(0x28);
        self.b[a..a + 4].copy_from_slice(b"CANM");
        self.u32(a + 4, 0x0700_0001);
        self.link(a + 8, text);
        self.link(a + 0xC, group);
        self.u32(a + 0x10, u32::from(looping));
        self.f32(a + 0x14, frames);
        self.dict(a + 0x18, elements);
        a
    }

    /// A bone turning about Z, with its scale absent but for X, and a constant Y translation.
    fn transform_element(&mut self, name: &str, keys: &[TestKey]) -> usize {
        let turn = self.curve(0, false, 0, keys);
        let absent_scale = (1 << 17) | (1 << 18);
        let absent_rest = (1 << 19) | (1 << 20) | (1 << 22) | (1 << 23) | (1 << 25);
        let constant = 1 << 14;
        let c = self.element(
            absent_scale | absent_rest | constant | (1 << 6),
            name,
            5,
            10,
        );
        self.f32(c, 3.0);
        self.link(c + 5 * 4, turn);
        self.f32(c + 8 * 4, 2.0);
        c - 12
    }

    fn quat_element(&mut self, name: &str, rotations: &[[f32; 4]], translation: [f32; 3]) -> usize {
        let c = self.element(1 << 5, name, 8, 3);
        let rot = self.alloc(16 + 20 * rotations.len());
        self.f32(rot + 4, rotations.len() as f32);
        for (i, q) in rotations.iter().enumerate() {
            self.floats(rot + 16 + 20 * i, q);
        }
        let mov = self.alloc(16 + 16);
        self.f32(mov + 4, 1.0);
        self.u32(mov + 12, 1);
        self.floats(mov + 16, &translation);
        self.link(c, rot);
        self.link(c + 4, mov);
        c - 12
    }
}

/// [`cgfx_model`] with animations: one for the skeleton (curves on `arm`, baked on `root`), one for
/// its material, one for its meshes' visibility.
pub fn cgfx_animated() -> Vec<u8> {
    let mut f = model_file();
    let data = 0x14;
    let arm = f.transform_element("arm", &[[0.0, 0.0, 0.0, 0.0], [10.0, 1.0, 0.0, 0.0]]);
    let root = f.quat_element(
        "root",
        &[[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 0.0]],
        [0.0, 5.0, 0.0],
    );
    let skeletal = f.animation("wave", 10.0, true, &[("arm", arm), ("root", root)]);
    f.dict(data + 8 + 9 * 8, &[("wave", skeletal)]);

    let name = "Materials[\"skin_material\"].TextureCoordinators[0].Translate";
    let x = f.curve(6, true, 1, &[[0.0, 0.0, 0.0, 0.0], [4.0, 2.0, 0.0, 0.0]]);
    let c = f.element(1 << 3, name, 3, 2);
    f.link(c, x);
    let translate = c - 12;
    let name = "Materials[\"skin_material\"].TextureMappers[0].Texture";
    let step = f.curve(6, false, 0, &[[0.0, 0.0, 0.0, 0.0], [2.0, 1.0, 0.0, 0.0]]);
    let c = f.element(0, name, 7, 7);
    f.link(c, step);
    let (one, two) = (f.text("skin"), f.text("other"));
    let refs: Vec<usize> = [one, two]
        .iter()
        .map(|&text| {
            let t = f.alloc(0x20);
            f.link(t + 0x18, text);
            t
        })
        .collect();
    f.list(c + 4, &refs);
    let swap = c - 12;
    // a texture that does not change: its index stands in place of a link
    let name = "Materials[\"skin_material\"].TextureMappers[1].Texture";
    let c = f.element(1, name, 7, 3);
    f.f32(c, 0.0);
    let held = f.alloc(0x20);
    let text = f.text("held");
    f.link(held + 0x18, text);
    f.list(c + 4, &[held]);
    let fixed = c - 12;
    let name = "Materials[\"skin_material\"].MaterialColor.Diffuse";
    let alpha = f.curve(6, true, 0, &[[0.0, 1.0, 0.0, 0.0], [4.0, 0.0, 0.0, 0.0]]);
    let c = f.element(0x70, name, 6, 4);
    f.link(c + 12, alpha);
    let colour = c - 12;
    let material = f.animation(
        "shine",
        4.0,
        false,
        &[
            ("translate", translate),
            ("swap", swap),
            ("fixed", fixed),
            ("colour", colour),
        ],
    );
    f.dict(data + 8 + 10 * 8, &[("shine", material)]);

    let flags = |f: &mut File, name: &str, end: f32, bits: u32| {
        let c = f.element(0, name, 2, 1);
        let g = f.alloc(20);
        f.link(c, g);
        f.f32(g + 4, end);
        f.u32(g + 12, 4);
        f.u32(g + 16, bits);
        c - 12
    };
    let plain = flags(&mut f, "Meshes[0].IsVisible", 0.0, 0);
    let named = flags(
        &mut f,
        "MeshNodeVisibilities[\"arm\"].IsVisible",
        4.0,
        0b0101,
    );
    let hide = f.animation("blink", 4.0, true, &[("a", plain), ("b", named)]);
    f.dict(data + 8 + 11 * 8, &[("blink", hide)]);
    f.finished()
}

/// A file with one skeletal animation whose only bone has a curve in the given key format.
pub fn cgfx_curve(format: u32, linear: bool, repeat: u8, keys: &[TestKey]) -> Vec<u8> {
    let mut f = File::default();
    f.b.extend_from_slice(b"CGFX\xff\xfe\x14\x00");
    f.b.resize(0x14, 0);
    f.b.extend_from_slice(b"DATA");
    f.b.resize(0x14 + 8 + 128, 0);
    let curve = f.curve(format, linear, repeat, keys);
    let c = f.element(0, "Value", 0, 1);
    let e = c - 12;
    f.link(c, curve);
    let a = f.animation("curve", 100.0, false, &[("Value", e)]);
    f.dict(0x14 + 8 + 9 * 8, &[("curve", a)]);
    f.b
}

/// Sets the flag by which each material of a CGFX file asks for the scene's fog.
pub fn ask_for_fog(bytes: &mut [u8]) {
    let ends: Vec<usize> = (4..bytes.len().saturating_sub(0x18))
        .filter(|&at| &bytes[at..at + 4] == b"MTOB")
        .collect();
    for at in ends {
        bytes[at + 0x14] |= 16;
    }
}

/// A file with lights of each kind (one switched off), two cameras (one by rotation) and two fogs
/// (one of a kind not known).
pub fn cgfx_lit() -> Vec<u8> {
    let mut f = File::default();
    f.b.extend_from_slice(b"CGFX\xff\xfe\x14\x00");
    f.b.resize(0x14, 0);
    f.b.extend_from_slice(b"DATA");
    f.b.resize(0x14 + 8 + 128, 0);
    let light = |f: &mut File, kind: u32, on: bool| {
        let at = f.alloc(0x120);
        f.u32(at, kind);
        f.b[at + 0xB4] = u8::from(on);
        at
    };
    let sun = light(&mut f, 0x4000_00A2, true);
    f.floats(sun + 0xD0, &[0.5, 0.25, 0.25, 1.0]);
    f.floats(sun + 0xE0, &[0.3, 0.3, 0.3, 1.0]);
    f.floats(sun + 0x10C, &[0.0, -1.0, 0.0]);
    let off = light(&mut f, 0x4000_00A2, false);
    let dome = light(&mut f, 0x4000_0122, true);
    f.floats(dome + 0xB8, &[0.1, 0.1, 0.1, 0.0]);
    f.floats(dome + 0xC8, &[0.9, 0.9, 0.9, 0.0]);
    f.floats(dome + 0xD8, &[0.0, 1.0, 0.0]);
    let fill = light(&mut f, 0x4000_0422, true);
    f.floats(fill + 0xB8, &[0.2, 0.2, 0.2, 0.0]);
    f.dict(
        0x14 + 8 + 6 * 8,
        &[("sun", sun), ("off", off), ("dome", dome), ("fill", fill)],
    );
    let camera = |f: &mut File, kind: u32| {
        let at = f.alloc(0xD0);
        f.u32(at, 0x4000_000A);
        f.floats(at + 0x48, &[0.0, 1.0, 5.0]);
        f.u32(at + 0xB4, kind);
        let view = f.alloc(0x20);
        f.floats(view + 8, &[0.0, 1.0, 0.0]);
        let projection = f.alloc(0x20);
        f.floats(projection + 4, &[1.0, 100.0, 1.33, 0.5]);
        f.link(at + 0xBC, view);
        f.link(at + 0xC0, projection);
        at
    };
    let shot = camera(&mut f, 1);
    let turned = camera(&mut f, 2);
    let flat = camera(&mut f, 1);
    f.u32(flat + 0xB8, 2);
    f.dict(
        0x14 + 8 + 5 * 8,
        &[("shot", shot), ("turned", turned), ("flat", flat)],
    );
    let fog = |f: &mut File, kind: u32| {
        let at = f.alloc(0xCC);
        f.u32(at, 0x4000_0042);
        f.floats(at + 0xB4, &[0.5, 0.75, 1.0, 0.0]);
        let set = f.alloc(16);
        f.u32(set, kind);
        f.floats(set + 4, &[-10.0, 90.0, 2.0]);
        f.link(at + 0xC8, set);
        at
    };
    let haze = fog(&mut f, 2);
    let gas = fog(&mut f, 9);
    f.dict(0x14 + 8 + 7 * 8, &[("haze", haze), ("gas", gas)]);
    f.b
}

/// In [`cgfx_segments`]: a segment of one value, without keys.
pub const ONE_VALUE: u32 = u32::MAX;

/// A file with one animation whose curve runs through segments: where each starts, its key format,
/// whether it runs straight, and its keys, counted from its start.
pub fn cgfx_segments(segments: &[(f32, u32, bool, Vec<TestKey>)]) -> Vec<u8> {
    let mut f = File::default();
    f.b.extend_from_slice(b"CGFX\xff\xfe\x14\x00");
    f.b.resize(0x14, 0);
    f.b.extend_from_slice(b"DATA");
    f.b.resize(0x14 + 8 + 128, 0);
    let group = f.alloc(20 + 4 * segments.len());
    f.u32(group + 12, 4);
    f.u32(group + 16, segments.len() as u32);
    for (i, (start, format, linear, keys)) in segments.iter().enumerate() {
        if *format == ONE_VALUE {
            let c = f.alloc(20);
            f.f32(c, *start);
            f.f32(c + 4, *start);
            f.u32(c + 8, 1);
            f.f32(c + 12, keys[0][1]);
            f.link(group + 20 + 4 * i, c);
            continue;
        }
        // a curve of its own has the record wanted, 24 bytes in
        let c = f.curve(*format, *linear, 0, keys) + 24;
        f.f32(c, *start);
        f.link(group + 20 + 4 * i, c);
    }
    let last = segments
        .last()
        .map_or(0.0, |(s, _, _, k)| s + k.last().map_or(0.0, |k| k[0]));
    f.f32(group + 4, last);
    let c = f.element(0, "Value", 0, 1);
    let e = c - 12;
    f.link(c, group);
    let a = f.animation("curve", 100.0, false, &[("Value", e)]);
    f.dict(0x14 + 8 + 9 * 8, &[("curve", a)]);
    f.b
}

fn empty_file() -> File {
    let mut f = File::default();
    f.b.extend_from_slice(b"CGFX\xff\xfe\x14\x00");
    f.b.resize(0x14, 0);
    f.b.extend_from_slice(b"DATA");
    f.b.resize(0x14 + 8 + 128, 0);
    f
}

/// A small file that unpacks to a lot: one big curve, one element, named many times over.
pub fn cgfx_aliased_animation(keys: usize, names: usize) -> Vec<u8> {
    let mut f = empty_file();
    let list: Vec<TestKey> = (0..keys)
        .map(|k| [(k % 4000) as f32, 0.0, 0.0, 0.0])
        .collect();
    let curve = f.curve(7, true, 0, &list);
    let c = f.element(0, "Value", 0, 1);
    f.link(c, curve);
    let e = c - 12;
    let labels: Vec<String> = (0..names).map(|i| format!("v{i}")).collect();
    let entries: Vec<(&str, usize)> = labels.iter().map(|l| (l.as_str(), e)).collect();
    let a = f.animation("big", 100.0, false, &entries);
    f.dict(0x14 + 8 + 9 * 8, &[("big", a)]);
    f.b
}

/// A file of empty animations: which dictionary each is in (9 skeleton, 10 material), and its name.
pub fn cgfx_named(animations: &[(usize, &str)]) -> Vec<u8> {
    let mut f = empty_file();
    let mut by_dict: BTreeMap<usize, Vec<(&str, usize)>> = BTreeMap::new();
    for (dict, name) in animations {
        let c = f.element(1, "Value", 0, 1);
        let a = f.animation(name, 10.0, false, &[("Value", c - 12)]);
        by_dict.entry(*dict).or_default().push((name, a));
    }
    for (dict, entries) in by_dict {
        f.dict(0x14 + 8 + dict * 8, &entries);
    }
    f.b
}

/// A model with one material whose first stage uses a constant colour, and a second stage on another,
/// each with its command list; the third stage has no commands.
pub fn cgfx_stage_on_constant(constant: u32) -> Vec<u8> {
    let mut f = empty_file();
    let shader = f.alloc(0xF0);
    for (s, (number, register)) in [(constant, 0xC0u32), (constant + 1, 0xC8)]
        .iter()
        .enumerate()
    {
        let env = shader + 0x2C + 28 * s;
        f.u32(env, *number);
        for (i, v) in [
            0x0E30_0301,
            0x804F_0000 | register,
            0,
            0x0001_0002,
            0x1111_1111,
            0,
        ]
        .iter()
        .enumerate()
        {
            f.u32(env + 4 + 4 * i, *v);
        }
    }
    let material = f.record(0x2C0, 0x0800_0000, b"MTOB", "m");
    f.link(material + 0x288, shader);
    let model = f.record(0xE4, 0x4000_0012, b"CMDL", "plain");
    f.dict(model + 0xBC, &[("m", material)]);
    f.dict(0x14 + 8, &[("plain", model)]);
    f.b
}

/// A small collision file (KCL) of four triangles: ground, two walls, and one without an area.
/// Mario Kart 7's header with `radius`, else Super Mario 3D Land's.
pub fn kcl_bytes(radius: bool) -> Vec<u8> {
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let less = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let unit = |a: [f32; 3]| a.map(|v| v / dot(a, a).sqrt());
    let shapes = [
        (
            [[0.0, 0.0, 0.0], [0.0, 0.0, 40.0], [30.0, 0.0, 0.0]],
            0x0100u16,
        ),
        (
            [[0.0, 0.0, 0.0], [0.0, 20.0, 0.0], [0.0, 0.0, 40.0]],
            0x0110,
        ),
        (
            [[0.0, 0.0, 40.0], [0.0, 20.0, 0.0], [0.0, 20.0, 40.0]],
            0x0110,
        ),
    ];
    let (mut vertices, mut normals, mut prisms) = (Vec::new(), Vec::new(), Vec::new());
    for ([v1, v2, v3], attribute) in shapes {
        let n = unit(cross(less(v2, v1), less(v3, v1)));
        let a = unit(cross(n, less(v3, v1)));
        let b = unit(cross(less(v2, v1), n));
        let c = unit(cross(less(v3, v2), n));
        let first = (normals.len() / 12) as u16;
        prisms.extend(dot(less(v2, v1), c).to_le_bytes());
        prisms.extend(((vertices.len() / 12) as u16).to_le_bytes());
        prisms.extend((first..first + 4).flat_map(u16::to_le_bytes));
        prisms.extend(attribute.to_le_bytes());
        vertices.extend(v1.into_iter().flat_map(f32::to_le_bytes));
        normals.extend(
            [n, a, b, c]
                .into_iter()
                .flatten()
                .flat_map(f32::to_le_bytes),
        );
    }
    // both edges along one normal: its corners lie nowhere
    prisms.extend(1.0f32.to_le_bytes());
    prisms.extend(
        [0u16, 0, 0, 0, 0, 0x0119]
            .into_iter()
            .flat_map(u16::to_le_bytes),
    );
    let head = if radius { 0x3C } else { 0x38 };
    let normals_at = head + vertices.len();
    let prisms_at = normals_at + normals.len();
    let octree = prisms_at + prisms.len();
    let mut out = Vec::new();
    for v in [head, normals_at, prisms_at - 0x10, octree] {
        out.extend((v as u32).to_le_bytes());
    }
    out.extend(
        [30.0f32, -8.0, -8.0, -8.0]
            .into_iter()
            .flat_map(f32::to_le_bytes),
    );
    for v in [!63u32, !63, !127, 6, 0, 0] {
        out.extend(v.to_le_bytes());
    }
    if radius {
        out.extend(25.0f32.to_le_bytes());
    }
    out.extend([vertices, normals, prisms].concat());
    // two cubes that share one list of all four
    out.extend(
        [0x8000_0006u32, 0x8000_0006]
            .into_iter()
            .flat_map(u32::to_le_bytes),
    );
    out.extend([1u16, 2, 3, 4, 0].into_iter().flat_map(u16::to_le_bytes));
    out
}

/// The table beside Super Mario 3D Land's collision files (`.pa`), one packed word a row: sound in
/// bits 0 to 6, floor in 7 to 12, floor 2 in 13 to 18, wall in 19 to 22, camera in 23.
pub fn pa_bytes(rows: &[u32]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [rows.len() as u32, 5, 0x4C, 4] {
        out.extend(v.to_le_bytes());
    }
    let fields = [
        ("Sound_code", 0u32, 7u32),
        ("Floor_code", 7, 6),
        ("Floor2_code", 13, 6),
        ("Wall_code", 19, 4),
        ("Camera_through", 23, 1),
    ];
    for (name, shift, bits) in fields {
        let hash = name
            .bytes()
            .fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(u32::from(c)));
        out.extend(hash.to_le_bytes());
        out.extend((((1u32 << bits) - 1) << shift).to_le_bytes());
        out.extend([0, 0, shift as u8, 0]);
    }
    out.extend(rows.iter().flat_map(|r| r.to_le_bytes()));
    out.resize(out.len().next_multiple_of(32), 0x40);
    out
}

/// A channel of a [`gf_motion`], by the code it is written with.
#[derive(Debug, Clone)]
pub enum GfChannel {
    Zero,
    /// The whole vector as the model has it: stands for three channels.
    Rest,
    /// A quarter, a half, three quarters of a turn (1 to 3).
    Turn(u8),
    Is(f32),
    /// (frame, value) of every key; the first lies at frame 0 and the last at the end.
    Keys(Vec<(u16, f32)>),
    /// (frame, value, slope a second).
    Slopes(Vec<(u16, f32, f32)>),
}

/// One motion of a Pokémon game of `frames` frames, its channels bone by bone.
pub fn gf_motion(frames: u16, channels: &[GfChannel]) -> Vec<u8> {
    let count = channels.len() + 2;
    let mut out = Vec::new();
    out.extend((count as u16).to_le_bytes());
    out.extend(frames.to_le_bytes());
    let code = |c: &GfChannel| match c {
        GfChannel::Zero => 0,
        GfChannel::Rest => 1,
        GfChannel::Turn(n) => u32::from(*n) + 1,
        GfChannel::Is(_) => 5,
        GfChannel::Keys(_) => 6,
        GfChannel::Slopes(_) => 7,
    };
    let codes: Vec<u32> = [0, 0]
        .into_iter()
        .chain(channels.iter().map(code))
        .collect();
    for eight in codes.chunks(8) {
        let word = eight
            .iter()
            .enumerate()
            .fold(0, |w, (i, c)| w | c << (3 * i));
        out.extend(&word.to_le_bytes()[..3]);
    }
    let wide = frames > 255;
    let mut values: Vec<f32> = Vec::new();
    for c in channels {
        let keys: Vec<u16> = match c {
            GfChannel::Is(v) => {
                values.push(*v);
                continue;
            }
            GfChannel::Keys(k) => {
                values.extend(k.iter().map(|k| k.1));
                k.iter().map(|k| k.0).collect()
            }
            GfChannel::Slopes(k) => {
                values.extend(k.iter().flat_map(|k| [k.1, k.2]));
                k.iter().map(|k| k.0).collect()
            }
            _ => continue,
        };
        assert_eq!((keys[0], keys[keys.len() - 1]), (0, frames));
        let inner = &keys[1..keys.len() - 1];
        if wide && out.len() % 2 != 0 {
            out.push(0);
        }
        for v in [inner.len() as u16].iter().chain(inner) {
            let v = v.to_le_bytes();
            out.extend(&v[..if wide { 2 } else { 1 }]);
        }
    }
    while out.len() % 4 != 0 {
        out.push(0);
    }
    out.extend(values.iter().flat_map(|v| v.to_le_bytes()));
    out
}

/// A pack of motions as Pokémon X, Y, Omega Ruby and Alpha Sapphire have them: a skeleton of
/// `bones` (parent, name; parent 0 is the nameless origin, 1 the first of these) and its motions,
/// `None` for an empty slot.
pub fn gf_motions(bones: &[(u8, &str)], motions: &[Option<Vec<u8>>]) -> Vec<u8> {
    let mut skeleton = vec![bones.len() as u8 + 1, 0];
    for (i, (parent, _)) in bones.iter().enumerate() {
        // whether a bone hangs on bone `i`, over any number of others
        let on = |mut b: usize| {
            while b > i {
                b = match bones[b].0 {
                    0 => return false,
                    p => usize::from(p) - 1,
                };
            }
            b == i
        };
        let with_it = (i..bones.len()).filter(|&b| on(b)).count();
        skeleton.extend([*parent, 0, with_it as u8]);
    }
    for (_, name) in bones {
        skeleton.extend(name.as_bytes());
        skeleton.push(0);
    }
    while skeleton.len() % 4 != 0 {
        skeleton.push(0);
    }
    skeleton.resize(skeleton.len() + 36 * (bones.len() + 1), 0);
    let count = motions.len() + 1;
    let mut out = (count as u32).to_le_bytes().to_vec();
    out.resize(4 * (count + 2), 0);
    let mut body: Vec<u8> = Vec::new();
    let table = out.len();
    let slots = std::iter::once(Some(&skeleton)).chain(motions.iter().map(Option::as_ref));
    for (i, slot) in slots.enumerate() {
        let Some(slot) = slot else { continue };
        let at = (table + body.len()) as u32;
        out[4 + 4 * i..8 + 4 * i].copy_from_slice(&at.to_le_bytes());
        body.extend(slot);
    }
    let end = (table + body.len()) as u32;
    out[4 + 4 * count..].copy_from_slice(&end.to_le_bytes());
    out.extend(body);
    out
}

/// The command list that sets these registers, one write each.
fn gf_commands(writes: &[(u16, u32)]) -> Vec<u8> {
    (writes.iter())
        .flat_map(|&(register, value)| [value, 0xF_0000 | u32::from(register)])
        .flat_map(u32::to_le_bytes)
        .collect()
}

/// A name after its hash and its length.
fn gf_name(out: &mut Vec<u8>, name: &str) {
    out.extend(crate::gfmodel::hash(name).to_le_bytes());
    out.push(name.len() as u8);
    out.extend(name.as_bytes());
}

/// A name after its hash, in 64 bytes.
fn gf_field(out: &mut Vec<u8>, name: &str) {
    out.extend(crate::gfmodel::hash(name).to_le_bytes());
    let mut field = [0; 64];
    field[..name.len()].copy_from_slice(name.as_bytes());
    out.extend(field);
}

fn gf_words(out: &mut Vec<u8>, words: &[u32]) {
    out.extend(words.iter().flat_map(|w| w.to_le_bytes()));
}

fn gf_floats(out: &mut Vec<u8>, values: &[f32]) {
    out.extend(values.iter().flat_map(|v| v.to_le_bytes()));
}

fn gf_align(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(16), 0);
}

/// A small GF model: a triangle on two bones (`Root`, `Arm`), its material `Skin` with the
/// fragment shader `shader`, the texture `texture`, a light table `Lit` and the constants
/// 0x10, 0x20, … (their red).
pub fn gf_model(shader: &str, texture: &str) -> Vec<u8> {
    let picture = format!("{texture}.tga");
    let mut head = Vec::new();
    for names in [&[shader][..], &[&picture, "Lit.tga"], &["Skin"], &["Body"]] {
        gf_words(&mut head, &[names.len() as u32]);
        names.iter().for_each(|n| gf_field(&mut head, n));
    }
    gf_floats(&mut head, &[0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 0.0, 1.0]);
    gf_floats(&mut head, &[0.0; 16]);
    gf_words(&mut head, &[0, 0, 0, 0]);
    gf_words(&mut head, &[2, 0, 0, 0]);
    for (name, parent, at) in [
        ("Root", "", [0.0, 0.0, 0.0]),
        ("Arm", "Root", [0.0, 1.0, 0.0]),
    ] {
        for n in [name, parent] {
            head.push(n.len() as u8);
            head.extend(n.as_bytes());
        }
        head.push(1);
        gf_floats(&mut head, &[1.0, 1.0, 1.0, 0.0, 0.0, 0.0]);
        gf_floats(&mut head, &at);
    }
    gf_align(&mut head);
    let mut table = vec![(0x1C5, 0x600)];
    table.extend((0..256).map(|i| (0x1C8 + i % 8, u32::from(i) * 16)));
    let table = gf_commands(&table);
    gf_words(&mut head, &[1, table.len() as u32, 0, 0]);
    gf_words(&mut head, &[crate::gfmodel::hash("Lit.tga"), 0, 0, 0]);
    head.extend(table);

    let mut skin = Vec::new();
    for name in ["Skin", shader, "Vertex", shader] {
        gf_name(&mut skin, name);
    }
    gf_words(&mut skin, &[crate::gfmodel::hash("Lit.tga"), 0, 0, 0]);
    skin.extend([255, 2, 1, 0, 0, 0, 0, 0]);
    gf_words(
        &mut skin,
        &[0x10, 0x20, 0x30, 0x40, 0x50, 0x60].map(|c| 0xFF00_0000 | c),
    );
    gf_words(&mut skin, &[0, 0, 0, 0, 0x40_4040, 0x80_8080]);
    gf_words(&mut skin, &[0; 24]);
    gf_words(&mut skin, &[1]);
    gf_name(&mut skin, &picture);
    skin.extend([0, 0]);
    gf_floats(&mut skin, &[1.0, 1.0, 0.0, 0.0, 0.0]);
    gf_words(&mut skin, &[2, 1, 1, 5, 0]);
    gf_align(&mut skin);
    let float = f32::to_bits;
    let list = gf_commands(&[
        (0x040, 2),
        (0x107, 0x1F41),
        // c0: which coordinates each map takes; c1 and c2: how they are placed
        (0x2C0, 0x8000_0000),
        (0x2C1, 0),
        (0x2C2, float(2.0)),
        (0x2C3, float(1.0)),
        (0x2C4, 0),
        (0x2C5, float(0.25)),
        (0x2C6, 0),
        (0x2C7, 0),
        (0x2C8, float(2.0)),
        (0x2C1, 0),
        (0x2C2, 0),
        (0x2C3, float(1.0)),
        (0x2C4, 0),
        (0x1D1, 0x0200_0000),
    ]);
    gf_words(&mut skin, &[list.len() as u32, 3, 0, 1, 0, 0, 0, 0]);
    skin.extend(list);

    let mut body = Vec::new();
    gf_field(&mut body, "Body");
    gf_words(&mut body, &[0; 9]);
    gf_words(&mut body, &[1, 2]);
    body.extend([0xFF; 16]);
    // position (3 floats), coordinates (2 floats), bones and weights (4 bytes each); white
    let layout = gf_commands(&[
        (0x201, 0xDD7B),
        (0x202, 0x4010_0000),
        (0x204, 0x3210),
        (0x205, 0x401C_0000),
        (0x2BB, 0x3_8740),
        (0x2BC, 0),
        // 255 four times, as 24-bit floats
        (0x232, 4),
        (0x233, 0x46FE_0046),
        (0x234, 0xFE00_46FE),
        (0x235, 0x0046_FE00),
    ]);
    for (i, list) in [
        layout,
        gf_commands(&[(0x201, 0)]),
        gf_commands(&[(0x22F, 1)]),
    ]
    .into_iter()
    .enumerate()
    {
        gf_words(&mut body, &[list.len() as u32, i as u32, 3, 0]);
        body.extend(list);
    }
    gf_words(&mut body, &[crate::gfmodel::hash("Skin"), 4]);
    body.extend(b"Skin");
    let mut slots = [255; 32];
    slots[..3].copy_from_slice(&[2, 1, 0]);
    body.extend(slots);
    gf_words(&mut body, &[3, 3, 3 * 28 + 4, 16]);
    for (p, uv, bones, weights) in [
        ([0.0, 0.0, 0.0], [0.0, 0.0], [1, 0, 0, 0], [255, 0, 0, 0]),
        ([1.0, 0.0, 0.0], [1.0, 0.0], [1, 0, 0, 0], [255, 0, 0, 0]),
        ([0.0, 2.0, 0.0], [0.0, 1.0], [0, 1, 0, 0], [204, 51, 0, 0]),
    ] {
        gf_floats(&mut body, &p);
        gf_floats(&mut body, &uv);
        body.extend::<[u8; 4]>(bones);
        body.extend::<[u8; 4]>(weights);
    }
    body.extend([0; 4]);
    body.extend(
        [0u16, 1, 2, 0, 0, 0, 0, 0]
            .iter()
            .flat_map(|i| i.to_le_bytes()),
    );

    let mut out = Vec::new();
    gf_words(&mut out, &[0x1512_2117, 3, 0, 0]);
    for (name, bytes) in [
        (b"gfmodel\0", &head),
        (b"material", &skin),
        (b"mesh\0\0\0\0", &body),
    ] {
        out.extend(name);
        gf_words(&mut out, &[bytes.len() as u32, u32::MAX]);
        out.extend(bytes);
    }
    out
}

/// A GF fragment shader (`fragment`) or vertex shader of this name. The fragment shader's first
/// stage takes texture 0 times the constant `factor` of the shader, the others pass on.
pub fn gf_shader(name: &str, fragment: bool, factor: u32) -> Vec<u8> {
    let mut stages = vec![(0xC0, 0x000E_03E3), (0xC2, 1), (0xC3, factor)];
    for first in [0xC8u16, 0xD0, 0xD8, 0xF0, 0xF8] {
        stages.push((first, 0x000F_000F));
    }
    let list = gf_commands(&stages);
    let mut out = Vec::new();
    gf_words(&mut out, &[0x1504_1213, 1, 0, 0]);
    out.extend(b"shader\0\0");
    gf_words(&mut out, &[(0xC0 - 0x20 + list.len()) as u32, u32::MAX]);
    let mut field = [0; 64];
    field[..name.len()].copy_from_slice(name.as_bytes());
    out.extend(field);
    out.resize(0x70, 0);
    gf_words(&mut out, &[list.len() as u32, u32::from(fragment)]);
    out.resize(0xC0, 0);
    out.extend(list);
    out
}

/// A channel of a [`gf_anim_bones`] or [`gf_anim_materials`], by the code it is written with.
#[derive(Debug, Clone)]
pub enum GfCurve {
    Rest,
    Zero,
    One,
    Is(f32),
    /// (frame, value, slope a frame), written in 16 bits.
    Keys(Vec<(u16, f32, f32)>),
    /// The same in floats.
    Floats(Vec<(u16, f32, f32)>),
}

/// The word that says how each channel is written, the length of the curves and the curves.
fn gf_curves(frames: u32, flags: u32, channels: &[GfCurve]) -> Vec<u8> {
    let mut word = flags;
    let mut out = Vec::new();
    for (i, c) in channels.iter().enumerate() {
        let (code, keys) = match c {
            GfCurve::Rest => (0, None),
            GfCurve::Zero => (1, None),
            GfCurve::One => (2, None),
            GfCurve::Is(v) => {
                gf_floats(&mut out, &[*v]);
                (3, None)
            }
            GfCurve::Keys(k) => (4, Some(k)),
            GfCurve::Floats(k) => (5, Some(k)),
        };
        word |= code << (3 * i);
        let Some(keys) = keys else { continue };
        gf_words(&mut out, &[keys.len() as u32]);
        for k in keys {
            out.extend(&k.0.to_le_bytes()[..if frames > 255 { 2 } else { 1 }]);
        }
        out.resize(out.len().next_multiple_of(4), 0xFF);
        if code == 5 {
            keys.iter().for_each(|k| gf_floats(&mut out, &[k.1, k.2]));
            continue;
        }
        let range = |list: Vec<f32>| {
            let low = list.iter().copied().fold(f32::INFINITY, f32::min);
            let high = list.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let raw = move |v: f32| match high > low {
                true => ((v - low) / (high - low) * 65535.0).round() as u16,
                false => 0,
            };
            (high - low, low, raw)
        };
        let (scale, offset, value) = range(keys.iter().map(|k| k.1).collect());
        let (slope_scale, slope_offset, slope) = range(keys.iter().map(|k| k.2).collect());
        gf_floats(&mut out, &[scale, offset, slope_scale, slope_offset]);
        for k in keys {
            out.extend(value(k.1).to_le_bytes());
            out.extend(slope(k.2).to_le_bytes());
        }
    }
    let mut all = Vec::new();
    gf_words(&mut all, &[word, out.len() as u32]);
    all.extend(out);
    all
}

/// A table of names, filled to four bytes.
fn gf_names<'a>(names: impl Iterator<Item = &'a str>) -> Vec<u8> {
    let mut out = Vec::new();
    for n in names {
        out.push(n.len() as u8);
        out.extend(n.as_bytes());
    }
    out.resize(out.len().next_multiple_of(4), 0xFF);
    out
}

/// The section of a motion of `frames` frames that moves bones: each name, whether its rotation
/// is Euler angles, and scale, rotation and translation, x, y and z.
pub fn gf_anim_bones(frames: u32, bones: &[(&str, bool, [GfCurve; 9])]) -> (u32, Vec<u8>) {
    let names = gf_names(bones.iter().map(|b| b.0));
    let mut out = Vec::new();
    gf_words(&mut out, &[bones.len() as u32, names.len() as u32]);
    out.extend(names);
    for (_, euler, channels) in bones {
        out.extend(gf_curves(frames, u32::from(*euler) << 31, channels));
    }
    (1, out)
}

/// A material of a [`gf_anim_materials`]: its name, and channels by unit or number.
pub type GfMaterial<'a> = (&'a str, Vec<(u32, Vec<GfCurve>)>);

/// The section that moves texture coordinates (`kind` 3, five channels) or changes constant
/// colours (5, four channels) of materials: each name with its unit or number.
pub fn gf_anim_materials(frames: u32, kind: u32, materials: &[GfMaterial]) -> (u32, Vec<u8>) {
    let names = gf_names(materials.iter().map(|m| m.0));
    let mut out = Vec::new();
    gf_words(&mut out, &[materials.len() as u32, names.len() as u32]);
    let each = materials.iter().map(|m| m.1.len() as u32);
    gf_words(&mut out, &each.collect::<Vec<_>>());
    out.extend(names);
    for (number, channels) in materials.iter().flat_map(|m| &m.1) {
        gf_words(&mut out, &[*number]);
        out.extend(gf_curves(frames, 0, channels));
    }
    (kind, out)
}

/// The section that shows and hides meshes: each name with a flag a frame, one more than there
/// are frames.
pub fn gf_anim_meshes(meshes: &[(&str, Vec<bool>)]) -> (u32, Vec<u8>) {
    let names = gf_names(meshes.iter().map(|m| m.0));
    let mut out = Vec::new();
    gf_words(&mut out, &[meshes.len() as u32, names.len() as u32]);
    out.extend(names);
    let bits: Vec<bool> = meshes.iter().flat_map(|m| m.1.iter().copied()).collect();
    for eight in bits.chunks(8) {
        let byte = (eight.iter().enumerate()).fold(0, |b, (i, on)| b | u8::from(*on) << i);
        out.push(byte);
    }
    out.resize(out.len().next_multiple_of(4), 0xFF);
    (6, out)
}

/// One motion of Pokémon Sun to Ultra Moon with these sections, by rising kind.
pub fn gf_anim(frames: u32, looping: bool, sections: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut first = Vec::new();
    gf_words(&mut first, &[frames, u32::from(looping)]);
    gf_floats(&mut first, &[-1.0, -1.0, -1.0, 1.0, 1.0, 1.0]);
    gf_words(&mut first, &[0x1234_5678]);
    let sections: Vec<(u32, &[u8])> = std::iter::once((0, first.as_slice()))
        .chain(sections.iter().map(|(k, b)| (*k, b.as_slice())))
        .collect();
    let mut out = Vec::new();
    gf_words(&mut out, &[0x0006_0000, sections.len() as u32]);
    let mut at = 8 + 12 * sections.len();
    for (kind, b) in &sections {
        gf_words(&mut out, &[*kind, b.len() as u32, at as u32]);
        at += b.len();
    }
    sections.iter().for_each(|(_, b)| out.extend(*b));
    out
}

/// A pack of [`gf_anim`]s, `None` for an empty slot.
pub fn gf_anims(motions: &[Option<Vec<u8>>]) -> Vec<u8> {
    let mut out = Vec::new();
    gf_words(&mut out, &[motions.len() as u32]);
    out.resize(4 + 4 * motions.len(), 0);
    for (i, motion) in motions.iter().enumerate() {
        let Some(motion) = motion else { continue };
        let at = out.len() as u32 - 4;
        out[4 + 4 * i..8 + 4 * i].copy_from_slice(&at.to_le_bytes());
        out.extend(motion);
    }
    out
}
