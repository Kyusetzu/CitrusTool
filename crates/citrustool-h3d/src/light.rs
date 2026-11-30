//! Lights (slot 5, survey §8.1 and §11), compat 0x22. An item opens with its name (+0), then
//! the type byte (+40), a flag byte (+41) and a second flag byte (+42). The colours follow as
//! RGBA words: one at +44 in the 52-byte type 2, four at +48, +52, +56 and +60 in types 9 to 11,
//! the four words HHD copies into the fragment-light colour registers 0x140–0x143. The
//! distance attenuation (+84 start, +88 end) and the lookup-table names (+92, +96 when flag
//! byte +42 has bit 1; +100, +104 in type 11 only) are as the survey proves them.
//!
//! Two fields are measured on the samples, not proven by the survey: the position at +28 and
//! the direction at +64 (three floats each). The real check finds the direction a unit vector
//! in 10,507 of 10,507 lights of types 9 to 11. Which of the four colours is the ambient, diffuse or specular one is `raw`:
//! the words are given in file order.

use crate::items::{Ctx, gate, raw};
use crate::{Bch, H3dError, Slot};

/// The type byte of the single-colour light.
pub const KIND_COLOR: u8 = 2;
/// Types 9, 10 and 11 carry four colours, a direction and (10, 11) attenuation.
pub const KIND_FIRST_FULL: u8 = 9;
pub const KIND_LAST_FULL: u8 = 11;
/// The spot light, the only type with a second pair of table names.
pub const KIND_SPOT: u8 = 11;
/// Bit 1 of the flag byte at +42: the light has distance-attenuation table names.
pub const FLAG_DISTANCE_NAMES: u8 = 2;

/// One light.
#[derive(Debug, Clone, PartialEq)]
pub struct H3dLight {
    pub name: String,
    /// +40.
    pub kind: u8,
    /// +41, +42.
    pub flags: [u8; 2],
    /// +28, measured.
    pub position: [f32; 3],
    /// RGBA words (R in the low byte): [+44] in type 2, [+48, +52, +56, +60] in types 9–11.
    pub colors: Vec<u32>,
    /// +64 in types 9–11, measured.
    pub direction: Option<[f32; 3]>,
    /// (+84, +88) when the light has attenuation names.
    pub distance: Option<(f32, f32)>,
    /// The lookup-table names at +92, +96.
    pub distance_tables: Option<(String, String)>,
    /// The lookup-table names at +100, +104 (type 11).
    pub spot_tables: Option<(String, String)>,
    /// The words the survey leaves `raw` or `bounds-only`, as (offset, word): +4–+24, +16–+24
    /// and +36.
    pub raw: Vec<(u32, u32)>,
}

/// The lights of a BCH, in the order of the slot.
pub fn lights(bch: &Bch) -> Result<Vec<H3dLight>, H3dError> {
    gate(bch, Slot::Raw(5))?;
    let entries = bch.entries(Slot::Raw(5))?;
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let mut ctx = Ctx::new(bch);
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        out.push(light(&mut ctx, e.name, e.offset)?);
    }
    Ok(out)
}

fn light(ctx: &mut Ctx, name: String, at: u32) -> Result<H3dLight, H3dError> {
    let bad = |why: &str| H3dError::format("light", why.to_string());
    ctx.item(at, 48, "light")?;
    ctx.take(at, "light")?;
    let kind = ctx.byte(at + 40)?;
    let flags = [ctx.byte(at + 41)?, ctx.byte(at + 42)?];
    let position = ctx.floats::<3>(at + 28)?;
    let mut light = H3dLight {
        name,
        kind,
        flags,
        position,
        colors: Vec::new(),
        direction: None,
        distance: None,
        distance_tables: None,
        spot_tables: None,
        raw: raw(ctx, at, &[(4, 28), (36, 40)])?,
    };
    if kind == KIND_COLOR {
        light.colors = vec![ctx.word(at + 44)?];
    } else if (KIND_FIRST_FULL..=KIND_LAST_FULL).contains(&kind) {
        let names = flags[1] & FLAG_DISTANCE_NAMES != 0;
        let size = match (kind == KIND_SPOT, names) {
            (true, _) => 108,
            (false, true) => 100,
            (false, false) => 92,
        };
        ctx.item(at, size, "light")?;
        light.colors = (0..4)
            .map(|i| ctx.word(at + 48 + 4 * i))
            .collect::<Result<_, _>>()?;
        light.direction = Some(ctx.floats::<3>(at + 64)?);
        if names {
            light.distance = Some((ctx.float(at + 84)?, ctx.float(at + 88)?));
            let pair = |ctx: &mut Ctx, first: u32| -> Result<(String, String), H3dError> {
                let a = ctx.name(first)?;
                let b = ctx.name(first + 4)?;
                a.zip(b)
                    .ok_or_else(|| bad("a lookup-table name is not a name"))
            };
            light.distance_tables = Some(pair(ctx, at + 92)?);
            if kind == KIND_SPOT {
                light.spot_tables = Some(pair(ctx, at + 100)?);
            }
        }
    }
    Ok(light)
}
