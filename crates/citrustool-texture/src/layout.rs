//! BCLYT: a screen of a game's menu. A header, then sections: the image and font names, the
//! materials, and panes in a tree (`pas1`/`pae1` open and close a pane's children). Sections this
//! reader does not know are passed over, and nothing here rewrites a file: each pane and material
//! keeps its offset, so that `layout_patch` can write single fields.

use crate::TextureError;
use crate::combine::{Combine, Operand};

const WHAT: &str = "BCLYT";
const VERSION: u32 = 0x0202_0000;
const PANE_SIZE: usize = 0x4C;
/// The longest side of a canvas. A game's screens and parts stay below 512, but an e-manual's page
/// is one long picture (320 × 7748 in the manuals seen); this leaves room.
const MAX_SIDE: f32 = 16384.0;
/// The most pixels of a canvas: drawing takes memory for each.
const MAX_PIXELS: f32 = 4096.0 * 4096.0;
pub(crate) const MATERIAL_HEAD: usize = 0x34;

pub(crate) fn bad(why: impl Into<String>) -> TextureError {
    TextureError::format(WHAT, why.into())
}

pub(crate) fn u8_at(b: &[u8], at: usize) -> Result<u8, TextureError> {
    b.get(at).copied().ok_or_else(|| bad("the file ends early"))
}

pub(crate) fn u16_at(b: &[u8], at: usize) -> Result<u16, TextureError> {
    let end = at
        .checked_add(2)
        .ok_or_else(|| bad("an offset too large"))?;
    b.get(at..end)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| bad("the file ends early"))
}

pub(crate) fn u32_at(b: &[u8], at: usize) -> Result<u32, TextureError> {
    let end = at
        .checked_add(4)
        .ok_or_else(|| bad("an offset too large"))?;
    b.get(at..end)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| bad("the file ends early"))
}

pub(crate) fn f32_at(b: &[u8], at: usize) -> Result<f32, TextureError> {
    Ok(f32::from_bits(u32_at(b, at)?))
}

fn color_at(b: &[u8], at: usize) -> Result<[u8; 4], TextureError> {
    Ok(u32_at(b, at)?.to_le_bytes())
}

/// A name in a field of `len` bytes, or ending at its first zero.
pub(crate) fn name_at(b: &[u8], at: usize, len: usize) -> Result<String, TextureError> {
    let end = at
        .checked_add(len)
        .ok_or_else(|| bad("an offset too large"))?;
    let field = b
        .get(at..end.min(b.len()))
        .ok_or_else(|| bad("a name is outside the file"))?;
    let stop = field.iter().position(|&c| c == 0).unwrap_or(field.len());
    Ok(field[..stop].iter().map(|&c| c as char).collect())
}

/// How a map reads outside its image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrap {
    Clamp,
    Repeat,
    Mirror,
}

/// An image a material uses.
#[derive(Debug, Clone, PartialEq)]
pub struct Map {
    /// Its file name, as the layout says it (an animation may change it).
    pub image: String,
    pub wrap: [Wrap; 2],
    pub smooth: bool,
}

/// A map's transform: moved, turned in degrees, scaled.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapTransform {
    pub translate: [f32; 2],
    pub rotate: f32,
    pub scale: [f32; 2],
}

/// A combiner stage's input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Map(u8),
    Constant,
    Primary,
    Previous,
    PreviousBuffer,
}

/// One combiner stage of a layout's material.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stage {
    pub color_sources: [Source; 3],
    pub color_operands: [Operand; 3],
    pub color_combine: Combine,
    pub color_scale: f32,
    pub color_to_buffer: bool,
    pub alpha_sources: [Source; 3],
    pub alpha_operands: [Operand; 3],
    pub alpha_combine: Combine,
    pub alpha_scale: f32,
    pub alpha_to_buffer: bool,
    /// Which of the material's colours is this stage's constant, per path.
    pub color_constant: usize,
    pub alpha_constant: usize,
}

/// How a material's result goes on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blend {
    /// 0 off: the result replaces what is there; 1 add, 2 subtract, 3 subtract the other way.
    pub op: u8,
    pub source: u8,
    pub target: u8,
}

/// A material.
#[derive(Debug, Clone, PartialEq)]
pub struct Material {
    pub name: String,
    /// Where it starts in the file.
    pub offset: usize,
    /// Without stages, what an image's darkest shows as; with stages, the buffer's start.
    pub black: [u8; 4],
    /// The six constants; without stages the first is what an image's lightest shows as.
    pub colors: [[u8; 4]; 6],
    pub maps: Vec<Map>,
    pub transforms: Vec<MapTransform>,
    /// For each coordinate set, the pane's UV set it takes.
    pub coordinates: Vec<u8>,
    pub stages: Vec<Stage>,
    /// Flag bit 11: the first map as it is, without the colours.
    pub texture_only: bool,
    /// The comparison (7 always) and the value.
    pub alpha_test: Option<(u8, f32)>,
    pub blend: Option<Blend>,
}

/// The colours, material and UVs of a picture or a window's middle.
#[derive(Debug, Clone, PartialEq)]
pub struct Surface {
    /// At the top left, top right, bottom left, bottom right.
    pub colors: [[u8; 4]; 4],
    pub material: usize,
    pub uvs: Vec<[[f32; 2]; 4]>,
    /// Where the colours start in the file.
    pub offset: usize,
}

/// How a text box's text stands.
#[derive(Debug, Clone, PartialEq)]
pub struct TextBox {
    pub material: usize,
    pub font: usize,
    pub string: Vec<u16>,
    /// Where the block of text stands in the box (as a pane's origin).
    pub block_origin: u8,
    /// 0 as the block's origin, 1 left, 2 centre, 3 right.
    pub line_align: u8,
    pub top: [u8; 4],
    pub bottom: [u8; 4],
    pub font_size: [f32; 2],
    pub char_space: f32,
    pub line_space: f32,
    /// Where the two colours start in the file.
    pub color_offset: usize,
}

/// A window: a middle and its frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// How far the middle goes beyond the box: left, right, top, bottom.
    pub inflate: [f32; 4],
    pub content: Surface,
    /// Each frame's material and flip (0 none, 1 horizontal, 2 vertical, 3–5 a turn of 90, 180,
    /// 270 degrees).
    pub frames: Vec<(usize, u8)>,
}

/// What a pane is.
#[derive(Debug, Clone, PartialEq)]
pub enum PaneKind {
    Null,
    Bounding,
    Picture(Surface),
    Text(TextBox),
    Window(Window),
}

impl PaneKind {
    pub fn word(&self) -> &'static str {
        match self {
            PaneKind::Null => "null",
            PaneKind::Bounding => "bounding",
            PaneKind::Picture(_) => "picture",
            PaneKind::Text(_) => "text",
            PaneKind::Window(_) => "window",
        }
    }
}

/// A pane; parents come before their children.
#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub name: String,
    /// Where it starts in the file.
    pub offset: usize,
    pub parent: Option<usize>,
    pub kind: PaneKind,
    pub visible: bool,
    /// Its parent's alpha counts too.
    pub alpha_from_parent: bool,
    /// The point of it that stands at its place: across + 3 × down.
    pub origin: u8,
    pub alpha: u8,
    pub translate: [f32; 3],
    /// In degrees.
    pub rotate: [f32; 3],
    pub scale: [f32; 2],
    pub size: [f32; 2],
}

/// A layout as read.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    pub images: Vec<String>,
    pub fonts: Vec<String>,
    pub materials: Vec<Material>,
    pub panes: Vec<Pane>,
}

fn names(b: &[u8], section: usize) -> Result<Vec<String>, TextureError> {
    let count = u32_at(b, section + 8)? as usize;
    if count > b.len() / 4 {
        return Err(bad("a name count that does not fit"));
    }
    let table = section + 12;
    (0..count)
        .map(|i| {
            let at = table + u32_at(b, table + 4 * i)? as usize;
            name_at(b, at, 0x100)
        })
        .collect()
}

fn source(v: u8) -> Source {
    match v & 0xF {
        n @ 0..=3 => Source::Map(n),
        4 => Source::Constant,
        5 => Source::Primary,
        7 => Source::PreviousBuffer,
        _ => Source::Previous,
    }
}

fn mode(v: u8) -> Combine {
    match v & 0xF {
        1 => Combine::Modulate,
        2 => Combine::Add,
        3 => Combine::AddSigned,
        4 => Combine::Interpolate,
        5 => Combine::Subtract,
        6 => Combine::AddMult,
        7 => Combine::MultAdd,
        _ => Combine::Replace,
    }
}

fn scale_of(v: u8) -> f32 {
    match (v >> 4) & 3 {
        1 => 2.0,
        2 => 4.0,
        _ => 1.0,
    }
}

fn color_operand(v: u8) -> Operand {
    Operand {
        channel: ((v & 0xF) >> 1).min(4),
        invert: v & 1 == 1,
    }
}

fn alpha_operand(v: u8) -> Operand {
    // alpha, then red, green, blue
    Operand {
        channel: match (v & 0xF) >> 1 {
            0 => 0,
            1 => 2,
            2 => 3,
            _ => 4,
        },
        invert: v & 1 == 1,
    }
}

/// A stage's 12 bytes. Each path: sources in three nibbles, operands in the next three, then the
/// mode with its scale (bits 4–5) and whether it goes to the buffer (bit 6). Byte 8 picks the
/// constants, from 1.
fn stage(s: &[u8]) -> Stage {
    let sources = |at: usize| [source(s[at]), source(s[at] >> 4), source(s[at + 1])];
    let ops =
        |at: usize, f: fn(u8) -> Operand| [f(s[at + 1] >> 4), f(s[at + 2]), f(s[at + 2] >> 4)];
    let constant = |v: u8| usize::from(v.max(1) - 1).min(5);
    Stage {
        color_sources: sources(0),
        color_operands: ops(0, color_operand),
        color_combine: mode(s[3]),
        color_scale: scale_of(s[3]),
        color_to_buffer: s[3] & 0x40 != 0,
        alpha_sources: sources(4),
        alpha_operands: ops(4, alpha_operand),
        alpha_combine: mode(s[7]),
        alpha_scale: scale_of(s[7]),
        alpha_to_buffer: s[7] & 0x40 != 0,
        color_constant: constant(s[8] & 0xF),
        alpha_constant: constant(s[8] >> 4),
    }
}

fn wrap(v: u8) -> Wrap {
    match v & 3 {
        1 => Wrap::Repeat,
        2 => Wrap::Mirror,
        _ => Wrap::Clamp,
    }
}

fn material(b: &[u8], at: usize, images: &[String]) -> Result<Material, TextureError> {
    let mut colors = [[0; 4]; 6];
    for (i, c) in colors.iter_mut().enumerate() {
        *c = color_at(b, at + 0x18 + 4 * i)?;
    }
    let flags = u32_at(b, at + 0x30)?;
    let mut q = at + MATERIAL_HEAD;
    let mut maps = Vec::new();
    for _ in 0..flags & 3 {
        let index = usize::from(u16_at(b, q)?);
        let image = images
            .get(index)
            .ok_or_else(|| bad("a material names an image that is not listed"))?
            .clone();
        let (s, t) = (u8_at(b, q + 2)?, u8_at(b, q + 3)?);
        maps.push(Map {
            image,
            wrap: [wrap(s), wrap(t)],
            smooth: s & 4 != 0,
        });
        q += 4;
    }
    let mut transforms = Vec::new();
    for _ in 0..(flags >> 2) & 3 {
        transforms.push(MapTransform {
            translate: [f32_at(b, q)?, f32_at(b, q + 4)?],
            rotate: f32_at(b, q + 8)?,
            scale: [f32_at(b, q + 12)?, f32_at(b, q + 16)?],
        });
        q += 20;
    }
    let mut coordinates = Vec::new();
    for _ in 0..(flags >> 4) & 3 {
        coordinates.push(u8_at(b, q + 1)?);
        q += 4;
    }
    let mut stages = Vec::new();
    for _ in 0..(flags >> 6) & 7 {
        let bytes = b
            .get(q..q + 12)
            .ok_or_else(|| bad("a material ends early"))?;
        stages.push(stage(bytes));
        q += 12;
    }
    let mut alpha_test = None;
    if flags >> 9 & 1 == 1 {
        alpha_test = Some((u8_at(b, q)?, f32_at(b, q + 4)?));
        q += 8;
    }
    let mut blend = None;
    if flags >> 10 & 1 == 1 {
        blend = Some(Blend {
            op: u8_at(b, q)?,
            source: u8_at(b, q + 1)?,
            target: u8_at(b, q + 2)?,
        });
    }
    Ok(Material {
        name: name_at(b, at, 0x14)?,
        offset: at,
        black: color_at(b, at + 0x14)?,
        colors,
        maps,
        transforms,
        coordinates,
        stages,
        texture_only: flags >> 11 & 1 == 1,
        alpha_test,
        blend,
    })
}

fn surface(b: &[u8], at: usize, materials: usize) -> Result<Surface, TextureError> {
    let mut colors = [[0; 4]; 4];
    for (i, c) in colors.iter_mut().enumerate() {
        *c = color_at(b, at + 4 * i)?;
    }
    let material = usize::from(u16_at(b, at + 0x10)?);
    if material >= materials {
        return Err(bad("a pane names a material that is not listed"));
    }
    let count = usize::from(u8_at(b, at + 0x12)?);
    let mut uvs = Vec::new();
    for i in 0..count {
        let mut set = [[0.0; 2]; 4];
        for (k, uv) in set.iter_mut().enumerate() {
            let p = at + 0x14 + 32 * i + 8 * k;
            *uv = [f32_at(b, p)?, f32_at(b, p + 4)?];
        }
        uvs.push(set);
    }
    Ok(Surface {
        colors,
        material,
        uvs,
        offset: at,
    })
}

fn text_box(b: &[u8], at: usize, materials: usize) -> Result<TextBox, TextureError> {
    let bytes = usize::from(u16_at(b, at + 0x4E)?);
    let material = usize::from(u16_at(b, at + 0x50)?);
    if material >= materials {
        return Err(bad("a text box names a material that is not listed"));
    }
    let from = at + u32_at(b, at + 0x58)? as usize;
    let raw = b
        .get(from..from.saturating_add(bytes))
        .ok_or_else(|| bad("a text box's string is outside the file"))?;
    let string = raw
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    Ok(TextBox {
        material,
        font: usize::from(u16_at(b, at + 0x52)?),
        string,
        block_origin: u8_at(b, at + 0x54)?,
        line_align: u8_at(b, at + 0x55)?,
        top: color_at(b, at + 0x5C)?,
        bottom: color_at(b, at + 0x60)?,
        font_size: [f32_at(b, at + 0x64)?, f32_at(b, at + 0x68)?],
        char_space: f32_at(b, at + 0x6C)?,
        line_space: f32_at(b, at + 0x70)?,
        color_offset: at + 0x5C,
    })
}

fn window(b: &[u8], at: usize, materials: usize) -> Result<Window, TextureError> {
    let mut inflate = [0.0; 4];
    for (i, v) in inflate.iter_mut().enumerate() {
        *v = f32_at(b, at + 0x4C + 4 * i)?;
    }
    let count = usize::from(u8_at(b, at + 0x5C)?);
    let content = surface(b, at + u32_at(b, at + 0x60)? as usize, materials)?;
    let table = at + u32_at(b, at + 0x64)? as usize;
    let mut frames = Vec::new();
    for i in 0..count {
        let frame = at + u32_at(b, table + 4 * i)? as usize;
        let material = usize::from(u16_at(b, frame)?);
        if material >= materials {
            return Err(bad("a window names a material that is not listed"));
        }
        frames.push((material, u8_at(b, frame + 2)?));
    }
    Ok(Window {
        inflate,
        content,
        frames,
    })
}

fn pane(
    b: &[u8],
    at: usize,
    len: usize,
    parent: Option<usize>,
    kind: PaneKind,
) -> Result<Pane, TextureError> {
    if len < PANE_SIZE {
        return Err(bad("a pane shorter than its head"));
    }
    let flags = u8_at(b, at + 8)?;
    let f3 = |p: usize| -> Result<[f32; 3], TextureError> {
        Ok([f32_at(b, p)?, f32_at(b, p + 4)?, f32_at(b, p + 8)?])
    };
    let f2 =
        |p: usize| -> Result<[f32; 2], TextureError> { Ok([f32_at(b, p)?, f32_at(b, p + 4)?]) };
    Ok(Pane {
        name: name_at(b, at + 0xC, 0x18)?,
        offset: at,
        parent,
        kind,
        visible: flags & 1 != 0,
        alpha_from_parent: flags & 2 != 0,
        origin: u8_at(b, at + 9)?,
        alpha: u8_at(b, at + 0xA)?,
        translate: f3(at + 0x24)?,
        rotate: f3(at + 0x30)?,
        scale: f2(at + 0x3C)?,
        size: f2(at + 0x44)?,
    })
}

/// Reads a BCLYT.
/// A layout's size from its header and size section alone, without reading the rest.
pub fn size(b: &[u8]) -> Result<[f32; 2], TextureError> {
    if b.get(..4) != Some(b"CLYT".as_slice()) {
        return Err(bad("no CLYT header"));
    }
    if u16_at(b, 4)? != 0xFEFF {
        return Err(bad("not little-endian"));
    }
    let mut at = usize::from(u16_at(b, 6)?);
    for _ in 0..u32_at(b, 0x10)? {
        let len = u32_at(b, at + 4)? as usize;
        if b.get(at..at + 4) == Some(b"lyt1".as_slice()) {
            return Ok([f32_at(b, at + 0xC)?, f32_at(b, at + 0x10)?]);
        }
        if len < 8 {
            break;
        }
        at = at
            .checked_add(len)
            .ok_or_else(|| bad("a section runs past the end"))?;
    }
    Err(bad("no size section"))
}

pub fn read(b: &[u8]) -> Result<Layout, TextureError> {
    if b.get(..4) != Some(b"CLYT".as_slice()) {
        return Err(bad("no CLYT header"));
    }
    if u16_at(b, 4)? != 0xFEFF {
        return Err(bad("not little-endian"));
    }
    let version = u32_at(b, 8)?;
    if version != VERSION {
        return Err(TextureError::Unsupported(format!(
            "BCLYT version {version:#010x}"
        )));
    }
    let mut at = usize::from(u16_at(b, 6)?);
    let count = u32_at(b, 0x10)?;
    let mut layout = Layout {
        width: 0.0,
        height: 0.0,
        images: Vec::new(),
        fonts: Vec::new(),
        materials: Vec::new(),
        panes: Vec::new(),
    };
    let mut parents: Vec<usize> = Vec::new();
    let mut seen_size = false;
    for _ in 0..count {
        let Some(magic) = b.get(at..at + 4) else {
            // a game's own file may count more sections than it has; its length in the header
            // tells it from one cut short
            if at == b.len() && u32_at(b, 0xC)? as usize == b.len() {
                break;
            }
            return Err(bad("a section is missing"));
        };
        let len = u32_at(b, at + 4)? as usize;
        if len < 8 || at.checked_add(len).is_none_or(|end| end > b.len()) {
            return Err(bad("a section runs past the end"));
        }
        let materials = layout.materials.len();
        let parent = parents.last().copied();
        let kind = match magic {
            b"lyt1" => {
                layout.width = f32_at(b, at + 0xC)?;
                layout.height = f32_at(b, at + 0x10)?;
                seen_size = true;
                None
            }
            b"txl1" => {
                layout.images = names(b, at)?;
                None
            }
            b"fnl1" => {
                layout.fonts = names(b, at)?;
                None
            }
            b"mat1" => {
                let n = u32_at(b, at + 8)? as usize;
                if n > len / 4 {
                    return Err(bad("a material count that does not fit"));
                }
                for i in 0..n {
                    let start = at + u32_at(b, at + 12 + 4 * i)? as usize;
                    if start >= at + len {
                        return Err(bad("a material is outside its section"));
                    }
                    let m = material(&b[..at + len], start, &layout.images)?;
                    layout.materials.push(m);
                }
                None
            }
            b"pan1" => Some(PaneKind::Null),
            b"bnd1" => Some(PaneKind::Bounding),
            b"pic1" => Some(PaneKind::Picture(surface(
                &b[..at + len],
                at + PANE_SIZE,
                materials,
            )?)),
            b"txt1" => Some(PaneKind::Text(text_box(&b[..at + len], at, materials)?)),
            b"wnd1" => Some(PaneKind::Window(window(&b[..at + len], at, materials)?)),
            b"pas1" => {
                let last = layout
                    .panes
                    .len()
                    .checked_sub(1)
                    .ok_or_else(|| bad("children before any pane"))?;
                parents.push(last);
                None
            }
            b"pae1" => {
                if parents.pop().is_none() {
                    return Err(bad("children closed that were not opened"));
                }
                None
            }
            // groups, user data and what else there is stay as they are
            _ => None,
        };
        if let Some(kind) = kind {
            let p = pane(b, at, len, parent, kind)?;
            layout.panes.push(p);
        }
        at += len;
    }
    if !seen_size {
        return Err(bad("no lyt1 section"));
    }
    let fits = |v: f32| v > 0.0 && v <= MAX_SIDE;
    if !fits(layout.width) || !fits(layout.height) || layout.width * layout.height > MAX_PIXELS {
        return Err(bad("a canvas of no sensible size"));
    }
    Ok(layout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TestKind, TestMaterial, TestPane, layout_bytes};

    fn sample() -> Vec<u8> {
        let mut root = TestPane::new("root", TestKind::Null, [320.0, 240.0]);
        let mut child = TestPane::picture("pic", [10.0, 20.0]);
        child.translate = [1.0, 2.0, 3.0];
        child.rotate = [0.0, 0.0, 45.0];
        child.scale = [2.0, 3.0];
        child.alpha = 128;
        child.origin = 0;
        child.flags = 3;
        child.children.push(TestPane::new(
            "text",
            TestKind::Text {
                material: 1,
                font: 0,
                string: vec![0x41, 0x42],
                size: [8.0, 9.0],
            },
            [5.0, 5.0],
        ));
        root.children.push(child);
        root.children
            .push(TestPane::new("box", TestKind::Bounding, [1.0, 1.0]));
        root.children.push(TestPane::new(
            "win",
            TestKind::Window {
                material: 0,
                frames: vec![(0, 0), (1, 1), (0, 2), (1, 4)],
            },
            [30.0, 30.0],
        ));
        let mut a = TestMaterial::with_image("a", 0);
        a.maps[0] = (0, 0x45, 0x02);
        a.transforms.push([0.5, 0.25, 90.0, 2.0, 4.0]);
        a.black = [1, 2, 3, 4];
        a.stages
            .push([0x40, 0x86, 0x20, 0x67, 0x66, 0x06, 0, 0x40, 0x23, 0, 0, 0]);
        a.alpha_test = Some((6, 0.5));
        a.blend = Some([1, 0, 2, 0]);
        let b = TestMaterial::plain("b");
        layout_bytes([400.0, 240.0], &["i.bclim"], &["f.bcfnt"], &[a, b], &root)
    }

    #[test]
    fn a_layout_reads_with_its_tree() {
        let l = read(&sample()).unwrap();
        assert_eq!((l.width, l.height), (400.0, 240.0));
        assert_eq!(l.images, ["i.bclim"]);
        assert_eq!(l.fonts, ["f.bcfnt"]);
        let names: Vec<&str> = l.panes.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["root", "pic", "text", "box", "win"]);
        let parents: Vec<Option<usize>> = l.panes.iter().map(|p| p.parent).collect();
        assert_eq!(parents, [None, Some(0), Some(1), Some(0), Some(0)]);
        let p = &l.panes[1];
        assert_eq!(p.translate, [1.0, 2.0, 3.0]);
        assert_eq!(p.rotate[2], 45.0);
        assert_eq!((p.scale, p.size), ([2.0, 3.0], [10.0, 20.0]));
        assert_eq!((p.alpha, p.origin), (128, 0));
        assert!(p.visible && p.alpha_from_parent);
    }

    #[test]
    fn pane_kinds_keep_their_details() {
        let l = read(&sample()).unwrap();
        let PaneKind::Picture(s) = &l.panes[1].kind else {
            panic!("a picture");
        };
        assert_eq!(s.uvs[0][3], [1.0, 1.0]);
        let PaneKind::Text(t) = &l.panes[2].kind else {
            panic!("a text box");
        };
        assert_eq!(t.string, [0x41, 0x42]);
        assert_eq!((t.material, t.font_size), (1, [8.0, 9.0]));
        assert_eq!(l.panes[3].kind.word(), "bounding");
        let PaneKind::Window(w) = &l.panes[4].kind else {
            panic!("a window");
        };
        assert_eq!(w.frames, [(0, 0), (1, 1), (0, 2), (1, 4)]);
    }

    #[test]
    fn a_material_reads_all_its_records() {
        let l = read(&sample()).unwrap();
        let m = &l.materials[0];
        assert_eq!(m.black, [1, 2, 3, 4]);
        assert_eq!(m.maps[0].image, "i.bclim");
        assert_eq!(m.maps[0].wrap, [Wrap::Repeat, Wrap::Mirror]);
        assert!(m.maps[0].smooth);
        assert_eq!(m.transforms[0].translate, [0.5, 0.25]);
        assert_eq!(m.transforms[0].scale, [2.0, 4.0]);
        assert_eq!(m.alpha_test, Some((6, 0.5)));
        assert_eq!(
            m.blend,
            Some(Blend {
                op: 1,
                source: 0,
                target: 2
            })
        );
        let s = &m.stages[0];
        assert_eq!(
            s.color_sources,
            [Source::Map(0), Source::Constant, Source::Previous]
        );
        assert_eq!(s.color_combine, Combine::MultAdd);
        assert_eq!(s.color_scale, 4.0, "bits 4 and 5");
        assert!(s.color_to_buffer, "bit 6");
        // blue of the first, alpha of the third
        assert_eq!(s.color_operands[0].channel, 4);
        assert_eq!(s.color_operands[2].channel, 1);
        assert_eq!((s.color_constant, s.alpha_constant), (2, 1));
        assert!(s.alpha_to_buffer);
    }

    #[test]
    fn another_version_is_refused_by_name() {
        let mut b = sample();
        b[8..12].copy_from_slice(&0x0101_0000u32.to_le_bytes());
        let why = read(&b).unwrap_err().to_string();
        assert!(why.contains("version"), "{why}");
    }

    #[test]
    fn cut_or_damaged_files_are_errors_not_panics() {
        let b = sample();
        for cut in 0..b.len() {
            let _ = read(&b[..cut]);
        }
        for at in 0..b.len() {
            for flip in [0xFF, 0x80, 0x01] {
                let mut d = b.clone();
                d[at] ^= flip;
                let _ = read(&d);
            }
        }
        assert!(read(&b[..0x20]).is_err());
    }

    #[test]
    fn panes_closed_that_never_opened_are_an_error() {
        let mut b = sample();
        // the first `pas1` becomes a `pae1`
        let at = b.windows(4).position(|w| w == b"pas1").unwrap();
        b[at..at + 4].copy_from_slice(b"pae1");
        assert!(read(&b).is_err());
    }

    #[test]
    fn a_canvas_of_no_sensible_size_is_refused() {
        for size in [
            [1e30, 240.0],
            [70000.0, 70000.0],
            [70000.0, 1.0],
            [16384.0, 16384.0],
            [f32::NAN, 240.0],
            [320.0, f32::INFINITY],
            [-5.0, 240.0],
            [0.0, 240.0],
        ] {
            let root = TestPane::new("root", TestKind::Null, [1.0, 1.0]);
            let b = layout_bytes(size, &[], &[], &[], &root);
            assert!(read(&b).is_err(), "{size:?}");
        }
    }

    /// An e-manual's page is one long picture to scroll: 320 wide, up to 7748 tall in the manuals
    /// seen.
    #[test]
    fn a_manuals_long_page_reads_and_draws() {
        let mut root = TestPane::new("root", TestKind::Null, [320.0, 7748.0]);
        root.children
            .push(TestPane::picture("page", [320.0, 7748.0]));
        let mat = [TestMaterial::plain("mat")];
        let l = read(&layout_bytes([320.0, 7748.0], &[], &[], &mat, &root)).unwrap();
        let drawing = crate::layout_draw::draw(&l, &Default::default());
        assert_eq!((drawing.image.width, drawing.image.height), (320, 7748));
        assert_eq!(drawing.image.get(5, 7740), [255; 4]);
        assert!(!drawing.cut_short, "drawn whole");
    }

    /// A layout of Mario Golf: World Tour says it has one section more than there are.
    #[test]
    fn a_layout_that_counts_one_section_too_many_reads() {
        let whole = sample();
        let mut more = whole.clone();
        let count = u32::from_le_bytes(whole[0x10..0x14].try_into().unwrap());
        more[0x10..0x14].copy_from_slice(&(count + 1).to_le_bytes());
        assert_eq!(read(&more).unwrap(), read(&whole).unwrap());
        // cut short at a section's end is another thing: the header knows the length
        let usd1 = whole.windows(4).rposition(|w| w == b"usd1").unwrap();
        assert!(read(&whole[..usd1]).is_err());
    }

    #[test]
    fn size_reads_only_the_header() {
        let bytes = sample();
        assert_eq!(size(&bytes).unwrap(), [400.0, 240.0]);
        // the header and the size section alone: enough for the size, not for the layout
        let header = usize::from(u16::from_le_bytes([bytes[6], bytes[7]]));
        let lyt1 = u32::from_le_bytes(bytes[header + 4..header + 8].try_into().unwrap()) as usize;
        let cut = &bytes[..header + lyt1];
        assert!(read(cut).is_err());
        assert_eq!(size(cut).unwrap(), [400.0, 240.0]);
        assert!(size(b"nothing at all").is_err());
    }
}
