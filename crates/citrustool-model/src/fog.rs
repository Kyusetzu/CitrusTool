//! Fog: what lies far from the camera takes on its colour. A CGFX file has them in dictionary 7 of
//! its DATA block (type 0x40000042: the colour at +0xB4, and at +0xC8 a pointer to the kind, start,
//! end and density), a BCH in slot 7. Which one a scene uses is in the game's code, so the viewer
//! lets a person choose; it colours the materials whose flags ask for fog.

use crate::ModelError;
use crate::bin::Reader;
use crate::cgfx::{bad, data_block};

const FOGS_DICT: usize = 7;
const FOG: u32 = 0x4000_0042;

/// How a fog thickens from its start to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FogKind {
    Linear,
    Exponential,
    ExponentialSquared,
}

/// One fog.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fog {
    pub kind: FogKind,
    pub color: [f32; 3],
    /// Distances from the camera, along the way it looks.
    pub start: f32,
    pub end: f32,
    /// How fast the exponential kinds thicken.
    pub density: f32,
}

impl Fog {
    /// How much of a colour shows at this distance: all of it up to the start, none from the end.
    pub fn shows(&self, distance: f32) -> f32 {
        if distance <= self.start {
            return 1.0;
        }
        if distance >= self.end {
            return 0.0;
        }
        let way = (distance - self.start) / (self.end - self.start);
        let thick = way * self.density;
        let f = match self.kind {
            FogKind::Linear => 1.0 - way,
            FogKind::Exponential => (-thick).exp(),
            FogKind::ExponentialSquared => (-thick * thick).exp(),
        };
        // a damaged file may give no number at all
        if f.is_nan() { 1.0 } else { f.clamp(0.0, 1.0) }
    }

    /// This colour seen through the fog.
    pub fn over(&self, color: [f32; 4], distance: f32) -> [f32; 4] {
        let f = self.shows(distance);
        let mix = |i: usize| color[i] * f + self.color[i] * (1.0 - f);
        [mix(0), mix(1), mix(2), color[3]]
    }
}

/// The fogs of a CGFX file, by name.
pub fn fogs(bytes: &[u8]) -> Result<Vec<(String, Fog)>, ModelError> {
    let r = Reader::new(bytes);
    let data = data_block(&r)?;
    let dict = r
        .dict(data + 8 + FOGS_DICT * 8)
        .ok_or_else(|| bad("the fogs' dictionary cannot be read"))?;
    let mut out = Vec::new();
    for (name, at) in dict {
        let found = fog(&r, at).ok_or_else(|| bad(format!("the fog {name} cannot be read")))?;
        if let Some(fog) = found {
            out.push((name, fog));
        }
    }
    Ok(out)
}

fn fog(r: &Reader, at: usize) -> Option<Option<Fog>> {
    if r.u32(at)? != FOG {
        return Some(None);
    }
    let set = r.pointer(at + 0xC8)?;
    let number = |at: usize| r.f32(at).filter(|v| v.is_finite());
    Some(Some(Fog {
        kind: match r.u32(set)? {
            1 => FogKind::Linear,
            2 => FogKind::Exponential,
            3 => FogKind::ExponentialSquared,
            _ => return Some(None),
        },
        color: r
            .vec3(at + 0xB4)
            .filter(|c| c.iter().all(|v| v.is_finite()))?,
        start: number(set + 4)?,
        end: number(set + 8)?,
        density: number(set + 12)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fog_thickens_by_its_kind_from_start_to_end() {
        let of = |kind| Fog {
            kind,
            color: [0.0, 0.0, 1.0],
            start: 10.0,
            end: 30.0,
            density: 2.0,
        };
        let all = [
            (FogKind::Linear, 0.5),
            (FogKind::Exponential, (-1.0f32).exp()),
            (FogKind::ExponentialSquared, (-1.0f32).exp()),
        ];
        for (kind, half_way) in all {
            let f = of(kind);
            assert_eq!((f.shows(-5.0), f.shows(10.0)), (1.0, 1.0));
            assert!((f.shows(20.0) - half_way).abs() < 1e-6);
            assert_eq!((f.shows(30.0), f.shows(1e9)), (0.0, 0.0));
            assert!(f.shows(15.0) > f.shows(20.0) && f.shows(20.0) > f.shows(25.0));
        }
        // alpha stays; a start behind the end or no numbers at all stay calm
        let seen = of(FogKind::Linear).over([1.0, 0.0, 0.0, 0.25], 20.0);
        assert_eq!(seen, [0.5, 0.0, 0.5, 0.25]);
        for (start, end) in [(30.0, 10.0), (5.0, 5.0), (f32::NAN, f32::NAN)] {
            let f = Fog {
                start,
                end,
                ..of(FogKind::Exponential)
            };
            assert!((0.0..=1.0).contains(&f.shows(20.0)));
        }
    }

    #[test]
    fn a_files_fogs_are_read_and_a_damaged_one_fails() {
        let bytes = crate::testing::cgfx_lit();
        let list = fogs(&bytes).unwrap();
        // the one of a kind not known stays out
        assert_eq!(list.len(), 1);
        let want = Fog {
            kind: FogKind::Exponential,
            color: [0.5, 0.75, 1.0],
            start: -10.0,
            end: 90.0,
            density: 2.0,
        };
        assert_eq!(list[0], ("haze".to_string(), want));
        for cut in 0..bytes.len() {
            let _ = fogs(&bytes[..cut]);
        }
        let mut broken = bytes.clone();
        for at in (0..bytes.len()).step_by(4) {
            broken[at..at + 4].copy_from_slice(&[0xFF; 4]);
            let _ = fogs(&broken);
            broken[at..at + 4].copy_from_slice(&bytes[at..at + 4]);
        }
    }
}
