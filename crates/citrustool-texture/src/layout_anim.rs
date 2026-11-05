//! BCLAN: an animation of a layout. `pai1` lists the images it may show and, per pane or material,
//! tags of curves over the fields. Sampling a frame writes the values into a copy of the `Layout`.

use crate::TextureError;
use crate::layout::{
    Layout, MapTransform, PaneKind, Surface, bad, f32_at, name_at, u8_at, u16_at, u32_at,
};

/// A key of a curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    pub frame: f32,
    pub value: f32,
    pub slope: f32,
}

/// What a curve's keys do between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurveKind {
    Step,
    Hermite,
}

/// One field's curve.
#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    /// A material's map, for the tags of maps.
    pub index: u8,
    pub target: u8,
    pub kind: CurveKind,
    pub keys: Vec<Key>,
}

impl Curve {
    /// The value at `frame`; before the first and after the last key it holds.
    pub fn sample(&self, frame: f32) -> Option<f32> {
        let first = self.keys.first()?;
        if frame <= first.frame {
            return Some(first.value);
        }
        let after = self.keys.iter().position(|k| k.frame > frame);
        let Some(after) = after else {
            return self.keys.last().map(|k| k.value);
        };
        let (a, b) = (self.keys[after - 1], self.keys[after]);
        if self.kind == CurveKind::Step {
            return Some(a.value);
        }
        let h = b.frame - a.frame;
        let t = (frame - a.frame) / h;
        let (t2, t3) = (t * t, t * t * t);
        Some(
            (2.0 * t3 - 3.0 * t2 + 1.0) * a.value
                + (t3 - 2.0 * t2 + t) * h * a.slope
                + (-2.0 * t3 + 3.0 * t2) * b.value
                + (t3 - t2) * h * b.slope,
        )
    }
}

/// The fields a tag holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    /// `CLPA`: place, turn, scale, size.
    Pane,
    /// `CLVI`: visible.
    Visible,
    /// `CLVC`: the corners' colours, the pane's alpha.
    VertexColor,
    /// `CLMC`: the material's colours.
    MaterialColor,
    /// `CLTS`: a map's transform.
    MapTransform,
    /// `CLTP`: a map's image.
    MapImage,
}

/// The curves for one pane or material.
#[derive(Debug, Clone, PartialEq)]
pub struct Content {
    pub name: String,
    pub is_material: bool,
    pub tags: Vec<(Tag, Vec<Curve>)>,
}

/// An animation as read.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutAnim {
    pub frames: u16,
    pub looped: bool,
    pub images: Vec<String>,
    pub contents: Vec<Content>,
}

/// Spends from what a file can hold: offsets may point at the same data again and again, and a
/// small file must not unfold into more than itself.
fn spend(left: &mut usize, bytes: usize) -> Result<(), TextureError> {
    *left = left
        .checked_sub(bytes)
        .ok_or_else(|| bad("an animation that names the same data again and again"))?;
    Ok(())
}

fn curve(b: &[u8], at: usize, left: &mut usize) -> Result<Curve, TextureError> {
    let kind = match u8_at(b, at + 2)? {
        1 => CurveKind::Step,
        2 => CurveKind::Hermite,
        other => {
            return Err(TextureError::Unsupported(format!(
                "BCLAN curve type {other}"
            )));
        }
    };
    let count = usize::from(u16_at(b, at + 4)?);
    spend(left, 12 + 8 * count)?;
    let from = at + u32_at(b, at + 8)? as usize;
    let mut keys = Vec::with_capacity(count.min(b.len() / 8));
    for i in 0..count {
        keys.push(match kind {
            CurveKind::Step => {
                let p = from + 8 * i;
                Key {
                    frame: f32_at(b, p)?,
                    value: f32::from(u16_at(b, p + 4)?),
                    slope: 0.0,
                }
            }
            CurveKind::Hermite => {
                let p = from + 12 * i;
                Key {
                    frame: f32_at(b, p)?,
                    value: f32_at(b, p + 4)?,
                    slope: f32_at(b, p + 8)?,
                }
            }
        });
    }
    Ok(Curve {
        index: u8_at(b, at)?,
        target: u8_at(b, at + 1)?,
        kind,
        keys,
    })
}

fn tag_of(magic: &[u8]) -> Option<Tag> {
    Some(match magic {
        b"CLPA" => Tag::Pane,
        b"CLVI" => Tag::Visible,
        b"CLVC" => Tag::VertexColor,
        b"CLMC" => Tag::MaterialColor,
        b"CLTS" => Tag::MapTransform,
        b"CLTP" => Tag::MapImage,
        _ => return None,
    })
}

fn content(b: &[u8], at: usize, left: &mut usize) -> Result<Content, TextureError> {
    spend(left, 0x18)?;
    let count = usize::from(u8_at(b, at + 0x14)?);
    let mut tags = Vec::new();
    for t in 0..count {
        let tag = at + u32_at(b, at + 0x18 + 4 * t)? as usize;
        let magic = b
            .get(tag..tag + 4)
            .ok_or_else(|| bad("an animation tag is outside the file"))?;
        // a tag this reader does not know stays unplayed
        let Some(which) = tag_of(magic) else { continue };
        spend(left, 8)?;
        let entries = usize::from(u8_at(b, tag + 4)?);
        let mut curves = Vec::new();
        for e in 0..entries {
            curves.push(curve(b, tag + u32_at(b, tag + 8 + 4 * e)? as usize, left)?);
        }
        tags.push((which, curves));
    }
    Ok(Content {
        name: name_at(b, at, 0x14)?,
        is_material: u8_at(b, at + 0x15)? == 1,
        tags,
    })
}

/// Reads a BCLAN.
pub fn read(b: &[u8]) -> Result<LayoutAnim, TextureError> {
    if b.get(..4) != Some(b"CLAN".as_slice()) {
        return Err(bad("no CLAN header"));
    }
    let mut at = usize::from(u16_at(b, 6)?);
    for _ in 0..u32_at(b, 0x10)? {
        let magic = b
            .get(at..at + 4)
            .ok_or_else(|| bad("a section is missing"))?;
        let len = u32_at(b, at + 4)? as usize;
        if len < 8 || at.checked_add(len).is_none_or(|end| end > b.len()) {
            return Err(bad("a section runs past the end"));
        }
        if magic == b"pai1" {
            let within = &b[..at + len];
            let images = usize::from(u16_at(within, at + 0xC)?);
            let contents = usize::from(u16_at(within, at + 0xE)?);
            let table = at + u32_at(within, at + 0x10)? as usize;
            let image_table = at + 0x14;
            let mut names = Vec::with_capacity(images);
            for i in 0..images {
                let p = image_table + u32_at(within, image_table + 4 * i)? as usize;
                names.push(name_at(within, p, 0x100)?);
            }
            let mut left = b.len();
            let mut list = Vec::with_capacity(contents);
            for c in 0..contents {
                list.push(content(
                    within,
                    at + u32_at(within, table + 4 * c)? as usize,
                    &mut left,
                )?);
            }
            return Ok(LayoutAnim {
                frames: u16_at(within, at + 8)?,
                looped: u8_at(within, at + 0xA)? != 0,
                images: names,
                contents: list,
            });
        }
        at += len;
    }
    Err(bad("no pai1 section"))
}

fn byte(v: f32) -> u8 {
    v.clamp(0.0, 255.0) as u8
}

fn corner_colors(surface: &mut Surface, target: u8, value: f32) {
    let (corner, channel) = (usize::from(target / 4), usize::from(target % 4));
    if let Some(c) = surface.colors.get_mut(corner) {
        c[channel] = byte(value);
    }
}

impl LayoutAnim {
    /// `layout` as it stands at `frame`.
    pub fn apply(&self, layout: &mut Layout, frame: f32) {
        for content in &self.contents {
            if content.is_material {
                self.apply_material(layout, content, frame);
            } else {
                apply_pane(layout, content, frame);
            }
        }
    }

    fn apply_material(&self, layout: &mut Layout, content: &Content, frame: f32) {
        let Some(m) = layout.materials.iter_mut().find(|m| m.name == content.name) else {
            return;
        };
        for (tag, curves) in &content.tags {
            for c in curves {
                let Some(v) = c.sample(frame) else { continue };
                match tag {
                    Tag::MaterialColor => {
                        let (slot, channel) =
                            (usize::from(c.target / 4), usize::from(c.target % 4));
                        if slot == 0 {
                            m.black[channel] = byte(v);
                        } else if let Some(color) = m.colors.get_mut(slot - 1) {
                            color[channel] = byte(v);
                        }
                    }
                    Tag::MapTransform => {
                        let i = usize::from(c.index);
                        while m.transforms.len() <= i {
                            m.transforms.push(MapTransform {
                                translate: [0.0; 2],
                                rotate: 0.0,
                                scale: [1.0; 2],
                            });
                        }
                        let t = &mut m.transforms[i];
                        match c.target {
                            0 => t.translate[0] = v,
                            1 => t.translate[1] = v,
                            2 => t.rotate = v,
                            3 => t.scale[0] = v,
                            4 => t.scale[1] = v,
                            _ => {}
                        }
                    }
                    Tag::MapImage => {
                        if let (Some(map), Some(name)) = (
                            m.maps.get_mut(usize::from(c.index)),
                            self.images.get(v as usize),
                        ) {
                            map.image = name.clone();
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn apply_pane(layout: &mut Layout, content: &Content, frame: f32) {
    let Some(p) = layout.panes.iter_mut().find(|p| p.name == content.name) else {
        return;
    };
    for (tag, curves) in &content.tags {
        for c in curves {
            let Some(v) = c.sample(frame) else { continue };
            match tag {
                Tag::Pane => match c.target {
                    0..=2 => p.translate[usize::from(c.target)] = v,
                    3..=5 => p.rotate[usize::from(c.target) - 3] = v,
                    6 | 7 => p.scale[usize::from(c.target) - 6] = v,
                    8 | 9 => p.size[usize::from(c.target) - 8] = v,
                    _ => {}
                },
                Tag::Visible => p.visible = v != 0.0,
                Tag::VertexColor => {
                    if c.target == 16 {
                        p.alpha = byte(v);
                        continue;
                    }
                    match &mut p.kind {
                        PaneKind::Picture(s) => corner_colors(s, c.target, v),
                        PaneKind::Window(w) => corner_colors(&mut w.content, c.target, v),
                        PaneKind::Text(t) => {
                            // the two upper corners are its upper colour, the lower its lower
                            let channel = usize::from(c.target % 4);
                            match c.target / 4 {
                                0 | 1 => t.top[channel] = byte(v),
                                _ => t.bottom[channel] = byte(v),
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout;
    use crate::testing::{TestCurve, TestKind, TestMaterial, TestPane, anim_bytes, layout_bytes};

    fn base() -> Layout {
        let mut root = TestPane::new("root", TestKind::Null, [10.0, 10.0]);
        root.children.push(TestPane::picture("pic", [4.0, 4.0]));
        root.children.push(TestPane::new(
            "text",
            TestKind::Text {
                material: 0,
                font: 0,
                string: vec![],
                size: [8.0, 8.0],
            },
            [4.0, 4.0],
        ));
        layout::read(&layout_bytes(
            [10.0, 10.0],
            &["a.bclim"],
            &[],
            &[TestMaterial::with_image("mat", 0)],
            &root,
        ))
        .unwrap()
    }

    fn line(target: u8, from: f32, to: f32) -> TestCurve {
        (0, target, 2, vec![(0.0, from, 0.0), (10.0, to, 0.0)])
    }

    fn step(target: u8, values: &[(f32, f32)]) -> TestCurve {
        (
            0,
            target,
            1,
            values.iter().map(|&(f, v)| (f, v, 0.0)).collect(),
        )
    }

    #[test]
    fn hermite_runs_through_its_keys_and_holds_outside() {
        let c = Curve {
            index: 0,
            target: 0,
            kind: CurveKind::Hermite,
            keys: vec![
                Key {
                    frame: 0.0,
                    value: 0.0,
                    slope: 0.0,
                },
                Key {
                    frame: 10.0,
                    value: 10.0,
                    slope: 0.0,
                },
            ],
        };
        assert_eq!(c.sample(-5.0), Some(0.0));
        assert_eq!(c.sample(0.0), Some(0.0));
        assert_eq!(c.sample(5.0), Some(5.0), "halfway with flat ends");
        assert!(c.sample(2.0).unwrap() < 2.0, "eases in");
        assert_eq!(c.sample(10.0), Some(10.0));
        assert_eq!(c.sample(99.0), Some(10.0));
    }

    #[test]
    fn slopes_count() {
        let c = Curve {
            index: 0,
            target: 0,
            kind: CurveKind::Hermite,
            keys: vec![
                Key {
                    frame: 0.0,
                    value: 0.0,
                    slope: 1.0,
                },
                Key {
                    frame: 10.0,
                    value: 10.0,
                    slope: 1.0,
                },
            ],
        };
        assert!(
            (c.sample(3.0).unwrap() - 3.0).abs() < 1e-5,
            "a straight line"
        );
    }

    #[test]
    fn step_holds_until_the_next_key() {
        let c = Curve {
            index: 0,
            target: 0,
            kind: CurveKind::Step,
            keys: vec![
                Key {
                    frame: 0.0,
                    value: 1.0,
                    slope: 0.0,
                },
                Key {
                    frame: 5.0,
                    value: 2.0,
                    slope: 0.0,
                },
            ],
        };
        assert_eq!(c.sample(4.9), Some(1.0));
        assert_eq!(c.sample(5.0), Some(2.0));
    }

    #[test]
    fn a_curve_with_no_keys_changes_nothing() {
        let bytes = anim_bytes(
            1,
            false,
            &[],
            &[("pic", false, vec![(b"CLPA", vec![(0, 0, 2, vec![])])])],
        );
        let mut l = base();
        read(&bytes).unwrap().apply(&mut l, 0.0);
        assert_eq!(l, base());
    }

    #[test]
    fn each_pane_tag_reaches_its_field() {
        let bytes = anim_bytes(
            10,
            true,
            &[],
            &[(
                "pic",
                false,
                vec![
                    (
                        b"CLPA",
                        vec![
                            line(0, 0.0, 10.0),
                            line(1, 0.0, 20.0),
                            line(5, 0.0, 30.0),
                            line(6, 1.0, 2.0),
                            line(9, 4.0, 8.0),
                        ],
                    ),
                    (b"CLVI", vec![step(0, &[(0.0, 1.0), (5.0, 0.0)])]),
                    (b"CLVC", vec![line(16, 255.0, 0.0), line(0, 0.0, 100.0)]),
                ],
            )],
        );
        let anim = read(&bytes).unwrap();
        assert_eq!((anim.frames, anim.looped), (10, true));
        let mut l = base();
        anim.apply(&mut l, 10.0);
        let p = &l.panes[1];
        assert_eq!(p.translate[..2], [10.0, 20.0]);
        assert_eq!(p.rotate[2], 30.0);
        assert_eq!(p.scale[0], 2.0);
        assert_eq!(p.size[1], 8.0);
        assert!(!p.visible);
        assert_eq!(p.alpha, 0);
        let PaneKind::Picture(s) = &p.kind else {
            panic!("a picture");
        };
        assert_eq!(s.colors[0][0], 100);
    }

    #[test]
    fn each_material_tag_reaches_its_field() {
        let bytes = anim_bytes(
            10,
            false,
            &["a.bclim", "b.bclim"],
            &[(
                "mat",
                true,
                vec![
                    (
                        b"CLMC",
                        vec![line(0, 0.0, 9.0), line(4, 0.0, 200.0), line(27, 0.0, 77.0)],
                    ),
                    (
                        b"CLTS",
                        vec![line(0, 0.0, 0.5), line(2, 0.0, 90.0), line(4, 1.0, 3.0)],
                    ),
                    (b"CLTP", vec![step(0, &[(0.0, 0.0), (5.0, 1.0)])]),
                ],
            )],
        );
        let mut l = base();
        read(&bytes).unwrap().apply(&mut l, 10.0);
        let m = &l.materials[0];
        assert_eq!(m.black[0], 9);
        assert_eq!(m.colors[0][0], 200);
        assert_eq!(m.colors[5][3], 77);
        assert_eq!(m.transforms[0].translate[0], 0.5);
        assert_eq!(m.transforms[0].rotate, 90.0);
        assert_eq!(m.transforms[0].scale[1], 3.0);
        assert_eq!(m.maps[0].image, "b.bclim");
    }

    #[test]
    fn a_text_box_takes_corner_colours_as_upper_and_lower() {
        let bytes = anim_bytes(
            1,
            false,
            &[],
            &[(
                "text",
                false,
                vec![(b"CLVC", vec![line(1, 7.0, 7.0), line(8, 9.0, 9.0)])],
            )],
        );
        let mut l = base();
        read(&bytes).unwrap().apply(&mut l, 0.0);
        let PaneKind::Text(t) = &l.panes[2].kind else {
            panic!("a text box");
        };
        assert_eq!((t.top[1], t.bottom[0]), (7, 9));
    }

    #[test]
    fn what_names_nothing_is_passed_over() {
        let bytes = anim_bytes(
            1,
            false,
            &[],
            &[
                ("gone", false, vec![(b"CLPA", vec![line(0, 1.0, 1.0)])]),
                ("gone", true, vec![(b"CLMC", vec![line(0, 1.0, 1.0)])]),
                ("pic", false, vec![(b"XXXX", vec![line(0, 1.0, 1.0)])]),
            ],
        );
        let mut l = base();
        read(&bytes).unwrap().apply(&mut l, 0.0);
        assert_eq!(l, base());
    }

    #[test]
    fn cut_or_damaged_files_are_errors_not_panics() {
        let b = anim_bytes(
            10,
            false,
            &["a.bclim"],
            &[("pic", false, vec![(b"CLPA", vec![line(0, 0.0, 1.0)])])],
        );
        for cut in 0..b.len() {
            let _ = read(&b[..cut]);
        }
        for at in 0..b.len() {
            let mut d = b.clone();
            d[at] ^= 0xFF;
            let _ = read(&d);
        }
        assert!(read(&b[..0x18]).is_err());
    }

    #[test]
    fn contents_that_share_their_keys_cannot_multiply_them() {
        // one content of many keys, named two hundred times by the table
        let keys: Vec<(f32, f32, f32)> = (0..60000).map(|i| (i as f32, 0.0, 0.0)).collect();
        let mut b = anim_bytes(
            1,
            false,
            &[],
            &[("pic", false, vec![(b"CLPA", vec![(0, 0, 2, keys)])])],
        );
        let pai = b.windows(4).position(|w| w == b"pai1").unwrap();
        let table =
            pai + u32::from_le_bytes(b[pai + 0x10..pai + 0x14].try_into().unwrap()) as usize;
        let content = u32::from_le_bytes(b[table..table + 4].try_into().unwrap());
        // a new table at the end of the file
        let new_table = (b.len() - pai) as u32;
        for _ in 0..200 {
            b.extend(content.to_le_bytes());
        }
        let size = (b.len() - pai) as u32;
        b[pai + 4..pai + 8].copy_from_slice(&size.to_le_bytes());
        b[pai + 0xE..pai + 0x10].copy_from_slice(&200u16.to_le_bytes());
        b[pai + 0x10..pai + 0x14].copy_from_slice(&new_table.to_le_bytes());
        assert!(read(&b).is_err());
    }
}
