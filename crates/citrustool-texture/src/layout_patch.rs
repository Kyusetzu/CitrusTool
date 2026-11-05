//! Changes to a BCLYT: single fields written in place. Every other byte stays, so does the size.

use crate::TextureError;
use crate::layout::{self, Layout, PaneKind, bad};

/// What to change in a pane; None leaves a field as it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PaneEdit {
    pub pane: String,
    pub x: Option<f32>,
    pub y: Option<f32>,
    /// Around Z, in degrees.
    pub turn: Option<f32>,
    pub scale_x: Option<f32>,
    pub scale_y: Option<f32>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub alpha: Option<u8>,
    pub visible: Option<bool>,
    /// The colours at the corners: top left, top right, bottom left, bottom right. A text box has
    /// one upper colour (the first two) and one lower (the last two).
    pub colors: [Option<[u8; 4]>; 4],
}

/// A colour of a material: 0 "black", 1 "white", 2 to 6 the other constants.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialEdit {
    pub material: String,
    pub slot: usize,
    pub color: [u8; 4],
}

/// One change.
#[derive(Debug, Clone, PartialEq)]
pub enum LayoutEdit {
    Pane(PaneEdit),
    Material(MaterialEdit),
}

fn put_f32(b: &mut [u8], at: usize, v: Option<f32>) -> Result<(), TextureError> {
    let Some(v) = v else { return Ok(()) };
    if !v.is_finite() {
        return Err(bad("a value that is not a number"));
    }
    put(b, at, &v.to_le_bytes())
}

fn put(b: &mut [u8], at: usize, v: &[u8]) -> Result<(), TextureError> {
    b.get_mut(at..at + v.len())
        .ok_or_else(|| bad("a field outside the file"))?
        .copy_from_slice(v);
    Ok(())
}

fn edit_pane(b: &mut [u8], layout: &Layout, e: &PaneEdit) -> Result<(), TextureError> {
    let mut named = layout.panes.iter().filter(|p| p.name == e.pane);
    let p = named
        .next()
        .ok_or_else(|| bad(format!("no pane named {}", e.pane)))?;
    if named.next().is_some() {
        return Err(bad(format!("more than one pane is named {}", e.pane)));
    }
    let at = p.offset;
    put_f32(b, at + 0x24, e.x)?;
    put_f32(b, at + 0x28, e.y)?;
    put_f32(b, at + 0x38, e.turn)?;
    put_f32(b, at + 0x3C, e.scale_x)?;
    put_f32(b, at + 0x40, e.scale_y)?;
    put_f32(b, at + 0x44, e.width)?;
    put_f32(b, at + 0x48, e.height)?;
    if let Some(a) = e.alpha {
        put(b, at + 0xA, &[a])?;
    }
    if let Some(v) = e.visible {
        let flags = b
            .get(at + 8)
            .copied()
            .ok_or_else(|| bad("a pane outside the file"))?;
        put(b, at + 8, &[flags & !1 | u8::from(v)])?;
    }
    if e.colors.iter().all(Option::is_none) {
        return Ok(());
    }
    match &p.kind {
        PaneKind::Picture(s) => write_corners(b, s.offset, &e.colors),
        PaneKind::Window(w) => write_corners(b, w.content.offset, &e.colors),
        PaneKind::Text(t) => {
            if let Some(c) = e.colors[0].or(e.colors[1]) {
                put(b, t.color_offset, &c)?;
            }
            if let Some(c) = e.colors[2].or(e.colors[3]) {
                put(b, t.color_offset + 4, &c)?;
            }
            Ok(())
        }
        _ => Err(bad(format!("{} has no colours", e.pane))),
    }
}

fn write_corners(
    b: &mut [u8],
    at: usize,
    colors: &[Option<[u8; 4]>; 4],
) -> Result<(), TextureError> {
    for (i, c) in colors.iter().enumerate() {
        if let Some(c) = c {
            put(b, at + 4 * i, c)?;
        }
    }
    Ok(())
}

/// The bytes of a BCLYT with `edits` written.
pub fn apply(bytes: &[u8], edits: &[LayoutEdit]) -> Result<Vec<u8>, TextureError> {
    let layout = layout::read(bytes)?;
    let mut out = bytes.to_vec();
    for edit in edits {
        match edit {
            LayoutEdit::Pane(e) => edit_pane(&mut out, &layout, e)?,
            LayoutEdit::Material(e) => {
                let mut named = layout.materials.iter().filter(|m| m.name == e.material);
                let m = named
                    .next()
                    .ok_or_else(|| bad(format!("no material named {}", e.material)))?;
                if named.next().is_some() {
                    return Err(bad(format!(
                        "more than one material is named {}",
                        e.material
                    )));
                }
                if e.slot > 6 {
                    return Err(bad("a material has seven colours"));
                }
                put(&mut out, m.offset + 0x14 + 4 * e.slot, &e.color)?;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TestKind, TestMaterial, TestPane, layout_bytes};

    fn sample() -> Vec<u8> {
        let mut root = TestPane::new("root", TestKind::Null, [20.0, 20.0]);
        root.children.push(TestPane::picture("pic", [4.0, 4.0]));
        root.children.push(TestPane::new(
            "text",
            TestKind::Text {
                material: 0,
                font: 0,
                string: vec![0x41],
                size: [8.0, 8.0],
            },
            [4.0, 4.0],
        ));
        root.children.push(TestPane::new(
            "win",
            TestKind::Window {
                material: 0,
                frames: vec![(0, 0)],
            },
            [8.0, 8.0],
        ));
        root.children.push(TestPane::picture("twin", [1.0, 1.0]));
        root.children.push(TestPane::picture("twin", [1.0, 1.0]));
        layout_bytes([20.0, 20.0], &[], &[], &[TestMaterial::plain("mat")], &root)
    }

    fn pane(name: &str) -> PaneEdit {
        PaneEdit {
            pane: name.into(),
            ..PaneEdit::default()
        }
    }

    #[test]
    fn only_the_bytes_asked_for_change() {
        let b = sample();
        let mut e = pane("pic");
        e.x = Some(5.5);
        let new = apply(&b, &[LayoutEdit::Pane(e)]).unwrap();
        assert_eq!(new.len(), b.len());
        let changed = b.iter().zip(&new).filter(|(a, c)| a != c).count();
        assert!((1..=4).contains(&changed), "{changed}");
        assert_eq!(layout::read(&new).unwrap().panes[1].translate[0], 5.5);
    }

    #[test]
    fn every_field_of_a_pane_is_written() {
        let mut e = pane("pic");
        e.x = Some(1.0);
        e.y = Some(2.0);
        e.turn = Some(3.0);
        e.scale_x = Some(4.0);
        e.scale_y = Some(5.0);
        e.width = Some(6.0);
        e.height = Some(7.0);
        e.alpha = Some(8);
        e.visible = Some(false);
        e.colors[2] = Some([1, 2, 3, 4]);
        let l = layout::read(&apply(&sample(), &[LayoutEdit::Pane(e)]).unwrap()).unwrap();
        let p = &l.panes[1];
        assert_eq!(p.translate[..2], [1.0, 2.0]);
        assert_eq!(p.rotate[2], 3.0);
        assert_eq!(p.scale, [4.0, 5.0]);
        assert_eq!(p.size, [6.0, 7.0]);
        assert_eq!(p.alpha, 8);
        assert!(!p.visible);
        let PaneKind::Picture(s) = &p.kind else {
            panic!("a picture");
        };
        assert_eq!(s.colors[2], [1, 2, 3, 4]);
        assert_eq!(s.colors[0], [255; 4]);
    }

    #[test]
    fn hiding_leaves_the_other_flags() {
        let mut b = sample();
        let at = layout::read(&b).unwrap().panes[1].offset;
        b[at + 8] = 7;
        let mut e = pane("pic");
        e.visible = Some(false);
        let new = apply(&b, &[LayoutEdit::Pane(e)]).unwrap();
        assert_eq!(new[at + 8], 6);
    }

    #[test]
    fn text_and_windows_take_colours_in_their_places() {
        let mut t = pane("text");
        t.colors = [Some([1, 1, 1, 1]), None, Some([2, 2, 2, 2]), None];
        let mut w = pane("win");
        w.colors[1] = Some([3, 3, 3, 3]);
        let l =
            layout::read(&apply(&sample(), &[LayoutEdit::Pane(t), LayoutEdit::Pane(w)]).unwrap())
                .unwrap();
        let PaneKind::Text(text) = &l.panes[2].kind else {
            panic!("a text box");
        };
        assert_eq!((text.top, text.bottom), ([1; 4], [2; 4]));
        assert_eq!(text.string, [0x41]);
        let PaneKind::Window(win) = &l.panes[3].kind else {
            panic!("a window");
        };
        assert_eq!(win.content.colors[1], [3; 4]);
    }

    #[test]
    fn a_material_colour_is_written() {
        for (slot, read_back) in [(0, 0usize), (1, 1), (6, 6)] {
            let e = MaterialEdit {
                material: "mat".into(),
                slot,
                color: [9, 8, 7, 6],
            };
            let l = layout::read(&apply(&sample(), &[LayoutEdit::Material(e)]).unwrap()).unwrap();
            let m = &l.materials[0];
            let got = if read_back == 0 {
                m.black
            } else {
                m.colors[read_back - 1]
            };
            assert_eq!(got, [9, 8, 7, 6]);
        }
    }

    #[test]
    fn the_same_edit_twice_is_the_same_file_and_moving_back_is_the_original() {
        let b = sample();
        let mut e = pane("pic");
        e.x = Some(3.0);
        let once = apply(&b, &[LayoutEdit::Pane(e.clone())]).unwrap();
        assert_eq!(apply(&once, &[LayoutEdit::Pane(e.clone())]).unwrap(), once);
        e.x = Some(0.0);
        assert_eq!(apply(&once, &[LayoutEdit::Pane(e)]).unwrap(), b);
    }

    #[test]
    fn what_cannot_be_written_is_refused() {
        let b = sample();
        let mut gone = pane("gone");
        gone.x = Some(1.0);
        assert!(apply(&b, &[LayoutEdit::Pane(gone)]).is_err());
        let mut twin = pane("twin");
        twin.x = Some(1.0);
        let why = apply(&b, &[LayoutEdit::Pane(twin)])
            .unwrap_err()
            .to_string();
        assert!(why.contains("more than one"), "{why}");
        let mut nan = pane("pic");
        nan.x = Some(f32::NAN);
        assert!(apply(&b, &[LayoutEdit::Pane(nan)]).is_err());
        let mut root_color = pane("root");
        root_color.colors[0] = Some([1; 4]);
        assert!(apply(&b, &[LayoutEdit::Pane(root_color)]).is_err());
        let slot = MaterialEdit {
            material: "mat".into(),
            slot: 7,
            color: [0; 4],
        };
        assert!(apply(&b, &[LayoutEdit::Material(slot)]).is_err());
    }

    #[test]
    fn a_material_name_that_repeats_is_refused() {
        let mut root = TestPane::new("root", TestKind::Null, [20.0, 20.0]);
        root.children.push(TestPane::picture("pic", [4.0, 4.0]));
        let b = layout_bytes(
            [20.0, 20.0],
            &[],
            &[],
            &[TestMaterial::plain("same"), TestMaterial::plain("same")],
            &root,
        );
        let e = MaterialEdit {
            material: "same".into(),
            slot: 1,
            color: [0; 4],
        };
        let why = apply(&b, &[LayoutEdit::Material(e)])
            .unwrap_err()
            .to_string();
        assert!(why.contains("more than one"), "{why}");
    }
}
