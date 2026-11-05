//! The GPU's texture combiner arithmetic, shared by models and layouts.

/// How a combiner stage mixes its three inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Combine {
    #[default]
    Replace,
    Modulate,
    Add,
    AddSigned,
    Interpolate,
    Subtract,
    Dot3Rgb,
    Dot3Rgba,
    MultAdd,
    AddMult,
}

/// What a stage takes from an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Operand {
    /// 0 colour (or alpha for the alpha path), 1 alpha, 2 red, 3 green, 4 blue.
    pub channel: u8,
    pub invert: bool,
}

/// One channel of a stage.
pub fn combine(mode: Combine, a: f32, b: f32, c: f32) -> f32 {
    match mode {
        Combine::Replace => a,
        Combine::Modulate => a * b,
        Combine::Add => a + b,
        Combine::AddSigned => a + b - 0.5,
        Combine::Interpolate => a * c + b * (1.0 - c),
        Combine::Subtract => a - b,
        Combine::Dot3Rgb | Combine::Dot3Rgba => a,
        Combine::MultAdd => a * b + c,
        Combine::AddMult => (a + b).min(1.0) * c,
    }
}

/// An input after its operand.
pub fn input(color: [f32; 4], op: Operand, is_alpha: bool) -> [f32; 4] {
    let c = match (op.channel, is_alpha) {
        (0, false) => color,
        (0, true) | (1, _) => [color[3]; 4],
        (2, _) => [color[0]; 4],
        (3, _) => [color[1]; 4],
        _ => [color[2]; 4],
    };
    if op.invert {
        [1.0 - c[0], 1.0 - c[1], 1.0 - c[2], 1.0 - c[3]]
    } else {
        c
    }
}
