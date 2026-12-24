//! KCL, the ground and walls a game collides with (Mario Kart 7's courses and objects, Super Mario
//! 3D Land's stages): triangles, each with a number that says what surface it is. A triangle is
//! kept as one corner, its height and the normals of its face and its three edges; an octree over
//! them tells the game which ones are near. The file has no magic: its header's offsets tell it.
//!
//! Read as one model with a mesh and a coloured material for each surface, so the viewer and every
//! export work on it. It is not written.
//!
//! In Super Mario 3D Land the number is a row of the table beside the file (`.pa`, [`Rows`]), and
//! many rows say the same: there a surface is what the row says.

use std::collections::BTreeMap;

use crate::ModelError;
use crate::bin::Reader;
use crate::scene::{Cull, Material, Mesh, Model, Stage};

/// The header: Mario Kart 7's holds the sphere radius too, Super Mario 3D Land's ends before it.
const HEADERS: [usize; 2] = [0x38, 0x3C];

/// How many first bytes [`is_kcl`] needs.
pub const HEAD: usize = 0x3C;

/// What the model is called.
pub const NAME: &str = "Collision";

/// Why a collision file does not change.
pub const ONLY_READ: &str = "a collision file is only viewed and exported, not changed";

/// Farther out no corner is a real one: the files' reach some 100,000 units.
const FAR: f32 = 1e7;

/// A triangle as the file keeps it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prism {
    pub height: f32,
    /// Places in the file's lists.
    pub vertex: u16,
    pub face: u16,
    pub edges: [u16; 3],
    /// What surface it is.
    pub attribute: u16,
}

/// A collision file without its octree.
#[derive(Debug, Clone, PartialEq)]
pub struct Collision {
    pub vertices: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub prisms: Vec<Prism>,
    /// How deep below its face a triangle still holds.
    pub depth: f32,
    /// The radius of the sphere it was made for.
    pub radius: Option<f32>,
    /// Where the octree begins, and its size.
    pub origin: [f32; 3],
    pub size: [u32; 3],
}

/// Where the lists lie: vertices, normals, prisms, octree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Places {
    pub vertices: usize,
    pub normals: usize,
    pub prisms: usize,
    pub octree: usize,
}

/// The lists' places, when `head` (at least the first 0x38 bytes) is a collision file's header.
pub fn places(head: &[u8]) -> Option<Places> {
    let r = Reader::new(head);
    let at = |o: usize| r.u32(o).map(|v| v as usize);
    let p = Places {
        vertices: at(0)?,
        normals: at(4)?,
        // the game counts prisms from 1
        prisms: at(8)?.checked_add(0x10)?,
        octree: at(12)?,
    };
    let list = |from: usize, to: usize, row: usize| {
        to.checked_sub(from).is_some_and(|n| n > 0 && n % row == 0)
    };
    // a mask leaves the low bits of the grid free
    let mask = |o: usize| {
        r.u32(o)
            .is_some_and(|m| m != 0 && (!m).wrapping_add(1).is_power_of_two())
    };
    let finite = |o: usize| r.f32(o).is_some_and(|v| v.is_finite() && v.abs() < FAR);
    let shifts = |o: usize| r.u32(o).is_some_and(|v| v < 32);
    (HEADERS.contains(&p.vertices)
        && list(p.vertices, p.normals, 12)
        && list(p.normals, p.prisms, 12)
        && list(p.prisms, p.octree, 16)
        && r.f32(0x10).is_some_and(|d| d > 0.0 && d < FAR)
        && [0x14, 0x18, 0x1C].into_iter().all(finite)
        && [0x20, 0x24, 0x28].into_iter().all(mask)
        && [0x2C, 0x30, 0x34].into_iter().all(shifts))
    .then_some(p)
}

/// Whether a file of `len` bytes that starts as `head` ([`HEAD`] bytes of it) is a collision file.
pub fn is_kcl(head: &[u8], len: u64) -> bool {
    places(head).is_some_and(|p| (p.octree as u64) < len)
}

/// How many triangles the header states.
pub fn triangles(head: &[u8]) -> Option<usize> {
    places(head).map(|p| (p.octree - p.prisms) / 16)
}

pub fn read(bytes: &[u8]) -> Result<Collision, ModelError> {
    let bad = |why: &str| ModelError::format("KCL", why);
    let p = places(bytes).ok_or_else(|| bad("not a collision file"))?;
    if p.octree >= bytes.len() {
        return Err(bad("the file ends early"));
    }
    let r = Reader::new(bytes);
    let end = || bad("the file ends early");
    let points = |from: usize, to: usize| -> Result<Vec<[f32; 3]>, ModelError> {
        (from..to)
            .step_by(12)
            .map(|o| Some([r.f32(o)?, r.f32(o + 4)?, r.f32(o + 8)?]))
            .collect::<Option<_>>()
            .ok_or_else(end)
    };
    let vertices = points(p.vertices, p.normals)?;
    let normals = points(p.normals, p.prisms)?;
    let mut prisms = Vec::new();
    for o in (p.prisms..p.octree).step_by(16) {
        let half = |i: usize| r.u16(o + 4 + 2 * i).ok_or_else(end);
        let prism = Prism {
            height: r.f32(o).ok_or_else(end)?,
            vertex: half(0)?,
            face: half(1)?,
            edges: [half(2)?, half(3)?, half(4)?],
            attribute: half(5)?,
        };
        let normal = |n: u16| usize::from(n) < normals.len();
        if usize::from(prism.vertex) >= vertices.len()
            || !normal(prism.face)
            || !prism.edges.into_iter().all(normal)
        {
            return Err(bad("a triangle names a point the file does not have"));
        }
        prisms.push(prism);
    }
    let three = |o: usize| [r.u32(o), r.u32(o + 4), r.u32(o + 8)].map(Option::unwrap_or_default);
    Ok(Collision {
        depth: r.f32(0x10).ok_or_else(end)?,
        radius: (p.vertices == HEADERS[1]).then(|| r.f32(0x38)).flatten(),
        origin: three(0x14).map(f32::from_bits),
        size: three(0x20).map(|m| (!m).wrapping_add(1)),
        vertices,
        normals,
        prisms,
    })
}

/// The table beside a collision file (`.pa`): what each row's surface is, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rows(Vec<String>);

/// The table's fields by the hash of their names, and what they are called here.
const FIELDS: [(&str, &str); 5] = [
    ("Sound_code", "sound"),
    ("Floor_code", "floor"),
    ("Floor2_code", "floor 2"),
    ("Wall_code", "wall"),
    ("Camera_through", "camera"),
];

fn hash(name: &str) -> u32 {
    name.bytes()
        .fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(u32::from(c)))
}

impl Rows {
    pub fn read(bytes: &[u8]) -> Option<Rows> {
        let r = Reader::new(bytes);
        let [count, fields, data, size] = [0, 4, 8, 12].map(|o| r.u32(o).map(|v| v as usize));
        let (count, fields, data, size) = (count?, fields?, data?, size?);
        // the header, twelve bytes a field, the rows: no number runs past the file
        let end = count.checked_mul(size)?.checked_add(data)?;
        if fields > 32 || data != 0x10 + 12 * fields || size < 4 || end > bytes.len() {
            return None;
        }
        let mut columns = Vec::new();
        for i in 0..fields {
            let o = 0x10 + 12 * i;
            let key = r.u32(o)?;
            let word = FIELDS
                .iter()
                .find(|(name, _)| hash(name) == key)
                .map_or_else(|| format!("0x{key:08X}"), |(_, word)| (*word).to_string());
            let (mask, at, shift) = (r.u32(o + 4)?, usize::from(r.u16(o + 8)?), r.u8(o + 10)?);
            if at + 4 > size || shift > 31 {
                return None;
            }
            columns.push((word, mask, at, shift));
        }
        let row = |i: usize| -> Option<String> {
            let mut out = Vec::new();
            for (word, mask, at, shift) in &columns {
                let value = (r.u32(data + i * size + at)? & mask) >> shift;
                if value > 0 {
                    out.push(format!("{word} {value}"));
                }
            }
            Some(if out.is_empty() {
                "Plain".to_string()
            } else {
                out.join(", ")
            })
        };
        (0..count).map(row).collect::<Option<_>>().map(Rows)
    }
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Collision {
    /// The corners of a triangle, seen anticlockwise from the side its face points to; None for
    /// one without an area (some files keep a few).
    pub fn corners(&self, p: &Prism) -> Option<[[f32; 3]; 3]> {
        let normal = |i: u16| self.normals.get(usize::from(i)).copied();
        let from = *self.vertices.get(usize::from(p.vertex))?;
        let n = normal(p.face)?;
        let [a, b, c] = p.edges.map(normal);
        let (a, b, c) = (a?, b?, c?);
        let corner = |edge: [f32; 3]| {
            let along = cross(edge, n);
            let t = p.height / dot(along, c);
            let at = [0, 1, 2].map(|i| from[i] + along[i] * t);
            at.iter()
                .all(|v| v.is_finite() && v.abs() < FAR)
                .then_some(at)
        };
        let (second, third) = (corner(b)?, corner(a)?);
        let side = |to: [f32; 3]| [0, 1, 2].map(|i| to[i] - from[i]);
        let up = cross(side(second), side(third));
        if up == [0.0; 3] {
            return None;
        }
        Some(if dot(up, n) < 0.0 {
            [from, third, second]
        } else {
            [from, second, third]
        })
    }

    /// What the surface of a triangle is called. Mario Kart 7 keeps the kind in the low five bits
    /// of the number: up to 0x0E they are ground, 0x10 to 0x16 walls. Super Mario 3D Land's is a
    /// row of `rows`; without them, only where the triangle faces is told.
    fn surface(&self, p: &Prism, rows: Option<&Rows>) -> String {
        let number = p.attribute;
        match (self.radius, number & 0x1F) {
            (Some(_), 0x00..=0x0E) => format!("Ground 0x{number:04X}"),
            (Some(_), 0x10..=0x16) => format!("Wall 0x{number:04X}"),
            (Some(_), _) => format!("Other 0x{number:04X}"),
            (None, _) => match rows.map(|r| r.0.get(usize::from(number))) {
                Some(Some(row)) => row.clone(),
                Some(None) => format!("Row {number}, not in the table"),
                None => {
                    let up = self.normals.get(usize::from(p.face)).map_or(0.0, |n| n[1]);
                    if up > 0.5 {
                        "Ground"
                    } else if up < -0.5 {
                        "Ceiling"
                    } else {
                        "Wall"
                    }
                    .to_string()
                }
            },
        }
    }

    /// One mesh and material per surface, in their names' order.
    pub fn model(&self, rows: Option<&Rows>) -> Model {
        let names: Vec<String> = self.prisms.iter().map(|p| self.surface(p, rows)).collect();
        let mut places: BTreeMap<&str, usize> = names.iter().map(|n| (n.as_str(), 0)).collect();
        let mut out = Model {
            name: NAME.to_string(),
            ..Model::default()
        };
        for (i, (name, at)) in places.iter_mut().enumerate() {
            *at = i;
            out.materials.push(paint(name, i));
            out.meshes.push(Mesh {
                name: (*name).to_string(),
                material: i,
                visible: true,
                ..Mesh::default()
            });
        }
        let mut flat = 0;
        for (p, name) in self.prisms.iter().zip(&names) {
            let Some(corners) = self.corners(p) else {
                flat += 1;
                continue;
            };
            let mesh = &mut out.meshes[places[name.as_str()]];
            let first = mesh.positions.len() as u32;
            mesh.positions.extend(corners);
            mesh.normals.extend([self.normals[usize::from(p.face)]; 3]);
            mesh.indices.extend([first, first + 1, first + 2]);
        }
        if flat > 0 {
            let what = if flat == 1 {
                "1 triangle has"
            } else {
                &format!("{flat} triangles have")
            };
            out.notes.push(format!("{what} no area: not drawn"));
        }
        out
    }
}

/// A lit material for the surface at `place` among the file's: neighbours' hues lie far apart.
fn paint(name: &str, place: usize) -> Material {
    let hue = (place as f32 * 0.618_034 + 0.3).fract() * 6.0;
    let light = 0.95 - 0.12 * (place / 8 % 4) as f32;
    let part = |shift: f32| {
        let away = ((hue + shift) % 6.0 - 3.0).abs() - 1.0;
        light * (0.45 + 0.4 * away.clamp(0.0, 1.0))
    };
    let color = [part(0.0), part(4.0), part(2.0), 1.0];
    Material {
        name: name.to_string(),
        ambient: color,
        diffuse: color,
        vertex_lighting: true,
        // the lit colour goes through all six stages as it is
        stages: std::array::from_fn(|i| {
            let from = if i == 0 {
                crate::scene::Source::Primary
            } else {
                crate::scene::Source::Previous
            };
            Stage {
                color_sources: [from; 3],
                alpha_sources: [from; 3],
                color_scale: 1.0,
                alpha_scale: 1.0,
                ..Stage::default()
            }
        }),
        depth_test: true,
        depth_write: true,
        cull: Cull::Never,
        ..Material::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{kcl_bytes, pa_bytes};

    #[test]
    fn a_collision_file_is_a_model_of_its_surfaces() {
        for radius in [true, false] {
            let b = kcl_bytes(radius);
            assert!(is_kcl(&b[..HEAD], b.len() as u64));
            assert_eq!(triangles(&b), Some(4));
            let c = read(&b).unwrap();
            assert_eq!(c.radius, radius.then_some(25.0));
            assert_eq!((c.depth, c.size), (30.0, [64, 64, 128]));
            // the corners the builder was given, from either winding
            let first = c.corners(&c.prisms[0]).unwrap();
            for (got, want) in first.iter().flatten().zip([
                0.0, 0.0, 0.0, 0.0, 0.0, 40.0, 30.0, 0.0, 0.0, //
            ]) {
                assert!((got - want).abs() < 1e-3, "{first:?}");
            }
            let m = c.model(None);
            let names: Vec<&str> = m.meshes.iter().map(|m| m.name.as_str()).collect();
            let want: &[&str] = if radius {
                &["Ground 0x0100", "Other 0x0119", "Wall 0x0110"]
            } else {
                &["Ground", "Wall"]
            };
            assert_eq!(names, want);
            // the last one has no area
            assert_eq!(m.notes, ["1 triangle has no area: not drawn"]);
            let drawn: Vec<usize> = m.meshes.iter().map(Mesh::triangles).collect();
            assert_eq!(drawn, if radius { vec![1, 0, 2] } else { vec![1, 2] });
            for mesh in &m.meshes {
                for t in mesh.indices.chunks(3) {
                    let p = |i: usize| mesh.positions[t[i] as usize];
                    let side = |i: usize| [0, 1, 2].map(|k| p(i)[k] - p(0)[k]);
                    let up = cross(side(1), side(2));
                    assert!(dot(up, mesh.normals[t[0] as usize]) > 0.0);
                }
            }
            // each surface has a colour of its own
            let colors: Vec<_> = m.materials.iter().map(|m| m.diffuse).collect();
            assert!(colors.windows(2).all(|c| c[0] != c[1]));
        }
    }

    #[test]
    fn the_table_beside_it_names_the_surfaces() {
        // rows 0 to 299: sound 2, nothing, sound 2 and wall 1, over and over
        let table = pa_bytes(
            &(0..300)
                .map(|i| [2, 0, 0x0008_0002][i % 3])
                .collect::<Vec<_>>(),
        );
        let rows = Rows::read(&table).unwrap();
        let c = read(&kcl_bytes(false)).unwrap();
        let names = |rows: &Rows| -> Vec<String> {
            let m = c.model(Some(rows));
            m.meshes.into_iter().map(|m| m.name).collect()
        };
        // 0x100, 0x110 and 0x119 leave 1, 2 and 2 over
        assert_eq!(names(&rows), ["Plain", "sound 2, wall 1"]);
        let short = Rows::read(&pa_bytes(&[0; 257])).unwrap();
        let far = [
            "Plain",
            "Row 272, not in the table",
            "Row 281, not in the table",
        ];
        assert_eq!(names(&short), far);
        // Mario Kart 7's numbers are none of its rows
        let own = read(&kcl_bytes(true)).unwrap();
        assert_eq!(own.model(Some(&rows)), own.model(None));
        for len in 0..table.len() {
            let _ = Rows::read(&table[..len]);
        }
        for at in 0..0x4C {
            let mut b = table.clone();
            b[at] = 0xFF;
            let _ = Rows::read(&b);
        }
    }

    #[test]
    fn a_damaged_collision_file_is_an_error_not_a_panic() {
        let good = kcl_bytes(true);
        for len in 0..good.len() {
            let _ = read(&good[..len]).map(|c| c.model(None));
        }
        for at in 0..good.len() {
            for v in [0, 0x7F, 0xFF] {
                let mut b = good.clone();
                b[at] = v;
                let _ = read(&b).map(|c| c.model(None));
            }
        }
        // a triangle that names a normal past the list
        let mut b = good.clone();
        let p = places(&b).unwrap().prisms;
        b[p + 6..p + 8].copy_from_slice(&900u16.to_le_bytes());
        assert!(read(&b).unwrap_err().to_string().contains("does not have"));
        assert!(!is_kcl(&good[..0x30], good.len() as u64));
        assert!(!is_kcl(&good, 0x40));
        assert!(!is_kcl(&[0; 0x3C], 0x1000));
    }
}
