//! `.div` (`BADC`), beside the course model of Mario Kart 7: how far each piece of the model
//! reaches, seen from above. The game's tools made it from the first model of the CGFX, and so
//! does [`of_model`], to the last bit of all 40 courses; a model with other meshes needs another.
//!
//! A 16-byte header {`BADC`, file size, header size 0x10, 1000}, then `PAHS` and the count of
//! shapes, then per shape `MRTS`, how many pieces (lists of indices) and vertices it has (u16
//! each), and per piece four f32: the smallest x and z and the largest x and z it draws. All little-endian.

use crate::{ModelError, cgfx};

pub const MAGIC: &[u8; 4] = b"BADC";
const HEADER: usize = 16;

/// A shape's part of the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub vertices: u16,
    /// Per piece: min x, min z, max x, max z.
    pub boxes: Vec<[f32; 4]>,
}

/// The shapes of a `.div`; `None` for anything that is not one from its first to its last byte.
pub fn read(b: &[u8]) -> Option<Vec<Shape>> {
    let word = |at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?));
    let half = |at: usize| Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?));
    if !b.starts_with(MAGIC)
        || word(4)? as usize != b.len()
        || word(8)? as usize != HEADER
        || word(12)? != 1000
        || b.get(HEADER..HEADER + 4)? != b"PAHS"
    {
        return None;
    }
    let mut at = HEADER + 8;
    let mut shapes = Vec::new();
    for _ in 0..word(HEADER + 4)? {
        if b.get(at..at + 4)? != b"MRTS" {
            return None;
        }
        let (count, vertices) = (usize::from(half(at + 4)?), half(at + 6)?);
        at += 8;
        let floats = b.get(at..at + 16 * count)?;
        at += 16 * count;
        let float = |c: &[u8]| f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        shapes.push(Shape {
            vertices,
            boxes: floats
                .chunks_exact(16)
                .map(|c| [0, 4, 8, 12].map(|i| float(&c[i..])))
                .collect(),
        });
    }
    (at == b.len()).then_some(shapes)
}

/// The file of `shapes`.
pub fn write(shapes: &[Shape]) -> Vec<u8> {
    let mut body = b"PAHS".to_vec();
    body.extend((shapes.len() as u32).to_le_bytes());
    for s in shapes {
        body.extend(b"MRTS");
        body.extend((s.boxes.len() as u16).to_le_bytes());
        body.extend(s.vertices.to_le_bytes());
        body.extend(s.boxes.iter().flatten().flat_map(|v| v.to_le_bytes()));
    }
    let mut out = MAGIC.to_vec();
    for v in [HEADER + body.len(), HEADER, 1000] {
        out.extend((v as u32).to_le_bytes());
    }
    out.extend(body);
    out
}

/// What the first model of the CGFX `bytes` looks like from above.
pub fn of_model(bytes: &[u8]) -> Result<Vec<Shape>, ModelError> {
    let bad = |why: &str| ModelError::Export(format!("no .div for this model: {why}"));
    cgfx::ground(bytes)
        .ok_or_else(|| bad("its shapes do not read"))?
        .into_iter()
        .map(|(vertices, boxes)| {
            if u16::try_from(boxes.len()).is_err() {
                return Err(bad("a mesh has more than 65,535 parts"));
            }
            Ok(Shape {
                vertices: u16::try_from(vertices)
                    .map_err(|_| bad("a mesh has more than 65,535 vertices"))?,
                boxes,
            })
        })
        .collect()
}

/// What a front end says once the `.div` at `address` changed along with its model.
pub fn followed(address: &str) -> String {
    format!(
        "{address} went with it: how far each piece reaches, by which the game leaves out what is \
         not in view."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::cgfx_model;

    #[test]
    fn it_reads_writes_and_comes_from_the_model() {
        let shapes = of_model(&cgfx_model()).unwrap();
        assert!(!shapes.is_empty() && shapes.iter().all(|s| !s.boxes.is_empty()));
        let b = write(&shapes);
        assert_eq!(b[4..8], (b.len() as u32).to_le_bytes());
        assert_eq!(&b[8..20], b"\x10\0\0\0\xe8\x03\0\0PAHS");
        assert_eq!(read(&b), Some(shapes));
        // one byte more or less, another header, another count: none
        assert_eq!(read(&b[..b.len() - 1]), None);
        assert_eq!(read(&[&b[..], b"\0"].concat()), None);
        for at in [0, 8, 12, 16, 20, 24, 28] {
            let mut bad = b.clone();
            bad[at] ^= 1;
            assert_eq!(read(&bad), None, "{at}");
        }
        assert!(of_model(b"CGFX").is_err());
    }
}
