//! Bones (survey §7.1, table 8), in every compat value whose models are read: 100 bytes each, in
//! the model's bone array. A bone holds its flags (+0), its parent's index (+4, 0xFFFF for none),
//! scale (+8), rotation in radians applied Z·Y·X (+20), translation (+32), its inverse world matrix
//! (+44, 3×4 row-major) and its name (+92). Flag bit 25 says the scale is (1, 1, 1), bit 23 that it
//! is uniform; the other bits and a billboard mode are `raw`.

use crate::H3dError;
use crate::items::Ctx;

/// One bone of a model's skeleton.
#[derive(Debug, Clone, PartialEq)]
pub struct H3dBone {
    pub name: String,
    /// Always below the bone's own index.
    pub parent: Option<u16>,
    pub flags: u32,
    pub scale: [f32; 3],
    pub rotation: [f32; 3],
    pub translation: [f32; 3],
    pub inverse: [[f32; 4]; 3],
    /// +6 and +96, as (offset, word).
    pub raw: Vec<(u32, u32)>,
}

/// Flag bit 25: the scale is (1, 1, 1).
pub const UNIT_SCALE: u32 = 1 << 25;
/// Flag bit 23: the scale is uniform.
pub const UNIFORM_SCALE: u32 = 1 << 23;

/// Bone `index` of a model, at `at`.
pub(crate) fn bone(ctx: &mut Ctx, at: u32, index: u32) -> Result<H3dBone, H3dError> {
    ctx.item(at, 100, "bone")?;
    ctx.take(at, "bone")?;
    let parent = ctx.half(at + 4)?;
    let parent = (parent != 0xFFFF).then_some(parent);
    if parent.is_some_and(|p| u32::from(p) >= index) {
        return Err(H3dError::format(
            "bone",
            "its parent does not come before it",
        ));
    }
    let name = ctx
        .name(at + 92)?
        .ok_or_else(|| H3dError::format("bone", "it has no name"))?;
    let m: [f32; 12] = ctx.floats(at + 44)?;
    Ok(H3dBone {
        name,
        parent,
        flags: ctx.word(at)?,
        scale: ctx.floats(at + 8)?,
        rotation: ctx.floats(at + 20)?,
        translation: ctx.floats(at + 32)?,
        inverse: [
            [m[0], m[1], m[2], m[3]],
            [m[4], m[5], m[6], m[7]],
            [m[8], m[9], m[10], m[11]],
        ],
        raw: vec![(6, u32::from(ctx.half(at + 6)?)), (96, ctx.word(at + 96)?)],
    })
}
