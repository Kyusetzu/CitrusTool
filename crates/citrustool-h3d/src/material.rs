//! Materials (survey §5.1, §6 and table 9): the model material and the 272-byte material
//! parameters (slot 1, table 7) it points at.
//!
//! The model material holds the parameters' offset (+0), the texture-unit command list (+16),
//! three 16-byte sampler records (whose +12 word is a unit's border colour), the texture names
//! of units 0–2 and its name. In 0x21 and 0x22 it has 44 bytes: the records lie apart (+24),
//! the names at +28–+36 and +40. In 0x07, 0x08, 0x20 and 0x04 it has 88: the records inline at
//! +24, +40 and +56, the names at +72–+80 and +84.
//!
//! The parameters hold five colours (+88: emission, ambient, diffuse, specular 0 and 1), six
//! constant colours (+108), the blend colour (+132), the constant-colour selector (+192), the
//! command list that sets the combiners and the fragment operations (+200), six LUT-set and six
//! LUT-sampler names (+212, +236) and their name (+264). The stages are read from the list's
//! registers: the selector says only which constant a material animation changes.
//!
//! In 0x04 the parameters have 264 bytes (survey §13.6): 0x22's fields from +12 to +207 lie 4
//! bytes earlier, those from +212 on 8 bytes earlier, and the kind-3 copy of the list is
//! missing. Its constants (+104), blend colour (+128), selector (+188), list (+196), LUT names
//! (+204, +228) and name (+256) are proven; its five colours (+84) only by their bounds, so they
//! are not read.

use crate::H3dError;
use crate::items::{self, Ctx};

/// One combiner stage: the values of its registers (0x0C0 + 8 × stage, + 0x30 past stage 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct H3dStage {
    /// +0: colour and alpha sources.
    pub sources: u32,
    /// +1: colour and alpha operands.
    pub operands: u32,
    /// +2: colour and alpha combine.
    pub combine: u32,
    /// +3: the constant colour (R in the low byte).
    pub constant: u32,
    /// +4: colour and alpha scale.
    pub scale: u32,
}

/// A model material with its parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct H3dMaterial {
    /// The model material's name.
    pub name: String,
    /// The textures of units 0–2, by name.
    pub textures: [Option<String>; 3],
    /// The writes of the texture-unit list (registers 0x080–0x09E).
    pub units: Vec<(u16, u32)>,
    /// The border colours of units 0–2 (sampler record +12).
    pub borders: [u32; 3],
    /// The model material's +4–+12 (slots the runtime fills), as (offset, word).
    pub item_raw: Vec<(u32, u32)>,
    /// The sampler records' words +0, +4 and +8 (`raw`), as (offset in the 48 bytes, word).
    pub records_raw: Vec<(u32, u32)>,
    /// The parameters; None where the compat value's are not read yet (0x04).
    pub params: Option<H3dParams>,
}

/// How a texture coordinate is made (+12, +36, +60): the four bytes and five numbers of its record.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct H3dCoord {
    /// The tool whose formula makes the matrix: 0 Maya, 1 Softimage, 2 3ds Max.
    pub style: u8,
    /// 0 from the mesh, 1 a reflection cube, 2 a reflection sphere, 3 a projection, 4 a shadow.
    pub mapping: u8,
    pub scale: [f32; 2],
    /// In radians.
    pub rotation: f32,
    pub translation: [f32; 2],
}

/// How the fragment light uses its tables (+6, +164 to +167, +176, +184). The tables' names go by
/// pairs: the two distributions, the Fresnel table, then the reflection of red, green and blue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct H3dFragmentLight {
    /// Bit 1 no highlight on faces turned away, 2 and 3 the distributions on, 4 the reflection
    /// on, 5 and 6 each highlight weakened by how light and viewer stand to the surface.
    pub flags: u8,
    /// Bit 0 the Fresnel table feeds the primary colour's alpha, bit 1 the secondary's.
    pub fresnel: u8,
    /// 0 no bump map, 1 a normal map, 2 a tangent map, and the texture unit it is in.
    pub bump: u8,
    pub bump_unit: u8,
    /// What indexes each table and how far its values are scaled: registers 0x1D1 and 0x1D2.
    pub inputs: u32,
    pub scales: u32,
}

/// Material parameters (slot 1).
#[derive(Debug, Clone, PartialEq)]
pub struct H3dParams {
    /// Which lights and whether fog change its colour: bit 0 the fragment light, 4 fog.
    pub flags: u16,
    /// Their own name (+264).
    pub name: String,
    /// Where they lie in main.
    pub at: u32,
    /// Their command list (+200): its start in the command section and its word count.
    pub list: (u32, u32),
    /// Emission, ambient, diffuse, specular 0, specular 1 (R in the low byte); None where they
    /// are not read (0x04, bounds-only).
    pub colors: Option<[u32; 5]>,
    pub constants: [u32; 6],
    pub blend_color: u32,
    /// Nibble k picks stage k's constant (11: a scene colour).
    pub selector: u32,
    pub stages: [H3dStage; 6],
    /// The writes of the parameters' command list (+200).
    pub registers: Vec<(u16, u32)>,
    /// The LUT-set (slot-4 item) names, in the order of [`H3dFragmentLight`].
    pub lut_sets: [Option<String>; 6],
    pub lut_samplers: [Option<String>; 6],
    pub light: H3dFragmentLight,
    pub coords: [H3dCoord; 3],
    /// Parameter fields the survey leaves `raw` or `bounds-only` (+0, +4, the texture-coordinate
    /// records +12–+84, the light-set and fog indices +84, +136–+168, +196, the shader name's
    /// offset +260, +268; in 0x04 +0–+104 with the colours, +132–+164, +192, +252, +260), as
    /// (offset, word).
    pub raw: Vec<(u32, u32)>,
}

impl H3dParams {
    /// The last value the parameters' list writes to `register`.
    pub fn register(&self, register: u16) -> Option<u32> {
        last(&self.registers, register)
    }

    /// The vertex program's number `index` (x, y, z, w) as the parameters' list leaves it: what the
    /// tool that wrote the file worked out, such as the matrices of the texture coordinates (11
    /// to 18) and which of the mesh's sets each takes (10).
    pub fn uniform(&self, index: u8) -> Option<[f32; 4]> {
        let mut out = None;
        let (mut place, mut words) = (None, Vec::with_capacity(4));
        for &(register, value) in &self.registers {
            match register {
                // only numbers of 32 bits are read, as every file stores them
                0x2C0 => {
                    place = (value >> 31 == 1).then_some(value & 0xFF);
                    words.clear();
                }
                0x2C1..=0x2C8 => {
                    let Some(at) = place else { continue };
                    words.push(f32::from_bits(value));
                    if let [w, z, y, x] = words[..] {
                        if at == u32::from(index) {
                            out = Some([x, y, z, w]);
                        }
                        words.clear();
                        place = Some(at + 1);
                    }
                }
                _ => {}
            }
        }
        out
    }
}

impl H3dMaterial {
    /// The last value the parameters' list writes to `register`; None without parameters.
    pub fn register(&self, register: u16) -> Option<u32> {
        self.params.as_ref()?.register(register)
    }

    /// The last value the texture-unit list writes to `register`.
    pub fn unit_register(&self, register: u16) -> Option<u32> {
        last(&self.units, register)
    }
}

fn last(writes: &[(u16, u32)], register: u16) -> Option<u32> {
    writes
        .iter()
        .rev()
        .find(|(r, _)| *r == register)
        .map(|&(_, v)| v)
}

/// The first register of each stage's five.
const STAGES: [u16; 6] = [0xC0, 0xC8, 0xD0, 0xD8, 0xF0, 0xF8];

fn bad(why: impl Into<String>) -> H3dError {
    H3dError::format("material", why)
}

/// Where a model material's fields lie: its size, its sampler records (an offset to them, or
/// inline at +24), and its texture names (the name follows the three).
struct Form {
    size: u32,
    inline: bool,
    names: u32,
}

const NARROW: Form = Form {
    size: 44,
    inline: false,
    names: 28,
};
const WIDE: Form = Form {
    size: 88,
    inline: true,
    names: 72,
};

/// The size of a compat value's model material.
pub(crate) fn size(compat: u8) -> u32 {
    form(compat).size
}

fn form(compat: u8) -> &'static Form {
    if compat >= 0x21 { &NARROW } else { &WIDE }
}

/// The model material at `at` of `compat`, with its parameters where `params` says they are
/// read.
pub(crate) fn read(
    ctx: &mut Ctx,
    compat: u8,
    at: u32,
    params: bool,
) -> Result<H3dMaterial, H3dError> {
    let f = form(compat);
    ctx.item(at, f.size, "model material")?;
    ctx.take(at, "model material")?;
    let name = ctx
        .name(at + f.names + 12)?
        .ok_or_else(|| bad("it has no name"))?;
    let units = match ctx.list(at + 16)? {
        Some(list) => list.iter().map(|w| (w.register, w.value)).collect(),
        None => Vec::new(),
    };
    let records = if f.inline {
        Some(at + 24)
    } else {
        ctx.offset(at + 24)?
    };
    let mut borders = [0; 3];
    let mut records_raw = Vec::new();
    if let Some(records) = records {
        ctx.item(records, 48, "sampler records")?;
        for (i, b) in borders.iter_mut().enumerate() {
            let record = 16 * i as u32;
            *b = ctx.word(records + record + 12)?;
            for k in [0, 4, 8] {
                records_raw.push((record + k, ctx.word(records + record + k)?));
            }
        }
    }
    let mut textures: [Option<String>; 3] = Default::default();
    for (i, t) in textures.iter_mut().enumerate() {
        *t = ctx.name(at + f.names + 4 * i as u32)?;
    }
    let params = if params {
        let p = ctx
            .offset(at)?
            .ok_or_else(|| bad("it points at no parameters"))?;
        Some(parameters(ctx, compat, p)?)
    } else {
        None
    };
    Ok(H3dMaterial {
        item_raw: items::raw(ctx, at, &[(4, 16)])?,
        records_raw,
        name,
        textures,
        units,
        borders,
        params,
    })
}

/// Where the parameters' fields lie in a compat value (survey §6, §13.6): their size, the five
/// colours (None where not read), constants, blend colour, selector, command list, LUT-set and
/// LUT-sampler names, name, and the `raw` ranges.
struct Place {
    size: u32,
    colors: Option<u32>,
    constants: u32,
    blend: u32,
    selector: u32,
    list: u32,
    lut_sets: u32,
    lut_samplers: u32,
    name: u32,
    coords: u32,
    /// The light flags, and the words from +164 on.
    light_flags: u32,
    light: u32,
    raw: &'static [(u32, u32)],
}

const PLACE: Place = Place {
    size: 272,
    colors: Some(88),
    constants: 108,
    blend: 132,
    selector: 192,
    list: 200,
    lut_sets: 212,
    lut_samplers: 236,
    name: 264,
    coords: 12,
    light_flags: 6,
    light: 164,
    raw: &[
        (0, 8),
        (12, 88),
        (136, 168),
        (196, 200),
        (260, 264),
        (268, 272),
    ],
};

/// 0x04: 0x22's row shifted by −4 from +12 to +207 and by −8 from +212, no kind-3 word.
const PLACE_04: Place = Place {
    size: 264,
    colors: None,
    constants: 104,
    blend: 128,
    selector: 188,
    list: 196,
    lut_sets: 204,
    lut_samplers: 228,
    name: 256,
    coords: 8,
    light_flags: 2,
    light: 160,
    raw: &[(0, 104), (132, 164), (192, 196), (252, 256), (260, 264)],
};

/// The material parameters at `p`.
fn parameters(ctx: &mut Ctx, compat: u8, p: u32) -> Result<H3dParams, H3dError> {
    let f = if compat == 0x04 { &PLACE_04 } else { &PLACE };
    ctx.item(p, f.size, "material parameters")?;
    ctx.take(p, "material parameters")?;
    let words = |ctx: &Ctx, from: u32, n: usize| -> Result<Vec<u32>, H3dError> {
        (0..n as u32).map(|i| ctx.word(from + 4 * i)).collect()
    };
    let colors: Option<[u32; 5]> = match f.colors {
        Some(at) => Some(words(ctx, p + at, 5)?.try_into().expect("five")),
        None => None,
    };
    let constants: [u32; 6] = words(ctx, p + f.constants, 6)?.try_into().expect("six");
    let list = ctx
        .list(p + f.list)?
        .ok_or_else(|| bad("its parameters have no command list"))?;
    let registers: Vec<(u16, u32)> = list.iter().map(|w| (w.register, w.value)).collect();
    let list_at = (ctx.word(p + f.list)?, ctx.word(p + f.list + 4)?);
    let mut stages = [H3dStage::default(); 6];
    for (s, stage) in stages.iter_mut().enumerate() {
        let get = |k: u16| {
            last(&registers, STAGES[s] + k)
                .ok_or_else(|| bad(format!("its list does not set stage {s}")))
        };
        *stage = H3dStage {
            sources: get(0)?,
            operands: get(1)?,
            combine: get(2)?,
            constant: get(3)?,
            scale: get(4)?,
        };
    }
    let mut lut_sets: [Option<String>; 6] = Default::default();
    let mut lut_samplers: [Option<String>; 6] = Default::default();
    for i in 0..6u32 {
        lut_sets[i as usize] = ctx.name(p + f.lut_sets + 4 * i)?;
        lut_samplers[i as usize] = ctx.name(p + f.lut_samplers + 4 * i)?;
    }
    let light = H3dFragmentLight {
        flags: ctx.byte(p + f.light_flags)?,
        fresnel: ctx.byte(p + f.light + 1)?,
        bump: ctx.byte(p + f.light + 2)?,
        bump_unit: ctx.byte(p + f.light + 3)?,
        inputs: ctx.word(p + f.light + 12)?,
        scales: ctx.word(p + f.light + 20)?,
    };
    let mut coords = [H3dCoord::default(); 3];
    for (i, coord) in coords.iter_mut().enumerate() {
        let at = p + f.coords + 24 * i as u32;
        let [_, style, mapping, _] = ctx.word(at)?.to_le_bytes();
        let number = |k: u32| ctx.float(at + 4 * k);
        *coord = H3dCoord {
            style,
            mapping,
            scale: [number(1)?, number(2)?],
            rotation: number(3)?,
            translation: [number(4)?, number(5)?],
        };
    }
    let name = ctx
        .name(p + f.name)?
        .ok_or_else(|| bad("its parameters have no name"))?;
    Ok(H3dParams {
        // right before the light flags in every compat value
        flags: ctx.half(p + f.light_flags - 2)?,
        name,
        at: p,
        list: list_at,
        colors,
        constants,
        blend_color: ctx.word(p + f.blend)?,
        selector: ctx.word(p + f.selector)?,
        stages,
        registers,
        lut_sets,
        lut_samplers,
        light,
        coords,
        raw: items::raw(ctx, p, f.raw)?,
    })
}
