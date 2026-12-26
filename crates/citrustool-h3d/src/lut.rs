//! Lighting lookup tables (slot 4, survey §7.2), compat 0x22, 0x21, 0x07, 0x08 and 0x04. An item is
//! 12 bytes: the offset and count of its 16-byte samplers (+0, +4) and its name (+8). A sampler
//! holds what range it covers (+0), a command list (+4) that loads 256 data words into registers
//! 0x1C8–0x1CF, and its name (+12). Each data word holds a 12-bit value in bits 0–11 and a 12-bit
//! difference above it.

use crate::items::{Ctx, gate};
use crate::{Bch, H3dError, Slot};

/// One lookup table: the 256 data words its sampler loads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct H3dLut {
    pub words: Vec<u32>,
    /// Sampler +0: the table covers 0 to 1, else -1 to 1 with the negative half last. The steps
    /// from entry to entry agree: they lead on past the middle in the first kind, and from the
    /// last entry to the first in the second.
    pub absolute: bool,
}

/// The tables of one lookup-table item, by "item/sampler".
pub type LutItem = Vec<(String, H3dLut)>;

/// The lookup-table items of a BCH by their names, in the order of the slot, each read or
/// failed by itself: its tables by "item/sampler", in the order of its samplers.
pub fn luts(bch: &Bch) -> Result<Vec<crate::Named<LutItem>>, H3dError> {
    gate(bch, Slot::Luts)?;
    let entries = bch.entries(Slot::Luts)?;
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let mut ctx = Ctx::new(bch);
    let mut out = Vec::new();
    for e in entries {
        let item = lut(&mut ctx, e.offset);
        out.push((e.name, item));
    }
    Ok(out)
}

fn lut(ctx: &mut Ctx, at: u32) -> Result<LutItem, H3dError> {
    let mut out = Vec::new();
    let bad = |why: &str| H3dError::format("lookup table", why.to_string());
    ctx.item(at, 12, "lookup table")?;
    let item = ctx.name(at + 8)?.ok_or_else(|| bad("it has no name"))?;
    let count = ctx.word(at + 4)?;
    if count == 0 {
        return Ok(out);
    }
    let base = ctx
        .offset(at)?
        .ok_or_else(|| bad("its samplers have no offset"))?;
    ctx.array(base, count, 16, "lookup-table samplers")?;
    for i in 0..count {
        let s = base + 16 * i;
        ctx.take(s, "lookup-table sampler")?;
        let list = ctx
            .list(s + 4)?
            .ok_or_else(|| bad("a sampler has no command list"))?;
        let words: Vec<u32> = list
            .iter()
            .filter(|w| (0x1C8..=0x1CF).contains(&w.register))
            .map(|w| w.value)
            .take(256)
            .collect();
        if words.len() != 256 {
            return Err(bad("a sampler loads fewer than 256 words"));
        }
        let name = ctx
            .name(s + 12)?
            .ok_or_else(|| bad("a sampler has no name"))?;
        out.push((
            format!("{item}/{name}"),
            H3dLut {
                words,
                absolute: ctx.word(s)? != 0,
            },
        ));
    }
    Ok(out)
}
