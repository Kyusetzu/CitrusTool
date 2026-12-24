//! Synthetic BCH files for tests (here and in other crates), laid out as the survey measured:
//! the header of the compat value's length, then main (a 15-entry content header, the name
//! trees, the texture slot's pointer table and its 32-byte items, then models, material
//! parameters and lookup tables as survey B lays them out), strings, the GPU command lists, the
//! data and the relocation table, each section starting where the one before ends.

thread_local! {
    static PARSED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Notes one [`crate::Bch::parse`] on this thread.
pub(crate) fn note_parse() {
    PARSED.with(|p| p.set(p.get() + 1));
}

/// How many times [`crate::Bch::parse`] ran on this thread so far: the counting hook by which
/// tests check that a listing reads no BCH it need not (a count, not a time).
pub fn parsed_so_far() -> u64 {
    PARSED.with(std::cell::Cell::get)
}

/// The bytes of `levels` levels of a texture (as [`crate::texture::data_size`] counts them).
pub fn size_of(width: u16, height: u16, format: u8, levels: u8) -> u32 {
    crate::texture::data_size(width, height, format, levels).expect("a known format")
}

fn put(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// A BCH of `compat` (0x04, 0x07, 0x08, 0x20, 0x21 or 0x22) holding `textures`: (name, width, height, PICA format,
/// levels). Every texture's pixels are a pattern of its index, so no two are alike.
pub fn bch(compat: u8, textures: &[(&str, u16, u16, u8, u8)]) -> Vec<u8> {
    bch_with(compat, 15, textures)
}

/// [`bch`] with a content header of `slots` entries (15, or 14 as one family of 0x04 files has;
/// a test may ask for others).
pub fn bch_with(compat: u8, slots: usize, textures: &[(&str, u16, u16, u8, u8)]) -> Vec<u8> {
    scene(compat, slots, textures, &Scene::default())
}

/// What [`scene`] puts into the model, material and lookup-table slots.
#[derive(Debug, Clone, Default)]
pub struct Scene {
    pub models: Vec<ModelSpec>,
    pub luts: Vec<LutSpec>,
    pub lights: Vec<LightSpec>,
    pub fogs: Vec<FogSpec>,
    pub shaders: Vec<ShaderSpec>,
    /// Animation items of slots 8 to 13 (survey §9).
    pub animations: Vec<AnimSpec>,
    /// The extended data's bytes (0x21 and 0x22). When there are any, the extended data starts at
    /// the data end padded to 0x80 and the relocation table right at its end (survey §12.6).
    pub extended: Vec<u8>,
    /// Main words that point into the data or the extended data (0x22 flag 4), each in a word of
    /// its own that no item names.
    pub data_pointers: Vec<DataPointer>,
    /// Command words put after every list, named by no item: for tests that read a list of their
    /// own making at the end of the command section.
    pub raw_commands: Vec<u32>,
    /// Meshes (numbered over all models, in order) whose index buffer a main word of flag 7
    /// (16-bit) or 8 (8-bit) names, followed by a word holding its index count (0x22, §12.3); in
    /// 0x08 flags 8 and 9 (survey §13.7).
    pub index_pairs: Vec<usize>,
    /// Textures (by place) that are cubes: six faces one after the other, unit 0's list naming
    /// faces 2–6 in 0x086–0x08A, each relocated as a texture address (survey §13.8).
    pub cubes: Vec<usize>,
}

/// Where a flag-4 word ([`Scene::data_pointers`]) points, relative to the data start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataPointer {
    /// This many bytes into the data.
    Data(u32),
    /// The data length: the end of the data.
    DataEnd,
    /// This many bytes into the extended data.
    Extended(u32),
    /// This many bytes past the data end: in the padding before the extended data.
    PastDataEnd(u32),
}

/// An animation item (survey §9.1) of slot `slot` (8 to 13): 24 bytes, 32 in slot 9, 40 in slot
/// 11 and 36 in slot 12.
#[derive(Debug, Clone)]
pub struct AnimSpec {
    pub slot: u8,
    pub name: String,
    pub frames: f32,
    pub elements: Vec<ElementSpec>,
    /// More entries of the element table, each naming the first element again.
    pub repeat: usize,
    /// The texture names of a material animation (slot 9).
    pub textures: Vec<String>,
}

/// An element (survey §9.2): its name (none when empty), target code, value type, channel
/// flags and payload words.
#[derive(Debug, Clone)]
pub struct ElementSpec {
    pub name: String,
    pub target: u16,
    pub kind: u16,
    pub flags: u32,
    pub words: Vec<WordSpec>,
}

/// A payload word.
#[derive(Debug, Clone)]
pub enum WordSpec {
    /// 0, not relocated.
    Zero,
    /// An f32 constant.
    Value(f32),
    /// A kind-0 offset to a curve.
    Curve(CurveSpec),
    /// A kind-0 offset to constant floats (type 7).
    Floats(Vec<f32>),
    /// A kind-0 offset to a type-7 track: start, end, and its values (3 or 4 per frame).
    Track {
        start: f32,
        end: f32,
        values: Vec<f32>,
    },
    /// A word as it is, not relocated.
    Word(u32),
    /// A kind-0 offset to bytes (type 8).
    Bytes(Vec<u8>),
}

/// A curve (survey §9.3). Each key is (frame, value, in-slope, out-slope) as the format stores
/// them: f32 bits in the float formats, integers in the others.
#[derive(Debug, Clone)]
pub struct CurveSpec {
    pub start: f32,
    pub end: f32,
    pub repeat: [u8; 2],
    pub index: u16,
    pub interpolation: u8,
    pub format: u8,
    pub scale: f32,
    pub offset: f32,
    pub frame_scale: f32,
    pub keys: Vec<[u32; 4]>,
    /// The segments after this one (older versions only, survey §13.1): each written with its
    /// own start, end, interpolation, format, scales and keys; format 8 is a constant, the f32
    /// bits of its value in its one key's value.
    pub segments: Vec<CurveSpec>,
}

impl CurveSpec {
    /// A curve of f32 keys (format 0) from `keys` (frame, value, in-slope, out-slope).
    pub fn floats(start: f32, end: f32, interpolation: u8, keys: &[[f32; 4]]) -> CurveSpec {
        CurveSpec {
            start,
            end,
            repeat: [0, 0],
            index: 0,
            interpolation,
            format: 0,
            scale: 1.0,
            offset: 0.0,
            frame_scale: 1.0,
            keys: keys.iter().map(|k| k.map(f32::to_bits)).collect(),
            segments: Vec::new(),
        }
    }
}

/// The bytes of one key of `format` (survey §9.3).
pub fn key_bytes(format: u8, [frame, value, a, b]: [u32; 4]) -> Vec<u8> {
    let w = |v: u32| v.to_le_bytes().to_vec();
    let h = |v: u32| (v as u16).to_le_bytes().to_vec();
    match format {
        0 => [w(frame), w(value), w(a), w(b)].concat(),
        1 => [w(frame & 0xFFF | value << 12), h(a), h(b)].concat(),
        2 => {
            let slopes = a & 0xFFF | (b & 0xFFF) << 12;
            [
                vec![frame as u8],
                h(value),
                slopes.to_le_bytes()[..3].to_vec(),
            ]
            .concat()
        }
        3 => [w(frame), w(value), w(a)].concat(),
        4 => [h(frame), h(value), h(a)].concat(),
        5 => w(frame & 0xFF | (value & 0xFFF) << 8 | (a & 0xFFF) << 20),
        6 => [w(frame), w(value)].concat(),
        7 => w(frame & 0xFFF | value << 12),
        _ => panic!("key format {format}"),
    }
}

/// A light (survey §8.1): the 52-byte type 2 holds `colors[0]` at +44; types 9 to 11 are 108
/// bytes with four colours, a direction, and (with bit 1 of `flags[1]`) attenuation and names.
#[derive(Debug, Clone)]
pub struct LightSpec {
    pub name: String,
    pub kind: u8,
    pub flags: [u8; 2],
    pub position: [f32; 3],
    pub colors: Vec<u32>,
    pub direction: [f32; 3],
    pub distance: (f32, f32),
    /// The names at +92, +96 and, in type 11, +100, +104.
    pub tables: Vec<String>,
}

/// A fog (survey §8.1), 64 bytes.
#[derive(Debug, Clone)]
pub struct FogSpec {
    pub name: String,
    pub kind: u8,
    pub flags: u8,
    pub color: [u8; 4],
    pub start: f32,
    pub end: f32,
    pub density: f32,
}

/// A shader item (survey §8.3) and the `DVLB` it points to.
#[derive(Debug, Clone)]
pub struct ShaderSpec {
    pub name: String,
    pub vertex: u16,
    pub geometry: i16,
    pub dvlb: Vec<u8>,
}

/// A `DVLB` of one `DVLP` and one `DVLE`, with the given label and uniform names (the PICA
/// shader binary that `citrustool-model` reads).
pub fn dvlb(labels: &[&str], uniforms: &[&str]) -> Vec<u8> {
    let mut symbols = Vec::new();
    let mut at = |s: &str| {
        let k = symbols.len() as u32;
        symbols.extend(s.as_bytes());
        symbols.push(0);
        k
    };
    let label_names: Vec<u32> = labels.iter().map(|s| at(s)).collect();
    let uniform_names: Vec<u32> = uniforms.iter().map(|s| at(s)).collect();
    let mut b = Vec::new();
    let w = |b: &mut Vec<u8>, v: u32| b.extend(v.to_le_bytes());
    // DVLB: one DVLE, which follows the 0x30-byte DVLP
    b.extend(b"DVLB");
    w(&mut b, 1);
    w(&mut b, 12 + 0x30);
    // DVLP: the code (2 words) at +0x20, the descriptors (1) at +0x28
    let mut dvlp = vec![0u8; 0x30];
    dvlp[..4].copy_from_slice(b"DVLP");
    for (at, v) in [(8, 0x20u32), (0xC, 2), (0x10, 0x28), (0x14, 1)] {
        dvlp[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    b.extend(dvlp);
    let dvle = b.len();
    let labels_at = 0x40u32;
    let uniforms_at = labels_at + 16 * labels.len() as u32;
    let symbols_at = uniforms_at + 8 * uniforms.len() as u32;
    b.extend(b"DVLE");
    for v in [
        0x1002,
        0,
        0,
        0,
        0,
        0,
        0,
        labels_at,
        labels.len() as u32,
        0,
        0,
        uniforms_at,
        uniforms.len() as u32,
        symbols_at,
        symbols.len() as u32,
    ] {
        w(&mut b, v);
    }
    b.resize(dvle + 0x40, 0);
    for (i, n) in label_names.iter().enumerate() {
        for v in [0x10000 + i as u32, 0, u32::MAX, *n] {
            w(&mut b, v);
        }
    }
    for (i, n) in uniform_names.iter().enumerate() {
        w(&mut b, *n);
        b.extend((i as u16).to_le_bytes());
        b.extend((i as u16).to_le_bytes());
    }
    b.extend(&symbols);
    b
}

/// A model (survey §5.1).
#[derive(Debug, Clone, Default)]
pub struct ModelSpec {
    pub name: String,
    pub materials: Vec<MaterialSpec>,
    /// Sorted by layer.
    pub meshes: Vec<MeshSpec>,
    pub bones: Vec<BoneSpec>,
    /// The names of the visibility bits.
    pub groups: Vec<String>,
    /// The visibility bits stored clear (a mesh on one is not drawn); every other bit is set.
    pub hidden: Vec<u16>,
}

/// A model material and its parameters (survey §5.1 and §6).
#[derive(Debug, Clone)]
pub struct MaterialSpec {
    pub name: String,
    /// The texture of unit 0.
    pub texture: Option<String>,
    /// Emission, ambient, diffuse, specular 0 and 1 (RGBA words, R in the low byte).
    pub colors: [u32; 5],
    pub constants: [u32; 6],
    pub blend_color: u32,
    /// The +192 selector.
    pub selector: u32,
    /// Per stage: sources, operands, combine, scale (registers 0x0C0 + 0, 1, 2, 4).
    pub stages: [[u32; 4]; 6],
    /// Register 0x0E0, 0x0FD, 0x100, 0x101, 0x104, 0x107 and 0x040.
    pub update: u32,
    pub buffer: u32,
    pub color_op: u32,
    pub blend: u32,
    pub alpha_test: u32,
    pub depth: u32,
    pub cull: u32,
    /// Register 0x083 of unit 0: wrap and filter.
    pub sampling: u32,
    /// The six (LUT set, sampler) name pairs.
    pub luts: [Option<(String, String)>; 6],
    /// Its flags: which lights and whether fog change its colour.
    pub flags: u16,
    /// How the fragment light uses them.
    pub light: crate::material::H3dFragmentLight,
    /// Whether the list also sets the blend colour (register 0x103).
    pub blend_register: bool,
    /// Texture coordinates 0 to 2; one of scale 0 is unused.
    pub coords: [CoordSpec; 3],
    /// Whether the list holds the coordinates' matrices and sources (uniforms 10 to 19), as
    /// every file's does.
    pub uniforms: bool,
}

/// A texture coordinate record: style, mapping, scale, rotation and translation, and the mesh's
/// set it comes from (or 3 to 5 for what the game makes).
#[derive(Debug, Clone, Copy, Default)]
pub struct CoordSpec {
    pub style: u8,
    pub mapping: u8,
    pub scale: [f32; 2],
    pub rotation: f32,
    pub translation: [f32; 2],
    pub source: f32,
}

impl CoordSpec {
    /// Untouched coordinates of set `source`.
    pub fn plain(source: f32) -> CoordSpec {
        CoordSpec {
            scale: [1.0; 2],
            source,
            ..CoordSpec::default()
        }
    }

    /// The matrix by the Maya formula, two rows of (x, y, offset): all these specs are style 0.
    pub fn rows(&self) -> [[f32; 3]; 2] {
        assert_eq!(self.style, 0);
        let ([sx, sy], [tx, ty]) = (self.scale, self.translation);
        let (sin, cos) = self.rotation.sin_cos();
        [
            [sx * cos, -sx * sin, sx * (0.5 * sin - 0.5 * cos + 0.5 - tx)],
            [sy * sin, sy * cos, sy * (-0.5 * sin - 0.5 * cos + 0.5 - ty)],
        ]
    }
}

impl Default for MaterialSpec {
    fn default() -> MaterialSpec {
        // a stage that hands on what it gets: sources previous, combine replace
        let pass = [0x0FFF_0FFF, 0, 0, 0];
        MaterialSpec {
            name: "mat".into(),
            texture: None,
            colors: [0; 5],
            constants: [0; 6],
            blend_color: 0,
            selector: 0,
            stages: [pass; 6],
            update: 0,
            buffer: 0,
            color_op: 0,
            blend: 0,
            alpha_test: 0,
            depth: 0,
            cull: 0,
            sampling: 0,
            luts: Default::default(),
            flags: 0,
            light: Default::default(),
            blend_register: false,
            coords: [CoordSpec::default(); 3],
            uniforms: false,
        }
    }
}

/// A mesh with one submesh (survey §5.2). Positions are shorts × `scale` + `offset`.
#[derive(Debug, Clone, Default)]
pub struct MeshSpec {
    pub material: u16,
    pub group: u16,
    pub layer: u8,
    pub positions: Vec<[i16; 3]>,
    pub scale: f32,
    pub offset: [f32; 3],
    /// Float texture coordinates (v4); empty for none.
    pub uvs: Vec<[f32; 2]>,
    /// The same of the third set (v6).
    pub third_uvs: Vec<[f32; 2]>,
    /// Two bone indices per vertex (v7, ubyte); empty for none.
    pub bones: Vec<[u8; 2]>,
    /// Two weights per vertex (v8, ubyte × 0.01); empty for none.
    pub weights: Vec<[u8; 2]>,
    /// Normals (v1, signed bytes × 1/127); empty for none.
    pub normals: Vec<[i8; 3]>,
    /// Four bytes of padding at the end of each vertex (component order nibble 12).
    pub padding: bool,
    /// A fixed colour (v3).
    pub color: Option<[f32; 4]>,
    pub skinning: u16,
    pub palette: Vec<u16>,
    pub indices: Vec<u16>,
    /// Further submeshes (same skinning and palette), each drawing its own index list.
    pub parts: Vec<Vec<u16>>,
    /// 16-bit indices (relocation flag 39) rather than 8-bit (flag 40).
    pub wide: bool,
    /// Primitive mode (register 0x25E bits 8–9).
    pub mode: u8,
}

/// A bone (survey §7.1).
#[derive(Debug, Clone, Default)]
pub struct BoneSpec {
    pub name: String,
    pub parent: Option<u16>,
    pub flags: u32,
    pub scale: [f32; 3],
    pub rotation: [f32; 3],
    pub translation: [f32; 3],
    pub inverse: [[f32; 4]; 3],
}

/// A lookup-table item (survey §7.2): samplers of 256 data words each.
#[derive(Debug, Clone, Default)]
pub struct LutSpec {
    pub name: String,
    pub samplers: Vec<(String, Vec<u32>)>,
    /// Whether the tables cover 0 to 1 only.
    pub absolute: bool,
}

/// A float as the GPU's 24-bit float (1 sign, 7 exponent, 16 mantissa bits).
pub fn f24(v: f32) -> u32 {
    if v == 0.0 {
        return 0;
    }
    let b = v.to_bits();
    let sign = b >> 31;
    let exp = ((b >> 23) & 0xFF) as i32 - 127 + 63;
    assert!((1..128).contains(&exp), "{v} has no 24-bit float");
    sign << 23 | (exp as u32) << 16 | (b & 0x7F_FFFF) >> 7
}

/// The main section, the strings, the command lists and the data being built, with the
/// relocations: (source, kind, byte position).
#[derive(Default)]
struct Out {
    /// Each mesh's index buffer as written: data offset, index count, 16-bit.
    index_buffers: Vec<(u32, u32, bool)>,
    main: Vec<u8>,
    strings: Vec<u8>,
    commands: Vec<u32>,
    data: Vec<u8>,
    relocs: Vec<(u32, u32, u32)>,
    addresses: u16,
}

impl Out {
    fn text(&mut self, s: &str) -> u32 {
        let at = self.strings.len() as u32;
        self.strings.extend(s.as_bytes());
        self.strings.push(0);
        at
    }

    fn alloc(&mut self, n: usize) -> usize {
        self.main.resize(self.main.len().next_multiple_of(4), 0);
        let at = self.main.len();
        self.main.resize(at + n, 0);
        at
    }

    fn put(&mut self, at: usize, v: u32) {
        put(&mut self.main, at, v);
    }

    fn put16(&mut self, at: usize, v: u16) {
        self.main[at..at + 2].copy_from_slice(&v.to_le_bytes());
    }

    fn floats(&mut self, at: usize, v: &[f32]) {
        for (i, x) in v.iter().enumerate() {
            self.put(at + 4 * i, x.to_bits());
        }
    }

    /// A kind-0 offset into main at `at`.
    fn offset(&mut self, at: usize, target: usize) {
        self.put(at, target as u32);
        self.relocs.push((0, 0, at as u32));
    }

    /// A kind-1 name at `at`.
    fn name(&mut self, at: usize, s: &str) {
        let t = self.text(s);
        self.put(at, t);
        self.relocs.push((0, 1, at as u32));
    }

    /// A name tree of `names.len() + 1` nodes; where it starts.
    fn tree(&mut self, names: &[&str]) -> usize {
        let at = self.alloc((names.len() + 1) * 12);
        self.put(at, u32::MAX);
        for (i, n) in names.iter().enumerate() {
            let node = at + (i + 1) * 12;
            self.put(node, i as u32);
            self.name(node + 8, n);
        }
        at
    }

    /// A dict at `at`: kind-0 offset, count and tree (none when empty).
    fn dict(&mut self, at: usize, items: usize, names: &[&str]) {
        self.put(at + 4, names.len() as u32);
        if !names.is_empty() {
            self.offset(at, items);
            let tree = self.tree(names);
            self.offset(at + 8, tree);
        }
    }

    /// A command list of (value, register, extra values) as a kind-2 list at `at` (with its
    /// word count after it); `relocate` gives the GPU kind for the first value of a command.
    fn list(&mut self, at: usize, cmds: &[Cmd]) {
        let start = self.commands.len() as u32 * 4;
        for c in cmds {
            let extra = c.extra.len() as u32;
            if let Some(kind) = c.relocate {
                self.relocs.push((2, kind, self.commands.len() as u32 * 4));
                self.addresses += 1;
            }
            self.commands.push(c.value);
            self.commands
                .push(u32::from(c.register) | 0xF << 16 | extra << 20 | u32::from(c.seq) << 31);
            self.commands.extend(&c.extra);
            if extra % 2 == 1 {
                self.commands.push(0);
            }
        }
        let words = self.commands.len() as u32 - start / 4;
        self.put(at, start);
        self.put(at + 4, words);
        self.relocs.push((0, 2, at as u32));
    }
}

struct Cmd {
    value: u32,
    register: u16,
    extra: Vec<u32>,
    seq: bool,
    relocate: Option<u32>,
}

fn cmd(register: u16, value: u32) -> Cmd {
    Cmd {
        value,
        register,
        extra: Vec::new(),
        seq: false,
        relocate: None,
    }
}

fn upload(index: u32, words: &[u32]) -> [Cmd; 2] {
    [
        cmd(0x2C0, 0x8000_0000 | index),
        Cmd {
            extra: words[1..].to_vec(),
            ..cmd(0x2C1, words[0])
        },
    ]
}

/// A BCH of `compat` with `textures` (as [`bch_with`]) and the models and lookup tables of
/// `scene`, laid out as survey B measured each compat value: the 44-byte model material in 0x21
/// and 0x22 and the 88-byte one (inline sampler records) elsewhere, the 0x04 model with one
/// 8-byte pair less from +104, and each compat value's relocation flags (table 3) for texture,
/// vertex and index addresses. The material parameters are 0x22's in every compat value.
pub fn scene(
    compat: u8,
    slots: usize,
    textures: &[(&str, u16, u16, u8, u8)],
    scene: &Scene,
) -> Vec<u8> {
    assert!(slots > 4, "the lookup-table slot is the fifth");
    let len = crate::header_len(compat).expect("a known compat") as usize;
    let modern = compat >= 0x21;
    assert!(
        slots > 7 || (scene.lights.is_empty() && scene.fogs.is_empty()),
        "lights and fog are the sixth and eighth slots"
    );
    assert!(
        scene
            .animations
            .iter()
            .all(|a| (8..14).contains(&a.slot) && usize::from(a.slot) < slots),
        "animations are slots 8 to 13"
    );
    let n = textures.len();
    let mut o = Out::default();

    // strings: the texture names first, each NUL-terminated
    let names: Vec<u32> = textures.iter().map(|(name, ..)| o.text(name)).collect();
    let materials: Vec<&MaterialSpec> = scene.models.iter().flat_map(|m| &m.materials).collect();
    let mut slot_names: Vec<Vec<&str>> = vec![Vec::new(); slots];
    slot_names[0] = scene.models.iter().map(|m| m.name.as_str()).collect();
    slot_names[1] = materials.iter().map(|m| m.name.as_str()).collect();
    slot_names[2] = scene.shaders.iter().map(|l| l.name.as_str()).collect();
    slot_names[4] = scene.luts.iter().map(|l| l.name.as_str()).collect();
    if slots > 7 {
        slot_names[5] = scene.lights.iter().map(|l| l.name.as_str()).collect();
        slot_names[7] = scene.fogs.iter().map(|l| l.name.as_str()).collect();
    }
    for a in &scene.animations {
        slot_names[usize::from(a.slot)].push(a.name.as_str());
    }

    // main: the content header, a name tree per slot (slot 0's right after it), the texture
    // slot's pointer table and its items
    o.main = vec![0u8; slots * 12];
    let mut trees = vec![0u32; slots];
    for (k, tree) in trees.iter_mut().enumerate() {
        *tree = o.main.len() as u32;
        let count = if k == 3 { n } else { slot_names[k].len() };
        let start = o.main.len();
        o.main.resize(start + (count + 1) * 12, 0);
        // the root: no name of its own
        put(&mut o.main, start, u32::MAX);
        for i in 0..count {
            let node = start + (i + 1) * 12;
            put(&mut o.main, node, i as u32);
            if k == 3 {
                put(&mut o.main, node + 8, names[i]);
                o.relocs.push((0, 1, (node + 8) as u32));
            } else {
                let name = slot_names[k][i];
                o.name(node + 8, name);
            }
        }
    }
    let table = o.main.len();
    o.main.resize(table + n * 4, 0);
    let items = o.main.len();
    o.main.resize(items + n * 32, 0);
    let mut tables = vec![0usize; slots];
    tables[3] = table;
    for (k, &tree) in trees.iter().enumerate() {
        let at = k * 12;
        let count = if k == 3 { n } else { slot_names[k].len() };
        if count > 0 {
            put(&mut o.main, at + 4, count as u32);
        }
        if k == 3 && count > 0 {
            put(&mut o.main, at, table as u32);
        }
        // 0x04, 0x07 and 0x08 relocate every pointer table, the later ones used ones only
        if (k == 3 && count > 0) || matches!(compat, 0x04 | 0x07 | 0x08) {
            o.relocs.push((0, 0, at as u32));
        }
        put(&mut o.main, at + 8, tree);
        o.relocs.push((0, 0, (at + 8) as u32));
    }

    // the data, each texture 0x80-aligned, and the command lists that name it
    let address_kind = match compat {
        0x04 => 3,
        0x07 => 4,
        _ => 5,
    };
    for (i, &(_, width, height, format, levels)) in textures.iter().enumerate() {
        o.data.resize(o.data.len().next_multiple_of(0x80), 0);
        let address = o.data.len() as u32;
        let size = size_of(width, height, format, levels) as usize;
        let cube = scene.cubes.contains(&i);
        let faces = if cube { 6 } else { 1 };
        o.data
            .extend((0..size * faces).map(|j| (j * 31 + i * 7 + j / 64 + j / size) as u8));
        let item = items + i * 32;
        put(&mut o.main, table + i * 4, item as u32);
        o.relocs.push((0, 0, (table + i * 4) as u32));
        for (unit, regs) in [
            [0x082, 0x084, 0x085, 0x08E],
            [0x092, 0x094, 0x095, 0x096],
            [0x09A, 0x09C, 0x09D, 0x09E],
        ]
        .iter()
        .enumerate()
        {
            let mut cmds = vec![cmd(regs[0], u32::from(width) << 16 | u32::from(height))];
            if compat >= 0x08 {
                cmds.push(cmd(regs[1], u32::from(levels - 1) << 16));
            }
            cmds.push(Cmd {
                relocate: Some(address_kind),
                ..cmd(regs[2], address)
            });
            if cube && unit == 0 {
                // 0x07 relocates faces 1–5 by another GPU flag into the data than 0x085's
                let face_kind = if compat == 0x07 { 5 } else { address_kind };
                for k in 1..6u32 {
                    cmds.push(Cmd {
                        relocate: Some(face_kind),
                        ..cmd(0x085 + k as u16, address + k * size as u32)
                    });
                }
            }
            cmds.push(cmd(regs[3], u32::from(format)));
            o.list(item + unit * 8, &cmds);
        }
        o.main[item + 24] = format;
        o.main[item + 25] = levels;
        put(&mut o.main, item + 28, names[i]);
        o.relocs.push((0, 1, (item + 28) as u32));
    }

    // models, material parameters and lookup tables
    if !scene.models.is_empty()
        || !scene.luts.is_empty()
        || !scene.lights.is_empty()
        || !scene.fogs.is_empty()
        || !scene.shaders.is_empty()
        || !scene.animations.is_empty()
    {
        let mut params = Vec::new();
        for (k, count) in [
            (0, scene.models.len()),
            (1, materials.len()),
            (2, scene.shaders.len()),
            (4, scene.luts.len()),
            (5, scene.lights.len()),
            (7, scene.fogs.len()),
            (8, anim_count(scene, 8)),
            (9, anim_count(scene, 9)),
            (10, anim_count(scene, 10)),
            (11, anim_count(scene, 11)),
            (12, anim_count(scene, 12)),
            (13, anim_count(scene, 13)),
        ] {
            if count == 0 {
                continue;
            }
            tables[k] = o.alloc(count * 4);
            o.offset(k * 12, tables[k]);
        }
        // the parameters first, so that model materials can point at them
        for (i, m) in materials.iter().enumerate() {
            let at = o.alloc(if compat == 0x04 { 264 } else { 272 });
            o.offset(tables[1] + 4 * i, at);
            write_params(&mut o, compat, at, m);
            params.push(at);
        }
        let mut next = 0;
        for (i, model) in scene.models.iter().enumerate() {
            let at = o.alloc(if compat == 0x04 { 144 } else { 152 });
            o.offset(tables[0] + 4 * i, at);
            let own = &params[next..next + model.materials.len()];
            next += model.materials.len();
            write_model(&mut o, compat, at, model, own);
        }
        for (i, lut) in scene.luts.iter().enumerate() {
            let at = o.alloc(12);
            o.offset(tables[4] + 4 * i, at);
            let samplers = o.alloc(16 * lut.samplers.len());
            o.put(at + 4, lut.samplers.len() as u32);
            if !lut.samplers.is_empty() {
                o.offset(at, samplers);
            }
            o.name(at + 8, &lut.name);
            for (j, (name, words)) in lut.samplers.iter().enumerate() {
                let s = samplers + 16 * j;
                o.put(s, u32::from(lut.absolute));
                o.list(
                    s + 4,
                    &[Cmd {
                        extra: words[1..].to_vec(),
                        ..cmd(0x1C8, words[0])
                    }],
                );
                o.name(s + 12, name);
            }
        }
        for (i, light) in scene.lights.iter().enumerate() {
            let at = o.alloc(if light.kind == 2 { 52 } else { 108 });
            o.offset(tables[5] + 4 * i, at);
            write_light(&mut o, at, light);
        }
        for (i, fog) in scene.fogs.iter().enumerate() {
            let at = o.alloc(64);
            o.offset(tables[7] + 4 * i, at);
            write_fog(&mut o, at, fog);
        }
        for (i, shader) in scene.shaders.iter().enumerate() {
            let at = o.alloc(44);
            o.offset(tables[2] + 4 * i, at);
            let binary = o.alloc(shader.dvlb.len());
            o.main[binary..binary + shader.dvlb.len()].copy_from_slice(&shader.dvlb);
            o.offset(at, binary);
            o.put(at + 4, shader.dvlb.len() as u32);
            o.put16(at + 32, shader.vertex);
            o.put16(at + 34, shader.geometry as u16);
            o.name(at + 40, &shader.name);
        }
        for slot in 8..14u8 {
            for (i, a) in scene
                .animations
                .iter()
                .filter(|a| a.slot == slot)
                .enumerate()
            {
                let size = match slot {
                    9 => 32,
                    11 => 40,
                    12 => 36,
                    _ => 24,
                };
                let at = o.alloc(size);
                o.offset(tables[usize::from(slot)] + 4 * i, at);
                write_animation(&mut o, compat, at, a);
            }
        }
    }

    // the flag-4 words: the extended data starts at the data end padded to 0x80, and the data
    // itself starts on a 0x80 boundary
    let data_len = o.data.len() as u32;
    let ext_start = data_len.next_multiple_of(0x80);
    for &p in &scene.data_pointers {
        assert!(compat == 0x22, "flag 4 is 0x22's");
        let value = match p {
            DataPointer::Data(k) => k,
            DataPointer::DataEnd => data_len,
            DataPointer::PastDataEnd(k) => {
                assert!(data_len + k < ext_start, "a pointer into the padding");
                data_len + k
            }
            DataPointer::Extended(k) => {
                assert!(
                    k < scene.extended.len() as u32,
                    "a pointer into the extended data"
                );
                ext_start + k
            }
        };
        let at = o.alloc(4);
        o.put(at, value);
        o.relocs.push((0, 4, at as u32));
    }
    for &mesh in &scene.index_pairs {
        // 0x22: flag 7 (16-bit) and 8 (8-bit); 0x08: flag 8 (16-bit) and 9 (8-bit), survey §13.7
        let (wide_flag, narrow_flag) = match compat {
            0x22 => (7, 8),
            0x08 => (8, 9),
            _ => panic!("index pairs are 0x22's and 0x08's"),
        };
        let (offset, count, wide) = o.index_buffers[mesh];
        let at = o.alloc(8);
        o.put(at, offset);
        o.put(at + 4, count);
        o.relocs
            .push((0, if wide { wide_flag } else { narrow_flag }, at as u32));
    }
    o.commands.extend(&scene.raw_commands);

    let commands: Vec<u8> = o.commands.iter().flat_map(|w| w.to_le_bytes()).collect();
    let reloc: Vec<u8> = o
        .relocs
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
    let main_at = place(&mut out, &o.main, 1);
    let strings_at = place(&mut out, &o.strings, 4);
    let commands_at = place(&mut out, &commands, 4);
    let data_at = place(&mut out, &o.data, 0x80);
    let ext_at = if scene.extended.is_empty() {
        (out.len() as u32, 0)
    } else {
        assert!(modern, "the extended data is 0x21's and 0x22's");
        place(&mut out, &scene.extended, 0x80)
    };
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
    if len >= 0x3C {
        // flags 1, and the address count
        out[len - 4..len - 2].copy_from_slice(&1u16.to_le_bytes());
        out[len - 2..len].copy_from_slice(&o.addresses.to_le_bytes());
    }
    out
}

/// The 272-byte material parameters (survey §6); in 0x04 the 264-byte form (survey §13.6):
/// 0x22's +12…+207 4 bytes earlier, +212 on 8 bytes earlier, no kind-3 copy of the list.
fn write_params(o: &mut Out, compat: u8, at: usize, m: &MaterialSpec) {
    let old = compat == 0x04;
    // where 0x22's offset `x` lies in this compat value
    let f = |x: usize| match (old, x) {
        (false, _) | (true, 0..12) => at + x,
        (true, 12..208) => at + x - 4,
        (true, _) => at + x - 8,
    };
    for (i, c) in m.colors.iter().enumerate() {
        o.put(f(88) + 4 * i, *c);
    }
    for (i, c) in m.constants.iter().enumerate() {
        o.put(f(108) + 4 * i, *c);
    }
    o.put(f(132), m.blend_color);
    o.floats(f(136), &[1.0]);
    // 0x04 has them before what moves
    let flags = if old { at } else { at + 4 };
    o.main[flags..flags + 2].copy_from_slice(&m.flags.to_le_bytes());
    o.main[flags + 2] = m.light.flags;
    let light = [0, m.light.fresnel, m.light.bump, m.light.bump_unit];
    o.put(f(164), u32::from_le_bytes(light));
    o.put(f(176), m.light.inputs);
    o.put(f(184), m.light.scales);
    for (i, register) in [0x1D0u32, 0x1D1, 0x1D2].into_iter().enumerate() {
        o.put(f(172) + 8 * i, register | 0xF << 16);
    }
    o.put(f(192), m.selector);
    let mut cmds = vec![cmd(0x040, m.cull)];
    for (s, stage) in m.stages.iter().enumerate() {
        let first = [0xC0u16, 0xC8, 0xD0, 0xD8, 0xF0, 0xF8][s];
        let constant = m.constants[(m.selector >> (4 * s) & 0xF).min(5) as usize];
        cmds.push(Cmd {
            extra: vec![stage[1], stage[2], constant, stage[3]],
            seq: true,
            ..cmd(first, stage[0])
        });
    }
    cmds.extend([
        cmd(0x0E0, m.update),
        cmd(0x0FD, m.buffer),
        cmd(0x100, m.color_op),
        cmd(0x101, m.blend),
        cmd(0x104, m.alpha_test),
        cmd(0x107, m.depth),
    ]);
    if m.blend_register {
        cmds.push(cmd(0x103, m.blend_color));
    }
    for (i, c) in m.coords.iter().enumerate() {
        let record = f(12) + 24 * i;
        o.put(record, u32::from(c.style) << 8 | u32::from(c.mapping) << 16);
        o.floats(
            record + 4,
            &[
                c.scale[0],
                c.scale[1],
                c.rotation,
                c.translation[0],
                c.translation[1],
            ],
        );
    }
    if m.uniforms {
        // four numbers each, the last one first
        let words = |v: [f32; 4]| v.map(f32::to_bits).into_iter().rev().collect::<Vec<u32>>();
        let mut rows = Vec::new();
        for (i, c) in m.coords.iter().enumerate() {
            let used = c.scale != [0.0; 2];
            let [u, v] = if used { c.rows() } else { [[0.0; 3]; 2] };
            rows.extend(words([u[0], u[1], 0.0, u[2]]));
            rows.extend(words([v[0], v[1], 0.0, v[2]]));
            if i < 2 {
                rows.extend(words([0.0, 0.0, if used { 1.0 } else { 0.0 }, 0.0]));
            }
        }
        cmds.extend(upload(11, &rows));
        let [a, b] = [m.coords[0].translation, m.coords[1].translation];
        cmds.extend(upload(19, &words([a[0], a[1], b[0], b[1]])));
        let [a, b, c] = m.coords.map(|c| c.source);
        cmds.extend(upload(10, &words([a, b, c, 0.0])));
    }
    o.list(f(200), &cmds);
    if !old {
        // +208: the same list, as a kind-3 offset
        let start = o.main[at + 200..at + 204].to_vec();
        o.main[at + 208..at + 212].copy_from_slice(&start);
        o.relocs.push((0, 3, (at + 208) as u32));
    }
    for (i, pair) in m.luts.iter().enumerate() {
        if let Some((set, sampler)) = pair {
            o.name(f(212) + 4 * i, set);
            o.name(f(236) + 4 * i, sampler);
        }
    }
    o.name(f(264), &m.name);
}

/// A model item and what hangs on it. The 0x04 model has one 8-byte pair less from +104, so
/// its bones, bit set and names lie 8 bytes earlier.
fn write_model(o: &mut Out, compat: u8, at: usize, model: &ModelSpec, params: &[usize]) {
    o.floats(
        at + 4,
        &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
    );
    // model materials: 44 bytes with their sampler records apart (0x21, 0x22), or 88 with
    // the records inline
    let wide = compat < 0x21;
    let size = if wide { 88 } else { 44 };
    let mm = o.alloc(size * model.materials.len());
    let names: Vec<&str> = model.materials.iter().map(|m| m.name.as_str()).collect();
    o.dict(at + 52, mm, &names);
    for (i, m) in model.materials.iter().enumerate() {
        let item = mm + size * i;
        o.offset(item, params[i]);
        o.list(item + 16, &[cmd(0x080, 1), cmd(0x083, m.sampling)]);
        let (records, names) = if wide {
            (item + 24, item + 72)
        } else {
            let records = o.alloc(48);
            o.offset(item + 24, records);
            (records, item + 28)
        };
        // border colours: unit k's is 0xFF00_00k0 + 1
        for k in 0..3 {
            o.put(records + 16 * k + 12, 0xFF00_0001 | (k as u32) << 4);
        }
        if let Some(t) = &m.texture {
            o.name(names, t);
        }
        o.name(names + 12, &m.name);
    }
    // meshes, by layer
    let meshes = o.alloc(56 * model.meshes.len());
    o.put(at + 68, model.meshes.len() as u32);
    if !model.meshes.is_empty() {
        o.offset(at + 64, meshes);
    }
    for layer in 0..4u8 {
        let first = model.meshes.iter().position(|m| m.layer >= layer);
        let last = model.meshes.iter().rposition(|m| m.layer <= layer);
        let (begin, end) = match (first, last) {
            (Some(f), Some(l)) if l >= f => (f, l + 1),
            (Some(f), _) => (f, f),
            (None, _) => (model.meshes.len(), model.meshes.len()),
        };
        if !model.meshes.is_empty() {
            o.offset(at + 72 + 8 * usize::from(layer), meshes + 56 * begin);
            o.offset(at + 76 + 8 * usize::from(layer), meshes + 56 * end);
        }
    }
    for (i, mesh) in model.meshes.iter().enumerate() {
        write_mesh(o, compat, meshes + 56 * i, at, mesh);
    }
    // from +104 on, 0x04 lies 8 bytes earlier
    let k = if compat == 0x04 { 8 } else { 0 };
    // bones (100 bytes)
    let bones = o.alloc(100 * model.bones.len());
    let names: Vec<&str> = model.bones.iter().map(|b| b.name.as_str()).collect();
    o.dict(at + 112 - k, bones, &names);
    for (i, b) in model.bones.iter().enumerate() {
        let item = bones + 100 * i;
        o.put(item, b.flags);
        o.put16(item + 4, b.parent.unwrap_or(0xFFFF));
        o.floats(item + 8, &b.scale);
        o.floats(item + 20, &b.rotation);
        o.floats(item + 32, &b.translation);
        let m: Vec<f32> = b.inverse.iter().flatten().copied().collect();
        o.floats(item + 44, &m);
        o.name(item + 92, &b.name);
    }
    // the visibility bits and their names
    let bits = model.groups.len();
    let set = o.alloc(4 * bits.div_ceil(32));
    o.put(at + 128 - k, bits as u32);
    o.put(at + 136 - k, bits as u32);
    for word in 0..bits.div_ceil(32) {
        let mut value = 0u32;
        for bit in 32 * word..bits.min(32 * word + 32) {
            if !model.hidden.contains(&(bit as u16)) {
                value |= 1 << (bit % 32);
            }
        }
        o.put(set + 4 * word, value);
    }
    if bits > 0 {
        o.offset(at + 124 - k, set);
        let names: Vec<&str> = model.groups.iter().map(String::as_str).collect();
        let tree = o.tree(&names);
        o.offset(at + 140 - k, tree);
    }
    o.name(at + 132 - k, &model.name);
}

/// The GPU relocation kinds (flag − 32) of a compat value's vertex buffer, 16-bit and 8-bit
/// index buffers (survey table 3).
fn mesh_kinds(compat: u8) -> (u32, u32, u32) {
    match compat {
        0x04 => (5, 6, 7),
        0x08 | 0x20 => (7, 8, 9),
        _ => (6, 7, 8),
    }
}

/// A 56-byte mesh with one 52-byte submesh, its vertex buffer and its index buffer.
fn write_mesh(o: &mut Out, compat: u8, at: usize, model: usize, m: &MeshSpec) {
    let (vertex_kind, wide_kind, narrow_kind) = mesh_kinds(compat);
    // the metadata dict: one type-4 entry, the box around the scaled positions as stored
    if !m.positions.is_empty() {
        let scaled: Vec<[f32; 3]> = m
            .positions
            .iter()
            .map(|p| std::array::from_fn(|k| f32::from(p[k]) * m.scale + m.offset[k]))
            .collect();
        let lo: [f32; 3] =
            std::array::from_fn(|k| scaled.iter().fold(f32::MAX, |a, p| a.min(p[k])));
        let hi: [f32; 3] =
            std::array::from_fn(|k| scaled.iter().fold(f32::MIN, |a, p| a.max(p[k])));
        let values = o.alloc(60);
        let mut box_ = Vec::new();
        box_.extend((0..3).map(|k| (lo[k] + hi[k]) / 2.0));
        box_.extend([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        box_.extend((0..3).map(|k| hi[k] - lo[k]));
        o.floats(values, &box_);
        let entry = o.alloc(12);
        o.name(entry, "BoundingBox");
        o.put16(entry + 4, 4);
        o.put16(entry + 6, 15);
        o.offset(entry + 8, values);
        let dict = o.alloc(12);
        o.offset(dict, entry);
        o.put(dict + 4, 1);
        let tree = o.tree(&["BoundingBox"]);
        o.offset(dict + 8, tree);
        o.offset(at + 52, dict);
    }
    o.put16(at, m.material);
    o.put16(at + 4, m.group);
    o.main[at + 7] = m.layer;
    // attributes: (format nibble, input register, bytes per vertex, fixed value)
    let mut attrs: Vec<(u32, u32, usize, Option<[f32; 4]>)> = vec![(2 | 2 << 2, 0, 6, None)];
    if !m.normals.is_empty() {
        attrs.push((2 << 2, 1, 3, None));
    }
    if !m.uvs.is_empty() {
        attrs.push((3 | 1 << 2, 4, 8, None));
    }
    if !m.third_uvs.is_empty() {
        attrs.push((3 | 1 << 2, 6, 8, None));
    }
    if !m.bones.is_empty() {
        attrs.push((1 | 1 << 2, 7, 2, None));
    }
    if !m.weights.is_empty() {
        attrs.push((1 | 1 << 2, 8, 2, None));
    }
    if let Some(c) = m.color {
        attrs.push((3 | 3 << 2, 3, 0, Some(c)));
    }
    // the buffer: the attributes that are not fixed, aligned to their element size
    let mut raw = Vec::new();
    for v in 0..m.positions.len() {
        for p in m.positions[v] {
            raw.extend(p.to_le_bytes());
        }
        if !m.normals.is_empty() {
            raw.extend(m.normals[v].map(|n| n as u8));
        }
        for uvs in [&m.uvs, &m.third_uvs] {
            let Some(uv) = uvs.get(v) else { continue };
            raw.resize(raw.len().next_multiple_of(4), 0);
            raw.extend(uv.iter().flat_map(|c| c.to_le_bytes()));
        }
        if !m.bones.is_empty() {
            raw.extend(m.bones[v]);
        }
        if !m.weights.is_empty() {
            raw.extend(m.weights[v]);
        }
        raw.resize(raw.len().next_multiple_of(4), 0);
        if m.padding {
            raw.extend([0; 4]);
        }
    }
    let stride = raw.len() / m.positions.len().max(1);
    o.data.resize(o.data.len().next_multiple_of(4), 0);
    let buffer = o.data.len() as u32;
    o.data.extend(&raw);
    let count = attrs.len() as u32;
    let (mut low, mut fixed, mut perm, mut order) = (0u32, 0u32, 0u32, 0u32);
    let mut components = 0u32;
    for (i, &(format, input, _, value)) in attrs.iter().enumerate() {
        low |= format << (4 * i);
        perm |= input << (4 * i);
        if value.is_some() {
            fixed |= 1 << i;
        } else {
            order |= (i as u32) << (4 * components);
            components += 1;
        }
    }
    if m.padding {
        // the aligned attributes end on a word: the padding follows at once
        order |= 12 << (4 * components);
        components += 1;
    }
    let mut cmds = vec![
        cmd(0x201, low),
        cmd(0x202, fixed << 16 | (count - 1) << 28),
        cmd(0x2BB, perm),
        cmd(0x2BC, 0),
        cmd(0x200, 0),
        Cmd {
            relocate: Some(vertex_kind),
            ..cmd(0x203, buffer)
        },
        cmd(0x204, order),
        cmd(0x205, (stride as u32) << 16 | components << 28),
    ];
    for (i, &(.., value)) in attrs.iter().enumerate() {
        if let Some([x, y, z, w]) = value {
            let (x, y, z, w) = (f24(x), f24(y), f24(z), f24(w));
            cmds.push(cmd(0x232, i as u32));
            cmds.push(Cmd {
                extra: vec![(z & 0xFFFF) << 16 | y >> 8, (y & 0xFF) << 24 | x],
                seq: true,
                ..cmd(0x233, w << 8 | z >> 16)
            });
        }
    }
    let [ox, oy, oz] = m.offset;
    // c6 = (offset, 1); c7 = (position, normal, raw, colour scale); c8 = (uv0, uv1, uv2, weight)
    let c6 = [1.0f32, oz, oy, ox].map(f32::to_bits);
    cmds.extend(upload(6, &c6));
    // colours by 1 when fixed (as the samples have it), by 1/255 when stored as bytes
    let colour = if m.color.is_some() { 1.0 } else { 1.0 / 255.0 };
    let normal = if m.normals.is_empty() {
        1.0
    } else {
        1.0 / 127.0
    };
    let c78 = [colour, 0.0, normal, m.scale, 0.01, 1.0, 1.0, 1.0].map(f32::to_bits);
    cmds.extend(upload(7, &c78));
    o.list(at + 8, &cmds);
    // the submeshes: the first draws `indices`, each further one a list of `parts`
    let lists: Vec<&Vec<u16>> = std::iter::once(&m.indices).chain(&m.parts).collect();
    let subs = o.alloc(52 * lists.len());
    o.offset(at + 16, subs);
    o.put(at + 20, lists.len() as u32);
    o.offset(at + 44, model);
    for (k, list) in lists.into_iter().enumerate() {
        let sub = subs + 52 * k;
        o.put16(sub, m.skinning);
        o.put16(sub + 2, m.palette.len() as u16);
        for (i, b) in m.palette.iter().enumerate() {
            o.put16(sub + 4 + 2 * i, *b);
        }
        o.data.resize(o.data.len().next_multiple_of(4), 0);
        let indices = o.data.len() as u32;
        if k == 0 {
            o.index_buffers.push((indices, list.len() as u32, m.wide));
        }
        if m.wide {
            o.data.extend(list.iter().flat_map(|i| i.to_le_bytes()));
        } else {
            o.data.extend(list.iter().map(|&i| i as u8));
        }
        o.list(
            sub + 44,
            &[
                Cmd {
                    relocate: Some(if m.wide { wide_kind } else { narrow_kind }),
                    ..cmd(0x227, indices)
                },
                cmd(0x228, list.len() as u32),
                cmd(0x25E, u32::from(m.mode) << 8),
                cmd(0x22F, 1),
            ],
        );
    }
}

/// The model fixture of the tests: two bones (root and arm), a skinned material with a
/// texture, and two meshes (a rigid one on the arm with 16-bit indices, a smooth strip with
/// 8-bit indices and a fixed colour), plus a lookup table.
pub fn model_scene() -> Scene {
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let mut arm_inverse = identity;
    arm_inverse[1][3] = -2.0;
    let material = MaterialSpec {
        name: "skin".into(),
        texture: Some("tex".into()),
        colors: [0, 0xFF33_3333, 0xFF80_4020, 0xFF00_0000, 0xFF00_0000],
        constants: [0xFF00_FF00, 0, 0, 0, 0, 0],
        blend_color: 0x8040_2010,
        // stage 0: texture 0 × primary colour, modulate
        stages: {
            let pass = [0x0FFF_0FFF, 0, 0, 0];
            let mut s = [pass; 6];
            s[0] = [0x0003 | 0x0003 << 16, 0, 1 | 1 << 16, 0];
            s
        },
        alpha_test: 1 | 6 << 4 | 0x20 << 8,
        depth: 1 | 1 << 12,
        cull: 2,
        sampling: 2 | 3 << 12,
        luts: [
            Some(("LutSet".into(), "glow".into())),
            None,
            None,
            None,
            None,
            None,
        ],
        ..MaterialSpec::default()
    };
    let rigid = MeshSpec {
        material: 0,
        group: 1,
        layer: 0,
        positions: vec![[0, 0, 0], [2, 0, 0], [0, 2, 0]],
        scale: 0.5,
        offset: [0.0, 0.0, 0.0],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
        bones: vec![[0, 0]; 3],
        skinning: 2,
        palette: vec![1],
        indices: vec![0, 1, 2],
        wide: true,
        mode: 0,
        ..MeshSpec::default()
    };
    let smooth = MeshSpec {
        material: 0,
        group: 0,
        layer: 1,
        positions: vec![[0, 0, 0], [4, 0, 0], [4, 4, 0], [0, 4, 0]],
        scale: 0.5,
        offset: [0.0, 0.0, 1.0],
        bones: vec![[0, 1]; 4],
        weights: vec![[50, 50], [100, 0], [100, 0], [0, 100]],
        color: Some([0.25, 0.5, 0.75, 1.0]),
        skinning: 1,
        palette: vec![0, 1],
        indices: vec![0, 1, 3, 2],
        wide: false,
        mode: 1,
        ..MeshSpec::default()
    };
    Scene {
        models: vec![ModelSpec {
            name: "thing".into(),
            materials: vec![material],
            meshes: vec![rigid, smooth],
            bones: vec![
                BoneSpec {
                    name: "root".into(),
                    parent: None,
                    flags: 1 << 25 | 1 << 23,
                    scale: [1.0; 3],
                    inverse: identity,
                    ..BoneSpec::default()
                },
                BoneSpec {
                    name: "arm".into(),
                    parent: Some(0),
                    flags: 1 << 25 | 1 << 23,
                    scale: [1.0; 3],
                    translation: [0.0, 2.0, 0.0],
                    inverse: arm_inverse,
                    ..BoneSpec::default()
                },
            ],
            groups: vec!["body".into(), "arm".into()],
            hidden: Vec::new(),
        }],
        luts: vec![LutSpec {
            name: "LutSet".into(),
            samplers: vec![("glow".into(), (0..256u32).map(|i| i * 4095 / 255).collect())],
            absolute: false,
        }],
        ..Scene::default()
    }
}

/// [`model_scene`] as files have their texture coordinates: 0 at rest, 1 moved, 2 not used, and
/// their matrices in the command list.
pub fn placed_scene() -> Scene {
    let mut s = model_scene();
    let m = &mut s.models[0].materials[0];
    m.coords = [
        CoordSpec::plain(0.0),
        CoordSpec {
            translation: [0.5, 0.125],
            ..CoordSpec::plain(1.0)
        },
        CoordSpec::default(),
    ];
    m.uniforms = true;
    s
}

/// [`model_scene`] as a 0x22 BCH with an 8×8 RGBA8 texture "tex".
pub fn bch_model() -> Vec<u8> {
    scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &model_scene())
}

/// One plain triangle "tri" (positions (0, 0, 0), (2, 0, 0), (0, 2, 0); texture coordinates the
/// same halved) with the material "flat": stage 0 takes texture "tex" for colour and alpha, the
/// others hand it on; never culled, depth test and write on, blending off. The twin of the
/// CGFX fixture `citrustool_model::testing::cgfx_triangle`.
pub fn triangle_scene() -> Scene {
    let mut stages = MaterialSpec::default().stages;
    stages[0] = [0x0003 | 0x0003 << 16, 0, 0, 0];
    Scene {
        models: vec![ModelSpec {
            name: "tri".into(),
            materials: vec![MaterialSpec {
                name: "flat".into(),
                texture: Some("tex".into()),
                colors: [0xFF00_0000, 0xFF33_3333, 0xFFFF_FFFF, 0, 0],
                stages,
                blend: 0x0101_0000,
                depth: 1 | 1 << 12,
                sampling: 2 | 4,
                ..MaterialSpec::default()
            }],
            meshes: vec![MeshSpec {
                positions: vec![[0, 0, 0], [4, 0, 0], [0, 4, 0]],
                scale: 0.5,
                uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
                indices: vec![0, 1, 2],
                ..MeshSpec::default()
            }],
            bones: Vec::new(),
            groups: vec!["tri".into()],
            hidden: Vec::new(),
        }],
        ..Scene::default()
    }
}

/// [`triangle_scene`] as a 0x22 BCH with its 8×8 RGBA8 texture "tex".
pub fn bch_triangle() -> Vec<u8> {
    scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &triangle_scene())
}

/// [`triangle_scene`] smoothly skinned (kind 1) to two bones, root and arm (moved by (0, 2, 0)),
/// each vertex with its two bones and weights. The twin of the CGFX fixture
/// `citrustool_model::testing::cgfx_skinned_triangle`.
pub fn skinned_triangle_scene() -> Scene {
    let mut scene = triangle_scene();
    let model = &mut scene.models[0];
    let mesh = &mut model.meshes[0];
    mesh.bones = vec![[0, 1]; 3];
    mesh.weights = vec![[50, 50], [100, 0], [0, 100]];
    mesh.skinning = 1;
    mesh.palette = vec![0, 1];
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let mut arm = identity;
    arm[1][3] = -2.0;
    model.bones = vec![
        BoneSpec {
            name: "root".into(),
            scale: [1.0; 3],
            inverse: identity,
            ..BoneSpec::default()
        },
        BoneSpec {
            name: "arm".into(),
            parent: Some(0),
            scale: [1.0; 3],
            translation: [0.0, 2.0, 0.0],
            inverse: arm,
            ..BoneSpec::default()
        },
    ];
    scene
}

/// [`skinned_triangle_scene`] as a 0x22 BCH with its texture "tex".
pub fn bch_skinned_triangle() -> Vec<u8> {
    scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &skinned_triangle_scene())
}

fn anim_count(scene: &Scene, slot: u8) -> usize {
    scene.animations.iter().filter(|a| a.slot == slot).count()
}

/// An animation item (survey §9.1), its elements and what their words point to.
fn write_animation(o: &mut Out, compat: u8, at: usize, a: &AnimSpec) {
    o.name(at, &a.name);
    o.floats(at + 8, &[a.frames]);
    let count = a.elements.len() + if a.elements.is_empty() { 0 } else { a.repeat };
    o.put(at + 16, count as u32);
    if !a.textures.is_empty() {
        assert_eq!(a.slot, 9, "only a material animation switches textures");
        let list = o.alloc(4 * a.textures.len());
        for (i, name) in a.textures.iter().enumerate() {
            o.name(list + 4 * i, name);
        }
        o.offset(at + 24, list);
        o.put(at + 28, a.textures.len() as u32);
    }
    if a.elements.is_empty() {
        return;
    }
    let table = o.alloc(4 * count);
    o.offset(at + 12, table);
    for (i, e) in a.elements.iter().enumerate() {
        let el = o.alloc(12 + 4 * e.words.len());
        o.offset(table + 4 * i, el);
        if !e.name.is_empty() {
            o.name(el, &e.name);
        }
        o.put(el + 4, u32::from(e.target) | u32::from(e.kind) << 16);
        o.put(el + 8, e.flags);
        for (k, word) in e.words.iter().enumerate() {
            let w = el + 12 + 4 * k;
            match word {
                WordSpec::Zero => {}
                WordSpec::Value(v) => o.floats(w, &[*v]),
                WordSpec::Word(v) => o.put(w, *v),
                WordSpec::Bytes(v) => {
                    let t = o.alloc(v.len());
                    o.main[t..t + v.len()].copy_from_slice(v);
                    o.offset(w, t);
                }
                WordSpec::Floats(v) => {
                    let t = o.alloc(4 * v.len());
                    o.floats(t, v);
                    o.offset(w, t);
                }
                WordSpec::Track { start, end, values } => {
                    let t = o.alloc(16);
                    o.floats(t, &[*start, *end]);
                    let list = o.alloc(4 * values.len());
                    o.floats(list, values);
                    o.offset(t + 12, list);
                    o.offset(w, t);
                }
                WordSpec::Curve(c) if compat >= 0x21 => {
                    assert!(
                        c.segments.is_empty(),
                        "0x21 and 0x22 curves are one segment"
                    );
                    let t = o.alloc(36);
                    write_curve(o, t, c);
                    o.offset(w, t);
                }
                WordSpec::Curve(c) => {
                    let t = o.alloc(20);
                    write_wrapper(o, t, c);
                    o.offset(w, t);
                }
            }
        }
        if i == 0 {
            for k in 0..a.repeat {
                o.offset(table + 4 * (a.elements.len() + k), el);
            }
        }
    }
}

/// A curve header (36 bytes) and its keys.
fn write_curve(o: &mut Out, at: usize, c: &CurveSpec) {
    o.floats(at, &[c.start, c.end]);
    o.main[at + 8] = c.repeat[0];
    o.main[at + 9] = c.repeat[1];
    o.put16(at + 10, c.index);
    o.main[at + 12] = c.interpolation;
    o.main[at + 13] = c.format;
    o.put16(at + 14, c.keys.len() as u16);
    let span = c.end - c.start;
    let inverse = if span == 0.0 { 0.0 } else { 1.0 / span };
    o.floats(at + 16, &[c.scale, c.offset, c.frame_scale, inverse]);
    let bytes: Vec<u8> = c
        .keys
        .iter()
        .flat_map(|k| key_bytes(c.format, *k))
        .collect();
    let keys = o.alloc(bytes.len().max(4));
    o.main[keys..keys + bytes.len()].copy_from_slice(&bytes);
    o.offset(at + 32, keys);
}

/// An older version's curve (survey §13.1): a 20-byte wrapper (start, end, repeat modes, index,
/// a kind-0 offset to the segments and their count) and 32-byte segments, `c` the first and
/// `c.segments` the rest. A segment holds its start and end, interpolation, format, key count,
/// 1 / (end − start), value scale, value offset, frame scale and its keys' offset; format 8
/// holds the f32 of its one key's value at +28 instead.
fn write_wrapper(o: &mut Out, at: usize, c: &CurveSpec) {
    let all: Vec<&CurveSpec> = std::iter::once(c).chain(&c.segments).collect();
    let end = all.last().map_or(c.end, |s| s.end);
    o.floats(at, &[c.start, end]);
    o.main[at + 8] = c.repeat[0];
    o.main[at + 9] = c.repeat[1];
    o.put16(at + 10, c.index);
    let first = o.alloc(32 * all.len());
    o.offset(at + 12, first);
    o.put(at + 16, all.len() as u32);
    for (i, s) in all.into_iter().enumerate() {
        let seg = first + 32 * i;
        o.floats(seg, &[s.start, s.end]);
        o.main[seg + 8] = s.interpolation;
        o.main[seg + 9] = s.format;
        o.put16(seg + 10, s.keys.len() as u16);
        let span = s.end - s.start;
        let inverse = if span == 0.0 { 0.0 } else { 1.0 / span };
        o.floats(seg + 12, &[inverse, s.scale, s.offset, s.frame_scale]);
        if s.format >= 8 {
            o.put(seg + 28, s.keys[0][1]);
            continue;
        }
        let bytes: Vec<u8> = s
            .keys
            .iter()
            .flat_map(|k| key_bytes(s.format, *k))
            .collect();
        let keys = o.alloc(bytes.len().max(4));
        o.main[keys..keys + bytes.len()].copy_from_slice(&bytes);
        o.offset(seg + 28, keys);
    }
}

/// A light item (survey §8.1).
fn write_light(o: &mut Out, at: usize, l: &LightSpec) {
    o.name(at, &l.name);
    o.floats(at + 4, &[1.0; 3]);
    o.floats(at + 28, &l.position);
    o.main[at + 40] = l.kind;
    o.main[at + 41] = l.flags[0];
    o.main[at + 42] = l.flags[1];
    if l.kind == 2 {
        o.put(at + 44, l.colors[0]);
        return;
    }
    for (i, c) in l.colors.iter().enumerate() {
        o.put(at + 48 + 4 * i, *c);
    }
    o.floats(at + 64, &l.direction);
    o.floats(at + 84, &[l.distance.0, l.distance.1]);
    if l.flags[1] & 2 != 0 {
        for (i, t) in l.tables.iter().enumerate() {
            o.name(at + 92 + 4 * i, t);
        }
    }
}

/// A fog item (survey §8.1).
fn write_fog(o: &mut Out, at: usize, f: &FogSpec) {
    o.name(at, &f.name);
    o.floats(at + 4, &[1.0; 3]);
    o.main[at + 40] = f.kind;
    o.main[at + 41] = f.flags;
    o.main[at + 44..at + 48].copy_from_slice(&f.color);
    o.floats(at + 48, &[f.start, f.end, f.density]);
}

/// A scene of lights (a 52-byte colour light, a directional light that is on and one that is off, and a spot with all four table names), one
/// fog and one shader.
pub fn lit_scene() -> Scene {
    Scene {
        lights: vec![
            LightSpec {
                name: "ambient".into(),
                kind: 2,
                flags: [1, 0],
                position: [0.0; 3],
                colors: vec![0xFF40_6080],
                direction: [0.0; 3],
                distance: (0.0, 0.0),
                tables: vec![],
            },
            LightSpec {
                name: "sun".into(),
                kind: 9,
                flags: [1, 0],
                position: [0.0; 3],
                colors: vec![0xFF00_0000, 0xFFFF_FFFF, 0xFF80_8080, 0xFF00_0000],
                direction: [0.0, -1.0, 0.0],
                distance: (0.0, 0.0),
                tables: vec![],
            },
            LightSpec {
                name: "dim".into(),
                kind: 9,
                flags: [0, 0],
                position: [0.0; 3],
                colors: vec![0xFF00_0000, 0xFF10_1010, 0xFF00_0000, 0xFF00_0000],
                direction: [0.0, -1.0, 0.0],
                distance: (1.0, 0.0),
                tables: vec![],
            },
            LightSpec {
                name: "lamp".into(),
                kind: 11,
                flags: [1, 2],
                position: [1.0, 2.0, 3.0],
                colors: vec![0xFF00_0000, 0xFF00_00FF, 0xFFFF_FFFF, 0xFF00_0000],
                direction: [0.0, 0.0, -1.0],
                distance: (25.0, 60.0),
                tables: ["da_in", "da_out", "spot_in", "spot_out"]
                    .map(String::from)
                    .to_vec(),
            },
        ],
        fogs: vec![FogSpec {
            name: "mist".into(),
            kind: 1,
            flags: 0,
            color: [0xFF, 0xFF, 0xFF, 0],
            start: 1000.0,
            end: 5000.0,
            density: 1.0,
        }],
        shaders: vec![ShaderSpec {
            name: "main_shader".into(),
            vertex: 0,
            geometry: -1,
            dvlb: dvlb(&["main", "endmain"], &["iPos.xyz", "cProj"]),
        }],
        ..Scene::default()
    }
}

/// [`lit_scene`] as a 0x22 file with the full 15-slot content header.
pub fn bch_lit() -> Vec<u8> {
    scene(0x22, 15, &[], &lit_scene())
}

/// A material element of `skin` (slot 9).
fn skin(target: u16, kind: u16, flags: u32, words: Vec<WordSpec>) -> ElementSpec {
    ElementSpec {
        name: "skin".into(),
        target,
        kind,
        flags,
        words,
    }
}

/// [`model_scene`] with an animation in each of slots 8 to 13:
/// - `wave` (slot 8, 20 frames): bone `arm` (type 4) turns about z from 0 to π/2, linearly over
///   frames 0 to 20, stays at (0, 2, 0) and keeps its scale (the scale group is absent); bone
///   `root` (type 7) has a rotation track of three frames (the unit quaternion) and a constant
///   translation;
/// - `glow` (slot 9, 10 frames) on material `skin`: constant colour 0's red channel runs from 0 to
///   1 over frames 0 to 10 (target 1, type 5); texture coordinate 0 is scaled by (2, 3) (target
///   19, type 2) and turned in steps (target 20, type 0); the blend colour (target 18) and the
///   texture of unit 0 (target 13, type 6: the second of `other` and `tex`) change too;
/// - `blink` (slot 10): group `body` is drawn in frames 0, 1 and 4 of 0 to 4 (type 8);
/// - `lamp`, `eye` and `haze` in slots 11, 12 and 13, without elements.
pub fn animated_scene() -> Scene {
    let mut scene = model_scene();
    let half_pi = std::f32::consts::FRAC_PI_2;
    let turn = CurveSpec::floats(
        0.0,
        20.0,
        1,
        &[[0.0, 0.0, 0.0, 0.0], [20.0, half_pi, 0.0, 0.0]],
    );
    let red = CurveSpec::floats(0.0, 10.0, 1, &[[0.0, 0.0, 0.0, 0.0], [10.0, 1.0, 0.0, 0.0]]);
    let steps = CurveSpec {
        format: 6,
        interpolation: 0,
        ..CurveSpec::floats(0.0, 10.0, 0, &[[0.0, 0.0, 0.0, 0.0], [5.0, 1.0, 0.0, 0.0]])
    };
    let unit = [0.0, 0.0, 0.0, 1.0];
    scene.animations = vec![
        AnimSpec {
            slot: 8,
            name: "wave".into(),
            frames: 20.0,
            repeat: 0,
            textures: Vec::new(),
            elements: vec![
                ElementSpec {
                    name: "arm".into(),
                    target: 0,
                    kind: 4,
                    // scale group absent; rotation x, y and the translation constant
                    flags: 0x70000 | 1 << 9 | 1 << 10 | 1 << 13 | 1 << 14 | 1 << 15,
                    words: vec![
                        WordSpec::Zero,
                        WordSpec::Zero,
                        WordSpec::Zero,
                        WordSpec::Value(0.0),
                        WordSpec::Value(0.0),
                        WordSpec::Curve(turn),
                        WordSpec::Value(0.0),
                        WordSpec::Value(2.0),
                        WordSpec::Value(0.0),
                    ],
                },
                ElementSpec {
                    name: "root".into(),
                    target: 0,
                    kind: 7,
                    // scale absent, translation constant, rotation a track
                    flags: 1 << 5 | 1,
                    words: vec![
                        WordSpec::Zero,
                        WordSpec::Track {
                            start: 0.0,
                            end: 2.0,
                            values: [unit, unit, unit].concat(),
                        },
                        WordSpec::Floats(vec![0.0, 0.0, 0.0]),
                    ],
                },
            ],
        },
        AnimSpec {
            slot: 9,
            name: "glow".into(),
            frames: 10.0,
            repeat: 0,
            textures: vec!["other".into(), "tex".into()],
            elements: vec![
                // red a curve, green, blue and alpha absent
                skin(
                    1,
                    5,
                    0xE00,
                    vec![
                        WordSpec::Curve(red),
                        WordSpec::Zero,
                        WordSpec::Zero,
                        WordSpec::Zero,
                    ],
                ),
                skin(19, 2, 3, vec![WordSpec::Value(2.0), WordSpec::Value(3.0)]),
                skin(20, 0, 0, vec![WordSpec::Curve(steps)]),
                skin(
                    18,
                    5,
                    0xF,
                    vec![
                        WordSpec::Value(1.0),
                        WordSpec::Value(1.0),
                        WordSpec::Value(1.0),
                        WordSpec::Value(1.0),
                    ],
                ),
                skin(13, 6, 1, vec![WordSpec::Value(1.0)]),
            ],
        },
        AnimSpec {
            slot: 10,
            name: "blink".into(),
            frames: 4.0,
            repeat: 0,
            textures: Vec::new(),
            elements: vec![ElementSpec {
                name: "body".into(),
                target: 0x32,
                kind: 8,
                flags: 0,
                // drawn in frames 0, 1 and 4
                words: vec![
                    WordSpec::Value(4.0),
                    WordSpec::Zero,
                    WordSpec::Bytes(vec![0b1_0011]),
                    WordSpec::Word(5),
                ],
            }],
        },
        AnimSpec {
            slot: 11,
            name: "lamp".into(),
            frames: 1.0,
            repeat: 0,
            textures: Vec::new(),
            elements: vec![],
        },
        AnimSpec {
            slot: 12,
            name: "eye".into(),
            frames: 1.0,
            repeat: 0,
            textures: Vec::new(),
            elements: vec![],
        },
        AnimSpec {
            slot: 13,
            name: "haze".into(),
            frames: 1.0,
            repeat: 0,
            textures: Vec::new(),
            elements: vec![],
        },
    ];
    scene
}

/// [`animated_scene`] as a 0x22 BCH with its texture "tex".
pub fn bch_animated() -> Vec<u8> {
    scene(0x22, 15, &[("tex", 8, 8, 0, 1)], &animated_scene())
}

/// A file of one 256×256 RGBA8 texture and `n` − 1 small ones, every small one made to name
/// the big one: by its pointer-table entry (`shared_item`), or as its own item with the big
/// one's command list (`shared_list`): a file whose items would decode one image `n` times.
pub fn aliased_textures(n: usize, shared_item: bool) -> Vec<u8> {
    let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let put = |b: &mut [u8], at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let mut specs = vec![("big".to_string(), 256u16, 256u16, 0u8, 1u8)];
    specs.extend((1..n).map(|i| (format!("t{i}"), 8, 8, 10, 1)));
    let specs: Vec<(&str, u16, u16, u8, u8)> = specs
        .iter()
        .map(|(a, w, h, f, l)| (a.as_str(), *w, *h, *f, *l))
        .collect();
    let mut b = bch(0x22, &specs);
    let main = crate::header(&b).unwrap().main.offset as usize;
    let table = main + word(&b, main + 3 * 12) as usize;
    let first = word(&b, table);
    for i in 1..n {
        if shared_item {
            put(&mut b, table + 4 * i, first);
        } else {
            let item = main + word(&b, table + 4 * i) as usize;
            for k in [0, 4] {
                let v = word(&b, main + first as usize + k);
                put(&mut b, item + k, v);
            }
            // the big one's format, so the list agrees with the item
            b[item + 24] = 0;
        }
    }
    b
}

/// `b` with item `i` of content slot `slot` pointed at main's last word, so that it alone
/// fails to read.
pub fn break_item(b: &[u8], slot: usize, i: usize) -> Vec<u8> {
    let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let mut b = b.to_vec();
    let h = crate::header(&b).unwrap();
    let main = h.main.offset as usize;
    let table = main + word(&b, main + slot * 12) as usize;
    b[table + 4 * i..table + 4 * i + 4].copy_from_slice(&(h.main.len - 4).to_le_bytes());
    b
}
