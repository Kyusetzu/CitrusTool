//! Fog (slot 7, survey §8.1 and §11), compat 0x22 and 0x08: 64-byte items. After the name (+0) come
//! the fog type (+40, 0 ×77, 1 ×2,077, 2 ×776 in the samples), a flag byte (+41, bit 0 copied by
//! the game), the colour bytes (+44), the start (+48), the end (+52) and the density (+56).

use crate::items::{Ctx, gate, raw};
use crate::{Bch, H3dError, Slot};

/// One fog.
#[derive(Debug, Clone, PartialEq)]
pub struct H3dFog {
    pub name: String,
    /// +40.
    pub kind: u8,
    /// +41.
    pub flags: u8,
    /// The bytes at +44.
    pub color: [u8; 4],
    pub start: f32,
    pub end: f32,
    pub density: f32,
    /// +4–+24 and +60, as (offset, word).
    pub raw: Vec<(u32, u32)>,
}

/// The fogs of a BCH by their names, in the order of the slot, each read or failed by itself.
pub fn fogs(bch: &Bch) -> Result<Vec<crate::Named<H3dFog>>, H3dError> {
    gate(bch, Slot::Raw(7))?;
    let entries = bch.entries(Slot::Raw(7))?;
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let mut ctx = Ctx::new(bch);
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        let f = fog(&mut ctx, e.name.clone(), e.offset);
        out.push((e.name, f));
    }
    Ok(out)
}

fn fog(ctx: &mut Ctx, name: String, at: u32) -> Result<H3dFog, H3dError> {
    ctx.item(at, 64, "fog")?;
    ctx.take(at, "fog")?;
    Ok(H3dFog {
        name,
        kind: ctx.byte(at + 40)?,
        flags: ctx.byte(at + 41)?,
        color: ctx.word(at + 44)?.to_le_bytes(),
        start: ctx.float(at + 48)?,
        end: ctx.float(at + 52)?,
        density: ctx.float(at + 56)?,
        raw: raw(ctx, at, &[(4, 28), (60, 64)])?,
    })
}
