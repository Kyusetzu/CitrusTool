//! Shaders (slot 2, survey §8.3), in every compat value the gate table reads ([`crate::support`]).
//! The item is a kind-0 offset to the `DVLB` (+0), its byte length (+4, bounds-only), the vertex
//! program's index (+32), the geometry program's index (+34, −1 for none) and the name (+40);
//! +8–+28 are runtime slots, zero in the file. The program and uniform names live inside the
//! `DVLB`: this crate only says where it lies, bounded by the main section, and `citrustool-model`
//! reads the shader binary.

use crate::items::{Ctx, gate};
use crate::{Bch, H3dError, Section, Slot};

/// One shader item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct H3dShader {
    pub name: String,
    /// +32.
    pub vertex: u16,
    /// +34; None for −1.
    pub geometry: Option<u16>,
    /// +4, bounds-only.
    pub length: u32,
    /// Where the `DVLB` starts in the BCH's bytes, and where the main section (which holds it)
    /// ends: the shader binary lies in between.
    pub dvlb: std::ops::Range<usize>,
}

/// The shader items of a BCH by their names, in the order of the slot, each read or failed by
/// itself.
pub fn shaders(bch: &Bch) -> Result<Vec<crate::Named<H3dShader>>, H3dError> {
    gate(bch, Slot::Shaders)?;
    let entries = bch.entries(Slot::Shaders)?;
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let main = bch.span(Section::Main);
    let main_end = main.offset as usize + bch.section(Section::Main).len();
    let mut ctx = Ctx::new(bch);
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        let s = shader(bch, &mut ctx, e.name.clone(), e.offset, main_end);
        out.push((e.name, s));
    }
    Ok(out)
}

fn shader(
    bch: &Bch,
    ctx: &mut Ctx,
    name: String,
    at: u32,
    main_end: usize,
) -> Result<H3dShader, H3dError> {
    let main = bch.span(Section::Main);
    let bad = |why: &str| H3dError::format("shader", why.to_string());
    ctx.item(at, 44, "shader")?;
    ctx.take(at, "shader")?;
    let start = ctx
        .offset(at)?
        .ok_or_else(|| bad("it has no offset to its shader binary"))?;
    let start = start as usize;
    if bch.section(Section::Main).get(start..start + 4) != Some(b"DVLB") {
        return Err(bad("its offset does not lie on a DVLB"));
    }
    let geometry = ctx.half(at + 34)? as i16;
    Ok(H3dShader {
        name,
        vertex: ctx.half(at + 32)?,
        geometry: (geometry >= 0).then_some(geometry as u16),
        length: ctx.word(at + 4)?,
        dvlb: main.offset as usize + start..main_end,
    })
}
